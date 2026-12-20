//! TH10 ending script runtime (`Ending.cpp`: `EndingView`,
//! `EndingTextVmView::Run`, ending animation commands and unlock flags).
//!
//! Ending scripts are variable records `[u16 time][u8 opcode][u8 len]` with a
//! signed instruction offset in the first dword. Text payloads use the shared
//! XOR stream decoder. The VM maintains five text-row VMs, animation slots,
//! wait/skip state, music/transition/sound events and unlock bookkeeping.

use std::sync::Arc;

use crate::core::anm::{AnmManager, F_DRAW_ENABLED, LoadedId};
use crate::core::message::decode_message_text;
use crate::core::timer::Timer;
use crate::core::types::{Color, Float3};
use crate::out::drawlist::Recorder;

pub const ENDING_TEXT_SLOTS: usize = 5;
pub const ENDING_TEXT_SCRIPT_BASE: i32 = 0x42;
pub const ENDING_VM_LAYER: u32 = 15;

#[derive(Clone, Debug, PartialEq)]
pub enum EndingEvent {
    SoundSample(i32),
    SoundCommand(f32),
    Music { path: String, track: i32 },
    Transition { kind: i32, frames: i32 },
    LoadScript { path: String },
    LoadAnimation { path: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndingInstruction {
    pub offset: usize,
    pub time: u16,
    pub opcode: u8,
    pub payload_size: u8,
}

impl EndingInstruction {
    pub fn next_offset(self) -> usize {
        self.offset + 4 + usize::from(self.payload_size)
    }
}

pub fn ending_script_start(raw: &[u8]) -> usize {
    if raw.len() < 4 {
        return 0;
    }
    let offset = i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    if offset < 0 || offset as usize >= raw.len() {
        0
    } else {
        offset as usize
    }
}

pub fn ending_instruction_at(raw: &[u8], offset: usize) -> Option<EndingInstruction> {
    if offset + 4 > raw.len() {
        return None;
    }
    Some(EndingInstruction {
        offset,
        time: u16::from_le_bytes([raw[offset], raw[offset + 1]]),
        opcode: raw[offset + 2],
        payload_size: raw[offset + 3],
    })
}

fn c_string_at(raw: &[u8], offset: usize) -> String {
    if offset >= raw.len() {
        return String::new();
    }
    let end = raw[offset..]
        .iter()
        .position(|&b| b == 0)
        .map_or(raw.len(), |pos| offset + pos);
    crate::formats::sjis::decode(&raw[offset..end])
}

fn i32_at(raw: &[u8], offset: usize) -> i32 {
    if offset + 4 > raw.len() {
        return 0;
    }
    i32::from_le_bytes([
        raw[offset],
        raw[offset + 1],
        raw[offset + 2],
        raw[offset + 3],
    ])
}

pub struct EndingRuntime {
    pub script: Arc<Vec<u8>>,
    pub instruction_offset: usize,
    pub frame_timer: Timer,
    pub instruction_timer: Timer,
    pub wait_timer: Timer,
    pub view_flags: u32,
    pub flags: u32,
    pub color: u32,
    pub text_line: usize,
    pub text_ids: [u32; ENDING_TEXT_SLOTS],
    pub texts: [String; ENDING_TEXT_SLOTS],
    pub animation_ids: Vec<u32>,
    pub resources: [Option<LoadedId>; 4],
    pub difficulty: i32,
    pub ending_index: i32,
    pub seen: [bool; 12],
    pub alternate_seen: bool,
    pub finished: bool,
    pub pending_script: Option<String>,
    pub pending_resource_slot: Option<usize>,
    pub skip_counter: u32,
}

impl EndingRuntime {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        script: Arc<Vec<u8>>,
        anm: &mut AnmManager,
        text_anm: Option<LoadedId>,
        difficulty: i32,
        ending_index: i32,
        seen: [bool; 12],
        alternate_seen: bool,
    ) -> Self {
        let instruction_offset = ending_script_start(&script);
        let mut text_ids = [0u32; ENDING_TEXT_SLOTS];
        if let Some(loaded) = text_anm {
            for (i, slot) in text_ids.iter_mut().enumerate() {
                let id = anm.create_vm_variant0(
                    loaded,
                    ENDING_TEXT_SCRIPT_BASE + i as i32,
                    ENDING_VM_LAYER,
                );
                *slot = id;
                if let Some(vm_slot) = anm.find_vm_slot(id) {
                    anm.vms[vm_slot].vm.glyph_width = 16;
                    anm.vms[vm_slot].vm.glyph_height = 16;
                    anm.vms[vm_slot].vm.text_flags |= 2;
                }
            }
        }
        let mut frame_timer = Timer::new();
        frame_timer.set_current(0);
        let mut instruction_timer = Timer::new();
        instruction_timer.set_current(0);
        let mut wait_timer = Timer::new();
        wait_timer.set_current(0);
        let seen_index = ending_index.clamp(0, 11) as usize;
        let mut view_flags = 0u32;
        if !seen[seen_index] {
            view_flags |= 1;
        }
        if !alternate_seen {
            view_flags |= 2;
        }
        let mut runtime = Self {
            script,
            instruction_offset,
            frame_timer,
            instruction_timer,
            wait_timer,
            view_flags,
            flags: 1,
            color: 0x00ff_ffff,
            text_line: 0,
            text_ids,
            texts: std::array::from_fn(|_| String::new()),
            animation_ids: vec![0; 16],
            resources: [None; 4],
            difficulty,
            ending_index,
            seen,
            alternate_seen,
            finished: false,
            pending_script: None,
            pending_resource_slot: None,
            skip_counter: 0,
        };
        runtime.seen[seen_index] = true;
        if ending_index >= 6 {
            runtime.alternate_seen = true;
        }
        runtime
    }

    pub fn set_resource(&mut self, slot: usize, loaded: LoadedId) {
        if slot < self.resources.len() {
            self.resources[slot] = Some(loaded);
        }
    }

    /// Completes an outstanding opcode-7 asynchronous animation load.
    pub fn complete_animation_load(&mut self, loaded: Option<LoadedId>) {
        self.flags &= !4;
        if let Some(index) = self.pending_resource_slot.take()
            && index < self.resources.len()
            && let Some(loaded) = loaded
        {
            self.resources[index] = Some(loaded);
        }
    }

    /// Completes opcode 12's synchronous script switch: clears the text VMs
    /// and replaces the stream, leaving the text VM flag set to 2.
    pub fn replace_script(&mut self, script: Arc<Vec<u8>>, anm: &mut AnmManager) {
        for id in self.text_ids {
            if id != 0 {
                anm.mark_for_deletion(id);
            }
        }
        for id in std::mem::take(&mut self.animation_ids) {
            if id != 0 {
                anm.mark_for_deletion(id);
            }
        }
        self.text_ids = [0; ENDING_TEXT_SLOTS];
        self.resources = [None; 4];
        self.instruction_offset = ending_script_start(&script);
        self.script = script;
        self.frame_timer.set_current(0);
        self.instruction_timer.set_current(0);
        self.wait_timer.set_current(0);
        self.color = 0x00ff_ffff;
        self.flags = 2;
        self.pending_script = None;
        self.pending_resource_slot = None;
        self.texts = std::array::from_fn(|_| String::new());
        self.text_line = 0;
    }

    fn create_animation(
        &mut self,
        anm: &mut AnmManager,
        destination: i32,
        resource: i32,
        script: i32,
    ) {
        let Ok(destination) = usize::try_from(destination) else {
            return;
        };
        if destination >= self.animation_ids.len() {
            self.animation_ids.resize(destination + 1, 0);
        }
        if self.animation_ids[destination] != 0 {
            anm.mark_for_deletion(self.animation_ids[destination]);
            self.animation_ids[destination] = 0;
        }
        let loaded = usize::try_from(resource)
            .ok()
            .and_then(|slot| self.resources.get(slot).copied().flatten());
        if let Some(loaded) = loaded {
            self.animation_ids[destination] =
                anm.create_vm_variant0(loaded, script, ENDING_VM_LAYER);
        }
    }

    /// `EndingTextVmView::Run` / `Tick`: returns finished; events are appended
    /// in script execution order. While waiting, the instruction timer does
    /// not advance, exactly like the original's early Run return.
    pub fn update(
        &mut self,
        anm: &mut AnmManager,
        input_current: u16,
        input_pressed: u16,
        events: &mut Vec<EndingEvent>,
    ) -> bool {
        if self.finished {
            return true;
        }
        if self.flags & 4 != 0 {
            return false;
        }
        let raw = self.script.clone();
        let Some(current) = ending_instruction_at(&raw, self.instruction_offset) else {
            self.finished = true;
            return true;
        };
        if self.view_flags & 1 == 0
            && self.flags & 2 == 0
            && input_current & 0x100 != 0
            && self.flags & 1 != 0
        {
            self.instruction_timer.set_current(current.time as i32);
        }
        let mut guard = 0usize;
        loop {
            guard += 1;
            if guard > 4096 {
                break;
            }
            let Some(ins) = ending_instruction_at(&raw, self.instruction_offset) else {
                self.finished = true;
                return true;
            };
            if self.instruction_timer.current < i32::from(ins.time) {
                break;
            }
            let arg = i32_at(&raw, ins.offset + 4);
            let mut stop = false;
            let mut wait_blocked = false;
            match ins.opcode {
                0 => {
                    self.finished = true;
                    return true;
                }
                3 => {
                    let text = decode_message_text(&raw, ins.offset + 4);
                    if self.text_line == 0 {
                        for (i, id) in self.text_ids.iter().enumerate() {
                            if *id != 0 {
                                anm.set_pending_interrupt(*id, 3);
                            }
                            self.texts[i].clear();
                        }
                        self.texts[0] = text;
                        if self.text_ids[0] != 0 {
                            anm.set_pending_interrupt(self.text_ids[0], 2);
                        }
                        self.text_line = 1;
                    } else {
                        let slot = self.text_line.min(ENDING_TEXT_SLOTS - 1);
                        self.texts[slot] = text;
                        if self.text_ids[slot] != 0 {
                            anm.set_pending_interrupt(self.text_ids[slot], 2);
                        }
                        self.text_line = (self.text_line + 1) % ENDING_TEXT_SLOTS;
                    }
                }
                4 => {
                    for (i, id) in self.text_ids.iter().enumerate() {
                        if *id != 0 {
                            anm.set_pending_interrupt(*id, 3);
                        }
                        self.texts[i].clear();
                    }
                }
                5 => {
                    if self.wait_timer.current <= 0 {
                        self.wait_timer.set_current(arg);
                    }
                    self.wait_timer.add(-1.0);
                    if arg < 0 {
                        self.wait_timer.set_current(999);
                    }
                    if input_pressed & 0x1001 == 0 && self.wait_timer.current > 0 {
                        if self.view_flags & 1 != 0
                            || input_current & 0x100 == 0
                            || self.wait_timer.current % 6 != 0
                        {
                            wait_blocked = true;
                        } else {
                            self.wait_timer.set_current(0);
                        }
                    } else {
                        events.push(EndingEvent::SoundSample(0));
                        self.wait_timer.set_current(0);
                    }
                }
                6 => {
                    if self.wait_timer.current <= 0 {
                        self.wait_timer.set_current(arg);
                    }
                    self.wait_timer.add(-1.0);
                    if input_pressed & 0x1001 == 0 && self.wait_timer.current > 0 {
                        if self.view_flags & 1 != 0
                            || input_current & 0x100 == 0
                            || self.wait_timer.current % 6 != 0
                        {
                            wait_blocked = true;
                        }
                    } else {
                        events.push(EndingEvent::SoundSample(0));
                    }
                    if !wait_blocked {
                        self.wait_timer.set_current(0);
                        self.text_line = 0;
                    }
                }
                7 => {
                    let path = c_string_at(&raw, ins.offset + 8);
                    self.flags |= 4;
                    self.pending_resource_slot = usize::try_from(arg).ok();
                    events.push(EndingEvent::LoadAnimation { path });
                    self.instruction_offset = ins.next_offset();
                    break;
                }
                8 => {
                    let resource = i32_at(&raw, ins.offset + 8);
                    let script = i32_at(&raw, ins.offset + 12);
                    self.create_animation(anm, arg, resource, script);
                }
                15..=17 => {
                    let target_difficulty = i32::from(ins.opcode - 14);
                    if self.difficulty == target_difficulty {
                        let resource = i32_at(&raw, ins.offset + 8);
                        let script = i32_at(&raw, ins.offset + 12);
                        self.create_animation(anm, arg, resource, script);
                    }
                }
                9 => self.color = arg as u32,
                10 => {
                    let path = c_string_at(&raw, ins.offset + 4);
                    let track = if path == "bgm/th10_13.wav" { 15 } else { 16 };
                    events.push(EndingEvent::Music { path, track });
                }
                11 => {
                    events.push(EndingEvent::SoundCommand(3.0));
                    self.flags &= !1;
                }
                12 => {
                    let path = c_string_at(&raw, ins.offset + 4);
                    for id in self.text_ids {
                        if id != 0 {
                            anm.mark_for_deletion(id);
                        }
                    }
                    self.text_ids = [0; ENDING_TEXT_SLOTS];
                    self.pending_script = Some(path.clone());
                    events.push(EndingEvent::LoadScript { path });
                    stop = true;
                }
                13 => events.push(EndingEvent::Transition {
                    kind: 0,
                    frames: arg,
                }),
                14 => events.push(EndingEvent::Transition {
                    kind: 5,
                    frames: arg,
                }),
                _ => {}
            }
            if wait_blocked {
                // Run returns 0 early; Tick still ticks frameTimer below.
                self.frame_timer.tick();
                return false;
            }
            if stop {
                self.frame_timer.tick();
                return false;
            }
            if ins.opcode == 0 {
                return true;
            }
            self.instruction_offset = ins.next_offset();
        }
        self.instruction_timer.tick();
        self.frame_timer.tick();
        self.finished
    }

    /// `EndingView::Update` skip gate: counts frames and reports whether the
    /// current frame should be skipped (return code 6) while skipping is
    /// active, the view is a first-time run, and the advance input is held.
    pub fn ending_view_skip_frame(&mut self, input_current: u16) -> bool {
        self.skip_counter = self.skip_counter.wrapping_add(1);
        self.flags & 4 == 0
            && self.view_flags & 2 == 0
            && self.flags & 2 != 0
            && input_current & 0x100 != 0
            && self.skip_counter % 12 != 0
    }

    pub fn draw(&self, anm: &mut AnmManager, rec: &mut Recorder) {
        let color = Color::from_argb(self.color | 0xff00_0000);
        for (line, text) in self.texts.iter().enumerate() {
            if text.is_empty() {
                continue;
            }
            let id = self.text_ids[line];
            let position = anm
                .find_vm_slot(id)
                .and_then(|slot| anm.vms.get(slot))
                .map_or(Float3::new(320.0, 360.0 + line as f32 * 18.0, 0.0), |slot| {
                    Float3::new(
                        slot.vm.position.x + slot.vm.position_offset.x,
                        slot.vm.position.y + slot.vm.position_offset.y,
                        0.0,
                    )
                });
            rec.draw_text(
                position.x,
                position.y,
                text.clone(),
                color.to_bgra_bytes(),
                1.0,
            );
        }
        let _ = F_DRAW_ENABLED;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_instruction(time: u16, opcode: u8, text: &str) -> Vec<u8> {
        let bytes = crate::formats::sjis::encode(text);
        let mut key = 0x77u8;
        let mut inc = 7u8;
        let mut payload = Vec::new();
        for b in bytes.iter() {
            payload.push(key ^ *b);
            key = key.wrapping_add(inc);
            inc = inc.wrapping_add(0x10);
        }
        payload.push(key ^ 0);
        let mut out = Vec::new();
        out.extend_from_slice(&time.to_le_bytes());
        out.push(opcode);
        out.push(payload.len() as u8);
        out.extend_from_slice(&payload);
        out
    }

    fn int_instruction(time: u16, opcode: u8, arg: i32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&time.to_le_bytes());
        out.push(opcode);
        out.push(4);
        out.extend_from_slice(&arg.to_le_bytes());
        out
    }

    #[test]
    fn script_text_color_wait_transition_and_end() {
        let mut raw = vec![0u8; 4];
        raw[0..4].copy_from_slice(&4i32.to_le_bytes());
        let mut body = Vec::new();
        body.extend_from_slice(&text_instruction(0, 3, "第一行"));
        body.extend_from_slice(&int_instruction(0, 9, 0x00ff8040));
        body.extend_from_slice(&int_instruction(0, 5, 0));
        body.extend_from_slice(&int_instruction(0, 13, 30));
        body.extend_from_slice(&int_instruction(0, 14, 60));
        body.extend_from_slice(&text_instruction(0, 0, ""));
        raw.extend_from_slice(&body);
        let mut anm = AnmManager::new();
        let mut ending = EndingRuntime::new(
            Arc::new(raw),
            &mut anm,
            None,
            1,
            0,
            [false; 12],
            false,
        );
        let mut events = Vec::new();
        assert!(ending.update(&mut anm, 0, 0, &mut events));
        assert_eq!(ending.texts[0], "第一行");
        assert_eq!(ending.color, 0x00ff8040);
        assert!(ending.seen[0]);
        assert!(events.contains(&EndingEvent::SoundSample(0)));
        assert!(events.contains(&EndingEvent::Transition {
            kind: 0,
            frames: 30
        }));
        assert!(events.contains(&EndingEvent::Transition {
            kind: 5,
            frames: 60
        }));
    }

    #[test]
    fn wait_blocks_until_frames_or_input() {
        let mut raw = vec![0u8; 4];
        raw[0..4].copy_from_slice(&4i32.to_le_bytes());
        raw.extend_from_slice(&int_instruction(0, 5, 12));
        raw.extend_from_slice(&int_instruction(0, 0, 0));
        let mut anm = AnmManager::new();
        let mut ending = EndingRuntime::new(
            Arc::new(raw.clone()),
            &mut anm,
            None,
            1,
            0,
            [false; 12],
            false,
        );
        let mut events = Vec::new();
        assert!(!ending.update(&mut anm, 0, 0, &mut events));
        assert_eq!(ending.wait_timer.current, 11);
        // Confirm press skips wait.
        assert!(ending.update(&mut anm, 0, 0x1001, &mut events));
        assert!(events.iter().filter(|e| **e == EndingEvent::SoundSample(0)).count() >= 1);
    }

    #[test]
    fn animation_command_uses_resources_difficulty_and_new_script_event() {
        let mut raw = vec![0u8; 4];
        raw[0..4].copy_from_slice(&4i32.to_le_bytes());
        // opcode 8: dest 0, resource 0, script 5
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.push(8);
        raw.push(12);
        raw.extend_from_slice(&0i32.to_le_bytes());
        raw.extend_from_slice(&0i32.to_le_bytes());
        raw.extend_from_slice(&5i32.to_le_bytes());
        // opcode 12: script path string payload
        let path = b"ending/end01.txt\0";
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.push(12);
        raw.push(path.len() as u8);
        raw.extend_from_slice(path);
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.push(0);
        raw.push(0);
        let mut anm = AnmManager::new();
        let mut ending = EndingRuntime::new(
            Arc::new(raw),
            &mut anm,
            None,
            2,
            0,
            [false; 12],
            false,
        );
        let mut events = Vec::new();
        assert!(!ending.update(&mut anm, 0, 0, &mut events));
        assert!(events.contains(&EndingEvent::LoadScript {
            path: "ending/end01.txt".to_owned()
        }));
        assert_eq!(ending.pending_script.as_deref(), Some("ending/end01.txt"));
        assert_eq!(ending.view_flags & 2, 2);
    }
}
