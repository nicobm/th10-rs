//! TH10 stage dialogue message VM (`GuiMessageVmView::Run` in `Gui.cpp`,
//! `GuiMessage.cpp`, `GuiMessageLeaves.cpp`, `EnemyReadDialog`).
//!
//! Message files are indexed by 8-byte table entries whose +4 word is a
//! signed byte offset to the first instruction. Instructions are
//! `[u16 time][u8 opcode][u8 payload_len][payload...]`; text payloads are
//! byte-decoded with the original XOR key 0x77 / increment 7+16*n.

use std::sync::Arc;

use crate::core::anm::{AnmManager, LoadedId};
use crate::core::types::{Color, Float3};
use crate::out::drawlist::Recorder;

pub const GUI_MESSAGE_PLAYER_PORTRAIT: usize = 0;
pub const GUI_MESSAGE_ENEMY_PORTRAIT: usize = 1;
pub const GUI_MESSAGE_TEXT_BOX: usize = 2;
pub const GUI_MESSAGE_TEXT_LINE_0: usize = 3;
pub const GUI_MESSAGE_TEXT_LINE_1: usize = 4;
pub const GUI_MESSAGE_ENEMY_NAME: usize = 5;
pub const GUI_MESSAGE_VM_COUNT: usize = 6;
pub const GUI_VM_RENDER_LAYER: u32 = 15;

pub const OP_END: u8 = 0;
pub const OP_SHOW_PLAYER_PORTRAIT: u8 = 1;
pub const OP_SHOW_ENEMY_PORTRAIT: u8 = 2;
pub const OP_SHOW_TEXT_BOX: u8 = 3;
pub const OP_HIDE_PLAYER_PORTRAIT: u8 = 4;
pub const OP_HIDE_ENEMY_PORTRAIT: u8 = 5;
pub const OP_HIDE_TEXT: u8 = 6;
pub const OP_SET_SIDE_0: u8 = 7;
pub const OP_SET_SIDE_1: u8 = 8;
pub const OP_SET_SKIPPABLE: u8 = 9;
pub const OP_WAIT: u8 = 10;
pub const OP_INPUT_COOLDOWN: u8 = 11;
pub const OP_PLAYER_PORTRAIT_SPRITES: u8 = 12;
pub const OP_ENEMY_PORTRAIT_SPRITES: u8 = 13;
pub const OP_TEXT_LINE_0: u8 = 14;
pub const OP_TEXT_LINE_1: u8 = 15;
pub const OP_TEXT_LINE_ALTERNATING: u8 = 16;
pub const OP_HIDE_TEXT_LINES: u8 = 17;
pub const OP_EVENT_18: u8 = 18;
pub const OP_ENEMY_NAME: u8 = 19;
pub const OP_COMPLETE_STAGE: u8 = 20;
pub const OP_EVENT_21: u8 = 21;
pub const OP_PLAYER_PORTRAIT_EXIT: u8 = 22;
pub const OP_ENEMY_PORTRAIT_EXIT: u8 = 23;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageInstruction {
    pub offset: usize,
    pub time: u16,
    pub opcode: u8,
    pub payload_size: u8,
}

impl MessageInstruction {
    pub fn payload_offset(self) -> usize {
        self.offset + 4
    }

    pub fn next_offset(self) -> usize {
        self.offset + 4 + usize::from(self.payload_size)
    }
}

pub fn decode_message_text(raw: &[u8], start: usize) -> String {
    let mut key = 0x77u8;
    let mut increment = 7u8;
    let mut bytes = Vec::new();
    let mut cursor = start;
    let limit = (start + 512).min(raw.len());
    while cursor < limit {
        let decoded = key ^ raw[cursor];
        key = key.wrapping_add(increment);
        cursor += 1;
        increment = increment.wrapping_add(0x10);
        if decoded == 0 {
            break;
        }
        bytes.push(decoded);
    }
    crate::formats::sjis::decode(&bytes)
}

pub fn instruction_at(raw: &[u8], offset: usize) -> Option<MessageInstruction> {
    if offset + 4 > raw.len() {
        return None;
    }
    Some(MessageInstruction {
        offset,
        time: u16::from_le_bytes([raw[offset], raw[offset + 1]]),
        opcode: raw[offset + 2],
        payload_size: raw[offset + 3],
    })
}

pub fn message_entry_offset(raw: &[u8], index: i32) -> Option<usize> {
    if index < 0 {
        return None;
    }
    let table = (index as usize).checked_mul(8)?;
    if table + 8 > raw.len() {
        return None;
    }
    let relative = i32::from_le_bytes([
        raw[table + 4],
        raw[table + 5],
        raw[table + 6],
        raw[table + 7],
    ]);
    let base = i64::from(relative);
    if base < 0 || base as usize >= raw.len() {
        None
    } else {
        Some(base as usize)
    }
}

pub struct Dialogue {
    pub file: Arc<Vec<u8>>,
    pub message_index: i32,
    pub instruction_offset: usize,
    pub lifetime_timer: crate::core::timer::Timer,
    pub instruction_timer: crate::core::timer::Timer,
    pub wait_timer: crate::core::timer::Timer,
    pub vm_ids: [u32; GUI_MESSAGE_VM_COUNT],
    pub text_positions: [Float3; 2],
    pub input_cooldown: i32,
    pub flags: u32,
    pub alternating_line: i32,
    pub active_side: i32,
    pub text_colors: [u32; 2],
    pub text_lines: [String; 2],
    pub complete_stage_requested: bool,
    pub event18_requested: bool,
    pub event21_requested: bool,
    pub finished: bool,
}

impl Dialogue {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        file: Arc<Vec<u8>>,
        message_index: i32,
        anm: &mut AnmManager,
        text_anm: Option<LoadedId>,
        _front_anm: Option<LoadedId>,
        player_anm: Option<LoadedId>,
        enemy_anm: Option<LoadedId>,
        _stage_ui_anm: Option<LoadedId>,
        stage: i32,
        character: i32,
    ) -> Self {
        let instruction_offset = message_entry_offset(&file, message_index).unwrap_or(0);
        let _ = character;
        let mut vm_ids = [0u32; GUI_MESSAGE_VM_COUNT];
        if let Some(loaded) = text_anm {
            vm_ids[GUI_MESSAGE_TEXT_LINE_0] =
                anm.create_vm_variant0(loaded, 0, GUI_VM_RENDER_LAYER);
            vm_ids[GUI_MESSAGE_TEXT_LINE_1] =
                anm.create_vm_variant0(loaded, 1, GUI_VM_RENDER_LAYER);
            for id in [
                vm_ids[GUI_MESSAGE_TEXT_LINE_0],
                vm_ids[GUI_MESSAGE_TEXT_LINE_1],
            ] {
                if let Some(slot) = anm.find_vm_slot(id) {
                    anm.vms[slot].vm.glyph_width = 16;
                    anm.vms[slot].vm.glyph_height = 16;
                }
            }
        }
        let mut lifetime_timer = crate::core::timer::Timer::new();
        lifetime_timer.set_current(0);
        let mut instruction_timer = crate::core::timer::Timer::new();
        instruction_timer.set_current(0);
        let mut wait_timer = crate::core::timer::Timer::new();
        wait_timer.set_current(0);
        let mut dialogue = Self {
            file,
            message_index,
            instruction_offset,
            lifetime_timer,
            instruction_timer,
            wait_timer,
            vm_ids,
            text_positions: [Float3::new(8.0, 0.0, 0.0), Float3::new(24.0, 0.0, 0.0)],
            input_cooldown: 0,
            flags: 0,
            alternating_line: 0,
            active_side: 0,
            text_colors: [0x00f8_f08f, 0x0080_88ff],
            text_lines: [String::new(), String::new()],
            complete_stage_requested: false,
            event18_requested: false,
            event21_requested: false,
            finished: false,
        };
        dialogue.setup_portrait_resources(anm, player_anm, enemy_anm, stage);
        if message_entry_offset(&dialogue.file, message_index).is_none() {
            dialogue.instruction_offset = 0;
        }
        dialogue
    }

    fn setup_portrait_resources(
        &mut self,
        _anm: &mut AnmManager,
        _player_anm: Option<LoadedId>,
        _enemy_anm: Option<LoadedId>,
        _stage: i32,
    ) {
        // Portraits/name VMs are created lazily by their opcodes.
    }

    pub fn close(&mut self, anm: &mut AnmManager) {
        for id in self.vm_ids {
            if id != 0 {
                anm.mark_for_deletion(id);
            }
        }
        self.vm_ids = [0; GUI_MESSAGE_VM_COUNT];
        self.finished = true;
    }

    fn mark_interrupt(&self, anm: &mut AnmManager, slot: usize, interrupt: i16) {
        let id = self.vm_ids[slot];
        if id != 0 {
            anm.set_pending_interrupt(id, interrupt);
        }
    }

    fn create_vm(
        &mut self,
        anm: &mut AnmManager,
        slot: usize,
        resource: Option<LoadedId>,
        script: i32,
    ) {
        let Some(loaded) = resource else {
            return;
        };
        let old = self.vm_ids[slot];
        if old != 0 {
            anm.mark_for_deletion(old);
        }
        self.vm_ids[slot] = anm.create_vm_variant0(loaded, script, GUI_VM_RENDER_LAYER);
    }

    #[allow(clippy::too_many_arguments)]
    fn run_instruction(
        &mut self,
        anm: &mut AnmManager,
        ins: MessageInstruction,
        front_anm: Option<LoadedId>,
        player_anm: Option<LoadedId>,
        enemy_anm: Option<LoadedId>,
        stage_ui_anm: Option<LoadedId>,
        stage: i32,
        character: i32,
        input_current: u16,
        input_edges: u16,
        sound_events: &mut Vec<i32>,
    ) -> bool {
        // Returns true when the instruction stream should advance.
        let raw = self.file.clone();
        let payload = ins.payload_offset();
        let int_arg = if payload + 4 <= raw.len() {
            i32::from_le_bytes([
                raw[payload],
                raw[payload + 1],
                raw[payload + 2],
                raw[payload + 3],
            ])
        } else {
            0
        };
        match ins.opcode {
            OP_END => {
                self.finished = true;
                false
            }
            OP_SHOW_PLAYER_PORTRAIT => {
                let _ = character;
                self.create_vm(anm, GUI_MESSAGE_PLAYER_PORTRAIT, player_anm, 0x1d);
                true
            }
            OP_SHOW_ENEMY_PORTRAIT => {
                if stage == 6 {
                    self.create_vm(anm, GUI_MESSAGE_ENEMY_PORTRAIT, enemy_anm, 0x20);
                } else if stage == 7 && self.message_index < 1 {
                    self.create_vm(anm, GUI_MESSAGE_ENEMY_PORTRAIT, enemy_anm, 0x25);
                } else {
                    self.create_vm(anm, GUI_MESSAGE_ENEMY_PORTRAIT, player_anm, 0x1e);
                }
                true
            }
            OP_SHOW_TEXT_BOX => {
                self.create_vm(anm, GUI_MESSAGE_TEXT_BOX, front_anm, 0x5a);
                true
            }
            OP_HIDE_PLAYER_PORTRAIT => {
                // `Gui.cpp` clears the slot after publishing interrupt 1 so a
                // later SET_SIDE cannot retarget the retiring portrait.
                self.mark_interrupt(anm, GUI_MESSAGE_PLAYER_PORTRAIT, 1);
                self.vm_ids[GUI_MESSAGE_PLAYER_PORTRAIT] = 0;
                true
            }
            OP_HIDE_ENEMY_PORTRAIT => {
                self.mark_interrupt(anm, GUI_MESSAGE_ENEMY_PORTRAIT, 1);
                self.vm_ids[GUI_MESSAGE_ENEMY_PORTRAIT] = 0;
                self.mark_interrupt(anm, GUI_MESSAGE_ENEMY_NAME, 1);
                true
            }
            OP_HIDE_TEXT => {
                for slot in [
                    GUI_MESSAGE_TEXT_BOX,
                    GUI_MESSAGE_TEXT_LINE_0,
                    GUI_MESSAGE_TEXT_LINE_1,
                ] {
                    self.mark_interrupt(anm, slot, 1);
                }
                true
            }
            OP_SET_SIDE_0 | OP_SET_SIDE_1 => {
                let side = usize::from(ins.opcode == OP_SET_SIDE_1);
                if side == 0 {
                    self.mark_interrupt(anm, GUI_MESSAGE_ENEMY_PORTRAIT, 3);
                    self.mark_interrupt(anm, GUI_MESSAGE_PLAYER_PORTRAIT, 2);
                } else {
                    self.mark_interrupt(anm, GUI_MESSAGE_PLAYER_PORTRAIT, 3);
                    self.mark_interrupt(anm, GUI_MESSAGE_ENEMY_PORTRAIT, 2);
                }
                self.active_side = side as i32;
                for line in [GUI_MESSAGE_TEXT_LINE_0, GUI_MESSAGE_TEXT_LINE_1] {
                    let id = self.vm_ids[line];
                    if id != 0 {
                        anm.set_vm_position(id, self.text_positions[side]);
                    }
                }
                self.alternating_line = 0;
                true
            }
            OP_SET_SKIPPABLE => {
                let value = if payload < raw.len() {
                    raw[payload] & 1
                } else {
                    0
                };
                self.flags = (self.flags & !1) | u32::from(value);
                true
            }
            OP_WAIT => {
                if self.wait_timer.current <= 0 {
                    self.wait_timer.set_current(int_arg);
                }
                self.wait_timer.add(-1.0);
                if (input_edges & 0x1001) == 0 && self.wait_timer.current > 0 {
                    if self.flags & 1 == 0 || (input_current & 0x100) == 0 {
                        return false;
                    }
                    self.wait_timer.set_current(0);
                    self.alternating_line = 0;
                } else {
                    sound_events.push(0);
                    self.wait_timer.set_current(0);
                    self.alternating_line = 0;
                }
                true
            }
            OP_INPUT_COOLDOWN => {
                self.input_cooldown = 1;
                true
            }
            OP_PLAYER_PORTRAIT_SPRITES => {
                let portrait = self.vm_ids[GUI_MESSAGE_PLAYER_PORTRAIT];
                let (s1, s2) = if character == 0 {
                    (0x34, 0x3c)
                } else {
                    (0x2d, 0x35)
                };
                if portrait != 0
                    && let Some(resource) = player_anm
                {
                    let first = anm.find_child_vm_id(portrait, 0x17);
                    if first != 0 {
                        anm.set_vm_sprite_with_anm_by_id(
                            first,
                            resource,
                            int_arg.wrapping_add(s1),
                        );
                    }
                    let second = anm.find_child_vm_id(portrait, 0x1a);
                    if second != 0 {
                        anm.set_vm_sprite_with_anm_by_id(
                            second,
                            resource,
                            int_arg.wrapping_add(s2),
                        );
                    }
                }
                true
            }
            OP_ENEMY_PORTRAIT_SPRITES => {
                let portrait = self.vm_ids[GUI_MESSAGE_ENEMY_PORTRAIT];
                let scripts = match stage {
                    1 => Some((0x18, 0x0f, 0x1b, 0x17)),
                    2 => Some((0x18, 0x15, 0x1b, 0x1e)),
                    3 => Some((0x18, 0x22, 0x1b, 0x2b)),
                    4 => Some((0x18, 0x25, 0x1b, 0x2e)),
                    5 => Some((0x18, 0x16, 0x1b, 0x1f)),
                    6 => Some((0x1c, 0x30, 0x1f, 0x39)),
                    7 if self.message_index < 1 => Some((0x21, 0x44, 0x24, 0x4d)),
                    7 => Some((0x18, 0x2e, 0x1b, 0x37)),
                    _ => None,
                };
                if portrait != 0
                    && let Some((script1, base1, script2, base2)) = scripts
                    && let Some(resource) = enemy_anm
                {
                    let first = anm.find_child_vm_id(portrait, script1);
                    if first != 0 {
                        anm.set_vm_sprite_with_anm_by_id(
                            first,
                            resource,
                            int_arg.wrapping_add(base1),
                        );
                    }
                    let second = anm.find_child_vm_id(portrait, script2);
                    if second != 0 {
                        anm.set_vm_sprite_with_anm_by_id(
                            second,
                            resource,
                            int_arg.wrapping_add(base2),
                        );
                    }
                }
                true
            }
            OP_TEXT_LINE_0 | OP_TEXT_LINE_1 => {
                let slot = if ins.opcode == OP_TEXT_LINE_0 {
                    GUI_MESSAGE_TEXT_LINE_0
                } else {
                    GUI_MESSAGE_TEXT_LINE_1
                };
                let text = decode_message_text(&raw, payload);
                self.text_lines[slot - GUI_MESSAGE_TEXT_LINE_0] = text;
                self.mark_interrupt(anm, slot, 2);
                true
            }
            OP_TEXT_LINE_ALTERNATING => {
                let text = decode_message_text(&raw, payload);
                if self.alternating_line == 0 {
                    self.text_lines[0] = text;
                    self.text_lines[1] = " ".to_owned();
                    self.mark_interrupt(anm, GUI_MESSAGE_TEXT_LINE_0, 2);
                    self.mark_interrupt(anm, GUI_MESSAGE_TEXT_LINE_1, 3);
                    self.alternating_line = 1;
                } else {
                    self.text_lines[1] = text;
                    self.mark_interrupt(anm, GUI_MESSAGE_TEXT_LINE_1, 2);
                    self.alternating_line = 0;
                }
                true
            }
            OP_HIDE_TEXT_LINES => {
                self.mark_interrupt(anm, GUI_MESSAGE_TEXT_LINE_0, 3);
                self.mark_interrupt(anm, GUI_MESSAGE_TEXT_LINE_1, 3);
                true
            }
            OP_EVENT_18 => {
                if let Some(loaded) = stage_ui_anm {
                    let _ = anm.create_vm_variant0(loaded, 2, GUI_VM_RENDER_LAYER);
                }
                self.event18_requested = true;
                true
            }
            OP_ENEMY_NAME => {
                let script = match stage {
                    1 => 0x0d,
                    2 => 0x10,
                    3 => 0x14,
                    4 => 0x15,
                    5 => 0x0e,
                    6 => 0x23,
                    7 => 0x1d,
                    _ => 0x0d,
                };
                self.create_vm(anm, GUI_MESSAGE_ENEMY_NAME, enemy_anm, script);
                true
            }
            OP_COMPLETE_STAGE => {
                self.complete_stage_requested = true;
                true
            }
            OP_EVENT_21 => {
                self.event21_requested = true;
                true
            }
            OP_PLAYER_PORTRAIT_EXIT | OP_ENEMY_PORTRAIT_EXIT => {
                let slot = if ins.opcode == OP_PLAYER_PORTRAIT_EXIT {
                    GUI_MESSAGE_PLAYER_PORTRAIT
                } else {
                    GUI_MESSAGE_ENEMY_PORTRAIT
                };
                self.mark_interrupt(anm, slot, 7);
                true
            }
            _ => true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        anm: &mut AnmManager,
        front_anm: Option<LoadedId>,
        player_anm: Option<LoadedId>,
        enemy_anm: Option<LoadedId>,
        stage_ui_anm: Option<LoadedId>,
        stage: i32,
        character: i32,
        input_current: u16,
        input_edges: u16,
        sound_events: &mut Vec<i32>,
    ) -> bool {
        if self.input_cooldown > 0 {
            self.input_cooldown -= 1;
        }
        let raw = self.file.clone();
        let Some(current) = instruction_at(&raw, self.instruction_offset) else {
            self.finished = true;
            return true;
        };
        if self.flags & 1 != 0 && input_current & 0x100 != 0 {
            self.instruction_timer.set_current(current.time as i32);
        }
        let mut guard = 0;
        loop {
            guard += 1;
            if guard > 4096 {
                break;
            }
            let Some(ins) = instruction_at(&raw, self.instruction_offset) else {
                self.finished = true;
                break;
            };
            if self.instruction_timer.current < i32::from(ins.time) {
                break;
            }
            let advance = self.run_instruction(
                anm,
                ins,
                front_anm,
                player_anm,
                enemy_anm,
                stage_ui_anm,
                stage,
                character,
                input_current,
                input_edges,
                sound_events,
            );
            if ins.opcode == OP_END || self.finished {
                break;
            }
            if !advance {
                break;
            }
            self.instruction_offset = ins.next_offset();
        }
        self.instruction_timer.tick();
        self.finished
    }

    pub fn draw(&self, anm: &mut AnmManager, rec: &mut Recorder) {
        let color = Color::from_argb(self.text_colors[self.active_side as usize] | 0xff00_0000);
        for line in 0..2 {
            if self.text_lines[line].is_empty() {
                continue;
            }
            let id = self.vm_ids[GUI_MESSAGE_TEXT_LINE_0 + line];
            let (x, y) = anm
                .find_vm_slot(id)
                .and_then(|slot| anm.vms.get(slot))
                .map_or((self.text_positions[self.active_side as usize].x, 420.0), |slot| {
                    (
                        slot.vm.position.x + slot.vm.position_offset.x,
                        slot.vm.position.y + slot.vm.position_offset.y,
                    )
                });
            rec.draw_text(x, y, self.text_lines[line].clone(), color.to_bgra_bytes(), 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::timer::Timer;

    fn encoded_text(s: &str) -> Vec<u8> {
        let bytes = crate::formats::sjis::encode(s);
        let mut out = Vec::new();
        let mut key = 0x77u8;
        let mut inc = 7u8;
        for b in bytes.iter() {
            out.push(key ^ *b);
            key = key.wrapping_add(inc);
            inc = inc.wrapping_add(0x10);
        }
        out.push(key ^ 0);
        out
    }

    fn make_message(text: &str) -> Arc<Vec<u8>> {
        // Two entries: entry0 points to offset 16, entry1 to same.
        let mut raw = vec![0u8; 16];
        struct Entry {
            offset: i32,
        }
        let entries = [Entry { offset: 16 }, Entry { offset: 16 }];
        for (i, e) in entries.iter().enumerate() {
            raw[i * 8 + 4..i * 8 + 8].copy_from_slice(&e.offset.to_le_bytes());
        }
        let encoded = encoded_text(text);
        // text line 0: time 0, opcode14, len
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.push(OP_TEXT_LINE_0);
        raw.push(encoded.len() as u8);
        raw.extend_from_slice(&encoded);
        // wait 0 frames (passes immediately), then end
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.push(OP_WAIT);
        raw.push(4);
        raw.extend_from_slice(&0i32.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.push(OP_END);
        raw.push(0);
        Arc::new(raw)
    }

    #[test]
    fn hide_portrait_ops_clear_their_vm_slots() {
        let raw = make_message("x");
        let mut anm = AnmManager::new();
        let mut dialogue = Dialogue::open(raw, 0, &mut anm, None, None, None, None, None, 3, 0);
        dialogue.vm_ids[GUI_MESSAGE_PLAYER_PORTRAIT] = 11;
        dialogue.vm_ids[GUI_MESSAGE_ENEMY_PORTRAIT] = 12;
        dialogue.vm_ids[GUI_MESSAGE_ENEMY_NAME] = 13;
        let mut sounds = Vec::new();
        let enemy_hide = MessageInstruction {
            offset: 0,
            time: 0,
            opcode: OP_HIDE_ENEMY_PORTRAIT,
            payload_size: 0,
        };
        dialogue.run_instruction(
            &mut anm,
            enemy_hide,
            None,
            None,
            None,
            None,
            3,
            0,
            0,
            0,
            &mut sounds,
        );
        assert_eq!(dialogue.vm_ids[GUI_MESSAGE_ENEMY_PORTRAIT], 0);
        assert_eq!(dialogue.vm_ids[GUI_MESSAGE_ENEMY_NAME], 13);
        let player_hide = MessageInstruction {
            offset: 0,
            time: 0,
            opcode: OP_HIDE_PLAYER_PORTRAIT,
            payload_size: 0,
        };
        dialogue.run_instruction(
            &mut anm,
            player_hide,
            None,
            None,
            None,
            None,
            3,
            0,
            0,
            0,
            &mut sounds,
        );
        assert_eq!(dialogue.vm_ids[GUI_MESSAGE_PLAYER_PORTRAIT], 0);
    }

    #[test]
    fn text_decode_and_entry_offsets() {
        let raw = make_message("こんにちは");
        assert_eq!(message_entry_offset(&raw, 0), Some(16));
        assert_eq!(message_entry_offset(&raw, 1), Some(16));
        assert_eq!(decode_message_text(&raw, 20), "こんにちは");
    }

    #[test]
    fn dialogue_runs_text_wait_and_end_sequence() {
        let raw = make_message("テスト");
        let mut anm = AnmManager::new();
        let mut dialogue = Dialogue::open(raw, 0, &mut anm, None, None, None, None, None, 1, 0);
        let mut sounds = Vec::new();
        // Process text line (time 0), then wait completes and end closes.
        let finished = dialogue.update(
            &mut anm,
            None,
            None,
            None,
            None,
            1,
            0,
            0,
            0,
            &mut sounds,
        );
        assert!(finished);
        assert_eq!(dialogue.text_lines[0], "テスト");
        assert_eq!(dialogue.text_lines[1], "");
        assert_eq!(sounds, vec![0]);
        // Timers remain initialized.
        let mut timer = Timer::new();
        timer.set_current(0);
        assert_eq!(dialogue.instruction_timer.previous, 0);
    }

    #[test]
    fn skippable_wait_stays_open_until_input() {
        // Rebuild message directly: text line then wait 20 then end.
        let encoded = encoded_text("待機");
        let mut data = vec![0u8; 16];
        data[4..8].copy_from_slice(&16i32.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        data.push(OP_TEXT_LINE_0);
        data.push(encoded.len() as u8);
        data.extend_from_slice(&encoded);
        data.extend_from_slice(&0u16.to_le_bytes());
        data.push(OP_WAIT);
        data.push(4);
        data.extend_from_slice(&20i32.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        data.push(OP_END);
        data.push(0);
        let mut anm = AnmManager::new();
        let mut dialogue = Dialogue::open(Arc::new(data), 0, &mut anm, None, None, None, None, None, 1, 0);
        let mut sounds = Vec::new();
        assert!(!dialogue.update(&mut anm, None, None, None, None, 1, 0, 0, 0, &mut sounds));
        assert_eq!(dialogue.text_lines[0], "待機");
        assert_eq!(dialogue.wait_timer.current, 19);
        assert!(!dialogue.update(&mut anm, None, None, None, None, 1, 0, 0, 0, &mut sounds));
        assert_eq!(dialogue.wait_timer.current, 18);
    }

    #[test]
    fn complete_stage_and_event_flags_are_reported() {
        let mut raw = vec![0u8; 16];
        raw[4..8].copy_from_slice(&16i32.to_le_bytes());
        for opcode in [OP_EVENT_18, OP_EVENT_21, OP_COMPLETE_STAGE, OP_END] {
            raw.extend_from_slice(&0u16.to_le_bytes());
            raw.push(opcode);
            raw.push(0);
        }
        let mut anm = AnmManager::new();
        let mut dialogue =
            Dialogue::open(Arc::new(raw), 0, &mut anm, None, None, None, None, None, 6, 1);
        let mut sounds = Vec::new();
        assert!(dialogue.update(&mut anm, None, None, None, None, 6, 1, 0, 0, &mut sounds));
        assert!(dialogue.event18_requested);
        assert!(dialogue.event21_requested);
        assert!(dialogue.complete_stage_requested);
        assert!(sounds.is_empty());
    }
}
