//! TH10 result/pause menu state machine (`FrontEnd.cpp` result controller,
//! `ResultMenuLifecycle.cpp`, `ResultMenuCleanup.cpp`, and the recovered
//! `Results*.cpp` behavior).
//!
//! The controller owns the post-game result flow (score registration, ranking
//! name entry, replay slot selection/naming, save choice) and the in-game
//! pause menu (resume/return/quit confirmation). VM creation, audio, replay
//! I/O and screen transitions go through [`ResultHost`]; score/statistics
//! edits are applied directly to [`crate::formats::score::Statistics`].

use crate::core::frontend::FrontEndCursor;
use crate::core::game_state::GameScoreState;
use crate::core::input::{
    FRONT_END_INPUT_CANCEL, FRONT_END_INPUT_CONFIRM, FRONT_END_INPUT_DOWN, FRONT_END_INPUT_LEFT,
    FRONT_END_INPUT_RIGHT, FRONT_END_INPUT_UP, InputBinding,
};
use crate::core::timer::{Timer, anm_game_speed, set_anm_game_speed};
use crate::core::types::Float3;
use crate::formats::replay::DataHeader;
use crate::formats::score::Statistics;

pub const RESULT_ALPHABET: &str =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+-=.,!?@:;[]()_/{}|~^#$%&*   ";
pub const RESULT_SCORE_NAME_OFFSET: usize = 0x1d878;
pub const RESULT_STAGE_SCORE_OFFSET: usize = 0x4dc;
pub const RESULT_SCORE_FORMAT_OFFSET: usize = 0x1d8a3;
pub const RESULT_COLOR_SELECTED: u32 = 0xffff_ff00;
pub const RESULT_COLOR_NORMAL: u32 = 0xff80_8080;
pub const RESULT_COLOR_WHITE: u32 = 0xffff_ffff;

pub const REPLAY_CHARACTER_NAMES: [&str; 6] = [
    "ReimuA ", "ReimuB ", "ReimuC ", "MarisaA", "MarisaB", "MarisaC",
];
pub const RESULT_DIFFICULTY_SHORT_NAMES: [&str; 5] = ["E", "N", "H", "L", "X"];
pub const REPLAY_COMPLETION_NAMES: [&str; 10] = [
    "tst", "St1", "St2", "St3", "St4", "St5", "St6", "Ex ", "All", "ExA",
];
pub const FRONT_END_STAGE_NAMES: [&str; 10] = [
    "test   ", "Stage 1", "Stage 2", "Stage 3", "Stage 4", "Stage 5", "Stage 6",
    "Extra  ", "Clear  ", "ExClear",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultVmResource {
    Capture,
    Front,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayStagePreview {
    pub score: u32,
    pub unknown_1b4: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReplayPreview {
    pub header: DataHeader,
    pub path: String,
    pub stage_headers: [Option<ReplayStagePreview>; 8],
}

impl ReplayPreview {
    pub fn from_archive(path: &str, raw: &[u8]) -> Option<Self> {
        let replay = crate::formats::replay::Replay::parse(raw).ok()?;
        let mut stage_headers: [Option<ReplayStagePreview>; 8] = [None; 8];
        for stage in &replay.stages {
            let index = stage.header.stage_index;
            if (0..8).contains(&index) {
                stage_headers[index as usize] = Some(ReplayStagePreview {
                    score: stage.header.score,
                    unknown_1b4: stage.header.unknown_1b4,
                });
            }
        }
        Some(Self {
            header: replay.data,
            path: path.to_owned(),
            stage_headers,
        })
    }

    pub fn from_header(header: DataHeader) -> Self {
        Self {
            header,
            path: String::new(),
            stage_headers: [None; 8],
        }
    }

    pub fn has_stage(&self, stage: usize) -> bool {
        stage < 8 && self.stage_headers[stage].is_some()
    }
}

pub trait ResultHost {
    fn sound(&mut self, id: i32);
    fn music_command(&mut self, command: &str, opcode: i32, arg: i32);
    fn result_music(&mut self);
    fn create_vm(
        &mut self,
        resource: ResultVmResource,
        script: i32,
        variant: u32,
        layer: u32,
    ) -> u32;
    fn interrupt(&mut self, vm_id: u32, interrupt: i16);
    fn pending_three(&mut self, vm_id: u32);
    fn pending_six(&mut self, vm_id: u32);
    fn interrupt_child(&mut self, parent_vm_id: u32, script: i32, interrupt: i16);
    fn delete_child(&mut self, parent_vm_id: u32, script: i32);
    fn set_vm_enabled(&mut self, vm_id: u32, enabled: bool);
    fn mark_for_deletion(&mut self, vm_id: u32);
    fn request_capture(&mut self, vm_id: u32, x: i32, y: i32, width: i32, height: i32);
    fn load_replay(&mut self, filename: &str) -> Option<ReplayPreview>;
    fn save_replay(&mut self, filename: &str, name: &str) -> Option<ReplayPreview>;
    fn delete_replay(&mut self, preview: &ReplayPreview);
    fn set_score_display(&mut self, score: i32);
    fn set_controller_pause(&mut self, active: bool);
    fn select_screen(&mut self, screen: i32);
    fn set_next_game_mode(&mut self, mode: i32);
    fn set_game_transition_state(&mut self, state: i32);
    fn timestamp_now(&mut self) -> i32;
    fn stamp_active_replay(&mut self, completion_state: i32, timestamp: i32);
}

/// Global values read by the result controller from the game/front-end.
#[derive(Clone, Debug)]
pub struct ResultContext {
    pub selected_stage: i32,
    pub selected_stage_mirror: i32,
    pub runtime_flags: u32,
    pub config_flags: u32,
    pub supervisor_flags: u32,
    pub manager_init_mode: i32,
    pub manager_timer: i32,
    pub manager_update_active: bool,
    pub manager_chain_active: bool,
    pub replay_mode: i32,
    pub startup_score_suffix: i8,
    pub slowdown_rate: f32,
}

impl Default for ResultContext {
    fn default() -> Self {
        Self {
            selected_stage: 1,
            selected_stage_mirror: 1,
            runtime_flags: 0,
            config_flags: 0,
            supervisor_flags: 0,
            manager_init_mode: 0,
            manager_timer: 0,
            manager_update_active: true,
            manager_chain_active: true,
            replay_mode: 0,
            startup_score_suffix: 0,
            slowdown_rate: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResultTextRow {
    pub position: Float3,
    pub color: u32,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct ResultMenu {
    pub flags: u32,
    pub state: i32,
    pub timer: Timer,
    pub cursor: FrontEndCursor,
    pub keyboard: FrontEndCursor,
    pub main_vm: u32,
    pub secondary_vm: u32,
    pub auxiliary_vm: u32,
    pub name_index: i32,
    pub completed: i32,
    pub score_unavailable: i32,
    pub replay_files: Vec<Option<ReplayPreview>>,
    pub name: [u8; 9],
    pub saved_speed: f32,
}

impl Default for ResultMenu {
    fn default() -> Self {
        Self::new()
    }
}

impl ResultMenu {
    pub fn new() -> Self {
        Self {
            flags: 2,
            state: 0,
            timer: Timer::new(),
            cursor: FrontEndCursor::default(),
            keyboard: FrontEndCursor::default(),
            main_vm: 0,
            secondary_vm: 0,
            auxiliary_vm: 0,
            name_index: 0,
            completed: 0,
            score_unavailable: 0,
            replay_files: (0..25).map(|_| None).collect(),
            name: [0; 9],
            saved_speed: 1.0,
        }
    }

    pub fn cleanup<H: ResultHost>(&mut self, host: &mut H) {
        for preview in self.replay_files.iter_mut() {
            if let Some(preview) = preview.take() {
                host.delete_replay(&preview);
            }
        }
        if self.auxiliary_vm != 0 {
            host.mark_for_deletion(self.auxiliary_vm);
            self.auxiliary_vm = 0;
        }
    }

    fn reset_timer(&mut self) {
        self.timer.set_current(0);
    }

    pub fn name_string(&self) -> String {
        let end = self
            .name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.name.len());
        String::from_utf8_lossy(&self.name[..end]).into_owned()
    }

    fn copy_name_from_profile(stats: &Statistics) -> [u8; 9] {
        let mut name = [0u8; 9];
        for (i, slot) in name.iter_mut().enumerate() {
            let byte = stats.profile_byte(RESULT_SCORE_NAME_OFFSET + i);
            *slot = byte;
            if byte == 0 {
                break;
            }
        }
        name[8] = 0;
        name
    }

    fn write_profile_string(stats: &mut Statistics, offset: usize, text: &[u8]) {
        let len = text.iter().position(|&b| b == 0).unwrap_or(text.len()).min(9);
        let mut bytes = [0u8; 9];
        bytes[..len].copy_from_slice(&text[..len]);
        for (i, byte) in bytes.iter().enumerate() {
            stats.set_profile_byte(offset + i, *byte);
        }
    }

    fn record_name_slice(slot: &crate::formats::score::RankScoreSlot) -> String {
        let mut bytes = Vec::new();
        for byte in slot.player_name.iter().copied().chain(std::iter::once(slot.reserved_0f)) {
            if byte == 0 {
                break;
            }
            bytes.push(byte);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    pub fn synchronize_score(&self, game_state: &mut GameScoreState, host: &mut impl ResultHost) {
        host.set_score_display(game_state.score);
        if game_state.unknown00 < game_state.score {
            game_state.unknown00 = game_state.score;
        }
    }

    pub fn open_pause<H: ResultHost>(&mut self, host: &mut H, ctx: &ResultContext) {
        self.state = 1;
        self.reset_timer();
        host.set_controller_pause(true);
        let secondary = host.create_vm(ResultVmResource::Capture, 0, 1, 15);
        self.secondary_vm = secondary;
        host.request_capture(secondary, 32, 16, 384, 448);
        let main = host.create_vm(ResultVmResource::Front, 121, 1, 15);
        self.main_vm = main;
        host.pending_three(main);
        host.sound(32);
        host.music_command("Pause", 6, 0);
        if ctx.manager_init_mode != 0 {
            host.delete_child(main, 117);
        }
        self.saved_speed = anm_game_speed();
        set_anm_game_speed(1.0);
    }

    fn enter_result<H: ResultHost>(
        &mut self,
        clear: bool,
        host: &mut H,
        stats: &mut Statistics,
        ctx: &ResultContext,
    ) {
        if ctx.manager_init_mode == 1 {
            let state = if ctx.config_flags & 0x1000 != 0 { 2 } else { 4 };
            host.set_game_transition_state(state);
            return;
        }
        self.state = 6;
        self.reset_timer();
        host.set_controller_pause(true);
        let secondary = host.create_vm(ResultVmResource::Capture, 0, 1, 15);
        self.secondary_vm = secondary;
        host.request_capture(secondary, 32, 16, 384, 448);
        let script = if clear { 129 } else { 128 };
        self.main_vm = host.create_vm(ResultVmResource::Front, script, 1, 15);
        host.result_music();
        if ctx.supervisor_flags & 0x10 != 0 {
            host.music_command("dummy", 4, 0);
        }
        host.music_command("dummy", 2, 0);
        stats.set_profile_byte(RESULT_SCORE_FORMAT_OFFSET, 1);
        self.completed = i32::from(clear);
        self.saved_speed = anm_game_speed();
        set_anm_game_speed(1.0);
    }

    pub fn open_game_over<H: ResultHost>(
        &mut self,
        host: &mut H,
        stats: &mut Statistics,
        ctx: &ResultContext,
    ) {
        self.enter_result(false, host, stats, ctx);
    }

    pub fn complete_stage_transition<H: ResultHost>(
        &mut self,
        host: &mut H,
        stats: &mut Statistics,
        ctx: &ResultContext,
    ) {
        self.enter_result(true, host, stats, ctx);
    }

    pub fn resume<H: ResultHost>(&mut self, host: &mut H) {
        host.set_controller_pause(false);
        host.music_command("UnPause", 7, 0);
        if self.auxiliary_vm != 0 {
            host.mark_for_deletion(self.auxiliary_vm);
            self.auxiliary_vm = 0;
        }
        set_anm_game_speed(self.saved_speed);
    }

    pub fn close<H: ResultHost>(&mut self, host: &mut H) {
        self.state = 13;
        self.reset_timer();
        host.interrupt(self.secondary_vm, 1);
        host.interrupt(self.main_vm, 1);
        set_anm_game_speed(self.saved_speed);
    }

    fn enter_save_choice<H: ResultHost>(&mut self, selection: i32, host: &mut H) {
        self.state = 8;
        self.cursor.count = 3;
        self.cursor.wraps = 1;
        self.cursor.select(selection);
        host.pending_three(self.main_vm);
        host.interrupt(self.main_vm, self.cursor.current as i16 + 7);
    }

    fn initialize_name<H: ResultHost>(
        &mut self,
        host: &mut H,
        stats: &Statistics,
        for_replay: bool,
        ctx: &ResultContext,
    ) {
        self.keyboard.select(0);
        self.keyboard.count = RESULT_ALPHABET.len() as i32;
        self.keyboard.wraps = 1;
        if for_replay {
            let completion = if self.completed != 0 && ctx.runtime_flags & 0x10 == 0 {
                8
            } else {
                ctx.selected_stage
            };
            let timestamp = host.timestamp_now();
            host.stamp_active_replay(completion, timestamp);
        }
        self.name = Self::copy_name_from_profile(stats);
        self.name_index = 0;
        if self.name_string() != "        " {
            self.keyboard.move_by(-1);
        }
        let mut length = 8i32;
        while length > 0 && self.name[(length - 1) as usize] == b' ' {
            length -= 1;
        }
        self.name_index = length;
    }

    fn prepare_score<H: ResultHost>(
        &mut self,
        host: &mut H,
        stats: &mut Statistics,
        game_state: &GameScoreState,
        ctx: &mut ResultContext,
    ) {
        let temporary_extra = ctx.selected_stage == 7 && self.completed != 0;
        if temporary_extra {
            ctx.selected_stage = 8;
            ctx.selected_stage_mirror = 8;
        }
        let shot = (game_state.character.clamp(0, 1) * 3 + game_state.shot_type.clamp(0, 2))
            as usize;
        let difficulty = game_state.difficulty.clamp(0, 4) as usize;
        let timestamp = host.timestamp_now();
        let row = Self::front_end_insert_score(
            stats,
            shot,
            difficulty,
            game_state.score,
            ctx.selected_stage,
            ctx.startup_score_suffix,
            timestamp,
            ctx.slowdown_rate,
        );
        if temporary_extra {
            ctx.selected_stage = 7;
            ctx.selected_stage_mirror = 7;
        }
        if row >= 0 {
            self.cursor.count = 25;
            self.cursor.wraps = 1;
            self.cursor.select(row);
            self.initialize_name(host, stats, false, ctx);
            self.score_unavailable = 0;
        } else {
            self.score_unavailable = 1;
        }
    }

    /// `FrontEndInsertScore`: inserts the score ahead of equal scores in the
    /// shot's profile table for the active difficulty, returning the row or -1.
    #[allow(clippy::too_many_arguments)]
    pub fn front_end_insert_score(
        stats: &mut Statistics,
        shot: usize,
        difficulty: usize,
        score: i32,
        stage_index: i32,
        score_suffix: i8,
        timestamp: i32,
        slowdown_rate: f32,
    ) -> i32 {
        let Some(record) = stats.records.get_mut(shot) else {
            return -1;
        };
        let Some(slots) = record.rank_scores.get_mut(difficulty) else {
            return -1;
        };
        let mut row = 0usize;
        while row < 10 {
            if slots[row].score <= score {
                break;
            }
            row += 1;
        }
        if row >= 10 {
            return -1;
        }
        for index in (row + 1..10).rev() {
            slots[index] = slots[index - 1].clone();
        }
        let slot = &mut slots[row];
        slot.score = score;
        slot.active = stage_index as u8;
        slot.status = score_suffix as u8;
        slot.player_name[..8].copy_from_slice(b"        ");
        slot.player_name[8] = 0;
        slot.extra = timestamp as u32;
        slot.padding = slowdown_rate.to_bits();
        row as i32
    }

    fn move_keyboard<H: ResultHost>(&mut self, input: &InputBinding, host: &mut H) {
        self.keyboard.previous = self.keyboard.current;
        if input.is_repeated(FRONT_END_INPUT_UP) {
            self.keyboard.move_by(-13);
        }
        if input.is_repeated(FRONT_END_INPUT_DOWN) {
            self.keyboard.move_by(13);
        }
        if input.is_repeated(FRONT_END_INPUT_LEFT) {
            if self.keyboard.current % 13 != 0 {
                self.keyboard.move_by(-1);
            } else {
                self.keyboard.move_by(12);
            }
        }
        if input.is_repeated(FRONT_END_INPUT_RIGHT) {
            if self.keyboard.current % 13 != 12 {
                self.keyboard.move_by(1);
            } else {
                self.keyboard.move_by(-12);
            }
        }
        if self.keyboard.previous != self.keyboard.current {
            host.sound(12);
        }
    }

    fn write_name_character(&mut self, value: u8) {
        let alphabet_len = RESULT_ALPHABET.len() as i32;
        if self.name_index < 8 {
            self.name[self.name_index as usize] = value;
            self.name_index += 1;
            if self.name_index >= 8 {
                self.keyboard.select(alphabet_len - 1);
            }
        } else {
            self.name[(self.name_index - 1) as usize] = value;
        }
    }

    /// Returns true when the caller should stop processing the rest of the
    /// current update (replay backspace/accept and empty score backspace).
    #[allow(clippy::too_many_arguments)]
    fn enter_character<H: ResultHost>(
        &mut self,
        replay: bool,
        host: &mut H,
        stats: &mut Statistics,
        game_state: &GameScoreState,
        ctx: &ResultContext,
    ) -> bool {
        let length = RESULT_ALPHABET.len() as i32;
        let key = self.keyboard.current;
        if key < length - 3 {
            let value = RESULT_ALPHABET.as_bytes()[key as usize];
            self.write_name_character(value);
        } else if key == length - 3 {
            self.write_name_character(b' ');
        } else if key == length - 2 {
            if self.name_index == 0 {
                return true;
            }
            self.name_index -= 1;
            self.name[self.name_index as usize] = b' ';
            if replay {
                host.sound(11);
                return true;
            }
        } else if key == length - 1 {
            if replay {
                host.sound(44);
                let filename = replay_filename(self.cursor.current + 1);
                let slot = self.cursor.current.clamp(0, 24) as usize;
                if let Some(preview) = self.replay_files[slot].take() {
                    host.delete_replay(&preview);
                }
                let name = self.name_string();
                self.replay_files[slot] = host.save_replay(&filename, &name);
                self.state = 10;
                self.reset_timer();
                Self::write_profile_string(stats, RESULT_SCORE_NAME_OFFSET, &self.name);
                return true;
            }
            let shot = (game_state.character.clamp(0, 1) * 3
                + game_state.shot_type.clamp(0, 2)) as usize;
            let difficulty = game_state.difficulty.clamp(0, 4) as usize;
            let row = self.cursor.current.clamp(0, 9) as usize;
            if let Some(record) = stats.records.get_mut(shot)
                && let Some(slots) = record.rank_scores.get_mut(difficulty)
                && let Some(slot) = slots.get_mut(row)
            {
                let len = self
                    .name
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(8)
                    .min(8);
                for (i, byte) in slot.player_name.iter_mut().enumerate() {
                    if i < len {
                        *byte = self.name[i];
                    } else if i == len {
                        *byte = 0;
                        break;
                    }
                }
            }
            Self::write_profile_string(stats, RESULT_SCORE_NAME_OFFSET, &self.name);
            host.set_vm_enabled(self.main_vm, true);
            self.enter_save_choice(0, host);
        }
        host.sound(10);
        let _ = ctx;
        false
    }

    fn update_pause<H: ResultHost>(
        &mut self,
        input: &InputBinding,
        host: &mut H,
        ctx: &ResultContext,
    ) {
        match self.state {
            1 => {
                if self.timer.current >= 10 {
                    self.state = 2;
                    self.cursor.count = if ctx.replay_mode != 0 { 2 } else { 3 };
                    self.cursor.wraps = 1;
                    self.cursor.select(0);
                    host.interrupt(self.main_vm, self.cursor.current as i16 + 7);
                }
                return;
            }
            2 => {
                self.cursor.previous = self.cursor.current;
                if input.is_repeated(FRONT_END_INPUT_UP) {
                    self.cursor.move_by(-1);
                }
                if input.is_repeated(FRONT_END_INPUT_DOWN) {
                    self.cursor.move_by(1);
                }
                if self.cursor.previous != self.cursor.current {
                    host.interrupt(self.main_vm, self.cursor.current as i16 + 7);
                    host.sound(12);
                }
                if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    host.sound(10);
                    match self.cursor.current {
                        2 => {
                            host.interrupt_child(self.main_vm, 117, 6);
                            self.state = 4;
                        }
                        1 => {
                            host.interrupt_child(self.main_vm, 116, 6);
                            self.state = if ctx.replay_mode != 0 { 3 } else { 4 };
                        }
                        0 => {
                            host.interrupt(self.secondary_vm, 1);
                            host.interrupt(self.main_vm, 1);
                            host.interrupt(self.auxiliary_vm, 1);
                            self.state = 3;
                        }
                        _ => {}
                    }
                    self.reset_timer();
                }
                if input.pressed & 0x4000 != 0 {
                    host.sound(10);
                    host.interrupt_child(self.main_vm, 117, 6);
                    self.state = 3;
                    self.reset_timer();
                    self.cursor.select(2);
                    host.interrupt(self.secondary_vm, 1);
                }
                if input.pressed & 0x200 != 0 {
                    host.sound(10);
                    host.interrupt_child(self.main_vm, 116, 6);
                    self.state = 3;
                    self.reset_timer();
                    self.cursor.select(1);
                }
            }
            3 => {
                if self.timer.current >= 12 {
                    self.state = 0;
                    match self.cursor.current {
                        0 => self.resume(host),
                        1 => {
                            host.interrupt(self.secondary_vm, 1);
                            host.interrupt(self.main_vm, 1);
                            host.select_screen(4);
                        }
                        2 => {
                            host.interrupt(self.main_vm, 1);
                            host.set_game_transition_state(10);
                        }
                        _ => {}
                    }
                }
                return;
            }
            4 => {
                if self.timer.current < 20 {
                    return;
                }
                if self.timer.current == 20 {
                    self.cursor.push();
                    self.cursor.count = 2;
                    self.cursor.wraps = 1;
                    self.cursor.select(1);
                    host.interrupt(self.main_vm, 14);
                }
                if self.timer.current < 30 {
                    return;
                }
                if self.timer.current == 30 {
                    host.interrupt(self.main_vm, self.cursor.current as i16 + 15);
                }
                self.cursor.previous = self.cursor.current;
                if input.is_repeated(FRONT_END_INPUT_UP) {
                    self.cursor.move_by(-1);
                }
                if input.is_repeated(FRONT_END_INPUT_DOWN) {
                    self.cursor.move_by(1);
                }
                if self.cursor.previous != self.cursor.current {
                    host.interrupt(self.main_vm, self.cursor.current as i16 + 15);
                    host.sound(12);
                }
                if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    host.sound(10);
                    match self.cursor.current {
                        1 => {
                            host.interrupt_child(self.main_vm, 120, 6);
                            self.state = 5;
                        }
                        0 => {
                            host.interrupt_child(self.main_vm, 119, 6);
                            self.state = 5;
                        }
                        _ => {}
                    }
                    self.reset_timer();
                }
            }
            5 => {
                if self.timer.current < 20 {
                    return;
                }
                if self.cursor.current == 0 {
                    host.interrupt(self.secondary_vm, 1);
                    host.interrupt(self.main_vm, 1);
                    self.state = 3;
                    self.cursor.pop();
                } else if self.cursor.current == 1 {
                    self.cursor.pop();
                    host.interrupt(self.main_vm, self.cursor.current as i16 + 7);
                    self.state = 2;
                }
                self.reset_timer();
                return;
            }
            _ => return,
        }
        if input.pressed & 8 != 0 {
            self.cursor.select(0);
            host.interrupt(self.secondary_vm, 1);
            host.interrupt(self.main_vm, 1);
            host.interrupt(self.auxiliary_vm, 1);
            self.state = 3;
            self.reset_timer();
        }
    }

    fn update_results<H: ResultHost>(
        &mut self,
        input: &InputBinding,
        host: &mut H,
        stats: &mut Statistics,
        game_state: &mut GameScoreState,
        ctx: &mut ResultContext,
    ) {
        match self.state {
            6 => {
                if self.timer.current >= 10 && input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    host.sound(10);
                    self.state = 7;
                    host.interrupt(self.main_vm, 2);
                    self.reset_timer();
                }
            }
            7 => {
                if self.timer.current < 10 {
                    return;
                }
                self.synchronize_score(game_state, host);
                if ctx.runtime_flags & 0x10 != 0 {
                    let shot = (game_state.character.clamp(0, 1) * 3
                        + game_state.shot_type.clamp(0, 2)) as usize;
                    let stage = ctx.selected_stage.clamp(0, 7) as usize;
                    let difficulty = game_state.difficulty.clamp(0, 4) as usize;
                    let offset = shot * crate::formats::score::RECORD_SIZE
                        + RESULT_STAGE_SCORE_OFFSET
                        + (stage + difficulty * 6) * 8;
                    if stats.profile_i32(offset) < game_state.score {
                        stats.set_profile_i32(offset, game_state.score);
                    }
                    self.enter_save_choice(2, host);
                    return;
                }
                self.prepare_score(host, stats, game_state, ctx);
                self.reset_timer();
                if self.score_unavailable == 0 {
                    self.state = 12;
                    host.set_vm_enabled(self.main_vm, false);
                    return;
                }
                self.enter_save_choice(2, host);
            }
            8 => {
                self.cursor.previous = self.cursor.current;
                if input.pressed & FRONT_END_INPUT_UP != 0 || input.repeated & FRONT_END_INPUT_UP != 0
                {
                    self.cursor.move_by(-1);
                }
                if input.pressed & FRONT_END_INPUT_DOWN != 0
                    || input.repeated & FRONT_END_INPUT_DOWN != 0
                {
                    self.cursor.move_by(1);
                }
                if self.cursor.previous != self.cursor.current {
                    host.interrupt(self.main_vm, self.cursor.current as i16 + 7);
                    host.sound(12);
                }
                if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    let choice = self.cursor.current;
                    host.pending_six(0);
                    host.interrupt_child(self.main_vm, choice + 124, 6);
                    host.sound(10);
                    self.state = 13;
                    self.reset_timer();
                    self.synchronize_score(game_state, host);
                    match self.cursor.current {
                        1 => {
                            self.state = 10;
                            self.reset_timer();
                            host.set_vm_enabled(self.main_vm, false);
                            self.cursor.push();
                            self.cursor.count = 25;
                            self.cursor.wraps = 1;
                            self.cursor.select(0);
                            for slot in 1..=25 {
                                let filename = replay_filename(slot);
                                self.replay_files[(slot - 1) as usize] =
                                    host.load_replay(&filename);
                            }
                        }
                        2 => {
                            self.state = 13;
                            self.reset_timer();
                            host.sound(10);
                        }
                        _ => {}
                    }
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    host.sound(11);
                    if self.cursor.current != 2 {
                        self.cursor.select(2);
                        host.interrupt(self.main_vm, self.cursor.current as i16 + 7);
                    }
                }
            }
            10 => {
                if self.timer.current < 10 {
                    return;
                }
                self.cursor.previous = self.cursor.current;
                if input.is_repeated(FRONT_END_INPUT_UP) {
                    self.cursor.move_by(-1);
                }
                if input.is_repeated(FRONT_END_INPUT_DOWN) {
                    self.cursor.move_by(1);
                }
                if self.cursor.previous != self.cursor.current {
                    host.sound(12);
                }
                if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    self.state = 11;
                    self.reset_timer();
                    self.initialize_name(host, stats, true, ctx);
                    host.sound(10);
                    return;
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    self.state = 8;
                    self.reset_timer();
                    host.set_vm_enabled(self.main_vm, true);
                    self.cursor.pop();
                    self.cursor.count = 3;
                    self.cursor.wraps = 1;
                    host.interrupt(self.main_vm, self.cursor.current as i16 + 7);
                    for preview in self.replay_files.iter_mut() {
                        if let Some(preview) = preview.take() {
                            host.delete_replay(&preview);
                        }
                    }
                    self.state = 8;
                    self.reset_timer();
                    host.sound(11);
                }
            }
            11 => {
                if self.timer.current < 10 {
                    return;
                }
                self.move_keyboard(input, host);
                if input.pressed & FRONT_END_INPUT_CONFIRM != 0
                    && self.enter_character(true, host, stats, game_state, ctx)
                {
                    return;
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    host.sound(11);
                    if self.name_index != 0 {
                        self.name_index -= 1;
                        self.name[self.name_index as usize] = b' ';
                        return;
                    }
                    self.state = 10;
                    self.reset_timer();
                }
            }
            12 => {
                if self.timer.current < 10 {
                    return;
                }
                if self.score_unavailable == 0 {
                    self.move_keyboard(input, host);
                }
                if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    if self.score_unavailable == 0 {
                        if self.enter_character(false, host, stats, game_state, ctx) {
                            return;
                        }
                    } else {
                        host.set_vm_enabled(self.main_vm, true);
                        self.enter_save_choice(0, host);
                    }
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    if self.cursor.current >= 0 {
                        if self.name_index != 0 {
                            host.sound(11);
                            self.name_index -= 1;
                            self.name[self.name_index as usize] = b' ';
                        }
                    } else {
                        self.state = 8;
                        self.cursor.count = 3;
                        self.cursor.select(0);
                        self.reset_timer();
                        host.sound(10);
                    }
                }
            }
            13 => {
                if self.timer.current >= 12 {
                    self.close(host);
                    self.state = 21;
                    match self.cursor.current {
                        0 => host.set_game_transition_state(if self.completed != 0 { 10 } else { 13 }),
                        1 | 2 => host.set_next_game_mode(4),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    /// `ResultMenuUpdate`: always returns 1 and ticks the controller timer at
    /// unit or scaled game speed according to the global ANM speed.
    #[allow(clippy::too_many_arguments)]
    pub fn update<H: ResultHost>(
        &mut self,
        input: &InputBinding,
        host: &mut H,
        stats: &mut Statistics,
        game_state: &mut GameScoreState,
        ctx: &mut ResultContext,
    ) -> i32 {
        match self.state {
            0 => {
                if ctx.runtime_flags & 0x20 == 0
                    && (input.pressed & 8 != 0 || ctx.config_flags & 0x10 != 0)
                    && ctx.manager_update_active
                    && ctx.manager_chain_active
                    && ctx.manager_timer >= 30
                {
                    self.open_pause(host, ctx);
                }
            }
            1..=5 => self.update_pause(input, host, ctx),
            6..=13 => self.update_results(input, host, stats, game_state, ctx),
            _ => {}
        }
        self.timer.previous = self.timer.current;
        self.timer.tick();
        1
    }

    fn draw_name_row(&self, mut position: Float3, out: &mut Vec<ResultTextRow>) {
        out.push(ResultTextRow {
            position,
            color: RESULT_COLOR_WHITE,
            text: self.name_string(),
        });
        position.x += self.name_index as f32 * 9.0;
        if self.name_index == 8 {
            position.x -= 9.0;
        }
        out.push(ResultTextRow {
            position,
            color: RESULT_COLOR_SELECTED,
            text: "_".to_owned(),
        });
        let length = RESULT_ALPHABET.len();
        let mut cursor = Float3::new(112.0, 320.0, 0.0);
        for index in 0..length {
            let color = if self.keyboard.current == index as i32 {
                RESULT_COLOR_SELECTED
            } else {
                RESULT_COLOR_NORMAL
            };
            let glyph = if index < length - 3 {
                RESULT_ALPHABET.as_bytes()[index] as char
            } else if index == length - 3 {
                ' '
            } else if index == length - 2 {
                '<'
            } else {
                '>'
            };
            out.push(ResultTextRow {
                position: cursor,
                color,
                text: glyph.to_string(),
            });
            if index % 13 == 12 {
                cursor.x = 112.0;
                cursor.y += 16.0;
            } else {
                cursor.x += 18.0;
            }
        }
    }

    /// `ResultMenuDrawRows`: emits the ASCII rows for the active result state.
    /// The caller queues these with shadow text enabled (the original sets
    /// `g_AsciiManagerView->drawShadow = 1` for the whole pass).
    pub fn draw_rows(
        &self,
        ctx: &ResultContext,
        stats: &Statistics,
        game_state: &GameScoreState,
    ) -> Vec<ResultTextRow> {
        let mut out = Vec::new();
        match self.state {
            10 | 17 => {
                let mut position = Float3::new(48.0, 64.0, 0.0);
                for row in 0..25 {
                    let color = if self.cursor.current == row as i32 {
                        RESULT_COLOR_SELECTED
                    } else {
                        RESULT_COLOR_NORMAL
                    };
                    let text = if let Some(preview) = &self.replay_files[row] {
                        let data = &preview.header;
                        let (year, month, day) = timestamp_to_date_data(data.timestamp);
                        let character = data.character.clamp(0, 1);
                        let shot_type = data.shot_type.clamp(0, 2);
                        let difficulty = data.difficulty.clamp(0, 4);
                        let completion = data.completion_state.clamp(0, 9);
                        format!(
                            "No.{:02} {} {:02}/{:02}/{:02} {} {} {}",
                            row + 1,
                            data.name_string(),
                            year.rem_euclid(100),
                            month,
                            day,
                            REPLAY_CHARACTER_NAMES[(character * 3 + shot_type) as usize],
                            RESULT_DIFFICULTY_SHORT_NAMES[difficulty as usize],
                            REPLAY_COMPLETION_NAMES[completion as usize]
                        )
                    } else {
                        format!("No.{:02} -------- --/--/-- ------- - St-", row + 1)
                    };
                    out.push(ResultTextRow {
                        position,
                        color,
                        text,
                    });
                    position.y += 15.0;
                }
            }
            11 | 18 => {
                let selected = self.cursor.current;
                let mut position = Float3::new(102.0, 224.0, 0.0);
                if self.timer.current < 10 {
                    let settled = selected as f32 * 15.0 + 64.0;
                    position.y = settled
                        + (224.0 - settled) * self.timer.current as f32 * 0.1;
                }
                self.draw_name_row(position, &mut out);
                position.x = 48.0;
                let (name, timestamp, character, shot_type, difficulty) =
                    if let Some(preview) = self.replay_files.get(selected.max(0) as usize).and_then(|p| p.as_ref()) {
                        (
                            preview.header.name_string(),
                            preview.header.timestamp,
                            preview.header.character.clamp(0, 1),
                            preview.header.shot_type.clamp(0, 2),
                            preview.header.difficulty.clamp(0, 4),
                        )
                    } else {
                        (String::new(), 0, 0, 0, 0)
                    };
                let (year, month, day) = timestamp_to_date_data(timestamp);
                let completion = ctx.selected_stage.clamp(0, 9);
                out.push(ResultTextRow {
                    position,
                    color: RESULT_COLOR_WHITE,
                    text: format!(
                        "No.{:02}          {:02}/{:02}/{:02} {} {} {}",
                        selected + 1,
                        year.rem_euclid(100),
                        month,
                        day,
                        REPLAY_CHARACTER_NAMES[(character * 3 + shot_type) as usize],
                        RESULT_DIFFICULTY_SHORT_NAMES[difficulty as usize],
                        REPLAY_COMPLETION_NAMES[completion as usize]
                    ),
                });
                let _ = name;
            }
            12 | 19 => {
                let mut selected = self.cursor.current;
                out.push(ResultTextRow {
                    position: Float3::new(48.0, 64.0, 0.0),
                    color: RESULT_COLOR_WHITE,
                    text: "            Score Ranking!!".to_owned(),
                });
                let name_pos = Float3::new(
                    75.0,
                    selected as f32 * 18.0 + 96.0,
                    0.0,
                );
                if self.score_unavailable == 0 {
                    self.draw_name_row(name_pos, &mut out);
                } else {
                    selected = -1;
                }
                let shot = (game_state.character.clamp(0, 1) * 3
                    + game_state.shot_type.clamp(0, 2)) as usize;
                let difficulty = game_state.difficulty.clamp(0, 4) as usize;
                let mut position = Float3::new(48.0, 96.0, 0.0);
                if let Some(record) = stats.records.get(shot)
                    && let Some(slots) = record.rank_scores.get(difficulty)
                {
                    for (row, slot) in slots.iter().enumerate() {
                        let color = if selected == row as i32 {
                            RESULT_COLOR_SELECTED
                        } else {
                            RESULT_COLOR_NORMAL
                        };
                        let name = Self::record_name_slice(slot);
                        let suffix = slot.status as i8;
                        if slot.extra != 0 {
                            let (year, month, day) = timestamp_to_date_data(slot.extra as i32);
                            let stage = (slot.active as i8).clamp(0, 9) as usize;
                            out.push(ResultTextRow {
                                position,
                                color,
                                text: format!(
                                    "{:2} {} {:09}{} {:02}/{:02}/{:02} {}",
                                    row + 1,
                                    name,
                                    slot.score,
                                    suffix,
                                    year.rem_euclid(100),
                                    month,
                                    day,
                                    FRONT_END_STAGE_NAMES[stage]
                                ),
                            });
                        } else {
                            out.push(ResultTextRow {
                                position,
                                color,
                                text: format!(
                                    "{:2} {} {:09}{} --/--/-- Stage -",
                                    row + 1,
                                    name,
                                    slot.score,
                                    suffix
                                ),
                            });
                        }
                        position.y += 18.0;
                    }
                }
            }
            _ => {}
        }
        out
    }
}

pub fn replay_filename(slot: i32) -> String {
    format!("th10_{:02}.rpy", slot)
}

/// Civil date from a Unix timestamp (UTC), matching `localtime` field use in
/// the result/replay rows (year, month 1..12, day 1..31).
pub fn timestamp_to_date_data(timestamp: i32) -> (i32, i32, i32) {
    let secs = i64::from(timestamp);
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year as i32, m as i32, d as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockHost {
        sounds: Vec<i32>,
        commands: Vec<(String, i32, i32)>,
        vms: Vec<(ResultVmResource, i32, u32, u32)>,
        interrupts: Vec<(u32, i16)>,
        child_interrupts: Vec<(u32, i32, i16)>,
        enabled: Vec<(u32, bool)>,
        captures: Vec<(u32, i32, i32, i32, i32)>,
        screens: Vec<i32>,
        next_modes: Vec<i32>,
        transitions: Vec<i32>,
        timestamps: i32,
        saved_replays: Vec<(String, String)>,
        stamp: Option<(i32, i32)>,
        score_display: i32,
        controller_pause: bool,
        loaded: Vec<String>,
    }

    impl ResultHost for MockHost {
        fn sound(&mut self, id: i32) {
            self.sounds.push(id);
        }
        fn music_command(&mut self, command: &str, opcode: i32, arg: i32) {
            self.commands.push((command.to_owned(), opcode, arg));
        }
        fn result_music(&mut self) {}
        fn create_vm(
            &mut self,
            resource: ResultVmResource,
            script: i32,
            variant: u32,
            layer: u32,
        ) -> u32 {
            self.vms.push((resource, script, variant, layer));
            self.vms.len() as u32
        }
        fn interrupt(&mut self, vm_id: u32, interrupt: i16) {
            self.interrupts.push((vm_id, interrupt));
        }
        fn pending_three(&mut self, _vm_id: u32) {}
        fn pending_six(&mut self, _vm_id: u32) {}
        fn interrupt_child(&mut self, parent_vm_id: u32, script: i32, interrupt: i16) {
            self.child_interrupts.push((parent_vm_id, script, interrupt));
        }
        fn delete_child(&mut self, _parent_vm_id: u32, _script: i32) {}
        fn set_vm_enabled(&mut self, vm_id: u32, enabled: bool) {
            self.enabled.push((vm_id, enabled));
        }
        fn mark_for_deletion(&mut self, _vm_id: u32) {}
        fn request_capture(&mut self, vm_id: u32, x: i32, y: i32, width: i32, height: i32) {
            self.captures.push((vm_id, x, y, width, height));
        }
        fn load_replay(&mut self, filename: &str) -> Option<ReplayPreview> {
            self.loaded.push(filename.to_owned());
            None
        }
        fn save_replay(&mut self, filename: &str, name: &str) -> Option<ReplayPreview> {
            self.saved_replays.push((filename.to_owned(), name.to_owned()));
            None
        }
        fn delete_replay(&mut self, _preview: &ReplayPreview) {}
        fn set_score_display(&mut self, score: i32) {
            self.score_display = score;
        }
        fn set_controller_pause(&mut self, active: bool) {
            self.controller_pause = active;
        }
        fn select_screen(&mut self, screen: i32) {
            self.screens.push(screen);
        }
        fn set_next_game_mode(&mut self, mode: i32) {
            self.next_modes.push(mode);
        }
        fn set_game_transition_state(&mut self, state: i32) {
            self.transitions.push(state);
        }
        fn timestamp_now(&mut self) -> i32 {
            self.timestamps
        }
        fn stamp_active_replay(&mut self, completion_state: i32, timestamp: i32) {
            self.stamp = Some((completion_state, timestamp));
        }
    }

    fn press(mask: u16) -> InputBinding {
        InputBinding {
            pressed: mask,
            ..InputBinding::default()
        }
    }

    fn tick_frames<H: ResultHost>(
        menu: &mut ResultMenu,
        host: &mut H,
        stats: &mut Statistics,
        state: &mut GameScoreState,
        ctx: &mut ResultContext,
        frames: usize,
        mask_last: u16,
    ) {
        for i in 0..frames {
            let last = i + 1 == frames;
            let input = if last { press(mask_last) } else { InputBinding::default() };
            menu.update(&input, host, stats, state, ctx);
        }
    }

    #[test]
    fn insert_high_score_places_equal_ahead_and_fills_profile_view() {
        let mut rng = crate::core::rng::Rng::seeded(1);
        let stats = Statistics::new(&mut rng);
        let mut stats = stats;
        let row = ResultMenu::front_end_insert_score(
            &mut stats,
            0,
            1,
            2_000_000,
            3,
            -2,
            0x1122_3344,
            50.0,
        );
        assert_eq!(row, 0);
        let slot = &stats.records[0].rank_scores[1][0];
        assert_eq!(slot.score, 2_000_000);
        assert_eq!(slot.active, 3);
        assert_eq!(slot.status as i8, -2);
        assert_eq!(slot.extra, 0x1122_3344);
        assert_eq!(f32::from_bits(slot.padding), 50.0);
        assert_eq!(slot.player_name, *b"        \0");
        // Equal score inserts ahead of the existing row.
        let row2 = ResultMenu::front_end_insert_score(
            &mut stats,
            0,
            1,
            2_000_000,
            1,
            0,
            9,
            0.0,
        );
        assert_eq!(row2, 0);
        assert_eq!(stats.records[0].rank_scores[1][1].score, 2_000_000);
    }

    #[test]
    fn pause_menu_resume_flow_and_confirmation_shortcuts() {
        let mut host = MockHost::default();
        let mut menu = ResultMenu::new();
        let mut rng = crate::core::rng::Rng::seeded(7);
        let mut stats = Statistics::new(&mut rng);
        let mut game = GameScoreState::default();
        let mut ctx = ResultContext {
            manager_timer: 30,
            ..ResultContext::default()
        };
        // Open with pause press after timer gate.
        menu.update(&press(8), &mut host, &mut stats, &mut game, &mut ctx);
        assert_eq!(menu.state, 1);
        assert!(host.controller_pause);
        assert_eq!(host.vms.len(), 2);
        assert_eq!(host.vms[1].1, 121);
        assert!(host.sounds.contains(&32));
        // Opening -> choosing after 10 frames.
        tick_frames(&mut menu, &mut host, &mut stats, &mut game, &mut ctx, 10, 0);
        assert_eq!(menu.state, 2);
        assert_eq!(menu.cursor.count, 3);
        // Confirm resume (choice 0): closing state then resume after 12 frames.
        menu.update(
            &press(FRONT_END_INPUT_CONFIRM),
            &mut host,
            &mut stats,
            &mut game,
            &mut ctx,
        );
        assert_eq!(menu.state, 3);
        tick_frames(&mut menu, &mut host, &mut stats, &mut game, &mut ctx, 12, 0);
        assert_eq!(menu.state, 0);
        assert!(!host.controller_pause);
        assert!(host.commands.iter().any(|(c, op, _)| c == "UnPause" && *op == 7));
    }

    #[test]
    fn result_flow_registers_score_and_enters_name_entry() {
        let mut host = MockHost {
            timestamps: 1_700_000_000,
            ..MockHost::default()
        };
        let mut menu = ResultMenu::new();
        let mut rng = crate::core::rng::Rng::seeded(9);
        let mut stats = Statistics::new(&mut rng);
        let mut game = GameScoreState {
            score: 1_234_567,
            character: 1,
            shot_type: 2,
            difficulty: 2,
            ..GameScoreState::default()
        };
        let mut ctx = ResultContext {
            selected_stage: 4,
            startup_score_suffix: 1,
            slowdown_rate: 75.0,
            ..ResultContext::default()
        };
        menu.open_game_over(&mut host, &mut stats, &ctx);
        assert_eq!(menu.state, 6);
        assert_eq!(host.vms.last().map(|v| v.1), Some(128));
        assert!(!stats.records[0].rank_scores[2].is_empty());
        // Advance the opening timer 10 frames, then confirm on the next frame.
        tick_frames(&mut menu, &mut host, &mut stats, &mut game, &mut ctx, 10, 0);
        menu.update(
            &press(FRONT_END_INPUT_CONFIRM),
            &mut host,
            &mut stats,
            &mut game,
            &mut ctx,
        );
        assert_eq!(menu.state, 7);
        // State 7 has its own 10-frame gate before registering the score.
        tick_frames(&mut menu, &mut host, &mut stats, &mut game, &mut ctx, 10, 0);
        menu.update(
            &InputBinding::default(),
            &mut host,
            &mut stats,
            &mut game,
            &mut ctx,
        );
        assert_eq!(menu.state, 12);
        assert_eq!(menu.score_unavailable, 0);
        assert_eq!(game.unknown00, 1_234_567);
        assert_eq!(host.score_display, 1_234_567);
        let shot = 1 * 3 + 2;
        assert_eq!(stats.records[shot].rank_scores[2][0].score, 1_234_567);
        assert_eq!(menu.cursor.current, 0);
        // Name-entry input gate is 10 frames.
        tick_frames(&mut menu, &mut host, &mut stats, &mut game, &mut ctx, 10, 0);
        // Name grid accepts the first letter and then accept cell (index 90).
        menu.keyboard.select(0);
        menu.update(
            &press(FRONT_END_INPUT_CONFIRM),
            &mut host,
            &mut stats,
            &mut game,
            &mut ctx,
        );
        assert_eq!(menu.name_index, 1);
        assert_eq!(&menu.name[..1], b"A");
        let alphabet_len = RESULT_ALPHABET.len() as i32;
        menu.keyboard.select(alphabet_len - 1);
        menu.update(
            &press(FRONT_END_INPUT_CONFIRM),
            &mut host,
            &mut stats,
            &mut game,
            &mut ctx,
        );
        // Score name accepted: state goes to save choice menu and record gets name.
        assert_eq!(menu.state, 8);
        assert_eq!(stats.records[shot].rank_scores[2][0].player_name[0], b'A');
        assert_eq!(stats.profile_byte(RESULT_SCORE_NAME_OFFSET), b'A');
        assert_eq!(menu.cursor.current, 0);
        assert!(host.enabled.iter().any(|(_, on)| *on));
    }

    #[test]
    fn replay_slot_selection_and_naming_saves_replay() {
        let mut host = MockHost::default();
        let mut menu = ResultMenu::new();
        let mut rng = crate::core::rng::Rng::seeded(11);
        let mut stats = Statistics::new(&mut rng);
        let mut game = GameScoreState::default();
        let mut ctx = ResultContext::default();
        menu.state = 8;
        menu.cursor.count = 3;
        menu.cursor.wraps = 1;
        menu.cursor.select(1);
        menu.timer.set_current(20);
        // Confirm replay choice -> state 10 loads 25 slots.
        menu.update(
            &press(FRONT_END_INPUT_CONFIRM),
            &mut host,
            &mut stats,
            &mut game,
            &mut ctx,
        );
        assert_eq!(menu.state, 10);
        assert_eq!(host.loaded.len(), 25);
        assert_eq!(host.loaded[0], "th10_01.rpy");
        assert_eq!(host.loaded[24], "th10_25.rpy");
        // Enter naming after the 10-frame gate.
        tick_frames(&mut menu, &mut host, &mut stats, &mut game, &mut ctx, 10, 0);
        menu.update(
            &press(FRONT_END_INPUT_CONFIRM),
            &mut host,
            &mut stats,
            &mut game,
            &mut ctx,
        );
        assert_eq!(menu.state, 11);
        tick_frames(&mut menu, &mut host, &mut stats, &mut game, &mut ctx, 10, 0);
        menu.keyboard.select(25);
        // Type "Z", then select accept cell (90).
        menu.update(
            &press(FRONT_END_INPUT_CONFIRM),
            &mut host,
            &mut stats,
            &mut game,
            &mut ctx,
        );
        assert_eq!(menu.name_string(), "Z       ");
        let alphabet_len = RESULT_ALPHABET.len() as i32;
        menu.keyboard.select(alphabet_len - 1);
        menu.update(
            &press(FRONT_END_INPUT_CONFIRM),
            &mut host,
            &mut stats,
            &mut game,
            &mut ctx,
        );
        assert_eq!(menu.state, 10);
        assert_eq!(host.saved_replays[0].0, "th10_01.rpy");
        assert_eq!(host.saved_replays[0].1, "Z       ");
        assert_eq!(stats.profile_byte(RESULT_SCORE_NAME_OFFSET), b'Z');
    }

    #[test]
    fn draw_rows_for_ranking_and_replay_states() {
        let mut rng = crate::core::rng::Rng::seeded(12);
        let mut stats = Statistics::new(&mut rng);
        let mut menu = ResultMenu::new();
        ResultMenu::front_end_insert_score(&mut stats, 0, 1, 1_777_777, 6, 3, 1_700_000_000, 0.0);
        let game = GameScoreState {
            character: 0,
            shot_type: 0,
            difficulty: 1,
            ..GameScoreState::default()
        };
        menu.state = 12;
        menu.cursor.select(0);
        let rows = menu.draw_rows(&ResultContext::default(), &stats, &game);
        assert!(rows.iter().any(|r| r.text == "            Score Ranking!!"));
        let score_row = rows.iter().find(|r| r.text.contains("1777777")).expect("unexpected unwrap");
        assert!(score_row.text.contains("Stage 6"));
        menu.state = 10;
        menu.replay_files[0] = Some(ReplayPreview::from_header(DataHeader {
            replay_name: *b"TEST\0\0\0\0\0",
            timestamp: 1_700_000_000,
            character: 0,
            shot_type: 1,
            difficulty: 2,
            completion_state: 3,
            ..DataHeader::default()
        }));
        let rows = menu.draw_rows(&ResultContext::default(), &stats, &game);
        assert!(rows[0].text.starts_with("No.01 TEST"));
        assert!(rows[1].text.starts_with("No.02"));
    }
}
