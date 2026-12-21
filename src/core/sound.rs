//! TH10 sound-effect queue (`EnemySoundQueue.hpp`, `Sound.cpp`).
//!
//! The original global `SoundPlayerView` carries a 12-slot effect queue at
//! offset 0x620. Requests with the same effect id accumulate up to 128 pan
//! samples; the periodic/update flush averages the samples, looks up the
//! effect's source sample/volume/lifetime definition and starts that voice.
//! `QueueSoundCue` quantizes world X to DirectSound pan units
//! (`positionX * 5.2083335`).

pub const SOUND_DEFINITION_COUNT: usize = 47;
pub const SOUND_QUEUE_SLOTS: usize = 12;
pub const SOUND_QUEUE_SAMPLES: usize = 128;
pub const SOUND_PAN_SCALE: f32 = 5.208_333_5;

/// `SoundPlayerCommandOpcode` in `Sound.cpp` (`commandQueue` switch).
pub const SOUND_COMMAND_NONE: i32 = 0;
pub const SOUND_COMMAND_PRELOAD_BGM: i32 = 1;
pub const SOUND_COMMAND_LOAD_BGM: i32 = 2;
pub const SOUND_COMMAND_STOP_BGM: i32 = 3;
pub const SOUND_COMMAND_RELEASE_BGM: i32 = 4;
pub const SOUND_COMMAND_FADE_BGM: i32 = 5;
pub const SOUND_COMMAND_PAUSE_BGM: i32 = 6;
pub const SOUND_COMMAND_UNPAUSE_BGM: i32 = 7;
pub const SOUND_COMMAND_SET_BGM_VOLUME: i32 = 8;

/// Only slots 0..30 are usable (`SoundPlayerView::QueueCommand` stops before
/// index 31); commands are drained in FIFO order.
pub const SOUND_COMMAND_CAPACITY: usize = 31;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundCommand {
    pub path: String,
    pub opcode: i32,
    pub argument: i32,
    pub step: i32,
}

/// Fixed-capacity command queue (`SoundPlayerView::commandQueue` at 0x1f88).
#[derive(Clone, Debug, Default)]
pub struct SoundCommandQueue {
    commands: Vec<SoundCommand>,
}

impl SoundCommandQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// `QueueCommand` returns silently when all 31 usable slots are full.
    pub fn queue(&mut self, path: &str, opcode: i32, argument: i32) -> bool {
        if self.commands.len() >= SOUND_COMMAND_CAPACITY {
            return false;
        }
        self.commands.push(SoundCommand {
            path: path.to_owned(),
            opcode,
            argument,
            step: 0,
        });
        true
    }

    /// Detaches all pending commands in queue order for `ProcessQueues`.
    pub fn take_commands(&mut self) -> Vec<SoundCommand> {
        std::mem::take(&mut self.commands)
    }
}

/// `FrontEndLoadMusic` extension rewrite: the original overwrites the three
/// bytes after the last dot with `wav`.
pub fn wav_music_path(path: &str) -> String {
    match path.rfind('.') {
        Some(dot) => {
            let mut out = path[..=dot].to_owned();
            out.push_str("wav");
            out
        }
        None => {
            let mut out = path.to_owned();
            out.push_str(".wav");
            out
        }
    }
}

/// `FrontEndPlayMusic`: optionally release the current loaded track (when
/// `g_FrontEndSupervisorFlags & 0x10` is set) before loading the given slot.
pub fn queue_front_end_play_music(
    queue: &mut SoundCommandQueue,
    supervisor_flags: u32,
    slot: i32,
) {
    if supervisor_flags & 0x10 != 0 {
        queue.queue("dummy", SOUND_COMMAND_RELEASE_BGM, 0);
    }
    queue.queue("dummy", SOUND_COMMAND_LOAD_BGM, slot);
}

/// `GameQueueScaledSoundCommand` (FrontEnd.cpp 0x420C30): magnitudes are
/// divided by the game speed only in the divergent `0 < speed <= 1` branch.
pub fn scaled_sound_fade_argument(magnitude: f32, game_speed: f32) -> i32 {
    let value: f64 = if game_speed == 0.0 || game_speed > 1.0 {
        f64::from(magnitude)
    } else {
        f64::from(magnitude) / f64::from(game_speed)
    };
    value as i32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundDefinition {
    pub source: i32,
    pub volume: i16,
    pub lifetime: i16,
}

/// Exact `g_SoundCueMetadata` / recovered sound definitions table.
pub const SOUND_DEFINITIONS: [SoundDefinition; SOUND_DEFINITION_COUNT] = [
    SoundDefinition { source: 0, volume: -1900, lifetime: 0 },
    SoundDefinition { source: 0, volume: -2100, lifetime: 0 },
    SoundDefinition { source: 1, volume: -1200, lifetime: 5 },
    SoundDefinition { source: 1, volume: -1500, lifetime: 5 },
    SoundDefinition { source: 2, volume: -1100, lifetime: 100 },
    SoundDefinition { source: 3, volume: -700, lifetime: 100 },
    SoundDefinition { source: 4, volume: -700, lifetime: 100 },
    SoundDefinition { source: 5, volume: -1900, lifetime: 50 },
    SoundDefinition { source: 6, volume: -2200, lifetime: 50 },
    SoundDefinition { source: 7, volume: -2400, lifetime: 50 },
    SoundDefinition { source: 8, volume: -500, lifetime: 100 },
    SoundDefinition { source: 9, volume: -400, lifetime: 100 },
    SoundDefinition { source: 10, volume: -800, lifetime: 10 },
    SoundDefinition { source: 11, volume: -1500, lifetime: 10 },
    SoundDefinition { source: 12, volume: -1000, lifetime: 100 },
    SoundDefinition { source: 5, volume: -1100, lifetime: 50 },
    SoundDefinition { source: 13, volume: -1300, lifetime: 50 },
    SoundDefinition { source: 14, volume: -1400, lifetime: 50 },
    SoundDefinition { source: 15, volume: -900, lifetime: 100 },
    SoundDefinition { source: 16, volume: -880, lifetime: 0 },
    SoundDefinition { source: 17, volume: -1500, lifetime: 0 },
    SoundDefinition { source: 5, volume: -300, lifetime: 20 },
    SoundDefinition { source: 6, volume: -1800, lifetime: 20 },
    SoundDefinition { source: 7, volume: -1800, lifetime: 20 },
    SoundDefinition { source: 18, volume: -1100, lifetime: 50 },
    SoundDefinition { source: 19, volume: -1300, lifetime: 50 },
    SoundDefinition { source: 20, volume: -1500, lifetime: 50 },
    SoundDefinition { source: 21, volume: -500, lifetime: 100 },
    SoundDefinition { source: 22, volume: -1100, lifetime: 20 },
    SoundDefinition { source: 23, volume: -800, lifetime: 90 },
    SoundDefinition { source: 22, volume: -1200, lifetime: 20 },
    SoundDefinition { source: 18, volume: -500, lifetime: 50 },
    SoundDefinition { source: 24, volume: -800, lifetime: 100 },
    SoundDefinition { source: 25, volume: -800, lifetime: 100 },
    SoundDefinition { source: 26, volume: -800, lifetime: 100 },
    SoundDefinition { source: 27, volume: -500, lifetime: 0 },
    SoundDefinition { source: 28, volume: -300, lifetime: 100 },
    SoundDefinition { source: 29, volume: 0, lifetime: 100 },
    SoundDefinition { source: 30, volume: 0, lifetime: 100 },
    SoundDefinition { source: 30, volume: -600, lifetime: 100 },
    SoundDefinition { source: 8, volume: -300, lifetime: 100 },
    SoundDefinition { source: 31, volume: -300, lifetime: 100 },
    SoundDefinition { source: 32, volume: -300, lifetime: 100 },
    SoundDefinition { source: 33, volume: -300, lifetime: 100 },
    SoundDefinition { source: 34, volume: -100, lifetime: 100 },
    SoundDefinition { source: 35, volume: 0, lifetime: 100 },
    SoundDefinition { source: 36, volume: -800, lifetime: 50 },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuedEffect {
    pub source: usize,
    pub pan: i32,
    pub volume: i32,
}

pub struct SoundQueue {
    pub pending_effects: [i32; SOUND_QUEUE_SLOTS],
    pub sample_counts: [i32; SOUND_QUEUE_SLOTS],
    pub pan_values: [[i32; SOUND_QUEUE_SAMPLES]; SOUND_QUEUE_SLOTS],
    pub effect_lifetimes: [i32; 128],
}

impl Default for SoundQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl SoundQueue {
    pub fn new() -> Self {
        Self {
            pending_effects: [-1; SOUND_QUEUE_SLOTS],
            sample_counts: [0; SOUND_QUEUE_SLOTS],
            pan_values: [[0; SOUND_QUEUE_SAMPLES]; SOUND_QUEUE_SLOTS],
            effect_lifetimes: [0; 128],
        }
    }

    pub fn clear(&mut self) {
        self.pending_effects = [-1; SOUND_QUEUE_SLOTS];
        self.sample_counts = [0; SOUND_QUEUE_SLOTS];
    }

    /// `EnemySoundQueueView::QueueSoundSample` (0x40E?): `pan` is the raw
    /// sample value (normally 0 for centered samples).
    pub fn queue_effect(&mut self, effect: i32, pan: i32) {
        if effect < 0 || effect as usize >= SOUND_DEFINITION_COUNT {
            return;
        }
        let lifetime = i32::from(SOUND_DEFINITIONS[effect as usize].lifetime);
        for slot in 0..SOUND_QUEUE_SLOTS {
            if self.pending_effects[slot] < 0 {
                self.pending_effects[slot] = effect;
                self.effect_lifetimes[effect as usize] = lifetime;
                self.pan_values[slot][0] = pan;
                self.sample_counts[slot] = 1;
                return;
            }
            if self.pending_effects[slot] == effect {
                let count = self.sample_counts[slot];
                if count >= SOUND_QUEUE_SAMPLES as i32 {
                    return;
                }
                if count >= 0 && (count as usize) < SOUND_QUEUE_SAMPLES {
                    self.pan_values[slot][count as usize] = pan;
                }
                self.sample_counts[slot] = count.wrapping_add(1);
                return;
            }
        }
    }

    /// `EnemySoundQueueView::QueueSoundCue` (0x40E?): world X is scaled and
    /// truncated to an integer pan sample.
    pub fn queue_cue(&mut self, cue: i32, position_x: f32) {
        let pan = (position_x * SOUND_PAN_SCALE) as i32;
        self.queue_effect(cue, pan);
    }

    /// `SoundPlayerView` flush loop: averages pan samples per slot, derives
    /// the configured volume and returns the voices to trigger.
    pub fn flush(&mut self, sfx_volume: i32) -> Vec<QueuedEffect> {
        let mut out = Vec::new();
        let scale = if sfx_volume != 0 {
            let remaining = 1.0f32 - sfx_volume as f32 * 0.01;
            1.0f32 - remaining * remaining * remaining
        } else {
            0.0
        };
        for slot in 0..SOUND_QUEUE_SLOTS {
            let effect = self.pending_effects[slot];
            if effect < 0 {
                break;
            }
            self.pending_effects[slot] = -1;
            let count = self.sample_counts[slot];
            if count < 0 {
                self.sample_counts[slot] = 0;
                continue;
            }
            let mut pan = 0i32;
            if count > 0 && effect >= 0 && (effect as usize) < SOUND_DEFINITION_COUNT {
                let samples = (count as usize).min(SOUND_QUEUE_SAMPLES);
                for sample in self.pan_values[slot].iter().take(samples) {
                    pan = pan.wrapping_add(*sample);
                }
                pan /= count;
            }
            self.sample_counts[slot] = 0;
            if effect >= 0 && (effect as usize) < SOUND_DEFINITION_COUNT {
                let definition = SOUND_DEFINITIONS[effect as usize];
                let volume = if sfx_volume != 0 {
                    ((f32::from(definition.volume) + 5000.0) * scale - 5000.0) as i32
                } else {
                    -10000
                };
                out.push(QueuedEffect {
                    source: definition.source as usize,
                    pan,
                    volume,
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_match_known_cues() {
        assert_eq!(SOUND_DEFINITIONS[4].source, 2);
        assert_eq!(SOUND_DEFINITIONS[4].volume, -1100);
        assert_eq!(SOUND_DEFINITIONS[4].lifetime, 100);
        assert_eq!(SOUND_DEFINITIONS[14].source, 12);
        assert_eq!(SOUND_DEFINITIONS[38].source, 30);
        assert_eq!(SOUND_DEFINITIONS[45].source, 35);
        assert_eq!(SOUND_DEFINITIONS[46].source, 36);
    }

    #[test]
    fn queue_batches_duplicate_effects_and_averages_pan() {
        let mut queue = SoundQueue::new();
        queue.queue_effect(4, 100);
        queue.queue_effect(4, 200);
        queue.queue_effect(3, -50);
        let played = queue.flush(100);
        assert_eq!(played.len(), 2);
        assert_eq!(
            played[0],
            QueuedEffect {
                source: 2,
                pan: 150,
                volume: -1100
            }
        );
        assert_eq!(played[1].source, 1);
        assert_eq!(played[1].pan, -50);
        assert_eq!(played[1].volume, -1500);
        // Queue is empty after flush.
        assert!(queue.flush(100).is_empty());
    }

    #[test]
    fn cue_pan_quantization_limits_and_volume_scaling() {
        let mut queue = SoundQueue::new();
        queue.queue_cue(4, 0.0);
        queue.queue_cue(4, 96.0);
        let played = queue.flush(100);
        assert_eq!(played[0].source, 2);
        assert_eq!(played[0].pan, 250);

        // More than 128 samples in one slot are rejected, and >12 effects drop.
        let mut queue = SoundQueue::new();
        for i in 0..200 {
            queue.queue_effect(0, i);
        }
        let played = queue.flush(100);
        assert_eq!(played.len(), 1);
        assert_eq!(played[0].pan, (0..128).sum::<i32>() / 128);
        for effect in 0..20 {
            queue.queue_effect(effect, 0);
        }
        assert_eq!(queue.flush(100).len(), 12);
        // Invalid cue ids are ignored.
        queue.queue_effect(99, 0);
        assert!(queue.flush(100).is_empty());
        // sfx volume 0 produces silence dB; 50% uses the cubic curve.
        queue.queue_effect(4, 0);
        assert_eq!(queue.flush(0)[0].volume, -10000);
        queue.queue_effect(4, 0);
        let volume = queue.flush(50)[0].volume;
        let expected = ((f32::from(SOUND_DEFINITIONS[4].volume) + 5000.0) * 0.875 - 5000.0) as i32;
        assert_eq!(volume, expected);
    }

    #[test]
    fn command_queue_preserves_order_paths_and_capacity() {
        let mut queue = SoundCommandQueue::new();
        assert!(queue.is_empty());
        assert!(queue.queue("bgm/th10_02.wav", SOUND_COMMAND_PRELOAD_BGM, 0));
        assert!(queue.queue("dummy", SOUND_COMMAND_LOAD_BGM, 0));
        assert_eq!(queue.len(), 2);
        let commands = queue.take_commands();
        assert!(queue.is_empty());
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].path, "bgm/th10_02.wav");
        assert_eq!(commands[0].opcode, SOUND_COMMAND_PRELOAD_BGM);
        assert_eq!(commands[0].step, 0);
        assert_eq!(commands[1].path, "dummy");
        assert_eq!(commands[1].opcode, SOUND_COMMAND_LOAD_BGM);

        for _ in 0..SOUND_COMMAND_CAPACITY {
            assert!(queue.queue("", SOUND_COMMAND_FADE_BGM, 6));
        }
        assert!(!queue.queue("", SOUND_COMMAND_FADE_BGM, 6));
        assert_eq!(queue.len(), SOUND_COMMAND_CAPACITY);
    }

    #[test]
    fn play_music_queues_conditional_release_and_load_slot() {
        let mut queue = SoundCommandQueue::new();
        queue_front_end_play_music(&mut queue, 0, 1);
        let commands = queue.take_commands();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].opcode, SOUND_COMMAND_LOAD_BGM);
        assert_eq!(commands[0].argument, 1);
        assert_eq!(commands[0].path, "dummy");

        queue_front_end_play_music(&mut queue, 0x10, 0);
        let commands = queue.take_commands();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].opcode, SOUND_COMMAND_RELEASE_BGM);
        assert_eq!(commands[1].opcode, SOUND_COMMAND_LOAD_BGM);
        assert_eq!(commands[1].argument, 0);
    }

    #[test]
    fn front_end_load_music_rewrites_extension_to_wav() {
        assert_eq!(wav_music_path("bgm/th10_02.mid"), "bgm/th10_02.wav");
        assert_eq!(wav_music_path("bgm/th10_13.wav"), "bgm/th10_13.wav");
        assert_eq!(wav_music_path("title"), "title.wav");
    }

    #[test]
    fn scaled_sound_fade_argument_matches_speed_branches() {
        assert_eq!(scaled_sound_fade_argument(6.0, 1.0), 6);
        assert_eq!(scaled_sound_fade_argument(6.0, 0.5), 12);
        assert_eq!(scaled_sound_fade_argument(3.0, 2.0), 3);
        assert_eq!(scaled_sound_fade_argument(3.0, 0.0), 3);
        assert_eq!(scaled_sound_fade_argument(2.0, 0.3), 6);
    }
}
