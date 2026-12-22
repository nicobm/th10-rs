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
use crate::core::result::{
    FRONT_END_STAGE_NAMES, REPLAY_CHARACTER_NAMES, REPLAY_COMPLETION_NAMES, RESULT_ALPHABET,
    ReplayPreview,
};
use crate::core::types::Float3;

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

pub const REPLAY_DIFFICULTY_NAMES: [&str; 5] = [
    "Easy   ", "Normal ", "Hard   ", "Lunatic", "Extra  ",
];

pub const MUSIC_WARNING_LINES: [&str; 8] = [
    "　",
    "　　＊＊選択した曲はまだゲーム中で再生されていません＊＊",
    " ",
    "　　　　曲のコメントがネタバレになる恐れがあります。",
    "　　　　　　　　　それでも再生しますか？",
    "　",
    "　　　再生したい方はもう一度決定ボタンを押してください",
    "　　　再生したくない方は、カーソルを移動してください",
];

pub const MUSIC_SEEN_OFFSET: usize = 0x1d892;

#[derive(Clone, Debug, PartialEq)]
pub struct FrontEndTextRow {
    pub position: Float3,
    pub color: u32,
    pub text: String,
    pub shadow: bool,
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
    fn load_replay_preview(&mut self, _filename: &str) -> Option<ReplayPreview> {
        None
    }
    fn list_extra_replays(&mut self) -> Vec<String> {
        Vec::new()
    }
    fn ensure_selection_vm(&mut self) {}
    fn trigger_stage_transition(&mut self, _kind: i32, _frames: i32) {}
    fn start_replay_playback(&mut self, _filename: &str, _header: &crate::formats::replay::DataHeader, _stage: i32) {}
    fn queue_music_load(&mut self, _path: &str, _slot: i32) {}
    fn queue_music_play(&mut self, _slot: i32, _track: i32) {}
    fn music_comment_file(&mut self) -> Option<Vec<u8>> {
        None
    }
    fn create_text_vm(&mut self, _script_index: i32, _layer: u32) -> u32 {
        0
    }
    fn create_front_resource_vm(&mut self, _script_index: i32) -> u32 {
        0
    }
    fn draw_text_left(&mut self, _vm_id: u32, _color: u32, _text: &str) {}
    fn draw_text_centered(&mut self, _vm_id: u32, _color: u32, _text: &str) {}
    fn set_vm_draw_flag2(&mut self, _vm_id: u32, _enabled: bool) {}
    fn start_position_interpolation(
        &mut self,
        _vm_id: u32,
        _duration: i32,
        _initial: Float3,
        _final: Float3,
        _mode: i32,
    ) {}
    fn timestamp_now(&mut self) -> i32 {
        0
    }
    fn stamp_active_replay(&mut self, _timestamp: i32, _completion_state: i32) {}
    fn save_active_replay(
        &mut self,
        _filename: &str,
        _name: &str,
        _header: &crate::formats::replay::DataHeader,
    ) -> Option<ReplayPreview> {
        None
    }
    fn destroy_active_replay(&mut self) {}
    fn update_practice_secret(&mut self, _pressed_any_start: bool) {}
    fn music_file(&mut self) -> Option<Vec<u8>> {
        None
    }
    fn get_vm_position(&self, _vm_id: u32) -> Float3 {
        Float3::ZERO
    }
    fn set_vm_position(&mut self, _vm_id: u32, _position: Float3) {}
    fn score_entry_startup_suffix(&mut self) -> i8 {
        0
    }
    fn score_entry_slowdown_rate(&mut self) -> f32 {
        0.0
    }
    fn start_demo_replay(&mut self, _path: &str) -> bool {
        false
    }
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
    pub transition_mode: i32,
    pub game_state: GameScoreState,
    pub next_game_mode: Option<i32>,
    pub bgm_attenuation: i32,
    pub sfx_attenuation: i32,
    pub score_entry_name: [u8; 9],
    pub score_entry_name_cursor: i32,
    pub replay_files: Vec<Option<ReplayPreview>>,
    pub replay_list_offset: i32,
    pub selected_replay: i32,
    pub selected_replay_stage: i32,
    pub replay_cursor: i32,
    pub replay_save_header: Option<crate::formats::replay::DataHeader>,
    pub music_track_count: i32,
    pub music_comment_line: i32,
    pub music_selected_track: i32,
    pub music_warning: i32,
    pub music_list_offset: i32,
    pub music_paths: Vec<String>,
    pub music_titles: Vec<String>,
    pub music_comments: Vec<[String; 8]>,
    pub music_row_vm_ids: [u32; 20],
    pub music_comment_vm_ids: [u32; 8],
    pub score_entry_unavailable: i32,
    pub score_entry_keyboard_cursor: FrontEndCursor,
    pub supervisor_flags: u32,
    pub idle_frames: i32,
    pub next_demo: i32,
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
            transition_mode: 0,
            game_state: GameScoreState::default(),
            next_game_mode: None,
            bgm_attenuation: 0,
            sfx_attenuation: 0,
            score_entry_name: *b"        \0",
            score_entry_name_cursor: 0,
            replay_files: (0..50).map(|_| None).collect(),
            replay_list_offset: 0,
            selected_replay: 0,
            selected_replay_stage: 0,
            replay_cursor: 0,
            replay_save_header: None,
            music_track_count: 0,
            music_comment_line: 0,
            music_selected_track: 0,
            music_warning: 0,
            music_list_offset: 0,
            music_paths: Vec::new(),
            music_titles: Vec::new(),
            music_comments: Vec::new(),
            music_row_vm_ids: [0; 20],
            music_comment_vm_ids: [0; 8],
            score_entry_unavailable: 0,
            score_entry_keyboard_cursor: FrontEndCursor::default(),
            supervisor_flags: 0,
            idle_frames: 0,
            next_demo: 0,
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
        stats: &mut Statistics,
        cfg: &mut Config,
        host: &mut H,
    ) {
        self.update_idle_demo(input, host);
        match self.screen {
            FrontEndScreen::Initialize => {
                // The original marks VMs from ANM slots 6/7/2/3/0 for deletion
                // before entering the menu; the manager keeps those ANMs live.
                if self.transition_mode == 3 {
                    // Return from an ending: high-score name entry.
                    self.cursor.count = 10;
                    self.cursor.select(0);
                    self.cursor.push();
                    self.set_screen(FrontEndScreen::ScoreEntry);
                    self.create_vm(0x5b, host);
                    self.mark_vm_interrupt(0x5b, 9, host);
                    self.transition_mode = 1;
                    self.front_end_flags |= FRONT_END_DRAW_CALLBACK_UNLOCKED;
                    self.update_score_entry(input, stats, host);
                } else {
                    if self.front_end_flags & FRONT_END_FLAG_DEMO_TRANSITION == 0 {
                        host.queue_music_load("bgm/th10_02.wav", 0);
                        Self::front_end_play_music(host, stats, 0, 0);
                    } else {
                        self.game_state.difficulty = self.saved_difficulty;
                    }
                    self.front_end_flags &= !FRONT_END_FLAG_DEMO_TRANSITION;
                    match self.transition_mode {
                        0 => {
                            self.set_screen(FrontEndScreen::MainMenu);
                            self.transition_mode = 1;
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
                        2 => {
                            // Return from a replay/demo: open the replay list at
                            // the fifth menu entry with the draw callback unlocked.
                            self.cursor.count = 10;
                            self.cursor.select(3);
                            self.cursor.push();
                            self.set_screen(FrontEndScreen::Replay);
                            self.create_vm(0x5b, host);
                            self.mark_vm_interrupt(0x5b, 9, host);
                            self.transition_mode = 1;
                            self.front_end_flags |= FRONT_END_DRAW_CALLBACK_UNLOCKED;
                            self.update_replay(input, host);
                        }
                        _ => {
                            self.set_screen(FrontEndScreen::MainMenu);
                            self.transition_mode = 1;
                            self.update_main_menu(input, host);
                        }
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
            FrontEndScreen::Replay => self.update_replay(input, host),
            FrontEndScreen::ReplaySave => self.update_replay_save(input, stats, host),
            FrontEndScreen::Practice => self.update_practice(input, stats, host),
            FrontEndScreen::MusicRoom => self.update_music_room(input, stats, host),
            FrontEndScreen::ScoreEntry => self.update_score_entry(input, stats, host),
        }
        self.state_timer.tick();
    }

    fn queue_sound_command<H: FrontEndHost>(&self, host: &mut H, cmd: &str, op: i32, arg: i32) {
        host.queue_sound_command(cmd, op, arg);
    }

    /// `FrontEndPlayMusic` (0x420B10): queue playback on `slot` and publish
    /// the profile music-seen byte `0x1d892 + track`. The original queues the
    /// command before writing the profile byte; target callers include the
    /// title/menu BGM (track 0), score-entry BGM (track 17), stage `musicIndex`
    /// and dialogue event18 `value28` (the latter two are handled by app hosts).
    fn front_end_play_music<H: FrontEndHost>(
        host: &mut H,
        stats: &mut Statistics,
        slot: i32,
        track: i32,
    ) {
        host.queue_music_play(slot, track);
        if let Ok(index) = usize::try_from(track) {
            stats.set_profile_byte(MUSIC_SEEN_OFFSET + index, 1);
        }
    }

    /// `GameQueueScaledSoundCommand`: the fade-out argument follows the
    /// current ANM game speed before being queued as SOUND_COMMAND_FADE_BGM.
    fn queue_scaled_fade<H: FrontEndHost>(&self, host: &mut H, magnitude: f32) {
        let argument = crate::core::sound::scaled_sound_fade_argument(
            magnitude,
            crate::core::timer::anm_game_speed(),
        );
        host.queue_sound_command("", crate::core::sound::SOUND_COMMAND_FADE_BGM, argument);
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
                        self.queue_scaled_fade(host, 6.0);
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

    pub const DEMO_PATHS: [&'static str; 4] = [
        "demo/demo1.rpy",
        "demo/demo2.rpy",
        "demo/demo3.rpy",
        "demo/demo0.rpy",
    ];

    /// `FrontEndUpdateIdleDemo`: after 900 idle frames on the main menu or
    /// return menu, load the next attract replay and request mode 12.
    fn update_idle_demo<H: FrontEndHost>(&mut self, input: &InputBinding, host: &mut H) {
        if self.screen != FrontEndScreen::MainMenu
            && self.screen != FrontEndScreen::MainMenuReturn
        {
            return;
        }
        self.idle_frames += 1;
        if input.current & 0x160b != 0 {
            self.idle_frames = 0;
            return;
        }
        if self.idle_frames < 900 {
            return;
        }
        self.idle_frames = 900;
        let index = self.next_demo.rem_euclid(4) as usize;
        let path = Self::DEMO_PATHS[index];
        let Some(preview) = host.load_replay_preview(path) else {
            self.next_demo = (self.next_demo + 1).rem_euclid(4);
            return;
        };
        let mut stage = 0usize;
        while stage < 8 && !preview.has_stage(stage) {
            stage += 1;
        }
        if stage >= 8 {
            self.next_demo = (self.next_demo + 1).rem_euclid(4);
            return;
        }
        self.next_demo = (self.next_demo + 1).rem_euclid(4);
        if !host.start_demo_replay(path) {
            return;
        }
        self.selected_stage = stage as i32;
        self.selected_stage_mirror = stage as i32;
        self.game_state.selected_stage = stage as i32;
        self.game_state.next_stage = stage as i32;
        self.game_state.character = preview.header.character.clamp(0, 1);
        self.game_state.shot_type = preview.header.shot_type.clamp(0, 2);
        self.saved_difficulty = self.game_state.difficulty;
        self.game_state.difficulty = preview.header.difficulty.clamp(0, 4);
        self.front_end_flags |= FRONT_END_FLAG_DEMO_TRANSITION;
        self.transition_mode = i32::from(self.screen != FrontEndScreen::MainMenu);
        self.next_game_mode = Some(12);
        self.idle_frames = 0;
    }

    /// `FrontEndControllerView::UpdateReplay` (0x4315C0).
    fn update_replay<H: FrontEndHost>(&mut self, input: &InputBinding, host: &mut H) {
        match self.screen_state {
            0 => {
                self.cursor.count = 25;
                let saved = self.replay_cursor;
                self.replay_cursor = 0;
                self.cursor.set_current(saved);
                let existing = self.vm_ids.get(0x5e).copied().unwrap_or(0);
                if existing == 0 || !host.vm_exists(existing) {
                    self.create_vm(0x5e, host);
                    let aux = host.create_ascii_vm(8, FRONT_END_RENDER_LAYER);
                    self.difficulty_aux_vm_id = aux;
                }
                self.create_vm(0x65, host);
                self.set_screen_state(1);
                self.replay_files.fill(None);
                for replay_number in 1..=25 {
                    let filename = format!("th10_{replay_number:02}.rpy");
                    self.replay_files[replay_number - 1] =
                        host.load_replay_preview(&filename);
                }
                let extras = host.list_extra_replays();
                for (index, filename) in extras.into_iter().take(25).enumerate() {
                    self.replay_files[25 + index] = host.load_replay_preview(&filename);
                }
                self.replay_list_offset = 0;
                // Fall through to the opening timer check (timer is 0).
                if self.state_timer.current > 6 {
                    self.screen_state = 2;
                    self.state_timer.set_current(0);
                }
            }
            1 => {
                if self.state_timer.current > 6 {
                    self.screen_state = 2;
                    self.state_timer.set_current(0);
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
                    self.set_screen_state(5);
                    host.play_se(FRONT_END_SOUND_CANCEL);
                } else if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    let current = self.cursor.current.max(0) as usize;
                    if self.replay_files.get(current).and_then(|f| f.as_ref()).is_some() {
                        self.set_screen_state(4);
                        self.selected_replay = self.cursor.current;
                        self.cursor.push();
                        host.play_se(FRONT_END_SOUND_SELECT);
                        self.cursor.count = 7;
                        self.cursor.select(0);
                        for stage in 0..7usize {
                            let missing = self
                                .replay_files
                                .get(self.selected_replay.max(0) as usize)
                                .and_then(|f| f.as_ref())
                                .is_none_or(|preview| !preview.has_stage(stage + 1));
                            if missing {
                                self.cursor.disable_entry(stage as i32);
                            }
                        }
                        self.cursor.move_by(-1);
                        self.cursor.move_by(1);
                    }
                }
            }
            4 => {
                if self.state_timer.current < 15 {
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
                    host.play_se(FRONT_END_SOUND_MOVE);
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    self.cursor.pop();
                    self.cursor.count = 25;
                    self.cursor.disabled_entry_count = 0;
                    self.set_screen_state(2);
                    host.play_se(FRONT_END_SOUND_CANCEL);
                } else if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    self.selected_replay_stage = self.cursor.current;
                    self.set_screen_state(3);
                }
            }
            3 => {
                if self.state_timer.current == 2 {
                    host.trigger_stage_transition(0x2b, 5);
                    host.ensure_selection_vm();
                }
                if self.state_timer.current >= 32 {
                    self.set_screen(FrontEndScreen::StartGame);
                    let stage = self.selected_replay_stage + 1;
                    self.selected_stage = stage;
                    self.selected_stage_mirror = stage;
                    self.game_state.selected_stage = stage;
                    self.game_state.next_stage = stage;
                    self.queue_scaled_fade(host, 6.0);
                    self.next_game_mode = Some(12);
                    self.transition_mode = 2;
                    let replay_index = self.selected_replay.max(0) as usize;
                    if let Some(preview) = self
                        .replay_files
                        .get(replay_index)
                        .and_then(|f| f.as_ref())
                        .cloned()
                    {
                        self.game_state.character = preview.header.character;
                        self.game_state.shot_type = preview.header.shot_type;
                        self.game_state.difficulty = preview.header.difficulty;
                        host.start_replay_playback(&preview.path, &preview.header, stage);
                    }
                    self.replay_cursor = self.selected_replay;
                }
            }
            5 => {
                if self.state_timer.current >= 6 {
                    self.replay_files.fill(None);
                    self.delete_vm(0x65, host);
                    self.mark_vm_interrupt(0x5a, 8, host);
                    self.mark_vm_interrupt(0x5b, 8, host);
                    self.delete_vm(0x5e, host);
                    if self.difficulty_aux_vm_id != 0 {
                        host.mark_interrupt(self.difficulty_aux_vm_id, 1);
                    }
                    self.set_screen(FrontEndScreen::MainMenuReturn);
                    self.cursor.pop();
                }
            }
            _ => {}
        }
    }

    /// `DrawReplay` (0x431BA0): row layout for the replay file/stage screens.
    pub fn draw_replay_rows(&self) -> Vec<FrontEndTextRow> {
        let mut rows = Vec::new();
        match self.screen_state {
            4 => {
                let Some(preview) = self
                    .replay_files
                    .get(self.selected_replay.max(0) as usize)
                    .and_then(|f| f.as_ref())
                else {
                    return rows;
                };
                let data = &preview.header;
                let mut position = Float3::new(80.0, 80.0, 0.0);
                if self.state_timer.current < 10 {
                    position.y = (10.0 - self.state_timer.subframe)
                        * (self.selected_replay * 15) as f32
                        * 0.1
                        + 80.0;
                }
                let time = timestamp_parts(data.timestamp);
                rows.push(FrontEndTextRow {
                    position,
                    color: 0xffff_ffff,
                    shadow: true,
                    text: format!(
                        "No.{:02} {} {:02}/{:02}/{:02} {:02}:{:02} {} {} {} {:.1}%",
                        self.selected_replay + 1,
                        data.name_string(),
                        time.0.rem_euclid(100),
                        time.1,
                        time.2,
                        time.3,
                        time.4,
                        REPLAY_CHARACTER_NAMES[(data.character.clamp(0, 1) * 3
                            + data.shot_type.clamp(0, 2)) as usize],
                        REPLAY_DIFFICULTY_NAMES[data.difficulty.clamp(0, 4) as usize],
                        REPLAY_COMPLETION_NAMES[data.completion_state.clamp(0, 9) as usize],
                        data.slow_rate
                    ),
                });
                if self.state_timer.current >= 10 {
                    position.x = 220.0;
                    position.y = 128.0;
                    for (stage, stage_name) in FRONT_END_STAGE_NAMES
                        .iter()
                        .enumerate()
                        .take(8)
                        .skip(1)
                    {
                        let color = if self.cursor.current == stage as i32 - 1 {
                            0xffff_ff00
                        } else {
                            0xff80_8080
                        };
                        let text = if !preview.has_stage(stage) {
                            format!("{stage_name}  ---------")
                        } else if stage < 6 && preview.has_stage(stage + 1) {
                            if let Some(next) = preview.stage_headers.get(stage + 1).copied().flatten() {
                                format!(
                                    "{stage_name}  {:08}{}",
                                    next.score,
                                    next.unknown_1b4 as i32
                                )
                            } else {
                                format!("{stage_name}  ---------")
                            }
                        } else {
                            format!(
                                "{stage_name}  {:08}{}",
                                data.score,
                                data.unknown_060 as i32
                            )
                        };
                        rows.push(FrontEndTextRow {
                            position,
                            color,
                            shadow: true,
                            text,
                        });
                        position.y += 18.0;
                    }
                }
            }
            2 => {
                let mut position = Float3::new(58.0, 80.0, 0.0);
                for replay_index in 0..25usize {
                    let color = if self.cursor.current == replay_index as i32 {
                        0xffff_ff00
                    } else {
                        0xff80_8080
                    };
                    let text = if let Some(preview) =
                        self.replay_files.get(replay_index).and_then(|f| f.as_ref())
                    {
                        let data = &preview.header;
                        let time = timestamp_parts(data.timestamp);
                        format!(
                            "No.{:02} {} {:02}/{:02}/{:02} {:02}:{:02} {} {} {} {:.1}%",
                            replay_index + 1,
                            data.name_string(),
                            time.0.rem_euclid(100),
                            time.1,
                            time.2,
                            time.3,
                            time.4,
                            REPLAY_CHARACTER_NAMES[(data.character.clamp(0, 1) * 3
                                + data.shot_type.clamp(0, 2)) as usize],
                            REPLAY_DIFFICULTY_NAMES[data.difficulty.clamp(0, 4) as usize],
                            REPLAY_COMPLETION_NAMES
                                [data.completion_state.clamp(0, 9) as usize],
                            data.slow_rate
                        )
                    } else {
                        format!(
                            "No.{:02} -------- --/--/-- --:-- ------- ------- --- ---%",
                            replay_index + 1
                        )
                    };
                    rows.push(FrontEndTextRow {
                        position,
                        color,
                        shadow: true,
                        text,
                    });
                    position.y += 15.0;
                }
            }
            _ => {}
        }
        rows
    }

    fn replay_save_write_char(&mut self, value: u8) {
        let alphabet_len = RESULT_ALPHABET.len() as i32;
        if self.score_entry_name_cursor < 8 {
            self.score_entry_name[self.score_entry_name_cursor as usize] = value;
            self.score_entry_name_cursor += 1;
            if self.score_entry_name_cursor >= 8 {
                self.score_entry_keyboard_cursor.set_current(alphabet_len - 1);
            }
        } else {
            self.score_entry_name[(self.score_entry_name_cursor - 1) as usize] = value;
        }
    }

    /// `FrontEndControllerView::UpdateReplaySave` (0x433570).
    fn update_replay_save<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        stats: &mut Statistics,
        host: &mut H,
    ) {
        match self.screen_state {
            0 => {
                self.cursor.count = 25;
                self.cursor.wraps = 1;
                self.cursor.select(0);
                self.selected_stage = 8;
                self.selected_stage_mirror = 8;
                self.game_state.selected_stage = 8;
                self.game_state.next_stage = 8;
                self.replay_files.fill(None);
                for replay_number in 1..=25 {
                    let filename = format!("th10_{replay_number:02}.rpy");
                    self.replay_files[replay_number - 1] =
                        host.load_replay_preview(&filename);
                }
                self.create_vm(0x69, host);
                self.set_screen_state(1);
                // Fall through to opening timer check.
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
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
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    self.set_screen_state(4);
                    host.play_se(FRONT_END_SOUND_CANCEL);
                } else if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    self.selected_replay = self.cursor.current;
                    self.score_entry_keyboard_cursor.select(0);
                    self.score_entry_keyboard_cursor.count = RESULT_ALPHABET.len() as i32;
                    self.score_entry_keyboard_cursor.wraps = 1;
                    let timestamp = host.timestamp_now();
                    host.stamp_active_replay(timestamp, 8);
                    let mut header = self
                        .replay_files
                        .get(self.cursor.current.max(0) as usize)
                        .and_then(|f| f.as_ref())
                        .map(|preview| preview.header.clone())
                        .unwrap_or_default();
                    header.timestamp = timestamp;
                    header.completion_state = 8;
                    self.replay_save_header = Some(header);
                    for (i, slot) in self.score_entry_name.iter_mut().enumerate() {
                        *slot = stats.profile_byte(0x1d878 + i);
                    }
                    self.score_entry_name[8] = 0;
                    self.score_entry_name_cursor = 0;
                    let current_name = self.score_entry_name_string();
                    if current_name != "        " {
                        self.score_entry_keyboard_cursor.move_by(-1);
                    }
                    let mut length = 8i32;
                    while length > 0 && self.score_entry_name[(length - 1) as usize] == b' ' {
                        length -= 1;
                    }
                    self.score_entry_name_cursor = length;
                    host.play_se(FRONT_END_SOUND_SELECT);
                    self.set_screen_state(3);
                }
            }
            3 => {
                self.score_entry_keyboard_cursor.previous =
                    self.score_entry_keyboard_cursor.current;
                if input.is_repeated(FRONT_END_INPUT_UP) {
                    self.score_entry_keyboard_cursor.move_by(-13);
                }
                if input.is_repeated(FRONT_END_INPUT_DOWN) {
                    self.score_entry_keyboard_cursor.move_by(13);
                }
                if input.is_repeated(FRONT_END_INPUT_LEFT) {
                    if self.score_entry_keyboard_cursor.current % 13 != 0 {
                        self.score_entry_keyboard_cursor.move_by(-1);
                    } else {
                        self.score_entry_keyboard_cursor.move_by(12);
                    }
                }
                if input.is_repeated(FRONT_END_INPUT_RIGHT) {
                    if self.score_entry_keyboard_cursor.current % 13 != 12 {
                        self.score_entry_keyboard_cursor.move_by(1);
                    } else {
                        self.score_entry_keyboard_cursor.move_by(-12);
                    }
                }
                if self.score_entry_keyboard_cursor.previous
                    != self.score_entry_keyboard_cursor.current
                {
                    host.play_se(FRONT_END_SOUND_MOVE);
                }
                if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    let length = RESULT_ALPHABET.len() as i32;
                    let key = self.score_entry_keyboard_cursor.current;
                    if key < length - 3 {
                        let ch = RESULT_ALPHABET.as_bytes()[key as usize];
                        self.replay_save_write_char(ch);
                    } else if key == length - 3 {
                        self.replay_save_write_char(b' ');
                    } else if key == length - 2 {
                        if self.score_entry_name_cursor == 0 {
                            self.score_entry_keyboard_cursor.previous =
                                self.score_entry_keyboard_cursor.current;
                            // Reference breaks out of the switch before sounds/cancel.
                            return;
                        }
                        self.score_entry_name_cursor -= 1;
                        self.score_entry_name[self.score_entry_name_cursor as usize] = b' ';
                    } else if key == length - 1 {
                        host.play_se(FRONT_END_SOUND_UNLOCK);
                        let filename = format!("th10_{:02}.rpy", self.cursor.current + 1);
                        let slot = self.cursor.current.clamp(0, 24) as usize;
                        self.replay_files[slot] = None;
                        let name = self.score_entry_name_string();
                        let header = self
                            .replay_save_header
                            .clone()
                            .unwrap_or_default();
                        let preview = host.save_active_replay(&filename, &name, &header);
                        self.replay_files[slot] = preview.or_else(|| {
                            let mut saved = header.clone();
                            let copy_len = name.len().min(8);
                            saved.replay_name = [0; 9];
                            saved.replay_name[..copy_len]
                                .copy_from_slice(&name.as_bytes()[..copy_len]);
                            for byte in saved.replay_name.iter_mut().skip(copy_len).take(8 - copy_len) {
                                *byte = b' ';
                            }
                            Some(ReplayPreview::from_header(saved))
                        });
                        let mut i = 0;
                        while i < 9 {
                            let byte = self.score_entry_name[i];
                            stats.set_profile_byte(0x1d878 + i, byte);
                            if byte == 0 {
                                break;
                            }
                            i += 1;
                        }
                        self.set_screen_state(2);
                    }
                    host.play_se(FRONT_END_SOUND_SELECT);
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    if self.score_entry_name_cursor == 0 {
                        self.set_screen_state(2);
                    } else {
                        host.play_se(FRONT_END_SOUND_CANCEL);
                        self.score_entry_name_cursor -= 1;
                        self.score_entry_name[self.score_entry_name_cursor as usize] = b' ';
                    }
                }
            }
            4 => {
                if self.state_timer.current >= 6 {
                    self.delete_vm(0x69, host);
                    self.mark_vm_interrupt(0x5a, 8, host);
                    self.mark_vm_interrupt(0x5b, 8, host);
                    self.delete_vm(0x5e, host);
                    if self.difficulty_aux_vm_id != 0 {
                        host.mark_interrupt(self.difficulty_aux_vm_id, 1);
                    }
                    self.set_screen(FrontEndScreen::MainMenuReturn);
                    self.cursor.pop();
                    host.destroy_active_replay();
                    host.queue_music_load("bgm/th10_02.wav", 0);
                    Self::front_end_play_music(host, stats, 0, 0);
                    self.replay_files.fill(None);
                    self.replay_save_header = None;
                }
            }
            _ => {}
        }
    }

    pub fn score_entry_name_string(&self) -> String {
        let end = self
            .score_entry_name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.score_entry_name.len());
        String::from_utf8_lossy(&self.score_entry_name[..end]).into_owned()
    }

    /// `DrawReplaySave` (0x433B30): file list and name-entry keyboard rows.
    pub fn draw_replay_save_rows(&self) -> Vec<FrontEndTextRow> {
        let mut rows = Vec::new();
        match self.screen_state {
            2 => {
                let mut position = Float3::new(58.0, 80.0, 0.0);
                for slot in 0..25usize {
                    let color = if self.cursor.current == slot as i32 {
                        0xffff_ff00
                    } else {
                        0xff80_8080
                    };
                    let text = if let Some(preview) =
                        self.replay_files.get(slot).and_then(|f| f.as_ref())
                    {
                        let data = &preview.header;
                        let (year, month, day, hour, minute) = timestamp_parts(data.timestamp);
                        format!(
                            "No.{:02} {} {:02}/{:02}/{:02} {:02}:{:02} {} {} {} {:.1}%",
                            slot + 1,
                            data.name_string(),
                            year.rem_euclid(100),
                            month,
                            day,
                            hour,
                            minute,
                            REPLAY_CHARACTER_NAMES[(data.character.clamp(0, 1) * 3
                                + data.shot_type.clamp(0, 2)) as usize],
                            REPLAY_DIFFICULTY_NAMES[data.difficulty.clamp(0, 4) as usize],
                            REPLAY_COMPLETION_NAMES[data.completion_state.clamp(0, 9) as usize],
                            data.slow_rate
                        )
                    } else {
                        format!(
                            "No.{:02} -------- --/--/-- --:-- ------- ------- --- ---%",
                            slot + 1
                        )
                    };
                    rows.push(FrontEndTextRow {
                        position,
                        color,
                        text,
                        shadow: true,
                    });
                    position.y += 15.0;
                }
            }
            3 => {
                let slot = self.selected_replay;
                let mut position = Float3::new(58.0, 240.0, 0.0);
                if self.state_timer.current < 10 {
                    position.y = (10.0 - self.state_timer.subframe)
                        * ((slot * 15 + 80) as f32 - 240.0)
                        * 0.1
                        + 240.0;
                }
                let data = self.replay_save_header.clone().unwrap_or_default();
                let (year, month, day, hour, minute) = timestamp_parts(data.timestamp);
                rows.push(FrontEndTextRow {
                    position,
                    color: 0xffff_ffff,
                    shadow: false,
                    text: format!(
                        "No.{:02}         {:02}/{:02}/{:02} {:02}:{:02} {} {} {} {:.1}%",
                        slot + 1,
                        year.rem_euclid(100),
                        month,
                        day,
                        hour,
                        minute,
                        REPLAY_CHARACTER_NAMES[(data.character.clamp(0, 1) * 3
                            + data.shot_type.clamp(0, 2)) as usize],
                        REPLAY_DIFFICULTY_NAMES[data.difficulty.clamp(0, 4) as usize],
                        REPLAY_COMPLETION_NAMES[8],
                        data.slow_rate
                    ),
                });
                if self.state_timer.current >= 10 {
                    rows.push(FrontEndTextRow {
                        position: Float3::new(112.0, 240.0, 0.0),
                        color: 0xffff_ffff,
                        text: self.score_entry_name_string(),
                        shadow: false,
                    });
                    let mut cursor_x = self.score_entry_name_cursor as f32 * 9.0 + 112.0;
                    if self.score_entry_name_cursor == 8 {
                        cursor_x -= 9.0;
                    }
                    rows.push(FrontEndTextRow {
                        position: Float3::new(cursor_x, 240.0, 0.0),
                        color: 0xffff_ff00,
                        text: "_".to_owned(),
                        shadow: false,
                    });
                    let alphabet_len = RESULT_ALPHABET.len();
                    let mut key_pos = Float3::new(212.0, 360.0, 0.0);
                    for key in 0..alphabet_len {
                        let color = if self.score_entry_keyboard_cursor.current == key as i32 {
                            0xffff_ff00
                        } else {
                            0xff80_8080
                        };
                        let glyph = if key < alphabet_len - 3 {
                            RESULT_ALPHABET.as_bytes()[key] as char
                        } else if key == alphabet_len - 3 {
                            ' '
                        } else if key == alphabet_len - 2 {
                            '<'
                        } else {
                            '>'
                        };
                        rows.push(FrontEndTextRow {
                            position: key_pos,
                            color,
                            text: glyph.to_string(),
                            shadow: false,
                        });
                        if key % 13 == 12 {
                            key_pos.x = 212.0;
                            key_pos.y += 16.0;
                        } else {
                            key_pos.x += 18.0;
                        }
                    }
                }
            }
            _ => {}
        }
        rows
    }

    fn practice_count(difficulty: i32) -> i32 {
        crate::formats::score::RANK_KIND
            .iter()
            .filter(|&&kind| i32::from(kind) == difficulty)
            .count() as i32
    }

    fn refresh_practice_records<H: FrontEndHost>(
        &mut self,
        stats: &Statistics,
        host: &mut H,
    ) {
        let difficulty = self.practice_difficulty_cursor.current;
        let page = self.practice_page_cursor.current;
        let mut record = 0usize;
        let mut skipped = 0i32;
        let target_skipped = page * 10 - 10;
        while skipped < target_skipped && record < crate::formats::score::RANK_KIND.len() {
            if i32::from(crate::formats::score::RANK_KIND[record]) == difficulty {
                skipped += 1;
            }
            record += 1;
        }
        self.practice_displayed_entries = 0;
        let shot_index = self.cursor.current.clamp(0, 5) as usize;
        for row in 0..10usize {
            while record < crate::formats::score::RANK_KIND.len()
                && i32::from(crate::formats::score::RANK_KIND[record]) != difficulty
            {
                record += 1;
            }
            let vm_id = self.practice_row_vm_ids[row];
            if record >= crate::formats::score::RANK_KIND.len() {
                for id in self.practice_row_vm_ids.iter().skip(row).copied() {
                    if id != 0 {
                        host.draw_text_centered(id, 0xffff_ffff, " ");
                    }
                }
                break;
            }
            let catalog_has_attempts = stats
                .records
                .get(6)
                .and_then(|record_data| record_data.spell_history.get(record))
                .is_some_and(|entry| entry.attempts != 0);
            let (captures, attempts) = stats
                .records
                .get(shot_index)
                .and_then(|record_data| record_data.spell_history.get(record))
                .map_or((0, 0), |entry| (entry.captures, entry.attempts));
            if catalog_has_attempts {
                let catalog = &stats.records[6].spell_history[record];
                let end = catalog
                    .name
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(catalog.name.len());
                let mut bytes = catalog.name[..end].to_vec();
                if bytes.len() < 42 {
                    bytes.resize(42, b' ');
                }
                let name = crate::formats::sjis::decode(&bytes);
                let color = if captures != 0 { 0x00ff_ff80 } else { 0x00ef_efef };
                if vm_id != 0 {
                    host.draw_text_centered(
                        vm_id,
                        color,
                        &format!("No.{:3} {} {:4}/{:4}", record + 1, name, captures, attempts),
                    );
                }
                record += 1;
            } else {
                let filler = " ".repeat(42);
                if vm_id != 0 {
                    host.draw_text_centered(
                        vm_id,
                        0x0080_8080,
                        &format!(
                            "No.{:3} {} {:4}/{:4}",
                            record + 1,
                            filler,
                            captures,
                            attempts
                        ),
                    );
                }
                record += 1;
            }
            self.practice_displayed_entries += 1;
        }
    }

    /// `FrontEndControllerView::UpdatePractice` (0x431EE0).
    fn update_practice<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        stats: &Statistics,
        host: &mut H,
    ) {
        match self.screen_state {
            0 => {
                self.cursor.count = 6;
                Self::select_practice_stage_cursor(&mut self.cursor, 0);
                self.practice_difficulty_cursor.count = 5;
                Self::select_practice_stage_cursor(&mut self.practice_difficulty_cursor, 1);
                self.practice_difficulty_cursor.wraps = 1;
                let count = Self::practice_count(self.practice_difficulty_cursor.current);
                self.practice_page_cursor.count = (count + 9) / 10 + 1;
                Self::select_practice_stage_cursor(&mut self.practice_page_cursor, 0);
                self.practice_page_cursor.wraps = 1;
                let existing = self.vm_ids.get(0x5e).copied().unwrap_or(0);
                if existing == 0 || !host.vm_exists(existing) {
                    self.create_vm(0x5e, host);
                    self.difficulty_aux_vm_id = host.create_ascii_vm(8, FRONT_END_RENDER_LAYER);
                }
                self.create_vm(0x66, host);
                self.set_screen_state(1);
                let character_group = self.cursor.current / 3;
                let character = self.cursor.current;
                let difficulty = self.practice_difficulty_cursor.current;
                self.create_vm(0x98 + character_group, host);
                self.create_vm(0x9a + character, host);
                self.create_vm(0xa0 + difficulty, host);
                for script in [0xa8, 0xa9, 0xaa, 0xab, 0xa5, 0xa6, 0xa7, 0xac] {
                    self.create_vm(script, host);
                }
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                }
            }
            1 => {
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                }
            }
            2 => {
                self.cursor.previous = self.cursor.current;
                self.practice_difficulty_cursor.previous = self.practice_difficulty_cursor.current;
                self.practice_page_cursor.previous = self.practice_page_cursor.current;
                if input.is_repeated(FRONT_END_INPUT_UP) {
                    self.practice_difficulty_cursor.move_by(-1);
                    self.interrupt_vm_now_two(0xaa, host);
                }
                if input.is_repeated(FRONT_END_INPUT_DOWN) {
                    self.practice_difficulty_cursor.move_by(1);
                    self.interrupt_vm_now_two(0xab, host);
                }
                if self.practice_difficulty_cursor.previous
                    != self.practice_difficulty_cursor.current
                {
                    host.play_se(FRONT_END_SOUND_MOVE);
                    let prev = self.practice_difficulty_cursor.previous;
                    self.delete_vm((0xa0 + prev).max(0) as usize, host);
                    let current = self.practice_difficulty_cursor.current;
                    self.create_vm(0xa0 + current, host);
                    if self.practice_page_cursor.current > 0 {
                        Self::select_practice_stage_cursor(&mut self.practice_page_cursor, 1);
                        self.refresh_practice_records(stats, host);
                    }
                    let count = Self::practice_count(current);
                    self.practice_page_cursor.count = (count + 9) / 10 + 1;
                }
                if input.is_repeated(FRONT_END_INPUT_LEFT) {
                    self.cursor.move_by(-1);
                    self.interrupt_vm_now_two(0xa8, host);
                }
                if input.is_repeated(FRONT_END_INPUT_RIGHT) {
                    self.cursor.move_by(1);
                    self.interrupt_vm_now_two(0xa9, host);
                }
                if self.cursor.previous != self.cursor.current {
                    host.play_se(FRONT_END_SOUND_MOVE);
                    let prev = self.cursor.previous;
                    let current = self.cursor.current;
                    if current / 3 != prev / 3 {
                        self.delete_vm((0x98 + prev / 3).max(0) as usize, host);
                        self.create_vm(0x98 + current / 3, host);
                    }
                    self.delete_vm((0x9a + prev).max(0) as usize, host);
                    self.create_vm(0x9a + current, host);
                    if self.practice_page_cursor.current > 0 {
                        self.refresh_practice_records(stats, host);
                    }
                }
                if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    if self.practice_page_cursor.current == 0 {
                        for (row, slot) in self.practice_row_vm_ids.iter_mut().enumerate() {
                            *slot =
                                host.create_text_vm(row as i32 + 0x17, FRONT_END_RENDER_LAYER);
                        }
                    }
                    self.practice_page_cursor.move_by(1);
                    if self.practice_page_cursor.current == 0 {
                        for id in self.practice_row_vm_ids {
                            if id != 0 {
                                host.mark_interrupt(id, 1);
                            }
                        }
                    } else {
                        self.refresh_practice_records(stats, host);
                    }
                    host.play_se(FRONT_END_SOUND_SELECT);
                }
                if self.practice_difficulty_cursor.current == 4 && self.cursor.current == 2 {
                    let pressed_start = input.pressed & FRONT_END_INPUT_ANY_START != 0;
                    if pressed_start {
                        // Secret sequence reset hook.
                    }
                    host.update_practice_secret(pressed_start);
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    self.set_screen_state(4);
                    host.play_se(FRONT_END_SOUND_CANCEL);
                    let difficulty = self.practice_difficulty_cursor.current;
                    let character = self.cursor.current;
                    self.delete_vm((0xa0 + difficulty).max(0) as usize, host);
                    self.delete_vm((0x9a + character).max(0) as usize, host);
                    self.delete_vm((0x98 + character / 3).max(0) as usize, host);
                    for script in [0xa8, 0xa9, 0xaa, 0xab, 0xa5, 0xa6, 0xa7, 0xac] {
                        self.delete_vm(script, host);
                    }
                    for id in self.practice_row_vm_ids {
                        if id != 0 {
                            host.mark_interrupt(id, 1);
                        }
                    }
                }
            }
            4 => {
                if self.state_timer.current >= 6 {
                    self.delete_vm(0x66, host);
                    self.mark_vm_interrupt(0x5a, 8, host);
                    self.mark_vm_interrupt(0x5b, 8, host);
                    self.delete_vm(0x5e, host);
                    if self.difficulty_aux_vm_id != 0 {
                        host.mark_interrupt(self.difficulty_aux_vm_id, 1);
                    }
                    self.set_screen(FrontEndScreen::MainMenuReturn);
                    self.cursor.pop();
                }
            }
            _ => {}
        }
    }

    /// `DrawPractice` (0x4329F0): score table and practice session stats.
    pub fn draw_practice_rows(&self, stats: &Statistics) -> Vec<FrontEndTextRow> {
        let mut rows = Vec::new();
        if self.screen_state != 2 {
            return rows;
        }
        let difficulty = self.practice_difficulty_cursor.current.clamp(0, 4) as usize;
        let shot = self.cursor.current.clamp(0, 5) as usize;
        let mut position = Float3::new(48.0, 160.0, 0.0);
        if self.practice_page_cursor.current == 0 {
            if let Some(record) = stats.records.get(shot)
                && let Some(slots) = record.rank_scores.get(difficulty)
            {
                for (row, slot) in slots.iter().enumerate() {
                    let shade = 0xffu32 - (row as u32) * 0x10;
                    let color = 0xff00_00ff | ((shade << 8 | shade) << 8);
                    let mut name_bytes = Vec::new();
                    for byte in slot
                        .player_name
                        .iter()
                        .copied()
                        .chain(std::iter::once(slot.reserved_0f))
                    {
                        if byte == 0 {
                            break;
                        }
                        name_bytes.push(byte);
                    }
                    let name = String::from_utf8_lossy(&name_bytes);
                    let suffix = slot.status as i8;
                    let text = if slot.extra != 0 {
                        let (year, month, day, hour, minute) =
                            timestamp_parts(slot.extra as i32);
                        let stage = (slot.active as i8).clamp(0, 9) as usize;
                        format!(
                            "{:2}  {}  {:9}{}  {:04}/{:02}/{:02} {:02}:{:02}  {}  {:.1}%",
                            row + 1,
                            name,
                            slot.score,
                            suffix,
                            year,
                            month,
                            day,
                            hour,
                            minute,
                            FRONT_END_STAGE_NAMES[stage],
                            f32::from_bits(slot.padding)
                        )
                    } else {
                        format!(
                            "{:2}  {}  {:9}{}  ----/--/-- --:--  Stage -  ---%",
                            row + 1,
                            name,
                            slot.score,
                            suffix
                        )
                    };
                    rows.push(FrontEndTextRow {
                        position,
                        color,
                        text,
                        shadow: true,
                    });
                    position.y += 18.0;
                }
            }
        }
        let session_starts = stats.profile_i32(shot * crate::formats::score::RECORD_SIZE + 0x4c8);
        let active_frames = stats.profile_i32(shot * crate::formats::score::RECORD_SIZE + 0x4cc);
        let clears = stats.profile_i32(
            shot * crate::formats::score::RECORD_SIZE + 0x4d0 + difficulty * 4,
        );
        rows.push(FrontEndTextRow {
            position: Float3::new(328.0, 378.0, 0.0),
            color: 0xffff_ffff,
            text: format!("    {session_starts:5}"),
            shadow: true,
        });
        rows.push(FrontEndTextRow {
            position: Float3::new(328.0, 396.0, 0.0),
            color: 0xffff_ffff,
            text: format!(
                "{:3}:{:02}:{:02}",
                active_frames / 216_000,
                active_frames / 3600 % 60,
                active_frames / 60 % 60
            ),
            shadow: true,
        });
        rows.push(FrontEndTextRow {
            position: Float3::new(328.0, 414.0, 0.0),
            color: 0xffff_ffff,
            text: format!("    {clears:5}"),
            shadow: true,
        });
        rows
    }

    fn music_skip_line(raw: &[u8], cursor: &mut usize, remaining: &mut i32) {
        while *cursor < raw.len() && raw[*cursor] != b'\n' && raw[*cursor] != b'\r' {
            if *remaining <= 0 {
                return;
            }
            *cursor += 1;
            *remaining -= 1;
        }
        if *remaining > 0 {
            while *cursor < raw.len()
                && (raw[*cursor] == b'\n' || raw[*cursor] == b'\r')
                && *remaining > 0
            {
                *cursor += 1;
                *remaining -= 1;
            }
        }
    }

    fn music_copy_line(raw: &[u8], cursor: &mut usize, remaining: &mut i32) -> Vec<u8> {
        let start = *cursor;
        let mut end = *cursor;
        while end < raw.len() && raw[end] != b'\n' && raw[end] != b'\r' {
            if *remaining <= 0 {
                *cursor = end;
                return Vec::new();
            }
            end += 1;
            *remaining -= 1;
        }
        let mut line = Vec::new();
        if *remaining > 0 {
            line = raw[start..end.min(raw.len())].to_vec();
            if end < raw.len() {
                end += 1;
                *remaining -= 1;
            }
            while end < raw.len()
                && (raw[end] == b'\n' || raw[end] == b'\r')
                && *remaining > 0
            {
                end += 1;
                *remaining -= 1;
            }
        }
        *cursor = end;
        line
    }

    fn parse_music_comment(raw: &[u8]) -> Vec<(String, String, [String; 8])> {
        let mut cursor = 0usize;
        let mut remaining = raw.len() as i32;
        let mut tracks = Vec::new();
        while remaining > 0 && cursor < raw.len() && tracks.len() < 32 {
            if raw[cursor] != b'@' {
                Self::music_skip_line(raw, &mut cursor, &mut remaining);
                continue;
            }
            let mut path_cursor = cursor + 1;
            let path_bytes = Self::music_copy_line(raw, &mut path_cursor, &mut remaining);
            let title_bytes = Self::music_copy_line(raw, &mut path_cursor, &mut remaining);
            let mut comments: [String; 8] = std::array::from_fn(|_| String::new());
            for comment in &mut comments {
                let bytes = Self::music_copy_line(raw, &mut path_cursor, &mut remaining);
                *comment = crate::formats::sjis::decode(&bytes);
            }
            cursor = path_cursor;
            tracks.push((
                crate::formats::sjis::decode(&path_bytes),
                crate::formats::sjis::decode(&title_bytes),
                comments,
            ));
        }
        tracks
    }

    fn draw_music_comment<H: FrontEndHost>(&mut self, stats: &Statistics, host: &mut H) {
        if self.state_timer.current % 2 != 0 || self.music_comment_line >= 8 {
            return;
        }
        let line = self.music_comment_line as usize;
        let vm = self.music_comment_vm_ids[line];
        let track = self.music_selected_track.max(0) as usize;
        let seen = stats.profile_byte(MUSIC_SEEN_OFFSET + track) != 0;
        let (color, text) = if !seen && self.music_warning != 0 {
            (0x0080_80ff, MUSIC_WARNING_LINES[line].to_owned())
        } else {
            (
                0xffff_ffff,
                self.music_comments
                    .get(track)
                    .and_then(|comments| comments.get(line))
                    .cloned()
                    .unwrap_or_default(),
            )
        };
        if vm != 0 {
            host.draw_text_left(vm, color, &text);
            host.mark_interrupt(vm, 2);
        }
        self.music_comment_line += 1;
    }

    fn close_music_room<H: FrontEndHost>(&mut self, host: &mut H) {
        self.cursor.pop();
        for index in 0..self.music_track_count.max(0) as usize {
            if let Some(id) = self.music_row_vm_ids.get(index).copied() {
                if id != 0 {
                    host.mark_interrupt(id, 1);
                }
            }
        }
        for id in self.music_comment_vm_ids {
            if id != 0 {
                host.mark_interrupt(id, 1);
            }
        }
        host.play_se(FRONT_END_SOUND_CANCEL);
        self.set_screen_state(3);
    }

    /// `FrontEndUpdateMusicRoom` (0x431? in `FrontEnd.cpp`).
    fn update_music_room<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        stats: &mut Statistics,
        host: &mut H,
    ) {
        match self.screen_state {
            0 => {
                if self.state_timer.current == 1 {
                    self.cursor.count = 6;
                    self.cursor.select(0);
                    let existing = self.vm_ids.get(0x5f).copied().unwrap_or(0);
                    if existing == 0 || !host.vm_exists(existing) {
                        self.create_vm(0x5f, host);
                        self.difficulty_aux_vm_id = host.create_ascii_vm(8, 15);
                    }
                    self.create_vm(0x67, host);
                    let Some(raw) = host.music_file() else {
                        self.close_music_room(host);
                        return;
                    };
                    let tracks = Self::parse_music_comment(&raw);
                    let count = tracks.len() as i32;
                    self.music_paths = tracks.iter().map(|(p, _, _)| p.clone()).collect();
                    self.music_titles = tracks.iter().map(|(_, t, _)| t.clone()).collect();
                    self.music_comments = tracks.into_iter().map(|(_, _, c)| c).collect();
                    self.cursor.count = count;
                    self.cursor.select(0);
                    self.music_list_offset = 0;
                    self.music_track_count = count;
                    for (line, slot) in self.music_comment_vm_ids.iter_mut().enumerate() {
                        *slot = host.create_text_vm(line as i32 + 0x27, 15);
                    }
                    self.music_comment_line = 0;
                    self.music_selected_track = 0;
                    self.music_warning = 0;
                    self.music_row_vm_ids = [0; 20];
                }
                if self.state_timer.current < 10 {
                    let selected = self.cursor.current;
                    let mut position = Float3::new(
                        64.0,
                        96.0 - self.music_list_offset as f32 * 20.0
                            + (self.state_timer.current * 40 - 40) as f32,
                        0.0,
                    );
                    let start = (self.state_timer.current * 2 - 2).max(0) as usize;
                    let end = (self.state_timer.current * 2).max(0) as usize;
                    for index in start..end {
                        if index >= self.music_track_count.max(0) as usize {
                            break;
                        }
                        if index >= self.music_row_vm_ids.len() {
                            break;
                        }
                        let id = host.create_front_resource_vm(index as i32 + 0xad);
                        self.music_row_vm_ids[index] = id;
                        if id == 0 {
                            continue;
                        }
                        let seen = stats.profile_byte(MUSIC_SEEN_OFFSET + index) != 0;
                        let title = if seen {
                            self.music_titles
                                .get(index)
                                .cloned()
                                .unwrap_or_default()
                        } else {
                            format!("No.{}  {}", index + 1, "\u{3000}".repeat(10))
                        };
                        host.draw_text_left(id, 0x00ff_ffff, &title);
                        let visible = index >= self.music_list_offset.max(0) as usize
                            && index < (self.music_list_offset.max(0) + 10) as usize;
                        host.set_vm_draw_flag2(id, visible);
                        if selected == index as i32 {
                            position.x -= 4.0;
                        }
                        let initial = host.get_vm_position(id);
                        host.start_position_interpolation(id, 4, initial, position, 0);
                        if selected == index as i32 {
                            position.x += 4.0;
                        }
                        position.y += 20.0;
                        host.mark_interrupt(id, if selected == index as i32 { 2 } else { 3 });
                    }
                }
                if self.state_timer.current >= 10 {
                    self.set_screen_state(1);
                }
            }
            1 => {
                self.draw_music_comment(stats, host);
                if self.state_timer.current > 4 {
                    self.set_screen_state(2);
                }
            }
            2 => {
                self.draw_music_comment(stats, host);
                self.cursor.previous = self.cursor.current;
                if input.is_repeated(FRONT_END_INPUT_UP) {
                    self.cursor.move_by(-1);
                }
                if input.is_repeated(FRONT_END_INPUT_DOWN) {
                    self.cursor.move_by(1);
                }
                if self.cursor.previous != self.cursor.current {
                    host.play_se(FRONT_END_SOUND_MOVE);
                    let selection = self.cursor.current;
                    if selection < self.music_list_offset {
                        self.music_list_offset = selection;
                    } else if selection >= self.music_list_offset + 10 {
                        self.music_list_offset = selection - 9;
                    }
                    let mut position = Float3::new(
                        64.0,
                        96.0 - self.music_list_offset as f32 * 20.0,
                        0.0,
                    );
                    for index in 0..self.music_track_count.max(0) as usize {
                        let Some(id) = self.music_row_vm_ids.get(index).copied() else {
                            break;
                        };
                        if id == 0 {
                            continue;
                        }
                        let visible = index >= self.music_list_offset.max(0) as usize
                            && index < (self.music_list_offset.max(0) + 10) as usize;
                        host.set_vm_draw_flag2(id, visible);
                        if selection == index as i32 {
                            position.x -= 4.0;
                        }
                        let current = host.get_vm_position(id);
                        if (current.y - position.y).abs() < 40.0 {
                            host.start_position_interpolation(id, 4, current, position, 0);
                        } else {
                            host.set_vm_position(id, position);
                        }
                        if selection == index as i32 {
                            position.x += 4.0;
                        }
                        position.y += 20.0;
                        host.mark_interrupt(id, if selection == index as i32 { 2 } else { 3 });
                    }
                    self.music_warning = 0;
                }
                if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    for id in self.music_comment_vm_ids {
                        if id != 0 {
                            host.mark_interrupt(id, 3);
                        }
                    }
                    self.music_selected_track = self.cursor.current;
                    self.music_comment_line = 0;
                    self.state_timer.set_current(0);
                    let selected = self.music_selected_track.max(0) as usize;
                    let seen = stats.profile_byte(MUSIC_SEEN_OFFSET + selected) != 0;
                    if !seen && self.music_warning == 0 {
                        if self.supervisor_flags & 0x10 != 0 {
                            host.queue_sound_command("dummy", 4, 0);
                        } else {
                            host.queue_sound_command("dummy", 3, 0);
                        }
                        self.music_warning = 1;
                    } else {
                        let path = self
                            .music_paths
                            .get(selected)
                            .cloned()
                            .unwrap_or_default();
                        host.queue_music_load(&path, 0);
                        if self.supervisor_flags & 0x10 != 0 {
                            host.queue_sound_command("dummy", 4, 0);
                        }
                        host.queue_sound_command("dummy", 2, 0);
                        stats.set_profile_byte(MUSIC_SEEN_OFFSET, 1);
                        self.music_warning = 0;
                    }
                } else if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    self.close_music_room(host);
                }
            }
            3 => {
                if self.state_timer.current >= 10 {
                    self.delete_vm(0x67, host);
                    self.mark_vm_interrupt(0x5a, 8, host);
                    self.mark_vm_interrupt(0x5b, 8, host);
                    self.delete_vm(0x5f, host);
                    if self.difficulty_aux_vm_id != 0 {
                        host.mark_interrupt(self.difficulty_aux_vm_id, 1);
                    }
                    self.set_screen(FrontEndScreen::MainMenuReturn);
                    host.queue_music_load("bgm/th10_02.wav", 0);
                    Self::front_end_play_music(host, stats, 0, 0);
                    self.cursor.pop();
                }
            }
            _ => {}
        }
    }

    fn score_entry_write_char(&mut self, value: u8) {
        let alphabet_len = RESULT_ALPHABET.len() as i32;
        if self.score_entry_name_cursor < 8 {
            self.score_entry_name[self.score_entry_name_cursor as usize] = value;
            self.score_entry_name_cursor += 1;
            if self.score_entry_name_cursor >= 8 {
                self.score_entry_keyboard_cursor.set_current(alphabet_len - 1);
            }
        } else {
            self.score_entry_name[(self.score_entry_name_cursor - 1) as usize] = value;
        }
    }

    fn score_entry_erase_char(&mut self) {
        let cursor = (self.score_entry_name_cursor - 1).max(0);
        self.score_entry_name_cursor = cursor;
        self.score_entry_name[cursor as usize] = b' ';
    }

    /// `UpdateScoreEntryScreen` / `DrawScoreEntry` (0x432CB0 / 0x433230).
    fn update_score_entry<H: FrontEndHost>(
        &mut self,
        input: &InputBinding,
        stats: &mut Statistics,
        host: &mut H,
    ) {
        match self.screen_state {
            0 => {
                self.cursor.count = 30;
                host.queue_music_load("bgm/th10_17.wav", 0);
                Self::front_end_play_music(host, stats, 0, 17);
                let existing = self.vm_ids.get(0x5e).copied().unwrap_or(0);
                if existing == 0 || !host.vm_exists(existing) {
                    self.create_vm(0x5e, host);
                    self.difficulty_aux_vm_id = host.create_ascii_vm(8, FRONT_END_RENDER_LAYER);
                }
                self.create_vm(0x68, host);
                self.set_screen_state(1);
                let character = self.game_state.character.clamp(0, 1);
                let shot_type = self.game_state.shot_type.clamp(0, 2);
                let difficulty = self.game_state.difficulty.clamp(0, 4);
                self.create_vm(0x98 + character, host);
                self.create_vm(0x9a + character * 3 + shot_type, host);
                self.create_vm(0xa0 + difficulty, host);
                let shot = (character * 3 + shot_type) as usize;
                let suffix = host.score_entry_startup_suffix();
                let slowdown = host.score_entry_slowdown_rate();
                let timestamp = host.timestamp_now();
                // InsertCompletedRunScore temporarily selects stage 8.
                self.selected_stage = 8;
                self.selected_stage_mirror = 8;
                let inserted_row = crate::core::result::ResultMenu::front_end_insert_score(
                    stats,
                    shot,
                    difficulty as usize,
                    self.game_state.score,
                    8,
                    suffix,
                    timestamp,
                    slowdown,
                );
                self.selected_stage = 0;
                self.selected_stage_mirror = 0;
                if inserted_row >= 0 {
                    self.state_timer.set_current(0);
                    self.cursor.wraps = 1;
                    self.cursor.set_current(inserted_row);
                    self.score_entry_keyboard_cursor.select(0);
                    self.score_entry_keyboard_cursor.count = RESULT_ALPHABET.len() as i32;
                    self.score_entry_keyboard_cursor.wraps = 1;
                    for (i, slot) in self.score_entry_name.iter_mut().enumerate() {
                        *slot = stats.profile_byte(0x1d878 + i);
                    }
                    self.score_entry_name[8] = 0;
                    if self.score_entry_name_string() != "        " {
                        self.score_entry_keyboard_cursor.move_by(-1);
                    }
                    let mut cursor = 8i32;
                    while cursor > 0 && self.score_entry_name[(cursor - 1) as usize] == b' ' {
                        cursor -= 1;
                    }
                    self.score_entry_name_cursor = cursor;
                    self.score_entry_unavailable = 0;
                } else {
                    Self::select_practice_stage_cursor(&mut self.cursor, -1);
                    self.score_entry_unavailable = 1;
                }
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                }
            }
            1 => {
                if self.state_timer.current > 6 {
                    self.set_screen_state(2);
                }
            }
            2 => {
                if self.score_entry_unavailable == 0 {
                    self.score_entry_keyboard_cursor.previous =
                        self.score_entry_keyboard_cursor.current;
                    if input.is_repeated(FRONT_END_INPUT_UP) {
                        self.score_entry_keyboard_cursor.move_by(-13);
                    }
                    if input.is_repeated(FRONT_END_INPUT_DOWN) {
                        self.score_entry_keyboard_cursor.move_by(13);
                    }
                    if input.is_repeated(FRONT_END_INPUT_LEFT) {
                        if self.score_entry_keyboard_cursor.current % 13 != 0 {
                            self.score_entry_keyboard_cursor.move_by(-1);
                        } else {
                            self.score_entry_keyboard_cursor.move_by(12);
                        }
                    }
                    if input.is_repeated(FRONT_END_INPUT_RIGHT) {
                        if self.score_entry_keyboard_cursor.current % 13 != 12 {
                            self.score_entry_keyboard_cursor.move_by(1);
                        } else {
                            self.score_entry_keyboard_cursor.move_by(-12);
                        }
                    }
                    if self.score_entry_keyboard_cursor.previous
                        != self.score_entry_keyboard_cursor.current
                    {
                        host.play_se(FRONT_END_SOUND_MOVE);
                    }
                }
                if input.pressed & FRONT_END_INPUT_CONFIRM != 0 {
                    if self.score_entry_unavailable == 0 {
                        let length = RESULT_ALPHABET.len() as i32;
                        let key = self.score_entry_keyboard_cursor.current;
                        if key < length - 3 {
                            let ch = RESULT_ALPHABET.as_bytes()[key as usize];
                            self.score_entry_write_char(ch);
                            host.play_se(FRONT_END_SOUND_SELECT);
                        } else if key == length - 3 {
                            self.score_entry_write_char(b' ');
                            host.play_se(FRONT_END_SOUND_SELECT);
                        } else if key == length - 2 {
                            if self.score_entry_name_cursor == 0 {
                                return;
                            }
                            self.score_entry_erase_char();
                            host.play_se(FRONT_END_SOUND_SELECT);
                        } else if key == length - 1 {
                            let shot = (self.game_state.character.clamp(0, 1) * 3
                                + self.game_state.shot_type.clamp(0, 2))
                                as usize;
                            let difficulty = self.game_state.difficulty.clamp(0, 4) as usize;
                            let row = self.cursor.current.clamp(0, 9) as usize;
                            if let Some(record) = stats.records.get_mut(shot)
                                && let Some(slots) = record.rank_scores.get_mut(difficulty)
                                && let Some(slot) = slots.get_mut(row)
                            {
                                let len = self
                                    .score_entry_name
                                    .iter()
                                    .position(|&b| b == 0)
                                    .unwrap_or(8)
                                    .min(8);
                                for (i, byte) in slot.player_name.iter_mut().enumerate() {
                                    if i < len {
                                        *byte = self.score_entry_name[i];
                                    } else if i == len {
                                        *byte = 0;
                                        break;
                                    }
                                }
                            }
                            for (i, byte) in self.score_entry_name.iter().copied().enumerate() {
                                stats.set_profile_byte(0x1d878 + i, byte);
                                if byte == 0 {
                                    break;
                                }
                            }
                            self.set_screen_state(3);
                            host.play_se(FRONT_END_SOUND_SELECT);
                        } else {
                            host.play_se(FRONT_END_SOUND_SELECT);
                        }
                    } else {
                        self.set_screen_state(3);
                        host.play_se(FRONT_END_SOUND_SELECT);
                    }
                }
                if input.pressed & FRONT_END_INPUT_CANCEL != 0 {
                    if self.score_entry_unavailable == 0 {
                        if self.score_entry_name_cursor == 0 {
                            return;
                        }
                        host.play_se(FRONT_END_SOUND_CANCEL);
                        self.score_entry_erase_char();
                    } else {
                        self.set_screen_state(3);
                        host.play_se(FRONT_END_SOUND_SELECT);
                    }
                }
            }
            3 => {
                if self.state_timer.current >= 6 {
                    let character = self.game_state.character.clamp(0, 1);
                    let shot_type = self.game_state.shot_type.clamp(0, 2);
                    let difficulty = self.game_state.difficulty.clamp(0, 4);
                    self.delete_vm(0x68, host);
                    self.delete_vm((0x98 + character).max(0) as usize, host);
                    self.delete_vm((0x9a + character * 3 + shot_type).max(0) as usize, host);
                    self.delete_vm((0xa0 + difficulty).max(0) as usize, host);
                    self.set_screen(FrontEndScreen::ReplaySave);
                }
            }
            _ => {}
        }
    }

    pub fn draw_score_entry_rows(&self, stats: &Statistics) -> Vec<FrontEndTextRow> {
        let mut rows = Vec::new();
        if self.screen_state != 2 {
            return rows;
        }
        let shot = (self.game_state.character.clamp(0, 1) * 3
            + self.game_state.shot_type.clamp(0, 2)) as usize;
        let difficulty = self.game_state.difficulty.clamp(0, 4) as usize;
        let mut position = Float3::new(48.0, 160.0, 0.0);
        if let Some(record) = stats.records.get(shot)
            && let Some(slots) = record.rank_scores.get(difficulty)
        {
            for (row, slot) in slots.iter().enumerate() {
                let shade = 0xffu32 - (row as u32) * 0x10;
                let color = if self.score_entry_unavailable != 0 {
                    ((shade << 8 | shade) << 8) | 0xff00_00ff
                } else if self.cursor.current != row as i32 {
                    0xff40_4040
                } else {
                    0xffff_ffff
                };
                let mut name_bytes = Vec::new();
                for byte in slot
                    .player_name
                    .iter()
                    .copied()
                    .chain(std::iter::once(slot.reserved_0f))
                {
                    if byte == 0 {
                        break;
                    }
                    name_bytes.push(byte);
                }
                let name = String::from_utf8_lossy(&name_bytes);
                let suffix = slot.status as i8;
                let text = if slot.extra != 0 {
                    let (year, month, day, hour, minute) = timestamp_parts(slot.extra as i32);
                    let stage = (slot.active as i8).clamp(0, 9) as usize;
                    format!(
                        "{:2}  {}  {:9}{}  {:04}/{:02}/{:02} {:02}:{:02}  {}  {:.1}%",
                        row + 1,
                        name,
                        slot.score,
                        suffix,
                        year,
                        month,
                        day,
                        hour,
                        minute,
                        FRONT_END_STAGE_NAMES[stage],
                        f32::from_bits(slot.padding)
                    )
                } else {
                    format!(
                        "{:2}  {}  {:9}{}  ----/--/-- --:--  Stage -  ---%",
                        row + 1,
                        name,
                        slot.score,
                        suffix
                    )
                };
                rows.push(FrontEndTextRow {
                    position,
                    color,
                    text,
                    shadow: true,
                });
                position.y += 18.0;
            }
        }
        if self.score_entry_unavailable == 0 {
            rows.push(FrontEndTextRow {
                position: Float3::new(84.0, self.cursor.current as f32 * 18.0 + 160.0, 0.0),
                color: 0xffff_ffff,
                text: self.score_entry_name_string(),
                shadow: true,
            });
            let mut cursor_x = self.score_entry_name_cursor as f32 * 9.0 + 84.0;
            if self.score_entry_name_cursor == 8 {
                cursor_x -= 9.0;
            }
            rows.push(FrontEndTextRow {
                position: Float3::new(cursor_x, self.cursor.current as f32 * 18.0 + 160.0, 0.0),
                color: 0xffff_ff00,
                text: "_".to_owned(),
                shadow: true,
            });
            let alphabet_len = RESULT_ALPHABET.len();
            let mut key_pos = Float3::new(212.0, 360.0, 0.0);
            for key in 0..alphabet_len {
                let color = if self.score_entry_keyboard_cursor.current == key as i32 {
                    0xffff_ff00
                } else {
                    0xff80_8080
                };
                let glyph = if key < alphabet_len - 3 {
                    RESULT_ALPHABET.as_bytes()[key] as char
                } else if key == alphabet_len - 3 {
                    ' '
                } else if key == alphabet_len - 2 {
                    '<'
                } else {
                    '>'
                };
                rows.push(FrontEndTextRow {
                    position: key_pos,
                    color,
                    text: glyph.to_string(),
                    shadow: true,
                });
                if key % 13 == 12 {
                    key_pos.x = 212.0;
                    key_pos.y += 16.0;
                } else {
                    key_pos.x += 18.0;
                }
            }
        }
        rows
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
                    self.queue_scaled_fade(host, 6.0);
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

fn timestamp_parts(timestamp: i32) -> (i32, i32, i32, i32, i32) {
    let secs = i64::from(timestamp);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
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
    (
        year as i32,
        m as i32,
        d as i32,
        (rem / 3600) as i32,
        ((rem % 3600) / 60) as i32,
    )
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
        volumes: Option<(i32, i32)>,
        transitions: i32,
        controller_button: Option<i32>,
        unlocked: i32,
        replay_previews: std::collections::HashMap<String, ReplayPreview>,
        extra_replays: Vec<String>,
        started_replay: Option<(String, i32)>,
        timestamp: i32,
        saved_replay: Option<(String, String)>,
        destroyed_replay: i32,
        centered_texts: Vec<(u32, u32, String)>,
        secret_updates: i32,
        text_left: Vec<(u32, u32, String)>,
        queue_commands: Vec<(String, i32, i32)>,
        music_data: Option<Vec<u8>>,
        music_loaded: Vec<String>,
        music_played: Vec<(i32, i32)>,
        vm_positions: std::collections::HashMap<u32, Float3>,
        flag2: Vec<(u32, bool)>,
        started_demo: Option<String>,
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
        fn queue_sound_command(&mut self, cmd: &str, op: i32, arg: i32) {
            self.queue_commands.push((cmd.to_owned(), op, arg));
        }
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
        fn load_replay_preview(&mut self, filename: &str) -> Option<ReplayPreview> {
            self.replay_previews.get(filename).cloned()
        }
        fn list_extra_replays(&mut self) -> Vec<String> {
            self.extra_replays.clone()
        }
        fn start_replay_playback(
            &mut self,
            filename: &str,
            _header: &crate::formats::replay::DataHeader,
            stage: i32,
        ) {
            self.started_replay = Some((filename.to_owned(), stage));
        }
        fn timestamp_now(&mut self) -> i32 {
            self.timestamp
        }
        fn save_active_replay(
            &mut self,
            filename: &str,
            name: &str,
            header: &crate::formats::replay::DataHeader,
        ) -> Option<ReplayPreview> {
            self.saved_replay = Some((filename.to_owned(), name.to_owned()));
            let mut saved = header.clone();
            let len = name.len().min(8);
            saved.replay_name = [0; 9];
            saved.replay_name[..len].copy_from_slice(&name.as_bytes()[..len]);
            for byte in saved.replay_name.iter_mut().take(8).skip(len) {
                *byte = b' ';
            }
            Some(ReplayPreview::from_header(saved))
        }
        fn destroy_active_replay(&mut self) {
            self.destroyed_replay += 1;
        }
        fn create_text_vm(&mut self, script_index: i32, _layer: u32) -> u32 {
            self.add_vm(-300 - script_index)
        }
        fn create_front_resource_vm(&mut self, script_index: i32) -> u32 {
            self.add_vm(script_index)
        }
        fn draw_text_centered(&mut self, vm_id: u32, color: u32, text: &str) {
            self.centered_texts.push((vm_id, color, text.to_owned()));
        }
        fn update_practice_secret(&mut self, _pressed_any_start: bool) {
            self.secret_updates += 1;
        }
        fn draw_text_left(&mut self, vm_id: u32, color: u32, text: &str) {
            self.text_left.push((vm_id, color, text.to_owned()));
        }
        fn music_file(&mut self) -> Option<Vec<u8>> {
            self.music_data.clone()
        }
        fn queue_music_load(&mut self, path: &str, _slot: i32) {
            self.music_loaded.push(path.to_owned());
        }
        fn queue_music_play(&mut self, slot: i32, track: i32) {
            self.music_played.push((slot, track));
        }
        fn get_vm_position(&self, vm_id: u32) -> Float3 {
            self.vm_positions.get(&vm_id).copied().unwrap_or(Float3::ZERO)
        }
        fn set_vm_position(&mut self, vm_id: u32, position: Float3) {
            self.vm_positions.insert(vm_id, position);
        }
        fn set_vm_draw_flag2(&mut self, vm_id: u32, enabled: bool) {
            self.flag2.push((vm_id, enabled));
        }
        fn start_position_interpolation(
            &mut self,
            vm_id: u32,
            _duration: i32,
            _initial: Float3,
            final_position: Float3,
            _mode: i32,
        ) {
            self.vm_positions.insert(vm_id, final_position);
        }
        fn score_entry_startup_suffix(&mut self) -> i8 {
            2
        }
        fn score_entry_slowdown_rate(&mut self) -> f32 {
            88.5
        }
        fn start_demo_replay(&mut self, path: &str) -> bool {
            self.started_demo = Some(path.to_owned());
            true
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
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let input = idle();

        fe.update(&input, &mut stats, &mut cfg, &mut host);
        assert_eq!(host.music_loaded, vec!["bgm/th10_02.wav".to_owned()]);
        assert_eq!(host.music_played, vec![(0, 0)]);
        assert_eq!(stats.profile_byte(MUSIC_SEEN_OFFSET), 1);
        assert_eq!(fe.screen, FrontEndScreen::MainMenu);
        assert_eq!(fe.screen_state, 1);
        assert!(fe.vm_ids[0x58] != 0);
        assert!(fe.vm_ids[0x5a] != 0);
        assert!(fe.title_aux_vm_id != 0);

        for _ in 0..11 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);

        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        assert!(host.sounds.contains(&0x20));

        for _ in 0..31 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::MainMenuReturn);
        assert_eq!(fe.screen_state, 1);

        for _ in 0..11 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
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
        fe.update(&down, &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.cursor.current, 2);

        // Select item 6 (Options).
        fe.cursor.select(6);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        for _ in 0..20 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::Options);
        assert_eq!(fe.screen_state, 0);
        assert_eq!(fe.cursor.save_depth, 1);

        // Options initialize -> opening -> active.
        fe.update(&input, &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 1);
        for _ in 0..8 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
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
        fe.update(&right, &mut stats, &mut cfg, &mut host);
        assert_eq!(cfg.bgm_volume, 55);
        assert_eq!(host.volumes, Some((55, 80)));
        let left = InputBinding {
            repeated: FRONT_END_INPUT_LEFT,
            current: FRONT_END_INPUT_LEFT,
            ..InputBinding::default()
        };
        fe.update(&left, &mut stats, &mut cfg, &mut host);
        assert_eq!(cfg.bgm_volume, 50);

        // Reset item (4) restores defaults.
        fe.cursor.select(4);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(cfg.bgm_volume, 100);
        assert_eq!(cfg.sfx_volume, 80);
        assert_eq!(cfg.hint_mode, 0);

        // Close options via cancel -> key? target cursor 5 back to main menu.
        fe.cursor.select(5);
        fe.update(&press(FRONT_END_INPUT_CANCEL), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        for _ in 0..12 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::MainMenuReturn);
        assert_eq!(fe.cursor.save_depth, 0);
    }

    #[test]
    fn key_config_swaps_bindings_and_commits() {
        let mut host = MockHost::default();
        let mut fe = FrontEndController::new();
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let input = idle();

        fe.set_screen(FrontEndScreen::KeyConfig);
        fe.update(&input, &mut stats, &mut cfg, &mut host);
        for _ in 0..8 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        assert_eq!(fe.key_config_bindings, [0, 1, 2, 3, 4]);

        // Bind shot to controller button 1 (already bomb) -> swap.
        fe.cursor.select(FRONT_END_KEY_CONFIG_SHOT as i32);
        host.controller_button = Some(1);
        fe.update(&input, &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.key_config_bindings[0], 1);
        assert_eq!(fe.key_config_bindings[1], 0);

        // Confirm on Exit commits to configuration.
        fe.cursor.select(FRONT_END_KEY_CONFIG_EXIT);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        assert_eq!(cfg.key_bindings[0], 1);
        assert_eq!(cfg.key_bindings[1], 0);
        for _ in 0..12 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::Options);
    }

    #[test]
    fn selection_flow_reaches_start_game() {
        let mut host = MockHost::default();
        let mut fe = FrontEndController::new();
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let input = idle();
        fe.game_state.difficulty = 2;
        fe.game_state.character = 0;
        fe.game_state.difficulty = 2;
        fe.cursor.count = 4;
        fe.cursor.set_current(2);

        // Difficulty: init -> opening -> active.
        fe.set_screen(FrontEndScreen::Difficulty);
        fe.update(&input, &mut stats, &mut cfg, &mut host);
        for _ in 0..8 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        for _ in 0..16 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::Character);
        assert_eq!(fe.game_state.difficulty, 2);
        assert_eq!(fe.game_state.character, 0);

        // Character: init -> active -> confirm -> confirmed -> ShotType.
        fe.update(&input, &mut stats, &mut cfg, &mut host);
        for _ in 0..8 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        for _ in 0..16 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::ShotType);
        assert_eq!(fe.game_state.character, 0);

        // ShotType: init -> active -> confirm -> confirmed -> StartGame/mode 7.
        fe.update(&input, &mut stats, &mut cfg, &mut host);
        for _ in 0..8 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        for _ in 0..40 {
            fe.update(&input, &mut stats, &mut cfg, &mut host);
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
        fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        fe.cursor.count = 8;
        assert_eq!(fe.cursor.disabled_entries[0], 1);

        // Extra difficulty with no clear disables both characters.
        fe.game_state.difficulty = 4;
        fe.cursor.count = 2;
        fe.cursor.current = 0;
        fe.cursor.disabled_entry_count = 0;
        fe.set_screen(FrontEndScreen::Character);
        fe.update(&idle(), &mut stats, &mut cfg, &mut host);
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
        fe2.update(&idle(), &mut stats, &mut cfg, &mut host);
        for _ in 0..12 {
            fe2.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe2.screen_state, 2);
        assert_eq!(fe2.cursor.current, 2);
        fe2.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe2.screen_state, 3);
        for _ in 0..40 {
            fe2.update(&idle(), &mut stats, &mut cfg, &mut host);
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
        fe3.update(&idle(), &mut stats, &mut cfg, &mut host);
        assert!(!host.cleared.is_empty());
    }

    #[test]
    fn replay_screen_loads_slots_selects_stage_and_starts_mode12() {
        let mut host = MockHost::default();
        let mut preview = ReplayPreview::from_header(crate::formats::replay::DataHeader {
            replay_name: *b"TEST\0\0\0\0\0",
            timestamp: 1_700_000_000,
            score: 123_456,
            character: 1,
            shot_type: 2,
            difficulty: 2,
            completion_state: 3,
            slow_rate: 98.5,
            ..crate::formats::replay::DataHeader::default()
        });
        preview.path = "th10_01.rpy".to_owned();
        preview.stage_headers[1] = Some(crate::core::result::ReplayStagePreview {
            score: 10_000,
            unknown_1b4: 7,
        });
        preview.stage_headers[2] = Some(crate::core::result::ReplayStagePreview {
            score: 20_000,
            unknown_1b4: 8,
        });
        host.replay_previews.insert("th10_01.rpy".to_owned(), preview);
        host.extra_replays.push("th10_ud0001.rpy".to_owned());
        host.replay_previews.insert(
            "th10_ud0001.rpy".to_owned(),
            ReplayPreview::from_header(crate::formats::replay::DataHeader {
                replay_name: *b"USER\0\0\0\0\0",
                ..crate::formats::replay::DataHeader::default()
            }),
        );
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let mut fe = FrontEndController::new();
        fe.set_screen(FrontEndScreen::Replay);
        fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 1);
        assert!(fe.replay_files[0].is_some());
        assert!(fe.replay_files[24].is_none());
        assert!(fe.replay_files[25].is_some());
        for _ in 0..8 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        let rows = fe.draw_replay_rows();
        assert_eq!(rows.len(), 25);
        assert!(rows[0].text.contains("No.01 TEST"));
        assert!(rows[1].text.contains("No.02 --------"));
        assert!(rows[0].shadow);
        // Confirm the first replay and verify stage availability marks.
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        assert_eq!(fe.selected_replay, 0);
        assert_eq!(fe.cursor.count, 7);
        assert_eq!(fe.cursor.current, 0);
        for _ in 0..15 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        let rows = fe.draw_replay_rows();
        assert!(rows.iter().any(|r| r.text.contains("Stage 1  000200008")));
        assert!(rows.iter().any(|r| r.text.contains("Stage 2  001234560")));
        assert!(rows.iter().any(|r| r.text.contains("Stage 3  ---------")));
        // Move to stage 2 and confirm; timer >= 15 gate is already satisfied.
        fe.update(&press(FRONT_END_INPUT_DOWN), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.cursor.current, 1);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        for _ in 0..32 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::StartGame);
        assert_eq!(fe.next_game_mode, Some(12));
        assert_eq!(fe.game_state.selected_stage, 2);
        assert_eq!(fe.game_state.character, 1);
        assert_eq!(fe.game_state.shot_type, 2);
        assert_eq!(fe.game_state.difficulty, 2);
        assert_eq!(host.started_replay, Some(("th10_01.rpy".to_owned(), 2)));
    }

    #[test]
    fn replay_save_screen_renames_slot_and_returns_to_main_menu() {
        let mut host = MockHost {
            timestamp: 1_700_000_000,
            ..MockHost::default()
        };
        let mut preview = ReplayPreview::from_header(crate::formats::replay::DataHeader {
            replay_name: *b"OLD\0\0\0\0\0\0",
            timestamp: 1_600_000_000,
            character: 0,
            shot_type: 1,
            difficulty: 1,
            completion_state: 5,
            ..crate::formats::replay::DataHeader::default()
        });
        preview.path = "th10_01.rpy".to_owned();
        host.replay_previews.insert("th10_01.rpy".to_owned(), preview);
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let mut fe = FrontEndController::new();
        fe.set_screen(FrontEndScreen::ReplaySave);
        fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 1);
        assert_eq!(fe.game_state.selected_stage, 8);
        assert!(fe.replay_files[0].is_some());
        for _ in 0..8 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        let rows = fe.draw_replay_save_rows();
        assert_eq!(rows.len(), 25);
        assert!(rows[0].shadow);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        assert_eq!(fe.selected_replay, 0);
        assert_eq!(fe.score_entry_keyboard_cursor.count, 91);
        assert_eq!(fe.replay_save_header.as_ref().expect("unexpected unwrap").timestamp, 1_700_000_000);
        assert_eq!(fe.replay_save_header.as_ref().expect("unexpected unwrap").completion_state, 8);
        // The name entry gate is 10 frames.
        for _ in 0..10 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        let rows = fe.draw_replay_save_rows();
        assert!(rows.iter().any(|r| r.text.starts_with("No.01")));
        assert!(rows.iter().any(|r| r.text == "_"));
        assert_eq!(rows.iter().filter(|r| r.color == 0xff80_8080).count(), 90);
        fe.score_entry_keyboard_cursor.select(25); // 'Z'
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.score_entry_name_string(), "Z       ");
        let alphabet_len = RESULT_ALPHABET.len() as i32;
        fe.score_entry_keyboard_cursor.select(alphabet_len - 1);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 2);
        assert_eq!(host.saved_replay, Some(("th10_01.rpy".to_owned(), "Z       ".to_owned())));
        assert_eq!(host.sounds.last(), Some(&FRONT_END_SOUND_SELECT));
        assert_eq!(stats.profile_byte(0x1d878), b'Z');
        assert!(fe.replay_files[0].is_some());
        // Cancel in slot select closes the screen after 6 frames.
        fe.update(&press(FRONT_END_INPUT_CANCEL), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        for _ in 0..6 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::MainMenuReturn);
        assert_eq!(host.destroyed_replay, 1);
    }

    #[test]
    fn practice_screen_navigates_pages_and_refreshes_spell_rows() {
        let mut host = MockHost::default();
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        // Give the catalog a couple of attempts so rows show captured entries.
        stats.records[6].spell_history[2].attempts = 3;
        stats.records[6].spell_history[2].name[..4].copy_from_slice(b"Test");
        stats.records[1].spell_history[2].captures = 1;
        stats.records[1].spell_history[2].attempts = 3;
        let mut cfg = Config::default();
        let mut fe = FrontEndController::new();
        fe.set_screen(FrontEndScreen::Practice);
        fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 1);
        assert_eq!(fe.cursor.count, 6);
        assert_eq!(fe.practice_difficulty_cursor.current, 1);
        assert_eq!(fe.practice_difficulty_cursor.count, 5);
        assert_eq!(fe.practice_difficulty_cursor.wraps, 1);
        assert_eq!(fe.practice_page_cursor.current, 0);
        assert_eq!(fe.practice_page_cursor.wraps, 1);
        assert_eq!(fe.practice_page_cursor.count, 4); // 24 Normal + 9 / 10 + 1
        for _ in 0..7 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        // Move difficulty up to Easy, page count updates.
        fe.update(&press(FRONT_END_INPUT_UP), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.practice_difficulty_cursor.current, 0);
        assert_eq!(fe.practice_page_cursor.count, 4); // 23 Easy + 9 / 10 + 1
        // Move cursor right and confirm page 0 -> creates row VMs and moves to page 1.
        fe.update(&press(FRONT_END_INPUT_RIGHT), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.cursor.current, 1);
        let rows = fe.draw_practice_rows(&stats);
        assert!(rows.iter().any(|r| r.text.contains("Stage -") || r.text.contains("Stage ")));
        assert!(rows.iter().any(|r| r.text.contains("    ")));
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.practice_page_cursor.current, 1);
        assert!(fe.practice_row_vm_ids.iter().all(|id| *id != 0));
        assert!(!host.centered_texts.is_empty());
        assert!(host
            .centered_texts
            .iter()
            .any(|(_, color, t)| *color == 0x00ff_ff80 && t.starts_with("No.  3 Test")));
        let rows = fe.draw_practice_rows(&stats);
        assert_eq!(rows.len(), 3);
        // Cancel begins closing; after 6 frames returns to main menu.
        fe.update(&press(FRONT_END_INPUT_CANCEL), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 4);
        for _ in 0..6 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::MainMenuReturn);
    }

    #[test]
    fn music_room_parses_comments_warns_locked_track_and_plays() {
        let mut raw = Vec::new();
        for (index, title) in ["Title One", "Title Two"].iter().enumerate() {
            raw.extend_from_slice(format!("@bgm/th10_{:02}.wav\r\n", index + 1).as_bytes());
            raw.extend_from_slice(title.as_bytes());
            raw.extend_from_slice(b"\r\n");
            for line in 1..=8 {
                raw.extend_from_slice(format!("comment {index}-{line}\r\n").as_bytes());
            }
        }
        let mut host = MockHost {
            music_data: Some(raw),
            ..MockHost::default()
        };
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let mut fe = FrontEndController::new();
        fe.set_screen(FrontEndScreen::MusicRoom);
        fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.music_track_count, 2);
        assert_eq!(fe.music_paths[0], "bgm/th10_01.wav");
        assert_eq!(fe.music_titles[1], "Title Two");
        assert_eq!(fe.music_comments[1][7], "comment 1-8");
        assert_eq!(fe.cursor.count, 2);
        assert!(fe.music_comment_vm_ids.iter().all(|id| *id != 0));
        for _ in 0..10 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 1);
        for _ in 0..6 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        assert!(fe.music_row_vm_ids[0] != 0);
        assert!(host.text_left.iter().any(|(_, _, t)| t.starts_with("No.1")));
        // First confirm on an unseen track shows the warning instead of playing.
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.music_warning, 1);
        assert_eq!(host.music_loaded.len(), 0);
        assert!(host.queue_commands.iter().any(|(c, op, _)| c == "dummy" && *op == 3));
        // Comment rows draw warning lines while warning is active.
        for _ in 0..17 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert!(host
            .text_left
            .iter()
            .any(|(_, color, t)| *color == 0x0080_80ff && t.contains("選択した曲")));
        // Second confirm plays and marks the profile byte.
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.music_warning, 0);
        assert_eq!(host.music_loaded, vec!["bgm/th10_01.wav".to_owned()]);
        assert_eq!(stats.profile_byte(MUSIC_SEEN_OFFSET), 1);
        // Cancel closes the room and restores title music.
        fe.update(&press(FRONT_END_INPUT_CANCEL), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        for _ in 0..10 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::MainMenuReturn);
        assert!(host.music_loaded.iter().any(|p| p == "bgm/th10_02.wav"));
        assert!(host.music_played.contains(&(0, 0)));
    }

    #[test]
    fn score_entry_screen_inserts_score_edits_name_and_opens_replay_save() {
        let mut host = MockHost {
            timestamp: 1_700_000_000,
            ..MockHost::default()
        };
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let mut fe = FrontEndController::new();
        fe.game_state.score = 2_000_000;
        fe.game_state.character = 1;
        fe.game_state.shot_type = 2;
        fe.game_state.difficulty = 2;
        fe.set_screen(FrontEndScreen::ScoreEntry);
        fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 1);
        assert_eq!(fe.cursor.count, 30);
        assert_eq!(stats.profile_byte(MUSIC_SEEN_OFFSET + 17), 1);
        assert_eq!(fe.cursor.current, 0);
        assert_eq!(fe.score_entry_unavailable, 0);
        let shot = 1 * 3 + 2;
        let slot = &stats.records[shot].rank_scores[2][0];
        assert_eq!(slot.score, 2_000_000);
        assert_eq!(slot.active, 8);
        assert_eq!(slot.status as i8, 2);
        assert_eq!(slot.extra, 1_700_000_000);
        assert_eq!(f32::from_bits(slot.padding), 88.5);
        assert_eq!(host.music_loaded, vec!["bgm/th10_17.wav".to_owned()]);
        assert!(host.music_played.contains(&(0, 17)));
        assert_eq!(fe.selected_stage, 0);
        for _ in 0..7 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        let rows = fe.draw_score_entry_rows(&stats);
        assert!(rows.iter().any(|r| r.text.contains("2000000")));
        assert_eq!(
            rows.iter()
                .filter(|r| r.text == "_" && r.position.y < 300.0)
                .count(),
            1
        );
        // Type "Z", then backspace it, then type "Z" and accept.
        let alphabet_len = RESULT_ALPHABET.len() as i32;
        fe.score_entry_keyboard_cursor.select(25);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.score_entry_name_string(), "Z       ");
        fe.score_entry_keyboard_cursor.select(alphabet_len - 2);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.score_entry_name_string(), "        ");
        fe.score_entry_keyboard_cursor.select(25);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        fe.score_entry_keyboard_cursor.select(alphabet_len - 1);
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        assert_eq!(stats.records[shot].rank_scores[2][0].player_name[0], b'Z');
        assert_eq!(stats.profile_byte(0x1d878), b'Z');
        for _ in 0..6 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::ReplaySave);
        assert_eq!(fe.screen_state, 0);
    }

    #[test]
    fn score_entry_unavailable_closes_on_confirm() {
        let mut host = MockHost::default();
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let mut fe = FrontEndController::new();
        fe.game_state.score = -1;
        fe.game_state.difficulty = 0;
        fe.set_screen(FrontEndScreen::ScoreEntry);
        fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.score_entry_unavailable, 1);
        for _ in 0..7 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen_state, 2);
        let rows = fe.draw_score_entry_rows(&stats);
        assert_eq!(rows.len(), 10);
        assert!(!rows.iter().any(|r| r.text == "_"));
        fe.update(&press(FRONT_END_INPUT_CONFIRM), &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen_state, 3);
        for _ in 0..6 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.screen, FrontEndScreen::ReplaySave);
    }

    #[test]
    fn idle_demo_triggers_mode12_after_900_frames_and_loads_attract_replay() {
        let mut host = MockHost::default();
        let mut preview = ReplayPreview::from_header(crate::formats::replay::DataHeader {
            character: 1,
            shot_type: 2,
            difficulty: 3,
            completion_state: 8,
            ..crate::formats::replay::DataHeader::default()
        });
        preview.path = "demo/demo1.rpy".to_owned();
        preview.stage_headers[3] = Some(crate::core::result::ReplayStagePreview {
            score: 1234,
            unknown_1b4: 0,
        });
        host.replay_previews.insert("demo/demo1.rpy".to_owned(), preview);
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let mut fe = FrontEndController::new();
        fe.set_screen(FrontEndScreen::MainMenu);
        fe.screen_state = 2;
        for _ in 0..900 {
            fe.update(&idle(), &mut stats, &mut cfg, &mut host);
        }
        assert_eq!(fe.next_game_mode, Some(12));
        assert_eq!(fe.selected_stage, 3);
        assert_eq!(fe.game_state.character, 1);
        assert_eq!(fe.game_state.shot_type, 2);
        assert_eq!(fe.saved_difficulty, 1);
        assert_eq!(fe.game_state.difficulty, 3);
        assert_eq!(fe.transition_mode, 0);
        assert_eq!(host.started_demo.as_deref(), Some("demo/demo1.rpy"));
        assert_eq!(fe.next_demo, 1);
        assert_eq!(fe.idle_frames, 0);
        // Input activity resets the idle counter instead of triggering.
        let mut fe2 = FrontEndController::new();
        fe2.set_screen(FrontEndScreen::MainMenu);
        fe2.screen_state = 2;
        fe2.idle_frames = 100;
        let mut active = idle();
        active.current = 0x0001;
        fe2.update(&active, &mut stats, &mut cfg, &mut host);
        assert_eq!(fe2.idle_frames, 0);
    }

    #[test]
    fn initialize_mode2_opens_replay_screen_with_locked_callback_interrupt() {
        let mut host = MockHost::default();
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let mut fe = FrontEndController::new();
        fe.transition_mode = 2;
        let input = idle();
        fe.update(&input, &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen, FrontEndScreen::Replay);
        assert_eq!(fe.transition_mode, 1);
        assert!(fe.front_end_flags & FRONT_END_DRAW_CALLBACK_UNLOCKED != 0);
        let root_id = host
            .created
            .iter()
            .find(|(_, script)| *script == 0x5b)
            .map(|(id, _)| *id)
            .expect("mode 2 creates VM 0x5b");
        assert_eq!(fe.vm_ids[0x5b], root_id);
        assert!(host.interrupts.contains(&(root_id, 9)));
        assert!(host.created.iter().any(|(_, script)| *script == 0x65));
        // Title music is loaded before the mode 2 replay-menu dispatch.
        assert_eq!(host.music_loaded, vec!["bgm/th10_02.wav".to_owned()]);
        assert!(host.music_played.contains(&(0, 0)));
    }

    #[test]
    fn initialize_mode3_opens_score_entry_and_queues_score_entry_bgm() {
        let mut host = MockHost::default();
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let mut fe = FrontEndController::new();
        fe.transition_mode = 3;
        fe.game_state.character = 1;
        fe.game_state.shot_type = 2;
        fe.game_state.difficulty = 2;
        fe.game_state.score = 2_000_000;
        let input = idle();
        fe.update(&input, &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen, FrontEndScreen::ScoreEntry);
        assert_eq!(fe.transition_mode, 1);
        assert!(fe.front_end_flags & FRONT_END_DRAW_CALLBACK_UNLOCKED != 0);
        let root_id = host
            .created
            .iter()
            .find(|(_, script)| *script == 0x5b)
            .map(|(id, _)| *id)
            .expect("mode 3 creates VM 0x5b");
        assert!(host.interrupts.contains(&(root_id, 9)));
        assert!(host.created.iter().any(|(_, script)| *script == 0x5e));
        assert!(host.created.iter().any(|(_, script)| *script == 0x68));
        assert_eq!(host.music_loaded, vec!["bgm/th10_17.wav".to_owned()]);
        assert!(host.music_played.contains(&(0, 17)));
        let shot = 1 * 3 + 2;
        let row = &stats.records[shot].rank_scores[2][0];
        assert_eq!(row.score, 2_000_000);
    }

    #[test]
    fn initialize_mode1_and_demo_transition_restore_saved_difficulty() {
        let mut host = MockHost::default();
        let mut stats = Statistics::new(&mut crate::core::rng::Rng::default());
        let mut cfg = Config::default();
        let mut fe = FrontEndController::new();
        fe.transition_mode = 1;
        fe.game_state.difficulty = 4;
        let input = idle();
        fe.update(&input, &mut stats, &mut cfg, &mut host);
        assert_eq!(fe.screen, FrontEndScreen::MainMenuReturn);
        assert_eq!(host.music_loaded, vec!["bgm/th10_02.wav".to_owned()]);

        // A demo transition suppresses the title music load and restores the
        // difficulty saved before the attract replay replaced it.
        let mut demo = FrontEndController::new();
        demo.transition_mode = 0;
        demo.saved_difficulty = 3;
        demo.game_state.difficulty = 1;
        demo.front_end_flags |= FRONT_END_FLAG_DEMO_TRANSITION;
        let mut host2 = MockHost::default();
        demo.update(&input, &mut stats, &mut cfg, &mut host2);
        assert_eq!(demo.game_state.difficulty, 3);
        assert!(host2.music_loaded.is_empty());
        assert_eq!(demo.front_end_flags & FRONT_END_FLAG_DEMO_TRANSITION, 0);
    }
}
