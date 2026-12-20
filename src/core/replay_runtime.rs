//! TH10 replay runtime (`ReplayManager.cpp` record/playback stage
//! lifecycle and frame records), layered over the pure wire format in
//! [`crate::formats::replay`].

use crate::core::game_state::GameScoreState;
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
    pub finished: bool,
}

impl ReplayRuntime {
    pub fn new_load(raw: &[u8]) -> Result<Self, ReplayError> {
        Ok(Self {
            mode: ReplayMode::LoadOnly,
            replay: Replay::parse(raw)?,
            active_stage: None,
            record_cursor: 0,
            finished: false,
        })
    }

    pub fn new_record(name: &str, character: i32, shot_type: i32, difficulty: i32) -> Self {
        Self {
            mode: ReplayMode::Record,
            replay: new_record_replay(name, character, shot_type, difficulty),
            active_stage: None,
            record_cursor: 0,
            finished: false,
        }
    }

    pub fn new_playback(raw: &[u8]) -> Result<Self, ReplayError> {
        let mut runtime = Self::new_load(raw)?;
        runtime.mode = ReplayMode::Playback;
        Ok(runtime)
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
        header.unknown_01c = score.unknown38 as u32;
        header.rank = score.rank as u32;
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
        score.unknown38 = stage.header.unknown_01c as i32;
        score.rank = stage.header.rank as i32;
        let bytes = stage.header.unknown_1b4.to_le_bytes();
        score.unknown44[12..16].copy_from_slice(&bytes);
        rng.seed = stage.header.seed;
        rng.generation_count = 0;
        self.active_stage = Some(index);
        self.record_cursor = 0;
        self.finished = false;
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
        let index = self.active_stage?;
        let stage = self.replay.stages.get(index)?;
        let record = stage.records.get(self.record_cursor).copied()?;
        self.record_cursor += 1;
        Some(record)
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
    fn record_roundtrip_preserves_header_and_frames() {
        let mut score = GameScoreState {
            score: 123_450,
            power: 75,
            faith: 12_000,
            rank: 123,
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
        let bytes = runtime.save().unwrap();
        let parsed = WireReplay::parse(&bytes).unwrap();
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
        let bytes = runtime.save().unwrap();
        let mut playback = ReplayRuntime::new_playback(&bytes).unwrap();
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
        assert_eq!(rng.seed, 0x4242);
        assert_eq!(rng.generation_count, 0);
        assert_eq!(playback.next_playback_input(), Some(0x0011));
        assert_eq!(playback.next_playback_record().map(|r| r.input), Some(0x0042));
        assert_eq!(playback.next_playback_input(), None);
        assert!(playback.finished);
        assert!(!playback.begin_playback_stage(9, &mut target, &mut rng));
    }

    #[test]
    fn invalid_replay_parse_fails() {
        assert!(ReplayRuntime::new_load(&[0u8; 16]).is_err());
    }
}
