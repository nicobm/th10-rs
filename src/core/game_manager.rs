//! Gameplay session supervisor (`GameManager.cpp`, `GameManager.hpp`,
//! `GameStageDescriptor.hpp`).
//!
//! The original `GameManager` owns the stage timer, initialization/runtime
//! flags, and drives stage resets, music playback, GUI updates and frame
//! counters. This module ports that deterministic state machine and exposes
//! the per-stage descriptor table from `g_ScriptViewerRouteDescriptor` while
//! routing engine effects through [`GameManagerHost`].

use crate::core::config::Config;
use crate::core::game_state::GameScoreState;
use crate::core::timer::Timer;

pub const GAME_FLAG_INITIALIZING: u32 = 4;
pub const GAME_FLAG_FAILED: u32 = 8;
pub const GAME_FLAG_MENU_TRANSITION: u32 = 0x800;
pub const GAME_FLAG_LOAD_WAIT: u32 = 0x80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageDescriptor {
    pub resource_index: i32,
    pub std_path: &'static str,
    /// `unknown008` in `GameStageUpdateView`: the stage enemy/GENM ANM path.
    pub genm_path: &'static str,
    pub ecl_path: &'static str,
    pub music_paths: [&'static str; 2],
    pub msg_paths: [&'static str; 2],
    pub logo_anm_path: &'static str,
    pub music_index: i32,
    pub value28: i32,
}

/// `g_ScriptViewerRouteDescriptor` / `g_FrontEndStageRecords` records, in
/// original order (record 0 is the unused `stage00` slot; stages 1..6 and
/// Extra stage 7 follow).
pub const STAGES: [StageDescriptor; 8] = [
    StageDescriptor {
        resource_index: 0,
        std_path: "stage00.std",
        genm_path: "stgenm00.anm",
        ecl_path: "stage00.ecl",
        music_paths: ["bgm/th10_00.wav", "bgm/th10_01.wav"],
        msg_paths: ["st01_00.msg", "st01_00.msg"],
        logo_anm_path: "st01logo.anm",
        music_index: 0,
        value28: 0,
    },
    StageDescriptor {
        resource_index: 1,
        std_path: "stage01.std",
        genm_path: "stgenm01.anm",
        ecl_path: "stage01.ecl",
        music_paths: ["bgm/th10_00.wav", "bgm/th10_01.wav"],
        msg_paths: ["st01_00.msg", "st01_01.msg"],
        logo_anm_path: "st01logo.anm",
        music_index: 1,
        value28: 2,
    },
    StageDescriptor {
        resource_index: 2,
        std_path: "stage02.std",
        genm_path: "stgenm02.anm",
        ecl_path: "stage02.ecl",
        music_paths: ["bgm/th10_03.wav", "bgm/th10_04.wav"],
        msg_paths: ["st02_00.msg", "st02_01.msg"],
        logo_anm_path: "st02logo.anm",
        music_index: 3,
        value28: 4,
    },
    StageDescriptor {
        resource_index: 3,
        std_path: "stage03.std",
        genm_path: "stgenm03.anm",
        ecl_path: "stage03.ecl",
        music_paths: ["bgm/th10_05.wav", "bgm/th10_06.wav"],
        msg_paths: ["st03_00.msg", "st03_01.msg"],
        logo_anm_path: "st03logo.anm",
        music_index: 5,
        value28: 6,
    },
    StageDescriptor {
        resource_index: 4,
        std_path: "stage04.std",
        genm_path: "stgenm04.anm",
        ecl_path: "stage04.ecl",
        music_paths: ["bgm/th10_07.wav", "bgm/th10_08.wav"],
        msg_paths: ["st04_00.msg", "st04_01.msg"],
        logo_anm_path: "st04logo.anm",
        music_index: 7,
        value28: 8,
    },
    StageDescriptor {
        resource_index: 5,
        std_path: "stage05.std",
        genm_path: "stgenm05.anm",
        ecl_path: "stage05.ecl",
        music_paths: ["bgm/th10_09.wav", "bgm/th10_10.wav"],
        msg_paths: ["st05_00.msg", "st05_01.msg"],
        logo_anm_path: "st05logo.anm",
        music_index: 9,
        value28: 10,
    },
    StageDescriptor {
        resource_index: 6,
        std_path: "stage06.std",
        genm_path: "stgenm06.anm",
        ecl_path: "stage06.ecl",
        music_paths: ["bgm/th10_11.wav", "bgm/th10_12.wav"],
        msg_paths: ["st06_00.msg", "st06_01.msg"],
        logo_anm_path: "st06logo.anm",
        music_index: 11,
        value28: 12,
    },
    StageDescriptor {
        resource_index: 7,
        std_path: "stage07.std",
        genm_path: "stgenm07.anm",
        ecl_path: "stage07.ecl",
        music_paths: ["bgm/th10_15.wav", "bgm/th10_16.wav"],
        msg_paths: ["st07_00.msg", "st07_01.msg"],
        logo_anm_path: "st07logo.anm",
        music_index: 13,
        value28: 14,
    },
];

pub fn stage_descriptor(index: i32) -> Option<&'static StageDescriptor> {
    usize::try_from(index)
        .ok()
        .and_then(|i| STAGES.get(i))
}

/// Side effects invoked while running `GameManagerUpdateBody`.
pub trait GameManagerHost {
    /// `GamePrepareAnimationSlots` for the primary stage.
    fn prepare_animation_slots(&mut self);
    /// `ResetGameStage`: reset the stage-owned runtime pools.
    fn reset_stage(&mut self, _game_state: &mut GameScoreState);
    /// Starts the stage BGM selected by `musicIndex`.
    fn play_music(&mut self, music_index: i32);
    fn update_gui(&mut self, _game_state: &mut GameScoreState);
    fn clear_effect_interrupts(&mut self);
    fn increment_active_frames(&mut self);
    fn can_decay_faith(&self) -> bool;
    fn request_transition_state(&mut self, state: i32);
    fn request_mode(&mut self, mode: i32);
    fn trigger_transition_effect(
        &mut self,
        priority: i32,
        kind: i32,
        frames: i32,
        first: u32,
        second: u32,
        third: u32,
    );
    fn stop_worker(&mut self);
    fn queue_dummy_music(&mut self, variant: i32);
}

#[derive(Clone, Debug, PartialEq)]
pub struct GameManager {
    pub unknown000: u32,
    pub stage_resource_index: i32,
    /// `GameManager::configuration` (0x34-byte copy of the supervisor
    /// configuration; restored from a replay's runtimeSnapshot in playback).
    pub configuration: Config,
    pub stage_timer: Timer,
    pub flags: u32,
    pub initialization_mode: i32,
    pub stage_index: i32,
    pub runtime_flags: u32,
    pub transition_state: i32,
    pub frame_counter0: i32,
    pub frame_counter1: i32,
    pub startup_counter: i32,
    pub stage_prepared: bool,
}

impl GameManager {
    /// `GameManagerCreate` + `GameManagerInitialize` state setup.
    pub fn new(initialization_mode: i32, stage_index: i32) -> Self {
        let stage = stage_descriptor(stage_index).unwrap_or(&STAGES[1]);
        Self {
            unknown000: 0,
            stage_resource_index: stage.resource_index,
            configuration: Config::default(),
            stage_timer: Timer::new(),
            flags: 0,
            initialization_mode,
            stage_index,
            runtime_flags: 0,
            transition_state: 0,
            frame_counter0: 0,
            frame_counter1: 0,
            startup_counter: 0,
            stage_prepared: false,
        }
    }

    /// Marks the load thread complete (clear `GAME_FLAG_INITIALIZING`).
    pub fn finish_initialize(&mut self, ok: bool) {
        if ok {
            self.flags &= !GAME_FLAG_INITIALIZING;
            self.runtime_flags &= !0xb;
            self.startup_counter = 0;
            self.stage_timer.set_current(0);
        } else {
            self.flags |= GAME_FLAG_FAILED | GAME_FLAG_LOAD_WAIT;
        }
    }

    /// `GameManagerUpdateBody` (0x418190). Returns the chain callback result
    /// (`1` continue, `3`/`4` stop values).
    pub fn update<H: GameManagerHost>(
        &mut self,
        host: &mut H,
        game_state: &mut GameScoreState,
        input_word: u16,
        replay_playback: bool,
    ) -> i32 {
        if self.stage_timer.current == 0 {
            if self.flags & GAME_FLAG_FAILED != 0 {
                host.stop_worker();
                self.transition_state = if (self.runtime_flags >> 12) & 1 == 0 {
                    3
                } else {
                    2
                };
                return 1;
            }
            if !self.stage_prepared {
                host.prepare_animation_slots();
                self.stage_prepared = true;
            }
            host.reset_stage(game_state);
            if self.runtime_flags & 0x20 == 0 {
                let music_index = stage_descriptor(self.stage_index)
                    .map_or(0, |stage| stage.music_index);
                host.play_music(music_index);
            }
            host.clear_effect_interrupts();
        } else if self.stage_timer.current == 30
            && self.flags & GAME_FLAG_MENU_TRANSITION != 0
        {
            self.flags &= !GAME_FLAG_MENU_TRANSITION;
            self.stage_prepared = false;
            host.prepare_animation_slots();
            self.stage_prepared = true;
            host.reset_stage(game_state);
            host.queue_dummy_music(if self.runtime_flags & 0x10 != 0 { 4 } else { 3 });
            let music_index = stage_descriptor(self.stage_index)
                .map_or(0, |stage| stage.music_index);
            host.play_music(music_index);
            host.clear_effect_interrupts();
            self.stage_timer.set_current(0);
        }

        if self.flags & GAME_FLAG_INITIALIZING != 0 {
            self.flags |= GAME_FLAG_LOAD_WAIT;
            return 1;
        }
        host.stop_worker();

        if self.runtime_flags & 0x20 != 0 {
            if input_word & 0x160b != 0 || self.flags & 0x70 != 0 {
                self.transition_state = if self.runtime_flags & 0x1000 != 0 {
                    2
                } else {
                    4
                };
            }
            let elapsed = self.stage_timer.current;
            if elapsed == 2940 {
                host.trigger_transition_effect(43, 5, 60, 0, 0, 0);
            } else if elapsed == 3000 {
                host.request_mode(4);
            }
        }

        host.update_gui(game_state);
        if self.flags & (0x10 | 0x20 | 0x40) != 0 {
            return 3;
        }
        if !replay_playback {
            host.increment_active_frames();
        }
        if host.can_decay_faith() && self.stage_timer.current >= 90 {
            game_state.update_faith_decay();
        }
        self.frame_counter0 = self.frame_counter0.wrapping_add(1);
        self.frame_counter1 = self.frame_counter1.wrapping_add(1);
        self.stage_timer.tick();
        1
    }

    /// `GameUpdateFaithDecay` helper kept for direct callers/tests.
    pub fn update_faith_decay(game_state: &mut GameScoreState) {
        game_state.update_faith_decay();
    }

    /// `Fn00418A90` cap helper is on `GameScoreState`; kept for symmetry.
    pub fn increment_unknown50(game_state: &mut GameScoreState) -> u32 {
        game_state.increment_unknown50()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockHost {
        prepared: i32,
        resets: i32,
        music: Vec<i32>,
        gui: i32,
        cleared: i32,
        frames: i32,
        can_decay: bool,
        transitions: Vec<i32>,
        modes: Vec<i32>,
        effects: Vec<(i32, i32, i32, u32, u32, u32)>,
        stopped: i32,
        dummy: Vec<i32>,
    }

    impl GameManagerHost for MockHost {
        fn prepare_animation_slots(&mut self) {
            self.prepared += 1;
        }
        fn reset_stage(&mut self, _game_state: &mut GameScoreState) {
            self.resets += 1;
        }
        fn play_music(&mut self, music_index: i32) {
            self.music.push(music_index);
        }
        fn update_gui(&mut self, _game_state: &mut GameScoreState) {
            self.gui += 1;
        }
        fn clear_effect_interrupts(&mut self) {
            self.cleared += 1;
        }
        fn increment_active_frames(&mut self) {
            self.frames += 1;
        }
        fn can_decay_faith(&self) -> bool {
            self.can_decay
        }
        fn request_transition_state(&mut self, state: i32) {
            self.transitions.push(state);
        }
        fn request_mode(&mut self, mode: i32) {
            self.modes.push(mode);
        }
        fn trigger_transition_effect(
            &mut self,
            priority: i32,
            kind: i32,
            frames: i32,
            first: u32,
            second: u32,
            third: u32,
        ) {
            self.effects
                .push((priority, kind, frames, first, second, third));
        }
        fn stop_worker(&mut self) {
            self.stopped += 1;
        }
        fn queue_dummy_music(&mut self, variant: i32) {
            self.dummy.push(variant);
        }
    }

    #[test]
    fn descriptor_table_matches_route_records() {
        assert_eq!(stage_descriptor(1).expect("unexpected unwrap").std_path, "stage01.std");
        assert_eq!(stage_descriptor(1).expect("unexpected unwrap").music_paths[0], "bgm/th10_00.wav");
        assert_eq!(stage_descriptor(6).expect("unexpected unwrap").ecl_path, "stage06.ecl");
        assert_eq!(stage_descriptor(7).expect("unexpected unwrap").std_path, "stage07.std");
        assert_eq!(
            stage_descriptor(7).expect("unexpected unwrap").music_paths,
            ["bgm/th10_15.wav", "bgm/th10_16.wav"]
        );
        assert!(stage_descriptor(8).is_none());
    }

    #[test]
    fn first_update_prepares_stage_and_plays_music_then_ticks() {
        let mut host = MockHost::default();
        let mut state = GameScoreState::default();
        let mut manager = GameManager::new(0, 1);
        manager.finish_initialize(true);
        assert_eq!(manager.stage_resource_index, 1);

        assert_eq!(manager.update(&mut host, &mut state, 0, false), 1);
        assert_eq!(host.prepared, 1);
        assert_eq!(host.resets, 1);
        assert_eq!(host.music, vec![1]);
        assert_eq!(host.cleared, 1);
        assert_eq!(host.frames, 1);
        assert_eq!(manager.stage_timer.current, 1);
        assert_eq!(manager.frame_counter0, 1);

        assert_eq!(manager.update(&mut host, &mut state, 0, false), 1);
        assert_eq!(host.prepared, 1);
        assert_eq!(host.resets, 1);
        assert_eq!(manager.stage_timer.current, 2);
    }

    #[test]
    fn initialization_wait_and_failure_paths() {
        let mut host = MockHost::default();
        let mut state = GameScoreState::default();
        let mut manager = GameManager::new(0, 2);
        manager.flags |= GAME_FLAG_INITIALIZING;
        assert_eq!(manager.update(&mut host, &mut state, 0, false), 1);
        assert_eq!(manager.flags & GAME_FLAG_LOAD_WAIT, GAME_FLAG_LOAD_WAIT);
        assert_eq!(host.frames, 0);

        let mut failed = GameManager::new(0, 1);
        failed.flags |= GAME_FLAG_FAILED;
        failed.runtime_flags = 1 << 12;
        assert_eq!(failed.update(&mut host, &mut state, 0, false), 1);
        assert_eq!(failed.transition_state, 2);
        assert_eq!(host.stopped, 1);

        let mut manager = GameManager::new(0, 1);
        manager.finish_initialize(false);
        assert_eq!(manager.flags & GAME_FLAG_FAILED, GAME_FLAG_FAILED);
    }

    #[test]
    fn menu_transition_at_frame_30_restarts_stage() {
        let mut host = MockHost::default();
        let mut state = GameScoreState::default();
        let mut manager = GameManager::new(0, 3);
        manager.finish_initialize(true);
        manager.flags |= GAME_FLAG_MENU_TRANSITION;
        manager.runtime_flags = 0x10;
        manager.stage_timer.set_current(30);
        manager.update(&mut host, &mut state, 0, false);
        assert_eq!(host.prepared, 1);
        assert_eq!(host.resets, 1);
        assert_eq!(host.dummy, vec![4]);
        assert_eq!(host.music, vec![5]);
        assert_eq!(manager.stage_timer.current, 1); // set to 0, then tick
        assert_eq!(manager.flags & GAME_FLAG_MENU_TRANSITION, 0);
    }

    #[test]
    fn replay_end_timers_and_faith_decay() {
        let mut host = MockHost::default();
        let mut state = GameScoreState::default();
        let mut manager = GameManager::new(0, 1);
        manager.finish_initialize(true);
        manager.runtime_flags = 0x20;
        manager.stage_timer.set_current(2940);
        manager.update(&mut host, &mut state, 0x160b, false);
        assert_eq!(host.effects, vec![(43, 5, 60, 0, 0, 0)]);
        assert_eq!(manager.transition_state, 4);

        let mut manager = GameManager::new(0, 1);
        manager.finish_initialize(true);
        manager.runtime_flags = 0x20;
        manager.stage_timer.set_current(3000);
        let before = host.modes.len();
        manager.update(&mut host, &mut state, 0, false);
        assert_eq!(&host.modes[before..], &[4]);

        let mut manager = GameManager::new(0, 1);
        manager.finish_initialize(true);
        host.can_decay = true;
        state.faith = 6000;
        state.unknown10 = 18;
        manager.stage_timer.set_current(89);
        manager.update(&mut host, &mut state, 0, false);
        assert_eq!(state.faith, 6000);
        manager.stage_timer.set_current(90);
        manager.update(&mut host, &mut state, 0, false);
        assert_eq!(state.faith, 5982);
    }
}
