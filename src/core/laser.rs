//! TH10 enemy laser manager (`EnemyLaser.cpp`, `EnemyLaserManager.cpp`,
//! `EnemyLaserUpdateList.cpp`, `LaserInitialize.cpp`, `LaserScript.cpp`,
//! `LaserLine.cpp`, `LaserLinePoint.cpp`, `LaserType1.cpp`,
//! `LaserClear.cpp`, `LaserType1Clear.cpp`, `EnemyLaserPatternCancel.cpp`).
//!
//! Lasers are embedded VM owners stored in a single ordered list with a
//! 256-entry cap. Type-0 straight/line lasers run an 18-command program and
//! extend before moving; type-1 timed lasers follow a wait/grow/hold/shrink
//! state machine. Both share cancellation sweeps, player contact tests and
//! embedded beam/tip ANM VMs rendered outside the ANM slot lists.

use crate::core::anm::{AnmManager, AnmVm, LoadedId};
use crate::core::bullet::BULLET_SPRITE_SCRIPT_BASE;
use crate::core::enemy::BulletTransform;
use crate::core::fmath;
use crate::core::player::Player;
use crate::core::timer::{Timer, anm_game_speed};
use crate::core::types::Float3;
use crate::out::drawlist::Recorder;

pub const LASER_POOL_SIZE: usize = 256;
pub const LASER_PLAYFIELD_MIN_X: f32 = -192.0;
pub const LASER_PLAYFIELD_MAX_X: f32 = 192.0;
pub const LASER_PLAYFIELD_MIN_Y: f32 = 0.0;
pub const LASER_PLAYFIELD_MAX_Y: f32 = 448.0;
pub const LASER_EFFECT_SCRIPT_BASE: i32 = 0x11;
pub const LASER_TIP_SCRIPT: i32 = 0x103;
pub const LASER_GRAZE_EFFECT_SCRIPT: i32 = 434;
pub const LASER_TURN_SOUND: i32 = 24;
pub const LASER_GRAZE_SOUND_CUE: i32 = 28;

pub const LASER_FLAG_ACCELERATION: u32 = 1;
pub const LASER_FLAG_VECTOR_ACCELERATION: u32 = 0x10;
pub const LASER_FLAG_ANGULAR_ACCELERATION: u32 = 0x20;
pub const LASER_FLAG_TURN: u32 = 0x40;
pub const LASER_FLAG_SPEED_CHANGE: u32 = 0x80;
pub const LASER_FLAG_TURN_REPEATED: u32 = 0x100;
pub const LASER_FLAG_REFLECT_HORIZONTAL: u32 = 0x400;
pub const LASER_FLAG_REFLECT_VERTICAL: u32 = 0x800;
pub const LASER_FLAG_REFLECT_BOTTOM: u32 = 0x8000_0000;
pub const LASER_FLAG_REFLECT_BITS: u32 = 0x0800_0c00;
pub const LASER_FLAG_LEAVE_PLAYFIELD_DELAY: u32 = 0x8000;
pub const LASER_FLAG_DESPAWN: u32 = 0x100_0000;
pub const LASER_FLAG_SET_WIDTH: u32 = 0x200_0000;
pub const LASER_FLAG_BLEND: u32 = 0x400_0000;

#[derive(Clone, Debug, PartialEq)]
pub enum LaserEvent {
    /// `EnemySoundQueueView::QueueSoundSample(id, 0)`.
    SoundSample(i32),
    /// `EnemySoundQueueView::QueueSoundCue(cue, positionX)`.
    SoundCue { cue: i32, position_x: f32 },
    /// `ItemManager::Spawn(position, 8, 0xffffffff, -PI/2, 0.6)`.
    ItemSpawn { position: Float3 },
}

/// Type-0 `EnemyLaserType0RequestView` request fields.
#[derive(Clone, Debug, PartialEq)]
pub struct StraightLaserRequest {
    pub position: Float3,
    pub angle: f32,
    pub maximum_length: f32,
    pub initial_length: f32,
    pub terminal_distance: f32,
    pub width: f32,
    pub speed: f32,
    pub sprite_type: i16,
    pub color: i16,
    pub flags: u32,
    pub commands: [BulletTransform; 18],
}

impl Default for StraightLaserRequest {
    fn default() -> Self {
        Self {
            position: Float3::ZERO,
            angle: 0.0,
            maximum_length: 0.0,
            initial_length: 0.0,
            terminal_distance: 0.0,
            width: 0.0,
            speed: 0.0,
            sprite_type: 0,
            color: 0,
            flags: 0,
            commands: [BulletTransform::default(); 18],
        }
    }
}

/// Type-1 `EnemyLaserType1RequestView` request fields.
#[derive(Clone, Debug, PartialEq)]
pub struct TimedLaserRequest {
    pub position: Float3,
    pub velocity: Float3,
    pub angle: f32,
    pub angular_velocity: f32,
    pub maximum_length: f32,
    pub initial_length: f32,
    pub width: f32,
    pub grow_speed: f32,
    pub wait_frames: i32,
    pub grow_frames: i32,
    pub hold_frames: i32,
    pub shrink_frames: i32,
    pub sprite_type: i16,
    pub color: i16,
    pub flags: u32,
    pub commands: [BulletTransform; 18],
}

impl Default for TimedLaserRequest {
    fn default() -> Self {
        Self {
            position: Float3::ZERO,
            velocity: Float3::ZERO,
            angle: 0.0,
            angular_velocity: 0.0,
            maximum_length: 0.0,
            initial_length: 0.0,
            width: 0.0,
            grow_speed: 8.0,
            wait_frames: 0,
            grow_frames: 0,
            hold_frames: 0,
            shrink_frames: 0,
            sprite_type: 0,
            color: 0,
            flags: 0,
            commands: [BulletTransform::default(); 18],
        }
    }
}

/// Straight-laser runtime/command state.
#[derive(Clone, Debug, PartialEq)]
pub struct StraightLaserState {
    pub request: StraightLaserRequest,
    pub command_index: usize,
    pub acceleration_timer: Timer,
    pub acceleration: f32,
    pub acceleration_angle: f32,
    pub vector_timer: Timer,
    pub vector_duration: i32,
    pub vector_acceleration: Float3,
    pub angular_timer: Timer,
    pub angular_acceleration: f32,
    pub angular_speed: f32,
    pub angular_duration: i32,
    pub turn_timer: Timer,
    pub turn_duration: i32,
    pub turn_angle: f32,
    pub turn_speed: f32,
    pub turn_count: i32,
    pub turn_completed: i32,
    pub reflection_speed: f32,
    pub feature_delay_timer: Timer,
    pub despawn_timer: Timer,
    pub blend_timer: Timer,
    pub blend_duration: i32,
    pub blend_start: f32,
    pub blend_end: f32,
}

impl Default for StraightLaserState {
    fn default() -> Self {
        Self {
            request: StraightLaserRequest::default(),
            command_index: 0,
            acceleration_timer: Timer::new(),
            acceleration: 0.0,
            acceleration_angle: 0.0,
            vector_timer: Timer::new(),
            vector_duration: 0,
            vector_acceleration: Float3::ZERO,
            angular_timer: Timer::new(),
            angular_acceleration: 0.0,
            angular_speed: 0.0,
            angular_duration: 0,
            turn_timer: Timer::new(),
            turn_duration: 0,
            turn_angle: 0.0,
            turn_speed: 0.0,
            turn_count: 0,
            turn_completed: 0,
            reflection_speed: 0.0,
            feature_delay_timer: Timer::new(),
            despawn_timer: Timer::new(),
            blend_timer: Timer::new(),
            blend_duration: 0,
            blend_start: 0.0,
            blend_end: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimedLaserState {
    pub request: TimedLaserRequest,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LaserKind {
    Straight(Box<StraightLaserState>),
    Timed(Box<TimedLaserState>),
}

pub struct Laser {
    pub id: u32,
    /// Shared `unknown00C` / state word: 1 = canceled/removable.
    pub state: u32,
    pub timer: Timer,
    pub position: Float3,
    pub velocity: Float3,
    pub angle: f32,
    pub length: f32,
    pub width: f32,
    pub grow_speed: f32,
    pub traveled: f32,
    pub removal_phase: u8,
    pub flags: u32,
    pub sound_id: i32,
    pub hold_timer: Timer,
    pub primary_vm: AnmVm,
    pub secondary_vm: AnmVm,
    pub kind: LaserKind,
}

impl Laser {
    pub fn color(&self) -> i16 {
        match &self.kind {
            LaserKind::Straight(data) => data.request.color,
            LaserKind::Timed(data) => data.request.color,
        }
    }

    pub fn sprite_type(&self) -> i16 {
        match &self.kind {
            LaserKind::Straight(data) => data.request.sprite_type,
            LaserKind::Timed(data) => data.request.sprite_type,
        }
    }

    pub fn request_max_length(&self) -> f32 {
        match &self.kind {
            LaserKind::Straight(data) => data.request.maximum_length,
            LaserKind::Timed(data) => data.request.maximum_length,
        }
    }

    pub fn set_request_max_length(&mut self, value: f32) {
        match &mut self.kind {
            LaserKind::Straight(data) => data.request.maximum_length = value,
            LaserKind::Timed(data) => data.request.maximum_length = value,
        }
    }

    pub fn is_straight(&self) -> bool {
        matches!(self.kind, LaserKind::Straight(_))
    }
}

pub struct LaserManager {
    pub lasers: Vec<Laser>,
    pub next_id: u32,
    pub effect_resource: Option<LoadedId>,
    pub events: Vec<LaserEvent>,
    pub cancel_position: Float3,
}

impl LaserManager {
    pub fn new(effect_resource: Option<LoadedId>) -> Self {
        Self {
            lasers: Vec::new(),
            next_id: 0,
            effect_resource,
            events: Vec::new(),
            cancel_position: Float3::ZERO,
        }
    }

    pub fn active_count(&self) -> usize {
        self.lasers.iter().filter(|laser| laser.state != 1).count()
    }

    pub fn clear(&mut self) {
        self.lasers.clear();
        self.cancel_position = Float3::ZERO;
    }

    pub fn find(&self, id: u32) -> Option<&Laser> {
        self.lasers.iter().find(|laser| laser.id == id)
    }

    pub fn find_mut(&mut self, id: u32) -> Option<&mut Laser> {
        self.lasers.iter_mut().find(|laser| laser.id == id)
    }

    fn allocate_internal_id(&mut self) -> Option<u32> {
        if self.lasers.len() >= LASER_POOL_SIZE {
            return None;
        }
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        Some(self.next_id)
    }

    fn make_straight_laser(
        &self,
        id: u32,
        request: StraightLaserRequest,
        anm: &mut AnmManager,
    ) -> Laser {
        let mut timer = Timer::new();
        timer.set_current(0);
        let mut hold_timer = Timer::new();
        hold_timer.set_current(30);
        let mut primary_vm = AnmVm::default();
        let mut secondary_vm = AnmVm::default();
        start_laser_animations(
            anm,
            self.effect_resource,
            &mut primary_vm,
            &mut secondary_vm,
            request.sprite_type,
            request.color,
            request.flags & 1 != 0,
        );
        let velocity = from_angle_magnitude(request.angle, request.speed);
        Laser {
            id,
            state: 2,
            timer,
            position: request.position,
            velocity,
            angle: request.angle,
            length: request.initial_length,
            width: request.width,
            grow_speed: request.speed,
            traveled: if request.initial_length > 0.0 { 0.01 } else { 0.0 },
            removal_phase: 0,
            flags: 0,
            sound_id: LASER_TURN_SOUND,
            hold_timer,
            primary_vm,
            secondary_vm,
            kind: LaserKind::Straight(Box::new(StraightLaserState {
                request,
                reflection_speed: 0.0,
                ..StraightLaserState::default()
            })),
        }
    }

    fn make_timed_laser(
        &self,
        id: u32,
        request: TimedLaserRequest,
        anm: &mut AnmManager,
    ) -> Laser {
        let mut timer = Timer::new();
        timer.set_current(0);
        let mut primary_vm = AnmVm::default();
        let mut secondary_vm = AnmVm::default();
        start_laser_animations(
            anm,
            self.effect_resource,
            &mut primary_vm,
            &mut secondary_vm,
            request.sprite_type,
            request.color,
            request.flags & 2 != 0,
        );
        Laser {
            id,
            state: 3,
            timer,
            position: request.position,
            velocity: Float3::ZERO,
            angle: request.angle,
            length: request.initial_length,
            width: 2.0,
            grow_speed: request.grow_speed,
            traveled: 0.0,
            removal_phase: 0,
            flags: 0,
            sound_id: LASER_TURN_SOUND,
            hold_timer: Timer::new(),
            primary_vm,
            secondary_vm,
            kind: LaserKind::Timed(Box::new(TimedLaserState { request })),
        }
    }

    /// Spawns a type-0 straight laser with the id allocated by the enemy ECL
    /// dispatcher. Returns 0 when the 256-laser pool is full.
    pub fn spawn_line(
        &mut self,
        id: u32,
        request: StraightLaserRequest,
        anm: &mut AnmManager,
    ) -> u32 {
        if self.lasers.len() >= LASER_POOL_SIZE || id == 0 {
            return 0;
        }
        let laser = self.make_straight_laser(id, request, anm);
        self.lasers.push(laser);
        self.next_id = id;
        id
    }

    /// Spawns a type-1 timed laser with the id allocated by the enemy ECL
    /// dispatcher. Returns 0 when the 256-laser pool is full.
    pub fn spawn_timed(
        &mut self,
        id: u32,
        request: TimedLaserRequest,
        anm: &mut AnmManager,
    ) -> u32 {
        if self.lasers.len() >= LASER_POOL_SIZE || id == 0 {
            return 0;
        }
        let laser = self.make_timed_laser(id, request, anm);
        self.lasers.push(laser);
        self.next_id = id;
        id
    }

    fn spawn_child_straight(&mut self, request: StraightLaserRequest, anm: &mut AnmManager) {
        if let Some(id) = self.allocate_internal_id() {
            let laser = self.make_straight_laser(id, request, anm);
            self.lasers.push(laser);
            self.next_id = id;
        }
    }

    /// `ECL_LASER_SET_POS`: writes `position` (z=0).
    pub fn set_position(&mut self, id: i32, x: f32, y: f32) -> bool {
        if let Some(laser) = self.find_mut(id as u32) {
            laser.position = Float3::new(x, y, 0.0);
            true
        } else {
            false
        }
    }

    /// `ECL_LASER_SET_VEC`: raw 12-byte vector write at object +0x430
    /// (type-1 request velocity; type-0 request angle/max/initial fields).
    pub fn set_vector(&mut self, id: i32, x: f32, y: f32) -> bool {
        let Some(laser) = self.find_mut(id as u32) else {
            return false;
        };
        match &mut laser.kind {
            LaserKind::Straight(data) => {
                data.request.angle = x;
                data.request.maximum_length = y;
                data.request.initial_length = 0.0;
            }
            LaserKind::Timed(data) => {
                data.request.velocity = Float3::new(x, y, 0.0);
            }
        }
        true
    }

    /// `ECL_LASER_SET_F48/F44/F3C/F440`: field index is `opcode - 0x19e`
    /// (2 = growSpeed, 3 = width, 4 = angle, 5 = request +0x440).
    pub fn set_scalar(&mut self, id: i32, field: u8, value: f32) -> bool {
        let Some(laser) = self.find_mut(id as u32) else {
            return false;
        };
        match field {
            2 => laser.grow_speed = value,
            3 => laser.width = value,
            4 => laser.angle = value,
            5 => match &mut laser.kind {
                LaserKind::Straight(data) => data.request.width = value,
                LaserKind::Timed(data) => data.request.angular_velocity = value,
            },
            _ => {}
        }
        true
    }

    /// `EnemyEffectWaitManager::ApplyPatternCancel` (0x41C800): circular
    /// cancellation sweep with per-laser splitting.
    pub fn apply_pattern_cancel(
        &mut self,
        anm: &mut AnmManager,
        position: Float3,
        radius: f32,
        mode: i32,
    ) -> u32 {
        self.cancel_position = position;
        let initial_len = self.lasers.len();
        let mut applied = 0u32;
        let mut i = 0usize;
        while i < initial_len && i < self.lasers.len() {
            let mut laser = self.lasers.remove(i);
            if laser.state != 1 {
                let mut spawns = Vec::new();
                let hits = {
                    let mut ctx = CollisionEnv {
                        anm,
                        events: &mut self.events,
                        effect_resource: self.effect_resource,
                        spawns: &mut spawns,
                    };
                    cancel_circle(&mut laser, position, radius, mode, &mut ctx)
                };
                applied = applied.wrapping_add(hits as u32);
                self.lasers.insert(i, laser);
                for request in spawns {
                    self.spawn_child_straight(request, anm);
                }
            } else {
                self.lasers.insert(i, laser);
            }
            i += 1;
        }
        applied
    }

    /// `EnemyApplyBulletClear` / `ApplyClear(mode)`: clears every active laser
    /// with the given item-conversion mode.
    pub fn cancel_all(&mut self, anm: &mut AnmManager, convert: i32) -> i32 {
        let effect_resource = self.effect_resource;
        let events = &mut self.events;
        for laser in &mut self.lasers {
            if laser.state == 1 {
                continue;
            }
            let mut ctx = CollisionEnv {
                anm,
                events,
                effect_resource,
                spawns: &mut Vec::new(),
            };
            let _ = clear_laser_all(laser, convert, &mut ctx);
        }
        1
    }

    /// `EnemyLaserManagerStorageView::UpdateLinkedLasers` (0x41C330).
    pub fn update(
        &mut self,
        anm: &mut AnmManager,
        player: &mut Player,
        boss_position: Option<Float3>,
        primary_resource: Option<LoadedId>,
        message_active: bool,
    ) {
        let mut i = 0usize;
        while i < self.lasers.len() {
            let mut laser = self.lasers.remove(i);
            let expired = if laser.removal_phase != 0 {
                laser.removal_phase = laser.removal_phase.wrapping_add(1);
                laser.removal_phase >= 2
            } else {
                false
            };
            if expired || laser.state == 1 {
                continue;
            }
            let mut spawns = Vec::new();
            let result = update_laser(
                &mut laser,
                anm,
                player,
                boss_position,
                primary_resource,
                self.effect_resource,
                message_active,
                &mut self.events,
                &mut spawns,
            );
            if result != 0 {
                for request in spawns {
                    self.spawn_child_straight(request, anm);
                }
                continue;
            }
            laser.timer.tick();
            self.lasers.insert(i, laser);
            for request in spawns {
                self.spawn_child_straight(request, anm);
            }
            i += 1;
        }
    }

    /// Draw-chain callback: draws all non-canceled laser beam/tip VMs.
    pub fn draw(&mut self, anm: &mut AnmManager, rec: &mut Recorder) {
        for laser in &mut self.lasers {
            if laser.state != 1 {
                draw_laser(laser, anm, rec);
            }
        }
    }
}

fn from_angle_magnitude(angle: f32, magnitude: f32) -> Float3 {
    Float3::new(
        fmath::cos_f(angle) * magnitude,
        fmath::sin_f(angle) * magnitude,
        0.0,
    )
}

fn laser_outside_playfield(point: Float3, extent_x: f32, extent_y: f32) -> bool {
    point.x + extent_x <= LASER_PLAYFIELD_MIN_X
        || point.x - extent_x >= LASER_PLAYFIELD_MAX_X
        || point.y + extent_y <= LASER_PLAYFIELD_MIN_Y
        || point.y - extent_y >= LASER_PLAYFIELD_MAX_Y
}

fn angle_to_player(player_position: Float3, position: Float3) -> f32 {
    let dx = player_position.x - position.x;
    let dy = player_position.y - position.y;
    if dy == 0.0 && dx == 0.0 {
        fmath::PI * 0.5
    } else {
        fmath::atan2_f(dy, dx)
    }
}

fn start_laser_animations(
    anm: &mut AnmManager,
    resource: Option<LoadedId>,
    beam: &mut AnmVm,
    tip: &mut AnmVm,
    sprite_type: i16,
    color: i16,
    additive: bool,
) {
    if let Some(loaded) = resource {
        let base = BULLET_SPRITE_SCRIPT_BASE
            .get(sprite_type.max(0) as usize)
            .copied()
            .unwrap_or(0);
        anm.load_script_ref(beam, loaded, base.wrapping_add(i32::from(color)));
        beam.pending_interrupt = 2;
        anm.execute_standalone_vm(beam);
        if additive {
            beam.flags = (beam.flags & !0x20) | 0x10;
        }
        beam.flags = (beam.flags & 0xfc63_ffff) | 0x0060_0000;

        anm.load_script_ref(tip, loaded, 0x103i32.wrapping_add(i32::from(color)));
        tip.pending_interrupt = 2;
        anm.execute_standalone_vm(tip);
        tip.flags = (tip.flags & !0x20) | 0x10;
        tip.flags = (tip.flags & 0xfc7f_ffff) | 0x0040_0000;
    } else {
        if additive {
            beam.flags = (beam.flags & !0x20) | 0x10;
        }
        beam.flags = (beam.flags & 0xfc63_ffff) | 0x0060_0000;
        tip.flags = (tip.flags & !0x20) | 0x10;
        tip.flags = (tip.flags & 0xfc7f_ffff) | 0x0040_0000;
    }
}

struct CollisionEnv<'a> {
    anm: &'a mut AnmManager,
    events: &'a mut Vec<LaserEvent>,
    effect_resource: Option<LoadedId>,
    spawns: &'a mut Vec<StraightLaserRequest>,
}

impl CollisionEnv<'_> {
    fn spawn_effect(&mut self, color: i16, position: Float3) {
        if let Some(loaded) = self.effect_resource {
            let script = i32::from(color) * 2 + LASER_EFFECT_SCRIPT_BASE;
            self.anm.create_vm_at_world(loaded, script, position, 0);
        }
    }

    fn spawn_faith(&mut self, position: Float3) {
        self.events.push(LaserEvent::ItemSpawn { position });
    }
}

fn execute_vm_if_loaded(anm: &mut AnmManager, vm: &mut AnmVm) {
    if vm.anm_file.is_some() {
        anm.execute_standalone_vm(vm);
    }
}

fn draw_laser(laser: &mut Laser, anm: &mut AnmManager, rec: &mut Recorder) {
    let screen = Float3::new(
        laser.position.x + 224.0,
        laser.position.y + 16.0,
        laser.position.z,
    );
    laser.primary_vm.position = screen;
    laser.primary_vm.rotation.z =
        fmath::add_normalize_angle(laser.angle, fmath::PI * 0.5);
    laser.primary_vm.flags |= 4;
    anm.draw_external_vm(&mut laser.primary_vm, rec);
    if laser.traveled == 0.0 {
        laser.secondary_vm.position = screen;
        anm.draw_external_vm(&mut laser.secondary_vm, rec);
    }
}

#[allow(clippy::neg_cmp_op_on_partial_ord)]
fn clear_laser_all(laser: &mut Laser, convert: i32, ctx: &mut CollisionEnv<'_>) -> i32 {
    let color = laser.color();
    let angle = laser.angle;
    let length = laser.length;
    let position = laser.position;
    let straight = laser.is_straight();
    let mut step = from_angle_magnitude(angle, 6.0);
    step.z = 0.0;
    let mut point = Float3::new(
        step.x + position.x,
        step.y + position.y,
        position.z,
    );
    let step2 = Float3::new(step.x * 2.0, step.y * 2.0, 0.0);
    let mut distance = 6.0f32;
    let mut count = 0;
    if 12.0 < length {
        loop {
            count += 1;
            if straight || !laser_outside_playfield(point, 16.0, 16.0) {
                ctx.spawn_effect(color, point);
                if convert != 0 && !laser_outside_playfield(point, 32.0, 32.0) {
                    ctx.spawn_faith(point);
                }
            }
            point.x += step2.x;
            point.y += step2.y;
            point.z += step2.z;
            distance += 12.0;
            if !(distance + 6.0 < length) {
                break;
            }
        }
    }
    laser.state = 1;
    count
}

enum SweepRegion {
    Box { center: Float3, size: Float3 },
    Circle { center: Float3, radius: f32 },
}

#[allow(clippy::neg_cmp_op_on_partial_ord)]
fn sample_hits(
    laser: &Laser,
    region: &SweepRegion,
    capture: i32,
    ctx: &mut CollisionEnv<'_>,
) -> (Vec<bool>, f32, Float3) {
    let straight = laser.is_straight();
    let color = laser.color();
    let angle = laser.angle;
    let length = laser.length;
    let position = laser.position;
    let mut step = from_angle_magnitude(angle, 6.0);
    step.z = 0.0;
    let step12 = Float3::new(step.x * 2.0, step.y * 2.0, 0.0);
    let mut sample = Float3::new(
        step.x + position.x,
        step.y + position.y,
        position.z,
    );
    let mut distance = 6.0f32;
    let mut hits = Vec::new();
    let max_hits = 8192usize;
    while hits.len() < max_hits
        && if straight {
            distance + 6.0 <= length
        } else {
            distance + 6.0 < length
        }
    {
        let hit = match region {
            SweepRegion::Box { center, size } => {
                let min_x = center.x - size.x * 0.5;
                let min_y = center.y - size.y * 0.5;
                let max_x = center.x + size.x * 0.5;
                let max_y = center.y + size.y * 0.5;
                !(sample.x < min_x)
                    && !(sample.x > max_x)
                    && !(sample.y < min_y)
                    && !(sample.y > max_y)
            }
            SweepRegion::Circle { center, radius } => {
                let dx = center.x - sample.x;
                let dy = center.y - sample.y;
                !(dx * dx + dy * dy > radius * radius)
            }
        };
        if hit {
            if capture != 0 && !laser_outside_playfield(sample, 32.0, 32.0) {
                ctx.spawn_faith(sample);
            }
            ctx.spawn_effect(color, sample);
        }
        hits.push(hit);
        sample.x += step12.x;
        sample.y += step12.y;
        sample.z += step12.z;
        distance += 12.0;
    }
    (hits, step12.x, Float3::new(step12.x, step12.y, step12.z))
}

fn split_type0(
    laser: &mut Laser,
    hits: &[bool],
    step12: Float3,
    original_position: Float3,
    ctx: &mut CollisionEnv<'_>,
) -> i32 {
    let hit_count = hits.iter().filter(|&&hit| hit).count();
    if hit_count == 0 {
        return 0;
    }
    let sample_count = hits.len();
    if hit_count >= sample_count {
        laser.removal_phase = 1;
        return hit_count as i32;
    }
    let mut sample_index = 0usize;
    while sample_index < sample_count && hits[sample_index] {
        sample_index += 1;
    }
    if sample_index > 0 {
        laser.position.x += step12.x * sample_index as f32;
        laser.position.y += step12.y * sample_index as f32;
        let prefix_distance = sample_index as f32 * 12.0;
        laser.length -= prefix_distance;
        if laser.length > 18.0 {
            laser.set_request_max_length(laser.length);
            laser.traveled = prefix_distance;
        } else {
            laser.removal_phase = 1;
            return hit_count as i32;
        }
    }
    let mut first_run = 0usize;
    while sample_index < sample_count && !hits[sample_index] {
        sample_index += 1;
        first_run += 1;
    }
    if sample_index >= sample_count {
        return hit_count as i32;
    }
    let first_length = first_run as f32 * 12.0;
    let target_max = laser.request_max_length();
    laser.set_request_max_length(target_max - (laser.length - first_length));
    laser.length = first_length;
    if first_length < 18.0 {
        laser.removal_phase = 1;
    }
    let parent_request = match &laser.kind {
        LaserKind::Straight(data) => data.request.clone(),
        LaserKind::Timed(_) => return hit_count as i32,
    };
    while sample_index < sample_count {
        while sample_index < sample_count && hits[sample_index] {
            sample_index += 1;
        }
        if sample_index >= sample_count {
            break;
        }
        let run_start = sample_index;
        let mut run = 0usize;
        while sample_index < sample_count && !hits[sample_index] {
            sample_index += 1;
            run += 1;
        }
        let run_length = run as f32 * 12.0;
        if run_length > 18.0 {
            let mut child = parent_request.clone();
            child.initial_length = run_length;
            child.maximum_length = run_length;
            child.position = Float3::new(
                original_position.x + step12.x * run_start as f32,
                original_position.y + step12.y * run_start as f32,
                original_position.z,
            );
            ctx.spawns.push(child);
        }
    }
    hit_count as i32
}

fn split_type1(
    laser: &mut Laser,
    hits: &[bool],
    step12: Float3,
    original_position: Float3,
    ctx: &mut CollisionEnv<'_>,
) -> i32 {
    let hit_count = hits.iter().filter(|&&hit| hit).count();
    if hit_count == 0 {
        return 0;
    }
    let sample_count = hits.len();
    let mut sample_index = 0usize;
    while sample_index < sample_count && hits[sample_index] {
        sample_index += 1;
    }
    if sample_index != 0 {
        laser.length = 0.0;
    } else {
        let mut prefix_length = 0usize;
        while sample_index < sample_count && !hits[sample_index] {
            sample_index += 1;
            prefix_length += 1;
        }
        if sample_index >= sample_count {
            return hit_count as i32;
        }
        laser.length = prefix_length as f32 * 12.0;
    }
    let (sprite_type, color, maximum_length, width) = match &laser.kind {
        LaserKind::Timed(data) => (
            data.request.sprite_type,
            data.request.color,
            data.request.maximum_length,
            laser.width,
        ),
        LaserKind::Straight(_) => return hit_count as i32,
    };
    let angle = laser.angle;
    while sample_index < sample_count {
        while sample_index < sample_count && hits[sample_index] {
            sample_index += 1;
        }
        if sample_index >= sample_count {
            break;
        }
        let gap_start = sample_index;
        let mut gap_length = 0usize;
        while sample_index < sample_count && !hits[sample_index] {
            sample_index += 1;
            gap_length += 1;
        }
        let length = gap_length as f32 * 12.0;
        let mut child = StraightLaserRequest {
            position: Float3::new(
                original_position.x + step12.x * gap_start as f32,
                original_position.y + step12.y * gap_start as f32,
                original_position.z,
            ),
            angle,
            maximum_length: length,
            initial_length: length,
            terminal_distance: maximum_length - gap_start as f32 * 12.0,
            width,
            speed: 8.0,
            sprite_type,
            color,
            flags: 0,
            commands: [BulletTransform::default(); 18],
        };
        child.speed = 8.0;
        ctx.spawns.push(child);
    }
    hit_count as i32
}

fn cancel_box(
    laser: &mut Laser,
    center: Float3,
    size: Float3,
    capture: i32,
    ctx: &mut CollisionEnv<'_>,
) -> i32 {
    let original_position = laser.position;
    let region = SweepRegion::Box { center, size };
    let (hits, _, step12) = sample_hits(laser, &region, capture, ctx);
    if laser.is_straight() {
        split_type0(laser, &hits, step12, original_position, ctx)
    } else {
        split_type1(laser, &hits, step12, original_position, ctx)
    }
}

fn cancel_circle(
    laser: &mut Laser,
    center: Float3,
    radius: f32,
    capture: i32,
    ctx: &mut CollisionEnv<'_>,
) -> i32 {
    let original_position = laser.position;
    let region = SweepRegion::Circle { center, radius };
    let (hits, _, step12) = sample_hits(laser, &region, capture, ctx);
    if laser.is_straight() {
        split_type0(laser, &hits, step12, original_position, ctx)
    } else {
        split_type1(laser, &hits, step12, original_position, ctx)
    }
}

#[allow(clippy::neg_cmp_op_on_partial_ord)]
fn check_point(laser: &Laser, point: Float3, radius: f32) -> i32 {
    let relative = Float3::new(
        point.x - laser.position.x,
        point.y - laser.position.y,
        point.z - laser.position.z,
    );
    let sine = fmath::sin_f(-laser.angle);
    let cosine = fmath::cos_f(-laser.angle);
    let local_x = relative.x * cosine - relative.y * sine;
    let local_y = relative.x * sine + relative.y * cosine;
    let forward_near = local_x - radius;
    let transverse_near = local_y - radius;
    let forward_far = local_x + radius;
    let transverse_far = local_y + radius;
    if !(forward_near > laser.length)
        && !(transverse_near > laser.width * 0.5)
        && !(forward_far < 0.0)
        && !(transverse_far < laser.width * -0.5)
    {
        2
    } else {
        0
    }
}

/// Public helper matching `EnemyLaserManagerStorageView::AccumulatePointChecks`.
pub fn accumulate_point_checks(manager: &LaserManager, point: Float3, radius: f32) -> i32 {
    let mut total = 0i32;
    for laser in &manager.lasers {
        if laser.state != 1 {
            total = total.wrapping_add(check_point(laser, point, radius));
        }
    }
    total
}

#[allow(clippy::too_many_arguments)]
fn straight_run_commands(
    data: &mut StraightLaserState,
    flags: &mut u32,
    grow_speed: f32,
    angle: f32,
    position: Float3,
    player_position: Float3,
    laser_id: &mut u32,
    primary_vm: &mut AnmVm,
    sound_id: i32,
    anm: &mut AnmManager,
    effect_resource: Option<LoadedId>,
    events: &mut Vec<LaserEvent>,
) {
    while data.command_index < 18 {
        let index = data.command_index;
        let command = data.request.commands[index];
        let opcode = command.kind as u32;
        if opcode == 0 {
            return;
        }
        if command.allow_while_active == 0 && *flags != 0 {
            return;
        }
        if opcode == 0x8000_0000 {
            data.command_index += 1;
            continue;
        }
        match opcode {
            0x1 => {
                *flags |= LASER_FLAG_ACCELERATION;
                data.acceleration_timer.set_current(0);
            }
            0x10 => {
                *flags |= LASER_FLAG_VECTOR_ACCELERATION;
                data.acceleration = command.float0;
                let selected_angle = if command.float1 <= -990.0 {
                    angle
                } else if command.float1 >= 990.0 {
                    angle_to_player(player_position, position)
                } else {
                    command.float1
                };
                data.acceleration_angle = selected_angle;
                data.vector_timer.set_current(0);
                data.vector_duration = command.int0;
                data.vector_acceleration = from_angle_magnitude(selected_angle, data.acceleration);
                if index != 0 && sound_id >= 0 {
                    events.push(LaserEvent::SoundSample(sound_id));
                }
            }
            0x20 => {
                *flags |= LASER_FLAG_ANGULAR_ACCELERATION;
                data.angular_acceleration = command.float0;
                data.angular_speed = command.float1;
                data.angular_timer.set_current(0);
                data.angular_duration = command.int0;
                if index != 0 && sound_id >= 0 {
                    events.push(LaserEvent::SoundSample(sound_id));
                }
            }
            0x40 | 0x80 | 0x100 => {
                *flags |= opcode;
                data.turn_angle = command.float0;
                data.turn_speed = if command.float1 > -999.0 {
                    command.float1
                } else {
                    grow_speed
                };
                data.turn_timer.set_current(0);
                data.turn_duration = command.int0;
                data.turn_count = command.int1;
                data.turn_completed = 0;
            }
            0x400 | 0x800 | 0x800_0000 => {
                if command.int0 > 0 {
                    *flags |= opcode;
                    data.reflection_speed = if command.float0 >= 0.0 {
                        command.float0
                    } else {
                        grow_speed
                    };
                    data.request.commands[index].int0 -= 1;
                }
            }
            0x4000 => {
                let base = BULLET_SPRITE_SCRIPT_BASE
                    .get(command.int0.max(0) as usize)
                    .copied()
                    .unwrap_or(0);
                if let Some(loaded) = effect_resource {
                    anm.load_script_ref(
                        primary_vm,
                        loaded,
                        base.wrapping_add(command.int1),
                    );
                }
            }
            0x8000 => {
                *flags |= LASER_FLAG_LEAVE_PLAYFIELD_DELAY;
                data.feature_delay_timer.set_current(command.int0);
            }
            0x20_000 => {
                events.push(LaserEvent::SoundCue {
                    cue: command.int0,
                    position_x: position.x,
                });
            }
            0x10_0000 => {
                *flags |= LASER_FLAG_DESPAWN;
                data.despawn_timer.set_current(command.int0);
            }
            0x20_0000 => {
                *flags |= LASER_FLAG_SET_WIDTH;
                data.despawn_timer.set_current(command.int0);
            }
            0x100_0000 => {
                *laser_id = command.int0 as u32;
                data.command_index += 1;
                continue;
            }
            0x200_0000 => {
                data.command_index = command.int0.max(0) as usize;
                continue;
            }
            0x400_0000 => {
                *flags |= LASER_FLAG_BLEND;
                data.blend_start = command.float0;
                data.blend_end = command.float1;
                data.blend_timer.set_current(0);
                data.blend_duration = command.int0;
            }
            _ => {}
        }
        data.command_index += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn update_laser(
    laser: &mut Laser,
    anm: &mut AnmManager,
    player: &mut Player,
    boss_position: Option<Float3>,
    primary_resource: Option<LoadedId>,
    effect_resource: Option<LoadedId>,
    message_active: bool,
    events: &mut Vec<LaserEvent>,
    spawns: &mut Vec<StraightLaserRequest>,
) -> i32 {
    match &laser.kind {
        LaserKind::Timed(_) => update_timed_laser(
            laser,
            anm,
            player,
            boss_position,
            primary_resource,
            effect_resource,
            message_active,
            events,
            spawns,
        ),
        LaserKind::Straight(_) => update_straight_laser(
            laser,
            anm,
            player,
            primary_resource,
            effect_resource,
            message_active,
            events,
            spawns,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn update_straight_laser(
    laser: &mut Laser,
    anm: &mut AnmManager,
    player: &mut Player,
    primary_resource: Option<LoadedId>,
    effect_resource: Option<LoadedId>,
    message_active: bool,
    events: &mut Vec<LaserEvent>,
    spawns: &mut Vec<StraightLaserRequest>,
) -> i32 {
    let player_position = player.draw_position;
    let collision;
    {
        let Laser {
            id,
            state: _,
            timer: _,
            position,
            velocity,
            angle,
            length,
            width,
            grow_speed,
            traveled,
            removal_phase: _,
            flags,
            sound_id,
            hold_timer,
            primary_vm,
            secondary_vm: _,
            kind,
        } = laser;
        let LaserKind::Straight(data) = kind else {
            return 0;
        };
        let sound = *sound_id;
        straight_run_commands(
            data,
            flags,
            *grow_speed,
            *angle,
            *position,
            player_position,
            id,
            primary_vm,
            sound,
            anm,
            effect_resource,
            events,
        );
        let g_speed = anm_game_speed();
        if *flags != 0 {
            if *flags & LASER_FLAG_ACCELERATION != 0 {
                // Motion0001: empty handler in the target.
            }
            if *flags & LASER_FLAG_VECTOR_ACCELERATION != 0 {
                if data.vector_timer.current >= data.vector_duration {
                    *flags &= !LASER_FLAG_VECTOR_ACCELERATION;
                } else {
                    *grow_speed += g_speed * data.acceleration;
                    velocity.x += g_speed * data.vector_acceleration.x;
                    velocity.y += g_speed * data.vector_acceleration.y;
                    velocity.z += g_speed * data.vector_acceleration.z;
                    if velocity.x.abs() > 0.0001 || velocity.y.abs() > 0.0001 {
                        *angle = fmath::atan2_f(velocity.y, velocity.x);
                    }
                }
                data.vector_timer.tick();
            }
            if *flags & LASER_FLAG_ANGULAR_ACCELERATION != 0 {
                data.angular_timer.tick();
            }
            if *flags & LASER_FLAG_TURN != 0 {
                let duration = data.turn_duration;
                let magnitude;
                if data.turn_timer.current >= duration {
                    if sound >= 0 {
                        events.push(LaserEvent::SoundSample(sound));
                    }
                    data.turn_completed += 1;
                    if data.turn_completed >= data.turn_count {
                        *flags &= !LASER_FLAG_TURN;
                    }
                    *angle += data.turn_angle;
                    *grow_speed = data.turn_speed;
                    magnitude = *grow_speed;
                    data.turn_timer.set_current(0);
                } else {
                    magnitude = if duration != 0 {
                        *grow_speed
                            - (*grow_speed * data.turn_timer.subframe) / duration as f32
                    } else {
                        *grow_speed
                    };
                }
                *velocity = from_angle_magnitude(*angle, magnitude);
                data.turn_timer.tick();
            }
            if *flags & (LASER_FLAG_SPEED_CHANGE | LASER_FLAG_TURN_REPEATED) != 0 {
                // Motion0080 / Motion0100 are empty handlers in the target.
            }
            if *flags & LASER_FLAG_REFLECT_BITS != 0 {
                let projected_dir = from_angle_magnitude(*angle, *length);
                let projected = Float3::new(
                    projected_dir.x + position.x,
                    projected_dir.y + position.y,
                    0.0,
                );
                let outside = projected.x < LASER_PLAYFIELD_MIN_X
                    || projected.x >= LASER_PLAYFIELD_MAX_X
                    || projected.y < LASER_PLAYFIELD_MIN_Y
                    || projected.y >= LASER_PLAYFIELD_MAX_Y;
                if outside {
                    if sound >= 0 {
                        events.push(LaserEvent::SoundSample(sound));
                    }
                    let mut fired = false;
                    let vertical_reflect = *flags & LASER_FLAG_REFLECT_BOTTOM == 0
                        && (projected.y < LASER_PLAYFIELD_MIN_Y
                            || (projected.y >= LASER_PLAYFIELD_MAX_Y
                                && *flags & LASER_FLAG_REFLECT_HORIZONTAL != 0));
                    if projected.x < LASER_PLAYFIELD_MIN_X
                        || projected.x >= LASER_PLAYFIELD_MAX_X
                    {
                        data.request.position = projected;
                        data.request.angle = fmath::add_normalize_angle(
                            -*angle - fmath::PI,
                            0.0,
                        );
                        data.request.speed = data.reflection_speed;
                        fired = true;
                        spawns.push(data.request.clone());
                    }
                    if vertical_reflect {
                        data.request.position = projected;
                        data.request.angle = -*angle;
                        data.request.speed = data.reflection_speed;
                        spawns.push(data.request.clone());
                    }
                    if fired || vertical_reflect {
                        *flags &= !LASER_FLAG_REFLECT_BITS;
                    }
                }
            }
            if *flags & LASER_FLAG_DESPAWN != 0 {
                data.despawn_timer.tick();
            }
            if *flags & LASER_FLAG_SET_WIDTH != 0 {
                data.despawn_timer.tick();
            }
            if *flags & LASER_FLAG_BLEND != 0 {
                data.blend_timer.tick();
            }
            if *flags & LASER_FLAG_LEAVE_PLAYFIELD_DELAY != 0 {
                if data.feature_delay_timer.current <= 0 {
                    *flags ^= LASER_FLAG_LEAVE_PLAYFIELD_DELAY;
                } else {
                    data.feature_delay_timer.add(-1.0);
                }
            }
        }
        let maximum_length = data.request.maximum_length;
        if *length < maximum_length {
            *length += g_speed * *grow_speed;
            if *length > maximum_length {
                *length = maximum_length;
            }
        } else {
            *traveled += g_speed * *grow_speed;
            position.x += g_speed * velocity.x;
            position.y += g_speed * velocity.y;
            position.z += g_speed * velocity.z;
            if data.request.terminal_distance > 0.0
                && *traveled + *length > data.request.terminal_distance
            {
                *length = data.request.terminal_distance - *traveled;
                data.request.maximum_length = *length;
                if *length <= 0.0 {
                    return 1;
                }
            }
        }
        if hold_timer.current <= 0 {
            let head_dir = from_angle_magnitude(*angle, *length);
            let head = Float3::new(
                head_dir.x + position.x,
                head_dir.y + position.y,
                head_dir.z + position.z,
            );
            if laser_outside_playfield(*position, *width, *width)
                && laser_outside_playfield(head, *width, *width)
            {
                return 1;
            }
        } else {
            hold_timer.add(-1.0);
        }
        if *length > 16.0 && *width > 3.0 {
            let point_dir = from_angle_magnitude(*angle, *length * 0.1);
            let point = Float3::new(
                point_dir.x + position.x,
                point_dir.y + position.y,
                point_dir.z + position.z,
            );
            let collision_width = if *width < 32.0 {
                *width * 0.5
            } else {
                *width - (*width + 16.0) * 0.5
            };
            collision = player.check_laser_contact(
                anm,
                primary_resource,
                point,
                *angle,
                collision_width,
                *length * 0.8,
                message_active,
            );
        } else {
            collision = 0;
        }
    }
    if collision == 1 {
        let player_pos = player.draw_position;
        let mut ctx = CollisionEnv {
            anm,
            events,
            effect_resource,
            spawns,
        };
        cancel_box(laser, player_pos, Float3::new(32.0, 32.0, 0.0), 0, &mut ctx);
    } else if collision == 2 && laser.timer.current % 5 == 0 {
        let player_pos = player.draw_position;
        if let Some(loaded) = effect_resource {
            anm.create_vm_at_world(loaded, LASER_GRAZE_EFFECT_SCRIPT, player_pos, 0);
        }
        events.push(LaserEvent::SoundCue {
            cue: LASER_GRAZE_SOUND_CUE,
            position_x: laser.position.x,
        });
    }
    if let Some(sprite) = laser.primary_vm.loaded_sprite {
        laser.primary_vm.flags |= 8;
        laser.primary_vm.scale_x = if sprite.width != 0.0 {
            laser.width / sprite.width
        } else {
            1.0
        };
        laser.primary_vm.scale_y = if sprite.height != 0.0 {
            laser.length / sprite.height
        } else {
            1.0
        };
    }
    execute_vm_if_loaded(anm, &mut laser.primary_vm);
    if laser.traveled == 0.0 {
        execute_vm_if_loaded(anm, &mut laser.secondary_vm);
    }
    0
}

#[allow(clippy::too_many_arguments)]
fn update_timed_laser(
    laser: &mut Laser,
    anm: &mut AnmManager,
    player: &mut Player,
    boss_position: Option<Float3>,
    primary_resource: Option<LoadedId>,
    effect_resource: Option<LoadedId>,
    message_active: bool,
    events: &mut Vec<LaserEvent>,
    spawns: &mut Vec<StraightLaserRequest>,
) -> i32 {
    let collision;
    {
        let Laser {
            id: _,
            state,
            timer,
            position,
            velocity: _,
            angle,
            length,
            width,
            grow_speed,
            traveled: _,
            removal_phase: _,
            flags: _,
            sound_id: _,
            hold_timer: _,
            primary_vm: _,
            secondary_vm: _,
            kind,
        } = laser;
        let LaserKind::Timed(data) = kind else {
            return 0;
        };
        let g_speed = anm_game_speed();
        if *length < data.request.maximum_length {
            *length += g_speed * *grow_speed;
            if *length > data.request.maximum_length {
                *length = data.request.maximum_length;
            }
        }
        *angle = fmath::add_normalize_angle(
            *angle,
            g_speed * data.request.angular_velocity,
        );
        if data.request.flags & 1 != 0
            && let Some(boss_position) = boss_position
        {
            *position = boss_position;
        }
        position.x += g_speed * data.request.velocity.x;
        position.y += g_speed * data.request.velocity.y;
        position.z += g_speed * data.request.velocity.z;

        match *state {
            3 => {
                if timer.current >= data.request.wait_frames {
                    timer.set_current(0);
                    *state = 4;
                }
            }
            4 => {
                if timer.current >= data.request.grow_frames {
                    timer.set_current(0);
                    *state = 2;
                    *width = data.request.width;
                    if timer.current >= data.request.hold_frames {
                        timer.set_current(0);
                        *state = 5;
                        if timer.current >= data.request.shrink_frames {
                            return 1;
                        }
                        if data.request.shrink_frames != 0 {
                            *width = data.request.width
                                - data.request.width * timer.subframe
                                    / data.request.shrink_frames as f32;
                        } else {
                            *width = data.request.width;
                        }
                    }
                } else if data.request.grow_frames != 0 {
                    *width = data.request.width * timer.subframe
                        / data.request.grow_frames as f32;
                } else {
                    *width = data.request.width;
                }
            }
            2 => {
                if timer.current >= data.request.hold_frames {
                    timer.set_current(0);
                    *state = 5;
                    if timer.current >= data.request.shrink_frames {
                        return 1;
                    }
                    if data.request.shrink_frames != 0 {
                        *width = data.request.width
                            - data.request.width * timer.subframe
                                / data.request.shrink_frames as f32;
                    } else {
                        *width = data.request.width;
                    }
                }
            }
            5 => {
                if timer.current >= data.request.shrink_frames {
                    return 1;
                }
                if data.request.shrink_frames != 0 {
                    *width = data.request.width
                        - data.request.width * timer.subframe
                            / data.request.shrink_frames as f32;
                } else {
                    *width = data.request.width;
                }
            }
            _ => {}
        }
        if (*state == 4 || *state == 2) && *length > 16.0 {
            let point_dir = from_angle_magnitude(*angle, *length * 0.1);
            let point = Float3::new(
                point_dir.x + position.x,
                point_dir.y + position.y,
                point_dir.z + position.z,
            );
            let collision_width = if *width < 32.0 {
                *width * 0.5
            } else {
                *width - (*width + 16.0) * 0.333_333_34
            };
            collision = player.check_laser_contact(
                anm,
                primary_resource,
                point,
                *angle,
                collision_width,
                *length * 0.8,
                message_active,
            );
        } else {
            collision = 0;
        }
    }
    if collision == 1 {
        let player_pos = player.draw_position;
        let mut ctx = CollisionEnv {
            anm,
            events,
            effect_resource,
            spawns,
        };
        cancel_box(laser, player_pos, Float3::new(32.0, 32.0, 0.0), 0, &mut ctx);
    } else if collision == 2 && laser.timer.current % 5 == 0 {
        let player_pos = player.draw_position;
        if let Some(loaded) = effect_resource {
            anm.create_vm_at_world(loaded, LASER_GRAZE_EFFECT_SCRIPT, player_pos, 0);
        }
        events.push(LaserEvent::SoundCue {
            cue: LASER_GRAZE_SOUND_CUE,
            position_x: laser.position.x,
        });
    }
    if let Some(sprite) = laser.primary_vm.loaded_sprite {
        laser.primary_vm.flags |= 8;
        laser.primary_vm.scale_x = if sprite.width != 0.0 {
            laser.width / sprite.width
        } else {
            1.0
        };
        laser.primary_vm.scale_y = if sprite.height != 0.0 {
            laser.length / sprite.height
        } else {
            1.0
        };
    }
    execute_vm_if_loaded(anm, &mut laser.primary_vm);
    if laser.traveled == 0.0 {
        execute_vm_if_loaded(anm, &mut laser.secondary_vm);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::enemy::BulletTransform;
    use crate::formats::sht::PlayerOptionData;

    fn test_player() -> Player {
        let data = PlayerOptionData::parse(vec![0u8; 0x120]).expect("unexpected unwrap");
        let mut player = Player::new(data, 0, 0, 0);
        player.highlight_timer.set_current(0);
        player
    }

    fn straight_request() -> StraightLaserRequest {
        StraightLaserRequest {
            position: Float3::new(0.0, 100.0, 0.0),
            angle: 0.0,
            maximum_length: 20.0,
            initial_length: 10.0,
            terminal_distance: 0.0,
            width: 8.0,
            speed: 4.0,
            sprite_type: 0,
            color: 0,
            flags: 0,
            commands: [BulletTransform::default(); 18],
        }
    }

    fn timed_request() -> TimedLaserRequest {
        TimedLaserRequest {
            position: Float3::new(0.0, 100.0, 0.0),
            velocity: Float3::ZERO,
            angle: 0.0,
            angular_velocity: 0.0,
            maximum_length: 16.0,
            initial_length: 0.0,
            width: 20.0,
            grow_speed: 8.0,
            wait_frames: 2,
            grow_frames: 2,
            hold_frames: 2,
            shrink_frames: 2,
            sprite_type: 0,
            color: 0,
            flags: 0,
            commands: [BulletTransform::default(); 18],
        }
    }

    #[test]
    fn straight_laser_extends_then_moves_and_ticks() {
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut manager = LaserManager::new(None);
        assert_eq!(manager.spawn_line(1, straight_request(), &mut anm), 1);
        assert_eq!(manager.active_count(), 1);
        {
            let laser = manager.find(1).expect("unexpected unwrap");
            assert_eq!(laser.state, 2);
            assert_eq!(laser.length, 10.0);
            assert_eq!(laser.width, 8.0);
            assert!(laser.traveled > 0.0);
            assert_eq!(laser.hold_timer.current, 30);
        }
        // Extension before movement.
        manager.update(&mut anm, &mut player, None, None, false);
        let laser = manager.find(1).expect("unexpected unwrap");
        assert_eq!(laser.length, 14.0);
        assert_eq!(laser.position, Float3::new(0.0, 100.0, 0.0));
        manager.update(&mut anm, &mut player, None, None, false);
        assert_eq!(manager.find(1).expect("unexpected unwrap").length, 18.0);
        manager.update(&mut anm, &mut player, None, None, false);
        assert_eq!(manager.find(1).expect("unexpected unwrap").length, 20.0);
        manager.update(&mut anm, &mut player, None, None, false);
        let laser = manager.find(1).expect("unexpected unwrap");
        assert_eq!(laser.position.x, 4.0);
        assert!(laser.traveled > 4.0);
        assert_eq!(laser.timer.current, 4);
    }

    #[test]
    fn straight_turn_command_changes_angle_and_plays_sound() {
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut manager = LaserManager::new(None);
        let mut request = straight_request();
        request.maximum_length = 100.0;
        request.initial_length = 100.0;
        request.speed = 8.0;
        request.commands[0] = BulletTransform::new(
            fmath::PI * 0.5,
            -1000.0,
            2,
            1,
            0x40,
            0,
        );
        manager.spawn_line(1, request, &mut anm);
        // First update: turn timer starts at 0, duration 2; advances and tick.
        manager.update(&mut anm, &mut player, None, None, false);
        assert!(manager.find(1).expect("unexpected unwrap").flags & LASER_FLAG_TURN != 0);
        // Second update current 1 < duration 2, decelerating magnitude.
        manager.update(&mut anm, &mut player, None, None, false);
        assert!(manager.find(1).expect("unexpected unwrap").flags & LASER_FLAG_TURN != 0);
        // Third update completes the turn: angle += PI/2, sound sample emitted.
        manager.update(&mut anm, &mut player, None, None, false);
        let laser = manager.find(1).expect("unexpected unwrap");
        assert!((laser.angle - fmath::PI * 0.5).abs() < 1e-4);
        assert_eq!(laser.flags & LASER_FLAG_TURN, 0);
        assert!(manager
            .events
            .iter()
            .any(|event| matches!(event, LaserEvent::SoundSample(24))));
    }

    #[test]
    fn timed_laser_runs_phase_machine_and_expires() {
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut manager = LaserManager::new(None);
        manager.spawn_timed(1, timed_request(), &mut anm);
        assert_eq!(manager.find(1).expect("unexpected unwrap").state, 3);
        // wait 0->tick1, tick2; then state 4 (related timer reset).
        manager.update(&mut anm, &mut player, None, None, false);
        assert_eq!(manager.find(1).expect("unexpected unwrap").state, 3);
        manager.update(&mut anm, &mut player, None, None, false);
        manager.update(&mut anm, &mut player, None, None, false);
        assert_eq!(manager.find(1).expect("unexpected unwrap").state, 4);
        // Grow phase: width interpolates then locks to request width.
        manager.update(&mut anm, &mut player, None, None, false);
        assert_eq!(manager.find(1).expect("unexpected unwrap").state, 4);
        assert!((manager.find(1).expect("unexpected unwrap").width - 10.0).abs() < 1e-4);
        manager.update(&mut anm, &mut player, None, None, false);
        manager.update(&mut anm, &mut player, None, None, false);
        assert_eq!(manager.find(1).expect("unexpected unwrap").state, 2);
        assert_eq!(manager.find(1).expect("unexpected unwrap").width, 20.0);
        // Advance through hold and shrink to expiry.
        let mut expired = false;
        for _ in 0..12 {
            manager.update(&mut anm, &mut player, None, None, false);
            if manager.find(1).is_none() {
                expired = true;
                break;
            }
        }
        assert!(expired);
    }

    #[test]
    fn pattern_cancel_trims_laser_and_spawns_items() {
        let mut anm = AnmManager::new();
        let mut manager = LaserManager::new(None);
        let mut request = straight_request();
        request.maximum_length = 100.0;
        request.initial_length = 100.0;
        request.speed = 0.0;
        manager.spawn_line(1, request, &mut anm);
        let hits = manager.apply_pattern_cancel(
            &mut anm,
            Float3::new(0.0, 100.0, 0.0),
            10.0,
            1,
        );
        assert_eq!(hits, 1);
        let laser = manager.find(1).expect("unexpected unwrap");
        assert_eq!(laser.position.x, 12.0);
        assert_eq!(laser.length, 88.0);
        assert_eq!(laser.traveled, 12.0);
        assert!(manager
            .events
            .iter()
            .any(|event| matches!(event, LaserEvent::ItemSpawn { .. })));
    }

    #[test]
    fn player_contact_hit_marks_death_state() {
        let mut anm = AnmManager::new();
        let mut player = test_player();
        player.draw_position = Float3::new(50.0, 100.0, 0.0);
        player.highlight_timer.set_current(0);
        let mut manager = LaserManager::new(None);
        let mut request = straight_request();
        request.maximum_length = 100.0;
        request.initial_length = 100.0;
        request.width = 10.0;
        request.speed = 0.0;
        manager.spawn_line(1, request, &mut anm);
        manager.update(&mut anm, &mut player, None, None, false);
        assert_eq!(player.runtime_state, 4);
        assert!(player
            .events
            .iter()
            .any(|event| matches!(event, crate::core::player::PlayerEvent::InvalidateSpellBonus)));
    }

    #[test]
    fn ecl_setters_update_straight_and_timed_fields() {
        let mut anm = AnmManager::new();
        let mut manager = LaserManager::new(None);
        manager.spawn_line(1, straight_request(), &mut anm);
        manager.spawn_timed(2, timed_request(), &mut anm);
        assert!(manager.set_position(1, 12.0, 34.0));
        assert_eq!(
            manager.find(1).expect("unexpected unwrap").position,
            Float3::new(12.0, 34.0, 0.0)
        );
        assert!(manager.set_scalar(1, 3, 15.0));
        assert_eq!(manager.find(1).expect("unexpected unwrap").width, 15.0);
        assert!(manager.set_scalar(1, 4, 0.5));
        assert_eq!(manager.find(1).expect("unexpected unwrap").angle, 0.5);
        assert!(manager.set_scalar(2, 5, 1.25));
        let LaserKind::Timed(data) = &manager.find(2).expect("unexpected unwrap").kind else {
            unreachable!("timed laser");
        };
        assert_eq!(data.request.angular_velocity, 1.25);
        assert!(manager.set_vector(2, 3.0, -4.0));
        let LaserKind::Timed(data) = &manager.find(2).expect("unexpected unwrap").kind else {
            unreachable!("timed laser");
        };
        assert_eq!(data.request.velocity, Float3::new(3.0, -4.0, 0.0));
        assert!(manager.set_vector(1, 0.25, 40.0));
        let LaserKind::Straight(data) = &manager.find(1).expect("unexpected unwrap").kind else {
            unreachable!("straight laser");
        };
        assert_eq!(data.request.angle, 0.25);
        assert_eq!(data.request.maximum_length, 40.0);
    }

    #[test]
    fn cancel_all_marks_state_and_next_update_removes() {
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut manager = LaserManager::new(None);
        let mut request = straight_request();
        request.initial_length = 20.0;
        request.maximum_length = 20.0;
        manager.spawn_line(1, request, &mut anm);
        manager.cancel_all(&mut anm, 1);
        assert_eq!(manager.find(1).expect("unexpected unwrap").state, 1);
        assert_eq!(manager.active_count(), 0);
        assert!(!manager.events.is_empty());
        manager.update(&mut anm, &mut player, None, None, false);
        assert!(manager.find(1).is_none());
    }
}
