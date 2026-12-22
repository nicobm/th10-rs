//! TH10 debug script viewer (`ScriptViewer.cpp`, `ScriptViewer.hpp`).
//!
//! This headless translation keeps the original debug browser state machine:
//! ECL file enumeration, three wrapped cursors, manager creation/release,
//! debug enemy spawn/lifecycle, pause/resume chain actions, status text and
//! the overlay VM draw. Platform manager ownership and Win32 file enumeration
//! go through [`ScriptViewerHost`].

use crate::core::anm::AnmVm;
use crate::core::ascii::AsciiManager;
use crate::core::chain::{Chain, FLAG_ENABLED};
use crate::core::ecl::{CodePtr, EclHost, EclVmContext};
use crate::core::frontend::FrontEndCursor;
use crate::core::input::InputBinding;
use crate::core::types::Float3;
use crate::formats::ecl::EclDatabase;

pub const SCRIPT_VIEWER_CALC_PRIORITY: i32 = 5;
pub const SCRIPT_VIEWER_DRAW_PRIORITY: i32 = 0x27;
pub const SCRIPT_VIEWER_DEBUG_SPAWN_LIFE: i32 = 10_000;

/// Platform/debug manager services used by the script-viewer state machine.
pub trait ScriptViewerHost {
    fn list_ecl_files(&mut self) -> Vec<String>;
    fn set_next_game_mode(&mut self, mode: i32);
    fn release_debug_owners(&mut self);
    fn start_loader(&mut self);
    fn create_player(&mut self);
    fn create_bullets(&mut self);
    fn create_bomb(&mut self);
    fn create_item_manager(&mut self);
    fn create_popups(&mut self);
    fn create_enemy_manager(&mut self, script_file: &str);
    fn create_gui(&mut self);
    fn enemy_subroutine_count(&mut self) -> usize;
    fn enemy_manager_present(&mut self) -> bool;
    fn enemy_subroutine_name(&mut self, index: i32) -> Option<String>;
    fn active_enemy_count(&mut self) -> i32;
    fn suspend_player(&mut self);
    fn reset_player_runtime(&mut self);
    fn suspend_bullets(&mut self);
    fn reset_bullets_pool(&mut self);
    fn suspend_enemies(&mut self);
    fn clear_enemies(&mut self);
    fn reset_gui(&mut self);
    fn suspend_items(&mut self);
    fn clear_items(&mut self);
    fn spawn_debug_enemy(&mut self, subroutine: &str, position: Float3, life: i32);
    fn resume_player(&mut self);
    fn resume_bullets(&mut self);
    fn resume_enemies(&mut self);
    fn resume_items(&mut self);
    fn draw_debug_vm(&mut self, vm: &mut AnmVm, position: Float3);
}

/// Minimal ECL VM state retained for the debug viewer's loaded script database
/// and active subroutine host.
#[derive(Clone, Debug)]
pub struct ScriptViewerEclVm {
    pub context: EclVmContext,
}

impl ScriptViewerEclVm {
    pub fn new(db: &EclDatabase, name: &str) -> Option<Self> {
        let (file, off) = db.find_subroutine(name.as_bytes())?;
        let mut context = EclVmContext::new();
        context.instruction = Some(CodePtr { file, off });
        context.current_time = 0.0;
        context.difficulty_mask = 0xff;
        Some(Self { context })
    }

    pub fn run(&mut self, db: &EclDatabase, time_delta: f32) -> i32 {
        struct Neutral;
        impl EclHost for Neutral {}
        let mut host = Neutral;
        self.context.run(&mut host, db, time_delta)
    }
}

#[derive(Debug)]
pub struct ScriptViewerView {
    pub unknown_000: u32,
    pub unknown_004: u32,
    pub update_task: Option<crate::core::chain::ChainId>,
    pub draw_task: Option<crate::core::chain::ChainId>,
    pub worker: crate::core::worker::ScriptViewerWorker,
    pub unknown_02c: u32,
    pub state: i32,
    pub script_names: Vec<String>,
    pub script_count: i32,
    pub menu: FrontEndCursor,
    pub files: FrontEndCursor,
    pub entries: FrontEndCursor,
    pub unknown_2c4: u32,
    pub vm: AnmVm,
    pub position: Float3,
    pub value680: i32,
    pub flags: u32,
    pub script_database: Option<EclDatabase>,
    pub debug_vm: Option<ScriptViewerEclVm>,
}

impl Default for ScriptViewerView {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptViewerView {
    /// `ScriptViewerView::ScriptViewerView` (0x40A940): zero the owner and
    /// set construction flag bit 1.
    pub fn new() -> Self {
        Self {
            unknown_000: 2,
            unknown_004: 0,
            update_task: None,
            draw_task: None,
            worker: crate::core::worker::ScriptViewerWorker::new(),
            unknown_02c: 0,
            state: 0,
            script_names: Vec::new(),
            script_count: 0,
            menu: FrontEndCursor::default(),
            files: FrontEndCursor::default(),
            entries: FrontEndCursor::default(),
            unknown_2c4: 0,
            vm: AnmVm::default(),
            position: Float3::ZERO,
            value680: 0,
            flags: 0,
            script_database: None,
            debug_vm: None,
        }
    }

    /// `ScriptViewerView::RegisterTasks` (0x40A?): reset stage route words and
    /// register calc priority 5 and draw priority 0x27 with flag bit 1 set.
    pub fn register_tasks(&mut self, chain: &mut Chain) -> i32 {
        let mut calc = chain.alloc(0);
        calc.flags |= FLAG_ENABLED;
        chain.add_to_calc(calc.clone(), SCRIPT_VIEWER_CALC_PRIORITY);
        self.update_task = Some(calc.id);

        let mut draw = chain.alloc(0);
        draw.flags |= FLAG_ENABLED;
        chain.add_to_draw(draw.clone(), SCRIPT_VIEWER_DRAW_PRIORITY);
        self.draw_task = Some(draw.id);
        0
    }

    pub fn clear_script_names(&mut self) {
        self.script_names.clear();
    }

    fn script_name(&self, index: i32) -> &str {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.script_names.get(i))
            .map(String::as_str)
            .unwrap_or("")
    }

    fn select_entry(cursor: &mut FrontEndCursor, value: i32) {
        if cursor.count != 0 {
            cursor.current = if value >= cursor.count {
                cursor.count - 1
            } else {
                value
            };
        } else {
            cursor.current = 0;
        }
    }

    /// `ScriptViewerView::InitializeManagers` (0x40A?): create every debug
    /// manager in target order, set the entry count from the enemy ECL
    /// database and clamp the entry cursor through its initial move pair.
    pub fn initialize_managers(&mut self, host: &mut dyn ScriptViewerHost) -> i32 {
        host.create_player();
        host.create_bullets();
        host.create_bomb();
        host.create_item_manager();
        host.create_popups();
        let file_name = self.script_name(self.files.current).to_owned();
        host.create_enemy_manager(&file_name);
        host.create_gui();
        self.entries.count = host.enemy_subroutine_count() as i32;
        self.entries.move_by(1);
        self.entries.move_by(-1);
        self.state = 1;
        0
    }

    /// `ScriptViewerView::Update` (0x40A?).
    pub fn update(&mut self, input: &mut InputBinding, host: &mut dyn ScriptViewerHost) -> i32 {
        match self.state {
            4 => {
                input.previous_held = input.previous_raw;
                input.previous_raw = input.current;
                input.update_debug_repeat();
                input.frame_mask_032 = input.pressed;
                if input.frame_mask_032 & 8 != 0 {
                    host.resume_player();
                    host.reset_player_runtime();
                    host.resume_bullets();
                    host.reset_bullets_pool();
                    host.resume_enemies();
                    host.clear_enemies();
                    host.resume_items();
                    host.clear_items();
                    self.state = 1;
                }
            }
            1 => {
                self.menu.previous = self.menu.current;
                if input.is_active_inline(0x20) {
                    self.menu.move_by(1);
                }
                if input.is_active_inline(0x10) {
                    self.menu.move_by(-1);
                }
                match self.menu.current {
                    2 => {
                        if input.pressed & 0x1001 != 0 {
                            host.set_next_game_mode(3);
                        }
                    }
                    1 => {
                        if host.enemy_manager_present() {
                            self.entries.previous = self.entries.current;
                            if input.is_repeated(0x80) {
                                self.entries.move_by(1);
                            }
                            if input.is_repeated(0x40) {
                                self.entries.move_by(-1);
                            }
                            if input.released & 0x1001 != 0 {
                                host.suspend_player();
                                host.reset_player_runtime();
                                host.suspend_bullets();
                                host.reset_bullets_pool();
                                host.suspend_enemies();
                                host.clear_enemies();
                                host.reset_gui();
                                host.suspend_items();
                                host.clear_items();
                                let subroutine = host
                                    .enemy_subroutine_name(self.entries.current)
                                    .unwrap_or_default();
                                host.spawn_debug_enemy(
                                    &subroutine,
                                    Float3::ZERO,
                                    SCRIPT_VIEWER_DEBUG_SPAWN_LIFE,
                                );
                                self.state = 4;
                            }
                        }
                    }
                    0 => {
                        self.files.previous = self.files.current;
                        if input.is_active_inline(0x80) {
                            self.files.move_by(1);
                        }
                        if input.is_active_inline(0x40) {
                            self.files.move_by(-1);
                        }
                        if input.pressed & 0x1001 != 0 {
                            host.release_debug_owners();
                            self.flags &= !2;
                            host.start_loader();
                            self.state = 2;
                        }
                    }
                    _ => {}
                }
            }
            0 => {
                self.clear_script_names();
                let names = host.list_ecl_files();
                let count = names.len() as i32;
                self.script_names = names;
                self.script_count = count;
                self.menu.count = 3;
                self.menu.wraps = 1;
                Self::select_entry(&mut self.menu, 0);
                self.files.count = count;
                self.files.wraps = 1;
                Self::select_entry(&mut self.files, 0);
                self.entries.count = 1;
                self.entries.wraps = 1;
                Self::select_entry(&mut self.entries, 0);
                self.state = 1;
                self.position = Float3::new(0.0, 32.0, 0.0);
                self.value680 = 1000;
            }
            _ => {}
        }
        1
    }

    fn format_precision3(value: i32) -> String {
        if value < 0 {
            format!("-{:03}", value.unsigned_abs())
        } else {
            format!("{value:03}")
        }
    }

    /// `ScriptViewerView::Draw` (0x40?).
    pub fn draw(&mut self, ascii: &mut AsciiManager, host: &mut dyn ScriptViewerHost) -> i32 {
        let mut text_position = Float3::new(0.0, 0.0, 0.0);
        ascii.add_small_string(text_position, "SprtView\n");
        match self.state {
            2 => {
                ascii.color = 0xffff_4040;
                text_position = Float3::new(32.0, 16.0, 0.0);
                let name = self.script_name(self.files.current).to_owned();
                ascii.add_small_string(text_position, format!("Loading {name}"));
                ascii.color = 0xffff_ffff;
                return 1;
            }
            1 => {
                text_position = Float3::new(42.0, 16.0, 0.0);
                if self.script_count != 0 {
                    let name = self.script_name(self.files.current).to_owned();
                    ascii.add_small_string(text_position, format!("File {name}"));
                } else {
                    ascii.add_small_string(text_position, "File not found.");
                }
                text_position.y = 26.0;
                if host.enemy_manager_present() {
                    let name = host
                        .enemy_subroutine_name(self.entries.current)
                        .unwrap_or_default();
                    ascii.add_small_string(text_position, format!("Ecl {name}"));
                } else {
                    ascii.add_small_string(
                        text_position,
                        format!("Ecl {}", self.entries.current),
                    );
                }
                text_position.y = 36.0;
                ascii.add_small_string(text_position, "Quit");
                text_position.x = 32.0;
                text_position.y = self.menu.current as f32 * 10.0 + 16.0;
                ascii.add_small_string(text_position, ">");
                ascii.color = 0xffff_ffff;
            }
            4 => {
                text_position = Float3::new(500.0, 240.0, 0.0);
                let count = host.active_enemy_count();
                ascii.add_small_string(text_position, format!("Enemy {count}"));
                return 1;
            }
            3 => {
                ascii.color = 0xffa0_a0a0;
                let status_position = Float3::new(32.0, 16.0, 0.0);
                ascii.add_small_string(
                    status_position,
                    format!(
                        "Pos {} {}",
                        Self::format_precision3(self.position.x as i32),
                        Self::format_precision3(self.position.y as i32)
                    ),
                );
                ascii.color = 0xffff_ffff;
            }
            _ => return 1,
        }
        if self.flags & 2 != 0 {
            let position = Float3::new(320.0, 240.0, 0.0);
            self.vm.position = position;
            host.draw_debug_vm(&mut self.vm, position);
        }
        1
    }
}

/// `ScriptViewerCreate` (0x40?).
pub fn script_viewer_create(chain: &mut Chain) -> Option<Box<ScriptViewerView>> {
    let mut viewer = Box::new(ScriptViewerView::new());
    if viewer.register_tasks(chain) != 0 {
        return None;
    }
    Some(viewer)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestViewerHost {
        files: Vec<String>,
        events: Vec<String>,
        subroutine_count: usize,
        enemy_present: bool,
    }

    impl TestViewerHost {
        fn new() -> Self {
            Self {
                files: Vec::new(),
                events: Vec::new(),
                subroutine_count: 1,
                enemy_present: true,
            }
        }
    }

    impl ScriptViewerHost for TestViewerHost {
        fn list_ecl_files(&mut self) -> Vec<String> {
            self.files.clone()
        }

        fn set_next_game_mode(&mut self, mode: i32) {
            self.events.push(format!("mode:{mode}"));
        }

        fn release_debug_owners(&mut self) {
            self.events.push("release_owners".into());
        }

        fn start_loader(&mut self) {
            self.events.push("start_loader".into());
        }

        fn create_player(&mut self) {
            self.events.push("create_player".into());
        }

        fn create_bullets(&mut self) {
            self.events.push("create_bullets".into());
        }

        fn create_bomb(&mut self) {
            self.events.push("create_bomb".into());
        }

        fn create_item_manager(&mut self) {
            self.events.push("create_items".into());
        }

        fn create_popups(&mut self) {
            self.events.push("create_popups".into());
        }

        fn create_enemy_manager(&mut self, script_file: &str) {
            self.events
                .push(format!("create_enemies:{script_file}"));
        }

        fn create_gui(&mut self) {
            self.events.push("create_gui".into());
        }

        fn enemy_subroutine_count(&mut self) -> usize {
            self.subroutine_count
        }

        fn enemy_manager_present(&mut self) -> bool {
            self.enemy_present
        }

        fn enemy_subroutine_name(&mut self, index: i32) -> Option<String> {
            let name = match index {
                0 => "main",
                1 => "boss",
                _ => "extra",
            };
            Some(name.to_owned())
        }

        fn active_enemy_count(&mut self) -> i32 {
            3
        }

        fn suspend_player(&mut self) {
            self.events.push("suspend_player".into());
        }

        fn reset_player_runtime(&mut self) {
            self.events.push("reset_player".into());
        }

        fn suspend_bullets(&mut self) {
            self.events.push("suspend_bullets".into());
        }

        fn reset_bullets_pool(&mut self) {
            self.events.push("reset_bullets".into());
        }

        fn suspend_enemies(&mut self) {
            self.events.push("suspend_enemies".into());
        }

        fn clear_enemies(&mut self) {
            self.events.push("clear_enemies".into());
        }

        fn reset_gui(&mut self) {
            self.events.push("reset_gui".into());
        }

        fn suspend_items(&mut self) {
            self.events.push("suspend_items".into());
        }

        fn clear_items(&mut self) {
            self.events.push("clear_items".into());
        }

        fn spawn_debug_enemy(&mut self, subroutine: &str, position: Float3, life: i32) {
            self.events.push(format!(
                "spawn:{subroutine}:{:.0},{:.0},{:.0}:{life}",
                position.x, position.y, position.z
            ));
        }

        fn resume_player(&mut self) {
            self.events.push("resume_player".into());
        }

        fn resume_bullets(&mut self) {
            self.events.push("resume_bullets".into());
        }

        fn resume_enemies(&mut self) {
            self.events.push("resume_enemies".into());
        }

        fn resume_items(&mut self) {
            self.events.push("resume_items".into());
        }

        fn draw_debug_vm(&mut self, vm: &mut AnmVm, position: Float3) {
            vm.position = position;
            self.events.push(format!(
                "draw_vm:{:.0},{:.0}",
                position.x, position.y
            ));
        }
    }

    #[test]
    fn register_tasks_priorities_and_viewer_create() {
        let mut chain = Chain::new();
        let viewer = script_viewer_create(&mut chain).expect("unexpected unwrap");
        assert_eq!(viewer.unknown_000 & 2, 2);
        assert_eq!(chain.calc_list().len(), 1);
        assert_eq!(chain.draw_list().len(), 1);
        assert_eq!(chain.calc_list()[0].prio, 5);
        assert_eq!(chain.draw_list()[0].prio, 0x27);
        assert!(chain.calc_list()[0].flags & FLAG_ENABLED != 0);
        assert!(chain.draw_list()[0].flags & FLAG_ENABLED != 0);
    }

    #[test]
    fn state_zero_enumerates_files_and_state_one_draw_rows() {
        let mut chain = Chain::new();
        let mut viewer = script_viewer_create(&mut chain).expect("unexpected unwrap");
        let mut host = TestViewerHost::new();
        host.files = vec!["a.ecl".into(), "b.ecl".into()];
        viewer.entries.count = 2;
        viewer.script_database = Some(EclDatabase::new());
        let mut input = InputBinding::default();
        viewer.update(&mut input, &mut host);
        assert_eq!(viewer.state, 1);
        assert_eq!(viewer.script_count, 2);
        assert_eq!(viewer.script_names, vec!["a.ecl", "b.ecl"]);
        assert_eq!(viewer.menu.count, 3);
        assert_eq!(viewer.files.count, 2);
        assert_eq!(viewer.entries.count, 1);
        assert_eq!(viewer.position, Float3::new(0.0, 32.0, 0.0));
        assert_eq!(viewer.value680, 1000);

        let mut ascii = AsciiManager::new(None);
        viewer.flags = 2;
        viewer.draw(&mut ascii, &mut host);
        let texts: Vec<&str> = ascii.strings.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "SprtView\n",
                "File a.ecl",
                "Ecl main",
                "Quit",
                ">"
            ]
        );
        assert_eq!(host.events.last().map(String::as_str), Some("draw_vm:320,240"));

        ascii.strings.clear();
        host.enemy_present = false;
        viewer.entries.current = 17;
        viewer.draw(&mut ascii, &mut host);
        assert_eq!(ascii.strings[2].text, "Ecl 17");
    }

    #[test]
    fn menu_file_confirm_releases_owners_and_starts_loader() {
        let mut chain = Chain::new();
        let mut viewer = script_viewer_create(&mut chain).expect("unexpected unwrap");
        let mut host = TestViewerHost::new();
        host.files = vec!["a.ecl".into()];
        let mut input = InputBinding::default();
        viewer.update(&mut input, &mut host);
        host.events.clear();
        viewer.flags = 3;
        let mut confirm = InputBinding {
            pressed: 0x1001,
            ..InputBinding::default()
        };
        viewer.update(&mut confirm, &mut host);
        assert_eq!(viewer.state, 2);
        assert_eq!(viewer.flags & 2, 0);
        assert_eq!(host.events, vec!["release_owners", "start_loader"]);
        let mut ascii = AsciiManager::new(None);
        viewer.draw(&mut ascii, &mut host);
        assert_eq!(ascii.strings[1].text, "Loading a.ecl");
        assert_eq!(ascii.strings[1].color, 0xffff_4040);
    }

    #[test]
    fn initialize_managers_creates_in_order_and_clamps_entries() {
        let mut chain = Chain::new();
        let mut viewer = script_viewer_create(&mut chain).expect("unexpected unwrap");
        let mut host = TestViewerHost::new();
        host.files = vec!["stage01.ecl".into()];
        viewer.script_names = vec!["stage01.ecl".into()];
        viewer.script_count = 1;
        viewer.files.count = 1;
        host.subroutine_count = 5;
        viewer.initialize_managers(&mut host);
        assert_eq!(
            host.events,
            vec![
                "create_player",
                "create_bullets",
                "create_bomb",
                "create_items",
                "create_popups",
                "create_enemies:stage01.ecl",
                "create_gui"
            ]
        );
        assert_eq!(viewer.entries.count, 5);
        assert_eq!(viewer.entries.current, 0);
        assert_eq!(viewer.state, 1);
    }

    #[test]
    fn entry_confirm_spawns_debug_enemy_and_debug_draw_retires_on_repeat_edge() {
        let mut chain = Chain::new();
        let mut viewer = script_viewer_create(&mut chain).expect("unexpected unwrap");
        let mut host = TestViewerHost::new();
        viewer.state = 1;
        viewer.menu.count = 3;
        viewer.menu.current = 1;
        viewer.entries.count = 3;
        viewer.entries.current = 1;
        let mut ascii = AsciiManager::new(None);
        viewer.draw(&mut ascii, &mut host);
        ascii.strings.clear();
        viewer.state = 4;
        viewer.draw(&mut ascii, &mut host);
        assert_eq!(ascii.strings[1].text, "Enemy 3");
        assert_eq!(ascii.strings[1].position, Float3::new(500.0, 240.0, 0.0));
        assert!(!host.events.contains(&"draw_vm:320,240".to_owned()));

        host.events.clear();
        viewer.state = 1;
        let mut confirm = InputBinding {
            released: 0x1001,
            ..InputBinding::default()
        };
        viewer.update(&mut confirm, &mut host);
        assert_eq!(viewer.state, 4);
        assert_eq!(
            host.events,
            vec![
                "suspend_player",
                "reset_player",
                "suspend_bullets",
                "reset_bullets",
                "suspend_enemies",
                "clear_enemies",
                "reset_gui",
                "suspend_items",
                "clear_items",
                "spawn:boss:0,0,0:10000"
            ]
        );
        host.events.clear();
        let mut debug_input = InputBinding {
            current: 0x0001,
            pressed: 8,
            ..InputBinding::default()
        };
        debug_input.previous_raw = 0;
        viewer.update(&mut debug_input, &mut host);
        assert_eq!(viewer.state, 1);
        assert_eq!(
            host.events,
            vec![
                "resume_player",
                "reset_player",
                "resume_bullets",
                "reset_bullets",
                "resume_enemies",
                "clear_enemies",
                "resume_items",
                "clear_items"
            ]
        );
        assert_eq!(debug_input.previous_raw, 0x0001);
        assert_eq!(debug_input.frame_mask_032, 8);
    }

    #[test]
    fn menu_quit_and_status_draw_precision() {
        let mut chain = Chain::new();
        let mut viewer = script_viewer_create(&mut chain).expect("unexpected unwrap");
        let mut host = TestViewerHost::new();
        viewer.state = 1;
        viewer.menu.count = 3;
        viewer.menu.current = 2;
        let confirm = InputBinding {
            pressed: 0x1001,
            ..InputBinding::default()
        };
        let mut input = confirm;
        viewer.update(&mut input, &mut host);
        assert_eq!(host.events, vec!["mode:3"]);

        let mut ascii = AsciiManager::new(None);
        viewer.state = 3;
        viewer.position = Float3::new(12.0, -3.0, 0.0);
        viewer.flags = 0;
        viewer.draw(&mut ascii, &mut host);
        assert_eq!(ascii.strings[1].text, "Pos 012 -003");
        assert_eq!(ascii.strings[1].color, 0xffa0_a0a0);
        assert_eq!(ascii.color, 0xffff_ffff);
    }
}
