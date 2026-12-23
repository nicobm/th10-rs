//! TH10 replay runtime (`ReplayManager.cpp` record/playback stage
//! lifecycle and frame records), layered over the pure wire format in
//! [`crate::formats::replay`].

use crate::core::anm::AnmManager;
use crate::core::config::Config;
use crate::core::game_state::GameScoreState;
use crate::core::player::{Player, PositionPair};
use crate::core::rng::Rng;
use crate::formats::replay::{
    Record, Replay, ReplayError, Stage, StageHeader, new_record_replay,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayMode {
    LoadOnly,
    Record,
    Playback,
}

pub struct ReplayRuntime {
    pub mode: ReplayMode,
    pub replay: Replay,
    pub active_stage: Option<usize>,
    pub record_cursor: usize,
    pub fps_cursor: usize,
    pub replay_fps: u8,
    pub frame_counter: i32,
    pub finished: bool,
}

impl ReplayRuntime {
    pub fn new_load(raw: &[u8]) -> Result<Self, ReplayError> {
        Ok(Self {
            mode: ReplayMode::LoadOnly,
            replay: Replay::parse(raw)?,
            active_stage: None,
            record_cursor: 0,
            fps_cursor: 0,
            replay_fps: 0,
            frame_counter: 0,
            finished: false,
        })
    }

    pub fn new_record(name: &str, character: i32, shot_type: i32, difficulty: i32) -> Self {
        Self {
            mode: ReplayMode::Record,
            replay: new_record_replay(name, character, shot_type, difficulty),
            active_stage: None,
            record_cursor: 0,
            fps_cursor: 0,
            replay_fps: 0,
            frame_counter: 0,
            finished: false,
        }
    }

    pub fn new_playback(raw: &[u8]) -> Result<Self, ReplayError> {
        let mut runtime = Self::new_load(raw)?;
        runtime.mode = ReplayMode::Playback;
        Ok(runtime)
    }

    /// `ReplayManager::Initialize` record branch: copy the GameManager
    /// configuration snapshot into `ReplayDataHeader.runtimeSnapshot`.
    pub fn record_configuration(&mut self, configuration: &Config) {
        if self.mode != ReplayMode::Record {
            return;
        }
        self.replay.data.runtime_snapshot = configuration.to_bytes();
    }

    /// `ReplayManager::Initialize` playback branch: restore the raw 0x34-byte
    /// `runtimeSnapshot` into `g_GameManager->configuration`.
    pub fn restore_configuration(&self) -> Config {
        Config::from_bytes_raw(&self.replay.data.runtime_snapshot).unwrap_or_default()
    }

    /// `ReplayManager::BeginStage` record branch: start a fresh stage frame
    /// list with the current score/RNG state snapshot.
    pub fn begin_record_stage(
        &mut self,
        score: &GameScoreState,
        seed: u16,
        stage_index: i32,
        new_game_session: bool,
    ) {
        if self.mode != ReplayMode::Record {
            return;
        }
        let mut header = StageHeader::default();
        header.stage_index = stage_index as i16;
        header.seed = seed;
        header.score = score.score as u32;
        header.power = score.power as u16;
        header.faith = score.faith as u32;
        header.timer = score.timer.current as u32;
        header.unknown_01c = score.lives as u32;
        header.rank = score.rank as u32;
        header.unknown_1b8 = score.rank_reset_counter as u32;
        header.unknown_024 = 0;
        header.unknown_028 = 0;
        let v1b4 = u32::from_le_bytes([
            score.unknown44[12],
            score.unknown44[13],
            score.unknown44[14],
            score.unknown44[15],
        ]);
        header.unknown_1b4 = v1b4;
        self.replay.data.unknown_060 = v1b4;
        header.flags_1c0 = (header.flags_1c0 & !1) | u32::from(new_game_session);
        self.replay.data.character = score.character;
        self.replay.data.shot_type = score.shot_type;
        self.replay.data.difficulty = score.difficulty;
        let stage = Stage {
            header,
            records: Vec::new(),
            fps: Vec::new(),
        };
        self.replay.stages.push(stage);
        self.active_stage = Some(self.replay.stages.len() - 1);
        self.record_cursor = 0;
        self.fps_cursor = 0;
        self.replay_fps = 0;
        self.frame_counter = 0;
        self.finished = false;
    }

    /// `ReplayAppendRecord`: append one input-frame record.
    pub fn append_record(&mut self, input: u16, auxiliary_input: u16, input_flags: u16) {
        if self.mode != ReplayMode::Record {
            return;
        }
        let Some(index) = self.active_stage else {
            return;
        };
        let Some(stage) = self.replay.stages.get_mut(index) else {
            return;
        };
        stage.records.push(Record {
            input,
            auxiliary_input,
            input_flags,
        });
        self.record_cursor = stage.records.len();
    }

    pub fn append_fps_sample(&mut self, fps: u8) {
        if self.mode != ReplayMode::Record {
            return;
        }
        if let Some(index) = self.active_stage
            && let Some(stage) = self.replay.stages.get_mut(index)
        {
            stage.fps.push(fps);
        }
    }

    /// `ReplayManager::BeginStage` playback branch: restore stage header
    /// score/RNG state and position the record cursor at the first frame.
    pub fn begin_playback_stage(
        &mut self,
        stage_index: i32,
        score: &mut GameScoreState,
        rng: &mut Rng,
    ) -> bool {
        let Some(index) = self
            .replay
            .stages
            .iter()
            .position(|stage| i32::from(stage.header.stage_index) == stage_index)
        else {
            return false;
        };
        let stage = &self.replay.stages[index];
        score.character = self.replay.data.character;
        score.shot_type = self.replay.data.shot_type;
        score.difficulty = self.replay.data.difficulty;
        score.score = stage.header.score as i32;
        score.power = stage.header.power as i16;
        score.set_faith(stage.header.faith as i32 * 10);
        score.set_timer_current(stage.header.timer as i32);
        score.lives = stage.header.unknown_01c as i32;
        score.rank = stage.header.rank as i32;
        score.rank_reset_counter = stage.header.unknown_1b8 as i32;
        let bytes = stage.header.unknown_1b4.to_le_bytes();
        score.unknown44[12..16].copy_from_slice(&bytes);
        rng.seed = stage.header.seed;
        rng.generation_count = 0;
        self.active_stage = Some(index);
        self.record_cursor = 0;
        self.fps_cursor = 0;
        self.replay_fps = 0;
        self.frame_counter = 0;
        self.finished = false;
        true
    }

    pub fn active_stage_header(&self) -> Option<&StageHeader> {
        let index = self.active_stage?;
        self.replay.stages.get(index).map(|stage| &stage.header)
    }

    /// Capture the recording player's position/history/option pairs into the
    /// active stage header (`ReplayManager::BeginStage` record path).
    pub fn capture_record_player(&mut self, player: &Player) {
        if self.mode != ReplayMode::Record {
            return;
        }
        let Some(index) = self.active_stage else {
            return;
        };
        let Some(stage) = self.replay.stages.get_mut(index) else {
            return;
        };
        let header = &mut stage.header;
        header.unknown_024 = player.position_x as u32;
        header.unknown_028 = player.position_y as u32;
        for (i, pair) in player.replay_position_history.iter().enumerate() {
            let off = i * 8;
            header.runtime_snapshot[off..off + 4].copy_from_slice(&pair.x.to_le_bytes());
            header.runtime_snapshot[off + 4..off + 8].copy_from_slice(&pair.y.to_le_bytes());
        }
        for (group_index, group) in header.runtime_pairs.iter_mut().enumerate() {
            for (option_index, runtime_pair) in group.iter_mut().enumerate() {
                let pair = &player.options[option_index];
                let value = match group_index {
                    0 => pair.replay_pair0,
                    1 => pair.replay_pair1,
                    2 => pair.replay_pair2,
                    _ => pair.replay_pair3,
                };
                runtime_pair.first = value.x as u32;
                runtime_pair.second = value.y as u32;
            }
        }
        header.unknown_1bc = player.option_mode as u32;
    }

    /// Restore the playback player from the active stage header
    /// (`ReplayRestoreStagePosition` + `RebuildPlayerOptions` + pair restore).
    pub fn restore_player_from_active_stage(
        &self,
        player: &mut Player,
        anm: &mut AnmManager,
        power: i16,
        shot_slot: usize,
    ) -> bool {
        let Some(header) = self.active_stage_header() else {
            return false;
        };
        player.position_x = header.unknown_024 as i32;
        player.position_y = header.unknown_028 as i32;
        player.draw_position.x = player.position_x as f32 * 0.01;
        player.draw_position.y = player.position_y as f32 * 0.01;
        player.draw_position.z = 0.0;
        player.saved_draw_position = player.draw_position;
        for option in &mut player.options {
            option.reset_flag = 1;
        }
        for (i, pair) in player.replay_position_history.iter_mut().enumerate() {
            let off = i * 8;
            let x = i32::from_le_bytes([
                header.runtime_snapshot[off],
                header.runtime_snapshot[off + 1],
                header.runtime_snapshot[off + 2],
                header.runtime_snapshot[off + 3],
            ]);
            let y = i32::from_le_bytes([
                header.runtime_snapshot[off + 4],
                header.runtime_snapshot[off + 5],
                header.runtime_snapshot[off + 6],
                header.runtime_snapshot[off + 7],
            ]);
            *pair = PositionPair::new(x, y);
        }
        player.option_mode = header.unknown_1bc as i32;
        player.rebuild_options(anm, power);
        for i in 0..4 {
            let pair0 = PositionPair::new(
                header.runtime_pairs[0][i].first as i32,
                header.runtime_pairs[0][i].second as i32,
            );
            let pair1 = PositionPair::new(
                header.runtime_pairs[1][i].first as i32,
                header.runtime_pairs[1][i].second as i32,
            );
            let pair2 = PositionPair::new(
                header.runtime_pairs[2][i].first as i32,
                header.runtime_pairs[2][i].second as i32,
            );
            let mut pair3 = PositionPair::new(
                header.runtime_pairs[3][i].first as i32,
                header.runtime_pairs[3][i].second as i32,
            );
            if shot_slot == 5 {
                pair3 = pair0;
            }
            player.options[i].replay_pair0 = pair0;
            player.options[i].replay_pair1 = pair1;
            player.options[i].replay_pair2 = pair2;
            player.options[i].replay_pair3 = pair3;
            player.options[i].reset_flag = 0;
        }
        true
    }

    /// Read the next playback input record. Returns `Some(input)` for each
    /// recorded frame and `None` once the stage stream is exhausted.
    pub fn next_playback_input(&mut self) -> Option<u16> {
        if self.mode != ReplayMode::Playback {
            return None;
        }
        let index = self.active_stage?;
        let stage = self.replay.stages.get(index)?;
        if self.record_cursor >= stage.records.len() {
            self.finished = true;
            return None;
        }
        let input = stage.records[self.record_cursor].input;
        self.record_cursor += 1;
        Some(input)
    }

    pub fn next_playback_record(&mut self) -> Option<Record> {
        if self.mode != ReplayMode::Playback {
            return None;
        }
        let frame = self.frame_counter;
        self.frame_counter = self.frame_counter.wrapping_add(1);
        let index = self.active_stage?;
        let stage = self.replay.stages.get(index)?;
        if let Some(record) = stage.records.get(self.record_cursor).copied() {
            self.replay_fps = stage.fps.get(self.fps_cursor).copied().unwrap_or(0);
            if self.fps_cursor < stage.fps.len() && frame % 30 == 0 {
                self.fps_cursor += 1;
            }
            self.record_cursor += 1;
            Some(record)
        } else {
            // The native playback branch zeroes the input/auxiliary masks when
            // the stream is exhausted but leaves `replayFps` at its last value.
            self.finished = true;
            None
        }
    }

    /// `ReplayPlaybackFrameControlCallback` / `ControlPlaybackFrames`: when
    /// skip (0x100) is held during playback and the replay frame counter is
    /// not a multiple of four, the calc chain restarts (return 6). The
    /// runtime flag gate (bit 4) and null `g_ReplayRuntime` disable restarts.
    pub fn playback_frame_control(
        &self,
        current_input: u16,
        runtime_present: bool,
        runtime_flags: u32,
    ) -> i32 {
        if !runtime_present || runtime_flags & 4 != 0 {
            return 1;
        }
        if self.mode == ReplayMode::Playback
            && current_input & crate::core::input::SKIP != 0
            && self.frame_counter % 4 != 0
        {
            6
        } else {
            1
        }
    }

    pub fn replay_fps(&self) -> u8 {
        self.replay_fps
    }

    pub fn frame_counter(&self) -> i32 {
        self.frame_counter
    }

    pub fn stage_fps(&self) -> Option<&[u8]> {
        let index = self.active_stage?;
        self.replay.stages.get(index).map(|stage| stage.fps.as_slice())
    }

    pub fn save(&self) -> Result<Vec<u8>, ReplayError> {
        self.replay.save()
    }

    pub fn stage_count(&self) -> usize {
        self.replay.stages.len()
    }

    pub fn record_count(&self) -> usize {
        self.active_stage
            .and_then(|index| self.replay.stages.get(index))
            .map_or(0, |stage| stage.records.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::replay::Replay as WireReplay;

    #[test]
    fn record_and_playback_roundtrip_runtime_configuration_snapshot() {
        let mut config = Config::default();
        config.bgm_volume = 42;
        config.sfx_volume = 24;
        config.frameskip = 2;
        config.options = 0x1234_5678;
        let mut replay = ReplayRuntime::new_record("config", 1, 2, 3);
        replay.record_configuration(&config);
        let raw = replay.save().expect("save replay");
        let playback = ReplayRuntime::new_playback(&raw).expect("parse playback");
        assert_eq!(playback.restore_configuration(), config);

        // Raw snapshot restore keeps invalid cfg ranges instead of applying
        // th10.cfg load validation.
        let mut raw_config = config.to_bytes();
        raw_config[0x1a] = 9;
        let mut raw_replay = ReplayRuntime::new_record("raw", 0, 0, 0);
        raw_replay.replay.data.runtime_snapshot = raw_config;
        assert_eq!(raw_replay.restore_configuration().color_mode, 9);
    }

    #[test]
    fn record_roundtrip_preserves_header_and_frames() {
        let mut score = GameScoreState {
            score: 123_450,
            power: 75,
            faith: 12_000,
            rank: 123,
            lives: 4,
            rank_reset_counter: 55,
            character: 1,
            shot_type: 2,
            difficulty: 3,
            unknown38: 9,
            ..GameScoreState::default()
        };
        score.timer.set_current(456);
        score.unknown44[12..16].copy_from_slice(&777u32.to_le_bytes());
        let mut runtime = ReplayRuntime::new_record("RUN", 1, 2, 3);
        runtime.begin_record_stage(&score, 0xbeef, 1, true);
        runtime.append_record(0x0011, 0, 0);
        runtime.append_record(0x0001, 2, 3);
        runtime.append_fps_sample(60);
        runtime.append_fps_sample(59);
        let bytes = runtime.save().expect("unexpected unwrap");
        let parsed = WireReplay::parse(&bytes).expect("unexpected unwrap");
        assert_eq!(parsed.data.name_string(), "RUN     ");
        assert_eq!(parsed.data.character, 1);
        assert_eq!(parsed.data.shot_type, 2);
        assert_eq!(parsed.data.difficulty, 3);
        assert_eq!(parsed.stages.len(), 1);
        let stage = &parsed.stages[0];
        assert_eq!(stage.header.stage_index, 1);
        assert_eq!(stage.header.seed, 0xbeef);
        assert_eq!(stage.header.score, 123_450);
        assert_eq!(stage.header.power, 75);
        assert_eq!(stage.header.faith, 12_000);
        assert_eq!(stage.header.timer, 456);
        assert_eq!(stage.header.rank, 123);
        assert_eq!(stage.header.unknown_01c, 4);
        assert_eq!(stage.header.unknown_1b8, 55);
        assert_eq!(stage.header.unknown_1b4, 777);
        assert_eq!(stage.header.flags_1c0 & 1, 1);
        assert_eq!(
            stage.records,
            vec![
                Record {
                    input: 0x0011,
                    auxiliary_input: 0,
                    input_flags: 0
                },
                Record {
                    input: 0x0001,
                    auxiliary_input: 2,
                    input_flags: 3
                }
            ]
        );
        assert_eq!(stage.fps, vec![60, 59]);
    }

    #[test]
    fn playback_restores_state_and_streams_records() {
        let mut score = GameScoreState {
            score: 500,
            power: 30,
            faith: 8000,
            rank: 50,
            lives: 4,
            rank_reset_counter: 55,
            character: 1,
            shot_type: 0,
            difficulty: 2,
            ..GameScoreState::default()
        };
        score.timer.set_current(77);
        let mut runtime = ReplayRuntime::new_record("PLAY", 1, 0, 2);
        runtime.begin_record_stage(&score, 0x4242, 2, true);
        runtime.append_record(0x0011, 0, 0);
        runtime.append_record(0x0042, 1, 2);
        let bytes = runtime.save().expect("unexpected unwrap");
        let mut playback = ReplayRuntime::new_playback(&bytes).expect("unexpected unwrap");
        let mut target = GameScoreState::default();
        let mut rng = Rng::seeded(0);
        assert!(playback.begin_playback_stage(2, &mut target, &mut rng));
        assert_eq!(target.character, 1);
        assert_eq!(target.shot_type, 0);
        assert_eq!(target.difficulty, 2);
        assert_eq!(target.score, 500);
        assert_eq!(target.power, 30);
        assert_eq!(target.faith, 8000);
        assert_eq!(target.timer.current, 77);
        assert_eq!(target.rank, 50);
        assert_eq!(target.lives, 4);
        assert_eq!(target.rank_reset_counter, 55);
        assert_eq!(rng.seed, 0x4242);
        assert_eq!(rng.generation_count, 0);
        assert_eq!(playback.next_playback_input(), Some(0x0011));
        assert_eq!(playback.next_playback_record().map(|r| r.input), Some(0x0042));
        assert_eq!(playback.next_playback_input(), None);
        assert!(playback.finished);
        assert!(!playback.begin_playback_stage(9, &mut target, &mut rng));
    }

    #[test]
    fn playback_fps_cursor_follows_frame_counter() {
        let score = GameScoreState::default();
        let mut runtime = ReplayRuntime::new_record("FPS", 0, 0, 1);
        runtime.begin_record_stage(&score, 1, 1, true);
        runtime.append_record(1, 0, 0);
        runtime.append_record(2, 0, 0);
        runtime.append_fps_sample(60);
        runtime.append_fps_sample(59);
        let bytes = runtime.save().expect("unexpected unwrap");
        let mut playback = ReplayRuntime::new_playback(&bytes).expect("unexpected unwrap");
        let mut target = GameScoreState::default();
        let mut rng = Rng::seeded(0);
        assert!(playback.begin_playback_stage(1, &mut target, &mut rng));
        assert_eq!(playback.replay_fps(), 0);
        assert_eq!(playback.next_playback_record().map(|r| r.input), Some(1));
        // Frame 0 reads fps[0] and advances the cursor (frameCounter % 30 == 0).
        assert_eq!(playback.replay_fps(), 60);
        assert_eq!(playback.frame_counter(), 1);
        assert_eq!(playback.next_playback_record().map(|r| r.input), Some(2));
        assert_eq!(playback.replay_fps(), 59);
        // Exhausted records feed zero inputs for the masks but retain the last
        // displayed replay FPS.
        assert_eq!(playback.next_playback_record().map(|r| r.input), None);
        assert_eq!(playback.replay_fps(), 59);
        assert_eq!(playback.frame_counter(), 3);
        assert!(playback.finished);
    }

    #[test]
    fn playback_skip_restarts_chain_only_three_of_four_frames() {
        let score = GameScoreState::default();
        let mut runtime = ReplayRuntime::new_record("SKIP", 0, 0, 1);
        runtime.begin_record_stage(&score, 1, 1, true);
        runtime.append_record(1, 0, 0);
        let bytes = runtime.save().expect("unexpected unwrap");
        let mut playback = ReplayRuntime::new_playback(&bytes).expect("unexpected unwrap");
        let mut target = GameScoreState::default();
        let mut rng = Rng::seeded(0);
        assert!(playback.begin_playback_stage(1, &mut target, &mut rng));
        // frameCounter 0..3 without skip never restarts.
        assert_eq!(playback.playback_frame_control(0, true, 0), 1);
        playback.next_playback_record();
        assert_eq!(playback.playback_frame_control(0x100, true, 0), 6);
        playback.next_playback_record();
        assert_eq!(playback.playback_frame_control(0x100, true, 0), 6);
        playback.next_playback_record();
        assert_eq!(playback.playback_frame_control(0x100, true, 0), 6);
        playback.next_playback_record();
        assert_eq!(playback.frame_counter(), 4);
        assert_eq!(playback.playback_frame_control(0x100, true, 0), 1);
        // Runtime flag bit 4 or a missing runtime disables the restart.
        assert_eq!(playback.playback_frame_control(0x100, true, 4), 1);
        playback.frame_counter = 1;
        assert_eq!(playback.playback_frame_control(0x100, false, 0), 1);
    }

    #[test]
    fn invalid_replay_parse_fails() {
        assert!(ReplayRuntime::new_load(&[0u8; 16]).is_err());
    }
}
