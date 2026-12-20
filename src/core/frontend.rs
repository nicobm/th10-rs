//! TH10 front-end controller (`FrontEnd.cpp`, `FrontEndLaunch.cpp`).
//!
//! Implements the shared cursor, screen/state transitions, the main menu,
//! options, key configuration, and the difficulty -> character -> shot type
//! (-> stage select) flow. ANM VM and audio work is routed through
//! [`FrontEndHost`] so the state machine remains deterministic and testable
//! without a GPU or audio device.

use crate::core::game_state::GameScoreState;
use crate::core::input::{
    BOMB, DOWN, ENTER, FOCUS, FRONT_END_INPUT_CANCEL, FRONT_END_INPUT_CONFIRM,
    FRONT_END_INPUT_DOWN, FRONT_END_INPUT_LEFT, FRONT_END_INPUT_RIGHT, FRONT_END_INPUT_UP,
    FRONT_END_INPUT_UP as INPUT_UP, InputBinding, LEFT, PAUSE, RIGHT, SHOT, SKIP, UP,
};
use crate::core::timer::Timer;
use crate::formats::cfg::Config;
use crate::formats::score::Statistics;

pub const FRONT_END_ROOT_VM: usize = 1;
pub const FRONT_END_KEY_CONFIG_ROOT_VM: usize = 2;
pub const FRONT_END_RENDER_LAYER: u32 = 15;
pub const FRONT_END_FLAG_DEMO_TRANSITION: u32 = 0x20;
pub const FRONT_END_DRAW_CALLBACK_UNLOCKED: u32 = 0x02;
pub const FRONT_END_FLAGS_EXTRA_HIGHLIGHT: u32 = 0x10;

pub const FRONT_END_SOUND_PREVIEW: i32 = 4;
pub const FRONT_END_SOUND_SELECT: i32 = 10;
pub const FRONT_END_SOUND_CANCEL: i32 = 11;
pub const FRONT_END_SOUND_MOVE: i32 = 12;
pub const FRONT_END_SOUND_UNLOCK: i32 = 44;
pub const FRONT_END_SOUND_INVALID: i32 = 0x25;

pub const FRONT_END_INPUT_ANY_START: u16 = 0x160b;

pub const FRONT_END_KEY_CONFIG_SHOT: usize = 0;
pub const FRONT_END_KEY_CONFIG_BOMB: usize = 1;
pub const FRONT_END_KEY_CONFIG_FOCUS: usize = 2;
pub const FRONT_END_KEY_CONFIG_MENU: usize = 3;
pub const FRONT_END_KEY_CONFIG_SKIP: usize = 4;
pub const FRONT_END_KEY_CONFIG_BINDING_COUNT: usize = 5;
pub const FRONT_END_KEY_CONFIG_ITEM_COUNT: usize = 7;
pub const FRONT_END_KEY_CONFIG_RESTORE: i32 = 5;
pub const FRONT_END_KEY_CONFIG_EXIT: i32 = 6;

pub const FRONT_END_PRACTICE_ROWS_PER_PAGE: usize = 10;
pub const FRONT_END_VM_SLOT_COUNT: usize = 0xad;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum FrontEndScreen {
    Initialize = 0,
    MainMenu = 1,
    MainMenuReturn = 2,
    StartGame = 3,
    Options = 4,
    KeyConfig = 5,
    Difficulty = 6,
    Character = 7,
    ShotType = 8,
    Stage = 9,
    StartGame10 = 10,
    Practice = 11,
    Replay = 12,
    StartGame13 = 13,
    MusicRoom = 14,
    ScoreEntry = 15,
    ReplaySave = 16,
}

impl FrontEndScreen {
    pub fn from_i32(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::Initialize,
            1 => Self::MainMenu,
            2 => Self::MainMenuReturn,
            3 => Self::StartGame,
            4 => Self::Options,
            5 => Self::KeyConfig,
            6 => Self::Difficulty,
            7 => Self::Character,
            8 => Self::ShotType,
            9 => Self::Stage,
            10 => Self::StartGame10,
            11 => Self::Practice,
            12 => Self::Replay,
            13 => Self::StartGame13,
            14 => Self::MusicRoom,
            15 => Self::ScoreEntry,
            16 => Self::ReplaySave,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum FrontEndSelectionState {
    Initialize = 0,
    Opening = 1,
    Active = 2,
    Confirmed = 3,
    Closing = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum FrontEndOptionsState {
    Initialize = 0,
    Opening = 1,
    Active = 2,
    Unused = 3,
    Closing = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum FrontEndKeyConfigState {
    Initialize = 0,
    Opening = 1,
    Active = 2,
    Unused = 3,
    Closing = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrontEndEvent {
    Sound(i32),
    AddFaith(i32),
}

/// Complete 0xD8-byte `FrontEndCursorView`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontEndCursor {
    pub current: i32,
    pub previous: i32,
    pub count: i32,
    pub saved_current: [i32; 16],
    pub saved_count: [i32; 16],
    pub save_depth: i32,
    pub disabled_entries: [i32; 16],
    pub wraps: i32,
    pub disabled_entry_count: i32,
}

impl Default for FrontEndCursor {
    fn default() -> Self {
        Self {
            current: 0,
            previous: 0,
            count: 0,
            saved_current: [0; 16],
            saved_count: [0; 16],
            save_depth: 0,
            disabled_entries: [0; 16],
            wraps: 0,
            disabled_entry_count: 0,
        }
    }
}

impl FrontEndCursor {
    pub fn new(wraps: bool) -> Self {
        Self {
            wraps: i32::from(wraps),
            ..Self::default()
        }
    }

    /// `FrontEndCursorSetCurrent` (0x40AD20): upper clamp to count-1 when
    /// non-zero, lower clamp to zero; when count is zero assign directly.
    pub fn set_current(&mut self, value: i32) -> i32 {
        if self.count != 0 {
            if value >= self.count {
                self.current = self.count.wrapping_sub(1);
                return self.current;
            }
            let chosen = if value < 0 { 0 } else { value };
            self.current = chosen;
            return chosen;
        }
        self.current = value;
        value
    }

    /// Inlined `Select`: upper clamp only, no lower clamp.
    pub fn select(&mut self, value: i32) {
        if self.count != 0 {
            self.current = if value >= self.count {
                self.count - 1
            } else {
                value
            };
        } else {
            self.current = value;
        }
    }

    pub fn disable_entry(&mut self, value: i32) {
        let idx = self.disabled_entry_count.max(0) as usize;
        if let Some(slot) = self.disabled_entries.get_mut(idx) {
            *slot = value;
        }
        self.disabled_entry_count += 1;
    }

    pub fn push(&mut self) {
        let depth = self.save_depth.clamp(0, 15) as usize;
        self.saved_current[depth] = self.current;
        self.saved_count[depth] = self.count;
        self.save_depth += 1;
        if self.save_depth >= 16 {
            self.save_depth = 15;
        }
        self.disabled_entry_count = 0;
    }

    pub fn pop(&mut self) {
        self.save_depth -= 1;
        if self.save_depth < 0 {
            self.save_depth = 0;
        }
        let depth = self.save_depth as usize;
        self.current = self.saved_current[depth];
        self.count = self.saved_count[depth];
        self.disabled_entry_count = 0;
    }

    /// `FrontEndCursorView::Move` (0x40AC50).
    pub fn move_by(&mut self, amount: i32) -> i32 {
        if self.count <= 0 {
            return self.current;
        }
        // The original loops forever if every entry is disabled; guard that
        // pathological state without changing normal traversal.
        let all_disabled = self.disabled_entry_count >= self.count
            && (0..self.disabled_entry_count.max(0) as usize)
                .filter_map(|i| self.disabled_entries.get(i))
                .filter(|&&e| (0..self.count).contains(&e))
                .count()
                >= self.count as usize;
        if all_disabled {
            return self.current;
        }
        loop {
            self.current = self.current.wrapping_add(amount);
            while self.current >= self.count {
                if self.wraps != 0 {
                    self.current -= self.count;
                } else {
                    self.current = self.count - 1;
                }
            }
            while self.current < 0 {
                if self.wraps != 0 {
                    self.current += self.count;
                } else {
                    self.current = 0;
                }
            }
            let disabled = (0..self.disabled_entry_count.max(0) as usize)
                .filter_map(|i| self.disabled_entries.get(i))
                .any(|&e| e == self.current);
            if !disabled {
                return self.current;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrontEndControlButton {
    None,
    Pressed(i32),
}

/// Side effects needed by the front-end state machine. The app implements
/// this over `AnmManager` and `Audio`; tests use an in-memory mock.
pub trait FrontEndHost {
    fn play_se(&mut self, sound_id: i32);
    fn start_title_music(&mut self);
    fn queue_sound_command(&mut self, command: &str, opcode: i32, argument: i32);
    fn apply_volumes(&mut self, bgm: i32, sfx: i32);
    fn create_vm(&mut self, script_index: i32) -> u32;
    fn create_title_aux_vm(&mut self) -> u32;
    fn create_ascii_vm(&mut self, script_index: i32, render_layer: u32) -> u32;
    fn delete_vm(&mut self, vm_id: u32);
    fn mark_interrupt(&mut self, vm_id: u32, interrupt: i16);
    fn interrupt_now(&mut self, vm_id: u32, interrupt: i16);
    fn vm_exists(&self, vm_id: u32) -> bool;
    fn find_child_vm(&mut self, parent_vm_id: u32, script_index: i32) -> u32;
    fn set_sprite(&mut self, vm_id: u32, sprite_index: i32);
    fn set_draw_enabled(&mut self, vm_id: u32, enabled: bool);
    fn clear_flag2(&mut self, vm_id: u32);
    fn pressed_controller_button(&mut self) -> Option<i32>;
    fn selection_transition_started(&mut self);
    fn unlock_practice_records(&mut self);
}

/// Shared cursor/screen controller. The original owner is 0x5ACC bytes and
/// stores 0xAD VM id slots; the safe port keeps only live ids and state.
#[derive(Clone, Debug)]
pub struct FrontEndController {
    pub flags: u32,
    pub screen: FrontEndScreen,
    pub screen_state: i32,
    pub cursor: FrontEndCursor,
    pub practice_difficulty_cursor: FrontEndCursor,
    pub practice_page_cursor: FrontEndCursor,
    pub practice_displayed_entries: i32,
    pub state_timer: Timer,
    pub vm_ids: Vec<u32>,
    pub difficulty_aux_vm_id: u32,
    pub practice_row_vm_ids: [u32; 10],
    pub title_aux_vm_id: u32,
    pub saved_difficulty: i32,
    pub key_config_bindings: [i16; 5],
    pub stage_cursor: i32,
    pub stage_shortcut: i32,
    pub selected_stage: i32,
    pub selected_stage_mirror: i32,
    pub front_end_flags: u32,
    pub transition_counter: i32,
    pub transition_mode: i32,
    pub game_state: GameScoreState,
    pub next_game_mode: Option<i32>,
    pub bgm_attenuation: i32,
    pub sfx_attenuation: i32,
    pub score_entry_name: [u8; 9],
    pub score_entry_name_cursor: i32,
}

impl Default for FrontEndController {
    fn default() -> Self {
        Self::new()
    }
}

impl FrontEndController {
    pub fn new() -> Self {
        Self {
            flags: 2,
            screen: FrontEndScreen::Initialize,
            screen_state: 0,
            cursor: FrontEndCursor::new(true),
            practice_difficulty_cursor: FrontEndCursor::default(),
            practice_page_cursor: FrontEndCursor::default(),
            practice_displayed_entries: 0,
            state_timer: Timer::new(),
            vm_ids: vec![0; FRONT_END_VM_SLOT_COUNT],
            difficulty_aux_vm_id: 0,
            practice_row_vm_ids: [0; 10],
            title_aux_vm_id: 0,
            saved_difficulty: 0,
            key_config_bindings: [0; 5],
            stage_cursor: 0,
            stage_shortcut: 0,
            selected_stage: 0,
            selected_stage_mirror: 0,
            front_end_flags: 0,
            transition_counter: 0,
            transition_mode: 0,
            game_state: GameScoreState::default(),
            next_game_mode: None,
            bgm_attenuation: 0,
            sfx_attenuation: 0,
            score_entry_name: *b"        \0",
            score_entry_name_cursor: 0,
        }
    }

    pub fn take_mode_request(&mut self) -> Option<i32> {
        self.next_game_mode.take()
    }

    pub fn set_screen(&mut self, screen: FrontEndScreen) {
        self.screen = screen;
        self.screen_state = 0;
        self.state_timer.set_current(0);
    }

    pub fn set_screen_state(&mut self, state: i32) {
        self.screen_state = state;
        self.state_timer.set_current(0);
    }

    fn create_vm<H: FrontEndHost>(&mut self, script_index: i32, host: &mut H) {
        let id = host.create_vm(script_index);
        if let Some(slot) = self.vm_ids.get_mut(script_index.max(0) as usize) {
            *slot = id;
        }
    }

    fn delete_vm<H: FrontEndHost>(&mut self, index: usize, host: &mut H) {
        let id = self.vm_ids.get(index).copied().unwrap_or(0);
        if id != 0 && host.vm_exists(id) {
            host.mark_interrupt(id, 1);
        }
        if let Some(slot) = self.vm_ids.get_mut(index) {
            *slot = 0;
        }
    }

    fn interrupt_vm_now_two<H: FrontEndHost>(&mut self, index: usize, host: &mut H) {
        let id = self.vm_ids.get(index).copied().unwrap_or(0);
        if id != 0 {
            host.interrupt_now(id, 2);
        }
    }

    fn interrupt_vm_now_three<H: FrontEndHost>(&mut self, index: usize, host: &mut H) {
        let id = self.vm_ids.get(index).copied().unwrap_or(0);
        if id != 0 {
            host.interrupt_now(id, 3);
        }
    }

    pub fn mark_vm_interrupt<H: FrontEndHost>(
        &mut self,
        index: usize,
        interrupt: i16,
        host: &mut H,
    ) {
        let id = self.vm_ids.get(index).copied().unwrap_or(0);
        if id != 0 {
            host.mark_interrupt(id, interrupt);
        }
    }

    fn child_vm<H: FrontEndHost>(&mut self, root_index: usize, script_index: i32, host: &mut H) -> u32 {
        let parent = self.vm_ids.get(root_index).copied().unwrap_or(0);
        if parent == 0 {
            return 0;
        }
        if !host.vm_exists(parent) {
            if let Some(slot) = self.vm_ids.get_mut(root_index) {
                *slot = 0;
            }
            return 0;
        }
        host.find_child_vm(parent, script_index)
    }

    fn child_mark_interrupt<H: FrontEndHost>(
        &mut self,
        root_index: usize,
        script_index: i32,
        interrupt: i16,
        host: &mut H,
    ) {
        let child = self.child_vm(root_index, script_index, host);
        if child != 0 {
            host.mark_interrupt(child, interrupt);
        }
    }

    fn child_set_sprite<H: FrontEndHost>(
        &mut self,
        root_index: usize,
        script_index: i32,
        sprite: i32,
        host: &mut H,
    ) {
        let child = self.child_vm(root_index, script_index, host);
        if child != 0 {
            host.set_sprite(child, sprite);
        }
    }

    fn child_set_draw_enabled<H: FrontEndHost>(
        &mut self,
        root_index: usize,
        script_index: i32,
        enabled: bool,
        host: &mut H,
    ) {
        let child = self.child_vm(root_index, script_index, host);
        if child != 0 {
            host.set_draw_enabled(child, enabled);
        }
    }

    /// `FrontEndControllerView::Update` (0x42CDF0).
    pub fn update<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        stats: &Statistics,
        cfg: &mut Config,
        host: &mut H,
    ) {
        match self.screen {
            FrontEndScreen::Initialize => {
                // The original marks VMs from ANM slots 6/7/2/3/0 for deletion
                // before entering the menu; the manager keeps those ANMs live.
                match self.transition_mode {
                    0 => {
                        host.start_title_music();
                        self.queue_sound_command(host, "", 4, 0);
                        self.set_screen(FrontEndScreen::MainMenu);
                        self.transition_counter = 1;
                        self.update_main_menu(input, host);
                    }
                    1 => {
                        if self.game_state.difficulty == 4 {
                            self.cursor.select(1);
                        }
                        self.set_screen(FrontEndScreen::MainMenuReturn);
                        self.create_vm(0x5b, host);
                        self.update_main_menu_return(input, stats, host);
                    }
                    _ => {
                        host.start_title_music();
                        self.set_screen(FrontEndScreen::MainMenu);
                        self.transition_counter = 1;
                        self.update_main_menu(input, host);
                    }
                }
            }
            FrontEndScreen::MainMenu => self.update_main_menu(input, host),
            FrontEndScreen::MainMenuReturn => {
                self.front_end_flags |= FRONT_END_DRAW_CALLBACK_UNLOCKED;
                self.update_main_menu_return(input, stats, host);
            }
            FrontEndScreen::Options => self.update_options(input, cfg, host),
            FrontEndScreen::KeyConfig => self.update_key_config(input, cfg, host),
            FrontEndScreen::StartGame => {
                // The success path sets nextGameMode=7 and is consumed before
                // this screen is ever updated; reaching here means "exit".
                self.next_game_mode = Some(3);
            }
            FrontEndScreen::StartGame10 | FrontEndScreen::StartGame13 => {
                self.queue_sound_command(host, "dummy", 4, 0);
            }
            FrontEndScreen::Difficulty => self.update_difficulty(input, host),
            FrontEndScreen::Character => self.update_character(input, stats, host),
            FrontEndScreen::ShotType => self.update_shot_type(input, stats, host),
            FrontEndScreen::Stage => self.update_stage(input, stats, host),
            FrontEndScreen::Replay
            | FrontEndScreen::Practice
            | FrontEndScreen::MusicRoom
            | FrontEndScreen::ScoreEntry
            | FrontEndScreen::ReplaySave => {
                // These screens are scheduled for a later translation slice;
                // leave the frame stable instead of inventing behavior.
            }
        }
        self.state_timer.tick();
    }

    fn queue_sound_command<H: FrontEndHost>(&self, host: &mut H, cmd: &str, op: i32, arg: i32) {
        host.queue_sound_command(cmd, op, arg);
    }

    /// `FrontEndCursorView::UpdateMainMenu` (0x42D300).
    pub fn update_main_menu<H: FrontEndHost>(&mut self, input: &InputBinding, host: &mut H) {
        match self.screen_state {
            0 => {
                let existing = self.vm_ids.get(0x58).copied().unwrap_or(0);
                if existing == 0 || !host.vm_exists(existing) {
                    self.create_vm(0x58, host);
                    self.create_vm(0x5a, host);
                    self.title_aux_vm_id = host.create_title_aux_vm();
                }
                self.set_screen_state(1);
                self.cursor.select(0);
                if self.state_timer.current > 10 {
                    self.set_screen_state(2);
                }
            }
            1 => {
                if self.state_timer.current > 10 {
                    self.set_screen_state(2);
                }
            }
            2 => {
                if input.pressed & FRONT_END_INPUT_ANY_START != 0 {
                    self.mark_vm_interrupt(0x5a, 6, host);
                    self.set_screen_state(4);
                    host.play_se(0x20);
                    if self.title_aux_vm_id != 0 {
                        host.mark_interrupt(self.title_aux_vm_id, 1);
                    }
                }
            }
            4 => {
                if self.state_timer.current >= 30 {
                    self.set_screen(FrontEndScreen::MainMenuReturn);
                }
            }
            _ => {}
        }
    }

    /// `FrontEndUpdateMainMenuReturn` (0x42D420).
    pub fn update_main_menu_return<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        stats: &Statistics,
        host: &mut H,
    ) {
        match self.screen_state {
            0 => {
                self.cursor.count = 8;
                if !stats.frontend_has_any_clear() {
                    self.cursor.disable_entry(1);
                }
                if self.front_end_flags & FRONT_END_FLAGS_EXTRA_HIGHLIGHT != 0 {
                    self.cursor.select(2);
                    self.front_end_flags &= !FRONT_END_FLAGS_EXTRA_HIGHLIGHT;
                }
                let existing = self.vm_ids.get(0x58).copied().unwrap_or(0);
                if existing == 0 || !host.vm_exists(existing) {
                    self.create_vm(0x58, host);
                }
                self.create_vm(0, host);
                self.set_screen_state(1);
            }
            1 => {
                if self.state_timer.current > 10 {
                    self.set_screen_state(2);
                    self.interrupt_vm_now_three(0, host);
                    self.mark_vm_interrupt(0, self.cursor.current as i16 + 0x11, host);
                }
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
                    host.play_se(FRONT_END_SOUND_MOVE);
                    self.interrupt_vm_now_three(0, host);
                    self.mark_vm_interrupt(0, self.cursor.current as i16 + 7, host);
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    if self.cursor.current != 7 {
                        host.play_se(FRONT_END_SOUND_CANCEL);
                        self.cursor.select(7);
                        self.interrupt_vm_now_three(0, host);
                        self.mark_vm_interrupt(0, self.cursor.current as i16 + 7, host);
                    } else {
                        host.play_se(FRONT_END_SOUND_CANCEL);
                        self.set_screen_state(4);
                    }
                } else if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    self.mark_vm_interrupt(0, 6, host);
                    match self.cursor.current {
                        0..=4 => {
                            host.play_se(FRONT_END_SOUND_SELECT);
                            self.mark_vm_interrupt(0x5a, 7, host);
                            self.mark_vm_interrupt(0x5b, 7, host);
                            self.set_screen_state(4);
                        }
                        5 => {
                            host.play_se(FRONT_END_SOUND_SELECT);
                            self.mark_vm_interrupt(0x5a, 7, host);
                            self.mark_vm_interrupt(0x5b, 7, host);
                            self.set_screen_state(4);
                            host.play_se(FRONT_END_SOUND_SELECT);
                        }
                        6 => {
                            host.play_se(FRONT_END_SOUND_SELECT);
                            self.set_screen_state(4);
                            self.interrupt_vm_now_three(0x5a, host);
                            self.interrupt_vm_now_three(0x5b, host);
                        }
                        7 => {
                            host.play_se(FRONT_END_SOUND_CANCEL);
                            self.set_screen_state(4);
                        }
                        _ => {}
                    }
                }
            }
            4 => {
                if self.state_timer.current >= 20 {
                    let current = self.cursor.current;
                    match current {
                        0 => {
                            self.front_end_flags &= !FRONT_END_FLAGS_EXTRA_HIGHLIGHT;
                            self.delete_vm(0x58, host);
                            self.set_screen(FrontEndScreen::Difficulty);
                            self.cursor.push();
                            if self.game_state.difficulty >= 4 {
                                self.game_state.difficulty = 1;
                            }
                            self.cursor.set_current(self.game_state.difficulty);
                        }
                        1 => {
                            self.front_end_flags &= !FRONT_END_FLAGS_EXTRA_HIGHLIGHT;
                            self.delete_vm(0x58, host);
                            self.set_screen(FrontEndScreen::Difficulty);
                            self.cursor.push();
                            self.saved_difficulty = self.game_state.difficulty;
                            self.game_state.difficulty = 4;
                            self.cursor.select(0);
                        }
                        2 => {
                            self.front_end_flags |= FRONT_END_FLAGS_EXTRA_HIGHLIGHT;
                            self.delete_vm(0x58, host);
                            self.set_screen(FrontEndScreen::Difficulty);
                            self.cursor.push();
                            if self.game_state.difficulty >= 4 {
                                self.game_state.difficulty = 1;
                            }
                            self.cursor.set_current(self.game_state.difficulty);
                        }
                        3 => {
                            self.delete_vm(0x58, host);
                            self.set_screen(FrontEndScreen::Replay);
                            self.cursor.push();
                        }
                        4 => {
                            self.delete_vm(0x58, host);
                            self.set_screen(FrontEndScreen::Practice);
                            self.cursor.push();
                        }
                        5 => {
                            self.delete_vm(0x58, host);
                            self.set_screen(FrontEndScreen::MusicRoom);
                            self.cursor.push();
                        }
                        6 => {
                            self.set_screen(FrontEndScreen::Options);
                            self.cursor.push();
                        }
                        7 => {
                            self.set_screen(FrontEndScreen::StartGame);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn set_hint_mode_sprites<H: FrontEndHost>(&mut self, cfg: &Config, host: &mut H) {
        let (first, second) = match cfg.hint_mode {
            0 => (0x2e, 0x2f),
            1 => (0x30, 0x31),
            _ => (0x2c, 0x2d),
        };
        self.child_set_sprite(FRONT_END_ROOT_VM, 0x1f, first, host);
        self.child_set_sprite(FRONT_END_ROOT_VM, 0x20, second, host);
    }

    fn run_options_cursor<H: FrontEndHost>(&mut self, host: &mut H) {
        self.interrupt_vm_now_three(FRONT_END_ROOT_VM, host);
    }

    /// `FrontEndControllerView::RefreshOptionsDisplay` (0x42E5A0).
    pub fn refresh_options_display<H: FrontEndHost>(&mut self, cfg: &Config, host: &mut H) {
        let bgm = i32::from(cfg.bgm_volume);
        let sfx = i32::from(cfg.sfx_volume);
        host.apply_volumes(bgm, sfx);
        host.queue_sound_command("SetVol", 8, 0);
        if sfx != 0 {
            let v = 1.0 - (bgm as f32) / 100.0;
            let v = v * v;
            let v = 1.0 - v * v;
            self.bgm_attenuation = -5000 - (-5000.0 * v) as i32;
            self.sfx_attenuation = 0;
        } else {
            self.bgm_attenuation = -10000;
        }

        let bgm_digits = [
            (0x25, bgm / 100),
            (0x26, (bgm / 10) % 10),
            (0x27, bgm % 10),
            (0x29, bgm / 100),
            (0x2a, (bgm / 10) % 10),
            (0x2b, bgm % 10),
        ];
        for &(script, digit) in &bgm_digits {
            let offset = if matches!(script, 0x29..=0x2b) {
                0x3d
            } else {
                0x33
            };
            self.child_set_sprite(FRONT_END_ROOT_VM, script, digit + offset, host);
        }
        let sfx_digits = [
            (0x2d, sfx / 100),
            (0x2e, (sfx / 10) % 10),
            (0x2f, sfx % 10),
            (0x31, sfx / 100),
            (0x32, (sfx / 10) % 10),
            (0x33, sfx % 10),
        ];
        for &(script, digit) in &sfx_digits {
            let offset = if matches!(script, 0x31..=0x33) {
                0x3d
            } else {
                0x33
            };
            self.child_set_sprite(FRONT_END_ROOT_VM, script, digit + offset, host);
        }

        let set_digit_visibility = |this: &mut Self, value: i32, hundreds: i32, tens: i32, host: &mut H| {
            if value < 10 {
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, hundreds, false, host);
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, tens, false, host);
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, hundreds + 4, false, host);
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, tens + 4, false, host);
            } else if value < 100 {
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, hundreds, false, host);
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, tens, true, host);
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, hundreds + 4, false, host);
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, tens + 4, true, host);
            } else {
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, hundreds, true, host);
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, tens, true, host);
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, hundreds + 4, true, host);
                this.child_set_draw_enabled(FRONT_END_ROOT_VM, tens + 4, true, host);
            }
        };
        set_digit_visibility(self, bgm, 0x25, 0x26, host);
        set_digit_visibility(self, sfx, 0x2d, 0x2e, host);
    }

    /// `FrontEndControllerView::UpdateOptions` (0x42D920).
    pub fn update_options<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        cfg: &mut Config,
        host: &mut H,
    ) {
        match self.screen_state {
            0 => {
                self.cursor.count = 6;
                self.cursor.select(0);
                self.create_vm(FRONT_END_ROOT_VM as i32, host);
                self.refresh_options_display(cfg, host);
                self.set_screen_state(1);
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                    self.run_options_cursor(host);
                    self.set_hint_mode_sprites(cfg, host);
                    self.mark_vm_interrupt(
                        FRONT_END_ROOT_VM,
                        self.cursor.current as i16 + 0x11,
                        host,
                    );
                }
            }
            1 => {
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                    self.run_options_cursor(host);
                    self.set_hint_mode_sprites(cfg, host);
                    self.mark_vm_interrupt(
                        FRONT_END_ROOT_VM,
                        self.cursor.current as i16 + 0x11,
                        host,
                    );
                }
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
                    host.play_se(FRONT_END_SOUND_MOVE);
                    self.run_options_cursor(host);
                    self.mark_vm_interrupt(
                        FRONT_END_ROOT_VM,
                        self.cursor.current as i16 + 7,
                        host,
                    );
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    if self.cursor.current == 5 {
                        self.mark_vm_interrupt(FRONT_END_ROOT_VM, 6, host);
                        host.play_se(FRONT_END_SOUND_CANCEL);
                        self.set_screen_state(4);
                    } else {
                        host.play_se(FRONT_END_SOUND_CANCEL);
                        self.cursor.select(5);
                        self.interrupt_vm_now_three(FRONT_END_ROOT_VM, host);
                        self.mark_vm_interrupt(
                            FRONT_END_ROOT_VM,
                            self.cursor.current as i16 + 7,
                            host,
                        );
                    }
                } else {
                    if self.cursor.current == 2 && self.state_timer.has_interval_tick(60) {
                        host.play_se(FRONT_END_SOUND_PREVIEW);
                    }
                    if input.is_repeated(FRONT_END_INPUT_LEFT) {
                        match self.cursor.current {
                            0 => {
                                cfg.hint_mode = if cfg.hint_mode > 0 {
                                    cfg.hint_mode - 1
                                } else {
                                    2
                                };
                                self.set_hint_mode_sprites(cfg, host);
                                host.play_se(FRONT_END_SOUND_MOVE);
                            }
                            1 => {
                                if i32::from(cfg.bgm_volume) < 5 {
                                    cfg.bgm_volume = 0;
                                } else {
                                    cfg.bgm_volume -= 5;
                                }
                                self.refresh_options_display(cfg, host);
                            }
                            2 => {
                                if i32::from(cfg.sfx_volume) < 5 {
                                    cfg.sfx_volume = 0;
                                } else {
                                    cfg.sfx_volume -= 5;
                                }
                                self.refresh_options_display(cfg, host);
                            }
                            _ => {}
                        }
                    }
                    if input.is_repeated(FRONT_END_INPUT_RIGHT) {
                        match self.cursor.current {
                            0 => {
                                cfg.hint_mode = if cfg.hint_mode < 2 {
                                    cfg.hint_mode + 1
                                } else {
                                    0
                                };
                                host.play_se(FRONT_END_SOUND_MOVE);
                                self.set_hint_mode_sprites(cfg, host);
                            }
                            1 => {
                                let v = (i32::from(cfg.bgm_volume) + 5).min(100);
                                cfg.bgm_volume = v as i8;
                                self.refresh_options_display(cfg, host);
                            }
                            2 => {
                                let v = (i32::from(cfg.sfx_volume) + 5).min(100);
                                cfg.sfx_volume = v as i8;
                                self.refresh_options_display(cfg, host);
                            }
                            _ => {}
                        }
                    }
                    if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                        match self.cursor.current {
                            5 => {
                                self.mark_vm_interrupt(FRONT_END_ROOT_VM, 6, host);
                                host.play_se(FRONT_END_SOUND_CANCEL);
                                self.set_screen_state(4);
                            }
                            4 => {
                                cfg.bgm_volume = 100;
                                cfg.sfx_volume = 80;
                                cfg.hint_mode = 0;
                                self.refresh_options_display(cfg, host);
                                self.set_hint_mode_sprites(cfg, host);
                                host.play_se(FRONT_END_SOUND_SELECT);
                            }
                            3 => {
                                self.mark_vm_interrupt(FRONT_END_ROOT_VM, 6, host);
                                host.play_se(FRONT_END_SOUND_SELECT);
                                self.set_screen_state(4);
                            }
                            _ => {}
                        }
                    }
                }
            }
            4 => {
                if self.state_timer.current >= 10 {
                    match self.cursor.current {
                        3 => {
                            self.set_screen(FrontEndScreen::KeyConfig);
                            self.cursor.push();
                        }
                        5 => {
                            self.interrupt_vm_now_two(0x5a, host);
                            self.interrupt_vm_now_two(0x5b, host);
                            self.set_screen(FrontEndScreen::MainMenuReturn);
                            self.cursor.pop();
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn select_key_config_item(cursor: &mut FrontEndCursor, index: i32) {
        if cursor.count != 0 {
            cursor.current = if index >= cursor.count {
                cursor.count - 1
            } else {
                index
            };
        } else {
            cursor.current = 0;
        }
    }

    fn load_key_config_bindings(&mut self, cfg: &Config) {
        let k = &cfg.key_bindings;
        self.key_config_bindings = [k[0], k[1], k[2], k[3], k[8]];
    }

    fn commit_key_config_bindings(&mut self, cfg: &mut Config) {
        cfg.key_bindings[0] = self.key_config_bindings[0];
        cfg.key_bindings[1] = self.key_config_bindings[1];
        cfg.key_bindings[2] = self.key_config_bindings[2];
        cfg.key_bindings[3] = self.key_config_bindings[3];
        cfg.key_bindings[8] = self.key_config_bindings[4];
    }

    pub fn refresh_key_config_display<H: FrontEndHost>(&mut self, host: &mut H) {
        let display = [
            (0x43, 0x44, 0x4d, 0x4e, FRONT_END_KEY_CONFIG_SHOT),
            (0x45, 0x46, 0x4f, 0x50, FRONT_END_KEY_CONFIG_BOMB),
            (0x47, 0x48, 0x51, 0x52, FRONT_END_KEY_CONFIG_FOCUS),
            (0x49, 0x4a, 0x53, 0x54, FRONT_END_KEY_CONFIG_MENU),
            (0x4b, 0x4c, 0x55, 0x56, FRONT_END_KEY_CONFIG_SKIP),
        ];
        for (a, b, c, d, binding_idx) in display {
            let value = i32::from(self.key_config_bindings[binding_idx]);
            let sprites = [(a, value / 10 + 0x33), (b, value % 10 + 0x33), (c, value / 10 + 0x33), (d, value % 10 + 0x33)];
            for (script, sprite) in sprites {
                self.child_set_sprite(FRONT_END_KEY_CONFIG_ROOT_VM, script, sprite, host);
            }
        }
    }

    pub fn assign_key_config_binding<H: FrontEndHost>(
        &mut self,
        binding_index: usize,
        controller_button: i32,
        host: &mut H,
    ) {
        if binding_index >= FRONT_END_KEY_CONFIG_BINDING_COUNT {
            return;
        }
        let previous = self.key_config_bindings[binding_index];
        if i32::from(previous) == controller_button {
            return;
        }
        for (j, slot) in self.key_config_bindings.iter_mut().enumerate() {
            if j != binding_index && i32::from(*slot) == controller_button {
                *slot = previous;
            }
        }
        self.key_config_bindings[binding_index] = controller_button as i16;
        self.refresh_key_config_display(host);
        host.play_se(FRONT_END_SOUND_SELECT);
    }

    fn handle_key_config_input<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        cfg: &mut Config,
        host: &mut H,
    ) {
        self.cursor.previous = self.cursor.current;
        if input.is_repeated(FRONT_END_INPUT_UP) {
            self.cursor.move_by(-1);
        }
        if input.is_repeated(FRONT_END_INPUT_DOWN) {
            self.cursor.move_by(1);
        }
        if self.cursor.previous != self.cursor.current {
            host.play_se(FRONT_END_SOUND_MOVE);
            self.interrupt_vm_now_three(FRONT_END_KEY_CONFIG_ROOT_VM, host);
            self.mark_vm_interrupt(
                FRONT_END_KEY_CONFIG_ROOT_VM,
                self.cursor.current as i16 + 7,
                host,
            );
        }
        if let Some(button) = host.pressed_controller_button()
            && (0..FRONT_END_KEY_CONFIG_BINDING_COUNT as i32).contains(&self.cursor.current)
        {
            self.assign_key_config_binding(self.cursor.current as usize, button, host);
        }

        if input.pressed & FRONT_END_INPUT_CANCEL != 0
            && self.cursor.current == FRONT_END_KEY_CONFIG_EXIT
        {
            self.load_key_config_bindings(cfg);
        } else {
            if input.current & FRONT_END_INPUT_CONFIRM == 0 {
                return;
            }
            match self.cursor.current {
                x if x == FRONT_END_KEY_CONFIG_RESTORE => {
                    self.load_key_config_bindings(cfg);
                    host.play_se(FRONT_END_SOUND_SELECT);
                    return;
                }
                x if x == FRONT_END_KEY_CONFIG_EXIT => {
                    self.commit_key_config_bindings(cfg);
                }
                _ => return,
            }
        }
        host.play_se(FRONT_END_SOUND_CANCEL);
        self.mark_vm_interrupt(FRONT_END_KEY_CONFIG_ROOT_VM, 6, host);
        self.set_screen_state(4);
    }

    /// `FrontEndControllerView::UpdateKeyConfig` (0x42F540).
    pub fn update_key_config<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        cfg: &mut Config,
        host: &mut H,
    ) {
        match self.screen_state {
            0 => {
                self.cursor.count = FRONT_END_KEY_CONFIG_ITEM_COUNT as i32;
                Self::select_key_config_item(&mut self.cursor, 0);
                self.create_vm(FRONT_END_KEY_CONFIG_ROOT_VM as i32, host);
                self.set_screen_state(1);
                self.load_key_config_bindings(cfg);
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                    self.interrupt_vm_now_three(FRONT_END_KEY_CONFIG_ROOT_VM, host);
                    self.mark_vm_interrupt(
                        FRONT_END_KEY_CONFIG_ROOT_VM,
                        self.cursor.current as i16 + 0x11,
                        host,
                    );
                }
            }
            1 => {
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                    self.interrupt_vm_now_three(FRONT_END_KEY_CONFIG_ROOT_VM, host);
                    self.mark_vm_interrupt(
                        FRONT_END_KEY_CONFIG_ROOT_VM,
                        self.cursor.current as i16 + 0x11,
                        host,
                    );
                }
            }
            2 => self.handle_key_config_input(input, cfg, host),
            4 => {
                if self.state_timer.current >= 10 {
                    self.set_screen(FrontEndScreen::Options);
                    self.cursor.pop();
                }
            }
            _ => {}
        }
    }

    fn update_difficulty<H: FrontEndHost>(&mut self, input: &InputBinding, host: &mut H) {
        let root_index = 0x77 + usize::from(self.game_state.difficulty >= 4);
        let state = self.screen_state;
        if state == 0 {
            let existing = self.vm_ids.get(0x5e).copied().unwrap_or(0);
            if existing == 0 || !host.vm_exists(existing) {
                self.create_vm(0x5e, host);
                self.difficulty_aux_vm_id = host.create_ascii_vm(8, FRONT_END_RENDER_LAYER);
            }
            self.cursor.count = if self.game_state.difficulty < 4 { 4 } else { 1 };
            self.delete_vm(root_index, host);
            self.create_vm(root_index as i32, host);
            let id = self.vm_ids.get(root_index).copied().unwrap_or(0);
            if id != 0 {
                host.interrupt_now(id, 3);
            }
            self.mark_vm_interrupt(root_index, self.cursor.current as i16 + 0x11, host);
            self.create_vm(0x62, host);
            self.set_screen_state(1);
        }
        match self.screen_state {
            1 => {
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                }
            }
            2 => {
                if self.game_state.difficulty < 4 {
                    self.cursor.previous = self.cursor.current;
                    if input.is_repeated(FRONT_END_INPUT_UP) {
                        self.cursor.move_by(-1);
                    }
                    if input.is_repeated(FRONT_END_INPUT_DOWN) {
                        self.cursor.move_by(1);
                    }
                    if self.cursor.previous != self.cursor.current {
                        host.play_se(FRONT_END_SOUND_MOVE);
                        self.interrupt_vm_now_three(root_index, host);
                        self.mark_vm_interrupt(root_index, self.cursor.current as i16 + 7, host);
                    }
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    self.set_screen_state(4);
                    host.play_se(FRONT_END_SOUND_CANCEL);
                    self.delete_vm(root_index, host);
                } else if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    self.mark_vm_interrupt(root_index, 6, host);
                    if self.game_state.difficulty < 4 {
                        self.child_mark_interrupt(
                            root_index,
                            self.cursor.current + 0x6d,
                            2,
                            host,
                        );
                    } else {
                        self.child_mark_interrupt(root_index, 0x71, 2, host);
                    }
                    self.set_screen_state(3);
                    host.play_se(FRONT_END_SOUND_SELECT);
                }
            }
            3 => {
                if self.state_timer.current >= 14 {
                    self.delete_vm(0x62, host);
                    self.set_screen(FrontEndScreen::Character);
                    if self.game_state.difficulty < 4 {
                        self.game_state.difficulty = self.cursor.current;
                    }
                    self.cursor.push();
                    self.cursor.count = 2;
                    self.cursor.set_current(self.game_state.character);
                }
            }
            4 => {
                if self.state_timer.current >= 6 {
                    self.delete_vm(0x62, host);
                    self.mark_vm_interrupt(0x5a, 8, host);
                    self.mark_vm_interrupt(0x5b, 8, host);
                    self.delete_vm(0x5e, host);
                    if self.difficulty_aux_vm_id != 0 {
                        host.mark_interrupt(self.difficulty_aux_vm_id, 1);
                    }
                    self.set_screen(FrontEndScreen::MainMenuReturn);
                    if self.game_state.difficulty < 4 {
                        self.game_state.difficulty = self.cursor.current;
                    } else {
                        self.game_state.difficulty = self.saved_difficulty;
                    }
                    self.cursor.pop();
                }
            }
            _ => {}
        }
    }

    /// `FrontEndControllerView::UpdateDifficulty` (0x430320).
    pub fn update_difficulty_public<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        host: &mut H,
    ) {
        self.update_difficulty(input, host);
    }

    fn extra_group_cleared(stats: &Statistics, character: usize) -> bool {
        (0..3).any(|shot| stats.frontend_extra_shot_cleared(character * 3 + shot))
    }

    fn update_character<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        stats: &Statistics,
        host: &mut H,
    ) {
        match self.screen_state {
            0 => {
                self.cursor.count = 2;
                if self.game_state.difficulty == 4 {
                    if !Self::extra_group_cleared(stats, 0) {
                        if self.cursor.current == 0 {
                            self.cursor.select(1);
                        }
                        self.cursor.disable_entry(0);
                    }
                    if !Self::extra_group_cleared(stats, 1) {
                        if self.cursor.current == 1 {
                            self.cursor.select(0);
                        }
                        self.cursor.disable_entry(1);
                    }
                }
                self.create_vm(0x63, host);
                self.delete_vm(0x7d, host);
                self.create_vm(0x7d, host);
                let id = self.vm_ids.get(0x7d).copied().unwrap_or(0);
                if id != 0 {
                    host.interrupt_now(id, 3);
                }
                self.mark_vm_interrupt(0x7d, self.cursor.current as i16 + 0x11, host);
                self.set_screen_state(1);
            }
            1 => {
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                }
            }
            2 => {
                self.cursor.previous = self.cursor.current;
                if input.pressed & FRONT_END_INPUT_LEFT != 0
                    || input.repeated & FRONT_END_INPUT_LEFT != 0
                {
                    self.cursor.move_by(-1);
                }
                if input.pressed & FRONT_END_INPUT_RIGHT != 0
                    || input.repeated & FRONT_END_INPUT_RIGHT != 0
                {
                    self.cursor.move_by(1);
                }
                if self.cursor.previous != self.cursor.current {
                    host.play_se(FRONT_END_SOUND_MOVE);
                    self.interrupt_vm_now_three(0x7d, host);
                    self.mark_vm_interrupt(0x7d, self.cursor.current as i16 + 7, host);
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    self.set_screen_state(4);
                    host.play_se(FRONT_END_SOUND_CANCEL);
                } else if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    let cur = self.cursor.current;
                    self.child_mark_interrupt(0x7d, cur + 0x79, 6, host);
                    self.child_mark_interrupt(0x7d, cur + 0x7b, 6, host);
                    self.child_mark_interrupt(0x7d, 0x7a - cur, 1, host);
                    self.child_mark_interrupt(0x7d, 0x7c - cur, 1, host);
                    host.play_se(FRONT_END_SOUND_SELECT);
                    self.set_screen_state(3);
                }
            }
            3 => {
                if self.state_timer.current >= 14 {
                    self.delete_vm(0x63, host);
                    self.set_screen(FrontEndScreen::ShotType);
                    let selected = self.cursor.current;
                    let previous = self.game_state.character;
                    self.game_state.character = selected;
                    self.cursor.push();
                    self.cursor.count = 3;
                    if previous != selected {
                        self.cursor.select(0);
                    } else {
                        self.cursor.set_current(self.game_state.shot_type);
                    }
                }
            }
            4 => {
                if self.state_timer.current >= 6 {
                    self.delete_vm(0x7d, host);
                    self.delete_vm(0x63, host);
                    self.set_screen(FrontEndScreen::Difficulty);
                    self.game_state.character = self.cursor.current;
                    self.cursor.pop();
                }
            }
            _ => {}
        }
    }

    fn hide_uncleared_shot_mark<H: FrontEndHost>(
        &mut self,
        shot: usize,
        stats: &Statistics,
        host: &mut H,
    ) {
        let character = self.game_state.character.max(0) as usize;
        let shot_slot = character * 3 + shot;
        let offset = shot_slot * crate::formats::score::RECORD_SIZE
            + 0x4d0
            + self.game_state.difficulty.max(0) as usize * 4;
        if stats.profile_i32(offset) == 0 {
            let root_index = character + 0x96;
            let script = character as i32 * 3 + 0x8a + shot as i32;
            let child = self.child_vm(root_index, script, host);
            if child != 0 {
                host.clear_flag2(child);
            }
        }
    }

    fn update_shot_type<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        stats: &Statistics,
        host: &mut H,
    ) {
        let character = self.game_state.character.max(0) as usize;
        match self.screen_state {
            0 => {
                self.cursor.count = 3;
                if self.game_state.difficulty == 4 {
                    let base = character * 3;
                    if !stats.frontend_extra_shot_cleared(base) {
                        if self.cursor.current == 0 {
                            if stats.frontend_extra_shot_cleared(base + 1) {
                                self.cursor.select(1);
                            } else {
                                self.cursor.select(2);
                            }
                        }
                        self.cursor.disable_entry(0);
                    }
                    if !stats.frontend_extra_shot_cleared(base + 1) {
                        if self.cursor.current == 1 {
                            if stats.frontend_extra_shot_cleared(base) {
                                self.cursor.select(0);
                            } else {
                                self.cursor.select(2);
                            }
                        }
                        self.cursor.disable_entry(1);
                    }
                    if !stats.frontend_extra_shot_cleared(base + 2) {
                        if self.cursor.current == 2 {
                            if stats.frontend_extra_shot_cleared(base) {
                                self.cursor.select(0);
                            } else {
                                self.cursor.select(1);
                            }
                        }
                        self.cursor.disable_entry(2);
                    }
                }
                self.create_vm(0x64, host);
                self.delete_vm(character + 0x96, host);
                self.create_vm((character + 0x96) as i32, host);
                let id = self.vm_ids.get(character + 0x96).copied().unwrap_or(0);
                if id != 0 {
                    host.interrupt_now(id, 3);
                }
                self.mark_vm_interrupt(
                    character + 0x96,
                    self.cursor.current as i16 + 0x11,
                    host,
                );
                self.set_screen_state(1);
                for shot in 0..3 {
                    self.hide_uncleared_shot_mark(shot, stats, host);
                }
            }
            1 => {
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                }
            }
            2 => {
                self.cursor.previous = self.cursor.current;
                if input.pressed & FRONT_END_INPUT_UP != 0
                    || input.repeated & FRONT_END_INPUT_UP != 0
                {
                    self.cursor.move_by(-1);
                }
                if input.pressed & FRONT_END_INPUT_DOWN != 0
                    || input.repeated & FRONT_END_INPUT_DOWN != 0
                {
                    self.cursor.move_by(1);
                }
                if self.cursor.previous != self.cursor.current {
                    host.play_se(FRONT_END_SOUND_MOVE);
                    self.interrupt_vm_now_three(character + 0x96, host);
                    self.mark_vm_interrupt(
                        character + 0x96,
                        self.cursor.current as i16 + 7,
                        host,
                    );
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    self.set_screen_state(4);
                    host.play_se(FRONT_END_SOUND_CANCEL);
                } else if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    self.set_screen_state(3);
                    host.play_se(FRONT_END_SOUND_SELECT);
                    let script = self.cursor.current + (character as i32 * 3 + 0x3f) * 2;
                    self.child_mark_interrupt(character + 0x96, script, 6, host);
                }
            }
            3 => {
                if self.state_timer.current == 10 {
                    if self.game_state.runtime_flags & 0x10 == 0 {
                        host.selection_transition_started();
                    } else {
                        self.game_state.shot_type = self.cursor.current;
                        self.cursor.push();
                        self.delete_vm(0x64, host);
                        self.set_screen(FrontEndScreen::Stage);
                    }
                }
                if self.state_timer.current >= 40 {
                    self.game_state.shot_type = self.cursor.current;
                    self.cursor.push();
                    if self.game_state.runtime_flags & 0x10 == 0 {
                        self.set_screen(FrontEndScreen::StartGame);
                        if self.game_state.difficulty < 4 {
                            self.selected_stage = 1;
                            self.selected_stage_mirror = 1;
                            self.game_state.selected_stage = 1;
                            self.game_state.next_stage = 1;
                        } else {
                            self.selected_stage = 7;
                            self.selected_stage_mirror = 7;
                            self.game_state.selected_stage = 7;
                            self.game_state.next_stage = 7;
                        }
                        self.next_game_mode = Some(7);
                        host.queue_sound_command("", 5, 6);
                    } else {
                        self.delete_vm(0x64, host);
                        self.set_screen(FrontEndScreen::Stage);
                    }
                }
            }
            4 => {
                if self.state_timer.current >= 6 {
                    self.delete_vm(character + 0x96, host);
                    self.delete_vm(0x64, host);
                    self.set_screen(FrontEndScreen::Character);
                    self.cursor.pop();
                }
            }
            _ => {}
        }
    }

    fn select_practice_stage_cursor(cursor: &mut FrontEndCursor, index: i32) {
        if cursor.count != 0 {
            cursor.current = if index >= cursor.count {
                cursor.count - 1
            } else if index < 0 {
                0
            } else {
                index
            };
        } else {
            cursor.current = index;
        }
    }

    fn update_stage<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        stats: &Statistics,
        host: &mut H,
    ) {
        let character = self.game_state.character.max(0) as usize;
        let shot_type = self.game_state.shot_type.max(0) as usize;
        let difficulty = self.game_state.difficulty.max(0) as usize;
        match self.screen_state {
            0 => {
                self.cursor.count = 6;
                Self::select_practice_stage_cursor(&mut self.cursor, self.stage_cursor);
                self.create_vm(0x6a, host);
                self.create_vm((self.game_state.character + 0x6b) as i32, host);
                self.set_screen_state(1);
            }
            1 => {
                if self.state_timer.current > 10 {
                    self.set_screen_state(2);
                }
            }
            2 => {
                self.cursor.previous = self.cursor.current;
                if input.pressed & FRONT_END_INPUT_UP != 0
                    || input.repeated & FRONT_END_INPUT_UP != 0
                {
                    self.cursor.move_by(-1);
                }
                if input.pressed & FRONT_END_INPUT_DOWN != 0
                    || input.repeated & FRONT_END_INPUT_DOWN != 0
                {
                    self.cursor.move_by(1);
                }
                if self.cursor.previous != self.cursor.current {
                    host.play_se(FRONT_END_SOUND_MOVE);
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    self.set_screen_state(4);
                    host.play_se(FRONT_END_SOUND_CANCEL);
                    self.stage_cursor = self.cursor.current;
                } else if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    if !stats.frontend_practice_stage_available(
                        character,
                        shot_type,
                        difficulty,
                        self.cursor.current.max(0) as usize,
                    ) {
                        host.play_se(FRONT_END_SOUND_INVALID);
                    } else {
                        self.set_screen_state(3);
                        host.play_se(FRONT_END_SOUND_SELECT);
                    }
                    self.stage_cursor = self.cursor.current;
                    self.stage_shortcut = 0;
                }
            }
            3 => {
                if self.state_timer.current == 10 {
                    host.selection_transition_started();
                }
                if self.state_timer.current >= 40 {
                    self.cursor.push();
                    self.set_screen(FrontEndScreen::StartGame);
                    let stage = self.cursor.current + 1;
                    self.selected_stage = stage;
                    self.selected_stage_mirror = stage;
                    self.game_state.selected_stage = stage;
                    self.game_state.next_stage = stage;
                    host.queue_sound_command("", 5, 6);
                    self.next_game_mode = Some(7);
                }
            }
            4 => {
                if self.state_timer.current >= 6 {
                    self.delete_vm(0x6a, host);
                    self.delete_vm((self.game_state.character + 0x6b) as usize, host);
                    self.set_screen(FrontEndScreen::ShotType);
                    self.cursor.pop();
                }
            }
            _ => {}
        }
    }
}

/// Returns the six input bits that count as "confirm" on the title menu.
/// Kept here as a compile-time reminder that `0x1001` is `SHOT | ENTER`.
pub const fn front_end_confirm_mask() -> u16 {
    SHOT | ENTER | FRONT_END_INPUT_CONFIRM
}

const _: () = {
    // Keep the public input constants referenced and in sync with the targets.
    assert!(FRONT_END_INPUT_UP == INPUT_UP);
    assert!(FRONT_END_INPUT_DOWN == DOWN);
    assert!(FRONT_END_INPUT_LEFT == LEFT);
    assert!(FRONT_END_INPUT_RIGHT == RIGHT);
    assert!(FRONT_END_INPUT_CONFIRM == SHOT | ENTER);
    assert!(FRONT_END_INPUT_CANCEL == BOMB | PAUSE);
    assert!(FRONT_END_INPUT_UP == UP);
    assert!(FRONT_END_INPUT_RIGHT == RIGHT && FOCUS == 4 && SKIP == 0x100);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockHost {
        next_id: u32,
        vms: std::collections::HashMap<u32, i32>,
        created: Vec<(u32, i32)>,
        interrupts: Vec<(u32, i16)>,
        immediate: Vec<(u32, i16)>,
        deleted: Vec<u32>,
        sounds: Vec<i32>,
        sprites: Vec<(u32, i32)>,
        draw: Vec<(u32, bool)>,
        cleared: Vec<u32>,
        bgm_started: bool,
        volumes: Option<(i32, i32)>,
        transitions: i32,
        controller_button: Option<i32>,
        unlocked: i32,
    }

    impl MockHost {
        fn add_vm(&mut self, script: i32) -> u32 {
            self.next_id += 1;
            let id = self.next_id;
            self.vms.insert(id, script);
            self.created.push((id, script));
            id
        }
    }

    impl FrontEndHost for MockHost {
        fn play_se(&mut self, sound_id: i32) {
            self.sounds.push(sound_id);
        }
        fn start_title_music(&mut self) {
            self.bgm_started = true;
        }
        fn queue_sound_command(&mut self, _cmd: &str, _op: i32, _arg: i32) {}
        fn apply_volumes(&mut self, bgm: i32, sfx: i32) {
            self.volumes = Some((bgm, sfx));
        }
        fn create_vm(&mut self, script_index: i32) -> u32 {
            self.add_vm(script_index)
        }
        fn create_title_aux_vm(&mut self) -> u32 {
            self.add_vm(-100)
        }
        fn create_ascii_vm(&mut self, script_index: i32, _layer: u32) -> u32 {
            self.add_vm(-200 - script_index)
        }
        fn delete_vm(&mut self, vm_id: u32) {
            self.deleted.push(vm_id);
        }
        fn mark_interrupt(&mut self, vm_id: u32, interrupt: i16) {
            self.interrupts.push((vm_id, interrupt));
        }
        fn interrupt_now(&mut self, vm_id: u32, interrupt: i16) {
            self.immediate.push((vm_id, interrupt));
        }
        fn vm_exists(&self, vm_id: u32) -> bool {
            self.vms.contains_key(&vm_id)
        }
        fn find_child_vm(&mut self, parent_vm_id: u32, script_index: i32) -> u32 {
            // Deterministic synthetic child id derived from parent and script.
            let _ = parent_vm_id;
            self.next_id += 1;
            let id = 100_000 + self.next_id + (script_index as u32 & 0xff) * 1000;
            self.vms.insert(id, script_index);
            id
        }
        fn set_sprite(&mut self, vm_id: u32, sprite_index: i32) {
            self.sprites.push((vm_id, sprite_index));
        }
        fn set_draw_enabled(&mut self, vm_id: u32, enabled: bool) {
            self.draw.push((vm_id, enabled));
        }
        fn clear_flag2(&mut self, vm_id: u32) {
            self.cleared.push(vm_id);
        }
        fn pressed_controller_button(&mut self) -> Option<i32> {
            self.controller_button.take()
        }
        fn selection_transition_started(&mut self) {
            self.transitions += 1;
        }
        fn unlock_practice_records(&mut self) {
            self.unlocked += 1;
        }
    }

    fn press(word: u16) -> InputBinding {
        InputBinding {
            pressed: word,
            current: word,
            ..InputBinding::default()
        }
    }

    fn idle() -> InputBinding {
        InputBinding::default()
    }

    #[test]
    fn cursor_matches_target_edges() {
        let mut c = FrontEndCursor::new(true);
        c.count = 4;
        assert_eq!(c.set_current(-5), 0);
        assert_eq!(c.set_current(99), 3);
        assert_eq!(c.set_current(2), 2);
        c.select(-2);
        assert_eq!(c.current, -2);
        c.select(77);
        assert_eq!(c.current, 3);
        c.current = 0;
        c.disable_entry(1);
        assert_eq!(c.move_by(1), 2);
        assert_eq!(c.move_by(1), 3);
        assert_eq!(c.move_by(1), 0);
        c.push();
        c.count = 10;
        c.current = 7;
        c.pop();
        assert_eq!(c.count, 4);
        assert_eq!(c.current, 0);

        let mut no_wrap = FrontEndCursor::new(false);
        no_wrap.count = 3;
        no_wrap.current = 0;
        assert_eq!(no_wrap.move_by(-1), 0);
        no_wrap.current = 2;
        assert_eq!(no_wrap.move_by(1), 2);
    }

    #[test]
    fn main_menu_opens_and_enters_options() {
        let mut host = MockHost::default();
        let mut fe = FrontEndController::new();
        let stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let input = idle();

        fe.update(&input, &stats, &mut cfg, &mut host);
        assert!(host.bgm_started);
        assert_eq!(fe.screen, FrontEndScreen::MainMenu);
        assert_eq!(fe.screen_state, 1);
        assert!(fe.vm_ids[0x58] != 0);
        assert!(fe.vm_ids[0x5a] != 0);
        assert!(fe.title_aux_vm_id != 0);

        for _ in 0..11 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);

        fe.update(&press(FRONT_END_INPUT_CONFIRM), &stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        assert!(host.sounds.contains(&0x20));

        for _ in 0..31 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::MainMenuReturn);
        assert_eq!(fe.screen_state, 1);

        for _ in 0..11 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        assert_eq!(fe.cursor.count, 8);
        assert_eq!(fe.cursor.current, 0);

        // Move down once: entry 1 (Extra) is disabled with a fresh profile.
        let down = InputBinding {
            repeated: FRONT_END_INPUT_DOWN,
            current: FRONT_END_INPUT_DOWN,
            ..InputBinding::default()
        };
        fe.update(&down, &stats, &mut cfg, &mut host);
        assert_eq!(fe.cursor.current, 2);

        // Select item 6 (Options).
        fe.cursor.select(6);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        for _ in 0..20 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::Options);
        assert_eq!(fe.screen_state, 0);
        assert_eq!(fe.cursor.save_depth, 1);

        // Options initialize -> opening -> active.
        fe.update(&input, &stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 1);
        for _ in 0..8 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);

        // Move to BGM volume and raise/lower it.
        cfg.bgm_volume = 50;
        fe.cursor.select(1);
        let right = InputBinding {
            repeated: FRONT_END_INPUT_RIGHT,
            current: FRONT_END_INPUT_RIGHT,
            ..InputBinding::default()
        };
        fe.update(&right, &stats, &mut cfg, &mut host);
        assert_eq!(cfg.bgm_volume, 55);
        assert_eq!(host.volumes, Some((55, 80)));
        let left = InputBinding {
            repeated: FRONT_END_INPUT_LEFT,
            current: FRONT_END_INPUT_LEFT,
            ..InputBinding::default()
        };
        fe.update(&left, &stats, &mut cfg, &mut host);
        assert_eq!(cfg.bgm_volume, 50);

        // Reset item (4) restores defaults.
        fe.cursor.select(4);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &stats, &mut cfg, &mut host);
        assert_eq!(cfg.bgm_volume, 100);
        assert_eq!(cfg.sfx_volume, 80);
        assert_eq!(cfg.hint_mode, 0);

        // Close options via cancel -> key? target cursor 5 back to main menu.
        fe.cursor.select(5);
        fe.update(&press(FRONT_END_INPUT_CANCEL), &stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        for _ in 0..12 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::MainMenuReturn);
        assert_eq!(fe.cursor.save_depth, 0);
    }

    #[test]
    fn key_config_swaps_bindings_and_commits() {
        let mut host = MockHost::default();
        let mut fe = FrontEndController::new();
        let stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let input = idle();

        fe.set_screen(FrontEndScreen::KeyConfig);
        fe.update(&input, &stats, &mut cfg, &mut host);
        for _ in 0..8 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        assert_eq!(fe.key_config_bindings, [0, 1, 2, 3, 4]);

        // Bind shot to controller button 1 (already bomb) -> swap.
        fe.cursor.select(FRONT_END_KEY_CONFIG_SHOT as i32);
        host.controller_button = Some(1);
        fe.update(&input, &stats, &mut cfg, &mut host);
        assert_eq!(fe.key_config_bindings[0], 1);
        assert_eq!(fe.key_config_bindings[1], 0);

        // Confirm on Exit commits to configuration.
        fe.cursor.select(FRONT_END_KEY_CONFIG_EXIT);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        assert_eq!(cfg.key_bindings[0], 1);
        assert_eq!(cfg.key_bindings[1], 0);
        for _ in 0..12 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::Options);
    }

    #[test]
    fn selection_flow_reaches_start_game() {
        let mut host = MockHost::default();
        let mut fe = FrontEndController::new();
        let stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let input = idle();
        fe.game_state.difficulty = 2;
        fe.game_state.character = 0;
        fe.game_state.difficulty = 2;
        fe.cursor.count = 4;
        fe.cursor.set_current(2);

        // Difficulty: init -> opening -> active.
        fe.set_screen(FrontEndScreen::Difficulty);
        fe.update(&input, &stats, &mut cfg, &mut host);
        for _ in 0..8 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        for _ in 0..16 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::Character);
        assert_eq!(fe.game_state.difficulty, 2);
        assert_eq!(fe.game_state.character, 0);

        // Character: init -> active -> confirm -> confirmed -> ShotType.
        fe.update(&input, &stats, &mut cfg, &mut host);
        for _ in 0..8 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        for _ in 0..16 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::ShotType);
        assert_eq!(fe.game_state.character, 0);

        // ShotType: init -> active -> confirm -> confirmed -> StartGame/mode 7.
        fe.update(&input, &stats, &mut cfg, &mut host);
        for _ in 0..8 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        for _ in 0..40 {
            fe.update(&input, &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::StartGame);
        assert_eq!(fe.next_game_mode, Some(7));
        assert_eq!(fe.game_state.selected_stage, 1);
        assert_eq!(fe.game_state.next_stage, 1);
        assert_eq!(fe.selected_stage, 1);
        assert_eq!(fe.game_state.character, 0);
    }

    #[test]
    fn extra_menu_disabled_without_clear_and_stage_availability() {
        let mut host = MockHost::default();
        let mut fe = FrontEndController::new();
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        fe.set_screen(FrontEndScreen::MainMenuReturn);
        fe.update(&idle(), &stats, &mut cfg, &mut host);
        fe.cursor.count = 8;
        assert_eq!(fe.cursor.disabled_entries[0], 1);

        // Extra difficulty with no clear disables both characters.
        fe.game_state.difficulty = 4;
        fe.cursor.count = 2;
        fe.cursor.current = 0;
        fe.cursor.disabled_entry_count = 0;
        fe.set_screen(FrontEndScreen::Character);
        fe.update(&idle(), &stats, &mut cfg, &mut host);
        assert_eq!(fe.cursor.current, 0);
        assert_eq!(fe.cursor.disabled_entry_count, 2);

        // Unlocking the profile makes every practice stage available.
        stats.frontend_unlock_practice_records();
        assert!(stats.frontend_practice_stage_available(0, 0, 1, 2));
        let mut fe2 = FrontEndController::new();
        fe2.game_state.character = 0;
        fe2.game_state.shot_type = 0;
        fe2.game_state.difficulty = 1;
        fe2.stage_cursor = 2;
        fe2.set_screen(FrontEndScreen::Stage);
        // init/open/active -> confirm
        fe2.update(&idle(), &stats, &mut cfg, &mut host);
        for _ in 0..12 {
            fe2.update(&idle(), &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe2.screen_state, 2);
        assert_eq!(fe2.cursor.current, 2);
        fe2.update(&press(FRONT_END_INPUT_CONFIRM), &stats, &mut cfg, &mut host);
        assert_eq!(fe2.screen_state, 3);
        for _ in 0..40 {
            fe2.update(&idle(), &stats, &mut cfg, &mut host);
        }
        assert_eq!(fe2.next_game_mode, Some(7));
        assert_eq!(fe2.selected_stage, 3);
        assert_eq!(fe2.game_state.selected_stage, 3);

        // `clear_flag2` path when the difficulty clear counter is zero.
        let mut fe3 = FrontEndController::new();
        fe3.game_state.character = 0;
        fe3.game_state.shot_type = 0;
        fe3.game_state.difficulty = 0;
        fe3.set_screen(FrontEndScreen::ShotType);
        fe3.update(&idle(), &stats, &mut cfg, &mut host);
        assert!(!host.cleared.is_empty());
    }
}
