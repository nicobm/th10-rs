//! TH10 gameplay HUD subset (`Gui.cpp` reset/stage elements,
//! `GuiScoreDisplay.cpp`, `ItemManager.cpp::UpdatePowerDisplay`).
//!
//! The HUD owns the embedded `front.anm` VMs for the score/high-score
//! digits, life icons and power display. Reset starts the original script
//! ranges (10..19 high score, 20..29 score, 30..38 life, 47..50 power);
//! per-frame score updates run the rolling score interpolation and extend
//! logic, while stage-element updates tick embedded life/power VMs.

use crate::core::anm::{AnmManager, AnmVm, F_DRAW_ENABLED};
use crate::core::enemy::EnemyGlobals;
use crate::core::game_state::GameScoreState;
use crate::core::timer::Timer;
use crate::core::types::Float3;
use crate::out::drawlist::Recorder;

pub const HUD_HIGH_SCORE_SCRIPT_BASE: i32 = 10;
pub const HUD_SCORE_SCRIPT_BASE: i32 = 20;
pub const HUD_LIFE_SCRIPT_BASE: i32 = 30;
pub const HUD_POWER_SCRIPT_BASE: i32 = 47;
pub const HUD_SPELL_SCORE_SCRIPT_BASE: i32 = 58;
pub const HUD_SPELL_COUNT_SCRIPT_BASE: i32 = 66;
pub const HUD_SPELL_COUNTDOWN_SCRIPT_BASE: i32 = 80;
pub const HUD_SPELL_BONUS_DIGIT_SCRIPT_BASE: i32 = 0x27;
pub const HUD_SPELL_DIGIT_SPRITE_BASE: i32 = 30;
pub const HUD_SPELL_MISS_SPRITE: i32 = 41;
pub const HUD_SPELL_NOTICE_SCRIPT: i32 = 0x47;
pub const HUD_SPELL_MISS_NOTICE_SCRIPT: i32 = 0x48;
pub const HUD_DIGIT_SPRITE_BASE: i32 = 8;
pub const HUD_SCORE_DIGIT_BOUNDARY: i32 = 100_000_000;
pub const HUD_NORMAL_EXTEND_SCORES: [i32; 5] = [
    2_000_000,
    4_000_000,
    8_000_000,
    15_000_000,
    1_000_000_000,
];
pub const HUD_EXTRA_EXTEND_SCORES: [i32; 3] = [
    3_000_000,
    10_000_000,
    1_000_000_000,
];

pub struct Hud {
    pub front_anm: Option<usize>,
    pub high_score_vms: [AnmVm; 10],
    pub score_vms: [AnmVm; 10],
    pub life_vms: [AnmVm; 9],
    pub power_vms: [AnmVm; 4],
    pub spell_score_vms: [AnmVm; 8],
    pub spell_count_vms: [AnmVm; 5],
    pub spell_countdown_vms: [AnmVm; 2],
    pub spell_panel_visible: bool,
    pub spell_countdown_visible: bool,
    pub spell_notice_vm_id: u32,
    pub spell_notice_digit_ids: [u32; 8],
    pub displayed_score: i32,
    pub score_step: i32,
    pub high_score_displayed: i32,
    pub value_4c90: i32,
    pub value_4c94: i32,
    pub extend_index: i32,
    pub frame_timer: Timer,
    pub gui_flags: u32,
    pub spell_seconds: i32,
    pub previous_spell_seconds: i32,
    pub initialized: bool,
    pub pending_sounds: Vec<i32>,
}

impl Hud {
    pub fn new(front_anm: Option<usize>) -> Self {
        let mut frame_timer = Timer::new();
        frame_timer.set_current(0);
        Self {
            front_anm,
            high_score_vms: std::array::from_fn(|_| AnmVm::default()),
            score_vms: std::array::from_fn(|_| AnmVm::default()),
            life_vms: std::array::from_fn(|_| AnmVm::default()),
            power_vms: std::array::from_fn(|_| AnmVm::default()),
            spell_score_vms: std::array::from_fn(|_| AnmVm::default()),
            spell_count_vms: std::array::from_fn(|_| AnmVm::default()),
            spell_countdown_vms: std::array::from_fn(|_| AnmVm::default()),
            spell_panel_visible: false,
            spell_countdown_visible: false,
            spell_notice_vm_id: 0,
            spell_notice_digit_ids: [0; 8],
            displayed_score: 0,
            score_step: 0,
            high_score_displayed: 0,
            value_4c90: 0,
            value_4c94: 0,
            extend_index: 0,
            frame_timer,
            gui_flags: 0,
            spell_seconds: -1,
            previous_spell_seconds: -1,
            initialized: false,
            pending_sounds: Vec::new(),
        }
    }

    /// `GameResetGui` (0x413BC0) HUD portion: (re)start the embedded HUD
    /// scripts and mirror the current life/power state.
    pub fn reset(&mut self, anm: &mut AnmManager, game_state: &GameScoreState) {
        if !self.initialized {
            self.displayed_score = game_state.score;
            self.score_step = 0;
            self.high_score_displayed = game_state.unknown00;
            self.value_4c90 = 0;
            self.value_4c94 = 0;
            self.extend_index = 0;
            self.frame_timer.set_current(0);
            self.gui_flags = 0;
            self.spell_seconds = -1;
            self.previous_spell_seconds = -1;
            self.initialized = true;
        }
        if self.spell_notice_vm_id != 0 {
            anm.mark_for_deletion(self.spell_notice_vm_id);
            self.spell_notice_vm_id = 0;
        }
        for id in &mut self.spell_notice_digit_ids {
            if *id != 0 {
                anm.mark_for_deletion(*id);
                *id = 0;
            }
        }
        self.spell_panel_visible = false;
        self.spell_countdown_visible = false;
        if let Some(loaded) = self.front_anm {
            for (i, vm) in self.spell_countdown_vms.iter_mut().enumerate() {
                *vm = AnmVm::default();
                anm.load_script_ref(
                    vm,
                    loaded,
                    HUD_SPELL_COUNTDOWN_SCRIPT_BASE + i as i32,
                );
            }
            for i in 0..10 {
                self.high_score_vms[i] = AnmVm::default();
                anm.load_script_ref(
                    &mut self.high_score_vms[i],
                    loaded,
                    HUD_HIGH_SCORE_SCRIPT_BASE + i as i32,
                );
                self.score_vms[i] = AnmVm::default();
                anm.load_script_ref(
                    &mut self.score_vms[i],
                    loaded,
                    HUD_SCORE_SCRIPT_BASE + i as i32,
                );
            }
            for (i, vm) in self.life_vms.iter_mut().enumerate() {
                *vm = AnmVm::default();
                anm.load_script_ref(vm, loaded, HUD_LIFE_SCRIPT_BASE + i as i32);
            }
            for (i, vm) in self.power_vms.iter_mut().enumerate() {
                *vm = AnmVm::default();
                anm.load_script_ref(vm, loaded, HUD_POWER_SCRIPT_BASE + i as i32);
            }
        }
        self.set_lives_display_count(game_state.lives);
        let power = i32::from(game_state.power);
        self.update_power_display(
            anm,
            power / 20,
            ((power % 20) * 100) / 20,
        );
    }

    /// `GuiSetLivesDisplayCount` / `ResetLifeIcons`: show the first `count`
    /// life icon VMs and hide the remainder.
    pub fn set_lives_display_count(&mut self, count: i32) {
        for (index, vm) in self.life_vms.iter_mut().enumerate() {
            vm.set_flag(F_DRAW_ENABLED, (index as i32) < count);
        }
    }

    /// `ItemPowerDisplayOwnerView::UpdatePowerDisplay` (0x4054B0).
    pub fn update_power_display(
        &mut self,
        anm: &mut AnmManager,
        value: i32,
        percent: i32,
    ) {
        let _ = anm.set_sprite(
            &mut self.power_vms[0],
            value.wrapping_add(HUD_DIGIT_SPRITE_BASE),
        );
        let _ = anm.set_sprite(
            &mut self.power_vms[2],
            percent / 10 + HUD_DIGIT_SPRITE_BASE,
        );
        let _ = anm.set_sprite(
            &mut self.power_vms[3],
            percent % 10 + HUD_DIGIT_SPRITE_BASE,
        );
    }

    fn execute_vm(anm: &mut AnmManager, vm: &mut AnmVm) {
        if vm.anm_file.is_some() {
            anm.execute_standalone_vm(vm);
        }
    }

    /// `PlayerHudStartSpell.cpp` StartSpell HUD embedded VM setup.
    pub fn begin_spell(&mut self, anm: &mut AnmManager) {
        if let Some(loaded) = self.front_anm {
            for (i, vm) in self.spell_score_vms.iter_mut().enumerate() {
                *vm = AnmVm::default();
                anm.load_script_ref(
                    vm,
                    loaded,
                    HUD_SPELL_SCORE_SCRIPT_BASE + i as i32,
                );
            }
            for (i, vm) in self.spell_count_vms.iter_mut().enumerate() {
                *vm = AnmVm::default();
                anm.load_script_ref(
                    vm,
                    loaded,
                    HUD_SPELL_COUNT_SCRIPT_BASE + i as i32,
                );
            }
        }
        self.spell_panel_visible = true;
    }

    /// `EnemyEndSpell` panel VM interrupt/cleanup subset.
    pub fn end_spell(&mut self) {
        for vm in &mut self.spell_score_vms {
            if vm.anm_file.is_some() {
                vm.pending_interrupt = 1;
            }
        }
        for vm in &mut self.spell_count_vms {
            if vm.anm_file.is_some() {
                vm.pending_interrupt = 1;
            }
        }
        self.spell_panel_visible = false;
    }

    /// `GuiShowScoreNotice` case 0 (captured spell bonus) or miss notice
    /// script. Manager-owned VMs are placed on render layer 15.
    pub fn show_spell_notice(
        &mut self,
        anm: &mut AnmManager,
        value: Option<i32>,
    ) {
        if self.spell_notice_vm_id != 0 {
            anm.mark_for_deletion(self.spell_notice_vm_id);
            self.spell_notice_vm_id = 0;
        }
        for id in &mut self.spell_notice_digit_ids {
            if *id != 0 {
                anm.mark_for_deletion(*id);
                *id = 0;
            }
        }
        let Some(loaded) = self.front_anm else {
            return;
        };
        let Some(value) = value else {
            self.spell_notice_vm_id =
                anm.create_vm_variant0(loaded, HUD_SPELL_MISS_NOTICE_SCRIPT, 15);
            return;
        };
        self.spell_notice_vm_id =
            anm.create_vm_variant0(loaded, HUD_SPELL_NOTICE_SCRIPT, 15);
        let mut remaining = value;
        let mut divisor = 10_000_000i32;
        let mut visible = false;
        for (i, slot) in self.spell_notice_digit_ids.iter_mut().enumerate() {
            let id = anm.create_vm_variant0(
                loaded,
                HUD_SPELL_BONUS_DIGIT_SCRIPT_BASE + i as i32,
                15,
            );
            *slot = id;
            let digit = if divisor != 0 { remaining / divisor } else { 0 };
            let remainder = if divisor != 0 { remaining % divisor } else { 0 };
            if digit != 0 {
                visible = true;
            }
            if id != 0 {
                let _ = anm.set_vm_sprite_by_id(id, digit + HUD_DIGIT_SPRITE_BASE);
                anm.set_vm_flag_by_id(id, F_DRAW_ENABLED, visible);
            }
            remaining = remainder;
            divisor /= 10;
        }
    }

    /// `EnemyGameStateView::UpdateSpellPanel` (0x408D60) HUD slice: bonus
    /// timer decay, embedded score/count VMs, player-position panel visibility
    /// interrupts and statistics digit sprites. Managed effect/name VMs are a
    /// later text/panel slice.
    pub fn update_spell_panel(
        &mut self,
        anm: &mut AnmManager,
        player_position: Float3,
        globals: &mut EnemyGlobals,
        captures: i32,
        attempts: i32,
    ) {
        if globals.flags_378c & 1 == 0 {
            self.spell_panel_visible = false;
            return;
        }
        self.spell_panel_visible = true;
        if globals.spell_timer.current >= 300 && globals.flags_378c & 8 == 0 {
            let denominator = globals.spell_duration - 300;
            if denominator != 0 {
                let decay = (globals.initial_spell_bonus
                    - globals.initial_spell_bonus / 10)
                    / denominator;
                globals.current_spell_bonus =
                    globals.current_spell_bonus.wrapping_sub(decay);
                globals.current_spell_bonus -= globals.current_spell_bonus % 10;
            }
        }
        let bonus_visible = globals.flags_378c & 2 != 0;
        if bonus_visible {
            let mut value = globals.current_spell_bonus;
            let mut divisor = 10_000_000i32;
            for vm in &mut self.spell_score_vms {
                let digit = if divisor != 0 { value / divisor } else { 0 };
                value %= divisor.max(1);
                divisor /= 10;
                let _ = anm.set_sprite(vm, digit + HUD_SPELL_DIGIT_SPRITE_BASE);
                Self::execute_vm(anm, vm);
            }
        } else {
            let _ = anm.set_sprite(&mut self.spell_score_vms[2], HUD_SPELL_MISS_SPRITE);
            Self::execute_vm(anm, &mut self.spell_score_vms[2]);
        }
        let captures = captures.clamp(0, 99);
        let attempts = attempts.clamp(0, 99);
        let _ = anm.set_sprite(
            &mut self.spell_count_vms[0],
            captures / 10 + HUD_SPELL_DIGIT_SPRITE_BASE,
        );
        let _ = anm.set_sprite(
            &mut self.spell_count_vms[1],
            captures % 10 + HUD_SPELL_DIGIT_SPRITE_BASE,
        );
        let _ = anm.set_sprite(
            &mut self.spell_count_vms[3],
            attempts / 10 + HUD_SPELL_DIGIT_SPRITE_BASE,
        );
        let _ = anm.set_sprite(
            &mut self.spell_count_vms[4],
            attempts % 10 + HUD_SPELL_DIGIT_SPRITE_BASE,
        );
        for vm in &mut self.spell_count_vms {
            Self::execute_vm(anm, vm);
        }
        globals.spell_timer.tick();
        if globals.spell_timer.current >= 120 {
            if globals.flags_378c & 4 == 0 {
                if player_position.y < 96.0 {
                    for vm in &mut self.spell_score_vms {
                        vm.pending_interrupt = 3;
                    }
                    for vm in &mut self.spell_count_vms {
                        vm.pending_interrupt = 3;
                    }
                    globals.flags_378c |= 4;
                }
            } else if player_position.y > 128.0 {
                for vm in &mut self.spell_score_vms {
                    vm.pending_interrupt = 2;
                }
                for vm in &mut self.spell_count_vms {
                    vm.pending_interrupt = 2;
                }
                globals.flags_378c &= !4;
            }
        }
    }

    /// `GameUpdateGui` score-display portion (0x417040): rolling score
    /// interpolation, high-score tracking, digit sprite binding/execution and
    /// score-based extends.
    pub fn update_score(&mut self, anm: &mut AnmManager, game_state: &mut GameScoreState) {
        if game_state.score != self.displayed_score {
            let previous_score = self.displayed_score;
            let mut step = (game_state.score - self.displayed_score) / 32;
            if step >= 0x8d55e {
                step = 0x8d55e;
            } else if step == 0 {
                step = 1;
            }
            if self.score_step < step {
                self.score_step = step;
            }
            if self.score_step > game_state.score - self.displayed_score {
                self.score_step = game_state.score - self.displayed_score;
            }
            self.displayed_score = self.displayed_score.wrapping_add(self.score_step);
            if self.displayed_score >= game_state.score {
                self.score_step = 0;
            }
            if self.displayed_score >= HUD_SCORE_DIGIT_BOUNDARY
                && previous_score < HUD_SCORE_DIGIT_BOUNDARY
            {
                self.score_vms[9].pending_interrupt = 4;
            }
        }
        if game_state.unknown00 < self.displayed_score {
            game_state.unknown00 = self.displayed_score;
            self.value_4c94 = self.value_4c90;
            self.gui_flags |= 4;
        }
        if self.frame_timer.current >= 20 {
            if game_state.unknown00 >= HUD_SCORE_DIGIT_BOUNDARY
                && self.high_score_displayed < HUD_SCORE_DIGIT_BOUNDARY
            {
                self.high_score_vms[9].pending_interrupt = 4;
            }
            self.high_score_displayed = game_state.unknown00;
        }
        let mut high_score = game_state.unknown00;
        let mut score = self.displayed_score;
        for i in 1..10 {
            let high_sprite = if high_score != 0 {
                let digit = high_score % 10;
                high_score /= 10;
                digit + HUD_DIGIT_SPRITE_BASE
            } else {
                HUD_DIGIT_SPRITE_BASE
            };
            let _ = anm.set_sprite(&mut self.high_score_vms[i], high_sprite);
            let score_sprite = if score != 0 {
                let digit = score % 10;
                score /= 10;
                digit + HUD_DIGIT_SPRITE_BASE
            } else {
                HUD_DIGIT_SPRITE_BASE
            };
            let _ = anm.set_sprite(&mut self.score_vms[i], score_sprite);
            Self::execute_vm(anm, &mut self.high_score_vms[i]);
            Self::execute_vm(anm, &mut self.score_vms[i]);
        }
        let _ = anm.set_sprite(
            &mut self.high_score_vms[0],
            self.value_4c94 + HUD_DIGIT_SPRITE_BASE,
        );
        let _ = anm.set_sprite(
            &mut self.score_vms[0],
            self.value_4c90 + HUD_DIGIT_SPRITE_BASE,
        );
        Self::execute_vm(anm, &mut self.high_score_vms[0]);
        Self::execute_vm(anm, &mut self.score_vms[0]);

        if self.gui_flags & 0x20 == 0 {
            let thresholds: &[i32] = if game_state.difficulty != 4 {
                &HUD_NORMAL_EXTEND_SCORES
            } else {
                &HUD_EXTRA_EXTEND_SCORES
            };
            let index = self.extend_index.max(0) as usize;
            if let Some(&threshold) = thresholds.get(index)
                && self.displayed_score >= threshold
            {
                let extended = game_state.add_lives(1);
                if extended {
                    self.pending_sounds.push(0x2c);
                }
                self.extend_index = self.extend_index.wrapping_add(1);
                self.set_lives_display_count(game_state.lives);
            }
        }
    }

    /// `GuiView::UpdateStageElements` HUD portion (0x413E18): execute the
    /// embedded life/power VMs, mirror lives and advance the shared frame
    /// timer. (Boss gauge, spell countdown and counter VMs are later slices.)
    pub fn update_stage_elements(
        &mut self,
        anm: &mut AnmManager,
        game_state: &GameScoreState,
        globals: &EnemyGlobals,
        boss_present: bool,
    ) {
        self.set_lives_display_count(game_state.lives);
        for vm in &mut self.life_vms {
            Self::execute_vm(anm, vm);
        }
        for vm in &mut self.power_vms {
            Self::execute_vm(anm, vm);
        }
        for vm in &mut self.spell_countdown_vms {
            Self::execute_vm(anm, vm);
        }
        self.spell_seconds = globals.spell_seconds;
        self.spell_countdown_visible = boss_present && self.spell_seconds >= 0;
        if self.spell_countdown_visible {
            if self.spell_seconds < self.previous_spell_seconds {
                if self.spell_seconds <= 5 {
                    for vm in &mut self.spell_countdown_vms {
                        vm.pending_interrupt = 9;
                    }
                    self.pending_sounds.push(0x24);
                } else if self.spell_seconds <= 10 {
                    for vm in &mut self.spell_countdown_vms {
                        vm.pending_interrupt = 8;
                    }
                    self.pending_sounds.push(0x1b);
                }
            } else if self.spell_seconds > self.previous_spell_seconds {
                for vm in &mut self.spell_countdown_vms {
                    vm.pending_interrupt = 7;
                }
            }
            if self.spell_seconds != self.previous_spell_seconds {
                let _ = anm.set_sprite(
                    &mut self.spell_countdown_vms[0],
                    self.spell_seconds / 10 + HUD_DIGIT_SPRITE_BASE,
                );
                let _ = anm.set_sprite(
                    &mut self.spell_countdown_vms[1],
                    self.spell_seconds % 10 + HUD_DIGIT_SPRITE_BASE,
                );
            }
            self.previous_spell_seconds = self.spell_seconds;
        }
        self.frame_timer.tick();
    }

    /// `GuiView::DrawStageElements` HUD VM drawing portion (0x415800).
    pub fn draw(&mut self, anm: &mut AnmManager, rec: &mut Recorder) {
        if self.spell_panel_visible {
            for vm in &mut self.spell_score_vms {
                anm.draw_external_vm(vm, rec);
            }
            for vm in &mut self.spell_count_vms {
                anm.draw_external_vm(vm, rec);
            }
        }
        for i in 0..10 {
            anm.draw_external_vm(&mut self.high_score_vms[i], rec);
            anm.draw_external_vm(&mut self.score_vms[i], rec);
        }
        for vm in &mut self.life_vms {
            anm.draw_external_vm(vm, rec);
        }
        for vm in &mut self.power_vms {
            anm.draw_external_vm(vm, rec);
        }
        if self.spell_countdown_visible {
            for vm in &mut self.spell_countdown_vms {
                anm.draw_external_vm(vm, rec);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_rolls_up_and_triggers_extends() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None);
        let mut state = GameScoreState::default();
        state.difficulty = 1;
        state.lives = 2;
        hud.reset(&mut anm, &state);
        state.score = 2_000_000;
        // First tick jumps by score/32 = 62500.
        hud.update_score(&mut anm, &mut state);
        assert_eq!(hud.displayed_score, 62_500);
        assert_eq!(state.unknown00, 62_500);
        assert_ne!(hud.gui_flags & 4, 0);
        // Converge to the target score and grant an extend at 2,000,000.
        for _ in 0..400 {
            hud.update_score(&mut anm, &mut state);
        }
        assert_eq!(hud.displayed_score, 2_000_000);
        assert_eq!(state.lives, 3);
        assert_eq!(hud.extend_index, 1);
        assert_eq!(hud.score_step, 0);
    }

    #[test]
    fn score_step_clamps_and_high_score_boundary_uses_pending_interrupt() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None);
        let mut state = GameScoreState::default();
        hud.reset(&mut anm, &state);
        state.score = 0x8d55e * 32 + 1;
        hud.update_score(&mut anm, &mut state);
        assert_eq!(hud.displayed_score, 0x8d55e);
        // Jump across 100,000,000 marks the tenth digit VM with interrupt 4.
        state.score = 100_000_000;
        hud.displayed_score = 99_999_000;
        hud.update_score(&mut anm, &mut state);
        assert_eq!(hud.score_vms[9].pending_interrupt, 4);
        assert_eq!(hud.high_score_displayed, 0);
    }

    #[test]
    fn lives_visibility_and_power_display_flags() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None);
        let mut state = GameScoreState::default();
        state.lives = 3;
        hud.reset(&mut anm, &state);
        for (i, vm) in hud.life_vms.iter().enumerate() {
            assert_eq!(vm.flags & F_DRAW_ENABLED != 0, i < 3);
        }
        hud.set_lives_display_count(0);
        assert!(hud.life_vms.iter().all(|vm| vm.flags & F_DRAW_ENABLED == 0));
        hud.set_lives_display_count(12);
        assert!(hud.life_vms.iter().all(|vm| vm.flags & F_DRAW_ENABLED != 0));
        // Sprites remain unbound without front.anm, but explicit values update.
        hud.update_power_display(&mut anm, 4, 25);
        assert_eq!(hud.power_vms[0].active_sprite_index, -1);
    }
    #[test]
    fn spell_bonus_decays_after_300_frames_and_respects_flag8() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None);
        let mut globals = EnemyGlobals {
            flags_378c: 3,
            spell_duration: 600,
            initial_spell_bonus: 10005,
            current_spell_bonus: 10005,
            ..EnemyGlobals::default()
        };
        globals.spell_timer.set_current(300);
        hud.update_spell_panel(
            &mut anm,
            Float3::new(0.0, 200.0, 0.0),
            &mut globals,
            3,
            7,
        );
        // decay = (10005 - 1000) / 300 = 30; then align to multiple of 10.
        assert_eq!(globals.current_spell_bonus, 9970);
        assert_eq!(globals.spell_timer.current, 301);
        assert!(hud.spell_panel_visible);

        // Flag 8 skips bonus decay.
        globals.flags_378c = 0b1011;
        globals.spell_timer.set_current(400);
        let before = globals.current_spell_bonus;
        hud.update_spell_panel(
            &mut anm,
            Float3::new(0.0, 200.0, 0.0),
            &mut globals,
            3,
            7,
        );
        assert_eq!(globals.current_spell_bonus, before);
        // Inactive spell hides the panel and does not tick.
        globals.flags_378c &= !1;
        globals.spell_timer.set_current(10);
        hud.update_spell_panel(
            &mut anm,
            Float3::new(0.0, 200.0, 0.0),
            &mut globals,
            3,
            7,
        );
        assert!(!hud.spell_panel_visible);
        assert_eq!(globals.spell_timer.current, 10);
    }

    #[test]
    fn spell_panel_hide_show_interrupts_follow_player_y() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None);
        let mut globals = EnemyGlobals {
            flags_378c: 3,
            spell_timer: Timer::new(),
            ..EnemyGlobals::default()
        };
        globals.spell_timer.set_current(119);
        // Ticks to 120 in the same update, then hides when player y < 96.
        hud.update_spell_panel(
            &mut anm,
            Float3::new(0.0, 90.0, 0.0),
            &mut globals,
            0,
            0,
        );
        assert_ne!(globals.flags_378c & 4, 0);
        // Showing again requires player y > 128.
        globals.flags_378c |= 4;
        globals.spell_timer.set_current(200);
        hud.update_spell_panel(
            &mut anm,
            Float3::new(0.0, 100.0, 0.0),
            &mut globals,
            0,
            0,
        );
        assert_ne!(globals.flags_378c & 4, 0);
        hud.update_spell_panel(
            &mut anm,
            Float3::new(0.0, 140.0, 0.0),
            &mut globals,
            0,
            0,
        );
        assert_eq!(globals.flags_378c & 4, 0);
    }

    #[test]
    fn spell_countdown_visibility_and_interrupt_thresholds() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None);
        let state = GameScoreState::default();
        let mut globals = EnemyGlobals {
            spell_seconds: 12,
            ..EnemyGlobals::default()
        };
        hud.update_stage_elements(&mut anm, &state, &globals, true);
        assert!(hud.spell_countdown_visible);
        assert_eq!(hud.previous_spell_seconds, 12);
        assert_eq!(hud.spell_countdown_vms[0].pending_interrupt, 7);
        globals.spell_seconds = 10;
        hud.update_stage_elements(&mut anm, &state, &globals, true);
        assert_eq!(hud.spell_countdown_vms[0].pending_interrupt, 8);
        globals.spell_seconds = 5;
        hud.update_stage_elements(&mut anm, &state, &globals, true);
        assert_eq!(hud.spell_countdown_vms[1].pending_interrupt, 9);
        // No boss hides the countdown without updating previous.
        hud.update_stage_elements(&mut anm, &state, &globals, false);
        assert!(!hud.spell_countdown_visible);
    }

}
