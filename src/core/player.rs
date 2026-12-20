//! TH10 player runtime (`Player.cpp`, `Player.hpp`, `PlayerCollision.cpp`).
//!
//! Ports the player position/movement/option/shot state machine and the
//! `.sht` descriptor emission/update paths. Rendering and VM lifetime effects
//! are routed through [`AnmManager`]; collision/damage and effects are next.

use crate::core::anm::{AnmVm, AnmManager, LoadedId, F_DRAW_ENABLED, F_VISIBLE};
use crate::core::fmath;
use crate::core::game_state::GameScoreState;
use crate::core::input::{FOCUS, SHOT};
use crate::core::timer::{Timer, anm_game_speed};
use crate::core::types::Float3;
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

        if self.update_timer2.current >= 4 {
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
        for shot in &mut self.shots {
            if shot.state == PLAYER_SHOT_INACTIVE {
                continue;
            }
            if shot.descriptor.shot_type == PLAYER_SHOT_TYPE_3
                && shot.state == PLAYER_SHOT_ACTIVE
                && (self.update_timer0.current < 0
                    || i32::from(shot.descriptor.source_index) > self.option_count)
            {
                if shot.primary_vm_id != 0 {
                    mgr.mark_for_deletion(shot.primary_vm_id);
                }
                if shot.secondary_vm_id != 0 {
                    mgr.mark_for_deletion(shot.secondary_vm_id);
                }
                shot.state = PLAYER_SHOT_HIT_TRANSITION;
                let source = i32::from(shot.descriptor.source_index);
                if source >= 1 {
                    if let Some(slot) = self.shot_source_active.get_mut((source - 1) as usize) {
                        *slot = 0;
                    }
                }
            }
            shot.collided_this_frame = 0;
            if shot.motion.flags & PLAYER_SHOT_POLAR_MOTION == 0 {
                shot.motion.velocity = ShotMotion::from_angle_magnitude(
                    shot.motion.angle,
                    shot.motion.speed_or_angle_step,
                );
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
            mgr.set_vm_position(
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
                    mgr.set_vm_position(
                        shot.secondary_vm_id,
                        Float3::new(
                            shot.motion.position.x + 224.0,
                            shot.motion.position.y + 16.0,
                            shot.motion.position.z,
                        ),
                    );
                }
            }
            // Shot callback angle source flag: default player scripts do not
            // set 0x08000000, so no extra rotation publication is needed yet.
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

    /// `PlayerUpdateCallbackBody` active-state subset (0x425730).
    pub fn update(
        &mut self,
        mgr: &mut AnmManager,
        input: u16,
        game_state: &mut GameScoreState,
        character: i32,
        shot_type: i32,
    ) -> i32 {
        if self.runtime_state == 1 {
            self.update_movement_and_options(mgr, input, character, shot_type);
        }
        // Execute the player's standalone draw VM script.
        mgr.execute_standalone_vm(&mut self.draw_vm);

        self.update_timer1.tick();
        self.update_timer2.tick();
        if self.highlight_timer.current > 0 {
            self.highlight_timer.add(-1.0);
        }
        if self.runtime_state == 1 && self.update_timer1.current % 60 == 0 {
            game_state.add_rank(1);
        }
        if self.runtime_state == 1 {
            self.update_input_action(mgr, input, game_state.power);
        } else {
            self.update_timer0.set_current(-1);
            self.update_timer0.previous = -2;
            self.update_timer0.subframe = -1.0;
        }
        self.update_shots(mgr);
        1
    }

    /// `Player::DamageTargetView::CalculateDamageToTarget` (0x428630).
    /// Tests active shots against the target's planar box, switches ordinary
    /// shots to their impact animation and accumulates damage. Field-effect
    /// rows and auxiliary gates are not translated yet.
    pub fn calculate_damage_to_target(
        &mut self,
        mgr: &mut AnmManager,
        game_state: &mut GameScoreState,
        target_position: Float3,
        target_size: crate::core::types::Float2,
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
        self.highlight_timer.set_current(6);
        if let Some(loaded) = self.resource {
            mgr.start_loaded_script_ref(&mut self.draw_vm, loaded, 0);
        }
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
        if self.runtime_state != 2 && self.runtime_state != 4 && self.runtime_state != 3 {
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
        let position = Float3::new(
            self.draw_position.x + 224.0,
            self.draw_position.y + 16.0,
            self.draw_position.z,
        );
        self.draw_vm.position_offset = position;
        mgr.draw_external_vm(&mut self.draw_vm, rec);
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
            mgr.set_pending_interrupt(self.mode_vm_id, 1);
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
        PlayerOptionData::parse(raw).unwrap()
    }

    fn make_manager() -> AnmManager {
        AnmManager::new()
    }

    #[test]
    fn movement_directions_speeds_and_clamps() {
        let mut mgr = make_manager();
        let mut player = Player::new(fixture_sht(0), 0, 0, 0);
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
        let loaded = mgr.load_anm(&mut rec, 0, "t.anm", raw, |_| None).unwrap();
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

}
