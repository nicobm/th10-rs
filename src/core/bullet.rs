//! TH10 enemy bullet manager (`BulletManager.cpp`, `BulletRuntime.cpp`,
//! `BulletTransform.cpp`, `BulletLifecycle.cpp`, `BulletCancelArea.cpp`,
//! `BulletDraw.cpp`).
//!
//! The pool contains 2000 usable records followed by a state-5 sentinel at
//! index 2000. A rotating cursor stores the next candidate slot. Each bullet
//! embeds its own ANM VM (started from `bullet.anm`, updated and drawn outside
//! the global ANM VM lists exactly like the original), its 18-record transform
//! program, transform timers and player-collision state.

use std::collections::VecDeque;

use crate::core::anm::{AnmManager, AnmVm, LoadedId, F_UPDATE_ROTATION};
use crate::core::enemy::{BulletTransform, EnemyBulletPattern};
use crate::core::fmath;
use crate::core::player::Player;
use crate::core::timer::{Timer, anm_game_speed};
use crate::core::types::{Color, Float2, Float3};
use crate::out::drawlist::Recorder;

pub const BULLET_POOL_SIZE: usize = 2000;
pub const BULLET_SENTINEL_INDEX: usize = 2000;
pub const BULLET_DRAW_BUCKETS: usize = 6;

pub const BULLET_CULL_LEFT: f32 = -192.0;
pub const BULLET_CULL_RIGHT: f32 = 192.0;
pub const BULLET_CULL_TOP: f32 = -64.0;
pub const BULLET_CULL_BOTTOM: f32 = 448.0;

pub const ENEMY_PLAYFIELD_MIN_X: f32 = -192.0;
pub const ENEMY_PLAYFIELD_MAX_X: f32 = 192.0;
pub const ENEMY_PLAYFIELD_MIN_Y: f32 = 0.0;
pub const ENEMY_PLAYFIELD_MAX_Y: f32 = 448.0;

pub const BULLET_DRAW_WORLD_OFFSET_X: f32 = 224.0;
pub const BULLET_DRAW_WORLD_OFFSET_Y: f32 = 16.0;

pub const BULLET_FLAG_ACTIVE: u32 = 1;
pub const BULLET_FLAG_PLAYER_COLLISION: u32 = 2;
pub const BULLET_FLAG_PLAYER_MISS: u32 = 4;
pub const BULLET_FLAG_CANCELED: u32 = 8;

pub const BULLET_TRANSFORM_NONE: u32 = 0;
pub const BULLET_TRANSFORM_DECELERATE: u32 = 0x0000_0001;
pub const BULLET_TRANSFORM_ACCELERATE_VECTOR: u32 = 0x0000_0010;
pub const BULLET_TRANSFORM_ACCELERATE_POLAR: u32 = 0x0000_0020;
pub const BULLET_TRANSFORM_CHANGE_DIRECTION_RELATIVE: u32 = 0x0000_0040;
pub const BULLET_TRANSFORM_CHANGE_DIRECTION_AIMED: u32 = 0x0000_0080;
pub const BULLET_TRANSFORM_CHANGE_DIRECTION_ABSOLUTE: u32 = 0x0000_0100;
pub const BULLET_TRANSFORM_BOUNCE_ALL_EDGES: u32 = 0x0000_0400;
pub const BULLET_TRANSFORM_BOUNCE_EXCEPT_BOTTOM: u32 = 0x0000_0800;
pub const BULLET_TRANSFORM_SET_CANCEL_BEHAVIOR: u32 = 0x0000_1000;
pub const BULLET_TRANSFORM_SET_CULL_DELAY: u32 = 0x0000_2000;
pub const BULLET_TRANSFORM_SET_SPRITE: u32 = 0x0000_4000;
pub const BULLET_TRANSFORM_WAIT: u32 = 0x0000_8000;
pub const BULLET_TRANSFORM_DESPAWN: u32 = 0x0001_0000;
pub const BULLET_TRANSFORM_PLAY_SOUND: u32 = 0x0002_0000;
pub const BULLET_TRANSFORM_WRAP_X: u32 = 0x0010_0000;
pub const BULLET_TRANSFORM_WRAP_Y: u32 = 0x0020_0000;
pub const BULLET_TRANSFORM_SPAWN_CHILD_PATTERN: u32 = 0x0040_0000;
pub const BULLET_TRANSFORM_SET_OWNER_TAG: u32 = 0x0100_0000;
pub const BULLET_TRANSFORM_JUMP: u32 = 0x0200_0000;
pub const BULLET_TRANSFORM_HOMING: u32 = 0x0400_0000;
pub const BULLET_TRANSFORM_BOUNCE_HORIZONTAL_ONLY: u32 = 0x0800_0000;
pub const BULLET_TRANSFORM_SKIP: u32 = 0x8000_0000;

/// `g_BulletSpriteScriptBase` (27 bullet types + trailing zero entry).
pub const BULLET_SPRITE_SCRIPT_BASE: [i32; 28] = [
    0, 64, 80, 96, 112, 128, 144, 160, 176, 192, 208, 224, 275, 283, 291, 299, 307, 347,
    373, 315, 323, 331, 339, 240, 48, 374, 243, 0,
];

/// `g_BulletCollisionSize` (diameter in playfield units).
pub const BULLET_COLLISION_SIZE: [f32; 28] = [
    4.0, 6.0, 6.0, 4.0, 4.0, 4.0, 4.0, 4.0, 4.0, 0.0, 4.0, 6.0, 10.0, 8.0, 8.0, 8.0, 8.0,
    28.0, 6.0, 10.0, 8.0, 8.0, 8.0, 6.0, 4.0, 6.0, 4.0, 0.0,
];

/// `g_BulletDrawBucket`.
pub const BULLET_DRAW_BUCKET: [i32; 28] = [
    5, 3, 3, 4, 4, 4, 3, 4, 4, 4, 4, 3, 1, 2, 2, 2, 2, 0, 2, 2, 2, 1, 2, 3, 5, 2, 4, 0,
];

/// `g_BulletEffectMode`.
pub const BULLET_EFFECT_MODE: [i32; 28] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 2, 3, 1, 1, 1, 1, 0, 0, 4, 0,
    0,
];

/// `g_BulletEffectScriptByColor` (colors 0..7, trailing terminator).
pub const BULLET_EFFECT_SCRIPT_BY_COLOR: [i32; 9] = [0x11, 0x15, 0x19, 0x1d, 0x21, 0x25, 0x29, 0x2f, 0];

/// `g_BulletCancelPaletteSmall` / `_Medium` / `_Large` as raw D3DCOLOR
/// values (0xAARRGGBB, memory bytes B,G,R,A).
pub const BULLET_CANCEL_PALETTE_SMALL: [u32; 16] = [
    0xff80_8080, 0xffff_1010, 0xffff_1010, 0xff80_1080, 0xff80_1080, 0xffff_1010, 0xffff_1010,
    0xff80_8010, 0xff80_8010, 0xff10_ff10, 0xff10_ff10, 0xff10_ff10, 0xff80_1080, 0xff80_1080,
    0xff80_1080, 0xff80_8080,
];
pub const BULLET_CANCEL_PALETTE_MEDIUM: [u32; 8] = [
    0xff80_8080, 0xffff_1010, 0xff80_1080, 0xffff_1010, 0xff80_8010, 0xff10_ff10, 0xff80_1080,
    0xff80_8080,
];
pub const BULLET_CANCEL_PALETTE_LARGE: [u32; 4] = [
    0xffff_1010, 0xffff_1010, 0xff10_ff10, 0xff80_1080,
];

#[derive(Clone, Debug, PartialEq)]
pub enum BulletEvent {
    /// `EnemySoundQueueView::QueueSoundSample(id, 0)`.
    SoundSample(i32),
    /// `EnemySoundQueueView::QueueSoundCue(cue, positionX)`.
    SoundCue { cue: i32, position_x: f32 },
    /// `ItemManager::Spawn(position, kind, color, angle, magnitude)`.
    ItemSpawn {
        position: Float3,
        kind: i32,
        color: u32,
        angle: f32,
        magnitude: f32,
    },
}

/// `BulletExStateView` (0x34 bytes), also used for the homing state layout.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BulletExState {
    pub timer: Timer,
    pub value0: f32,
    pub value1: f32,
    pub vector: Float3,
    pub int0: i32,
    pub int1: i32,
    pub int2: i32,
}

/// `BulletRuntimeView` fields consumed by the gameplay/render paths.
pub struct Bullet {
    pub flags: u32,
    pub cancel_behavior: i32,
    pub vm: AnmVm,
    pub position: Float3,
    pub velocity: Float3,
    pub speed: f32,
    pub angle: f32,
    pub collision_width: f32,
    pub collision_height: f32,
    pub state_timer: Timer,
    pub active_timer: Timer,
    pub owner_tag: i32,
    pub offscreen_cull_delay_frames: i32,
    pub effect_script: i32,
    pub active_transform_flags: u32,
    pub transform_flags: u32,
    pub state: u16,
    pub unknown_450: u32,
    pub value_454: i32,
    pub transform_sound: i32,
    pub transform_index: i32,
    pub draw_bucket_index: i32,
    pub transforms: [BulletTransform; 18],
    pub ex_states: [BulletExState; 9],
    pub bullet_type: i16,
    pub color: i16,
}

impl Default for Bullet {
    fn default() -> Self {
        Self {
            flags: 0,
            cancel_behavior: 0,
            vm: AnmVm::default(),
            position: Float3::ZERO,
            velocity: Float3::ZERO,
            speed: 0.0,
            angle: 0.0,
            collision_width: 0.0,
            collision_height: 0.0,
            state_timer: Timer::new(),
            active_timer: Timer::new(),
            owner_tag: 0,
            offscreen_cull_delay_frames: 0,
            effect_script: -1,
            active_transform_flags: 0,
            transform_flags: 0,
            state: 0,
            unknown_450: 0,
            value_454: 0,
            transform_sound: 0,
            transform_index: 0,
            draw_bucket_index: 0,
            transforms: [BulletTransform::default(); 18],
            ex_states: [BulletExState::default(); 9],
            bullet_type: 0,
            color: 0,
        }
    }
}

impl Bullet {
    /// `BulletRuntimeView::Deactivate` (0x405BE0).
    pub fn deactivate(&mut self) {
        self.state = 0;
        self.state_timer.set_current(0);
        self.active_timer.set_current(0);
    }

    /// `BulletRuntimeView::UpdateDeceleration` (0x406100).
    pub fn update_deceleration(&mut self) {
        let state = &mut self.ex_states[0];
        if state.timer.current <= 16 {
            self.velocity = from_angle_magnitude(
                self.angle,
                (5.0 - state.timer.subframe * 0.3125) + self.speed,
            );
        } else {
            self.active_transform_flags ^= BULLET_TRANSFORM_DECELERATE;
        }
        state.timer.tick();
    }

    /// `BulletRuntimeView::UpdateVectorAcceleration`.
    pub fn update_vector_acceleration(&mut self) {
        let g_speed = anm_game_speed();
        let state = &mut self.ex_states[1];
        if state.timer.current >= state.int0 {
            self.active_transform_flags &= !BULLET_TRANSFORM_ACCELERATE_VECTOR;
        } else {
            self.speed += g_speed * state.value0;
            self.velocity.x += g_speed * state.vector.x;
            self.velocity.y += g_speed * state.vector.y;
            self.velocity.z += g_speed * state.vector.z;
            if self.velocity.x.abs() > 0.0001 || self.velocity.y.abs() > 0.0001 {
                self.angle = fmath::atan2_f(self.velocity.y, self.velocity.x);
            }
        }
        self.ex_states[1].timer.tick();
    }

    /// `BulletRuntimeView::UpdatePolarAcceleration`.
    pub fn update_polar_acceleration(&mut self) {
        let g_speed = anm_game_speed();
        let state = &mut self.ex_states[2];
        if state.timer.current >= state.int0 {
            self.active_transform_flags &= !BULLET_TRANSFORM_ACCELERATE_POLAR;
        } else {
            self.angle = fmath::add_normalize_angle(self.angle, g_speed * state.value1);
            self.speed += g_speed * state.value0;
            self.velocity = from_angle_magnitude(self.angle, self.speed);
        }
        self.ex_states[2].timer.tick();
    }

    /// `BulletRuntimeView::UpdateRelativeDirectionChange` (0x407780).
    pub fn update_relative_direction_change(&mut self, events: &mut Vec<BulletEvent>) {
        let state = &mut self.ex_states[3];
        let next_speed;
        if state.timer.current >= state.int0 {
            if self.transform_sound >= 0 {
                events.push(BulletEvent::SoundSample(self.transform_sound));
            }
            state.int2 = state.int2.wrapping_add(1);
            if state.int2 >= state.int1 {
                self.active_transform_flags &= !BULLET_TRANSFORM_CHANGE_DIRECTION_RELATIVE;
            }
            self.angle += state.value1;
            self.speed = state.value0;
            next_speed = self.speed;
            state.timer.set_current(0);
        } else {
            next_speed = self.speed
                - (self.speed * state.timer.subframe) / state.int0 as f32;
        }
        self.velocity = from_angle_magnitude(self.angle, next_speed);
        state.timer.tick();
    }

    /// `BulletRuntimeView::UpdateAbsoluteDirectionChange`.
    pub fn update_absolute_direction_change(&mut self, events: &mut Vec<BulletEvent>) {
        let state = &mut self.ex_states[3];
        let duration = state.int0;
        let magnitude;
        if state.timer.current >= duration {
            if self.transform_sound >= 0 {
                events.push(BulletEvent::SoundSample(self.transform_sound));
            }
            state.int2 = state.int2.wrapping_add(1);
            if state.int2 >= state.int1 {
                self.active_transform_flags &= !BULLET_TRANSFORM_CHANGE_DIRECTION_ABSOLUTE;
            }
            self.angle = state.value1;
            self.speed = state.value0;
            magnitude = self.speed;
            state.timer.set_current(0);
        } else {
            magnitude = self.speed - self.speed * state.timer.subframe / duration as f32;
        }
        self.velocity = from_angle_magnitude(self.angle, magnitude);
        state.timer.tick();
    }

    /// `BulletRuntimeView::UpdateAimedDirectionChange` (0x4078E0).
    pub fn update_aimed_direction_change(&mut self, player: &Player, events: &mut Vec<BulletEvent>) {
        let state = &mut self.ex_states[3];
        let next_speed;
        if state.timer.current >= state.int0 {
            if self.transform_sound >= 0 {
                events.push(BulletEvent::SoundSample(self.transform_sound));
            }
            state.int2 = state.int2.wrapping_add(1);
            if state.int2 >= state.int1 {
                self.active_transform_flags &= !BULLET_TRANSFORM_CHANGE_DIRECTION_AIMED;
            }
            let dx = player.draw_position.x - self.position.x;
            let dy = player.draw_position.y - self.position.y;
            let aimed = if dy == 0.0 && dx == 0.0 {
                fmath::PI * 0.5
            } else {
                fmath::atan2_f(dy, dx)
            };
            self.angle = fmath::add_normalize_angle(aimed, state.value1);
            self.speed = state.value0;
            next_speed = self.speed;
            state.timer.set_current(0);
        } else {
            next_speed = self.speed
                - (self.speed * state.timer.subframe) / state.int0 as f32;
        }
        self.velocity = from_angle_magnitude(self.angle, next_speed);
        state.timer.tick();
    }

    /// `BulletRuntimeView::UpdateBoundaryBounce` (0x407BE0).
    pub fn update_boundary_bounce(&mut self, events: &mut Vec<BulletEvent>) {
        let state = &mut self.ex_states[4];
        if self.position.x <= BULLET_CULL_LEFT
            || self.position.x >= BULLET_CULL_RIGHT
            || self.position.y <= 0.0
            || self.position.y >= BULLET_CULL_BOTTOM
        {
            let sound_id = self.transform_sound;
            let mut bounced = 0;
            if sound_id >= 0 {
                events.push(BulletEvent::SoundSample(sound_id));
            }
            if self.position.x < BULLET_CULL_LEFT || self.position.x >= BULLET_CULL_RIGHT {
                self.angle =
                    fmath::add_normalize_angle(-self.angle - fmath::PI, 0.0);
                bounced = 1;
                if self.position.x < BULLET_CULL_LEFT {
                    self.position.x = -384.0 - self.position.x;
                } else {
                    self.position.x = 384.0 - self.position.x;
                }
            }
            if (self.active_transform_flags & BULLET_TRANSFORM_BOUNCE_HORIZONTAL_ONLY) == 0
                && (self.position.y < 0.0
                    || (self.position.y >= BULLET_CULL_BOTTOM
                        && (self.active_transform_flags & BULLET_TRANSFORM_BOUNCE_ALL_EDGES)
                            != 0))
            {
                bounced = 1;
                self.angle = -self.angle;
                if self.position.y < 0.0 {
                    self.position.y = -self.position.y;
                } else {
                    self.position.y =
                        (BULLET_CULL_BOTTOM - self.position.y) + BULLET_CULL_BOTTOM;
                }
            }
            if state.value0 > -990.0 {
                self.speed = state.value0;
            }
            self.velocity = from_angle_magnitude(self.angle, self.speed);
            if bounced != 0 {
                state.int0 = state.int0.wrapping_add(1);
            }
            if state.int0 >= state.int1 {
                self.active_transform_flags &= !(BULLET_TRANSFORM_BOUNCE_ALL_EDGES
                    | BULLET_TRANSFORM_BOUNCE_EXCEPT_BOTTOM
                    | BULLET_TRANSFORM_BOUNCE_HORIZONTAL_ONLY);
            }
        }
    }

    /// `BulletRuntimeView::UpdateHorizontalWrap` (0x407DA0).
    pub fn update_horizontal_wrap(&mut self, events: &mut Vec<BulletEvent>) {
        let Some(sprite) = self.vm.loaded_sprite else {
            return;
        };
        if !bullet_wrap_outside_playfield(self.position, sprite.width, sprite.height) {
            return;
        }
        if self.position.x < BULLET_CULL_LEFT {
            self.position.x += sprite.width + 384.0;
            self.ex_states[6].timer.add(-1.0);
            if self.transform_sound >= 0 {
                events.push(BulletEvent::SoundSample(self.transform_sound));
            }
        } else if self.position.x > BULLET_CULL_RIGHT {
            self.position.x -= sprite.width + 384.0;
            self.ex_states[6].timer.add(-1.0);
            if self.transform_sound >= 0 {
                events.push(BulletEvent::SoundSample(self.transform_sound));
            }
        }
        if self.ex_states[6].timer.current <= 0 {
            self.active_transform_flags ^= BULLET_TRANSFORM_WRAP_X;
        }
    }

    /// `BulletRuntimeView::UpdateVerticalWrap` (0x407E40).
    pub fn update_vertical_wrap(&mut self, events: &mut Vec<BulletEvent>) {
        let Some(sprite) = self.vm.loaded_sprite else {
            return;
        };
        if !bullet_wrap_outside_playfield(self.position, sprite.width, sprite.height) {
            return;
        }
        if self.position.y < 0.0 {
            self.position.y += sprite.height + BULLET_CULL_BOTTOM;
            self.ex_states[7].timer.add(-1.0);
            if self.transform_sound >= 0 {
                events.push(BulletEvent::SoundSample(self.transform_sound));
            }
        } else if self.position.y > BULLET_CULL_BOTTOM {
            self.position.y -= sprite.height + BULLET_CULL_BOTTOM;
            self.ex_states[7].timer.add(-1.0);
            if self.transform_sound >= 0 {
                events.push(BulletEvent::SoundSample(self.transform_sound));
            }
        }
        if self.ex_states[7].timer.current <= 0 {
            self.active_transform_flags ^= BULLET_TRANSFORM_WRAP_Y;
        }
    }

    /// `BulletRuntimeView::UpdateHoming` (0x407EF0).
    pub fn update_homing(&mut self, player: &Player) {
        let state = &mut self.ex_states[8];
        if state.timer.current >= state.int0 {
            self.active_transform_flags &= !BULLET_TRANSFORM_HOMING;
            state.timer.tick();
            return;
        }
        let dx = player.draw_position.x - self.position.x;
        let dy = player.draw_position.y - self.position.y;
        let aimed = if dy == 0.0 && dx == 0.0 {
            fmath::PI * 0.5
        } else {
            fmath::atan2_f(dy, dx)
        };
        let target = fmath::add_normalize_angle(state.value1, aimed);
        let difference = bullet_angle_difference(target, self.angle);
        self.angle = fmath::add_normalize_angle(
            self.angle,
            difference * state.value0 * anm_game_speed(),
        );
        self.velocity = from_angle_magnitude(self.angle, self.speed);
        state.timer.tick();
    }

    fn start_sprite_script(&mut self, manager: Option<LoadedId>, anm: &mut AnmManager, script: i32) {
        let Some(loaded) = manager else {
            return;
        };
        anm.start_loaded_script_ref(&mut self.vm, loaded, script);
    }

    fn start_sprite_for_type_color(
        &mut self,
        manager: Option<LoadedId>,
        anm: &mut AnmManager,
        bullet_type: i32,
        color: i32,
    ) {
        let base = BULLET_SPRITE_SCRIPT_BASE
            .get(bullet_type.max(0) as usize)
            .copied()
            .unwrap_or(0);
        self.start_sprite_script(manager, anm, base.wrapping_add(color));
    }

    /// `BulletRuntimeView::AdvanceTransformProgram` (0x406D90).
    pub fn advance_transform_program(
        &mut self,
        ctx: &mut BulletCtx<'_>,
        pending: &mut VecDeque<EnemyBulletPattern>,
    ) {
        while self.transform_index < 18 {
            let index = self.transform_index as usize;
            let record = self.transforms[index];
            let kind = record.kind as u32;
            if kind == BULLET_TRANSFORM_NONE {
                return;
            }
            if record.allow_while_active == 0 && self.active_transform_flags != 0 {
                return;
            }
            if kind == BULLET_TRANSFORM_SKIP {
                self.transform_index = index as i32 + 1;
                continue;
            }
            match kind {
                BULLET_TRANSFORM_DECELERATE => {
                    self.active_transform_flags |= BULLET_TRANSFORM_DECELERATE;
                    self.ex_states[0].timer.set_current(0);
                    self.ex_states[0].vector.z = 0.0;
                }
                BULLET_TRANSFORM_ACCELERATE_VECTOR => {
                    self.active_transform_flags |= BULLET_TRANSFORM_ACCELERATE_VECTOR;
                    self.ex_states[1].value0 = record.float0;
                    self.ex_states[1].value1 =
                        select_transform_angle(self, ctx.player, record.float1);
                    self.ex_states[1].timer.set_current(0);
                    self.ex_states[1].int0 = record.int0;
                    self.ex_states[1].vector =
                        from_angle_magnitude(self.ex_states[1].value1, self.ex_states[1].value0);
                    if self.transform_index != 0 && self.transform_sound >= 0 {
                        ctx.events.push(BulletEvent::SoundSample(self.transform_sound));
                    }
                }
                BULLET_TRANSFORM_ACCELERATE_POLAR => {
                    self.active_transform_flags |= BULLET_TRANSFORM_ACCELERATE_POLAR;
                    self.ex_states[2].value0 = record.float0;
                    self.ex_states[2].value1 = record.float1;
                    self.ex_states[2].timer.set_current(0);
                    self.ex_states[2].int0 = record.int0;
                    if self.transform_index != 0 && self.transform_sound >= 0 {
                        ctx.events.push(BulletEvent::SoundSample(self.transform_sound));
                    }
                }
                BULLET_TRANSFORM_CHANGE_DIRECTION_RELATIVE
                | BULLET_TRANSFORM_CHANGE_DIRECTION_AIMED
                | BULLET_TRANSFORM_CHANGE_DIRECTION_ABSOLUTE => {
                    let value1 = select_transform_angle(self, ctx.player, record.float0);
                    let value0 = if record.float1 > -999.0 {
                        record.float1
                    } else {
                        self.speed
                    };
                    self.active_transform_flags |= kind;
                    let state = &mut self.ex_states[3];
                    state.value1 = value1;
                    state.value0 = value0;
                    state.timer.set_current(0);
                    state.int0 = record.int0;
                    state.int1 = record.int1;
                    state.int2 = 0;
                }
                BULLET_TRANSFORM_BOUNCE_ALL_EDGES
                | BULLET_TRANSFORM_BOUNCE_EXCEPT_BOTTOM
                | BULLET_TRANSFORM_BOUNCE_HORIZONTAL_ONLY => {
                    self.active_transform_flags |= kind;
                    self.ex_states[4].value0 = record.float0;
                    self.ex_states[4].int1 = record.int0;
                    self.ex_states[4].int0 = 0;
                }
                BULLET_TRANSFORM_SET_CANCEL_BEHAVIOR => {
                    self.cancel_behavior = record.int0;
                }
                BULLET_TRANSFORM_SET_CULL_DELAY => {
                    self.offscreen_cull_delay_frames = record.int0;
                    self.transform_index = index as i32 + 1;
                    continue;
                }
                BULLET_TRANSFORM_SET_SPRITE => {
                    let script_base = BULLET_SPRITE_SCRIPT_BASE
                        .get(record.int0.max(0) as usize)
                        .copied()
                        .unwrap_or(0);
                    self.start_sprite_script(
                        ctx.bullet_anm,
                        ctx.anm,
                        script_base.wrapping_add(record.int1),
                    );
                }
                BULLET_TRANSFORM_WAIT => {
                    self.active_transform_flags |= kind;
                    self.ex_states[5].timer.set_current(record.int0);
                }
                BULLET_TRANSFORM_DESPAWN => {
                    cancel_bullet_record(self, ctx);
                }
                BULLET_TRANSFORM_PLAY_SOUND => {
                    ctx.events.push(BulletEvent::SoundCue {
                        cue: record.int0,
                        position_x: self.position.x,
                    });
                }
                BULLET_TRANSFORM_WRAP_X => {
                    self.active_transform_flags |= kind;
                    self.ex_states[6].timer.set_current(record.int0);
                }
                BULLET_TRANSFORM_WRAP_Y => {
                    self.active_transform_flags |= kind;
                    self.ex_states[7].timer.set_current(record.int0);
                }
                BULLET_TRANSFORM_SPAWN_CHILD_PATTERN => {
                    let packed = record.int0 as u32;
                    let despawn_after = packed & 0x8000_0000 != 0;
                    let speed2_bits = record.float1.to_bits();
                    let mut pattern = EnemyBulletPattern::default();
                    pattern.position = self.position;
                    pattern.aim_mode = 0;
                    pattern.sprite_id = 0;
                    let color_byte = ((packed >> 8) & 0xff) as u8 as i8;
                    pattern.sprite_variant = color_byte as i16 as u16;
                    pattern.speed_a = record.float0;
                    pattern.transform_start_index = (packed & 0xff) as i32;
                    pattern.count_a = record.int1 as i16 as u16;
                    let speed2 = f32::from_bits(speed2_bits);
                    if index + 1 < 18 {
                        let second = self.transforms[index + 1];
                        self.transform_index = index as i32 + 1;
                        pattern.count_b = second.int0 as i16 as u16;
                        pattern.transform_flags = second.int1 as u32;
                        pattern.angle_a = second.float0;
                        pattern.angle_b = second.float1;
                    } else {
                        self.transform_index = index as i32;
                    }
                    pattern.speed_b = speed2;
                    pattern.transform_sound = -1;
                    pattern.transforms = self.transforms;
                    pending.push_back(pattern);
                    self.transform_index = index as i32 + 2;
                    if despawn_after {
                        cancel_bullet_record(self, ctx);
                    }
                    continue;
                }
                BULLET_TRANSFORM_SET_OWNER_TAG => {
                    self.owner_tag = record.int0;
                    self.transform_index = index as i32 + 1;
                    continue;
                }
                BULLET_TRANSFORM_JUMP => {
                    self.transform_index = record.int0;
                    continue;
                }
                BULLET_TRANSFORM_HOMING => {
                    self.active_transform_flags |= BULLET_TRANSFORM_HOMING;
                    let state = &mut self.ex_states[8];
                    state.value0 = record.float0;
                    state.value1 = record.float1;
                    state.timer.set_current(0);
                    state.int0 = record.int0;
                }
                _ => {}
            }
            self.transform_index += 1;
        }
    }
}

pub fn from_angle_magnitude(angle: f32, magnitude: f32) -> Float3 {
    Float3::new(
        fmath::cos_f(angle) * magnitude,
        fmath::sin_f(angle) * magnitude,
        0.0,
    )
}

fn bullet_angle_difference(angle: f32, reference: f32) -> f32 {
    let difference = angle - reference;
    if difference > fmath::PI {
        return angle - (reference + fmath::TWO_PI);
    }
    if reference - angle > fmath::PI {
        return angle - (reference - fmath::TWO_PI);
    }
    difference
}

fn select_transform_angle(bullet: &Bullet, player: &Player, value: f32) -> f32 {
    if value <= -990.0 {
        return bullet.angle;
    }
    if value >= 990.0 {
        let dx = player.draw_position.x - bullet.position.x;
        let dy = player.draw_position.y - bullet.position.y;
        return if dy == 0.0 && dx == 0.0 {
            fmath::PI * 0.5
        } else {
            fmath::atan2_f(dy, dx)
        };
    }
    value
}

fn bullet_outside_playfield(position: Float3, width: f32, height: f32) -> bool {
    let half_width = width * 0.5;
    let half_height = height * 0.5;
    let overlap_x = position.x + half_width > BULLET_CULL_LEFT
        && position.x - half_width < BULLET_CULL_RIGHT;
    let overlap_y = position.y + half_height > BULLET_CULL_TOP
        && position.y - half_height < BULLET_CULL_BOTTOM;
    !(overlap_x && overlap_y)
}

fn bullet_wrap_outside_playfield(position: Float3, width: f32, height: f32) -> bool {
    let half_width = width * 0.5;
    let half_height = height * 0.5;
    let overlap_x = position.x + half_width > BULLET_CULL_LEFT
        && position.x - half_width < BULLET_CULL_RIGHT;
    let overlap_y = position.y + half_height > 0.0
        && position.y - half_height < BULLET_CULL_BOTTOM;
    !(overlap_x && overlap_y)
}

pub fn enemy_bullet_outside_playfield(position: Float3, margin_x: f32, margin_y: f32) -> bool {
    (position.x + margin_x <= ENEMY_PLAYFIELD_MIN_X)
        || (position.x - margin_x >= ENEMY_PLAYFIELD_MAX_X)
        || (position.y + margin_y <= ENEMY_PLAYFIELD_MIN_Y)
        || (position.y - margin_y >= ENEMY_PLAYFIELD_MAX_Y)
}

pub struct BulletCtx<'a> {
    pub anm: &'a mut AnmManager,
    pub player: &'a mut Player,
    pub bullet_anm: Option<LoadedId>,
    pub events: &'a mut Vec<BulletEvent>,
}

/// `EnemyCancelBulletRecord` (`EnemyEclDispatcher.cpp` 0x40?):
/// interrupt an active bullet into its cancel/despawn animation, or mark it
/// for removal when already outside the playfield.
pub fn cancel_bullet_record(bullet: &mut Bullet, ctx: &mut BulletCtx<'_>) -> u32 {
    if bullet.state != 1 && bullet.state != 2 {
        return 0;
    }
    let outside = enemy_bullet_outside_playfield(bullet.position, 8.0, 8.0);
    if !outside {
        bullet.state = 3;
        bullet.vm.pending_interrupt = 1;
        if bullet.effect_script >= 0
            && let Some(loaded) = ctx.bullet_anm
        {
            ctx.anm.create_vm_at_world(loaded, bullet.effect_script, bullet.position, 0);
        }
        bullet.state_timer.set_current(0);
        return 1;
    }
    bullet.state = 3;
    bullet.vm.pending_interrupt = 1;
    bullet.flags |= BULLET_FLAG_CANCELED;
    1
}

/// `EnemyCancelManagerView::CancelBulletPattern`.
pub fn cancel_bullet_pattern_in_pool(
    bullets: &mut [Bullet],
    position: Float3,
    radius: f32,
    mode: i32,
    flags: i32,
    ctx: &mut BulletCtx<'_>,
) {
    for bullet in bullets.iter_mut().take(BULLET_POOL_SIZE) {
        if bullet.state == 0 || bullet.state == 3 {
            continue;
        }
        if flags != 0 && bullet.cancel_behavior != 0 {
            continue;
        }
        let dx = bullet.position.x - position.x;
        let dy = bullet.position.y - position.y;
        let effective_radius = bullet.collision_width * 0.5 + radius;
        if dx * dx + dy * dy > effective_radius * effective_radius {
            continue;
        }
        let bullet_position = bullet.position;
        cancel_bullet_record(bullet, ctx);
        if !enemy_bullet_outside_playfield(bullet_position, 2.0, 2.0) && mode != 0 {
            ctx.events.push(BulletEvent::ItemSpawn {
                position: bullet_position,
                kind: 8,
                color: u32::MAX,
                angle: -fmath::PI * 0.5,
                magnitude: 0.6,
            });
        }
    }
}

fn update_bullet(
    bullet: &mut Bullet,
    ctx: &mut BulletCtx<'_>,
    pending: &mut VecDeque<EnemyBulletPattern>,
) -> i32 {
    if bullet.flags & BULLET_FLAG_CANCELED != 0 {
        bullet.deactivate();
        return -1;
    }
    let g_speed = anm_game_speed();
    let mut run_active = false;
    match bullet.state {
        3 => {
            bullet.position.x += bullet.velocity.x * g_speed * 0.5;
            bullet.position.y += bullet.velocity.y * g_speed * 0.5;
            bullet.position.z += bullet.velocity.z * g_speed * 0.5;
        }
        2 => {
            bullet.position.x += bullet.velocity.x * g_speed * 0.5;
            bullet.position.y += bullet.velocity.y * g_speed * 0.5;
            bullet.position.z += bullet.velocity.z * g_speed * 0.5;
            if bullet.vm.int_var[0] != 0 {
                bullet.state = 1;
                run_active = true;
            }
        }
        1 => run_active = true,
        _ => {}
    }
    if run_active {
        bullet.advance_transform_program(ctx, pending);
        if bullet.active_transform_flags != 0 {
            if bullet.active_transform_flags & BULLET_TRANSFORM_DECELERATE != 0 {
                bullet.update_deceleration();
            }
            if bullet.active_transform_flags & BULLET_TRANSFORM_ACCELERATE_VECTOR != 0 {
                bullet.update_vector_acceleration();
            }
            if bullet.active_transform_flags & BULLET_TRANSFORM_ACCELERATE_POLAR != 0 {
                bullet.update_polar_acceleration();
            }
            if bullet.active_transform_flags & BULLET_TRANSFORM_CHANGE_DIRECTION_RELATIVE != 0 {
                bullet.update_relative_direction_change(ctx.events);
            }
            if bullet.active_transform_flags & BULLET_TRANSFORM_CHANGE_DIRECTION_ABSOLUTE != 0 {
                bullet.update_absolute_direction_change(ctx.events);
            }
            if bullet.active_transform_flags & BULLET_TRANSFORM_CHANGE_DIRECTION_AIMED != 0 {
                bullet.update_aimed_direction_change(ctx.player, ctx.events);
            }
            if bullet.active_transform_flags & 0x0800_0c00 != 0 {
                bullet.update_boundary_bounce(ctx.events);
            }
            if bullet.active_transform_flags & BULLET_TRANSFORM_HOMING != 0 {
                bullet.update_homing(ctx.player);
            }
            if bullet.active_transform_flags & BULLET_TRANSFORM_WAIT != 0 {
                if bullet.ex_states[5].timer.current <= 0 {
                    bullet.active_transform_flags ^= BULLET_TRANSFORM_WAIT;
                } else {
                    bullet.ex_states[5].timer.add(-1.0);
                }
            }
        }
        bullet.position.x += bullet.velocity.x * g_speed;
        bullet.position.y += bullet.velocity.y * g_speed;
        bullet.position.z += bullet.velocity.z * g_speed;
        if bullet.flags & BULLET_FLAG_PLAYER_COLLISION != 0 {
            let collision = ctx.player.check_player_collision(
                ctx.anm,
                ctx.bullet_anm,
                bullet.position,
                Float2::new(bullet.collision_width, bullet.collision_height),
            );
            if collision == 1 {
                bullet.state = 3;
                bullet.vm.pending_interrupt = 1;
                if bullet.effect_script >= 0
                    && let Some(loaded) = ctx.bullet_anm
                {
                    ctx.anm.create_vm_at_world(
                        loaded,
                        bullet.effect_script,
                        bullet.position,
                        0,
                    );
                }
            } else if collision == 2 && bullet.flags & BULLET_FLAG_PLAYER_MISS == 0 {
                bullet.flags |= BULLET_FLAG_PLAYER_MISS;
                if let Some(loaded) = ctx.bullet_anm {
                    ctx.anm.create_vm_at_world(loaded, 0x1b2, bullet.position, 0);
                }
                ctx.events.push(BulletEvent::SoundCue {
                    cue: 0x1c,
                    position_x: bullet.position.x,
                });
            }
        }
    }
    if let Some(sprite) = bullet.vm.loaded_sprite {
        if bullet.active_transform_flags & BULLET_TRANSFORM_WRAP_X != 0 {
            bullet.update_horizontal_wrap(ctx.events);
        }
        if bullet.active_transform_flags & BULLET_TRANSFORM_WRAP_Y != 0 {
            bullet.update_vertical_wrap(ctx.events);
        }
        if bullet.offscreen_cull_delay_frames <= 0
            && bullet_outside_playfield(bullet.position, sprite.width, sprite.height)
        {
            bullet.deactivate();
            return -1;
        }
    }
    if bullet.cancel_behavior != 0 {
        bullet.cancel_behavior = bullet.cancel_behavior.wrapping_sub(1);
    }
    if bullet.offscreen_cull_delay_frames > 0 {
        bullet.offscreen_cull_delay_frames -= 1;
    }
    if bullet.vm.anm_file.is_some()
        && ctx.anm.execute_standalone_vm(&mut bullet.vm) != 0
    {
        bullet.deactivate();
        return -1;
    }
    0
}

/// `BulletManagerView`.
pub struct BulletManager {
    pub bullets: Vec<Bullet>,
    pub cursor: usize,
    pub draw_buckets: [Vec<usize>; BULLET_DRAW_BUCKETS],
    pub cancel_area_center: Float3,
    pub cancel_area_size: Float3,
    pub active_bullet_count: i32,
    pub bullet_anm: Option<LoadedId>,
    pub events: Vec<BulletEvent>,
}

impl Default for BulletManager {
    fn default() -> Self {
        Self::new(None)
    }
}

impl BulletManager {
    pub fn new(bullet_anm: Option<LoadedId>) -> Self {
        let mut bullets: Vec<Bullet> = (0..=BULLET_SENTINEL_INDEX)
            .map(|_| Bullet::default())
            .collect();
        bullets[BULLET_SENTINEL_INDEX].state = 5;
        Self {
            bullets,
            cursor: 0,
            draw_buckets: std::array::from_fn(|_| Vec::new()),
            cancel_area_center: Float3::ZERO,
            cancel_area_size: Float3::ZERO,
            active_bullet_count: 0,
            bullet_anm,
            events: Vec::new(),
        }
    }

    /// `BulletManagerView::ResetPool` (0x405ED0).
    pub fn reset_pool(&mut self, anm: &mut AnmManager) {
        if let Some(loaded) = self.bullet_anm {
            anm.mark_loaded_vms_for_deletion(loaded);
        }
        for bullet in &mut self.bullets {
            *bullet = Bullet::default();
        }
        self.bullets[BULLET_SENTINEL_INDEX].state = 5;
        self.cursor = 0;
        self.active_bullet_count = 0;
        for bucket in &mut self.draw_buckets {
            bucket.clear();
        }
        self.events.clear();
    }

    /// `SpawnBulletPattern` (0x4084A0) entry used by the enemy dispatcher.
    pub fn spawn_pattern(
        &mut self,
        anm: &mut AnmManager,
        player: &mut Player,
        pattern: &EnemyBulletPattern,
    ) {
        let mut queue = VecDeque::new();
        queue.push_back(pattern.clone());
        self.spawn_pending_patterns(anm, player, &mut queue);
    }

    fn spawn_pending_patterns(
        &mut self,
        anm: &mut AnmManager,
        player: &mut Player,
        queue: &mut VecDeque<EnemyBulletPattern>,
    ) {
        let BulletManager {
            bullets,
            cursor,
            events,
            bullet_anm,
            ..
        } = self;
        let bullet_anm = *bullet_anm;
        while let Some(descriptor) = queue.pop_front() {
            let dx = player.draw_position.x - descriptor.position.x;
            let dy = player.draw_position.y - descriptor.position.y;
            let angle_to_player = if dy == 0.0 && dx == 0.0 {
                fmath::PI * 0.5
            } else {
                fmath::atan2_f(dy, dx)
            };
            let mut full = false;
            let count2 = i32::from(descriptor.count_b as i16);
            let count1 = i32::from(descriptor.count_a as i16);
            'outer: for index2 in 0..count2 {
                for index1 in 0..count1 {
                    let mut ctx = BulletCtx {
                        anm,
                        player,
                        bullet_anm,
                        events,
                    };
                    if spawn_single_bullet(
                        bullets,
                        cursor,
                        &descriptor,
                        index1,
                        index2,
                        angle_to_player,
                        &mut ctx,
                        queue,
                    ) != 0
                    {
                        full = true;
                        break 'outer;
                    }
                }
            }
            let _ = full;
            if descriptor.transform_flags & 0x200 != 0 {
                events.push(BulletEvent::SoundCue {
                    cue: descriptor.spawn_sound,
                    position_x: descriptor.position.x,
                });
            }
        }
    }

    /// `BulletManagerView::UpdateBullets` (0x4065C0) + update callback gate.
    pub fn update(&mut self, anm: &mut AnmManager, player: &mut Player) {
        for bucket in &mut self.draw_buckets {
            bucket.clear();
        }
        self.active_bullet_count = 0;
        let mut pending = VecDeque::new();
        {
            let BulletManager {
                bullets,
                draw_buckets,
                events,
                bullet_anm,
                active_bullet_count,
                ..
            } = &mut *self;
            let bullet_anm = *bullet_anm;
            let mut ctx = BulletCtx {
                anm,
                player,
                bullet_anm,
                events,
            };
            for (index, bullet) in bullets
                .iter_mut()
                .enumerate()
                .take(BULLET_POOL_SIZE)
            {
                if bullet.state == 0 {
                    continue;
                }
                if update_bullet(bullet, &mut ctx, &mut pending) != 0 {
                    continue;
                }
                let bucket = bullet.draw_bucket_index;
                let bucket_index = if (0..BULLET_DRAW_BUCKETS as i32).contains(&bucket) {
                    bucket as usize
                } else {
                    0
                };
                draw_buckets[bucket_index].push(index);
                *active_bullet_count = active_bullet_count.wrapping_add(1);
                bullet.state_timer.tick();
            }
        }
        self.spawn_pending_patterns(anm, player, &mut pending);
    }

    /// `BulletManagerView::CancelBulletsInArea` (0x408210).
    pub fn cancel_bullets_in_area(&mut self, anm: &mut AnmManager, spawn_items: i32) {
        let half = self.cancel_area_size.scale(0.5);
        let lower = self.cancel_area_center.sub(half);
        let upper = self.cancel_area_center.add(half);
        let palettes = (
            BULLET_CANCEL_PALETTE_SMALL,
            BULLET_CANCEL_PALETTE_MEDIUM,
            BULLET_CANCEL_PALETTE_LARGE,
        );
        let bullet_anm = self.bullet_anm;
        let events = &mut self.events;
        for bullet in self.bullets.iter_mut().take(BULLET_POOL_SIZE) {
            if bullet.state == 0 || bullet.state == 3 {
                continue;
            }
            let half_width = bullet.collision_width * 0.5;
            let half_height = bullet.collision_height * 0.5;
            let lower_x = bullet.position.x - half_width;
            let upper_x = bullet.position.x + half_width;
            let lower_y = bullet.position.y - half_height;
            let upper_y = bullet.position.y + half_height;
            if upper_x < lower.x || lower_x > upper.x || upper_y < lower.y || lower_y > upper.y {
                continue;
            }
            bullet.flags |= BULLET_FLAG_CANCELED;
            if spawn_items != 0 {
                events.push(BulletEvent::ItemSpawn {
                    position: bullet.position,
                    kind: 8,
                    color: u32::MAX,
                    angle: -fmath::PI * 0.5,
                    magnitude: 0.6,
                });
            }
            let effect_id = if let Some(loaded) = bullet_anm {
                anm.create_vm_at_world(loaded, 0x173, bullet.position, 0)
            } else {
                0
            };
            if effect_id != 0
                && let Some(slot) = anm.find_vm_slot(effect_id)
            {
                let width = bullet
                    .vm
                    .loaded_sprite
                    .map_or(0.0, |sprite| sprite.width);
                let value = if width <= 16.0 {
                    palettes
                        .0
                        .get(bullet.color.max(0) as usize)
                        .copied()
                        .unwrap_or(0)
                } else if width <= 32.0 {
                    palettes
                        .1
                        .get(bullet.color.max(0) as usize)
                        .copied()
                        .unwrap_or(0)
                } else {
                    palettes
                        .2
                        .get(bullet.color.max(0) as usize)
                        .copied()
                        .unwrap_or(0)
                };
                anm.vms[slot].vm.primary_color = Color::from_bgra_bytes(value.to_le_bytes());
            }
            bullet.unknown_450 = 0;
        }
    }

    /// Direct `EnemyCancelBulletRecord` sweep used by player respawn/state
    /// transitions: cancels every active state 1/2 bullet (including
    /// `cancelBehavior != 0`) and spawns no items.
    pub fn cancel_all_bullets_for_respawn(&mut self, anm: &mut AnmManager, player: &mut Player) {
        let bullet_anm = self.bullet_anm;
        let events = &mut self.events;
        let mut ctx = BulletCtx {
            anm,
            player,
            bullet_anm,
            events,
        };
        for bullet in self.bullets.iter_mut().take(BULLET_POOL_SIZE) {
            if bullet.state == 0 || bullet.state == 3 {
                continue;
            }
            cancel_bullet_record(bullet, &mut ctx);
        }
    }

    /// `EnemyCancelManagerView::CancelBulletPattern`.
    pub fn cancel_bullet_pattern(
        &mut self,
        anm: &mut AnmManager,
        player: &mut Player,
        position: Float3,
        radius: f32,
        mode: i32,
        flags: i32,
    ) {
        let bullet_anm = self.bullet_anm;
        let events = &mut self.events;
        let mut ctx = BulletCtx {
            anm,
            player,
            bullet_anm,
            events,
        };
        cancel_bullet_pattern_in_pool(
            &mut self.bullets,
            position,
            radius,
            mode,
            flags,
            &mut ctx,
        );
    }

    /// `BulletManagerView::DrawBucket` (0x4066E0).
    pub fn draw_bucket(&mut self, bucket: usize, anm: &mut AnmManager, rec: &mut Recorder) {
        if bucket >= BULLET_DRAW_BUCKETS {
            return;
        }
        let indices = self.draw_buckets[bucket].clone();
        for index in indices {
            if index >= BULLET_POOL_SIZE || self.bullets[index].state == 0 {
                continue;
            }
            let bullet = &mut self.bullets[index];
            bullet.vm.position.x = bullet.position.x + BULLET_DRAW_WORLD_OFFSET_X;
            bullet.vm.position.y = bullet.position.y + BULLET_DRAW_WORLD_OFFSET_Y;
            bullet.vm.position.z = bullet.position.z;
            if bullet.vm.flags & 0x0800_0000 != 0 {
                bullet.vm.rotation.z = fmath::add_normalize_angle(bullet.angle, fmath::PI * 0.5);
                bullet.vm.flags |= F_UPDATE_ROTATION;
            }
            anm.draw_external_vm(&mut bullet.vm, rec);
        }
    }

    /// `BulletManagerDrawCallback` (0x4067A0): draw all six buckets.
    pub fn draw(&mut self, anm: &mut AnmManager, rec: &mut Recorder) {
        for bucket in 0..BULLET_DRAW_BUCKETS {
            self.draw_bucket(bucket, anm, rec);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_single_bullet(
    bullets: &mut [Bullet],
    cursor: &mut usize,
    descriptor: &EnemyBulletPattern,
    index1: i32,
    index2: i32,
    angle_to_player: f32,
    ctx: &mut BulletCtx<'_>,
    pending: &mut VecDeque<EnemyBulletPattern>,
) -> i32 {
    let mut slot_index = *cursor;
    let mut found = None;
    for _ in 0..BULLET_POOL_SIZE {
        if bullets[slot_index].state == 0 {
            found = Some(slot_index);
            break;
        }
        slot_index += 1;
        if slot_index >= BULLET_POOL_SIZE {
            slot_index = 0;
        }
    }
    let Some(slot) = found else {
        return 1;
    };
    let count1 = i32::from(descriptor.count_a as i16);
    let count2 = i32::from(descriptor.count_b as i16);
    let mut speed = if count2 > 1 {
        descriptor.speed_a
            - (descriptor.speed_a - descriptor.speed_b) * index2 as f32 / count2 as f32
    } else {
        descriptor.speed_a
    };
    let mut angle = 0.0f32;
    let aim_mode = descriptor.aim_mode as i16;
    match aim_mode {
        0 | 1 => {
            if count1 & 1 != 0 {
                let next_index = index1.wrapping_add(1);
                angle += (next_index / 2) as f32 * descriptor.angle_b;
            } else {
                angle += (index1 / 2) as f32 * descriptor.angle_b + descriptor.angle_b * 0.5;
            }
            if index1 & 1 != 0 {
                angle *= -1.0;
            }
            if aim_mode == 0 {
                angle += angle_to_player;
            }
            angle += descriptor.angle_a;
        }
        2 | 3 => {
            if aim_mode == 2 {
                angle = angle_to_player;
            }
            if count1 != 0 {
                angle += index1 as f32 * fmath::TWO_PI / count1 as f32;
            }
            angle += index2 as f32 * descriptor.angle_b + descriptor.angle_a;
        }
        4 | 5 => {
            if aim_mode == 4 {
                angle = angle_to_player;
            }
            if count1 != 0 {
                angle += fmath::PI / count1 as f32;
                angle += index1 as f32 * fmath::TWO_PI / count1 as f32;
            }
            angle += index2 as f32 * descriptor.angle_b;
            angle += descriptor.angle_a;
        }
        6 => {
            angle = descriptor.angle_a - descriptor.angle_b;
            angle *= ctx.anm.rng.next_f32();
            angle += descriptor.angle_b;
        }
        7 => {
            speed = descriptor.speed_a - descriptor.speed_b;
            speed *= ctx.anm.rng.next_f32();
            speed += descriptor.speed_b;
            if count1 != 0 {
                angle += index1 as f32 * fmath::TWO_PI / count1 as f32;
            }
            angle += index2 as f32 * descriptor.angle_b + descriptor.angle_a;
        }
        8 => {
            angle = descriptor.angle_a - descriptor.angle_b;
            angle *= ctx.anm.rng.next_f32();
            angle += descriptor.angle_b;
            speed = descriptor.speed_a - descriptor.speed_b;
            speed *= ctx.anm.rng.next_f32();
            speed += descriptor.speed_b;
        }
        _ => {}
    }

    let mut bullet = Bullet::default();
    bullet.flags |= BULLET_FLAG_ACTIVE;
    bullet.state = 1;
    bullet.state_timer.set_current(0);
    bullet.active_timer.set_current(0);
    bullet.speed = speed;
    bullet.angle = fmath::add_normalize_angle(angle, 0.0);
    bullet.position = descriptor.position;
    bullet.position.z = 0.1;
    bullet.velocity = from_angle_magnitude(angle, speed);
    bullet.bullet_type = descriptor.sprite_id as i16;
    bullet.color = descriptor.sprite_variant as i16;
    bullet.flags = (bullet.flags & !0x0c) | BULLET_FLAG_PLAYER_COLLISION;
    bullet.value_454 = 0;

    let bullet_type = bullet.bullet_type as i32;
    let color = bullet.color as i32;
    bullet.start_sprite_for_type_color(ctx.bullet_anm, ctx.anm, bullet_type, color);
    let effect_mode = BULLET_EFFECT_MODE
        .get(bullet_type.max(0) as usize)
        .copied()
        .unwrap_or(0);
    bullet.effect_script = match effect_mode {
        0 => color.wrapping_mul(2).wrapping_add(0x11),
        1 => BULLET_EFFECT_SCRIPT_BY_COLOR
            .get(color.max(0) as usize)
            .copied()
            .unwrap_or(0),
        2 => -1,
        3 => 0x1d,
        4 => 0x13,
        _ => 0,
    };
    bullet.draw_bucket_index = BULLET_DRAW_BUCKET
        .get(bullet_type.max(0) as usize)
        .copied()
        .unwrap_or(0);
    bullet.transform_sound = descriptor.transform_sound;
    bullet.offscreen_cull_delay_frames = 10;
    bullet.collision_height = BULLET_COLLISION_SIZE
        .get(bullet_type.max(0) as usize)
        .copied()
        .unwrap_or(0.0);
    bullet.collision_width = bullet.collision_height;

    let transform_flags = descriptor.transform_flags;
    if transform_flags & 2 != 0 {
        bullet.vm.pending_interrupt = 7;
        bullet.state = 2;
        bullet.position.x -= bullet.velocity.x * 4.0;
        bullet.position.y -= bullet.velocity.y * 4.0;
        bullet.position.z -= bullet.velocity.z * 4.0;
    } else if transform_flags & 4 != 0 {
        bullet.vm.pending_interrupt = 8;
        bullet.state = 2;
        bullet.position.x -= bullet.velocity.x * 4.0;
        bullet.position.y -= bullet.velocity.y * 4.0;
        bullet.position.z -= bullet.velocity.z * 4.0;
    } else if transform_flags & 8 != 0 {
        bullet.vm.pending_interrupt = 9;
        bullet.state = 2;
        bullet.position.x -= bullet.velocity.x * 4.0;
        bullet.position.y -= bullet.velocity.y * 4.0;
        bullet.position.z -= bullet.velocity.z * 4.0;
    } else {
        bullet.vm.pending_interrupt = 2;
    }

    bullet.transforms = descriptor.transforms;
    bullet.transform_flags = descriptor.transform_flags;
    bullet.active_transform_flags = 0;
    bullet.transform_index = descriptor.transform_start_index;
    bullet.advance_transform_program(ctx, pending);
    if bullet.vm.anm_file.is_some() {
        ctx.anm.execute_standalone_vm(&mut bullet.vm);
    }
    bullets[slot] = bullet;
    *cursor = if slot + 1 >= BULLET_POOL_SIZE {
        0
    } else {
        slot + 1
    };
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::sht::PlayerOptionData;

    fn test_player() -> Player {
        let data = PlayerOptionData::parse(vec![0u8; 0x120]).expect("unexpected unwrap");
        Player::new(data, 0, 0, 0)
    }

    fn descriptor(
        count_a: u16,
        count_b: u16,
        aim_mode: u16,
        angle_a: f32,
        angle_b: f32,
    ) -> EnemyBulletPattern {
        EnemyBulletPattern {
            count_a,
            count_b,
            aim_mode,
            angle_a,
            angle_b,
            speed_a: 2.0,
            speed_b: 1.0,
            sprite_id: 1,
            sprite_variant: 0,
            position: Float3::new(0.0, 0.0, 0.0),
            ..EnemyBulletPattern::default()
        }
    }

    #[test]
    fn spawn_pattern_fills_pool_and_aims() {
        let mut manager = BulletManager::new(None);
        let mut anm = AnmManager::new();
        let mut player = test_player();
        player.draw_position = Float3::new(100.0, 0.0, 0.0);
        let pattern = descriptor(5, 2, 0, 0.0, 0.2);
        manager.spawn_pattern(&mut anm, &mut player, &pattern);
        assert_eq!(manager.cursor, 10);
        let active: Vec<&Bullet> = manager.bullets[..BULLET_POOL_SIZE]
            .iter()
            .filter(|b| b.state != 0)
            .collect();
        assert_eq!(active.len(), 10);
        assert!(active.iter().all(|b| b.state == 1));
        assert!((active[0].angle - 0.0).abs() < 1e-4);
        assert!((active[0].speed - 2.0).abs() < 1e-4);
        // Second index2 row uses speed interpolated between speed1/speed2.
        assert!((active[5].speed - 1.5).abs() < 1e-4);
        assert_eq!(active[0].collision_width, 6.0);
        assert!(manager.events.is_empty());
    }

    #[test]
    fn spawn_pattern_sound_and_child_queue() {
        let mut manager = BulletManager::new(None);
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut pattern = descriptor(1, 1, 1, 0.0, 0.1);
        pattern.transform_flags = 0x200 | 0x2000;
        pattern.spawn_sound = 7;
        manager.spawn_pattern(&mut anm, &mut player, &pattern);
        assert_eq!(manager.bullets[0].offscreen_cull_delay_frames, 10);
        assert!(manager
            .events
            .iter()
            .any(|e| matches!(e, BulletEvent::SoundCue { cue: 7, .. })));
    }

    #[test]
    fn transforms_set_flags_and_decay_timer() {
        let mut bullet = Bullet::default();
        bullet.speed = 2.0;
        bullet.angle = 0.0;
        bullet.transforms[0] = BulletTransform::new(0.0, 0.0, 0, 0, BULLET_TRANSFORM_DECELERATE as i32, 0);
        bullet.transforms[1] = BulletTransform::new(0.0, 0.0, 0, 0, BULLET_TRANSFORM_NONE as i32, 0);
        bullet.transform_index = 0;
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut events = Vec::new();
        let mut ctx = BulletCtx {
            anm: &mut anm,
            player: &mut player,
            bullet_anm: None,
            events: &mut events,
        };
        let mut pending = VecDeque::new();
        bullet.advance_transform_program(&mut ctx, &mut pending);
        assert_eq!(bullet.active_transform_flags, BULLET_TRANSFORM_DECELERATE);
        assert_eq!(bullet.ex_states[0].timer.current, 0);
        bullet.update_deceleration();
        assert!((bullet.velocity.x - 7.0).abs() < 1e-4);
        assert_eq!(bullet.ex_states[0].timer.current, 1);
        for _ in 0..17 {
            bullet.update_deceleration();
        }
        assert_eq!(bullet.active_transform_flags, 0);
    }

    #[test]
    fn cancel_record_interrupts_or_marks_outside() {
        let mut bullet = Bullet::default();
        bullet.state = 1;
        bullet.position = Float3::new(0.0, 100.0, 0.1);
        bullet.effect_script = 0x11;
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut events = Vec::new();
        let mut ctx = BulletCtx {
            anm: &mut anm,
            player: &mut player,
            bullet_anm: None,
            events: &mut events,
        };
        assert_eq!(cancel_bullet_record(&mut bullet, &mut ctx), 1);
        assert_eq!(bullet.state, 3);
        assert_eq!(bullet.vm.pending_interrupt, 1);
        assert_eq!(bullet.state_timer.current, 0);
        assert_eq!(bullet.flags & BULLET_FLAG_CANCELED, 0);

        let mut outside = Bullet::default();
        outside.state = 1;
        outside.position = Float3::new(500.0, 100.0, 0.1);
        assert_eq!(cancel_bullet_record(&mut outside, &mut ctx), 1);
        assert_eq!(outside.state, 3);
        assert!(outside.flags & BULLET_FLAG_CANCELED != 0);
    }

    #[test]
    fn cancel_pattern_emits_item_events_for_in_playfield_bullets() {
        let mut manager = BulletManager::new(None);
        let mut anm = AnmManager::new();
        let mut player = test_player();
        manager.bullets[0].state = 1;
        manager.bullets[0].position = Float3::new(10.0, 10.0, 0.1);
        manager.bullets[0].collision_width = 4.0;
        manager.cancel_bullet_pattern(
            &mut anm,
            &mut player,
            Float3::new(10.0, 10.0, 0.0),
            32.0,
            1,
            0,
        );
        assert_eq!(manager.bullets[0].state, 3);
        assert!(manager.events.iter().any(|e| matches!(
            e,
            BulletEvent::ItemSpawn { kind: 8, .. }
        )));
    }

    #[test]
    fn update_moves_active_bullets_and_ticks_state_timer() {
        let mut manager = BulletManager::new(None);
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let pattern = descriptor(1, 1, 2, 0.0, 0.0);
        manager.spawn_pattern(&mut anm, &mut player, &pattern);
        let angle = manager.bullets[0].angle;
        assert!((angle - fmath::PI * 0.5).abs() < 1e-4);
        let start_y = manager.bullets[0].position.y;
        manager.update(&mut anm, &mut player);
        assert!(manager.bullets[0].position.y > start_y);
        assert_eq!(manager.active_bullet_count, 1);
        assert_eq!(manager.draw_buckets[3], vec![0]);
        assert_eq!(manager.bullets[0].state_timer.current, 1);
    }
}
