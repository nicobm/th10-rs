//! TH10 player runtime (`Player.cpp`, `Player.hpp`, `PlayerCollision.cpp`).
//!
//! Ports the player position/movement/option/shot state machine and the
//! `.sht` descriptor emission/update paths. Rendering and VM lifetime effects
//! are routed through [`AnmManager`]; collision/damage and effects are next.

use crate::core::anm::{
    AnmVm, AnmManager, LoadedId, F_DRAW_ENABLED, F_USE_SECONDARY_COLOR, F_VISIBLE,
};
use crate::core::fmath;
use crate::core::bomb::BombController;
use crate::core::enemy::{EnemyGlobals, EnemyManager};
use crate::core::game_state::GameScoreState;
use crate::core::input::{BOMB, FOCUS, SHOT};
use crate::core::timer::{Timer, anm_game_speed, set_anm_game_speed};
use crate::core::types::{Color, Float3};
use crate::formats::sht::{PlayerOptionData, ShotDescriptor};

pub const PLAYER_OPTION_ACTIVE: i32 = 2;
pub const PLAYER_VM_LAYER: u32 = 15;
pub const PLAYER_OPTION_PRIMARY_SCRIPT_0: i32 = 0x11;
pub const PLAYER_OPTION_PRIMARY_SCRIPT_1: i32 = 0x12;
pub const PLAYER_OPTION_PRIMARY_SCRIPT_2: i32 = 0x13;
pub const PLAYER_OPTION_SECONDARY_SCRIPT_0: i32 = 0x14;
pub const PLAYER_OPTION_SECONDARY_SCRIPT_1: i32 = 0x15;
pub const PLAYER_OPTION_SECONDARY_SCRIPT_2: i32 = 0x16;

pub const PLAYER_DIRECTION_NONE: i32 = 0;
pub const PLAYER_DIRECTION_UP: i32 = 1;
pub const PLAYER_DIRECTION_DOWN: i32 = 2;
pub const PLAYER_DIRECTION_LEFT: i32 = 3;
pub const PLAYER_DIRECTION_RIGHT: i32 = 4;
pub const PLAYER_DIRECTION_UP_LEFT: i32 = 5;
pub const PLAYER_DIRECTION_UP_RIGHT: i32 = 6;
pub const PLAYER_DIRECTION_DOWN_LEFT: i32 = 7;
pub const PLAYER_DIRECTION_DOWN_RIGHT: i32 = 8;

pub const PLAYER_SHOT_INACTIVE: i32 = 0;
pub const PLAYER_SHOT_ACTIVE: i32 = 1;
pub const PLAYER_SHOT_HIT_TRANSITION: i32 = 2;
pub const PLAYER_SHOT_TYPE_3: u8 = 3;
pub const PLAYER_SHOT_POLAR_MOTION: u32 = 1;

pub const PLAYER_SHOT_SPAWN_ACQUIRE_TARGET: u32 = 1;
pub const PLAYER_SHOT_UPDATE_TRACK_ENEMY: u32 = 1;
pub const PLAYER_SHOT_UPDATE_SET_OPTION_ORIGIN: u32 = 2;

pub const PLAYER_MAIN_VM_MOVE_LEFT: i32 = 1;
pub const PLAYER_MAIN_VM_STOP_LEFT: i32 = 2;
pub const PLAYER_MAIN_VM_MOVE_RIGHT: i32 = 3;
pub const PLAYER_MAIN_VM_STOP_RIGHT: i32 = 4;

pub const PLAYER_SHOT_MIN_X: f32 = -192.0;
pub const PLAYER_SHOT_MAX_X: f32 = 192.0;
pub const PLAYER_SHOT_MIN_Y: f32 = 0.0;
pub const PLAYER_SHOT_MAX_Y: f32 = 448.0;

pub const PLAYER_OPTION_POSITION_BASE: [usize; 9] = [0, 0, 1, 3, 6, 10, 11, 13, 16];
pub const PLAYER_OPTION_COORDINATE_SCALE: f32 = 100.0;
pub const PLAYER_OPTION_VALUE_04: [f32; 2] = [2.0, 3.5];
pub const PLAYER_OPTION_VALUE_08: [f32; 2] = [5.0, 7.0];
pub const PLAYER_OPTION_VALUE_0C: [f32; 2] = [40.0, 48.0];
pub const PLAYER_EXTENT_2: [f32; 2] = [100.0, 118.0];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PositionPair {
    pub x: i32,
    pub y: i32,
}

impl PositionPair {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    pub fn sub(self, other: Self) -> Self {
        Self::new(self.x.wrapping_sub(other.x), self.y.wrapping_sub(other.y))
    }

    pub fn add(self, other: Self) -> Self {
        Self::new(self.x.wrapping_add(other.x), self.y.wrapping_add(other.y))
    }

    pub fn scale(self, scale: i32) -> Self {
        Self::new(self.x.wrapping_mul(scale), self.y.wrapping_mul(scale))
    }

    pub fn div(self, divisor: i32) -> Self {
        Self::new(self.x / divisor, self.y / divisor)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OptionCallback {
    None,
    Trail,
    Special,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerOptionRuntime {
    pub state: i32,
    pub replay_pair0: PositionPair,
    pub replay_pair1: PositionPair,
    pub replay_pair2: PositionPair,
    pub replay_pair3: PositionPair,
    pub primary_vm_id: u32,
    pub secondary_vm_id: u32,
    pub previous_mode: i32,
    pub option_index: i32,
    pub reset_flag: i32,
    pub callback: OptionCallback,
}

impl Default for PlayerOptionRuntime {
    fn default() -> Self {
        Self {
            state: 0,
            replay_pair0: PositionPair::default(),
            replay_pair1: PositionPair::default(),
            replay_pair2: PositionPair::default(),
            replay_pair3: PositionPair::default(),
            primary_vm_id: 0,
            secondary_vm_id: 0,
            previous_mode: 0,
            option_index: 0,
            reset_flag: 0,
            callback: OptionCallback::None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShotMotion {
    pub position: Float3,
    pub velocity: Float3,
    pub speed_or_angle_step: f32,
    pub angle: f32,
    pub polar_magnitude: f32,
    pub polar_magnitude_delta: f32,
    pub flags: u32,
}

impl ShotMotion {
    pub fn from_angle_magnitude(angle: f32, magnitude: f32) -> Float3 {
        Float3::new(fmath::cos_f(angle) * magnitude, fmath::sin_f(angle) * magnitude, 0.0)
    }

    pub fn advance(&mut self) {
        if self.flags & PLAYER_SHOT_POLAR_MOTION == 0 {
            let velocity = Self::from_angle_magnitude(self.angle, self.speed_or_angle_step);
            self.velocity = velocity;
            self.position.x += velocity.x;
            self.position.y += velocity.y;
            self.position.z += 0.0;
        } else {
            self.polar_magnitude += self.polar_magnitude_delta;
            self.angle = wrap_angle(self.speed_or_angle_step + self.angle);
            let polar = Self::from_angle_magnitude(self.angle, self.polar_magnitude);
            self.position.x = polar.x + self.velocity.x;
            self.position.y = polar.y + self.velocity.y;
            self.position.z = self.velocity.z;
        }
        self.position.x = fmath::floor_f(self.position.x * 100.0) * 0.01;
        self.position.y = fmath::floor_f(self.position.y * 100.0) * 0.01;
    }

    pub fn is_outside_playfield(&self, extent_x: f32, extent_y: f32) -> bool {
        let x = self.position.x;
        let y = self.position.y;
        !(x + extent_x > PLAYER_SHOT_MIN_X
            && x - extent_x < PLAYER_SHOT_MAX_X
            && y + extent_y > PLAYER_SHOT_MIN_Y
            && y - extent_y < PLAYER_SHOT_MAX_Y)
    }
}

fn shot_angle_difference(angle: f32, reference: f32) -> f32 {
    let difference = angle - reference;
    if difference > fmath::PI {
        return angle - (reference + fmath::TWO_PI);
    }
    if reference - angle > fmath::PI {
        return angle - (reference - fmath::TWO_PI);
    }
    difference
}

fn angle_between(from: Float3, to: Float3) -> f32 {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    if dx == 0.0 && dy == 0.0 {
        fmath::PI * 0.5
    } else {
        fmath::atan2_f(dy, dx)
    }
}

pub fn wrap_angle(mut angle: f32) -> f32 {
    let mut i = 0;
    while angle > fmath::PI {
        angle -= fmath::TWO_PI;
        if i > 32 {
            break;
        }
        i += 1;
    }
    while angle < -fmath::PI {
        angle += fmath::TWO_PI;
        if i > 32 {
            break;
        }
        i += 1;
    }
    angle
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerShotRuntime {
    pub timer: Timer,
    pub motion: ShotMotion,
    pub state: i32,
    pub primary_vm_id: u32,
    pub secondary_vm_id: u32,
    pub collided_this_frame: i32,
    pub collision_vm_transition_pending: i32,
    pub tracked_enemy: Option<u64>,
    pub descriptor: ShotDescriptor,
}

impl Default for PlayerShotRuntime {
    fn default() -> Self {
        Self {
            timer: Timer::new(),
            motion: ShotMotion::default(),
            state: PLAYER_SHOT_INACTIVE,
            primary_vm_id: 0,
            secondary_vm_id: 0,
            collided_this_frame: 0,
            collision_vm_transition_pending: 0,
            tracked_enemy: None,
            descriptor: ShotDescriptor {
                fire_interval: -1,
                ..ShotDescriptor::default()
            },
        }
    }
}

/// `PlayerEffectMotionView` (0x48 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlayerEffectMotion {
    pub velocity: Float3,
    pub angle: f32,
    pub angular_step: f32,
    pub timer_step: f32,
    pub timer_step_delta: f32,
    pub motion_flags: u32,
    pub timer: Timer,
    pub damage: i32,
    pub hit_accumulator: i32,
    pub hit_cap: i32,
    pub collision_interval: i32,
    pub active_flags: u32,
}

/// `PlayerEffectRowView` (0x6C bytes): field/option damage rows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlayerEffectRow {
    pub radius: f32,
    pub radius_delta: f32,
    pub angle: f32,
    pub angle_delta: f32,
    pub extent_x: f32,
    pub extent_y: f32,
    pub position: Float3,
    pub motion: PlayerEffectMotion,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    ItemSpawn {
        position: Float3,
        kind: i32,
        color: u32,
        angle: f32,
        magnitude: f32,
    },
    CancelBulletPattern {
        position: Float3,
        radius: f32,
        mode: i32,
        flags: i32,
    },
    CancelAllBullets {
        mode: i32,
    },
    CancelLaserPattern {
        position: Float3,
        radius: f32,
        mode: i32,
    },
    SoundSample(i32),
    SoundCue { cue: i32, position_x: f32 },
    PowerDisplay { value: i32, percent: i32 },
    InvalidateSpellBonus,
    GameOver,
    Caution {
        position: Float3,
    },
}

#[derive(Clone, Debug)]
pub struct Player {
    pub resource: Option<LoadedId>,
    pub draw_vm: AnmVm,
    pub draw_position: Float3,
    pub position_x: i32,
    pub position_y: i32,
    pub axis_speed_mode0: i32,
    pub axis_speed_mode1: i32,
    pub diagonal_speed_mode0: i32,
    pub diagonal_speed_mode1: i32,
    pub movement_delta_x: i32,
    pub movement_delta_y: i32,
    pub previous_horizontal_speed: i32,
    pub previous_vertical_speed: i32,
    pub movement_direction: i32,
    pub runtime_state: i32,
    pub option_data: PlayerOptionData,
    pub update_timer0: Timer,
    pub update_timer1: Timer,
    pub update_timer2: Timer,
    pub shots: Vec<PlayerShotRuntime>,
    pub mode_vm_id: u32,
    pub options: [PlayerOptionRuntime; 4],
    pub option_count: i32,
    pub shot_source_active: [i32; 4],
    pub option_transition_frames: i32,
    pub highlight_timer: Timer,
    pub replay_position_history: [PositionPair; 33],
    pub option_mode: i32,
    pub character: i32,
    pub shot_type: i32,
    pub extent0: Float3,
    pub extent1: Float3,
    pub extent2: Float3,
    pub tracked_enemy: Option<u64>,
    pub tracked_enemy_valid: bool,
    pub tracked_enemy_x: f32,
    pub saved_draw_position: Float3,
    pub effect_rows: [PlayerEffectRow; 33],
    /// `g_ReplayManager->mode` as read through `g_PlayerUpdateGate10`
    /// (`0` record, `1` playback, `2` load-only).
    pub replay_mode: i32,
    /// `g_PlayerDrawGate10->value60`: EnemyManager activeEnemyCount.
    pub active_enemy_count: i32,
    /// `g_PlayerDrawGate9EB8->value9EB8`: GuiView.message pointer != NULL.
    pub dialogue_active: bool,
    /// BulletManager `bullet_anm` used for the focus-mode VM (script 0x160).
    pub bullet_anm: Option<LoadedId>,
    pub auxiliary_gauge_span: i32,
    /// Script-viewer chain controls (`ScriptViewerSuspendPlayer` sets bit 1
    /// on both; `ResumeScriptViewerOwner` clears it).
    pub update_chain_flags: u32,
    pub draw_chain_flags: u32,
    pub events: Vec<PlayerEvent>,
}

impl Player {
    /// `PlayerInitialize` initial state (APIs that need an `AnmManager` use
    /// [`Self::attach_resource`]).
    pub fn new(
        option_data: PlayerOptionData,
        character: i32,
        shot_type: i32,
        power: i16,
    ) -> Self {
        let character_index = usize::from(character >= 1);
        let mut data = option_data;
        data.value_04 = PLAYER_OPTION_VALUE_04[character_index];
        data.value_08 = PLAYER_OPTION_VALUE_08[character_index];
        data.value_0c = PLAYER_OPTION_VALUE_0C[character_index];
        let axis_speed_mode0 = fmath::ftol(data.axis_speed_mode0 * 100.0);
        let axis_speed_mode1 = fmath::ftol(data.axis_speed_mode1 * 100.0);
        let diagonal_scale = fmath::sin_f(0.785_398_2);
        let diagonal_speed_mode0 = fmath::ftol(diagonal_scale * data.axis_speed_mode0 * 100.0);
        let diagonal_speed_mode1 = fmath::ftol(diagonal_scale * data.axis_speed_mode1 * 100.0);
        let mut player = Self {
            resource: None,
            draw_vm: AnmVm::default(),
            draw_position: Float3::new(0.0, 400.0, 0.0),
            position_x: 0,
            position_y: 40_000,
            axis_speed_mode0,
            axis_speed_mode1,
            diagonal_speed_mode0,
            diagonal_speed_mode1,
            movement_delta_x: 0,
            movement_delta_y: 0,
            previous_horizontal_speed: 0,
            previous_vertical_speed: 0,
            movement_direction: PLAYER_DIRECTION_NONE,
            runtime_state: 1,
            option_data: data,
            update_timer0: Timer::new(),
            update_timer1: Timer::new(),
            update_timer2: Timer::new(),
            shots: vec![PlayerShotRuntime::default(); 128],
            mode_vm_id: 0,
            options: std::array::from_fn(|_| PlayerOptionRuntime::default()),
            option_count: 0,
            shot_source_active: [0; 4],
            option_transition_frames: 30,
            highlight_timer: Timer::new(),
            replay_position_history: [PositionPair::new(0, 40_000); 33],
            option_mode: 0,
            character,
            shot_type,
            extent0: Float3::new(
                PLAYER_OPTION_VALUE_04[character_index] * 0.5,
                PLAYER_OPTION_VALUE_04[character_index] * 0.5,
                5.0,
            ),
            extent1: Float3::new(
                PLAYER_OPTION_VALUE_0C[character_index] * 0.5,
                PLAYER_OPTION_VALUE_0C[character_index] * 0.5,
                5.0,
            ),
            extent2: Float3::new(
                PLAYER_EXTENT_2[character_index] * 0.5,
                PLAYER_EXTENT_2[character_index] * 0.5,
                5.0,
            ),
            tracked_enemy: None,
            tracked_enemy_valid: false,
            tracked_enemy_x: 0.0,
            saved_draw_position: Float3::ZERO,
            effect_rows: [PlayerEffectRow::default(); 33],
            replay_mode: 0,
            active_enemy_count: 0,
            dialogue_active: false,
            bullet_anm: None,
            auxiliary_gauge_span: 0,
            update_chain_flags: 0,
            draw_chain_flags: 0,
            events: Vec::new(),
        };
        player.update_timer0.set_current(-1);
        player.update_timer0.previous = -2;
        player.update_timer0.subframe = -1.0;
        player.update_timer1.set_current(0);
        player.update_timer2.set_current(0);
        player.highlight_timer.set_current(120);
        let _ = power;
        player
    }

    pub fn attach_resource(&mut self, mgr: &mut AnmManager, loaded: LoadedId, power: i16) {
        self.resource = Some(loaded);
        self.draw_vm = AnmVm::default();
        mgr.initialize_vm_ref(&mut self.draw_vm, loaded, 0);
        self.rebuild_options(mgr, power);
    }

    pub fn has_resource(&self) -> bool {
        self.resource.is_some()
    }

    fn delete_vm(mgr: &mut AnmManager, id: &mut u32) {
        if *id != 0 {
            mgr.mark_for_deletion(*id);
        }
        *id = 0;
    }

    fn create_option_vm(mgr: &mut AnmManager, loaded: LoadedId, script: i32, variant: u32) -> u32 {
        match variant {
            2 => mgr.create_vm_variant2(loaded, script, PLAYER_VM_LAYER),
            _ => mgr.create_vm_variant0(loaded, script, PLAYER_VM_LAYER),
        }
    }

    fn option_position(
        data: &PlayerOptionData,
        offset: usize,
        option_count: usize,
        option_index: usize,
    ) -> PositionPair {
        let base = PLAYER_OPTION_POSITION_BASE
            .get(option_count)
            .copied()
            .unwrap_or(0);
        let index = base + option_index;
        let pos = if offset == 0x98 {
            data.option_positions_high.get(index)
        } else {
            data.option_positions_low.get(index)
        };
        match pos {
            Some(p) => PositionPair::new(
                fmath::ftol(PLAYER_OPTION_COORDINATE_SCALE * p.x),
                fmath::ftol(PLAYER_OPTION_COORDINATE_SCALE * p.y),
            ),
            None => PositionPair::default(),
        }
    }

    /// `RebuildPlayerOptions` (0x428530).
    pub fn rebuild_options(&mut self, mgr: &mut AnmManager, power: i16) {
        let loaded = self.resource;
        if power >= 100 {
            let script = match self.shot_type.rem_euclid(3) {
                0 => PLAYER_OPTION_SECONDARY_SCRIPT_0,
                1 => PLAYER_OPTION_SECONDARY_SCRIPT_1,
                _ => PLAYER_OPTION_SECONDARY_SCRIPT_2,
            };
            for option in &mut self.options {
                Self::delete_vm(mgr, &mut option.secondary_vm_id);
                if let Some(loaded) = loaded {
                    option.secondary_vm_id =
                        Self::create_option_vm(mgr, loaded, script, 2);
                }
            }
        } else {
            for option in &mut self.options {
                Self::delete_vm(mgr, &mut option.secondary_vm_id);
            }
        }

        let option_count = (i32::from(power) / 20).clamp(0, 4) as usize;
        if self.option_count as usize == option_count {
            return;
        }
        let origin = PositionPair::new(self.position_x, self.position_y);
        for i in 0..option_count {
            let low = Self::option_position(&self.option_data, 0x20, option_count, i);
            let high = Self::option_position(&self.option_data, 0x98, option_count, i);
            let hist8 = self.replay_position_history[8 + i * 8];
            let hist_i = self.replay_position_history[i * 8];
            let prev_pair2 = if i > 0 {
                self.options[i - 1].replay_pair2
            } else {
                PositionPair::default()
            };
            let old_state = self.options[i].state;
            let option = &mut self.options[i];
            option.replay_pair1 = origin;
            Self::delete_vm(mgr, &mut option.primary_vm_id);
            option.option_index = i as i32;
            option.callback = OptionCallback::None;
            if self.character == 0 {
                option.replay_pair2 = low;
                option.replay_pair3 = high;
                let offset = if self.option_mode != 0 {
                    option.replay_pair3
                } else {
                    option.replay_pair2
                };
                let position = origin.add(offset);
                option.replay_pair0 = position;
                option.replay_pair1 = position;
                if let Some(loaded) = loaded {
                    let script = PLAYER_OPTION_PRIMARY_SCRIPT_0
                        + self.shot_type.clamp(0, 2);
                    option.primary_vm_id =
                        Self::create_option_vm(mgr, loaded, script, 0);
                }
            } else {
                match self.shot_type {
                    0 => {
                        if self.option_mode == 0 {
                            option.replay_pair2 = low;
                        }
                        option.replay_pair3 = high;
                        option.replay_pair0 = hist8;
                        if self.option_mode != 0 && old_state == 0 {
                            if i == 0 {
                                option.replay_pair2 = high;
                            } else {
                                option.replay_pair2 = prev_pair2;
                            }
                        }
                        option.callback = OptionCallback::Trail;
                        if let Some(loaded) = loaded {
                            option.primary_vm_id = Self::create_option_vm(
                                mgr,
                                loaded,
                                PLAYER_OPTION_PRIMARY_SCRIPT_0,
                                0,
                            );
                        }
                        option.replay_pair1 = hist_i;
                    }
                    1 => {
                        option.replay_pair2 = low;
                        option.replay_pair3 = high;
                        let offset = if self.option_mode != 0 {
                            option.replay_pair3
                        } else {
                            option.replay_pair2
                        };
                        let position = origin.add(offset);
                        option.replay_pair0 = position;
                        if self.option_mode == 0 {
                            option.replay_pair1 = position;
                        }
                        if let Some(loaded) = loaded {
                            option.primary_vm_id = Self::create_option_vm(
                                mgr,
                                loaded,
                                PLAYER_OPTION_PRIMARY_SCRIPT_1,
                                0,
                            );
                        }
                    }
                    _ => {
                        option.replay_pair2 = low;
                        if self.option_mode == 0 || old_state == 0 {
                            let position = option.replay_pair2.add(origin);
                            option.replay_pair0 = position;
                            option.replay_pair3 = position;
                        }
                        if let Some(loaded) = loaded {
                            option.primary_vm_id = Self::create_option_vm(
                                mgr,
                                loaded,
                                PLAYER_OPTION_PRIMARY_SCRIPT_2,
                                0,
                            );
                            if self.option_mode != 0 && option.primary_vm_id != 0 {
                                mgr.set_pending_interrupt(option.primary_vm_id, 3);
                            }
                        }
                        option.callback = OptionCallback::Special;
                    }
                }
            }
            option.state = PLAYER_OPTION_ACTIVE;
        }
        for option in self.options.iter_mut().skip(option_count) {
            option.state = 0;
            Self::delete_vm(mgr, &mut option.primary_vm_id);
        }
        self.option_count = option_count as i32;
        for option in &mut self.options {
            option.reset_flag = 1;
        }
    }

    fn push_shot_history(&mut self) {
        let cutoff = (self.option_count.max(0) as usize * 8).min(32);
        let mut index = 32usize;
        while index > cutoff {
            self.replay_position_history[index] = self.replay_position_history[cutoff];
            index -= 1;
        }
        while index > 0 {
            self.replay_position_history[index] = self.replay_position_history[index - 1];
            index -= 1;
        }
        self.replay_position_history[0] = PositionPair::new(self.position_x, self.position_y);
    }

    fn run_option_trail(&mut self, option: &mut PlayerOptionRuntime) {
        let index = option.option_index.max(0) as usize;
        let current_sample = self.replay_position_history[(index + 1) * 8];
        option.replay_pair0 = current_sample;
        if self.option_mode == 0 {
            option.replay_pair2 = current_sample.sub(PositionPair::new(self.position_x, self.position_y));
        } else {
            let next_x = self.position_x.wrapping_add(option.replay_pair2.x);
            let next_y = self.position_y.wrapping_add(option.replay_pair2.y);
            self.replay_position_history[(index + 1) * 8] = PositionPair::new(next_x, next_y);
            let start = self.replay_position_history[index * 8];
            let mut fraction = 0.125f32;
            for slot in &mut self.replay_position_history[index * 8 + 1..=index * 8 + 7] {
                let sx = (next_x.wrapping_sub(start.x) as f32 * fraction
                    + start.x as f32) as i32;
                let sy = (next_y.wrapping_sub(start.y) as f32 * fraction
                    + start.y as f32) as i32;
                *slot = PositionPair::new(sx, sy);
                fraction += 0.125;
            }
        }
        option.replay_pair0 = PositionPair::new(
            self.position_x.wrapping_add(option.replay_pair2.x),
            self.position_y.wrapping_add(option.replay_pair2.y),
        );
        option.previous_mode = self.option_mode;
    }

    fn run_option_special(
        option: &mut PlayerOptionRuntime,
        option_mode: i32,
        mgr: &mut AnmManager,
    ) {
        if option_mode == 0 {
            if option.previous_mode != 0 && option.primary_vm_id != 0 {
                mgr.set_pending_interrupt(option.primary_vm_id, 6);
            }
            option.replay_pair3 = option.replay_pair1;
        } else {
            if option.previous_mode == 0 && option.primary_vm_id != 0 {
                mgr.set_pending_interrupt(option.primary_vm_id, 3);
            }
            option.replay_pair0 = option.replay_pair3;
        }
        option.previous_mode = option_mode;
    }

    /// `PlayerUpdateMovementAndOptions` (0x4250B0).
    pub fn update_movement_and_options(
        &mut self,
        mgr: &mut AnmManager,
        input: u16,
        character: i32,
        shot_type: i32,
    ) {
        let direction_bits = (input & 0xff) as u8;
        self.movement_direction = if direction_bits & 0x50 == 0x50 {
            PLAYER_DIRECTION_UP_LEFT
        } else if direction_bits & 0x60 == 0x60 {
            PLAYER_DIRECTION_DOWN_LEFT
        } else if direction_bits & 0x90 == 0x90 {
            PLAYER_DIRECTION_UP_RIGHT
        } else if direction_bits & 0xa0 == 0xa0 {
            PLAYER_DIRECTION_DOWN_RIGHT
        } else if direction_bits & 0x20 != 0 {
            PLAYER_DIRECTION_DOWN
        } else if direction_bits & 0x10 != 0 {
            PLAYER_DIRECTION_UP
        } else if direction_bits & 0x40 != 0 {
            PLAYER_DIRECTION_LEFT
        } else if direction_bits & 0x80 != 0 {
            PLAYER_DIRECTION_RIGHT
        } else {
            PLAYER_DIRECTION_NONE
        };

        // `g_PlayerDrawGate10->value60 != 0` (activeEnemyCount) gates focus
        // mode and option follow speed in PlayerUpdateMovementAndOptions.
        if self.active_enemy_count != 0 && self.update_timer2.current >= 4 {
            self.option_mode = i32::from((input >> 2) & 1);
            if character * 3 + shot_type == 5 {
                if input & FOCUS != 0 {
                    self.option_transition_frames = 0;
                } else if self.option_transition_frames < 30 {
                    self.option_transition_frames += 1;
                }
            }
        } else {
            self.option_mode = 0;
            self.option_transition_frames = 30;
        }

        let (mut horizontal_speed, mut vertical_speed) = (0i32, 0i32);
        if self.option_mode != 0 {
            // PlayerUpdateMovementAndOptions: focused mode owns a layer-9 VM
            // from bullet.anm script 0x160 until focus is released.
            if self.mode_vm_id == 0
                && let Some(loaded) = self.bullet_anm
            {
                self.mode_vm_id = mgr.create_vm_variant0(loaded, 0x160, 9);
            }
            match self.movement_direction {
                PLAYER_DIRECTION_RIGHT => horizontal_speed = self.axis_speed_mode1,
                PLAYER_DIRECTION_LEFT => horizontal_speed = -self.axis_speed_mode1,
                PLAYER_DIRECTION_UP => vertical_speed = -self.axis_speed_mode1,
                PLAYER_DIRECTION_DOWN => vertical_speed = self.axis_speed_mode1,
                PLAYER_DIRECTION_UP_LEFT => {
                    horizontal_speed = -self.diagonal_speed_mode1;
                    vertical_speed = horizontal_speed;
                }
                PLAYER_DIRECTION_DOWN_LEFT => {
                    vertical_speed = self.diagonal_speed_mode1;
                    horizontal_speed = -vertical_speed;
                }
                PLAYER_DIRECTION_UP_RIGHT => {
                    horizontal_speed = self.diagonal_speed_mode1;
                    vertical_speed = -horizontal_speed;
                }
                PLAYER_DIRECTION_DOWN_RIGHT => {
                    horizontal_speed = self.diagonal_speed_mode1;
                    vertical_speed = horizontal_speed;
                }
                _ => {}
            }
        } else {
            if self.mode_vm_id != 0 {
                mgr.set_pending_interrupt(self.mode_vm_id, 1);
                self.mode_vm_id = 0;
            }
            match self.movement_direction {
                PLAYER_DIRECTION_RIGHT => horizontal_speed = self.axis_speed_mode0,
                PLAYER_DIRECTION_LEFT => horizontal_speed = -self.axis_speed_mode0,
                PLAYER_DIRECTION_UP => vertical_speed = -self.axis_speed_mode0,
                PLAYER_DIRECTION_DOWN => vertical_speed = self.axis_speed_mode0,
                PLAYER_DIRECTION_UP_LEFT => {
                    horizontal_speed = -self.diagonal_speed_mode0;
                    vertical_speed = horizontal_speed;
                }
                PLAYER_DIRECTION_DOWN_LEFT => {
                    vertical_speed = self.diagonal_speed_mode0;
                    horizontal_speed = -vertical_speed;
                }
                PLAYER_DIRECTION_UP_RIGHT => {
                    horizontal_speed = self.diagonal_speed_mode0;
                    vertical_speed = -horizontal_speed;
                }
                PLAYER_DIRECTION_DOWN_RIGHT => {
                    horizontal_speed = self.diagonal_speed_mode0;
                    vertical_speed = horizontal_speed;
                }
                _ => {}
            }
        }

        if horizontal_speed < 0 && self.previous_horizontal_speed >= 0 {
            self.start_lean_script(mgr, PLAYER_MAIN_VM_MOVE_LEFT);
        } else if horizontal_speed == 0 && self.previous_horizontal_speed < 0 {
            self.start_lean_script(mgr, PLAYER_MAIN_VM_STOP_LEFT);
        }
        if horizontal_speed > 0 && self.previous_horizontal_speed <= 0 {
            self.start_lean_script(mgr, PLAYER_MAIN_VM_MOVE_RIGHT);
        } else if horizontal_speed == 0 && self.previous_horizontal_speed > 0 {
            self.start_lean_script(mgr, PLAYER_MAIN_VM_STOP_RIGHT);
        }

        self.previous_horizontal_speed = horizontal_speed;
        self.previous_vertical_speed = vertical_speed;
        let scale = 1.0f32; // g_PlayerTimerScale
        self.movement_delta_x = fmath::ftol(horizontal_speed as f32 * scale);
        self.movement_delta_y = fmath::ftol(vertical_speed as f32 * scale);
        self.position_x = self.position_x.wrapping_add(self.movement_delta_x);
        self.position_y = self.position_y.wrapping_add(self.movement_delta_y);
        self.position_x = self.position_x.clamp(-18_400, 18_400);
        self.position_y = self.position_y.clamp(3_200, 43_200);
        self.draw_position = Float3::new(
            self.position_x as f32 * 0.01,
            self.position_y as f32 * 0.01,
            0.0,
        );
        if self.mode_vm_id != 0 {
            if !mgr.vm_exists(self.mode_vm_id) {
                self.mode_vm_id = 0;
            } else {
                mgr.set_vm_position(
                    self.mode_vm_id,
                    Float3::new(
                        self.draw_position.x + 224.0,
                        self.draw_position.y + 16.0,
                        self.draw_position.z,
                    ),
                );
            }
        }

        if self.option_mode == 0 && (vertical_speed != 0 || horizontal_speed != 0) {
            self.push_shot_history();
        }
        self.replay_position_history[0] = PositionPair::new(self.position_x, self.position_y);

        let origin = PositionPair::new(self.position_x, self.position_y);
        for i in 0..4 {
            if self.options[i].state == 0 {
                continue;
            }
            let offset = if self.option_mode != 0 {
                self.options[i].replay_pair3
            } else {
                self.options[i].replay_pair2
            };
            self.options[i].replay_pair0 = origin.add(offset);
            match self.options[i].callback {
                OptionCallback::Trail => {
                    let mut option = self.options[i].clone();
                    self.run_option_trail(&mut option);
                    self.options[i] = option;
                }
                OptionCallback::Special => {
                    let option = &mut self.options[i];
                    Self::run_option_special(option, self.option_mode, mgr);
                }
                OptionCallback::None => {}
            }
            let desired = self.options[i].replay_pair0;
            if self.options[i].reset_flag == 0 {
                if self.option_transition_frames >= 30 {
                    let step = desired
                        .sub(self.options[i].replay_pair1)
                        .scale(self.option_transition_frames)
                        .div(100);
                    if step != PositionPair::default() {
                        self.options[i].replay_pair1 =
                            self.options[i].replay_pair1.add(step);
                    } else {
                        self.options[i].replay_pair1 = desired;
                    }
                }
            } else {
                self.options[i].reset_flag = 0;
                self.options[i].replay_pair1 = desired;
            }
            let world = Float3::new(
                self.options[i].replay_pair1.x as f32 * 0.01,
                self.options[i].replay_pair1.y as f32 * 0.01,
                0.0,
            );
            if self.options[i].primary_vm_id != 0 {
                mgr.set_vm_world_position(self.options[i].primary_vm_id, world);
            }
            if self.options[i].secondary_vm_id != 0 {
                mgr.set_vm_world_position(self.options[i].secondary_vm_id, world);
            }
        }
    }

    fn start_lean_script(&mut self, mgr: &mut AnmManager, script: i32) {
        if let Some(loaded) = self.resource {
            mgr.start_loaded_script_ref(&mut self.draw_vm, loaded, script);
        }
    }

    /// `Player::SpawnShot` (0x427E90). Returns true when a slot was filled.
    pub fn spawn_shot(&mut self, mgr: &mut AnmManager, descriptor: &ShotDescriptor) -> bool {
        if descriptor.shot_type == PLAYER_SHOT_TYPE_3 {
            let source = descriptor.source_index as i32;
            if source >= 1 {
                let idx = (source - 1) as usize;
                if self.shot_source_active.get(idx).copied().unwrap_or(0) != 0 {
                    return false;
                }
            }
        }
        let loaded = self.resource;
        let source_index = descriptor.source_index as i32;
        let shot_index = self
            .shots
            .iter()
            .position(|shot| shot.state == PLAYER_SHOT_INACTIVE);
        let Some(shot_index) = shot_index else {
            return false;
        };
        let mut motion = ShotMotion::default();
        if source_index == 0 {
            motion.position = self.draw_position;
        } else if let Some(option) = self.options.get((source_index - 1) as usize) {
            motion.position = Float3::new(
                option.replay_pair1.x as f32 * 0.01,
                option.replay_pair1.y as f32 * 0.01,
                0.0,
            );
        }
        if descriptor.shot_type == PLAYER_SHOT_TYPE_3 && source_index >= 1 {
            if let Some(slot) = self.shot_source_active.get_mut((source_index - 1) as usize) {
                *slot = 1;
            }
        }
        motion.speed_or_angle_step = descriptor.speed;
        motion.angle = wrap_angle(descriptor.angle);
        if motion.flags & PLAYER_SHOT_POLAR_MOTION == 0 {
            motion.velocity = ShotMotion::from_angle_magnitude(motion.angle, motion.speed_or_angle_step);
        } else {
            motion.polar_magnitude += motion.polar_magnitude_delta;
            motion.angle = wrap_angle(motion.speed_or_angle_step + motion.angle);
        }
        motion.position.x += descriptor.spawn_offset_x - motion.velocity.x;
        motion.position.y += descriptor.spawn_offset_y - motion.velocity.y;

        let primary_vm_id = loaded.map_or(0, |loaded| {
            let script = descriptor.animation_script as i32 + 5;
            mgr.create_vm_variant0(loaded, script, PLAYER_VM_LAYER)
        });
        let secondary_vm_id = if descriptor.shot_type == PLAYER_SHOT_TYPE_3 {
            loaded.map_or(0, |loaded| {
                mgr.create_vm_variant0(loaded, 16, PLAYER_VM_LAYER)
            })
        } else {
            0
        };
        let shot = &mut self.shots[shot_index];
        shot.state = PLAYER_SHOT_ACTIVE;
        shot.timer.set_current(0);
        shot.motion = motion;
        shot.primary_vm_id = primary_vm_id;
        shot.secondary_vm_id = secondary_vm_id;
        shot.descriptor = *descriptor;
        shot.collided_this_frame = 0;
        shot.collision_vm_transition_pending = 0;
        shot.tracked_enemy = None;
        if descriptor.spawn_callback == PLAYER_SHOT_SPAWN_ACQUIRE_TARGET {
            // PlayerShotAcquireTarget (0x428AD0).
            if let Some(enemy) = self.tracked_enemy {
                shot.tracked_enemy = Some(enemy);
                if self.tracked_enemy_x.abs() > 224.0 {
                    shot.tracked_enemy = None;
                }
            }
        }
        true
    }

    /// `PlayerEmitShotRows` (0x428160).
    pub fn emit_shot_rows(
        &mut self,
        mgr: &mut AnmManager,
        power: i16,
        frame: i32,
        option_mode: i32,
    ) {
        let mut index = (u16::from_ne_bytes(power.to_ne_bytes()) / 20) as usize;
        if index >= 5 {
            index = 4;
        }
        if option_mode != 0 {
            index += 5;
        }
        let descriptors = self
            .option_data
            .entries
            .get(index)
            .map(|entry| entry.descriptors.clone())
            .unwrap_or_default();
        for descriptor in descriptors {
            if descriptor.fire_interval > 0
                && frame % i32::from(descriptor.fire_interval) == i32::from(descriptor.fire_frame)
            {
                self.spawn_shot(mgr, &descriptor);
            }
        }
    }

    /// `PlayerUpdateInputAction` (0x4281D0).
    pub fn update_input_action(&mut self, mgr: &mut AnmManager, input: u16, power: i16) {
        if self.runtime_state != 1 {
            return;
        }
        if self.update_timer0.current < 0 {
            if input & SHOT == 0 {
                return;
            }
            self.update_timer0.set_current(0);
        }
        if self.update_timer0.has_changed() {
            let frame = self.update_timer0.current;
            let option_mode = self.option_mode;
            self.emit_shot_rows(mgr, power, frame, option_mode);
        }
        if self.update_timer0.current >= 15 {
            if input & SHOT != 0 {
                self.update_timer0.add(-15.0);
                return;
            }
            self.update_timer0.set_current(-1);
            return;
        }
        self.update_timer0.tick();
    }

    /// `PlayerUpdateShots` (0x428280).
    pub fn update_shots(&mut self, mgr: &mut AnmManager) {
        self.update_shots_with_enemy(mgr, None);
    }

    pub fn update_shots_with_enemy(
        &mut self,
        mgr: &mut AnmManager,
        enemy_manager: Option<&EnemyManager>,
    ) {
        for index in 0..self.shots.len() {
            if self.shots[index].state == PLAYER_SHOT_INACTIVE {
                continue;
            }
            let descriptor = self.shots[index].descriptor;
            if descriptor.shot_type == PLAYER_SHOT_TYPE_3
                && self.shots[index].state == PLAYER_SHOT_ACTIVE
                && (self.update_timer0.current < 0
                    || i32::from(descriptor.source_index) > self.option_count
                    || self.dialogue_active
                    || enemy_manager.is_none())
            {
                let primary = self.shots[index].primary_vm_id;
                let secondary = self.shots[index].secondary_vm_id;
                if primary != 0 {
                    mgr.set_pending_interrupt(primary, 1);
                }
                if secondary != 0 {
                    mgr.set_pending_interrupt(secondary, 1);
                }
                self.shots[index].state = PLAYER_SHOT_HIT_TRANSITION;
                let source = i32::from(descriptor.source_index);
                if source >= 1 {
                    if let Some(slot) = self.shot_source_active.get_mut((source - 1) as usize) {
                        *slot = 0;
                    }
                }
            }
            let descriptor = self.shots[index].descriptor;
            if descriptor.shot_type == PLAYER_SHOT_TYPE_3
                && self.shots[index].collided_this_frame == 0
                && self.shots[index].state == PLAYER_SHOT_ACTIVE
                && self.shots[index].collision_vm_transition_pending == 1
            {
                let primary = self.shots[index].primary_vm_id;
                if primary != 0 {
                    mgr.set_pending_interrupt(primary, 3);
                }
                self.shots[index].collision_vm_transition_pending = 0;
            }
            self.shots[index].collided_this_frame = 0;
            match self.shots[index].descriptor.update_callback {
                PLAYER_SHOT_UPDATE_TRACK_ENEMY => {
                    self.update_shot_track_enemy(index, enemy_manager);
                }
                PLAYER_SHOT_UPDATE_SET_OPTION_ORIGIN => {
                    self.update_shot_option_origin(index);
                }
                _ => {}
            }
            let shot = &mut self.shots[index];
            if shot.motion.flags & PLAYER_SHOT_POLAR_MOTION == 0 {
                shot.motion.velocity = ShotMotion::from_angle_magnitude(
                    shot.motion.angle,
                    shot.motion.speed_or_angle_step,
                );
                shot.motion.velocity.z = 0.0;
            } else {
                shot.motion.polar_magnitude += shot.motion.polar_magnitude_delta;
                shot.motion.angle =
                    wrap_angle(shot.motion.speed_or_angle_step + shot.motion.angle);
            }
            shot.motion.advance();

            if shot.primary_vm_id == 0 || !mgr.vm_exists(shot.primary_vm_id) {
                shot.state = PLAYER_SHOT_INACTIVE;
                if shot.secondary_vm_id != 0 {
                    mgr.mark_for_deletion(shot.secondary_vm_id);
                }
                shot.primary_vm_id = 0;
                shot.secondary_vm_id = 0;
                continue;
            }
            if shot.descriptor.shot_type != PLAYER_SHOT_TYPE_3 && shot.timer.current >= 10 {
                let (extent_x, extent_y) = mgr
                    .find_vm_slot(shot.primary_vm_id)
                    .and_then(|slot| mgr.vms.get(slot))
                    .and_then(|slot| slot.vm.loaded_sprite)
                    .map_or((18.0, 48.0), |sprite| (sprite.width, sprite.height));
                let extent_x = extent_x * 0.5;
                let extent_y = extent_y * 0.5;
                if shot.motion.is_outside_playfield(extent_x, extent_y) {
                    mgr.mark_for_deletion(shot.primary_vm_id);
                    shot.primary_vm_id = 0;
                    shot.state = PLAYER_SHOT_INACTIVE;
                    continue;
                }
            }
            mgr.set_vm_position_direct(
                shot.primary_vm_id,
                Float3::new(
                    shot.motion.position.x + 224.0,
                    shot.motion.position.y + 16.0,
                    shot.motion.position.z,
                ),
            );
            if shot.secondary_vm_id != 0 {
                if !mgr.vm_exists(shot.secondary_vm_id) {
                    shot.secondary_vm_id = 0;
                } else {
                    mgr.set_vm_position_direct(
                        shot.secondary_vm_id,
                        Float3::new(
                            shot.motion.position.x + 224.0,
                            shot.motion.position.y + 16.0,
                            shot.motion.position.z,
                        ),
                    );
                }
            }
            if let Some(slot) = mgr.find_vm_slot(shot.primary_vm_id) {
                let vm = &mut mgr.vms[slot].vm;
                if vm.flags & 0x0800_0000 != 0 {
                    // PlayerVm::angle2C overlay is represented by its public
                    // rotation source in the current ANM layout.
                    vm.rotation.z = shot.motion.angle;
                    vm.flags |= 4;
                }
            }
            shot.timer.previous = shot.timer.current;
            if anm_game_speed() > 0.99 && anm_game_speed() < 1.01 {
                shot.timer.current = shot.timer.current.wrapping_add(1);
                shot.timer.subframe += 1.0;
            } else {
                shot.timer.subframe += anm_game_speed();
                shot.timer.current = shot.timer.subframe as i32;
            }
        }
    }

    fn update_shot_option_origin(&mut self, index: usize) {
        let descriptor = self.shots[index].descriptor;
        let option_index = i32::from(descriptor.source_index) - 1;
        let Some(option) = self.options.get(option_index.max(0) as usize) else {
            return;
        };
        let origin = Float3::new(
            option.replay_pair1.x as f32 * 0.01,
            option.replay_pair1.y as f32 * 0.01,
            0.0,
        );
        let shot = &mut self.shots[index];
        shot.motion.position = origin;
        shot.motion.position.x += descriptor.spawn_offset_x - shot.motion.velocity.x;
        shot.motion.position.y += descriptor.spawn_offset_y - shot.motion.velocity.y;
    }

    fn update_shot_track_enemy(&mut self, index: usize, enemy_manager: Option<&EnemyManager>) {
        if self.shots[index].state == PLAYER_SHOT_HIT_TRANSITION {
            return;
        }
        let mut tracked = self.shots[index].tracked_enemy;
        if let Some(id) = tracked {
            let invalid = enemy_manager
                .and_then(|manager| manager.enemy_state(id))
                .is_none_or(|(_, flags)| flags & 0x11 != 0 || flags & 0xc0000 != 0);
            if invalid {
                tracked = None;
                self.shots[index].tracked_enemy = None;
            }
        }
        let shot = &mut self.shots[index];
        if let Some(id) = tracked {
            let Some((enemy_pos, _)) = enemy_manager.and_then(|m| m.enemy_state(id)) else {
                return;
            };
            let dx = enemy_pos.x - shot.motion.position.x;
            let dy = enemy_pos.y - shot.motion.position.y;
            let angle_to = if dx == 0.0 && dy == 0.0 {
                fmath::PI * 0.5
            } else {
                fmath::atan2_f(dy, dx)
            };
            let turn = shot_angle_difference(angle_to, shot.motion.angle);
            let mut magnitude = shot.motion.speed_or_angle_step;
            if shot.timer.current < 120 {
                if turn.abs() >= 0.785_398_2 {
                    magnitude -= 0.3;
                    if magnitude < 4.0 {
                        magnitude = 4.0;
                    }
                } else if turn.abs() < 0.261_799_4 {
                    magnitude += 0.1;
                    if magnitude > 16.0 {
                        magnitude = 16.0;
                    }
                }
                shot.motion.angle = wrap_angle(turn * 0.2 + shot.motion.angle);
                shot.motion.speed_or_angle_step = magnitude;
            } else {
                shot.motion.speed_or_angle_step = magnitude + 0.2;
            }
        } else {
            let mut magnitude = shot.motion.speed_or_angle_step + 0.1;
            if magnitude > 16.0 {
                magnitude = 16.0;
            }
            shot.motion.speed_or_angle_step = magnitude;
        }
    }

    /// `Player::SpawnEffectRow` (0x427B50).
    pub fn spawn_effect_row(
        &mut self,
        position: Float3,
        radius: f32,
        radius_delta: f32,
        frames: i32,
        damage: i32,
    ) -> usize {
        for (i, existing) in self.effect_rows.iter_mut().enumerate().take(32) {
            if existing.motion.active_flags & 1 != 0 {
                continue;
            }
            let mut row = PlayerEffectRow::default();
            row.motion.active_flags |= 3;
            row.position = position;
            row.radius = radius;
            row.radius_delta = radius_delta;
            row.motion.timer.set_current(frames);
            row.motion.damage = damage;
            row.motion.hit_accumulator = 0;
            row.motion.hit_cap = 999_999;
            row.motion.collision_interval = 4;
            *existing = row;
            return i;
        }
        32
    }

    fn update_player_effects(&mut self) {
        for row in &mut self.effect_rows[..32] {
            if row.motion.active_flags & 1 == 0 {
                continue;
            }
            // PlayerEffectMovement overlays the row position + motion record.
            if row.motion.motion_flags & 1 == 0 {
                row.motion.velocity = ShotMotion::from_angle_magnitude(
                    row.motion.angular_step,
                    row.motion.angle,
                );
                row.motion.velocity.z = 0.0;
            } else {
                row.motion.timer_step += row.motion.timer_step_delta;
                row.motion.angular_step =
                    wrap_angle(row.motion.angle + row.motion.angular_step);
            }
            let mut motion = crate::core::enemy::EnemyMotion {
                position: row.position,
                velocity: row.motion.velocity,
                speed: row.motion.angle,
                angle: row.motion.angular_step,
                radial_speed: row.motion.timer_step,
                angular_speed: row.motion.timer_step_delta,
                flags: row.motion.motion_flags,
            };
            if motion.flags & 1 == 0 {
                motion.position.x += motion.velocity.x;
                motion.position.y += motion.velocity.y;
                motion.position.z += motion.velocity.z;
            } else {
                let polar = ShotMotion::from_angle_magnitude(motion.angle, motion.radial_speed);
                motion.position = Float3::new(
                    polar.x + motion.velocity.x,
                    polar.y + motion.velocity.y,
                    motion.velocity.z,
                );
            }
            row.position.x = fmath::floor_f(motion.position.x * 100.0) * 0.01;
            row.position.y = fmath::floor_f(motion.position.y * 100.0) * 0.01;
            row.radius += row.radius_delta;
            row.angle += row.angle_delta;
            row.motion.timer.previous = row.motion.timer.current;
            let scale = anm_game_speed();
            if scale > 0.99 && scale < 1.01 {
                row.motion.timer.subframe -= 1.0;
            } else {
                row.motion.timer.subframe -= scale;
            }
            row.motion.timer.current = row.motion.timer.subframe as i32;
            if row.motion.timer.current <= 0 {
                row.motion.active_flags &= !1;
            }
        }
    }

    fn update_state2(&mut self, mgr: &mut AnmManager, game_state: &mut GameScoreState) {
        if self.update_timer1.current == 3 {
            game_state.power = (i32::from(game_state.power) - 64).max(0) as i16;
            let power = i32::from(game_state.power);
            self.events.push(PlayerEvent::PowerDisplay {
                value: power / 20,
                percent: ((power % 20) * 100) / 20,
            });
            let angle_to_target = {
                let target = Float3::new(0.0, self.draw_position.y - 224.0, 0.0);
                angle_between(self.draw_position, target)
            };
            for i in 0..7 {
                let item_angle = i as f32 * 0.112_199_74 + angle_to_target - 0.392_699_1;
                let kind = if i == 1 || i == 3 || i == 5 { 4 } else { 1 };
                self.events.push(PlayerEvent::ItemSpawn {
                    position: self.draw_position,
                    kind,
                    color: 0x00ff_ffff,
                    angle: item_angle,
                    magnitude: 3.0,
                });
            }
            self.rebuild_options(mgr, game_state.power);
        }
        if self.update_timer1.current >= 30 {
            // `g_PlayerRuntimeGateValue` aliases `g_PlayerLivesDisplayCount`
            // in the retail data segment (ProductData.asm): the player dies
            // for good once the decremented life count is negative.
            if game_state.lives < 0 {
                if self.update_timer1.current == 30 {
                    self.events.push(PlayerEvent::GameOver);
                }
            } else {
                self.runtime_state = 0;
                set_anm_game_speed(1.0);
                self.spawn_effect_row(self.draw_position, 32.0, 16.0, 30, 150);
                self.saved_draw_position = self.draw_position;
                self.position_x = 0;
                self.position_y = 48_000;
                self.draw_position = Float3::new(0.0, 480.0, 0.0);
                self.highlight_timer.set_current(0x118);
                self.update_timer1.set_current(0);
            }
        }
    }

    pub fn transition_to_state2(
        &mut self,
        mgr: &mut AnmManager,
        game_state: &mut GameScoreState,
    ) {
        let faith_loss = ((game_state.faith - 5000) / 3) * 10;
        let lives = game_state.lives.wrapping_sub(1);
        game_state.lives = lives;
        game_state.decay_faith(faith_loss);
        self.runtime_state = 2;
        self.update_timer1.set_current(0);
        self.highlight_timer.set_current(180);
        if let Some(loaded) = self.resource {
            mgr.start_loaded_script_ref(&mut self.draw_vm, loaded, 0);
        }
        for option in &mut self.options {
            option.state = 0;
            if option.primary_vm_id != 0 {
                mgr.mark_for_deletion(option.primary_vm_id);
                option.primary_vm_id = 0;
            }
            if option.secondary_vm_id != 0 {
                mgr.mark_for_deletion(option.secondary_vm_id);
                option.secondary_vm_id = 0;
            }
        }
        self.option_count = 0;
        game_state.add_rank(-0x400);
        self.events.push(PlayerEvent::InvalidateSpellBonus);
        // `g_PlayerUpdateGate10->value10 != 1` is ReplayManager::mode != 1:
        // replay playback shows no caution hint.
        if self.replay_mode != 1 {
            self.events.push(PlayerEvent::Caution {
                position: self.draw_position,
            });
        }
        let _ = lives;
    }

    fn update_state0(&mut self) {
        self.position_y = 48_000
            - (self
                .update_timer1
                .current
                .wrapping_mul(8000)
                .wrapping_div(60));
        self.draw_position.y = self.position_y as f32 * 0.01;
        for option in &mut self.options {
            option.reset_flag = 1;
        }
        let base = ((self.option_count.max(0) as usize) * 8).min(32);
        let base_sample = self.replay_position_history[base];
        for i in (base + 1..33).rev() {
            self.replay_position_history[i] = base_sample;
        }
        for i in (1..=base).rev() {
            self.replay_position_history[i] = self.replay_position_history[i - 1];
        }
        self.replay_position_history[0] = PositionPair::new(self.position_x, self.position_y);
        if self.update_timer1.current >= 30 {
            self.events.push(PlayerEvent::CancelAllBullets { mode: 0 });
        } else {
            let value = self.update_timer1.current as f32 * 17.066_668 + 64.0;
            self.events.push(PlayerEvent::CancelBulletPattern {
                position: self.saved_draw_position,
                radius: value,
                mode: 0,
                flags: 1,
            });
            self.events.push(PlayerEvent::CancelBulletPattern {
                position: self.saved_draw_position,
                radius: value * 0.25,
                mode: 0,
                flags: 0,
            });
            self.events.push(PlayerEvent::CancelLaserPattern {
                position: self.saved_draw_position,
                radius: value,
                mode: 0,
            });
        }
    }

    /// `PlayerUpdateCallbackBody` (0x425730).
    pub fn update(
        &mut self,
        mgr: &mut AnmManager,
        enemy_manager: Option<&EnemyManager>,
        input: u16,
        game_state: &mut GameScoreState,
        character: i32,
        shot_type: i32,
    ) -> i32 {
        self.update_with_bomb(
            mgr,
            enemy_manager,
            None,
            None,
            input,
            game_state,
            character,
            shot_type,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_with_bomb(
        &mut self,
        mgr: &mut AnmManager,
        enemy_manager: Option<&EnemyManager>,
        mut bomb: Option<&mut BombController>,
        globals: Option<&EnemyGlobals>,
        input: u16,
        game_state: &mut GameScoreState,
        character: i32,
        shot_type: i32,
    ) -> i32 {
        self.active_enemy_count = enemy_manager.map_or(0, |manager| manager.active_enemy_count);
        // Lexical case order matches the original jump table: 0, 1, 4, 2, 3.
        let mut state1_frame = false;
        match self.runtime_state {
            0 => {
                self.update_state0();
                if self.update_timer1.current >= 60 {
                    self.runtime_state = 1;
                    self.update_timer1.set_current(0);
                    state1_frame = true;
                }
            }
            1 => state1_frame = true,
            4 => {
                if self.update_timer1.current >= 8 {
                    self.transition_to_state2(mgr, game_state);
                    self.update_state2(mgr, game_state);
                } else if let Some(bomb_ref) = bomb.as_mut()
                    && bomb_ref.mode == 0
                    && (i32::from(game_state.power) / 20) != 0
                    && input & BOMB != 0
                {
                    self.update_timer1.set_current(0x3c);
                    self.highlight_timer.set_current(200);
                    bomb_ref.start_power_transition(
                        mgr,
                        self.draw_position,
                        game_state,
                        globals,
                        &mut self.events,
                    );
                    game_state.power = i16::from(game_state.power).wrapping_sub(20);
                    self.rebuild_options(mgr, game_state.power);
                    self.runtime_state = 1;
                }
            }
            2 => self.update_state2(mgr, game_state),
            3 => {
                if self.update_timer1.current != 4 && self.update_timer1.current == 15 {
                    self.events.push(PlayerEvent::CancelAllBullets { mode: 1 });
                }
            }
            _ => {}
        }

        if state1_frame {
            // `g_PlayerDrawGate9EB8->value9EB8 == 0` (GuiView.message is NULL):
            // the bomb/power-transition input is ignored while a stage
            // dialogue is active.
            if let Some(bomb_ref) = bomb.as_mut()
                && bomb_ref.mode == 0
                && !self.dialogue_active
                && (i32::from(game_state.power) / 20) != 0
                && input & BOMB != 0
            {
                self.highlight_timer.set_current(0x10e);
                bomb_ref.start_power_transition(
                    mgr,
                    self.draw_position,
                    game_state,
                    globals,
                    &mut self.events,
                );
                game_state.power = i16::from(game_state.power).wrapping_sub(20);
                self.rebuild_options(mgr, game_state.power);
                let power = i32::from(game_state.power);
                self.events.push(PlayerEvent::PowerDisplay {
                    value: power / 20,
                    percent: ((power % 20) * 100) / 20,
                });
                game_state.decay_faith(3000);
            }
            if self.update_timer1.current < 30 {
                self.events.push(PlayerEvent::CancelAllBullets { mode: 0 });
            }
            self.update_movement_and_options(mgr, input, character, shot_type);
        }
        self.update_player_effects();

        if self.highlight_timer.current > 0 {
            self.highlight_timer.add(-1.0);
            if self.update_timer1.current != self.update_timer1.previous
                && self.update_timer1.current % 3 == 0
            {
                self.draw_vm.secondary_color = Color::new(0, 0, 255, 255);
                self.draw_vm.set_flag(F_USE_SECONDARY_COLOR, true);
            } else {
                self.draw_vm.set_flag(F_USE_SECONDARY_COLOR, false);
            }
        } else {
            self.draw_vm.set_flag(F_USE_SECONDARY_COLOR, false);
        }
        mgr.execute_standalone_vm(&mut self.draw_vm);

        self.update_timer1.tick();
        self.update_timer2.tick();
        let enemies_active_and_no_dialogue =
            !self.dialogue_active && self.active_enemy_count != 0;
        if self.runtime_state == 1
            && enemies_active_and_no_dialogue
            && self.update_timer1.current % 60 == 0
        {
            game_state.add_rank(1);
        }
        if self.runtime_state == 1 && enemies_active_and_no_dialogue {
            self.update_input_action(mgr, input, game_state.power);
        } else {
            self.update_timer0.set_current(-1);
            self.update_timer0.previous = -2;
            self.update_timer0.subframe = -1.0;
            self.tracked_enemy = None;
            self.tracked_enemy_valid = false;
            self.tracked_enemy_x = 0.0;
        }
        self.update_shots_with_enemy(mgr, enemy_manager);
        1
    }

    /// `Player::DamageTargetView::CalculateDamageToTarget` (0x428630).
    /// Tests active shots against the target's planar box, switches ordinary
    /// shots to their impact animation, spawns type-2 effect rows and adds
    /// field-effect row damage. The auxiliary gate contribution is pending its
    /// owning subsystem.
    pub fn calculate_damage_to_target(
        &mut self,
        mgr: &mut AnmManager,
        game_state: &mut GameScoreState,
        target_position: Float3,
        target_size: crate::core::types::Float2,
    ) -> i32 {
        self.calculate_damage_to_target_with_bomb(
            mgr,
            game_state,
            target_position,
            target_size,
            None,
            None,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn calculate_damage_to_target_with_bomb(
        &mut self,
        mgr: &mut AnmManager,
        game_state: &mut GameScoreState,
        target_position: Float3,
        target_size: crate::core::types::Float2,
        bomb: Option<&BombController>,
        globals: Option<&EnemyGlobals>,
        boss_present: bool,
    ) -> i32 {
        if self.update_timer1.current == self.update_timer1.previous {
            return 0;
        }
        let target_min_x = target_position.x - target_size.x * 0.5;
        let target_min_y = target_position.y - target_size.y * 0.5;
        let target_max_x = target_position.x + target_size.x * 0.5;
        let target_max_y = target_position.y + target_size.y * 0.5;
        let mut damage: i32 = 0;
        for i in 0..self.shots.len() {
            let state = self.shots[i].state;
            if state == PLAYER_SHOT_INACTIVE || state == PLAYER_SHOT_HIT_TRANSITION {
                continue;
            }
            let descriptor = self.shots[i].descriptor;
            let shot_min_x = self.shots[i].motion.position.x - descriptor.hitbox_extent_x * 0.5;
            let shot_min_y = self.shots[i].motion.position.y - descriptor.hitbox_extent_y * 0.5;
            let shot_max_x = self.shots[i].motion.position.x + descriptor.hitbox_extent_x * 0.5;
            let shot_max_y = self.shots[i].motion.position.y + descriptor.hitbox_extent_y * 0.5;
            if shot_min_y > target_max_y
                || shot_min_x > target_max_x
                || shot_max_y < target_min_y
                || shot_max_x < target_min_x
            {
                continue;
            }
            if descriptor.shot_type != PLAYER_SHOT_TYPE_3 && shot_min_y < 0.0 {
                continue;
            }
            if descriptor.shot_type == PLAYER_SHOT_TYPE_3 && target_max_y < 0.0 {
                continue;
            }
            // Collision callbacks in the shipped .sht tables are index 0
            // (null) for the translated shot types; non-zero slots are
            // accepted as non-vetoing until their owners are reconstructed.
            if self.shots[i].collision_vm_transition_pending == 0 {
                let primary_vm_id = self.shots[i].primary_vm_id;
                if primary_vm_id != 0 {
                    mgr.set_pending_interrupt(primary_vm_id, 2);
                }
                self.shots[i].collision_vm_transition_pending = 1;
            }
            self.shots[i].collided_this_frame = 1;
            let interval_ok = descriptor.shot_type != PLAYER_SHOT_TYPE_3
                || self.shots[i].timer.has_interval_tick(4);
            if interval_ok {
                damage = damage.wrapping_add(i32::from(descriptor.damage));
            }
            if descriptor.shot_type != PLAYER_SHOT_TYPE_3 {
                let old_id = self.shots[i].primary_vm_id;
                let saved_angle = mgr
                    .find_vm_slot(old_id)
                    .and_then(|slot| mgr.vms.get(slot))
                    .map_or(0.0, |slot| slot.vm.rotation.z);
                if old_id != 0 {
                    mgr.mark_for_deletion(old_id);
                }
                let new_id = self.resource.map_or(0, |loaded| {
                    let script = i32::from(descriptor.hit_animation_script).wrapping_add(5);
                    mgr.create_vm_variant0(loaded, script, PLAYER_VM_LAYER)
                });
                if new_id != 0 {
                    mgr.set_vm_rotation_z(new_id, saved_angle);
                    mgr.set_vm_flag_by_id(new_id, 4, true);
                }
                let shot = &mut self.shots[i];
                shot.primary_vm_id = new_id;
                shot.motion.position.z = 0.1;
                shot.state = PLAYER_SHOT_HIT_TRANSITION;
                shot.motion.speed_or_angle_step *= 0.125;
            }
            if descriptor.shot_type == 2 {
                let shot_position = self.shots[i].motion.position;
                self.spawn_effect_row(
                    shot_position,
                    32.0,
                    1.4,
                    13,
                    i32::from(descriptor.damage) / 3,
                );
            }
        }
        if let (Some(bomb), Some(globals)) = (bomb, globals) {
            let contribution = bomb.get_damage_at_position(
                target_position,
                globals,
                self.character,
                boss_present,
            );
            damage = damage.wrapping_add(contribution);
        }
        for row in self.effect_rows.iter_mut().take(32) {
            if row.motion.active_flags & 1 == 0 {
                continue;
            }
            if row.motion.timer.current != row.motion.timer.previous
                && row.motion.collision_interval != 0
                && row.motion.timer.current % row.motion.collision_interval == 0
            {
                continue;
            }
            let hit;
            if row.motion.active_flags & 2 == 0 {
                if row.angle == 0.0 {
                    let half_x = row.extent_x * 0.5;
                    if row.position.x - half_x > target_max_x
                        || row.position.x + half_x < target_min_x
                    {
                        continue;
                    }
                    let half_y = row.extent_y * 0.5;
                    if row.position.y - half_y > target_max_y
                        || row.position.y + half_y < target_min_y
                    {
                        continue;
                    }
                    hit = true;
                } else {
                    let dx = target_position.x - row.position.x;
                    let dy = target_position.y - row.position.y;
                    let sine = fmath::sin_f(-row.angle);
                    let cosine = fmath::cos_f(-row.angle);
                    let scratch_x = cosine * dx - sine * dy;
                    let scratch_y = sine * dx + cosine * dy;
                    let rotated_half_x = target_size.x * 0.5;
                    if row.extent_x * -0.5 > rotated_half_x + scratch_x
                        || row.extent_x * 0.5 < scratch_x - rotated_half_x
                    {
                        continue;
                    }
                    let rotated_half_y = target_size.y * 0.5;
                    if row.extent_y * -0.5 > rotated_half_y + scratch_y
                        || row.extent_y * 0.5 < scratch_y - rotated_half_y
                    {
                        continue;
                    }
                    hit = true;
                }
            } else {
                let radius = row.radius;
                let dx = row.position.x - target_position.x;
                let dy = row.position.y - target_position.y;
                hit = radius * radius >= dx * dx + dy * dy;
            }
            if !hit {
                continue;
            }
            damage = damage.wrapping_add(row.motion.damage);
            row.motion.hit_accumulator = row
                .motion
                .hit_accumulator
                .wrapping_add(row.motion.damage);
            if row.motion.hit_cap > row.motion.hit_accumulator {
                continue;
            }
            row.motion.damage = 0;
        }
        if damage != 0 {
            let bonus = (damage / 10 + 10) / 10;
            let next = (game_state.score as u32).wrapping_add(bonus as u32);
            game_state.score = next as i32;
            if game_state.score >= 1_000_000_000 {
                game_state.score = 999_999_999;
            }
        }
        damage
    }

    /// `Player::CheckLaserContact` (0x4267F0): oriented rectangle contact
    /// test against the player's `extent0` hitbox. Returns 1 on hit (and
    /// invokes `PlayerHandleCollisionHit`), 2 for graze, 0 otherwise.
    #[allow(clippy::too_many_arguments, clippy::neg_cmp_op_on_partial_ord)]
    pub fn check_laser_contact(
        &mut self,
        mgr: &mut AnmManager,
        primary_resource: Option<LoadedId>,
        origin: Float3,
        angle: f32,
        width: f32,
        length: f32,
        gui_message_active: bool,
    ) -> i32 {
        let dx = self.draw_position.x - origin.x;
        let dy = self.draw_position.y - origin.y;
        let sine = fmath::sin_f(-angle);
        let cosine = fmath::cos_f(-angle);
        let rotated_x = dx * cosine - dy * sine;
        let rotated_y = dx * sine + dy * cosine;
        let lower_x = rotated_x - self.extent0.x;
        let lower_y = rotated_y - self.extent0.y;
        let upper_x = rotated_x + self.extent0.x;
        let upper_y = rotated_y + self.extent0.y;
        if !(lower_x > length)
            && !(width * 0.5 < lower_y)
            && !(upper_x < 0.0)
            && !(width * -0.5 > upper_y)
        {
            if gui_message_active {
                return 0;
            }
            if self.runtime_state == 2 || self.runtime_state == 4 || self.runtime_state == 3 {
                return 0;
            }
            if self.highlight_timer.current > 0 {
                return 0;
            }
            self.handle_collision_hit(mgr, primary_resource);
            return 1;
        }
        if !(lower_x > length)
            && !(upper_x < 0.0)
            && !(width * 1.5 < lower_y)
            && !(width * -1.5 > lower_y)
        {
            return 2;
        }
        0
    }

    /// `PlayerHandleCollisionHit` (0x426CF0's direct-hit branch).
    pub fn handle_collision_hit(
        &mut self,
        mgr: &mut AnmManager,
        primary_resource: Option<LoadedId>,
    ) {
        self.runtime_state = 4;
        let position = Float3::new(
            self.draw_position.x + 224.0,
            self.draw_position.y + 16.0,
            self.draw_position.z,
        );
        if let Some(loaded) = primary_resource {
            let id = mgr.create_vm_variant0(loaded, 0x162, 0);
            if id != 0 {
                mgr.set_vm_position(id, position);
            }
            for _ in 0..32 {
                let id = mgr.create_vm_variant0(loaded, 0x163, 0);
                if id != 0 {
                    mgr.set_vm_position(id, position);
                }
            }
        }
        self.update_timer1.set_current(0);
        self.events.push(PlayerEvent::SoundSample(4));
        self.highlight_timer.set_current(6);
        if let Some(loaded) = self.resource {
            mgr.start_loaded_script_ref(&mut self.draw_vm, loaded, 0);
        }
        self.events.push(PlayerEvent::InvalidateSpellBonus);
    }

    /// `PlayerCollisionPositionView::CheckPlayerCollision` (0x4266B0).
    pub fn check_player_collision(
        &mut self,
        mgr: &mut AnmManager,
        primary_resource: Option<LoadedId>,
        position: Float3,
        collision_size: crate::core::types::Float2,
    ) -> i32 {
        let pmin_x = self.draw_position.x - self.extent0.x;
        let pmin_y = self.draw_position.y - self.extent0.y;
        let pmax_x = self.draw_position.x + self.extent0.x;
        let pmax_y = self.draw_position.y + self.extent0.y;
        let min_x = position.x - collision_size.x * 0.5;
        let min_y = position.y - collision_size.y * 0.5;
        let max_x = position.x + collision_size.x * 0.5;
        let max_y = position.y + collision_size.y * 0.5;
        if pmin_x > max_x || pmin_y > max_y || pmax_x < min_x || pmax_y < min_y {
            let min_x = position.x - 24.0;
            let min_y = position.y - 24.0;
            let max_x = position.x + 24.0;
            let max_y = position.y + 24.0;
            if pmin_x > max_x || pmin_y > max_y || pmax_x < min_x || pmax_y < min_y {
                return 0;
            }
            return 2;
        }
        if self.runtime_state != 2
            && self.runtime_state != 4
            && self.runtime_state != 3
            && !self.dialogue_active
        {
            if self.highlight_timer.current <= 0 {
                self.handle_collision_hit(mgr, primary_resource);
            }
            return 1;
        }
        0
    }

    /// `PlayerDrawCallbackBody` main character VMs (0x426360). Option/shot VMs
    /// live in ANM render layer 15 and are drawn by the manager.
    pub fn draw(&mut self, mgr: &mut AnmManager, rec: &mut crate::out::drawlist::Recorder) {
        if self.runtime_state == 2 {
            return;
        }
        let position = Float3::new(
            self.draw_position.x + 224.0,
            self.draw_position.y + 16.0,
            self.draw_position.z,
        );
        self.draw_vm.position_offset = position;
        mgr.draw_external_vm(&mut self.draw_vm, rec);
        if self.auxiliary_gauge_span != 0 {
            let left = fmath::floor_f(self.draw_position.x + 225.0 - 16.0);
            let right = left + self.auxiliary_gauge_span as f32 * 0.292_307_7;
            let top = fmath::floor_f(self.draw_position.y + 17.0 - 24.0);
            let bottom = top + 2.0;
            rec.draw_rect(
                crate::out::drawlist::Rect::new(left, top, right - left, bottom - top),
                Color::from_argb(0x8000_0000).to_bgra_bytes(),
                crate::out::drawlist::Blend::Alpha,
            );
            rec.draw_rect(
                crate::out::drawlist::Rect::new(
                    left - 1.0,
                    top - 1.0,
                    right - 1.0 - (left - 1.0),
                    bottom - 1.0 - (top - 1.0),
                ),
                Color::from_argb(0xffff_ffff).to_bgra_bytes(),
                crate::out::drawlist::Blend::Alpha,
            );
        }
    }

    /// `ScriptViewerSuspendPlayer` (0x40A010): set bit 1 on the update/draw
    /// chain flags (disabled) and rebuild options.
    pub fn suspend_for_script_viewer(&mut self, mgr: &mut AnmManager, power: i16) {
        self.update_chain_flags |= 2;
        self.draw_chain_flags |= 2;
        self.rebuild_options(mgr, power);
    }

    pub fn suspend_chains(&mut self) {
        self.update_chain_flags |= 2;
        self.draw_chain_flags |= 2;
    }

    pub fn resume_chains(&mut self) {
        self.update_chain_flags &= !2;
        self.draw_chain_flags &= !2;
    }

    /// `PlayerResetRuntimeState` plus `RebuildPlayerOptions`.
    pub fn reset_for_stage(
        &mut self,
        mgr: &mut AnmManager,
        power: i16,
        character: i32,
        shot_type: i32,
    ) {
        self.runtime_state = 1;
        self.update_timer0.set_current(-1);
        self.update_timer0.previous = -2;
        self.update_timer0.subframe = -1.0;
        self.update_timer1.set_current(0);
        self.update_timer2.set_current(0);
        if self.mode_vm_id != 0 {
            // PlayerResetRuntimeState marks the managed mode VM for deletion.
            mgr.mark_for_deletion(self.mode_vm_id);
            self.mode_vm_id = 0;
        }
        if self.resource.is_some() {
            if let Some(loaded) = self.resource {
                self.draw_vm = AnmVm::default();
                mgr.initialize_vm_ref(&mut self.draw_vm, loaded, 0);
                self.draw_vm.set_flag(F_VISIBLE, true);
                self.draw_vm.set_flag(F_DRAW_ENABLED, true);
            }
        }
        self.character = character;
        self.shot_type = shot_type;
        self.option_count = 0;
        self.events.clear();
        self.rebuild_options(mgr, power);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::input::{RIGHT, UP};
    use crate::formats::sht::PlayerOptionData;

    fn fixture_sht(character: i32) -> PlayerOptionData {
        let mut raw = vec![0u8; 0x980];
        raw[2..4].copy_from_slice(&10u16.to_le_bytes());
        let (v04, v08, v0c, ax0, ax1, diag0, diag1) = if character == 0 {
            (2.0f32, 6.0f32, 28.0f32, 4.5f32, 2.0f32, 3.181_98f32, 1.414_21f32)
        } else {
            (3.5f32, 7.0f32, 32.0f32, 4.0f32, 2.0f32, 2.828_427f32, 1.414_21f32)
        };
        for (i, v) in [v04, v08, v0c, ax0, ax1, diag0, diag1].iter().enumerate() {
            raw[4 + i * 4..8 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        // Low option positions for four options (base index 6).
        let low = [
            (0.0f32, 32.0f32),
            (-32.0, 8.0),
            (32.0, 8.0),
            (0.0, 32.0),
            (-16.0, 32.0),
            (16.0, 32.0),
            (-32.0, 8.0),
            (32.0, 8.0),
            (-16.0, 32.0),
            (16.0, 32.0),
        ];
        let high = [
            (0.0f32, 20.0f32),
            (-16.0, 20.0),
            (16.0, 20.0),
            (0.0, 30.0),
            (-8.0, 30.0),
            (8.0, 30.0),
            (-16.0, 20.0),
            (16.0, 20.0),
            (-8.0, 30.0),
            (8.0, 30.0),
        ];
        for i in 0..10 {
            let off = 0x20 + i * 12;
            raw[off..off + 4].copy_from_slice(&low[i].0.to_le_bytes());
            raw[off + 4..off + 8].copy_from_slice(&low[i].1.to_le_bytes());
            let off = 0x98 + i * 12;
            raw[off..off + 4].copy_from_slice(&high[i].0.to_le_bytes());
            raw[off + 4..off + 8].copy_from_slice(&high[i].1.to_le_bytes());
        }
        // Entry 0: two source-0 shots as in pl00a.sht.
        let desc0 = 0x160usize;
        let desc1 = desc0 + 0x34;
        let term = desc1 + 0x34;
        for (i, d) in [desc0, desc1].iter().enumerate() {
            raw[*d] = 3;
            raw[*d + 1] = 0;
            raw[*d + 2..*d + 4].copy_from_slice(&15i16.to_le_bytes());
            raw[*d + 4..*d + 8].copy_from_slice(&(if i == 0 { -10.0f32 } else { 10.0 }).to_le_bytes());
            raw[*d + 8..*d + 12].copy_from_slice(&(-8.0f32).to_le_bytes());
            raw[*d + 0x14..*d + 0x18].copy_from_slice(&(-1.570_796_4f32).to_le_bytes());
            raw[*d + 0x18..*d + 0x1c].copy_from_slice(&24.0f32.to_le_bytes());
        }
        raw[term] = 0xff;
        // Option table.
        raw[0x110..0x114].copy_from_slice(&(desc0 as u32).to_le_bytes());
        PlayerOptionData::parse(raw).expect("unexpected unwrap")
    }

    fn make_manager() -> AnmManager {
        AnmManager::new()
    }

    #[test]
    fn movement_directions_speeds_and_clamps() {
        let mut mgr = make_manager();
        let mut player = Player::new(fixture_sht(0), 0, 0, 0);
        player.active_enemy_count = 1;
        // Right: axis speed mode0 450 -> +4.50 px/frame.
        player.update_movement_and_options(&mut mgr, RIGHT, 0, 0);
        assert_eq!(player.position_x, 450);
        assert_eq!(player.draw_position.x, 4.5);
        assert_eq!(player.movement_direction, PLAYER_DIRECTION_RIGHT);
        // Up-right diagonal: 318 per axis, x wrapping add, y -318.
        player.update_movement_and_options(&mut mgr, RIGHT | UP, 0, 0);
        assert_eq!(player.position_x, 768);
        assert_eq!(player.position_y, 40_000 - 318);
        // Clamp to playfield bounds.
        player.position_x = 18_399;
        player.update_movement_and_options(&mut mgr, RIGHT, 0, 0);
        assert_eq!(player.position_x, 18_400);
        player.position_y = 3_201;
        player.update_movement_and_options(&mut mgr, UP, 0, 0);
        assert_eq!(player.position_y, 3_200);
        // Focus mode: timer2 must be >= 4 and FOCUS bit set.
        player.update_timer2.set_current(4);
        player.position_x = 0;
        player.position_y = 40_000;
        player.update_movement_and_options(&mut mgr, RIGHT | FOCUS, 0, 0);
        assert_eq!(player.option_mode, 1);
        assert_eq!(player.position_x, 200);
        assert_eq!(player.movement_direction, PLAYER_DIRECTION_RIGHT);
    }

    #[test]
    fn options_follow_history_and_focus_offsets() {
        let mut mgr = make_manager();
        let mut player = Player::new(fixture_sht(0), 0, 0, 100);
        player.active_enemy_count = 1;
        player.attach_resource(&mut mgr, 0, 100);
        assert_eq!(player.option_count, 4);
        assert_eq!(player.options[0].state, PLAYER_OPTION_ACTIVE);
        // For Reimu A with 4 options, low base index 6 = (-32, 8) * 100.
        assert_eq!(player.options[0].replay_pair2, PositionPair::new(-3200, 800));
        assert_eq!(player.options[0].replay_pair3, PositionPair::new(-1600, 2000));
        // After movement, options interpolate toward desired offset.
        player.update_timer2.set_current(4);
        player.update_movement_and_options(&mut mgr, RIGHT, 0, 0);
        assert_eq!(player.options[0].replay_pair1.x, -3200 + 450);
        // Focus mode switches to high offsets.
        player.update_movement_and_options(&mut mgr, FOCUS, 0, 0);
        assert_eq!(player.option_mode, 1);
        assert_eq!(player.options[0].replay_pair0, PositionPair::new(450 - 1600, 40_000 + 2000));
    }

    #[test]
    fn shot_rows_emit_and_advance() {
        let mut mgr = make_manager();
        let mut player = Player::new(fixture_sht(0), 0, 0, 0);
        // No resource: shots still enter slots and advance in-pool state.
        player.emit_shot_rows(&mut mgr, 0, 0, 0);
        let active: Vec<_> = player
            .shots
            .iter()
            .filter(|s| s.state == PLAYER_SHOT_ACTIVE)
            .map(|s| (s.motion.position.x, s.motion.position.y, s.motion.angle))
            .collect();
        assert_eq!(active.len(), 2);
        let (start_x, start_y, angle) = active[0];
        assert_eq!(angle, -fmath::PI / 2.0);
        assert!(start_x.is_finite() && start_y.is_finite());
        player.update_shots(&mut mgr);
        // With no VM the shots are retired after motion evaluation.
        assert!(player
            .shots
            .iter()
            .all(|s| s.state == PLAYER_SHOT_INACTIVE));
    }

    #[test]
    fn input_action_emits_on_held_shot_cadence() {
        let mut mgr = make_manager();
        let mut player = Player::new(fixture_sht(0), 0, 0, 0);
        player.attach_resource(&mut mgr, 0, 0);
        // First frame: sets timer0 to 0 and emits frame 0 rows.
        player.update_input_action(&mut mgr, SHOT, 0);
        assert_eq!(player.update_timer0.current, 1);
        let active = player
            .shots
            .iter()
            .filter(|s| s.state == PLAYER_SHOT_ACTIVE)
            .count();
        assert_eq!(active, 2);
        // Release: fires stops/retires timer at -1.
        player.update_input_action(&mut mgr, 0, 0);
        assert_eq!(player.update_timer0.current, 2);
        player.update_input_action(&mut mgr, 0, 0);
        assert_eq!(player.update_timer0.current, 3);
    }

    #[test]
    fn option_power_creates_and_retires_secondary_vms() {
        let mut mgr = make_manager();
        // Minimal ANM with one sprite/script so VM creation succeeds.
        let mut raw = vec![0u8; 0x200];
        raw[0..4].copy_from_slice(&1u32.to_le_bytes());
        raw[4..8].copy_from_slice(&1u32.to_le_bytes());
        raw[0x0c..0x10].copy_from_slice(&2u32.to_le_bytes());
        raw[0x10..0x14].copy_from_slice(&2u32.to_le_bytes());
        raw[0x14..0x18].copy_from_slice(&1u32.to_le_bytes());
        raw[0x28..0x2c].copy_from_slice(&4u32.to_le_bytes());
        raw[0x30..0x34].copy_from_slice(&0xb0u32.to_le_bytes());
        raw[0x34] = 1;
        raw[0x40..0x44].copy_from_slice(&0x80u32.to_le_bytes());
        raw[0x48..0x4c].copy_from_slice(&0xa0u32.to_le_bytes());
        raw[0xa0..0xa2].copy_from_slice(&(-1i16).to_le_bytes());
        raw[0xa2..0xa4].copy_from_slice(&8u16.to_le_bytes());
        raw[0xb0..0xb4].copy_from_slice(b"THTX");
        raw[0xb6..0xb8].copy_from_slice(&1u16.to_le_bytes());
        raw[0xb8..0xba].copy_from_slice(&2u16.to_le_bytes());
        raw[0xba..0xbc].copy_from_slice(&2u16.to_le_bytes());
        let mut rec = crate::out::drawlist::Recorder::new();
        let loaded = mgr.load_anm(&mut rec, 0, "t.anm", raw, |_| None).expect("unexpected unwrap");
        let mut player = Player::new(fixture_sht(0), 0, 0, 100);
        player.attach_resource(&mut mgr, loaded, 100);
        assert!(player.options[0].secondary_vm_id != 0);
        player.rebuild_options(&mut mgr, 0);
        assert_eq!(player.option_count, 0);
        assert_eq!(player.options[0].secondary_vm_id, 0);
    }
    #[test]
    fn shot_damage_marks_hit_transition_and_scores() {
        let mut mgr = AnmManager::new();
        let mut player = Player::new(fixture_sht(0), 0, 0, 0);
        let mut score = GameScoreState::default();
        player.shots[0].state = PLAYER_SHOT_ACTIVE;
        player.shots[0].descriptor.damage = 15;
        player.shots[0].descriptor.hitbox_extent_x = 18.0;
        player.shots[0].descriptor.hitbox_extent_y = 48.0;
        player.shots[0].descriptor.shot_type = 0;
        player.shots[0].motion.position = Float3::new(0.0, 30.0, 0.0);
        player.shots[0].motion.speed_or_angle_step = 8.0;
        player.shots[0].timer.set_current(1);
        player.update_timer1.set_current(1);
        player.update_timer1.previous = 0;
        let damage = player.calculate_damage_to_target(
            &mut mgr,
            &mut score,
            Float3::new(0.0, 30.0, 0.0),
            crate::core::types::Float2::new(24.0, 24.0),
        );
        assert_eq!(damage, 15);
        assert_eq!(score.score, 1);
        assert_eq!(player.shots[0].state, PLAYER_SHOT_HIT_TRANSITION);
        assert_eq!(player.shots[0].collided_this_frame, 1);
        assert_eq!(player.shots[0].collision_vm_transition_pending, 1);
        assert!((player.shots[0].motion.position.z - 0.1).abs() < 1e-6);
        assert!((player.shots[0].motion.speed_or_angle_step - 1.0).abs() < 1e-6);
        // No damage is calculated twice in the same player timer tick.
        player.shots[1] = player.shots[0].clone();
        player.shots[1].state = PLAYER_SHOT_ACTIVE;
        player.update_timer1.previous = player.update_timer1.current;
        assert_eq!(
            player.calculate_damage_to_target(
                &mut mgr,
                &mut score,
                Float3::new(0.0, 30.0, 0.0),
                crate::core::types::Float2::new(24.0, 24.0),
            ),
            0
        );
    }

    #[test]
    fn player_collision_hit_sets_state4_and_highlight() {
        let mut mgr = AnmManager::new();
        let mut player = Player::new(fixture_sht(0), 0, 0, 0);
        player.highlight_timer.set_current(0);
        player.draw_position = Float3::new(0.0, 0.0, 0.0);
        let hit = player.check_player_collision(
            &mut mgr,
            None,
            Float3::new(0.0, 0.0, 0.0),
            crate::core::types::Float2::new(24.0, 24.0),
        );
        assert_eq!(hit, 1);
        assert_eq!(player.runtime_state, 4);
        assert_eq!(player.highlight_timer.current, 6);
    }

    #[test]
    fn shot_acquire_target_and_track_enemy_callbacks() {
        let mut mgr = AnmManager::new();
        let mut player = Player::new(fixture_sht(0), 0, 0, 0);
        player.tracked_enemy = Some(7);
        player.tracked_enemy_x = -100.0;
        let mut desc = player.option_data.entries[0].descriptors[0];
        desc.spawn_callback = PLAYER_SHOT_SPAWN_ACQUIRE_TARGET;
        assert!(player.spawn_shot(&mut mgr, &desc));
        let active = player
            .shots
            .iter()
            .find(|shot| shot.state == PLAYER_SHOT_ACTIVE)
            .expect("unexpected unwrap");
        assert_eq!(active.tracked_enemy, Some(7));
        player.tracked_enemy_x = 300.0;
        let index = player
            .shots
            .iter()
            .position(|shot| shot.state == PLAYER_SHOT_ACTIVE)
            .expect("unexpected unwrap");
        player.shots[index].state = PLAYER_SHOT_INACTIVE;
        assert!(player.spawn_shot(&mut mgr, &desc));
        let active = player
            .shots
            .iter()
            .find(|shot| shot.state == PLAYER_SHOT_ACTIVE)
            .expect("unexpected unwrap");
        assert_eq!(active.tracked_enemy, None);

        // TrackEnemy with no target accelerates at +0.1/frame up to 16.
        player.shots[0].state = PLAYER_SHOT_ACTIVE;
        player.shots[0].timer.set_current(0);
        player.shots[0].tracked_enemy = None;
        player.shots[0].motion.speed_or_angle_step = 15.95;
        player.update_shot_track_enemy(0, None);
        assert!((player.shots[0].motion.speed_or_angle_step - 16.0).abs() < 1e-6);

        // TrackEnemy with an actual enemy steers angle and magnitude.
        let manager = EnemyManager::new(crate::formats::ecl::EclDatabase::new(), vec![None]);
        let mut manager = manager;
        let mut enemy = crate::core::enemy::Enemy {
            id: 9,
            ..Default::default()
        };
        enemy.world_motion.position = crate::core::types::Float3::new(100.0, 100.0, 0.0);
        manager.enemies.push(enemy);
        player.shots[0].state = PLAYER_SHOT_ACTIVE;
        player.shots[0].timer.set_current(10);
        player.shots[0].tracked_enemy = Some(9);
        player.shots[0].motion.position = crate::core::types::Float3::new(0.0, 100.0, 0.0);
        player.shots[0].motion.angle = fmath::PI * 0.5;
        player.shots[0].motion.speed_or_angle_step = 8.0;
        player.update_shot_track_enemy(0, Some(&manager));
        assert!(player.shots[0].motion.angle < fmath::PI * 0.5);
        assert!(player.shots[0].motion.angle > 0.0);
        // Intangible enemy drops tracking.
        manager.enemies[0].flags |= 0x10;
        player.update_shot_track_enemy(0, Some(&manager));
        assert_eq!(player.shots[0].tracked_enemy, None);
    }

    #[test]
    fn shot_option_origin_callback_recomputes_spawn_position() {
        let mut player = Player::new(fixture_sht(0), 0, 0, 100);
        player.options[0].replay_pair1 = PositionPair::new(1000, 2000);
        let mut desc = player.option_data.entries[0].descriptors[0];
        desc.update_callback = PLAYER_SHOT_UPDATE_SET_OPTION_ORIGIN;
        desc.source_index = 1;
        desc.spawn_offset_x = 4.0;
        desc.spawn_offset_y = -2.0;
        player.shots[0].descriptor = desc;
        player.shots[0].motion.velocity = crate::core::types::Float3::new(1.0, 3.0, 0.0);
        player.update_shot_option_origin(0);
        assert!((player.shots[0].motion.position.x - (10.0 + 4.0 - 1.0)).abs() < 1e-4);
        assert!((player.shots[0].motion.position.y - (20.0 - 2.0 - 3.0)).abs() < 1e-4);
    }

    #[test]
    fn effect_rows_update_spawn_and_deal_damage() {
        let mut mgr = AnmManager::new();
        let mut player = Player::new(fixture_sht(0), 0, 0, 0);
        let row = player.spawn_effect_row(
            Float3::new(0.0, 30.0, 0.0),
            32.0,
            1.4,
            13,
            5,
        );
        assert_eq!(row, 0);
        assert_eq!(player.effect_rows[0].motion.active_flags & 1, 1);
        player.update_player_effects();
        assert_eq!(player.effect_rows[0].motion.timer.current, 12);
        assert_eq!(player.effect_rows[0].radius, 33.4);
        // Type-2 shot hit also spawns a field-effect row.
        player.shots[0].state = PLAYER_SHOT_ACTIVE;
        player.shots[0].descriptor.shot_type = 2;
        player.shots[0].descriptor.damage = 30;
        player.shots[0].descriptor.hitbox_extent_x = 18.0;
        player.shots[0].descriptor.hitbox_extent_y = 48.0;
        player.shots[0].motion.position = Float3::new(50.0, 100.0, 0.0);
        player.update_timer1.set_current(2);
        player.update_timer1.previous = 1;
        let mut score = GameScoreState::default();
        let _ = player.calculate_damage_to_target(
            &mut mgr,
            &mut score,
            Float3::new(50.0, 100.0, 0.0),
            crate::core::types::Float2::new(24.0, 24.0),
        );
        assert!(player.effect_rows[1].motion.active_flags & 1 != 0);
        assert_eq!(player.effect_rows[1].motion.damage, 10);
        // Field effect contributes damage after the interval-skip frame.
        player.update_player_effects();
        player.update_timer1.set_current(3);
        player.update_timer1.previous = 2;
        let dmg = player.calculate_damage_to_target(
            &mut mgr,
            &mut score,
            Float3::new(0.0, 30.0, 0.0),
            crate::core::types::Float2::new(24.0, 24.0),
        );
        assert!(dmg >= 5);
        assert_eq!(player.effect_rows[0].motion.hit_accumulator, 5);
    }

    #[test]
    fn death_state_transitions_respawn_and_game_over() {
        let mut mgr = AnmManager::new();
        let mut player = Player::new(fixture_sht(0), 0, 0, 100);
        let mut score = GameScoreState::default();
        score.lives = 2;
        score.faith = 8000;
        score.power = 100;
        player.runtime_state = 4;
        player.update_timer1.set_current(8);
        player.update(&mut mgr, None, 0, &mut score, 0, 0);
        assert_eq!(score.lives, 1);
        assert_eq!(player.runtime_state, 2);
        assert_eq!(player.options[0].state, 0);
        assert_eq!(player.option_count, 0);
        // State-2 timer reaches 3 -> power -64 and 7 item events.
        for _ in 0..3 {
            player.update(&mut mgr, None, 0, &mut score, 0, 0);
        }
        assert_eq!(score.power, 36);
        assert_eq!(
            player
                .events
                .iter()
                .filter(|e| matches!(e, PlayerEvent::ItemSpawn { .. }))
                .count(),
            7
        );
        // Advance to respawn state 0.
        for _ in 0..90 {
            player.update(&mut mgr, None, 0, &mut score, 0, 0);
            if player.runtime_state == 0 {
                break;
            }
        }
        assert_eq!(player.runtime_state, 0);
        assert!((player.draw_position.y - 480.0).abs() < 1.0);
        // Advance through the 60-frame rise back to active state 1.
        for _ in 0..70 {
            player.update(&mut mgr, None, 0, &mut score, 0, 0);
            if player.runtime_state == 1 {
                break;
            }
        }
        assert_eq!(player.runtime_state, 1);

        // Game over when the aliased lives/runtime-gate word is negative and
        // the state-2 timer reaches 30.
        score.lives = -1;
        player.runtime_state = 2;
        player.update_timer1.set_current(30);
        player.events.clear();
        player.update(&mut mgr, None, 0, &mut score, 0, 0);
        assert!(player.events.iter().any(|e| matches!(e, PlayerEvent::GameOver)));
    }

    #[test]
    fn state1_bomb_consumes_power_decays_faith_and_clears_bullets() {
        let mut mgr = AnmManager::new();
        let mut player = Player::new(fixture_sht(0), 0, 0, 100);
        player.update_timer1.set_current(5);
        player.update_timer1.previous = 4;
        let mut score = GameScoreState {
            character: 0,
            power: 100,
            faith: 8000,
            rank: 0,
            ..GameScoreState::default()
        };
        let mut bomb = BombController::new(None);
        player.events.clear();
        player.update_with_bomb(
            &mut mgr,
            None,
            Some(&mut bomb),
            None,
            BOMB,
            &mut score,
            0,
            0,
        );
        assert_eq!(bomb.mode, 1);
        assert_eq!(bomb.collision_radius, 32.0);
        assert_eq!(score.power, 80);
        assert_eq!(score.faith, 7700);
        assert_eq!(score.rank, -128);
        assert_eq!(player.highlight_timer.current, 0x10d);
        assert!(player
            .events
            .iter()
            .any(|e| matches!(e, PlayerEvent::PowerDisplay { value: 4, .. })));
        // State1 timer < 30 publishes a direct respawn-style clear each frame.
        assert!(player
            .events
            .iter()
            .any(|e| matches!(e, PlayerEvent::CancelAllBullets { mode: 0 })));
        // Once the state1 timer has reached 30 no further clear request is sent.
        player.update_timer1.set_current(35);
        player.events.clear();
        let mut second_bomb = BombController::new(None);
        second_bomb.mode = 1;
        player.update_with_bomb(
            &mut mgr,
            None,
            Some(&mut second_bomb),
            None,
            0,
            &mut score,
            0,
            0,
        );
        assert!(!player
            .events
            .iter()
            .any(|e| matches!(e, PlayerEvent::CancelAllBullets { .. })));
    }

    #[test]
    fn dialogue_gates_bomb_input() {
        let mut mgr = AnmManager::new();
        let mut player = Player::new(fixture_sht(0), 0, 0, 100);
        player.update_timer1.set_current(5);
        player.update_timer1.previous = 4;
        player.dialogue_active = true;
        let mut score = GameScoreState {
            character: 0,
            power: 100,
            faith: 8000,
            rank: 0,
            ..GameScoreState::default()
        };
        let mut bomb = BombController::new(None);
        player.events.clear();
        player.update_with_bomb(
            &mut mgr,
            None,
            Some(&mut bomb),
            None,
            BOMB,
            &mut score,
            0,
            0,
        );
        // GuiView.message != NULL suppresses StartPowerTransition entirely.
        assert_eq!(bomb.mode, 0);
        assert_eq!(score.power, 100);
        assert_eq!(score.faith, 8000);
        assert_eq!(score.rank, 0);
        assert!(!player
            .events
            .iter()
            .any(|e| matches!(e, PlayerEvent::PowerDisplay { .. })));
    }

    #[test]
    fn state4_bomb_input_recovers_to_state1_without_faith_decay() {
        let mut mgr = AnmManager::new();
        let mut player = Player::new(fixture_sht(0), 0, 0, 100);
        player.runtime_state = 4;
        player.update_timer1.set_current(0);
        let mut score = GameScoreState {
            character: 0,
            power: 100,
            faith: 8000,
            rank: 0,
            ..GameScoreState::default()
        };
        let mut bomb = BombController::new(None);
        player.events.clear();
        player.update_with_bomb(
            &mut mgr,
            None,
            Some(&mut bomb),
            None,
            BOMB,
            &mut score,
            0,
            0,
        );
        assert_eq!(bomb.mode, 1);
        assert_eq!(player.runtime_state, 1);
        assert_eq!(player.highlight_timer.current, 199);
        assert_eq!(score.power, 80);
        assert_eq!(score.faith, 8000);
        // StartPowerTransition emits the pre-decrement display (power 100 -> 5);
        // state 4 does not emit a post-decrement display.
        assert!(player
            .events
            .iter()
            .any(|e| matches!(e, PlayerEvent::PowerDisplay { value: 5, .. })));
        assert!(!player
            .events
            .iter()
            .any(|e| matches!(e, PlayerEvent::PowerDisplay { value: 4, .. })));
    }


    #[test]
    fn replay_playback_suppresses_death_caution_hint() {
        let mut mgr = AnmManager::new();
        let mut player = Player::new(fixture_sht(0), 0, 1, 100);
        let mut score = GameScoreState::default();
        score.lives = 2;
        player.replay_mode = 1;
        player.transition_to_state2(&mut mgr, &mut score);
        assert_eq!(score.lives, 1);
        assert!(!player
            .events
            .iter()
            .any(|e| matches!(e, PlayerEvent::Caution { .. })));
        let mut player2 = Player::new(fixture_sht(0), 0, 1, 100);
        let mut score2 = GameScoreState::default();
        score2.lives = 2;
        player2.transition_to_state2(&mut mgr, &mut score2);
        assert!(player2
            .events
            .iter()
            .any(|e| matches!(e, PlayerEvent::Caution { .. })));
    }

    #[test]
    fn enemy_and_dialogue_gates_disable_focus_firing_and_hits() {
        let mut mgr = make_manager();
        let mut player = Player::new(fixture_sht(0), 0, 0, 100);
        player.update_timer2.set_current(10);
        player.update_movement_and_options(&mut mgr, RIGHT | FOCUS, 0, 0);
        assert_eq!(player.option_mode, 0);
        assert_eq!(player.position_x, 450);
        player.active_enemy_count = 1;
        player.position_x = 0;
        player.update_movement_and_options(&mut mgr, RIGHT | FOCUS, 0, 0);
        assert_eq!(player.option_mode, 1);
        assert_eq!(player.position_x, 200);
        // Dialogue suppresses direct collision hits but keeps graze results.
        player.dialogue_active = true;
        let hit = player.check_player_collision(
            &mut mgr,
            None,
            player.draw_position,
            crate::core::types::Float2::new(8.0, 8.0),
        );
        assert_eq!(hit, 0);
        let graze = player.check_player_collision(
            &mut mgr,
            None,
            Float3::new(player.draw_position.x + 20.0, player.draw_position.y, 0.0),
            crate::core::types::Float2::new(8.0, 8.0),
        );
        assert_eq!(graze, 2);
    }

    #[test]
    fn focused_mode_creates_positions_and_releases_mode_vm() {
        use std::sync::Arc;
        let mut mgr = make_manager();
        let empty_script = Arc::new(Vec::new());
        mgr.loadeds.push(crate::core::anm::AnmLoaded {
            file_index: 7,
            path: "bullet.anm".to_owned(),
            chunks: Vec::new(),
            sprites: Vec::new(),
            scripts: vec![empty_script; 0x161],
            textures: Vec::new(),
        });
        let mut player = Player::new(fixture_sht(0), 0, 0, 0);
        player.active_enemy_count = 1;
        player.update_timer2.set_current(10);
        player.bullet_anm = Some(0);
        player.update_movement_and_options(&mut mgr, RIGHT | FOCUS, 0, 0);
        assert_ne!(player.mode_vm_id, 0);
        let vm = &mgr.vms[mgr.find_vm_slot(player.mode_vm_id).expect("unexpected unwrap")].vm;
        assert_eq!(vm.render_layer, 9);
        assert_eq!(vm.script_index, 0x160);
        assert_eq!(vm.position_offset.x, player.draw_position.x + 224.0);
        assert_eq!(vm.position_offset.y, player.draw_position.y + 16.0);
        let id = player.mode_vm_id;
        player.active_enemy_count = 0;
        player.update_movement_and_options(&mut mgr, RIGHT, 0, 0);
        assert_eq!(player.mode_vm_id, 0);
        let slot = mgr.find_vm_slot(id).expect("unexpected unwrap");
        assert_eq!(mgr.vms[slot].vm.pending_interrupt, 1);
    }

    #[test]
    fn script_viewer_suspend_sets_chain_flags_and_resume_clears_them() {
        let mut player = Player::new(fixture_sht(0), 0, 0, 0);
        let mut mgr = AnmManager::new();
        assert_eq!(player.update_chain_flags & 2, 0);
        assert_eq!(player.draw_chain_flags & 2, 0);
        player.suspend_for_script_viewer(&mut mgr, 0);
        assert_eq!(player.update_chain_flags & 2, 2);
        assert_eq!(player.draw_chain_flags & 2, 2);
        player.resume_chains();
        assert_eq!(player.update_chain_flags & 2, 0);
        assert_eq!(player.draw_chain_flags & 2, 0);
    }
}
