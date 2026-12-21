//! Shared run state (`g_GameScoreState` / `g_GameStartupState`, 0x474C40).
//!
//! In the original binary many globals at 0x474C40 are aliases into one
//! `GameScoreStateView`: `g_ReplayCharacter` is `history.statisticsGroupA`,
//! `g_ReplayShotType` is `history.statisticsGroupB`, `g_ReplayDifficulty` is
//! `history.selection.difficulty`, and `g_GameStartupState` starts with the
//! same score-state bytes. This module keeps them as one safe struct.

use crate::core::timer::Timer;
use crate::formats::score::Statistics;

pub const MAX_FAITH: i32 = 99_999;
pub const MIN_FAITH: i32 = 5_000;
pub const MAX_LIVES: i32 = 9;
pub const MAX_RANK: i32 = 0x400;
pub const MIN_RANK: i32 = -0x400;
pub const MAX_FAITH_TIMER: i32 = 130;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerAddResult {
    /// `(old_power / 20) != (new_power / 20)`.
    pub threshold_crossed: bool,
    /// Power exceeded 100 and was clamped; the caller creates the notice VM.
    pub overshot: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GameScoreState {
    pub unknown00: i32,
    pub score: i32,
    pub power: i16,
    pub unknown0a: u16,
    pub faith: i32,
    pub unknown10: i32,
    pub timer: Timer,
    /// +0x28: `g_GameScoreState.history.statisticsGroupA` / `g_ReplayCharacter`.
    pub character: i32,
    /// +0x2c: `g_GameScoreState.history.statisticsGroupB` / `g_ReplayShotType`.
    pub shot_type: i32,
    /// +0x30: lives (also aliased by `g_PlayerLivesDisplayCount` style reads).
    pub lives: i32,
    /// +0x34: selected difficulty / `g_ReplayDifficulty` (Easy..Extra = 0..4).
    pub difficulty: i32,
    /// +0x38: unknown 4-byte slot between difficulty and selectedStage.
    pub unknown38: i32,
    /// +0x3c: selected stage.
    pub selected_stage: i32,
    /// +0x40: next stage.
    pub next_stage: i32,
    /// +0x44..+0x58: unknown area; maintained at +0x50 by Fn00418A90.
    pub unknown44: [u8; 0x14],
    pub rank: i32,
    pub rank_reset_counter: i32,
    pub runtime_flags: u32,
}

impl Default for GameScoreState {
    fn default() -> Self {
        Self {
            unknown00: 0,
            score: 0,
            power: 0,
            unknown0a: 0,
            faith: 0,
            unknown10: 0,
            timer: Timer::new(),
            character: 0,
            shot_type: 0,
            lives: 0,
            // The original initializes g_ReplayDifficulty to 1 (Normal).
            difficulty: 1,
            unknown38: 0,
            selected_stage: 0,
            next_stage: 0,
            unknown44: [0; 0x14],
            rank: 0,
            rank_reset_counter: 0,
            runtime_flags: 0,
        }
    }
}

impl GameScoreState {
    /// `GameScoreStateView::AddLives` (0x4188A0). Returns `true` when the
    /// extend notice path should run (the new count did not overflow 9).
    pub fn add_lives(&mut self, amount: i32) -> bool {
        self.lives = self.lives.wrapping_add(amount);
        if self.lives > MAX_LIVES {
            self.lives = MAX_LIVES;
            false
        } else {
            true
        }
    }

    /// `GameScoreStateView::AddFaith`: add `amount / 10`, cap at 99999.
    pub fn add_faith(&mut self, amount: i32) {
        self.faith = self.faith.wrapping_add(amount / 10);
        if self.faith > MAX_FAITH {
            self.faith = MAX_FAITH;
        }
    }

    /// `GameScoreStateView::DecayFaith`: subtract `amount / 10`, floor at 5000.
    pub fn decay_faith(&mut self, amount: i32) {
        self.faith = self.faith.wrapping_sub(amount / 10);
        if self.faith < MIN_FAITH {
            self.faith = MIN_FAITH;
        }
    }

    /// `GameScoreStateView::SetFaith`: divide by ten and reset the shared timer.
    pub fn set_faith(&mut self, amount: i32) {
        self.faith = amount / 10;
        self.timer.set_current(0);
    }

    /// `GameScoreStateView::SetTimerCurrent`: publish current/previous/subframe.
    pub fn set_timer_current(&mut self, value: i32) {
        if self.timer.flags & 1 == 0 {
            self.timer.current = 0;
            self.timer.previous = -999_999;
            self.timer.subframe = 0.0;
            self.timer.scale = crate::core::timer::anm_game_speed();
            self.timer.flags |= 1;
        }
        self.timer.current = value;
        self.timer.previous = value.wrapping_sub(1);
        self.timer.subframe = value as f32;
    }

    /// `GameScoreStateView::AddRank`: wrapping add, clamp to [-0x400, 0x400].
    pub fn add_rank(&mut self, amount: i32) {
        self.rank = self.rank.wrapping_add(amount).clamp(MIN_RANK, MAX_RANK);
    }

    /// `GameScoreStateView::ExtendFaithTimer`: add while below 130, clamp 130.
    pub fn extend_faith_timer(&mut self, amount: i32) {
        if self.timer.current < MAX_FAITH_TIMER {
            self.timer.add(amount as f32);
            if self.timer.current > MAX_FAITH_TIMER {
                self.timer.set_current(MAX_FAITH_TIMER);
            }
        }
    }

    /// `GameScoreStateView::AddPower`: signed-short power, cap at 100.
    /// The original notice VM side effect is reported through `overshot`.
    pub fn add_power(&mut self, amount: i16) -> PowerAddResult {
        if self.power >= 100 {
            return PowerAddResult {
                threshold_crossed: false,
                overshot: false,
            };
        }
        let old = i32::from(self.power);
        let mut new = i32::from(self.power) + i32::from(amount);
        let mut overshot = false;
        if new > 100 {
            new = 100;
            self.power = 100;
            overshot = true;
        } else {
            self.power = new as i16;
        }
        PowerAddResult {
            threshold_crossed: old / 20 != new / 20,
            overshot,
        }
    }

    /// `GameUpdateFaithDecay` (0x418A00): shared timer countdown before decay.
    pub fn update_faith_decay(&mut self) {
        if self.timer.current > 0 {
            self.timer.add(-1.0);
            return;
        }
        if self.faith > 5000 {
            self.faith = self.faith.wrapping_sub(self.unknown10);
            if self.unknown10 < 18 {
                self.unknown10 = 18;
            }
            if self.faith < 5000 {
                self.faith = 5000;
            }
        }
    }

    /// `GameScoreStateView::SelectNextStage` (0x421B70): selected = next.
    pub fn select_next_stage(&mut self) {
        self.selected_stage = self.next_stage;
    }

    /// `GameManagerInitialize` new-session reset (0x417870) when
    /// `newGameSession != 0` (new game, mode 10 next/restart, mode 13 retry):
    /// Extra stage forces difficulty 4, high score/suffix come from the
    /// profile, score resets to 0, faith to 50000 before its /10 setter,
    /// lives to 2 (or 9 on Extra), power to 0 on stage 1 / 80 otherwise, rank
    /// reset state clears, and a penalized retry (runtime flag 8) keeps the
    /// continue counter while setting rank -512.
    pub fn begin_new_game_session(&mut self, stats: &mut Statistics, initialization_mode: i32) {
        if self.selected_stage == 7 {
            self.difficulty = 4;
        }
        let shot = (self.character.clamp(0, 1) * 3 + self.shot_type.clamp(0, 2)) as usize;
        let difficulty = self.difficulty.clamp(0, 4) as usize;
        if let Some(record) = stats.records.get(shot)
            && let Some(slots) = record.rank_scores.get(difficulty)
            && let Some(high) = slots.first()
        {
            self.unknown00 = high.score;
            self.unknown44[16] = high.status;
        }
        if initialization_mode == 0
            && let Some(record) = stats.records.get_mut(shot)
            && record.session_starts < 99_999
        {
            record.session_starts += 1;
        }
        if self.runtime_flags & 8 == 0 {
            self.unknown44[12..16].fill(0);
        }
        self.score = 0;
        self.set_faith(50_000);
        self.lives = if self.difficulty == 4 { 9 } else { 2 };
        self.power = if self.selected_stage != 1 { 80 } else { 0 };
        self.runtime_flags &= !4;
        self.rank_reset_counter = 0;
        self.rank = if self.runtime_flags & 8 != 0 { -512 } else { 0 };
        self.unknown10 = 9;
    }

    /// `Fn00418A90`: increment the word at +0x50, capping at 9.
    pub fn increment_unknown50(&mut self) -> u32 {
        let mut value = u32::from_le_bytes(
            self.unknown44[12..16].try_into().unwrap_or([0; 4]),
        );
        value = value.wrapping_add(1);
        if value >= 10 {
            value = 9;
        }
        self.unknown44[12..16].copy_from_slice(&value.to_le_bytes());
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_original_difficulty() {
        let s = GameScoreState::default();
        assert_eq!(s.difficulty, 1);
        assert_eq!(s.character, 0);
        assert_eq!(s.shot_type, 0);
        assert_eq!(s.runtime_flags, 0);
    }

    #[test]
    fn faith_and_lives_clamps() {
        let mut s = GameScoreState::default();
        s.add_faith(2_000_000);
        assert_eq!(s.faith, MAX_FAITH);
        s.decay_faith(2_000_000);
        assert_eq!(s.faith, MIN_FAITH);
        assert!(s.add_lives(2));
        assert_eq!(s.lives, 2);
        assert!(!s.add_lives(20));
        assert_eq!(s.lives, MAX_LIVES);
    }

    #[test]
    fn rank_and_power_wrap_and_clamp() {
        let mut s = GameScoreState::default();
        s.add_rank(i32::MAX);
        assert_eq!(s.rank, MAX_RANK);
        s.add_rank(i32::MIN);
        assert_eq!(s.rank, MIN_RANK);

        let r = s.add_power(19);
        assert!(!r.threshold_crossed);
        assert!(!r.overshot);
        let r = s.add_power(2);
        assert!(r.threshold_crossed);
        assert_eq!(s.power, 21);
        let r = s.add_power(90);
        assert!(r.overshot);
        assert_eq!(s.power, 100);
        assert!(!s.add_power(10).threshold_crossed);
    }

    #[test]
    fn faith_decay_timer_and_floor() {
        let mut s = GameScoreState::default();
        s.faith = 6000;
        s.unknown10 = 1;
        s.timer.set_current(2);
        s.update_faith_decay();
        assert_eq!(s.timer.current, 1);
        assert_eq!(s.faith, 6000);
        s.update_faith_decay();
        assert_eq!(s.timer.current, 0);
        s.update_faith_decay();
        assert_eq!(s.faith, 5999);
        assert_eq!(s.unknown10, 18);
        for _ in 0..100 {
            s.update_faith_decay();
        }
        assert_eq!(s.faith, 5000);
    }

    #[test]
    fn faith_timer_extends_and_selects_stage() {
        let mut s = GameScoreState::default();
        s.set_faith(500_000);
        assert_eq!(s.faith, 50_000);
        s.extend_faith_timer(100);
        assert_eq!(s.timer.current, 100);
        s.extend_faith_timer(100);
        assert_eq!(s.timer.current, MAX_FAITH_TIMER);
        s.selected_stage = 2;
        s.next_stage = 4;
        s.select_next_stage();
        assert_eq!(s.selected_stage, 4);
        assert_eq!(s.increment_unknown50(), 1);
        for _ in 0..20 {
            s.increment_unknown50();
        }
        assert_eq!(s.increment_unknown50(), 9);
    }

    #[test]
    fn begin_new_game_session_resets_run_and_reads_high_score() {
        let mut rng = crate::core::rng::Rng::seeded(9);
        let mut stats = Statistics::new(&mut rng);
        let shot = 1 * 3 + 2;
        let slot = &mut stats.records[shot].rank_scores[2][0];
        slot.score = 2_345_678;
        slot.status = 3;
        let mut state = GameScoreState {
            character: 1,
            shot_type: 2,
            difficulty: 2,
            selected_stage: 3,
            next_stage: 1,
            score: 999,
            faith: 123,
            lives: 0,
            power: 16,
            rank: 100,
            rank_reset_counter: 7,
            runtime_flags: 0x14,
            ..GameScoreState::default()
        };
        state.unknown44[12..16].copy_from_slice(&5u32.to_le_bytes());
        state.begin_new_game_session(&mut stats, 0);
        assert_eq!(state.unknown00, 2_345_678);
        assert_eq!(state.unknown44[16], 3);
        assert_eq!(state.unknown44[12..16], [0, 0, 0, 0]);
        assert_eq!(state.score, 0);
        assert_eq!(state.faith, 5_000);
        assert_eq!(state.lives, 2);
        assert_eq!(state.power, 80);
        assert_eq!(state.rank, 0);
        assert_eq!(state.rank_reset_counter, 0);
        assert_eq!(state.runtime_flags, 0x10);
        assert_eq!(state.unknown10, 9);
        assert_eq!(stats.records[shot].session_starts, 1);

        // Extra stage forces difficulty 4, 9 lives and keeps the penalty
        // counter/rank reset when runtime flag 8 is set.
        let mut extra = GameScoreState {
            selected_stage: 7,
            difficulty: 1,
            runtime_flags: 8,
            ..GameScoreState::default()
        };
        extra.unknown44[12..16].copy_from_slice(&4u32.to_le_bytes());
        extra.begin_new_game_session(&mut stats, 1);
        assert_eq!(extra.difficulty, 4);
        assert_eq!(extra.lives, 9);
        assert_eq!(extra.power, 80);
        assert_eq!(extra.rank, -512);
        assert_eq!(extra.unknown44[12..16], [4, 0, 0, 0]);
    }
}
