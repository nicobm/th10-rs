//! TH10 debug script-test view (`SptTest.cpp`, `SptTest.hpp`).
//!
//! The original debug owner enumerates `../../data/*.ecl`, drives three
//! wrapped script-viewer cursors from front-end input, and runs a selected
//! ECL subroutine through the neutral base host. This safe translation keeps
//! the state machine, cursor helpers and ASCII draw rows; filesystem listing
//! and the asynchronous loader/supervisor hand-off go through [`SptTestHost`].

use crate::core::ascii::AsciiManager;
use crate::core::chain::{Chain, FLAG_ENABLED};
use crate::core::ecl::{CodePtr, EclHost, EclVmContext};
use crate::core::frontend::FrontEndCursor;
use crate::core::input::InputBinding;
use crate::core::types::Float3;
use crate::formats::ecl::EclDatabase;

pub const SPT_TEST_UPDATE_PRIORITY: i32 = 5;
pub const SPT_TEST_DRAW_PRIORITY: i32 = 0x27;

/// External services used by the debug view. The original calls Win32
/// `FindFirstFileA`, starts the SptTest loader worker, and writes the
/// supervisor `nextGameMode` global.
pub trait SptTestHost {
    fn list_ecl_files(&mut self) -> Vec<String>;
    fn start_script_loader(&mut self) {}
    fn set_next_game_mode(&mut self, _mode: i32) {}
}

/// Neutral `EnemyEclHostBaseView` defaults (dispatch returns 0, operand reads
/// return 0/0.0, thread methods are no-ops).
struct NeutralEclHost;
impl EclHost for NeutralEclHost {}

#[derive(Clone, Debug)]
pub struct SptTestVm {
    pub context: EclVmContext,
}

impl SptTestVm {
    /// `EclVmScriptDatabase::CreateHost` (0x450500) over the base host:
    /// find the selected subroutine and point the context at its first
    /// instruction with time zero.
    pub fn create(db: &EclDatabase, name: &str) -> Option<Self> {
        let (file, off) = db.find_subroutine(name.as_bytes())?;
        let mut context = EclVmContext::new();
        context.instruction = Some(CodePtr { file, off });
        context.current_time = 0.0;
        context.difficulty_mask = 0xff;
        Some(Self { context })
    }
}

#[derive(Clone, Debug)]
pub struct SptTestView {
    pub flags: u32,
    pub update_task_id: Option<crate::core::chain::ChainId>,
    pub draw_task_id: Option<crate::core::chain::ChainId>,
    pub state: i32,
    pub script_names: Vec<String>,
    pub script_count: i32,
    pub menu: FrontEndCursor,
    pub files: FrontEndCursor,
    pub entries: FrontEndCursor,
    pub position: Float3,
    pub value_2d0: i32,
    pub flags_2d4: u32,
    pub script_database: Option<EclDatabase>,
    pub active_vm: Option<SptTestVm>,
    pub script_data: Vec<u8>,
}

impl Default for SptTestView {
    fn default() -> Self {
        Self::new()
    }
}

impl SptTestView {
    /// `SptTestView::SptTestView` (0x42BB30): clear the owner and set the
    /// construction flag bit 1.
    pub fn new() -> Self {
        Self {
            flags: 2,
            update_task_id: None,
            draw_task_id: None,
            state: 0,
            script_names: Vec::new(),
            script_count: 0,
            menu: FrontEndCursor::default(),
            files: FrontEndCursor::default(),
            entries: FrontEndCursor::default(),
            position: Float3::ZERO,
            value_2d0: 0,
            flags_2d4: 0,
            script_database: None,
            active_vm: None,
            script_data: Vec::new(),
        }
    }

    /// `SptTestView::RegisterTasks` (0x42BBD0): calc priority 5 and draw
    /// priority 0x27, both with the target `flags |= 2` enabled bit.
    pub fn register_tasks(&mut self, chain: &mut Chain) -> i32 {
        let mut update = chain.alloc(0);
        update.flags |= FLAG_ENABLED;
        chain.add_to_calc(update.clone(), SPT_TEST_UPDATE_PRIORITY);
        self.update_task_id = Some(update.id);

        let mut draw = chain.alloc(0);
        draw.flags |= FLAG_ENABLED;
        chain.add_to_draw(draw.clone(), SPT_TEST_DRAW_PRIORITY);
        self.draw_task_id = Some(draw.id);
        0
    }

    pub fn clear_script_names(&mut self) {
        self.script_names.clear();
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

    fn script_name(&self, index: i32) -> &str {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.script_names.get(i))
            .map(String::as_str)
            .unwrap_or("")
    }

    fn subroutine_name(&self) -> Option<String> {
        let index = usize::try_from(self.entries.current).ok()?;
        let sub = self.script_database.as_ref()?.subroutines.get(index)?;
        Some(crate::formats::sjis::decode(&sub.name))
    }

    /// `SptTestView::Update` (0x42BFC0): state 0 enumerates scripts, state 1
    /// handles the three cursor groups, state 4 advances the neutral-host
    /// ECL VM until its current instruction clears.
    pub fn update(&mut self, input: &InputBinding, host: &mut dyn SptTestHost) -> i32 {
        match self.state {
            4 => {
                let mut finished = true;
                if let (Some(db), Some(vm)) =
                    (self.script_database.as_ref(), self.active_vm.as_mut())
                {
                    let mut base_host = NeutralEclHost;
                    let _ = vm.context.run(&mut base_host, db, 1.0);
                    finished = vm.context.instruction.is_none();
                }
                if finished {
                    self.active_vm = None;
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
                        if self.script_database.is_some() {
                            self.entries.previous = self.entries.current;
                            if input.is_repeated(0x80) {
                                self.entries.move_by(1);
                            }
                            if input.is_repeated(0x40) {
                                self.entries.move_by(-1);
                            }
                            // `g_FrontEndInput.mask008` aliases the low 16-bit
                            // `released` word of the shared input binding.
                            if input.released & 0x1001 != 0 {
                                self.active_vm = None;
                                let name = self.subroutine_name().unwrap_or_default();
                                self.active_vm = self
                                    .script_database
                                    .as_ref()
                                    .and_then(|db| SptTestVm::create(db, &name));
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
                            self.flags_2d4 &= !2;
                            host.start_script_loader();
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
                self.value_2d0 = 1000;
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

    /// `SptTestView::Draw` (0x42C360).
    pub fn draw(&mut self, ascii: &mut AsciiManager) -> i32 {
        let mut text_position = Float3::new(0.0, 0.0, 0.0);
        ascii.add_small_string(text_position, "Spt Test\n");
        match self.state {
            2 => {
                ascii.color = 0xffff_4040;
                text_position = Float3::new(32.0, 16.0, 0.0);
                let name = self.script_name(self.files.current).to_owned();
                ascii.add_small_string(text_position, format!("Loading {name}"));
                ascii.color = 0xffff_ffff;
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
                if let Some(name) = self.subroutine_name() {
                    ascii.add_small_string(text_position, format!("Ecl {name}"));
                } else {
                    ascii.add_small_string(text_position, "Ecl not load");
                }
                text_position.y = 36.0;
                ascii.add_small_string(text_position, "Quit");
                text_position.x = 32.0;
                text_position.y = self.menu.current as f32 * 10.0 + 16.0;
                ascii.add_small_string(text_position, ">");
                ascii.color = 0xffff_ffff;
            }
            3 => {
                ascii.color = 0xffa0_a0a0;
                let status_position = Float3::new(32.0, 16.0, 0.0);
                let text = format!(
                    "Pos {} {}",
                    Self::format_precision3(self.position.x as i32),
                    Self::format_precision3(self.position.y as i32)
                );
                ascii.add_small_string(status_position, text);
                ascii.color = 0xffff_ffff;
            }
            _ => {}
        }
        1
    }
}

/// `SptTestCreate` (0x42BF30).
pub fn spt_test_create(chain: &mut Chain) -> Option<Box<SptTestView>> {
    let mut view = Box::new(SptTestView::new());
    if view.register_tasks(chain) != 0 {
        return None;
    }
    Some(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::chain::{FLAG_ENABLED, RESULT_CONTINUE};
    use crate::formats::ecl::EclFile;

    struct TestHost {
        files: Vec<String>,
        loader_starts: usize,
        next_modes: Vec<i32>,
    }

    impl SptTestHost for TestHost {
        fn list_ecl_files(&mut self) -> Vec<String> {
            self.files.clone()
        }

        fn start_script_loader(&mut self) {
            self.loader_starts += 1;
        }

        fn set_next_game_mode(&mut self, mode: i32) {
            self.next_modes.push(mode);
        }
    }

    fn test_db() -> EclDatabase {
        let code = [0u8; 0x10];
        let sub_off = 0x30u32;
        let mut raw = vec![0u8; sub_off as usize + 0x10 + code.len()];
        raw[0..4].copy_from_slice(&0x5450_4353u32.to_le_bytes());
        raw[4..6].copy_from_slice(&1u16.to_le_bytes());
        raw[0x10..0x12].copy_from_slice(&1u16.to_le_bytes());
        raw[0x24..0x28].copy_from_slice(&sub_off.to_le_bytes());
        raw[0x28..0x2d].copy_from_slice(b"main\0");
        let ins = sub_off as usize + 0x10;
        // First instruction at time 1 terminates when reached.
        raw[ins..ins + 4].copy_from_slice(&1i32.to_le_bytes());
        raw[ins + 4..ins + 6].copy_from_slice(&1i16.to_le_bytes());
        raw[ins + 6..ins + 8].copy_from_slice(&0x10u16.to_le_bytes());
        raw[ins + 10] = 0xff;
        let file = EclFile::parse(raw).expect("unexpected unwrap");
        let mut db = EclDatabase::new();
        db.add_file(file).expect("unexpected unwrap");
        db
    }

    fn input_current() -> InputBinding {
        InputBinding::default()
    }

    #[test]
    fn register_tasks_uses_calc_5_and_draw_39_with_enabled_flag() {
        let mut chain = Chain::new();
        let view = spt_test_create(&mut chain).expect("unexpected unwrap");
        assert_eq!(view.flags & 2, 2);
        assert_eq!(chain.calc_list().len(), 1);
        assert_eq!(chain.draw_list().len(), 1);
        assert_eq!(chain.calc_list()[0].prio, 5);
        assert_eq!(chain.draw_list()[0].prio, 0x27);
        assert!(chain.calc_list()[0].flags & FLAG_ENABLED != 0);
        assert!(chain.draw_list()[0].flags & FLAG_ENABLED != 0);
        let update_id = view.update_task_id.expect("unexpected unwrap");
        let mut called = 0;
        chain.run_calc(|elem| {
            if elem.id == update_id {
                called += 1;
            }
            RESULT_CONTINUE
        });
        assert_eq!(called, 1);
    }

    #[test]
    fn state_zero_enumerates_files_and_sets_cursor_defaults() {
        let mut view = SptTestView::new();
        let mut host = TestHost {
            files: vec!["a.ecl".into(), "b.ecl".into()],
            loader_starts: 0,
            next_modes: Vec::new(),
        };
        let input = input_current();
        assert_eq!(view.update(&input, &mut host), 1);
        assert_eq!(view.state, 1);
        assert_eq!(view.script_count, 2);
        assert_eq!(view.script_names, vec!["a.ecl", "b.ecl"]);
        assert_eq!(view.menu.count, 3);
        assert_eq!(view.menu.wraps, 1);
        assert_eq!(view.menu.current, 0);
        assert_eq!(view.files.count, 2);
        assert_eq!(view.files.wraps, 1);
        assert_eq!(view.files.current, 0);
        assert_eq!(view.entries.count, 1);
        assert_eq!(view.entries.wraps, 1);
        assert_eq!(view.position, Float3::new(0.0, 32.0, 0.0));
        assert_eq!(view.value_2d0, 1000);
    }

    #[test]
    fn menu_navigation_wraps_and_file_confirm_starts_loader() {
        let mut view = SptTestView::new();
        let mut host = TestHost {
            files: vec!["a.ecl".into(), "b.ecl".into()],
            loader_starts: 0,
            next_modes: Vec::new(),
        };
        view.update(&input_current(), &mut host);

        // Up from menu 0 wraps to menu 2.
        let up = InputBinding {
            pressed: 0x10,
            ..InputBinding::default()
        };
        view.update(&up, &mut host);
        assert_eq!(view.menu.current, 2);
        assert_eq!(view.menu.previous, 0);
        // Confirm at Quit requests supervisor mode 3.
        let confirm = InputBinding {
            pressed: 0x1001,
            ..InputBinding::default()
        };
        view.update(&confirm, &mut host);
        assert_eq!(host.next_modes, vec![3]);

        // File cursor wraps backwards, then confirm releases into loader.
        view.menu.current = 0;
        let left = InputBinding {
            pressed: 0x40,
            ..InputBinding::default()
        };
        view.update(&left, &mut host);
        assert_eq!(view.files.current, 1);
        view.flags_2d4 = 3;
        view.update(&confirm, &mut host);
        assert_eq!(host.loader_starts, 1);
        assert_eq!(view.flags_2d4, 1);
        assert_eq!(view.state, 2);
    }

    #[test]
    fn active_vm_runs_until_instruction_clears_then_retires() {
        let mut view = SptTestView::new();
        view.script_database = Some(test_db());
        view.script_names = vec!["a.ecl".into()];
        view.script_count = 1;
        view.menu.count = 3;
        view.menu.current = 1;
        view.entries.count = 1;
        view.state = 1;
        let mut host = TestHost {
            files: Vec::new(),
            loader_starts: 0,
            next_modes: Vec::new(),
        };
        let confirm = InputBinding {
            released: 0x1001,
            ..InputBinding::default()
        };
        view.update(&confirm, &mut host);
        assert_eq!(view.state, 4);
        assert!(view.active_vm.is_some());
        assert!(view.active_vm.as_ref().expect("unexpected unwrap").context.instruction.is_some());
        // First ECL run advances currentTime to 1 and retains the time-1 stop.
        let idle = InputBinding::default();
        view.update(&idle, &mut host);
        assert_eq!(view.state, 4);
        assert!(view.active_vm.is_some());
        // Second run executes terminate, clears the instruction and retires.
        view.update(&idle, &mut host);
        assert_eq!(view.state, 1);
        assert!(view.active_vm.is_none());
    }

    #[test]
    fn draw_emits_state_rows_and_precision_three_status() {
        let mut view = SptTestView::new();
        let mut ascii = AsciiManager::new(None);
        view.state = 1;
        view.script_names = vec!["stage01.ecl".into()];
        view.script_count = 1;
        view.files.count = 1;
        view.entries.count = 1;
        view.menu.count = 3;
        view.menu.current = 2;
        view.script_database = Some(test_db());
        assert_eq!(view.draw(&mut ascii), 1);
        let texts: Vec<&str> = ascii.strings.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "Spt Test\n",
                "File stage01.ecl",
                "Ecl main",
                "Quit",
                ">"
            ]
        );
        assert_eq!(ascii.strings[0].position, Float3::new(0.0, 0.0, 0.0));
        assert_eq!(ascii.strings[1].position, Float3::new(42.0, 16.0, 0.0));
        assert_eq!(ascii.strings[4].position, Float3::new(32.0, 36.0, 0.0));
        assert_eq!(ascii.color, 0xffff_ffff);

        ascii.strings.clear();
        view.state = 2;
        view.draw(&mut ascii);
        let texts: Vec<&str> = ascii.strings.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["Spt Test\n", "Loading stage01.ecl"]);
        assert_eq!(ascii.strings[1].color, 0xffff_4040);
        assert_eq!(ascii.color, 0xffff_ffff);

        ascii.strings.clear();
        view.state = 3;
        view.position = Float3::new(12.9, -3.2, 0.0);
        view.draw(&mut ascii);
        let texts: Vec<&str> = ascii.strings.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["Spt Test\n", "Pos 012 -003"]);
        assert_eq!(ascii.strings[1].color, 0xffa0_a0a0);
        assert_eq!(ascii.strings[1].position, Float3::new(32.0, 16.0, 0.0));
        assert_eq!(ascii.color, 0xffff_ffff);
    }
}
