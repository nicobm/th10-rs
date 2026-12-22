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
use crate::core::types::{Color, Float3};
use crate::out::drawlist::{Blend, Rect, Recorder};

pub const HUD_HIGH_SCORE_SCRIPT_BASE: i32 = 10;
pub const HUD_SCORE_SCRIPT_BASE: i32 = 20;
pub const HUD_LIFE_SCRIPT_BASE: i32 = 30;
pub const HUD_POWER_SCRIPT_BASE: i32 = 47;
pub const HUD_FAITH_COUNTER_SCRIPT_BASE: i32 = 51;
pub const HUD_BOSS_GAUGE_SEGMENT_SCRIPT_BASE: i32 = 0x5b;
pub const HUD_BOSS_GAUGE_SCRIPT_BASE: i32 = 0x85;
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
    pub ascii_anm: Option<usize>,
    pub text_anm: Option<usize>,
    pub stage_ui_anm: Option<usize>,
    pub reset_vm_ids: Vec<u32>,
    pub stage: i32,
    pub message_state: i32,
    pub high_score_vms: [AnmVm; 10],
    pub score_vms: [AnmVm; 10],
    pub life_vms: [AnmVm; 9],
    pub power_vms: [AnmVm; 4],
    pub faith_vms: [AnmVm; 7],
    pub spell_score_vms: [AnmVm; 8],
    pub spell_count_vms: [AnmVm; 5],
    pub spell_countdown_vms: [AnmVm; 2],
    pub spell_panel_visible: bool,
    pub spell_countdown_visible: bool,
    pub spell_notice_vm_id: u32,
    /// `GuiView::specialVmId9E18` (power-overflow/high-score/extend notices).
    pub special_vm_id_9e18: u32,
    pub spell_notice_digit_ids: [u32; 8],
    pub spell_panel_vm_ids: [u32; 3],
    pub spell_managed_vm_id: u32,
    pub spell_effect_vm_id: u32,
    pub spell_stage_animation_ids: Vec<u32>,
    pub spell_stage_vms: [AnmVm; 2],
    pub spell_effect_position: Float3,
    pub boss_position_vm: AnmVm,
    pub boss_gauge_vm_id: u32,
    pub boss_gauge_segment_vm_ids: [u32; 10],
    pub boss_gauge_segment_count: i32,
    pub boss_gauge_displayed: f32,
    pub boss_gauge_target: f32,
    pub boss_life: i32,
    pub boss_gauge_values: [(f32, u32); 4],
    pub boss_marker_visible: bool,
    pub displayed_score: i32,
    pub score_step: i32,
    pub high_score_displayed: i32,
    pub value_4c90: i32,
    pub value_4c94: i32,
    pub extend_index: i32,
    pub frame_timer: Timer,
    pub gui_flags: u32,
    pub game_flags: u32,
    pub spell_seconds: i32,
    pub previous_spell_seconds: i32,
    pub faith_bar_value: i32,
    pub initialized: bool,
    pub pending_sounds: Vec<i32>,
}

impl Hud {
    pub fn new(front_anm: Option<usize>, ascii_anm: Option<usize>) -> Self {
        let mut frame_timer = Timer::new();
        frame_timer.set_current(0);
        Self {
            front_anm,
            ascii_anm,
            text_anm: None,
            stage_ui_anm: None,
            reset_vm_ids: Vec::new(),
            stage: 1,
            message_state: 0,
            high_score_vms: std::array::from_fn(|_| AnmVm::default()),
            score_vms: std::array::from_fn(|_| AnmVm::default()),
            life_vms: std::array::from_fn(|_| AnmVm::default()),
            power_vms: std::array::from_fn(|_| AnmVm::default()),
            faith_vms: std::array::from_fn(|_| AnmVm::default()),
            spell_score_vms: std::array::from_fn(|_| AnmVm::default()),
            spell_count_vms: std::array::from_fn(|_| AnmVm::default()),
            spell_countdown_vms: std::array::from_fn(|_| AnmVm::default()),
            spell_panel_visible: false,
            spell_countdown_visible: false,
            spell_notice_vm_id: 0,
            special_vm_id_9e18: 0,
            spell_notice_digit_ids: [0; 8],
            spell_panel_vm_ids: [0; 3],
            spell_managed_vm_id: 0,
            spell_effect_vm_id: 0,
            spell_stage_animation_ids: Vec::new(),
            spell_stage_vms: std::array::from_fn(|_| AnmVm::default()),
            spell_effect_position: Float3::ZERO,
            boss_position_vm: AnmVm::default(),
            boss_gauge_vm_id: 0,
            boss_gauge_segment_vm_ids: [0; 10],
            boss_gauge_segment_count: 0,
            boss_gauge_displayed: 0.0,
            boss_gauge_target: 0.0,
            boss_life: 0,
            boss_gauge_values: [(0.0, 0); 4],
            boss_marker_visible: false,
            displayed_score: 0,
            score_step: 0,
            high_score_displayed: 0,
            value_4c90: 0,
            value_4c94: 0,
            extend_index: 0,
            frame_timer,
            gui_flags: 0,
            game_flags: 0,
            spell_seconds: -1,
            previous_spell_seconds: -1,
            faith_bar_value: 0,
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
            self.game_flags = 0;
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
        for id in &mut self.spell_panel_vm_ids {
            if *id != 0 {
                anm.mark_for_deletion(*id);
                *id = 0;
            }
        }
        if self.spell_managed_vm_id != 0 {
            anm.mark_for_deletion(self.spell_managed_vm_id);
            self.spell_managed_vm_id = 0;
        }
        if self.spell_effect_vm_id != 0 {
            anm.mark_for_deletion(self.spell_effect_vm_id);
            self.spell_effect_vm_id = 0;
        }
        for id in &mut self.spell_stage_animation_ids {
            if *id != 0 {
                anm.mark_for_deletion(*id);
                *id = 0;
            }
        }
        self.spell_stage_animation_ids.clear();
        for vm in &mut self.spell_stage_vms {
            *vm = AnmVm::default();
        }
        self.spell_effect_position = Float3::ZERO;
        for id in &mut self.reset_vm_ids {
            if *id != 0 {
                anm.mark_for_deletion(*id);
                *id = 0;
            }
        }
        self.reset_vm_ids.clear();
        self.spell_panel_visible = false;
        self.spell_countdown_visible = false;
        if self.boss_gauge_vm_id != 0 {
            anm.mark_for_deletion(self.boss_gauge_vm_id);
            self.boss_gauge_vm_id = 0;
        }
        for id in &mut self.boss_gauge_segment_vm_ids {
            if *id != 0 {
                anm.mark_for_deletion(*id);
                *id = 0;
            }
        }
        self.boss_gauge_segment_count = 0;
        self.boss_gauge_displayed = 0.0;
        self.boss_gauge_target = 0.0;
        self.boss_life = 0;
        self.boss_gauge_values = [(0.0, 0); 4];
        self.boss_marker_visible = false;
        self.boss_position_vm = AnmVm::default();
        if let Some(loaded) = self.ascii_anm {
            anm.load_script_ref(&mut self.boss_position_vm, loaded, 0);
        }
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
            for script in [0, 1] {
                let id = anm.create_vm_variant0(loaded, script, 15);
                if id != 0 {
                    self.reset_vm_ids.push(id);
                }
            }
            let starting_stage = self.stage;
            for base in [0x66, 0x6b] {
                let id = anm.create_vm_variant0(loaded, base + starting_stage, 15);
                if id != 0 {
                    anm.set_pending_interrupt(id, 3);
                    self.reset_vm_ids.push(id);
                }
            }
            for (i, vm) in self.power_vms.iter_mut().enumerate() {
                *vm = AnmVm::default();
                anm.load_script_ref(vm, loaded, HUD_POWER_SCRIPT_BASE + i as i32);
            }
            for (i, vm) in self.faith_vms.iter_mut().enumerate() {
                *vm = AnmVm::default();
                anm.load_script_ref(
                    vm,
                    loaded,
                    HUD_FAITH_COUNTER_SCRIPT_BASE + i as i32,
                );
            }
        }
        if let Some(loaded) = self.stage_ui_anm {
            for script in [0, 1] {
                let id = anm.create_vm_variant0(loaded, script, 15);
                if id != 0 {
                    self.reset_vm_ids.push(id);
                }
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

    /// Marks every manager-owned HUD VM for deletion before a game session is
    /// replaced (stage transitions create a fresh HUD owner in this port).
    pub fn cleanup(&mut self, anm: &mut AnmManager) {
        let mut ids = Vec::new();
        ids.push(self.spell_notice_vm_id);
        ids.extend(self.spell_notice_digit_ids);
        ids.extend(self.spell_panel_vm_ids);
        ids.push(self.spell_managed_vm_id);
        ids.push(self.spell_effect_vm_id);
        ids.extend(self.spell_stage_animation_ids.iter().copied());
        ids.extend(self.reset_vm_ids.iter().copied());
        ids.push(self.boss_gauge_vm_id);
        ids.extend(self.boss_gauge_segment_vm_ids);
        ids.push(self.special_vm_id_9e18);
        for id in ids {
            if id != 0 {
                anm.mark_for_deletion(id);
            }
        }
        self.spell_notice_vm_id = 0;
        self.spell_notice_digit_ids = [0; 8];
        self.spell_panel_vm_ids = [0; 3];
        self.spell_managed_vm_id = 0;
        self.spell_effect_vm_id = 0;
        self.spell_stage_animation_ids.clear();
        self.reset_vm_ids.clear();
        self.boss_gauge_vm_id = 0;
        self.boss_gauge_segment_vm_ids = [0; 10];
        self.special_vm_id_9e18 = 0;
    }

    fn execute_vm(anm: &mut AnmManager, vm: &mut AnmVm) {
        if vm.anm_file.is_some() {
            anm.execute_standalone_vm(vm);
        }
    }

    /// `PlayerHudStartSpell.cpp` StartSpell panel setup (embedded score/count
    /// VMs plus ascii panel frames, bullet panel/effect VMs and stage VMs;
    /// spell-name text rendering is still pending the text renderer).
    #[allow(clippy::too_many_arguments)]
    pub fn begin_spell(
        &mut self,
        anm: &mut AnmManager,
        stage_animation_anm: Option<usize>,
        primary_anm: Option<usize>,
        boss_position: Float3,
        duration: i32,
        spell_index: i32,
        chapter: i32,
        spell_name: &str,
    ) {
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
        for vm_id in &mut self.spell_panel_vm_ids {
            if *vm_id != 0 {
                anm.mark_for_deletion(*vm_id);
                *vm_id = 0;
            }
        }
        if self.spell_managed_vm_id != 0 {
            anm.mark_for_deletion(self.spell_managed_vm_id);
            self.spell_managed_vm_id = 0;
        }
        if self.spell_effect_vm_id != 0 {
            anm.mark_for_deletion(self.spell_effect_vm_id);
            self.spell_effect_vm_id = 0;
        }
        for id in &mut self.spell_stage_animation_ids {
            if *id != 0 {
                anm.mark_for_deletion(*id);
                *id = 0;
            }
        }
        self.spell_stage_animation_ids.clear();
        if let Some(loaded) = self.ascii_anm {
            self.spell_panel_vm_ids[0] = anm.create_vm_variant0(loaded, 1, 15);
        }
        if let Some(loaded) = self.text_anm {
            self.spell_panel_vm_ids[1] = anm.create_vm_variant0(loaded, 0x48, 15);
            if self.spell_panel_vm_ids[1] != 0 {
                anm.draw_text_right_vm(self.spell_panel_vm_ids[1], 0x00ff_ffff, spell_name);
            }
        }
        if let Some(loaded) = self.ascii_anm {
            self.spell_panel_vm_ids[2] = anm.create_vm_variant0(loaded, 2, 15);
        }
        if let Some(loaded) = primary_anm {
            self.spell_managed_vm_id = anm.create_vm_variant0(loaded, 417, 15);
            if self.spell_managed_vm_id != 0 {
                anm.set_vm_world_position(self.spell_managed_vm_id, boss_position);
                let child = anm.find_child_vm_id(self.spell_managed_vm_id, 415);
                if child != 0
                    && let Some(slot) = anm.find_vm_slot(child)
                {
                    anm.vms[slot].vm.int_var[2] = duration;
                }
                let child = anm.find_child_vm_id(self.spell_managed_vm_id, 416);
                if child != 0
                    && let Some(slot) = anm.find_vm_slot(child)
                {
                    anm.vms[slot].vm.int_var[2] = duration;
                }
            }
            self.spell_effect_vm_id = anm.create_vm_variant0(loaded, 427, 15);
        }
        self.spell_effect_position = boss_position;
        for vm in &mut self.spell_stage_vms {
            *vm = AnmVm::default();
        }
        if let Some(loaded) = stage_animation_anm {
            let (first, second, extra) = match self.stage {
                1 => {
                    if spell_index >= 2 {
                        (12, 11, Some(14))
                    } else {
                        (12, 11, Some(15))
                    }
                }
                2 => (14, 15, Some(17)),
                3 => (18, 19, Some(21)),
                4 => (19, 20, Some(22)),
                5 => (12, 13, Some(15)),
                6 => (33, 34, Some(36)),
                7 => {
                    if chapter < 24 {
                        (38, 0, Some(40))
                    } else {
                        (27, 28, Some(30))
                    }
                }
                _ => (12, 11, None),
            };
            anm.load_script_ref(&mut self.spell_stage_vms[0], loaded, first);
            if second != 0 {
                anm.load_script_ref(&mut self.spell_stage_vms[1], loaded, second);
            }
            if let Some(extra) = extra {
                let id = anm.create_vm_variant0(loaded, extra, 15);
                if id != 0 {
                    self.spell_stage_animation_ids.push(id);
                }
            }
        }
        self.spell_panel_visible = true;
    }

    /// `EnemyEndSpell` panel VM interrupt/delete subset.
    pub fn end_spell(&mut self, anm: &mut AnmManager) {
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
        for id in self.spell_panel_vm_ids {
            if id != 0 {
                anm.set_pending_interrupt(id, 1);
            }
        }
        if self.spell_managed_vm_id != 0 {
            anm.mark_for_deletion(self.spell_managed_vm_id);
            self.spell_managed_vm_id = 0;
        }
        self.spell_panel_visible = false;
    }

    /// `ItemPowerDisplayOwnerView::AddPower` / `GameScoreStateView::AddLives`
    /// notice side effect through `GuiView::specialVmId9E18`: replace the
    /// previous VM with a layer-15 script, or clear when no front ANM exists.
    pub fn show_special_notice(&mut self, anm: &mut AnmManager, script: i32) {
        if self.special_vm_id_9e18 != 0 {
            anm.mark_for_deletion(self.special_vm_id_9e18);
            self.special_vm_id_9e18 = 0;
        }
        if let Some(loaded) = self.front_anm {
            self.special_vm_id_9e18 = anm.create_vm_variant0(loaded, script, 15);
        }
    }

    /// `GUI_MSG_COMPLETE_STAGE` normal stage branch: replace
    /// `specialVmId9E14` with the front.anm script 0x4c stage-clear caption
    /// on layer 15.
    pub fn show_stage_clear_caption(&mut self, anm: &mut AnmManager) {
        if self.spell_notice_vm_id != 0 {
            anm.mark_for_deletion(self.spell_notice_vm_id);
            self.spell_notice_vm_id = 0;
        }
        if let Some(loaded) = self.front_anm {
            self.spell_notice_vm_id = anm.create_vm_variant0(loaded, 0x4c, 15);
        }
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
    #[allow(clippy::too_many_arguments)]
    pub fn update_spell_panel(
        &mut self,
        anm: &mut AnmManager,
        player_position: Float3,
        boss_position: Option<Float3>,
        globals: &mut EnemyGlobals,
        captures: i32,
        attempts: i32,
    ) {
        if globals.flags_378c & 1 == 0 {
            self.spell_panel_visible = false;
            return;
        }
        self.spell_panel_visible = true;
        for vm in &mut self.spell_stage_vms {
            if vm.anm_file.is_some() {
                Self::execute_vm(anm, vm);
            }
        }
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
                    for id in self.spell_panel_vm_ids {
                        if id != 0 {
                            anm.set_pending_interrupt(id, 3);
                        }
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
                for id in self.spell_panel_vm_ids {
                    if id != 0 {
                        anm.set_pending_interrupt(id, 2);
                    }
                }
                globals.flags_378c &= !4;
            }
        }
        if let Some(target) = boss_position
            && self.spell_managed_vm_id != 0
        {
            self.spell_effect_position.x +=
                (target.x - self.spell_effect_position.x) * 0.05;
            self.spell_effect_position.y +=
                (target.y - self.spell_effect_position.y) * 0.05;
            self.spell_effect_position.z +=
                (target.z - self.spell_effect_position.z) * 0.05;
            anm.set_vm_world_position(self.spell_managed_vm_id, self.spell_effect_position);
        }
    }

    /// Boss gauge/marker portion of `GuiView::UpdateStageElements`
    /// (0x414ACF..0x415764). `boss` is (position, life, reference,
    /// lifeToNextCallback, flags).
    pub fn update_boss_gauge(
        &mut self,
        anm: &mut AnmManager,
        player_position: Float3,
        globals: &EnemyGlobals,
        boss: Option<(Float3, i32, i32, i32, u32)>,
        message_active: bool,
    ) {
        self.boss_gauge_segment_count = globals.boss_gauge_segment_count;
        if let Some((boss_position, life, reference, life_to_next, flags)) = boss {
            if !message_active {
                self.boss_gauge_values = std::array::from_fn(|index| {
                    let (value, color) = globals.gauge_markers[index];
                    (value, color as u32)
                });
                self.boss_life = life;
                self.boss_gauge_target = if reference != 0 {
                    life as f32 / reference as f32
                } else {
                    0.0
                };
                if self.boss_gauge_displayed < self.boss_gauge_target {
                    self.boss_gauge_displayed += 0.025;
                }
                if self.boss_gauge_displayed > self.boss_gauge_target {
                    self.boss_gauge_displayed = self.boss_gauge_target;
                }
                if self.gui_flags & 8 != 0 {
                    if player_position.y >= 80.0 || player_position.x > 0.0 {
                        for &id in self
                            .boss_gauge_segment_vm_ids
                            .iter()
                            .take(self.boss_gauge_segment_count.clamp(0, 10) as usize)
                        {
                            if id != 0 {
                                anm.set_pending_interrupt(id, 2);
                            }
                        }
                        if self.boss_gauge_vm_id != 0 {
                            anm.set_pending_interrupt(self.boss_gauge_vm_id, 2);
                        }
                        self.gui_flags &= !8;
                    }
                } else if player_position.y <= 64.0 && player_position.x < -64.0 {
                    for &id in self
                        .boss_gauge_segment_vm_ids
                        .iter()
                        .take(self.boss_gauge_segment_count.clamp(0, 10) as usize)
                    {
                        if id != 0 {
                            anm.set_pending_interrupt(id, 3);
                        }
                    }
                    if self.boss_gauge_vm_id != 0 {
                        anm.set_pending_interrupt(self.boss_gauge_vm_id, 3);
                    }
                    self.gui_flags |= 8;
                }
                if self.boss_gauge_vm_id == 0
                    && let Some(loaded) = self.front_anm
                {
                    let script = match self.stage {
                        1 => {
                            if self.message_state >= 0x18 {
                                0x86
                            } else {
                                0x85
                            }
                        }
                        2 => 0x87,
                        3 => 0x88,
                        4 => {
                            if self.message_state >= 0x18 {
                                0x8a
                            } else {
                                0x89
                            }
                        }
                        5 => 0x8b,
                        6 => 0x8c,
                        7 => {
                            if self.message_state >= 0x18 {
                                0x8d
                            } else {
                                0x8c
                            }
                        }
                        _ => 0x85,
                    };
                    let skip = matches!(self.stage, 2 | 3) && self.message_state < 0x18;
                    if !skip {
                        self.boss_gauge_vm_id = anm.create_vm_variant0(loaded, script, 15);
                    }
                }
                for segment in 0..10usize {
                    if segment < self.boss_gauge_segment_count.clamp(0, 10) as usize {
                        if self.boss_gauge_segment_vm_ids[segment] == 0
                            && let Some(loaded) = self.front_anm
                        {
                            self.boss_gauge_segment_vm_ids[segment] = anm.create_vm_variant0(
                                loaded,
                                HUD_BOSS_GAUGE_SEGMENT_SCRIPT_BASE + segment as i32,
                                15,
                            );
                        }
                    } else if self.boss_gauge_segment_vm_ids[segment] != 0 {
                        anm.set_pending_interrupt(self.boss_gauge_segment_vm_ids[segment], 1);
                        self.boss_gauge_segment_vm_ids[segment] = 0;
                    }
                }
            } else {
                // Gui.cpp gauge phase else branch: during an active dialogue
                // the gauge VM is interrupted and the displayed values clear.
                if self.boss_gauge_vm_id != 0 {
                    anm.set_pending_interrupt(self.boss_gauge_vm_id, 1);
                    self.boss_gauge_vm_id = 0;
                }
                self.boss_gauge_displayed = 0.0;
                for entry in &mut self.boss_gauge_values {
                    entry.0 = 0.0;
                }
            }

            // Boss marker phase runs independently of the dialogue gate.
            if flags & 0x11 == 0 {
                if globals.flags_378c & 1 != 0 {
                    let phase = (self.gui_flags >> 1) & 3;
                    match phase {
                        0 if life_to_next < 2000 => {
                            self.boss_position_vm.pending_interrupt = 7;
                            self.gui_flags = (self.gui_flags & !4) | 2;
                        }
                        1 if life_to_next < 1000 => {
                            self.boss_position_vm.pending_interrupt = 8;
                            self.gui_flags = (self.gui_flags & !2) | 4;
                        }
                        2 if life_to_next < 400 => {
                            self.boss_position_vm.pending_interrupt = 9;
                            self.gui_flags |= 6;
                        }
                        3 if life_to_next > 400 => {
                            self.boss_position_vm.pending_interrupt = 10;
                            self.gui_flags &= !6;
                        }
                        _ => {}
                    }
                } else {
                    let phase = (self.gui_flags >> 1) & 3;
                    match phase {
                        0 if life_to_next < 700 => {
                            self.boss_position_vm.pending_interrupt = 7;
                            self.gui_flags = (self.gui_flags & !4) | 2;
                        }
                        1 if life_to_next < 400 => {
                            self.boss_position_vm.pending_interrupt = 8;
                            self.gui_flags = (self.gui_flags & !2) | 4;
                        }
                        2 if life_to_next < 200 => {
                            self.boss_position_vm.pending_interrupt = 9;
                            self.gui_flags |= 6;
                        }
                        3 if life_to_next > 200 => {
                            self.boss_position_vm.pending_interrupt = 10;
                            self.gui_flags &= !6;
                        }
                        _ => {}
                    }
                }
                Self::execute_vm(anm, &mut self.boss_position_vm);
                self.boss_position_vm.position_offset.x = boss_position.x + 224.0;
                self.boss_position_vm.position_offset.y = 480.0;
                let distance = (boss_position.x - player_position.x).abs();
                self.boss_position_vm.primary_color.a = if distance >= 64.0 {
                    0xff
                } else {
                    (64 - (distance * -2.984_375) as i32) as u8
                };
                if boss_position.x < -192.0 || boss_position.x > 192.0 {
                    self.boss_position_vm.primary_color.a = 0;
                }
                self.boss_marker_visible = true;
            } else {
                self.boss_marker_visible = false;
            }
        } else {
            if self.boss_gauge_vm_id != 0 {
                anm.set_pending_interrupt(self.boss_gauge_vm_id, 1);
                self.boss_gauge_vm_id = 0;
            }
            self.boss_gauge_displayed = 0.0;
            for entry in &mut self.boss_gauge_values {
                entry.0 = 0.0;
            }
            self.boss_marker_visible = false;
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
            self.game_flags |= 4;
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
                    self.show_special_notice(anm, 0x4b);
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
        message_active: bool,
        player_position: Float3,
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
        // `displayVms5` faith counter alt-state and five-digit sprites.
        if self.gui_flags & 1 == 0 {
            if player_position.y > 416.0 && player_position.x < -128.0 {
                for vm in &mut self.faith_vms {
                    vm.pending_interrupt = 3;
                }
                self.gui_flags |= 1;
            }
        } else if player_position.y < 400.0 || player_position.x > -112.0 {
            for vm in &mut self.faith_vms {
                vm.pending_interrupt = 2;
            }
            self.gui_flags &= !1;
        }
        self.faith_bar_value = game_state.timer.current;
        let mut value = game_state.faith;
        let mut divisor = 10000i32;
        Self::execute_vm(anm, &mut self.faith_vms[0]);
        for vm in self.faith_vms.iter_mut().take(6).skip(1) {
            let digit = if divisor != 0 { value / divisor } else { 0 };
            value %= divisor.max(1);
            divisor /= 10;
            let _ = anm.set_sprite(vm, digit + 0x1e);
            Self::execute_vm(anm, vm);
        }
        Self::execute_vm(anm, &mut self.faith_vms[6]);
        self.spell_seconds = globals.spell_seconds;
        self.spell_countdown_visible =
            boss_present && !message_active && self.spell_seconds >= 0;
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

    /// `AnmPairOwnerDrawCallback` (draw priority 14): the two embedded
    /// stage VMs paint the 384x448 spell-card background over the stage
    /// backdrop but behind enemies, the player, bullets and the HUD. They
    /// must not be drawn by the late [`Self::draw`] pass.
    pub fn draw_spell_background(&mut self, anm: &mut AnmManager, rec: &mut Recorder) {
        if !self.spell_panel_visible {
            return;
        }
        for vm in &mut self.spell_stage_vms {
            if vm.anm_file.is_some() {
                anm.draw_external_vm(vm, rec);
            }
        }
    }

    /// `EnemySpellPanelDrawCallback` -> `DrawPanelVms` (draw priority 37):
    /// spell bonus score digits and capture/attempt counter digits.
    pub fn draw_spell_panel(&mut self, anm: &mut AnmManager, rec: &mut Recorder) {
        if !self.spell_panel_visible {
            return;
        }
        for vm in &mut self.spell_score_vms {
            anm.draw_external_vm(vm, rec);
        }
        for vm in &mut self.spell_count_vms {
            anm.draw_external_vm(vm, rec);
        }
    }

    /// `GuiView::DrawStageElements` HUD VM drawing portion (0x415800).
    pub fn draw(&mut self, anm: &mut AnmManager, rec: &mut Recorder) {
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
        for vm in &mut self.faith_vms {
            anm.draw_external_vm(vm, rec);
        }
        if self.faith_bar_value != 0 {
            let alpha = u32::from(self.faith_vms[0].primary_color.a) << 24;
            let right = 51.0 + self.faith_bar_value as f32 * 0.292_307_7;
            rec.draw_rect(
                Rect::new(51.0, 461.0, right - 51.0, 2.0),
                Color::from_argb(alpha).to_bgra_bytes(),
                Blend::Alpha,
            );
            rec.draw_rect(
                Rect::new(50.0, 460.0, right - 1.0 - 50.0, 2.0),
                Color::from_argb(alpha | 0x00ff_ffff).to_bgra_bytes(),
                Blend::Alpha,
            );
        }
        if self.boss_gauge_displayed > 0.0 {
            let right = self.boss_gauge_displayed * 342.0 + 41.0;
            rec.draw_rect(
                Rect::new(41.0, 23.0, right - 41.0, 2.0),
                Color::from_argb(0xff00_0000).to_bgra_bytes(),
                Blend::Alpha,
            );
            rec.draw_rect(
                Rect::new(40.0, 22.0, right - 1.0 - 40.0, 2.0),
                Color::from_argb(0xffff_ffff).to_bgra_bytes(),
                Blend::Alpha,
            );
            for &(value, color) in &self.boss_gauge_values {
                if value != 0.0 {
                    let clamped = if value < self.boss_gauge_displayed {
                        value
                    } else {
                        self.boss_gauge_displayed
                    };
                    rec.draw_rect(
                        Rect::new(40.0, 22.0, clamped * 342.0, 2.0),
                        Color::from_argb(color).to_bgra_bytes(),
                        Blend::Alpha,
                    );
                }
            }
        }
        if self.boss_marker_visible {
            anm.draw_external_vm(&mut self.boss_position_vm, rec);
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

    fn sprite_vm_in(anm: &mut AnmManager, position: Float3) -> AnmVm {
        use crate::core::anm::{AnmLoaded, FlatSprite};
        use crate::out::drawlist::TexId;
        if anm.loadeds.is_empty() {
            let sprite = FlatSprite {
                texture: TexId::WHITE,
                source_x: 0.0,
                source_y: 0.0,
                source_right: 32.0,
                source_bottom: 32.0,
                texture_width: 32.0,
                texture_height: 32.0,
                u_start: 0.0,
                v_start: 0.0,
                u_end: 1.0,
                v_end: 1.0,
                width: 32.0,
                height: 32.0,
                horizontal_scale: 1.0,
                vertical_scale: 1.0,
            };
            anm.loadeds.push(AnmLoaded {
                file_index: 0,
                path: "test.anm".into(),
                chunks: Vec::new(),
                sprites: vec![sprite],
                scripts: Vec::new(),
                textures: vec![TexId::WHITE],
            });
        }
        let mut vm = AnmVm::default();
        vm.initialize();
        vm.anm_file = Some(0);
        vm.position = position;
        let _ = anm.set_sprite(&mut vm, 0);
        vm
    }

    #[test]
    fn spell_background_and_panel_belong_to_their_own_draw_passes() {
        let mut anm = AnmManager::new();
        let mut rec = Recorder::new();
        let mut hud = Hud::new(None, None);
        hud.spell_panel_visible = true;
        hud.spell_stage_vms[0] = sprite_vm_in(&mut anm, Float3::new(224.0, 240.0, 0.0));
        hud.spell_score_vms[0] = sprite_vm_in(&mut anm, Float3::new(280.0, 40.0, 0.0));
        hud.spell_count_vms[0] = sprite_vm_in(&mut anm, Float3::new(360.0, 40.0, 0.0));

        rec.begin_frame();
        hud.draw_spell_background(&mut anm, &mut rec);
        assert_eq!(rec.cmds.len(), 1, "only the stage background VM draws at priority 14");

        rec.begin_frame();
        hud.draw_spell_panel(&mut anm, &mut rec);
        assert_eq!(rec.cmds.len(), 2, "bonus and counter VMs draw at priority 37");

        rec.begin_frame();
        hud.draw(&mut anm, &mut rec);
        assert!(rec.cmds.is_empty(), "late HUD pass must not draw spell panel/background VMs");
    }

    #[test]
    fn score_rolls_up_and_triggers_extends() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None, None);
        let mut state = GameScoreState::default();
        state.difficulty = 1;
        state.lives = 2;
        hud.reset(&mut anm, &state);
        state.score = 2_000_000;
        // First tick jumps by score/32 = 62500.
        hud.update_score(&mut anm, &mut state);
        assert_eq!(hud.displayed_score, 62_500);
        assert_eq!(state.unknown00, 62_500);
        assert_ne!(hud.game_flags & 4, 0);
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
        let mut hud = Hud::new(None, None);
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
        let mut hud = Hud::new(None, None);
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
        let mut hud = Hud::new(None, None);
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
            None,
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
            None,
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
            None,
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
        let mut hud = Hud::new(None, None);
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
            None,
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
            None,
            &mut globals,
            0,
            0,
        );
        assert_ne!(globals.flags_378c & 4, 0);
        hud.update_spell_panel(
            &mut anm,
            Float3::new(0.0, 140.0, 0.0),
            None,
            &mut globals,
            0,
            0,
        );
        assert_eq!(globals.flags_378c & 4, 0);
    }

    #[test]
    fn spell_countdown_visibility_and_interrupt_thresholds() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None, None);
        let state = GameScoreState::default();
        let mut globals = EnemyGlobals {
            spell_seconds: 12,
            ..EnemyGlobals::default()
        };
        hud.update_stage_elements(&mut anm, &state, &globals, true, false, Float3::ZERO);
        assert!(hud.spell_countdown_visible);
        assert_eq!(hud.previous_spell_seconds, 12);
        assert_eq!(hud.spell_countdown_vms[0].pending_interrupt, 7);
        globals.spell_seconds = 10;
        hud.update_stage_elements(&mut anm, &state, &globals, true, false, Float3::ZERO);
        assert_eq!(hud.spell_countdown_vms[0].pending_interrupt, 8);
        globals.spell_seconds = 5;
        hud.update_stage_elements(&mut anm, &state, &globals, true, false, Float3::ZERO);
        assert_eq!(hud.spell_countdown_vms[1].pending_interrupt, 9);
        // No boss hides the countdown without updating previous.
        hud.update_stage_elements(&mut anm, &state, &globals, false, false, Float3::ZERO);
        assert!(!hud.spell_countdown_visible);
    }

    #[test]
    fn boss_gauge_smooths_up_snaps_down_and_clears_without_boss() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None, None);
        let state = GameScoreState::default();
        hud.reset(&mut anm, &state);
        let mut globals = EnemyGlobals::default();
        globals.gauge_markers[0] = (0.75, 0x0011_2233);
        globals.boss_gauge_segment_count = 4;
        let boss = (Float3::new(0.0, 100.0, 0.0), 100, 200, 1000, 0);
        hud.update_boss_gauge(&mut anm, Float3::ZERO, &globals, Some(boss), false);
        assert!((hud.boss_gauge_target - 0.5).abs() < 1e-6);
        assert!((hud.boss_gauge_displayed - 0.025).abs() < 1e-6);
        assert_eq!(hud.boss_gauge_values[0], (0.75, 0x0011_2233));
        assert_eq!(hud.boss_gauge_segment_count, 4);
        for _ in 0..30 {
            hud.update_boss_gauge(&mut anm, Float3::ZERO, &globals, Some(boss), false);
        }
        assert!((hud.boss_gauge_displayed - 0.5).abs() < 1e-6);
        // Dropping life snaps the displayed bar directly to the lower target.
        let lower = (Float3::new(0.0, 100.0, 0.0), 50, 200, 1000, 0);
        hud.update_boss_gauge(&mut anm, Float3::ZERO, &globals, Some(lower), false);
        assert!((hud.boss_gauge_target - 0.25).abs() < 1e-6);
        assert!((hud.boss_gauge_displayed - 0.25).abs() < 1e-6);
        // No boss clears displayed bar, markers and marker VM visibility.
        hud.update_boss_gauge(&mut anm, Float3::ZERO, &globals, None, false);
        assert_eq!(hud.boss_gauge_displayed, 0.0);
        assert_eq!(hud.boss_gauge_values[0].0, 0.0);
        assert_eq!(hud.boss_gauge_values[0].1, 0x0011_2233);
        assert!(!hud.boss_marker_visible);
    }

    #[test]
    fn boss_marker_phases_alpha_and_visibility_flags() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None, None);
        let state = GameScoreState::default();
        hud.reset(&mut anm, &state);
        let player = Float3::new(0.0, 200.0, 0.0);
        let mut globals = EnemyGlobals::default();
        // Non-spell phase 0 -> interrupt 7 at <700.
        let boss = (Float3::new(32.0, 100.0, 0.0), 100, 100, 699, 0);
        hud.update_boss_gauge(&mut anm, player, &globals, Some(boss), false);
        assert!(hud.boss_marker_visible);
        assert_eq!(hud.boss_position_vm.pending_interrupt, 7);
        assert_eq!(hud.gui_flags & 6, 2);
        // move x so distance = 32: alpha = 64 - int(32 * -2.984375) = 159
        assert_eq!(hud.boss_position_vm.primary_color.a, 159);
        assert_eq!(hud.boss_position_vm.position_offset.x, 32.0 + 224.0);
        assert_eq!(hud.boss_position_vm.position_offset.y, 480.0);
        // Phase 1 -> interrupt 8 at <400.
        let boss = (Float3::new(32.0, 100.0, 0.0), 100, 100, 399, 0);
        hud.update_boss_gauge(&mut anm, player, &globals, Some(boss), false);
        assert_eq!(hud.boss_position_vm.pending_interrupt, 8);
        assert_eq!(hud.gui_flags & 6, 4);
        // Phase 2 -> interrupt 9 at <200.
        let boss = (Float3::new(32.0, 100.0, 0.0), 100, 100, 199, 0);
        hud.update_boss_gauge(&mut anm, player, &globals, Some(boss), false);
        assert_eq!(hud.boss_position_vm.pending_interrupt, 9);
        // Phase 3 -> interrupt 10 once value rises above 200; clears bits.
        let boss = (Float3::new(32.0, 100.0, 0.0), 100, 100, 201, 0);
        hud.update_boss_gauge(&mut anm, player, &globals, Some(boss), false);
        assert_eq!(hud.boss_position_vm.pending_interrupt, 10);
        assert_eq!(hud.gui_flags & 6, 0);
        // Distance >=64 gives full alpha; out-of-playfield x gives zero.
        globals.flags_378c = 1;
        let boss = (Float3::new(64.0, 100.0, 0.0), 100, 100, 2000, 0);
        hud.update_boss_gauge(&mut anm, Float3::ZERO, &globals, Some(boss), false);
        assert_eq!(hud.boss_position_vm.primary_color.a, 255);
        let boss = (Float3::new(200.0, 100.0, 0.0), 100, 100, 2000, 0);
        hud.update_boss_gauge(&mut anm, Float3::ZERO, &globals, Some(boss), false);
        assert_eq!(hud.boss_position_vm.primary_color.a, 0);
        // Intangible/flag bits 0 or 4 hide the marker.
        let boss = (Float3::ZERO, 100, 100, 2000, 0x10);
        hud.update_boss_gauge(&mut anm, Float3::ZERO, &globals, Some(boss), false);
        assert!(!hud.boss_marker_visible);
    }

    #[test]
    fn faith_counter_alt_state_follows_bottom_left_player_position() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None, None);
        let mut state = GameScoreState::default();
        state.faith = 12345;
        hud.reset(&mut anm, &state);
        let globals = EnemyGlobals::default();
        // Inside the bottom-left corner -> show alt VMs and interrupt 3.
        let player = Float3::new(-150.0, 430.0, 0.0);
        hud.update_stage_elements(&mut anm, &state, &globals, false, false, player);
        assert_ne!(hud.gui_flags & 1, 0);
        assert!(hud.faith_vms.iter().all(|vm| vm.pending_interrupt == 3));
        // Move out of the corner -> interrupt 2 and clear alt state.
        let player = Float3::new(-100.0, 390.0, 0.0);
        hud.update_stage_elements(&mut anm, &state, &globals, false, false, player);
        assert_eq!(hud.gui_flags & 1, 0);
        assert!(hud.faith_vms.iter().all(|vm| vm.pending_interrupt == 2));
        // Edge conditions: y == 416 does not enter; y >416 and x < -128 does.
        hud.gui_flags &= !1;
        hud.update_stage_elements(
            &mut anm,
            &state,
            &globals,
            false,
            false,
            Float3::new(-129.0, 416.0, 0.0),
        );
        assert_eq!(hud.gui_flags & 1, 0);
        hud.update_stage_elements(
            &mut anm,
            &state,
            &globals,
            false,
            false,
            Float3::new(-129.0, 416.5, 0.0),
        );
        assert_ne!(hud.gui_flags & 1, 0);
    }


    #[test]
    fn dialogue_gate_hides_spell_countdown_and_clears_boss_gauge_but_keeps_marker() {
        let mut anm = AnmManager::new();
        let mut hud = Hud::new(None, None);
        let state = GameScoreState::default();
        hud.reset(&mut anm, &state);
        let mut globals = EnemyGlobals {
            spell_seconds: 20,
            ..EnemyGlobals::default()
        };
        globals.gauge_markers[0] = (0.5, 0x1234_5678);
        let boss = (Float3::new(32.0, 100.0, 0.0), 100, 100, 650, 0);
        hud.update_boss_gauge(&mut anm, Float3::ZERO, &globals, Some(boss), false);
        assert!(hud.boss_gauge_displayed > 0.0);
        assert!(hud.boss_marker_visible);
        hud.update_stage_elements(&mut anm, &state, &globals, true, false, Float3::ZERO);
        assert!(hud.spell_countdown_visible);
        assert_eq!(hud.previous_spell_seconds, 20);

        // During dialogue: countdown hidden and previous frame not updated;
        // gauge values cleared while the marker phase still executes.
        globals.spell_seconds = 15;
        hud.update_boss_gauge(&mut anm, Float3::ZERO, &globals, Some(boss), true);
        assert_eq!(hud.boss_gauge_displayed, 0.0);
        assert_eq!(hud.boss_gauge_values[0].0, 0.0);
        assert_eq!(hud.boss_gauge_values[0].1, 0x1234_5678);
        assert!(hud.boss_marker_visible);
        hud.update_stage_elements(&mut anm, &state, &globals, true, true, Float3::ZERO);
        assert!(!hud.spell_countdown_visible);
        assert_eq!(hud.previous_spell_seconds, 20);
        assert_eq!(hud.spell_countdown_vms[0].pending_interrupt, 7);
    }

    #[test]
    fn special_notice_slot_replaces_previous_layer15_vm() {
        use std::sync::Arc;
        let mut anm = AnmManager::new();
        let empty = Arc::new(Vec::new());
        anm.loadeds.push(crate::core::anm::AnmLoaded {
            file_index: 6,
            path: "front.anm".to_owned(),
            chunks: Vec::new(),
            sprites: Vec::new(),
            scripts: vec![empty; 0x4c],
            textures: Vec::new(),
        });
        let mut hud = Hud::new(Some(0), None);
        hud.show_special_notice(&mut anm, 0x49);
        let first = hud.special_vm_id_9e18;
        assert_ne!(first, 0);
        let slot = anm.find_vm_slot(first).expect("unexpected unwrap");
        assert_eq!(anm.vms[slot].vm.script_index, 0x49);
        assert_eq!(anm.vms[slot].vm.render_layer, 15);
        hud.show_special_notice(&mut anm, 0x4b);
        let second = hud.special_vm_id_9e18;
        assert_ne!(second, first);
        let old_slot = anm.find_vm_slot(first).expect("unexpected unwrap");
        assert_ne!(
            anm.vms[old_slot].vm.flags & crate::core::anm::F_DELETION_PENDING,
            0
        );
        let slot = anm.find_vm_slot(second).expect("unexpected unwrap");
        assert_eq!(anm.vms[slot].vm.script_index, 0x4b);
    }

    #[test]
    fn stage_clear_caption_replaces_special_vm_9e14_with_script_0x4c() {
        use std::sync::Arc;
        let mut anm = AnmManager::new();
        let empty = Arc::new(Vec::new());
        anm.loadeds.push(crate::core::anm::AnmLoaded {
            file_index: 6,
            path: "front.anm".to_owned(),
            chunks: Vec::new(),
            sprites: Vec::new(),
            scripts: vec![empty; 0x4d],
            textures: Vec::new(),
        });
        let mut hud = Hud::new(Some(0), None);
        hud.show_spell_notice(&mut anm, Some(1234));
        let old = hud.spell_notice_vm_id;
        assert_ne!(old, 0);
        hud.show_stage_clear_caption(&mut anm);
        let new_id = hud.spell_notice_vm_id;
        assert_ne!(new_id, old);
        let old_slot = anm.find_vm_slot(old).expect("unexpected unwrap");
        assert_ne!(
            anm.vms[old_slot].vm.flags & crate::core::anm::F_DELETION_PENDING,
            0
        );
        let slot = anm.find_vm_slot(new_id).expect("unexpected unwrap");
        assert_eq!(anm.vms[slot].vm.script_index, 0x4c);
        assert_eq!(anm.vms[slot].vm.render_layer, 15);
    }
}
