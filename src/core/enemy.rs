//! TH10 enemy runtime (`Enemy.cpp`, `EnemyEclDispatcher.cpp`,
//! `EnemyCallback.cpp`, `EnemyMotion.cpp`, `EnemyCancel.hpp`).
//!
//! The manager owns the ECL script database, the package animation resource
//! table (`bullet.anm`, `enemy.anm`, `stgenmNN.anm`) and the active enemy
//! list. Each enemy embeds the primary ECL context plus spawned thread
//! contexts, the three motion records, interpolation state, the ten managed
//! ANM VM handles, callback thresholds and the bullet-pattern records.
//!
//! Effects that require the not-yet-translated bullet/item/laser/GUI
//! managers are published as [`EnemyEvent`] values in exact dispatcher order
//! (including RNG consumption) so the follow-up pools can consume them
//! without re-running scripts.

use std::rc::Rc;

use crate::core::anm::{
    AnmManager, F_DRAW_ENABLED, F_UPDATE_ROTATION, F_USE_SECONDARY_COLOR, Float2Interpolation,
    Float3Interpolation, LoadedId,
};
use crate::core::bomb::BombController;
use crate::core::ecl::{CodePtr, EclHost, EclVmContext};
use crate::core::fmath;
use crate::core::game_state::GameScoreState;
use crate::core::laser::LASER_POOL_SIZE;
use crate::core::player::{Player, PLAYER_VM_LAYER};
use crate::core::rng::Rng;
use crate::core::stage::StageCamera;
use crate::core::timer::{Timer, anm_game_speed, set_anm_game_speed};
use crate::core::types::{Color, Float2, Float3};
use crate::formats::ecl::{EclDatabase, EclFile, Instruction};
use crate::formats::reader::u32_at;

pub const ENEMY_PRIMARY_VM_LAYER: u32 = 5;
pub const ENEMY_EFFECT_VM_LAYER: u32 = 6;

pub const ENEMY_FLAG_VISIBLE_ONCE: u32 = 0x100;
pub const ENEMY_FLAG_LIMITED: u32 = 0x200;
pub const ENEMY_FLAG_UNUSED_400: u32 = 0x400;
pub const ENEMY_FLAG_MIRRORED: u32 = 0x800;
pub const ENEMY_FLAG_FACES: u32 = 0x1000;
pub const ENEMY_FLAG_BOSS: u32 = 0x8000;
pub const ENEMY_FLAG_UNSCROLLED: u32 = 0x40000;
pub const ENEMY_FLAG_INTANGIBLE: u32 = 0x10;

pub const ECL_OPERAND_RANDOM_U32: i32 = -10000;
pub const ECL_OPERAND_RANDOM_UNIT: i32 = -9999;
pub const ECL_OPERAND_RANDOM_ANGLE: i32 = -9998;
pub const ECL_OPERAND_WORLD_X_A: i32 = -9997;
pub const ECL_OPERAND_POSITION_Y_A: i32 = -9996;
pub const ECL_OPERAND_OFFSET_X_A: i32 = -9995;
pub const ECL_OPERAND_OFFSET_Y_A: i32 = -9994;
pub const ECL_OPERAND_BASE_X_A: i32 = -9993;
pub const ECL_OPERAND_BASE_Y_A: i32 = -9992;
pub const ECL_OPERAND_PLAYER_X_A: i32 = -9991;
pub const ECL_OPERAND_PLAYER_Y_A: i32 = -9990;
pub const ECL_OPERAND_ANGLE_TO_PLAYER_WORLD: i32 = -9989;
pub const ECL_OPERAND_UPDATE_TIMER: i32 = -9988;
pub const ECL_OPERAND_RANDOM_SIGNED: i32 = -9987;
pub const ECL_OPERAND_FLAG_10000: i32 = -9986;
pub const ECL_OPERAND_INT_0: i32 = -9985;
pub const ECL_OPERAND_INT_1: i32 = -9984;
pub const ECL_OPERAND_INT_2: i32 = -9983;
pub const ECL_OPERAND_INT_3: i32 = -9982;
pub const ECL_OPERAND_FLOAT_0: i32 = -9981;
pub const ECL_OPERAND_FLOAT_1: i32 = -9980;
pub const ECL_OPERAND_FLOAT_2: i32 = -9979;
pub const ECL_OPERAND_FLOAT_3: i32 = -9978;
pub const ECL_OPERAND_WORLD_X_B: i32 = -9977;
pub const ECL_OPERAND_POSITION_Y_B: i32 = -9976;
pub const ECL_OPERAND_OFFSET_X_B: i32 = -9975;
pub const ECL_OPERAND_OFFSET_Y_B: i32 = -9974;
pub const ECL_OPERAND_BASE_X_B: i32 = -9973;
pub const ECL_OPERAND_BASE_Y_B: i32 = -9972;
pub const ECL_OPERAND_OFFSET_VALUE1C: i32 = -9971;
pub const ECL_OPERAND_BASE_VALUE1C: i32 = -9970;
pub const ECL_OPERAND_OFFSET_VALUE18: i32 = -9969;
pub const ECL_OPERAND_BASE_VALUE18: i32 = -9968;
pub const ECL_OPERAND_OFFSET_VALUE20: i32 = -9967;
pub const ECL_OPERAND_BASE_VALUE20: i32 = -9966;
pub const ECL_OPERAND_PLAYER_X_B: i32 = -9965;
pub const ECL_OPERAND_PLAYER_Y_B: i32 = -9964;
pub const ECL_OPERAND_SPECIAL_ENEMY_X: i32 = -9963;
pub const ECL_OPERAND_SPECIAL_ENEMY_Y: i32 = -9962;
pub const ECL_OPERAND_PRIMARY_VM_VALUE38A: i32 = -9961;
pub const ECL_OPERAND_RANK: i32 = -9960;
pub const ECL_OPERAND_DIFFICULTY: i32 = -9959;
pub const ECL_OPERAND_WORLD_VELOCITY_ANGLE: i32 = -9958;
pub const ECL_OPERAND_ONE: i32 = -9957;
pub const ECL_OPERAND_ANGLE_TO_PLAYER_OFFSET: i32 = -9956;
pub const ECL_OPERAND_ANGLE_TO_PLAYER_BASE: i32 = -9955;
pub const ECL_OPERAND_LIFE: i32 = -9954;
pub const ECL_OPERAND_DIFFICULTY_IS_0: i32 = -9953;
pub const ECL_OPERAND_DIFFICULTY_IS_1: i32 = -9952;
pub const ECL_OPERAND_DIFFICULTY_IS_2: i32 = -9951;
pub const ECL_OPERAND_DIFFICULTY_IS_3: i32 = -9950;

pub const UNSET_MOTION_COMPONENT: f32 = -999_999.0;

/// `EnemyFloat2` / `EnemyRuntimeVectorView` shared vector helper.
pub fn from_angle_magnitude(angle: f32, magnitude: f32) -> Float3 {
    Float3::new(
        fmath::cos_f(angle) * magnitude,
        fmath::sin_f(angle) * magnitude,
        0.0,
    )
}

fn snap_position(position: &mut Float3) {
    position.x = fmath::floor_f(position.x * 100.0) * 0.01;
    position.y = fmath::floor_f(position.y * 100.0) * 0.01;
}

fn wrap_angle(angle: f32) -> f32 {
    fmath::add_normalize_angle(angle, 0.0)
}

/// `EnemyMotionView` (0x2C-byte record) with its offset-based scalar names
/// translated to the ECL motion roles proven by the dispatcher.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EnemyMotion {
    pub position: Float3,
    /// Linear velocity, or the orbit origin while `flags & 1` is set.
    pub velocity: Float3,
    /// `value18` / `speed` in the dispatcher.
    pub speed: f32,
    /// `value1C` / angle.
    pub angle: f32,
    /// `value20` / radial speed (also polar magnitude).
    pub radial_speed: f32,
    /// `value24` / angular speed (also polar magnitude delta).
    pub angular_speed: f32,
    pub flags: u32,
}

impl EnemyMotion {
    /// `EnemyMotionView::AdvanceMotion` (0x44C2A0).
    pub fn advance(&mut self) {
        if self.flags & 1 == 0 {
            self.position.x += self.velocity.x;
            self.position.y += self.velocity.y;
            self.position.z += self.velocity.z;
        } else {
            let polar = from_angle_magnitude(self.angle, self.radial_speed);
            self.position = Float3::new(
                polar.x + self.velocity.x,
                polar.y + self.velocity.y,
                self.velocity.z,
            );
        }
        snap_position(&mut self.position);
    }
}

/// `BulletTransformRecordView` / `EnemyDispatchPatternCommandView` layout.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BulletTransform {
    pub float0: f32,
    pub float1: f32,
    pub int0: i32,
    pub int1: i32,
    pub kind: i32,
    pub allow_while_active: i32,
}

impl BulletTransform {
    pub fn new(float0: f32, float1: f32, int0: i32, int1: i32, kind: i32, allow: i32) -> Self {
        Self {
            float0,
            float1,
            int0,
            int1,
            kind,
            allow_while_active: allow,
        }
    }
}

/// `EnemyBulletPatternView` (0x210 bytes). The same fields are consumed by
/// the bullet manager's `BulletSpawnDescriptorView`; firing publishes an
/// [`EnemyEvent::FirePattern`] until that pool is translated.
#[derive(Clone, Debug, PartialEq)]
pub struct EnemyBulletPattern {
    pub sprite_id: u16,
    pub sprite_variant: u16,
    pub position: Float3,
    pub angle_a: f32,
    pub angle_b: f32,
    pub speed_a: f32,
    pub speed_b: f32,
    pub transforms: [BulletTransform; 18],
    pub laser_start_offset: f32,
    pub laser_end_offset: f32,
    pub laser_start_length: f32,
    pub laser_width: f32,
    pub laser_start_time: i32,
    pub laser_duration: i32,
    pub laser_despawn_duration: i32,
    pub laser_hitbox_start_time: i32,
    pub laser_hitbox_end_delay: i32,
    pub count_a: u16,
    pub count_b: u16,
    pub aim_mode: u16,
    pub unknown_1fa: u16,
    pub transform_flags: u32,
    pub spawn_sound: i32,
    pub transform_sound: i32,
    pub transform_start_index: i32,
}

impl Default for EnemyBulletPattern {
    fn default() -> Self {
        Self {
            sprite_id: 0,
            sprite_variant: 0,
            position: Float3::ZERO,
            angle_a: 0.0,
            angle_b: 0.0,
            speed_a: 0.0,
            speed_b: 0.0,
            transforms: [BulletTransform::default(); 18],
            laser_start_offset: 0.0,
            laser_end_offset: 0.0,
            laser_start_length: 0.0,
            laser_width: 0.0,
            laser_start_time: 0,
            laser_duration: 0,
            laser_despawn_duration: 0,
            laser_hitbox_start_time: 0,
            laser_hitbox_end_delay: 0,
            count_a: 0,
            count_b: 0,
            aim_mode: 0,
            unknown_1fa: 0,
            transform_flags: 0,
            spawn_sound: 0,
            transform_sound: -1,
            transform_start_index: 0,
        }
    }
}

/// `EnemyItemDropCountRadiusView` (0x3C bytes).
#[derive(Clone, Debug, PartialEq)]
pub struct EnemyItemDropState {
    pub main_item_type: i32,
    pub counts_by_kind: [i32; 11],
    pub unknown_030: i32,
    pub radius_x: f32,
    pub radius_y: f32,
}

impl Default for EnemyItemDropState {
    fn default() -> Self {
        Self {
            main_item_type: 0,
            counts_by_kind: [0; 11],
            unknown_030: 0,
            radius_x: 32.0,
            radius_y: 32.0,
        }
    }
}

/// `EnemyCallbackThresholdView` (0x10 bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnemyCallbackThreshold {
    pub life_threshold: i32,
    pub timer_threshold: i32,
    pub life_callback_name: Option<Vec<u8>>,
    pub timer_callback_name: Option<Vec<u8>>,
}

impl Default for EnemyCallbackThreshold {
    fn default() -> Self {
        Self {
            life_threshold: -1,
            timer_threshold: -1,
            life_callback_name: None,
            timer_callback_name: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EnemyEclVariables {
    pub integers: [i32; 4],
    pub floats: [f32; 4],
}

/// `EnemySpawnRequestView` (0x40 bytes).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnemySpawnRequest {
    pub position: Float3,
    pub score_reward: i32,
    pub item_drop_type: i32,
    pub life: i32,
    pub set_flag_0800: i32,
    pub set_flag_40000: i32,
    pub ecl_variables: EnemyEclVariables,
}

/// Events produced in original order for pools/screens translated later.
#[derive(Clone, Debug, PartialEq)]
pub enum EnemyEvent {
    Sound {
        cue: i32,
        position_x: f32,
    },
    ItemSpawn {
        position: Float3,
        kind: i32,
        color: u32,
        angle: f32,
        magnitude: f32,
    },
    FireBulletPattern {
        pattern: EnemyBulletPattern,
        position: Float3,
    },
    ClearBullets {
        to_items: bool,
    },
    ClearRadius {
        position: Float3,
        radius: f32,
        to_items: bool,
    },
    SpellStart {
        id: i32,
        name: Vec<u8>,
        duration: i32,
    },
    SpellEnd,
    SpellBonus {
        score: i32,
    },
    TransitionEffect {
        param0: i32,
        param1: i32,
        param2: i32,
    },
    LaserLine {
        id: u32,
        position: Float3,
        kind: i32,
        color: i32,
        f0c: f32,
        f20: f32,
        f14: f32,
        f10: f32,
        f18: f32,
        f1c: f32,
        flags: u32,
        transforms: [BulletTransform; 18],
    },
    LaserBeam {
        id: u32,
        position: Float3,
        bullet_type: i32,
        color: i32,
        f18: f32,
        f24: f32,
        f20: f32,
        f30: i32,
        f34: i32,
        f38: i32,
        f3c: i32,
        f28: f32,
        flags: u32,
        transforms: [BulletTransform; 18],
    },
    LaserSetPosition {
        id: i32,
        x: f32,
        y: f32,
    },
    LaserSetVector {
        id: i32,
        x: f32,
        y: f32,
    },
    LaserSetScalar {
        id: i32,
        field: u8,
        value: f32,
    },
    ScreenShakeMark,
    StartDialog {
        index: i32,
    },
}

/// Process-wide enemy/chapter/spell state (`EnemyGameState.hpp`,
/// `EnemyChapterStateView`). The rank/difficulty/stage values themselves
/// alias `GameScoreState` and are read directly from there.
#[derive(Clone, Debug, PartialEq)]
pub struct EnemyGlobals {
    pub flags_378c: u32,
    pub chapter: i32,
    pub chapter_timer: i32,
    pub spell_id: i32,
    pub spell_name: Vec<u8>,
    pub spell_timer: Timer,
    pub spell_duration: i32,
    pub current_spell_bonus: i32,
    pub initial_spell_bonus: i32,
    pub animation_mode_value28: i32,
    pub global_position_offset: Float3,
    /// `g_EnemyInterpolationOrigin` is zero-initialized in ProductData.
    pub interpolation_origin: Float3,
    /// `g_EnemyInterpolationBasis` is zero-initialized in ProductData.
    pub interpolation_basis: Float2,
    pub position_offset_delta: Float3,
    pub dialogue_waiting: bool,
    pub boss_gauge_segment_count: i32,
    pub gauge_markers: [(f32, i32); 4],
    pub spell_seconds: i32,
    pub timeout_value: i32,
}

impl Default for EnemyGlobals {
    fn default() -> Self {
        Self {
            flags_378c: 0,
            chapter: 0,
            chapter_timer: 0,
            spell_id: 0,
            spell_name: Vec::new(),
            spell_timer: Timer::new(),
            spell_duration: 0,
            current_spell_bonus: 0,
            initial_spell_bonus: 0,
            animation_mode_value28: 0,
            global_position_offset: Float3::ZERO,
            interpolation_origin: Float3::ZERO,
            interpolation_basis: Float2::default(),
            position_offset_delta: Float3::ZERO,
            dialogue_waiting: false,
            boss_gauge_segment_count: 0,
            gauge_markers: [(0.0, 0); 4],
            spell_seconds: -1,
            timeout_value: 0,
        }
    }
}

/// Persistent ECL world anchor (`EclWorldAnchor.cpp` 0x418810). The target
/// publishes the enemy world point offset by the shared bullet/ECL screen
/// origin (+224, +16) and records the one-bit initialized flag.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EclWorldAnchor {
    pub position: Float3,
    pub flags: u32,
}

impl EclWorldAnchor {
    pub const ENABLED: u32 = 1;
    pub const OFFSET_X: f32 = 224.0;
    pub const OFFSET_Y: f32 = 16.0;

    /// `PublishEclWorldAnchor` (0x418810): `z` is copied unchanged.
    pub fn publish(&mut self, position: Float3) -> Float3 {
        let prior_enabled = self.flags as u8 & Self::ENABLED as u8 != 0;
        if !prior_enabled {
            self.flags |= Self::ENABLED;
        }
        self.position = Float3::new(
            position.x + Self::OFFSET_X,
            position.y + Self::OFFSET_Y,
            position.z,
        );
        self.position
    }
}

pub struct EnemyThread {
    pub vm: EclVmContext,
}

/// Full enemy host (`EnemyFullObjectView`): ECL state + runtime tail.
pub struct Enemy {
    pub id: u64,
    pub primary_vm: EclVmContext,
    pub threads: Vec<EnemyThread>,
    pub ecl_difficulty_mask: u8,
    pub previous_motion: EnemyMotion,
    pub world_motion: EnemyMotion,
    pub offset_motion: EnemyMotion,
    pub base_motion: EnemyMotion,
    pub damage_hitbox: Float2,
    pub player_collision_hitbox: Float2,
    pub managed_vm_ids: [u32; 10],
    pub selected_anm_resource_index: i32,
    pub primary_anm_resource_index: i32,
    pub primary_anm_script_index: i32,
    pub animation_base_script: i32,
    pub animation_direction: i32,
    pub ecl_variables: EnemyEclVariables,
    pub update_timer: Timer,
    pub position_interpolation0: Float3Interpolation,
    pub position_interpolation1: Float3Interpolation,
    pub scalar_interpolation0: Float2Interpolation,
    pub scalar_interpolation1: Float2Interpolation,
    pub scalar_interpolation2: Float2Interpolation,
    pub scalar_interpolation3: Float2Interpolation,
    pub bullet_patterns: [EnemyBulletPattern; 8],
    pub bullet_pattern_offsets: [Float3; 8],
    pub visibility_extent_x: f32,
    pub visibility_extent_y: f32,
    pub movement_bounds_center_x: f32,
    pub movement_bounds_center_y: f32,
    pub movement_bounds_size_x: f32,
    pub movement_bounds_size_y: f32,
    pub score_reward: i32,
    pub life: i32,
    pub life_gauge_reference: i32,
    pub life_to_next_callback: i32,
    pub item_drops: EnemyItemDropState,
    pub death_sound_id: i32,
    pub death_effect_script: i32,
    pub death_effect_resource_index: i32,
    pub damage_flash_frames: i32,
    pub damage_reduction_timer: Timer,
    pub player_collision_timer: Timer,
    pub flags: u32,
    pub animation_script_primary: i32,
    pub animation_script_alternate: i32,
    pub manager_slot: i32,
    pub bullet_protection_radius_squared: f32,
    pub callback_thresholds: [EnemyCallbackThreshold; 8],
}

impl Default for Enemy {
    fn default() -> Self {
        Self {
            id: 0,
            primary_vm: EclVmContext::new(),
            threads: Vec::new(),
            ecl_difficulty_mask: 0xff,
            previous_motion: EnemyMotion::default(),
            world_motion: EnemyMotion::default(),
            offset_motion: EnemyMotion::default(),
            base_motion: EnemyMotion::default(),
            damage_hitbox: Float2::new(24.0, 24.0),
            player_collision_hitbox: Float2::new(24.0, 24.0),
            managed_vm_ids: [0; 10],
            selected_anm_resource_index: 0,
            primary_anm_resource_index: 0,
            primary_anm_script_index: 0,
            animation_base_script: 0,
            animation_direction: 0,
            ecl_variables: EnemyEclVariables::default(),
            update_timer: Timer::new(),
            position_interpolation0: Float3Interpolation::default(),
            position_interpolation1: Float3Interpolation::default(),
            scalar_interpolation0: Float2Interpolation::default(),
            scalar_interpolation1: Float2Interpolation::default(),
            scalar_interpolation2: Float2Interpolation::default(),
            scalar_interpolation3: Float2Interpolation::default(),
            bullet_patterns: std::array::from_fn(|_| EnemyBulletPattern::default()),
            bullet_pattern_offsets: [Float3::ZERO; 8],
            visibility_extent_x: 0.0,
            visibility_extent_y: 0.0,
            movement_bounds_center_x: 0.0,
            movement_bounds_center_y: 0.0,
            movement_bounds_size_x: 0.0,
            movement_bounds_size_y: 0.0,
            score_reward: 0,
            life: 0,
            life_gauge_reference: 0,
            life_to_next_callback: 0,
            item_drops: EnemyItemDropState::default(),
            death_sound_id: -1,
            death_effect_script: -1,
            death_effect_resource_index: 0,
            damage_flash_frames: 0,
            damage_reduction_timer: Timer::new(),
            player_collision_timer: Timer::new(),
            flags: 0,
            animation_script_primary: 0,
            animation_script_alternate: 0,
            manager_slot: -1,
            bullet_protection_radius_squared: 0.0,
            callback_thresholds: std::array::from_fn(|_| EnemyCallbackThreshold::default()),
        }
    }
}

impl Enemy {
    fn new(id: u64, name: &[u8], db: &EclDatabase, request: &EnemySpawnRequest) -> Self {
        let mut enemy = Self {
            id,
            ..Self::default()
        };
        enemy.offset_motion.position = request.position;
        enemy.score_reward = request.score_reward;
        enemy.life = request.life;
        enemy.item_drops.main_item_type = request.item_drop_type;
        enemy.flags = (enemy.flags & !0x800)
            | (((request.set_flag_0800 as u32) & 1) << 11);
        enemy.ecl_variables = request.ecl_variables;
        enemy.flags = (enemy.flags & !0x40000)
            | (((request.set_flag_40000 as u32) & 1) << 18);
        enemy.update_timer.set_current(0);
        enemy.damage_reduction_timer.set_current(2);
        enemy.damage_reduction_timer.subframe = 2.0;
        enemy.damage_reduction_timer.previous = 1;
        enemy.player_collision_timer.set_current(0);
        enemy.primary_vm.instruction = db
            .find_subroutine(name)
            .map(|(file, off)| CodePtr { file, off });
        enemy.primary_vm.current_time = 0.0;
        enemy
    }
}

/// Plain data owned by the caller's game session for an enemy update.
pub struct EnemyWorld<'a> {
    pub anm: &'a mut AnmManager,
    pub player: &'a mut Player,
    pub score: &'a mut GameScoreState,
    pub camera: Option<StageCamera>,
    pub bomb: Option<&'a BombController>,
}

pub struct EnemyManager {
    pub db: Rc<EclDatabase>,
    /// `effectResources[0..4]` / `loadedAnmResources`: index 0 is the primary
    /// `bullet.anm` resource, package animation entries follow at 1.. .
    pub resources: Vec<Option<LoadedId>>,
    pub enemies: Vec<Enemy>,
    pub special_enemy_slots: [Option<u64>; 8],
    pub active_enemy_count: i32,
    pub spawn_counter: i32,
    pub timer: Timer,
    pub globals: EnemyGlobals,
    pub events: Vec<EnemyEvent>,
    pub next_enemy_id: u64,
    /// Snapshot of the laser manager allocator synchronized before each
    /// enemy update so synchronous ECL laser ids match the app-owned pool.
    pub laser_count: usize,
    pub laser_next_id: u32,
}

impl EnemyManager {
    pub fn new(db: EclDatabase, resources: Vec<Option<LoadedId>>) -> Self {
        let mut timer = Timer::new();
        timer.set_current(0);
        Self {
            db: Rc::new(db),
            resources,
            enemies: Vec::new(),
            special_enemy_slots: [None; 8],
            active_enemy_count: 0,
            spawn_counter: 0,
            timer,
            globals: EnemyGlobals::default(),
            events: Vec::new(),
            next_enemy_id: 1,
            laser_count: 0,
            laser_next_id: 0,
        }
    }

    /// `EnemyGameStateView::InvalidateSpellBonus` (0x409?): clear the active
    /// spell bonus once the spell declaration has lasted 60 frames.
    pub fn invalidate_spell_bonus(&mut self) {
        if self.globals.spell_timer.current < 60 {
            return;
        }
        self.globals.current_spell_bonus = 0;
        self.globals.flags_378c &= !2;
    }

    pub fn has_boss(&self) -> bool {
        self.special_enemy_slots[0].is_some()
    }

    pub fn primary_resource(&self) -> Option<LoadedId> {
        self.resources.first().copied().flatten()
    }

    /// Synchronize the laser id allocator snapshot from the app-owned
    /// `LaserManager` before running enemy scripts.
    pub fn sync_laser_allocator(&mut self, count: usize, next_id: u32) {
        self.laser_count = count;
        self.laser_next_id = next_id;
    }

    /// Reserve the next laser id exactly like `EnemyLaserManagerStorageView::Spawn`.
    pub fn allocate_laser_id(&mut self) -> Option<u32> {
        if self.laser_count >= LASER_POOL_SIZE {
            return None;
        }
        self.laser_count += 1;
        self.laser_next_id = self.laser_next_id.wrapping_add(1);
        if self.laser_next_id == 0 {
            self.laser_next_id = 1;
        }
        Some(self.laser_next_id)
    }

    /// Boss runtime snapshot for HUD gauge/marker updates:
    /// (position, life, gauge reference, life to next callback, flags).
    pub fn boss_state(&self) -> Option<(Float3, i32, i32, i32, u32)> {
        let id = self.special_enemy_slots[0]?;
        self.enemies
            .iter()
            .find(|enemy| enemy.id == id)
            .map(|enemy| {
                (
                    enemy.world_motion.position,
                    enemy.life,
                    enemy.life_gauge_reference,
                    enemy.life_to_next_callback,
                    enemy.flags,
                )
            })
    }

    /// Current primary boss position for timed lasers that follow `boss[0]`.
    pub fn boss_position(&self) -> Option<Float3> {
        let id = self.special_enemy_slots[0]?;
        self.enemies
            .iter()
            .find(|enemy| enemy.id == id)
            .map(|enemy| enemy.world_motion.position)
    }

    /// Immutable enemy snapshot for player-shot tracking callbacks.
    pub fn enemy_state(&self, id: u64) -> Option<(Float3, u32)> {
        if id == 0 {
            return None;
        }
        self.enemies
            .iter()
            .find(|enemy| enemy.id == id)
            .map(|enemy| (enemy.world_motion.position, enemy.flags))
    }

    fn difficulty_mask(&self, world: &EnemyWorld<'_>) -> u8 {
        match world.score.difficulty {
            0..=3 => 1u8 << (world.score.difficulty as u8),
            _ => 0xff,
        }
    }

    /// `EnemyManagerClear` + initial `EnemySpawn("main")` from
    /// `ResetGameStage` (0x41822E).
    pub fn reset_stage(&mut self, world: &mut EnemyWorld<'_>) {
        let mut enemies = std::mem::take(&mut self.enemies);
        for enemy in &mut enemies {
            for id in enemy.managed_vm_ids {
                if id != 0 {
                    world.anm.mark_for_deletion(id);
                }
            }
        }
        self.enemies.clear();
        self.spawn_counter = 0;
        self.special_enemy_slots = [None; 8];
        self.active_enemy_count = 0;
        self.events.clear();
        world.player.tracked_enemy = None;
        for shot in &mut world.player.shots {
            shot.tracked_enemy = None;
        }
        let request = EnemySpawnRequest::default();
        let _ = self.spawn(world, b"main", request);
    }

    /// `EnemySpawn` (0x40CFB0). The new enemy runs one immediate
    /// `EnemyRuntimeUpdate` before being linked into the active list.
    pub fn spawn(
        &mut self,
        world: &mut EnemyWorld<'_>,
        subroutine_name: &[u8],
        request: EnemySpawnRequest,
    ) -> Option<u64> {
        let id = self.next_enemy_id;
        self.next_enemy_id = self.next_enemy_id.wrapping_add(1).max(1);
        let difficulty_mask = self.difficulty_mask(world);
        let mut enemy = Enemy::new(id, subroutine_name, &self.db, &request);
        enemy.ecl_difficulty_mask = difficulty_mask;
        enemy.primary_vm.difficulty_mask = difficulty_mask;
        let _ = enemy_runtime_update(&mut enemy, self, world);
        enemy.death_sound_id = (self.spawn_counter & 1) + 2;
        enemy.death_effect_script = 0x167;
        if enemy.primary_anm_resource_index == 1 {
            enemy.death_effect_script = match enemy.primary_anm_script_index {
                0 | 20 | 49 => 0x167,
                5 | 25 | 50 => 0x164,
                15 | 35 | 52 => 0x16d,
                10 | 30 | 51 => 0x16a,
                _ => 0x167,
            };
        }
        enemy.death_effect_resource_index = 0;
        if enemy.flags & ENEMY_FLAG_BOSS != 0 {
            match enemy.item_drops.main_item_type {
                1 => enemy.item_drops.main_item_type = 10,
                4 => enemy.item_drops.main_item_type = 11,
                _ => {}
            }
        }
        self.enemies.push(enemy);
        self.active_enemy_count = self.active_enemy_count.wrapping_add(1);
        self.spawn_counter = self.spawn_counter.wrapping_add(1);
        Some(id)
    }

    /// `EnemyManagerUpdate` (0x40D750). Newly spawned enemies are not visited
    /// in the frame that spawned them.
    pub fn update(&mut self, world: &mut EnemyWorld<'_>) {
        let order: Vec<u64> = self.enemies.iter().map(|e| e.id).collect();
        // Enemies spawned by script dispatch during this loop are appended to
        // `self.enemies`; C++ does not visit them until the next callback.
        for id in order {
            let Some(index) = self.enemies.iter().position(|e| e.id == id) else {
                continue;
            };
            if self.enemies[index].flags & 0x20000 != 0 {
                let mut enemy = self.enemies.remove(index);
                cleanup_enemy(&mut enemy, self, world.anm, world.player);
                continue;
            }
            let mut enemy = std::mem::take(&mut self.enemies[index]);
            let result = enemy_runtime_update(&mut enemy, self, world);
            self.enemies[index] = enemy;
            if result != 0 {
                let mut enemy = self.enemies.remove(index);
                cleanup_enemy(&mut enemy, self, world.anm, world.player);
            } else if let Some(enemy) = self.enemies.get_mut(index) {
                enemy.flags &= !ENEMY_FLAG_UNUSED_400;
            }
        }

        self.timer.previous = self.timer.current;
        let scale = 1.0f32; // g_PlayerTimerScale
        if scale > 0.99 && scale < 1.01 {
            self.timer.current = self.timer.current.wrapping_add(1);
            self.timer.subframe += 1.0;
        } else {
            self.timer.add(scale);
        }
    }

    fn enemy_position(&self, id: u64, current: &Enemy) -> Option<Float3> {
        if id == current.id {
            return Some(current.world_motion.position);
        }
        self.enemies
            .iter()
            .find(|e| e.id == id && e.id != 0)
            .map(|e| e.world_motion.position)
    }
}

fn cleanup_enemy(
    enemy: &mut Enemy,
    manager: &mut EnemyManager,
    anm: &mut AnmManager,
    player: &mut Player,
) {
    if player.tracked_enemy == Some(enemy.id) {
        player.tracked_enemy = None;
        player.tracked_enemy_valid = false;
        player.tracked_enemy_x = 0.0;
    }
    for shot in &mut player.shots {
        if shot.tracked_enemy == Some(enemy.id) {
            shot.tracked_enemy = None;
        }
    }
    if enemy.flags & ENEMY_FLAG_BOSS != 0 {
        let slot = enemy.manager_slot;
        if slot >= 0 && (slot as usize) < manager.special_enemy_slots.len() {
            if manager.special_enemy_slots[slot as usize] == Some(enemy.id) {
                manager.special_enemy_slots[slot as usize] = None;
            }
        }
    }
    for id in enemy.managed_vm_ids.iter_mut() {
        if *id != 0 {
            anm.mark_for_deletion(*id);
            *id = 0;
        }
    }
    manager.active_enemy_count = manager.active_enemy_count.wrapping_sub(1);
}

fn gui_score_add(score: &mut GameScoreState, amount: i32) {
    score.score = score.score.wrapping_add(amount / 10);
    if score.score >= 1_000_000_000 {
        score.score = 999_999_999;
    }
}

fn angle_from_player(player: &Player, position: Float3) -> f32 {
    let dx = player.draw_position.x - position.x;
    let dy = player.draw_position.y - position.y;
    if dy == 0.0 && dx == 0.0 {
        fmath::PI * 0.5
    } else {
        fmath::atan2_f(dy, dx)
    }
}

fn reset_interpolation_timer(timer: &mut Timer) {
    timer.set_current(0);
}

fn reset_callback_timer(timer: &mut Timer) {
    timer.set_current(0);
    timer.previous = -1;
}

fn enemy_is_visible_once(enemy: &Enemy) -> bool {
    let half_x = enemy.visibility_extent_x * 0.5;
    let half_y = enemy.visibility_extent_y * 0.5;
    let p = enemy.world_motion.position;
    !(p.x + half_x < -192.0
        || p.x - half_x > 192.0
        || p.y + half_y < 0.0
        || p.y - half_y > 448.0)
}

fn resolve_runtime_callback(enemy: &mut Enemy, manager: &mut EnemyManager) -> Option<Vec<u8>> {
    let mut life_break = false;
    for index in 0..8 {
        let threshold = enemy.callback_thresholds[index].life_threshold;
        if threshold >= 0 {
            enemy.life_to_next_callback = enemy.life.wrapping_sub(threshold);
            if enemy.life <= threshold {
                enemy.life = threshold;
                enemy.callback_thresholds[index].life_threshold = -1;
                reset_callback_timer(&mut enemy.update_timer);
                enemy.flags &= !0x10000;
                return enemy.callback_thresholds[index].life_callback_name.clone();
            }
            life_break = true;
            break;
        }
    }
    let _ = life_break;
    for index in 0..8 {
        let (life_threshold, timer_threshold) = {
            let t = &enemy.callback_thresholds[index];
            (t.life_threshold, t.timer_threshold)
        };
        if life_threshold >= 0 && timer_threshold > 0 {
            let seconds = (timer_threshold
                .wrapping_sub(enemy.update_timer.current)
                .wrapping_add(59))
                / 60;
            manager.globals.spell_seconds = seconds.min(99);
            if enemy.update_timer.current < timer_threshold {
                return None;
            }
            enemy.life = life_threshold;
            enemy.callback_thresholds[index].life_threshold = -1;
            reset_callback_timer(&mut enemy.update_timer);
            enemy.flags |= 0x10000;
            manager.globals.timeout_value =
                (manager.globals.timeout_value.wrapping_sub(3000)).max(5000);
            return enemy.callback_thresholds[index].timer_callback_name.clone();
        }
    }
    None
}

fn reset_ecl_state(enemy: &mut Enemy) {
    enemy.threads.clear();
    enemy.primary_vm.current_time = 0.0;
    enemy.primary_vm.instruction = None;
    enemy.primary_vm.call_stack.clear();
    enemy.primary_vm.stack_top = 0;
    enemy.primary_vm.frame_base = 0;
}

fn set_subroutine(enemy: &mut Enemy, db: &EclDatabase, name: &[u8]) -> bool {
    let Some((file, off)) = db.find_subroutine(name) else {
        enemy.primary_vm.instruction = None;
        return false;
    };
    enemy.primary_vm.instruction = Some(CodePtr { file, off });
    enemy.primary_vm.current_time = 0.0;
    true
}

/// `EnemyRunEcl` (0x44E6B0) with `EclVmHost::Run` thread ordering.
fn run_ecl(
    enemy: &mut Enemy,
    manager: &mut EnemyManager,
    world: &mut EnemyWorld<'_>,
) -> i32 {
    let delta = anm_game_speed();
    let db = manager.db.clone();
    {
        let mut vm = std::mem::take(&mut enemy.primary_vm);
        let mut host = EnemyEclHost {
            enemy,
            manager,
            world,
        };
        let result = vm.run(&mut host, &db, delta);
        host.enemy.primary_vm = vm;
        if result != 0 {
            return -1;
        }
    }
    let old_threads = std::mem::take(&mut enemy.threads);
    let mut survivors = Vec::new();
    for mut thread in old_threads {
        let result = {
            let mut host = EnemyEclHost {
                enemy,
                manager,
                world,
            };
            thread.vm.run(&mut host, &db, delta)
        };
        if result == 0 {
            survivors.push(thread);
        }
    }
    let pending = std::mem::take(&mut enemy.threads);
    // SpawnThread inserts at the head of the intrusive list.
    let mut next = Vec::with_capacity(pending.len() + survivors.len());
    for thread in pending.into_iter().rev() {
        next.push(thread);
    }
    next.extend(survivors);
    enemy.threads = next;
    0
}

fn enemy_runtime_update(
    enemy: &mut Enemy,
    manager: &mut EnemyManager,
    world: &mut EnemyWorld<'_>,
) -> i32 {
    if enemy.flags & ENEMY_FLAG_UNUSED_400 != 0 {
        return 0;
    }
    enemy.flags |= ENEMY_FLAG_UNUSED_400;
    enemy.previous_motion = enemy.world_motion;

    if enemy.scalar_interpolation0.duration != 0 {
        let interpolation = enemy.scalar_interpolation0.evaluate();
        enemy.offset_motion.angle = wrap_angle(interpolation.x);
        enemy.offset_motion.speed = interpolation.y;
    }
    if enemy.scalar_interpolation2.duration != 0 {
        let interpolation = enemy.scalar_interpolation2.evaluate();
        enemy.offset_motion.radial_speed = interpolation.x;
        enemy.offset_motion.angular_speed = interpolation.y;
    }
    if enemy.scalar_interpolation1.duration != 0 {
        let interpolation = enemy.scalar_interpolation1.evaluate();
        enemy.base_motion.angle = wrap_angle(interpolation.x);
        enemy.base_motion.speed = interpolation.y;
    }
    if enemy.scalar_interpolation3.duration != 0 {
        let interpolation = enemy.scalar_interpolation3.evaluate();
        enemy.base_motion.radial_speed = interpolation.x;
        enemy.base_motion.angular_speed = interpolation.y;
    }

    if enemy.position_interpolation0.duration != 0 {
        let target = enemy.position_interpolation0.evaluate();
        enemy.offset_motion.velocity = target.sub(enemy.offset_motion.position);
    } else if enemy.offset_motion.flags & 1 == 0 {
        enemy.offset_motion.velocity =
            from_angle_magnitude(enemy.offset_motion.angle, enemy.offset_motion.speed);
    } else {
        enemy.offset_motion.radial_speed += enemy.offset_motion.angular_speed;
        enemy.offset_motion.angle = wrap_angle(
            enemy.offset_motion.angle + enemy.offset_motion.speed,
        );
    }

    if enemy.position_interpolation1.duration != 0 {
        let target = enemy.position_interpolation1.evaluate();
        enemy.base_motion.velocity = target.sub(enemy.base_motion.position);
    } else if enemy.base_motion.flags & 1 == 0 {
        enemy.base_motion.velocity =
            from_angle_magnitude(enemy.base_motion.angle, enemy.base_motion.speed);
    } else {
        enemy.base_motion.radial_speed += enemy.base_motion.angular_speed;
        enemy.base_motion.angle =
            wrap_angle(enemy.base_motion.angle + enemy.base_motion.speed);
    }

    enemy.offset_motion.advance();
    if enemy.flags & ENEMY_FLAG_UNSCROLLED != 0 {
        let delta = manager.globals.position_offset_delta;
        enemy.base_motion.position.x += delta.x;
        enemy.base_motion.position.y += delta.y;
        enemy.base_motion.position.z += delta.z;
    }
    enemy.base_motion.advance();

    let sum = Float3::new(
        enemy.base_motion.position.x + enemy.offset_motion.position.x,
        enemy.base_motion.position.y + enemy.offset_motion.position.y,
        enemy.base_motion.position.z + enemy.offset_motion.position.z,
    );
    enemy.world_motion.velocity = sum.sub(enemy.world_motion.position);
    enemy.world_motion.advance();

    if enemy.flags & ENEMY_FLAG_LIMITED != 0 {
        let half = enemy.movement_bounds_size_x * 0.5;
        if enemy.movement_bounds_center_x - half > enemy.world_motion.position.x {
            enemy.world_motion.position.x = enemy.movement_bounds_center_x - half;
        } else if enemy.movement_bounds_center_x + half < enemy.world_motion.position.x {
            enemy.world_motion.position.x = enemy.movement_bounds_center_x + half;
        }
        let half = enemy.movement_bounds_size_y * 0.5;
        if enemy.movement_bounds_center_y - half > enemy.world_motion.position.y {
            enemy.world_motion.position.y = enemy.movement_bounds_center_y - half;
        } else if enemy.movement_bounds_center_y + half < enemy.world_motion.position.y {
            enemy.world_motion.position.y = enemy.movement_bounds_center_y + half;
        }
        enemy.offset_motion.position =
            enemy.world_motion.position.sub(enemy.base_motion.position);
    }

    if !enemy_is_visible_once(enemy) {
        if enemy.flags & ENEMY_FLAG_VISIBLE_ONCE != 0 && enemy.flags & 4 == 0 {
            return -1;
        }
    } else {
        enemy.flags |= ENEMY_FLAG_VISIBLE_ONCE;
    }

    if enemy.flags & 0x100000 != 0 {
        if manager.globals.animation_mode_value28 != 0 && enemy.flags & 0x200000 == 0 {
            enemy.animation_base_script = enemy.animation_script_primary;
            let id = enemy.managed_vm_ids[0];
            if id != 0 {
                world
                    .anm
                    .rescript_vm_by_id(id, enemy.animation_script_primary);
            }
            enemy.flags |= 0x200001;
        } else if manager.globals.animation_mode_value28 == 0
            && enemy.flags & 0x200000 != 0
        {
            enemy.animation_base_script = enemy.animation_script_alternate;
            let id = enemy.managed_vm_ids[0];
            if id != 0 {
                world
                    .anm
                    .rescript_vm_by_id(id, enemy.animation_script_alternate);
            }
            enemy.flags &= 0xffdf_fffe;
        }
    }

    if run_ecl(enemy, manager, world) != 0 {
        return -1;
    }

    enemy.flags &= !0x2000;
    if enemy.flags & 0x11 == 0 {
        let mut damage = world.player.calculate_damage_to_target_with_bomb(
            world.anm,
            world.score,
            enemy.world_motion.position,
            Float2::new(enemy.damage_hitbox.x, enemy.damage_hitbox.y),
            world.bomb,
            Some(&manager.globals),
            manager.has_boss(),
        );
        if world.player.runtime_state == 2 || world.player.runtime_state == 0 {
            damage /= 5;
        }
        if damage != 0 {
            if manager.globals.flags_378c & 1 != 0 && enemy.flags & ENEMY_FLAG_BOSS != 0 {
                damage /= 5;
                if damage <= 0 {
                    damage = 1;
                }
            }
            if enemy.flags & 8 == 0 && enemy.damage_reduction_timer.current <= 0 {
                enemy.life = enemy.life.wrapping_sub(damage);
            }
            if let Some(callback) = resolve_runtime_callback(enemy, manager) {
                reset_ecl_state(enemy);
                set_subroutine(enemy, &manager.db, &callback);
                if run_ecl(enemy, manager, world) != 0 {
                    return -1;
                }
            }
            if enemy.life <= 0 && enemy.flags & 0x40 == 0 {
                gui_score_add(world.score, enemy.score_reward);
                if finalize_death(enemy, manager, world) != 0 {
                    return 1;
                }
            }
            enemy.flags |= 0x2000;
        }
    }

    if let Some(callback) = resolve_runtime_callback(enemy, manager) {
        reset_ecl_state(enemy);
        set_subroutine(enemy, &manager.db, &callback);
    }

    if enemy.flags & 0x12 == 0 && enemy.player_collision_timer.current <= 0 {
        let primary = manager.primary_resource();
        world.player.check_player_collision(
            world.anm,
            primary,
            enemy.world_motion.position,
            Float2::new(
                enemy.player_collision_hitbox.x,
                enemy.player_collision_hitbox.y,
            ),
        );
    }

    if enemy.flags & ENEMY_FLAG_FACES != 0 {
        let direction = if enemy.world_motion.velocity.x < -0.1 {
            -1
        } else if enemy.world_motion.velocity.x > 0.1 {
            1
        } else {
            0
        };
        let previous_direction = enemy.animation_direction;
        if previous_direction != direction {
            let script_offset = match previous_direction {
                -1 => {
                    if direction == 0 {
                        3
                    } else {
                        2
                    }
                }
                0 => i32::from(direction != -1) + 1,
                1 => {
                    if direction == 0 {
                        4
                    } else {
                        1
                    }
                }
                _ => 0,
            };
            enemy.animation_direction = direction;
            let id = enemy.managed_vm_ids[0];
            if id != 0 {
                let script = enemy
                    .animation_base_script
                    .wrapping_add(script_offset);
                world.anm.rescript_vm_by_id(id, script);
            }
        }
    }

    for index in 0..8 {
        let id = enemy.managed_vm_ids[index];
        if id == 0 {
            continue;
        }
        if enemy.flags & ENEMY_FLAG_UNSCROLLED == 0 {
            world.anm.set_vm_world_position(id, enemy.world_motion.position);
        } else {
            world.anm.set_vm_position(id, enemy.world_motion.position);
        }
    }

    let mut primary_id = enemy.managed_vm_ids[0];
    if primary_id != 0 && world.anm.find_vm_slot(primary_id).is_none() {
        primary_id = 0;
        enemy.managed_vm_ids[0] = 0;
    }
    match world.player.tracked_enemy {
        None => {}
        Some(tracked_id) => {
            if manager.enemy_position(tracked_id, enemy).is_none() {
                world.player.tracked_enemy = None;
                world.player.tracked_enemy_valid = false;
                world.player.tracked_enemy_x = 0.0;
            }
        }
    }

    if enemy.flags & 0x11 == 0 && enemy.flags & 0xc0000 == 0 {
        let tracked_pos = world
            .player
            .tracked_enemy
            .and_then(|id| manager.enemy_position(id, enemy));
        let should_track = match tracked_pos {
            None => {
                world.player.tracked_enemy.is_none() || !world.player.tracked_enemy_valid
            }
            Some(tracked) => {
                (tracked.x - world.player.draw_position.x).abs()
                    < (enemy.world_motion.position.x - world.player.draw_position.x).abs()
            }
        };
        if should_track {
            if !world.player.tracked_enemy_valid {
                world.player.tracked_enemy = Some(enemy.id);
            }
            world.player.tracked_enemy = Some(enemy.id);
            world.player.tracked_enemy_valid = true;
            world.player.tracked_enemy_x = enemy.world_motion.position.x;
        }
    }

    if enemy.damage_flash_frames == 0 {
        if enemy.flags & 0x2000 != 0 {
            if primary_id != 0
                && let Some(slot) = world.anm.find_vm_slot(primary_id)
            {
                let vm = &mut world.anm.vms[slot].vm;
                vm.secondary_color = Color::new(0, 0, 255, 255);
                vm.flags |= F_USE_SECONDARY_COLOR;
            }
            enemy.damage_flash_frames = 4;
            let mut low_life_cue = false;
            if enemy.flags & 0x8000 != 0 {
                let game_flags = manager.globals.flags_378c;
                if ((game_flags & 1 == 0) || (game_flags & 8 == 0))
                    && (((game_flags & 1 != 0) && enemy.life_to_next_callback < 300)
                        || ((game_flags & 1 == 0) && enemy.life_to_next_callback < 900))
                {
                    low_life_cue = true;
                }
            }
            manager.events.push(EnemyEvent::Sound {
                cue: if low_life_cue { 0x23 } else { 0x13 },
                position_x: enemy.world_motion.position.x,
            });
        }
    } else {
        if primary_id != 0
            && let Some(slot) = world.anm.find_vm_slot(primary_id)
        {
            world.anm.vms[slot].vm.flags &= !F_USE_SECONDARY_COLOR;
        }
        enemy.damage_flash_frames = enemy.damage_flash_frames.wrapping_sub(1);
    }

    if enemy.damage_reduction_timer.current > 0 {
        enemy.damage_reduction_timer.add(-1.0);
    }
    if enemy.player_collision_timer.current > 0 {
        enemy.player_collision_timer.add(-1.0);
    }
    enemy.update_timer.tick();
    0
}

/// `EnemyFinalizeDeath` (0x40E5F0); returns 1 (manager removes the enemy).
fn finalize_death(
    enemy: &mut Enemy,
    manager: &mut EnemyManager,
    world: &mut EnemyWorld<'_>,
) -> i32 {
    if enemy.death_sound_id >= 0 {
        manager.events.push(EnemyEvent::Sound {
            cue: enemy.death_sound_id,
            position_x: enemy.world_motion.position.x,
        });
    }
    if enemy.death_effect_script >= 0 {
        let resource_index = enemy.death_effect_resource_index.max(0) as usize;
        if let Some(Some(loaded)) = manager.resources.get(resource_index).copied()
            && loaded != 0
        {
            world.anm.create_vm_at_world(
                loaded,
                enemy.death_effect_script,
                enemy.world_motion.position,
                0,
            );
        }
    }
    let position = enemy.world_motion.position;
    if enemy.item_drops.main_item_type > 0 {
        manager.events.push(EnemyEvent::ItemSpawn {
            position,
            kind: enemy.item_drops.main_item_type,
            color: u32::MAX,
            angle: -fmath::PI * 0.5,
            magnitude: 2.2,
        });
    }
    drop_item_counts_core(
        position,
        &mut enemy.item_drops,
        &mut world.anm.rng,
        &mut manager.events,
    );
    enemy.item_drops.main_item_type = 0;
    world.score.extend_faith_timer(10);
    1
}

/// `EnemyDropItemCountsCore` (0x40C3B0). Consumes the same RNG draws as the
/// original scatter even while the item pool is not translated yet.
pub fn drop_item_counts_core(
    position: Float3,
    drops: &mut EnemyItemDropState,
    rng: &mut Rng,
    events: &mut Vec<EnemyEvent>,
) {
    let mut angle = rng.next_f32_signed() * fmath::PI;
    for item_index in 0..11 {
        let count = drops.counts_by_kind[item_index];
        for _ in 0..count {
            let mut offset_x = fmath::cos_f(angle) * drops.radius_x;
            let mut offset_y = fmath::sin_f(angle) * drops.radius_y;
            let radius_bits = rng.next_u32();
            let radius_scale = radius_bits as f32 * 1.164_153_2e-10 + 0.5;
            offset_x *= radius_scale;
            offset_y *= radius_scale;
            offset_x += position.x;
            offset_y += position.y;
            events.push(EnemyEvent::ItemSpawn {
                position: Float3::new(offset_x, offset_y, position.z),
                kind: (item_index + 1) as i32,
                color: u32::MAX,
                angle: -fmath::PI * 0.5,
                magnitude: 2.2,
            });
            let angle_bits = rng.next_u32();
            let angle_random = angle_bits as f32 * 4.656_612_5e-10 - 1.0;
            angle = wrap_angle(angle_random * 0.785_398_2 + angle + fmath::PI * 0.5);
        }
    }
    drops.counts_by_kind = [0; 11];
    drops.unknown_030 = 0;
}

// ---------------------------------------------------------------------------
// Read-only source helpers for inline ECL data.

fn inline_name_at(db: &EclDatabase, ins: Instruction, name_offset: usize) -> Option<Vec<u8>> {
    let data = db.file_data(ins.file)?;
    let start = ins.off.checked_add(name_offset)?;
    let end = ins
        .off
        .checked_add(usize::from(ins.size))
        .unwrap_or(data.len())
        .min(data.len());
    let slice = data.get(start..end)?;
    let len = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    Some(slice[..len].to_vec())
}

fn spawn_inline_name(db: &EclDatabase, ins: Instruction) -> Option<Vec<u8>> {
    let data = db.file_data(ins.file)?;
    let len = u32_at(data, ins.off + 0x10)? as usize;
    let start = ins.off + 0x14;
    let slice = data.get(start..start.checked_add(len)?)?;
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    Some(slice[..end].to_vec())
}

fn spawn_scalar_word(db: &EclDatabase, ins: Instruction, word_index: usize) -> u32 {
    let Some(data) = db.file_data(ins.file) else {
        return 0;
    };
    u32_at(data, ins.off + 0x10 + word_index * 4).unwrap_or(0)
}

fn decode_spell_name(db: &EclDatabase, ins: Instruction) -> Option<Vec<u8>> {
    let data = db.file_data(ins.file)?;
    let length = u32_at(data, ins.off + 0x1c)? as usize;
    let text = data.get(ins.off + 0x20..ins.off + 0x20 + length)?;
    let mut key = 0x77u8;
    let mut step = 7u8;
    let mut name = Vec::with_capacity(length);
    for &byte in text {
        name.push(byte ^ key);
        key = key.wrapping_add(step);
        step = step.wrapping_add(0x10);
    }
    if let Some(end) = name.iter().position(|&b| b == 0) {
        name.truncate(end);
    }
    Some(name)
}

fn decoded_unset(x: f32) -> bool {
    (x as f64) > -999_999.0
}

// ---------------------------------------------------------------------------
// Enemy ECL host (EnemyFullObjectView operand/opcode methods).

struct EnemyEclHost<'a, 'w> {
    enemy: &'a mut Enemy,
    manager: &'a mut EnemyManager,
    world: &'a mut EnemyWorld<'w>,
}

impl EnemyEclHost<'_, '_> {
    fn arg_int(
        &mut self,
        vm: &mut EclVmContext,
        db: &EclDatabase,
        ins: Instruction,
        index: usize,
    ) -> i32 {
        vm.read_int(self, db, ins, index)
    }

    fn arg_float(
        &mut self,
        vm: &mut EclVmContext,
        db: &EclDatabase,
        ins: Instruction,
        index: usize,
    ) -> f32 {
        vm.read_float(self, db, ins, index)
    }

    fn raw_int_arg(
        &mut self,
        vm: &mut EclVmContext,
        db: &EclDatabase,
        ins: Instruction,
        flag_index: usize,
        raw: u32,
    ) -> i32 {
        vm.read_int_value(self, db, ins, flag_index, raw as i32)
    }

    fn raw_float_arg(
        &mut self,
        vm: &mut EclVmContext,
        ins: Instruction,
        flag_index: usize,
        raw: u32,
    ) -> f32 {
        vm.read_float_value(self, ins, flag_index, f32::from_bits(raw))
    }

    fn write_int_arg(
        &mut self,
        vm: &mut EclVmContext,
        db: &EclDatabase,
        ins: Instruction,
        index: usize,
        value: i32,
    ) {
        vm.write_int_dest(self, db, ins, index, value);
    }

    fn write_float_arg(
        &mut self,
        vm: &mut EclVmContext,
        db: &EclDatabase,
        ins: Instruction,
        index: usize,
        value: f32,
    ) {
        vm.write_float_dest(self, db, ins, index, value);
    }

    fn difficulty(&self) -> i32 {
        self.world.score.difficulty
    }

    fn rank(&self) -> i32 {
        self.world.score.rank
    }

    fn special_enemy_position(&self, slot: usize) -> Option<Float3> {
        let id = self.manager.special_enemy_slots.get(slot).copied().flatten()?;
        self.manager.enemy_position(id, self.enemy)
    }

    fn loaded_resource(&self, index: i32) -> Option<LoadedId> {
        let index = usize::try_from(index).ok()?;
        self.manager.resources.get(index).copied().flatten()
    }

    fn release_managed_vm(&mut self, slot: usize) {
        if let Some(id) = self.enemy.managed_vm_ids.get_mut(slot) {
            if *id != 0 {
                self.world.anm.mark_for_deletion(*id);
                *id = 0;
            }
        }
    }

    fn create_managed_vm(&mut self, slot: usize, script: i32) {
        if slot >= self.enemy.managed_vm_ids.len() {
            return;
        }
        let resource = self.enemy.selected_anm_resource_index;
        let loaded = self.loaded_resource(resource);
        let id = loaded.map_or(0, |loaded| {
            self.world
                .anm
                .create_vm_variant2(loaded, script, ENEMY_PRIMARY_VM_LAYER)
        });
        self.enemy.managed_vm_ids[slot] = id;
        if slot == 0 {
            if let Some(vm_slot) = self.world.anm.find_vm_slot(id) {
                let vm = &self.world.anm.vms[vm_slot].vm;
                self.enemy.visibility_extent_x = vm.sprite_height * vm.scale_y;
                self.enemy.visibility_extent_y = vm.sprite_width * vm.scale_x;
            }
        }
        if self.enemy.flags & ENEMY_FLAG_INTANGIBLE != 0 {
            self.world.anm.clear_vm_flag2(id);
        }
    }

    fn create_effect_vm(&mut self, resource: i32, script: i32) -> u32 {
        let Some(loaded) = self.loaded_resource(resource) else {
            return 0;
        };
        self.world
            .anm
            .create_vm_variant2(loaded, script, ENEMY_EFFECT_VM_LAYER)
    }

    fn setup_effect_position(&mut self, id: u32) {
        if id == 0 {
            return;
        }
        let position = if self.enemy.flags & ENEMY_FLAG_UNSCROLLED == 0 {
            let mut anchor = EclWorldAnchor::default();
            anchor.publish(self.enemy.world_motion.position)
        } else {
            self.enemy.world_motion.position
        };
        self.world.anm.set_vm_position_offset(id, position);
    }

    fn spawn_enemy_request(
        &mut self,
        vm: &mut EclVmContext,
        db: &EclDatabase,
        ins: Instruction,
        opcode: u32,
    ) {
        let no_boss = matches!(opcode, 0x109 | 0x10a | 0x10b | 0x10c | 0x10f);
        let mirrored = matches!(opcode, 0x104 | 0x105 | 0x10b | 0x10c);
        let abs = matches!(opcode, 0x101 | 0x105 | 0x10a | 0x10c);
        let three_d = matches!(opcode, 0x10e | 0x10f);
        if no_boss && self.manager.has_boss() {
            return;
        }
        let Some(name) = spawn_inline_name(db, ins) else {
            return;
        };
        let Some(data) = db.file_data(ins.file) else {
            return;
        };
        let inline = u32_at(data, ins.off + 0x10).unwrap_or(0);
        let first = ((inline.wrapping_add(4)) >> 2) as usize;
        let x_raw = spawn_scalar_word(db, ins, first);
        let y_raw = spawn_scalar_word(db, ins, first + 1);
        let mut request = EnemySpawnRequest::default();
        if three_d {
            let x = self.raw_float_arg(vm, ins, 1, x_raw);
            let y = self.raw_float_arg(vm, ins, 2, y_raw);
            let z = self.raw_float_arg(vm, ins, 3, spawn_scalar_word(db, ins, first + 2));
            request.position = Float3::new(
                x + self.manager.globals.global_position_offset.x,
                y + self.manager.globals.global_position_offset.y,
                z,
            );
            request.life =
                self.raw_int_arg(vm, db, ins, 4, spawn_scalar_word(db, ins, first + 3));
            request.score_reward =
                self.raw_int_arg(vm, db, ins, 5, spawn_scalar_word(db, ins, first + 4));
            request.item_drop_type =
                self.raw_int_arg(vm, db, ins, 6, spawn_scalar_word(db, ins, first + 5));
            request.set_flag_40000 = 1;
        } else {
            let x = self.raw_float_arg(vm, ins, 1, x_raw);
            let y = self.raw_float_arg(vm, ins, 2, y_raw);
            if abs {
                request.position = Float3::new(x, y, 0.0);
            } else if self.enemy.flags & ENEMY_FLAG_UNSCROLLED != 0 {
                let world_position = Float3::new(
                    self.enemy.world_motion.position.x + x,
                    self.enemy.world_motion.position.y + y,
                    self.enemy.world_motion.position.z,
                );
                match self.world.camera {
                    Some(camera) => {
                        let projected = camera.project(world_position, &crate::core::types::Matrix::identity());
                        request.position = Float3::new(
                            projected.x - 224.0,
                            projected.y - 16.0,
                            0.0,
                        );
                    }
                    None => {
                        request.position = Float3::new(
                            world_position.x,
                            world_position.y,
                            0.0,
                        );
                    }
                }
            } else {
                request.position = Float3::new(
                    self.enemy.world_motion.position.x + x,
                    self.enemy.world_motion.position.y + y,
                    0.0,
                );
            }
            request.life =
                self.raw_int_arg(vm, db, ins, 3, spawn_scalar_word(db, ins, first + 2));
            request.score_reward =
                self.raw_int_arg(vm, db, ins, 4, spawn_scalar_word(db, ins, first + 3));
            request.item_drop_type =
                self.raw_int_arg(vm, db, ins, 5, spawn_scalar_word(db, ins, first + 4));
        }
        if mirrored {
            request.set_flag_0800 = 1;
        }
        request.ecl_variables = self.enemy.ecl_variables;
        spawn_enemy(self.manager, self.world, &name, request);
    }

    fn kill_all_enemies(&mut self) {
        let mut effects = Vec::new();
        for enemy in &mut self.manager.enemies {
            if ((enemy.flags & 0x50 == 0 && enemy.flags & 0xc000 == 0)
                || enemy.flags & 0x80 != 0)
                && enemy.death_effect_script >= 0
            {
                let resource = enemy.death_effect_resource_index.max(0) as usize;
                if let Some(Some(loaded)) = self.manager.resources.get(resource).copied()
                    && loaded != 0
                {
                    effects.push((
                        loaded,
                        enemy.death_effect_script,
                        enemy.world_motion.position,
                    ));
                }
                enemy.flags |= 0x20000;
            } else if (enemy.flags & 0x50 == 0 && enemy.flags & 0xc000 == 0)
                || enemy.flags & 0x80 != 0
            {
                enemy.flags |= 0x20000;
            }
        }
        for (loaded, script, position) in effects {
            self.world
                .anm
                .create_vm_at_world(loaded, script, position, 0);
        }
        self.manager.timer.previous = self.manager.timer.current;
        self.manager.timer.current = self.manager.timer.current.wrapping_add(1);
        self.manager.timer.subframe += 1.0;
    }

    fn drop_flush(&mut self) {
        let position = self.enemy.world_motion.position;
        if self.enemy.item_drops.main_item_type > 0 {
            self.manager.events.push(EnemyEvent::ItemSpawn {
                position,
                kind: self.enemy.item_drops.main_item_type,
                color: u32::MAX,
                angle: -fmath::PI * 0.5,
                magnitude: 2.2,
            });
        }
        drop_item_counts_core(
            position,
            &mut self.enemy.item_drops,
            &mut self.world.anm.rng,
            &mut self.manager.events,
        );
        self.enemy.item_drops.main_item_type = 0;
    }

    fn configure_interrupt(&mut self, slot: i32, life: i32, timer: i32, name: Option<Vec<u8>>) {
        let Some(index) = usize::try_from(slot).ok() else {
            return;
        };
        if index >= self.enemy.callback_thresholds.len() {
            return;
        }
        self.enemy.callback_thresholds[index].life_threshold = life;
        if life >= 0 {
            self.enemy.callback_thresholds[index].timer_threshold = timer;
            self.enemy.callback_thresholds[index].life_callback_name = name.clone();
            self.enemy.callback_thresholds[index].timer_callback_name = name;
        }
    }

    fn start_spell(&mut self, id: i32, name: Vec<u8>, duration: i32) {
        let bonus = (self.world.score.selected_stage * 3 + 10)
            .wrapping_mul(self.world.score.faith)
            .wrapping_mul(10);
        let initial_bonus = if bonus >= 100_000_000 {
            99_999_999
        } else {
            bonus
        };
        {
            let globals = &mut self.manager.globals;
            globals.spell_timer.set_current(0);
            globals.spell_id = id;
            globals.spell_name = name.clone();
            globals.flags_378c = (globals.flags_378c & !0x18) | 3;
            globals.spell_duration = duration;
            globals.current_spell_bonus = bonus;
            globals.initial_spell_bonus = initial_bonus;
        }
        self.manager.events.push(EnemyEvent::SpellStart {
            id,
            name,
            duration,
        });
    }

    fn end_spell(&mut self) {
        if self.manager.globals.flags_378c & 1 == 0 {
            return;
        }
        self.manager.globals.flags_378c &= !1;
        if self.manager.globals.flags_378c & 2 != 0 {
            let bonus = self.manager.globals.current_spell_bonus;
            gui_score_add(self.world.score, bonus);
            self.manager.events.push(EnemyEvent::SpellBonus { score: bonus });
        }
        self.manager.events.push(EnemyEvent::SpellEnd);
    }

    fn set_chapter(&mut self, chapter: i32) {
        if self.manager.globals.chapter == chapter {
            self.manager.globals.chapter = chapter;
            return;
        }
        self.manager.globals.chapter = chapter;
        self.manager.globals.chapter_timer = 0;
    }

}

impl EclHost for EnemyEclHost<'_, '_> {
    fn read_ecl_int(&mut self, id: i32) -> i32 {
        match id {
            ECL_OPERAND_RANDOM_U32 => self.world.anm.rng.next_u32() as i32,
            ECL_OPERAND_RANDOM_UNIT => self.world.anm.rng.next_f32() as i32,
            ECL_OPERAND_RANDOM_SIGNED => self.world.anm.rng.next_f32_signed() as i32,
            ECL_OPERAND_PLAYER_X_A | ECL_OPERAND_PLAYER_X_B => {
                self.world.player.draw_position.x as i32
            }
            ECL_OPERAND_PLAYER_Y_A | ECL_OPERAND_PLAYER_Y_B => {
                self.world.player.draw_position.y as i32
            }
            ECL_OPERAND_UPDATE_TIMER => self.enemy.update_timer.current,
            ECL_OPERAND_FLAG_10000 => ((self.enemy.flags >> 16) & 1) as i32,
            ECL_OPERAND_INT_0 => self.enemy.ecl_variables.integers[0],
            ECL_OPERAND_INT_1 => self.enemy.ecl_variables.integers[1],
            ECL_OPERAND_INT_2 => self.enemy.ecl_variables.integers[2],
            ECL_OPERAND_INT_3 => self.enemy.ecl_variables.integers[3],
            ECL_OPERAND_FLOAT_0 => self.enemy.ecl_variables.floats[0] as i32,
            ECL_OPERAND_FLOAT_1 => self.enemy.ecl_variables.floats[1] as i32,
            ECL_OPERAND_FLOAT_2 => self.enemy.ecl_variables.floats[2] as i32,
            ECL_OPERAND_FLOAT_3 => self.enemy.ecl_variables.floats[3] as i32,
            ECL_OPERAND_WORLD_X_A | ECL_OPERAND_WORLD_X_B => {
                self.enemy.world_motion.position.x as i32
            }
            ECL_OPERAND_POSITION_Y_A | ECL_OPERAND_POSITION_Y_B => {
                self.enemy.world_motion.position.y as i32
            }
            ECL_OPERAND_OFFSET_X_A | ECL_OPERAND_OFFSET_X_B => {
                self.enemy.offset_motion.position.x as i32
            }
            ECL_OPERAND_OFFSET_Y_A | ECL_OPERAND_OFFSET_Y_B => {
                self.enemy.offset_motion.position.y as i32
            }
            ECL_OPERAND_BASE_X_A | ECL_OPERAND_BASE_X_B => {
                self.enemy.base_motion.position.x as i32
            }
            ECL_OPERAND_BASE_Y_A | ECL_OPERAND_BASE_Y_B => {
                self.enemy.base_motion.position.y as i32
            }
            ECL_OPERAND_OFFSET_VALUE1C => self.enemy.offset_motion.angle as i32,
            ECL_OPERAND_BASE_VALUE1C => self.enemy.base_motion.angle as i32,
            ECL_OPERAND_WORLD_VELOCITY_ANGLE => fmath::atan2_f(
                self.enemy.world_motion.velocity.y,
                self.enemy.world_motion.velocity.x,
            ) as i32,
            ECL_OPERAND_OFFSET_VALUE18 => self.enemy.offset_motion.speed as i32,
            ECL_OPERAND_BASE_VALUE18 => self.enemy.base_motion.speed as i32,
            ECL_OPERAND_OFFSET_VALUE20 => self.enemy.offset_motion.radial_speed as i32,
            ECL_OPERAND_BASE_VALUE20 => self.enemy.base_motion.radial_speed as i32,
            ECL_OPERAND_SPECIAL_ENEMY_X => self
                .special_enemy_position(0)
                .map_or(0, |p| p.x as i32),
            ECL_OPERAND_SPECIAL_ENEMY_Y => self
                .special_enemy_position(0)
                .map_or(0, |p| p.y as i32),
            ECL_OPERAND_PRIMARY_VM_VALUE38A => {
                let id = self.enemy.managed_vm_ids[0];
                self.world
                    .anm
                    .find_vm_slot(id)
                    .and_then(|slot| self.world.anm.vms.get(slot))
                    .map_or(0, |slot| i32::from(slot.vm.script_index))
            }
            ECL_OPERAND_RANK => self.world.score.rank,
            ECL_OPERAND_DIFFICULTY => self.world.score.difficulty,
            ECL_OPERAND_LIFE => self.enemy.life,
            ECL_OPERAND_DIFFICULTY_IS_0 => i32::from(self.difficulty() == 0),
            ECL_OPERAND_DIFFICULTY_IS_1 => i32::from(self.difficulty() == 1),
            ECL_OPERAND_DIFFICULTY_IS_2 => i32::from(self.difficulty() == 2),
            ECL_OPERAND_DIFFICULTY_IS_3 => i32::from(self.difficulty() == 3),
            ECL_OPERAND_ONE => 1,
            _ => 0,
        }
    }

    fn resolve_ecl_int(&mut self, id: i32) -> Option<&mut i32> {
        match id {
            ECL_OPERAND_INT_0..=ECL_OPERAND_INT_3 => {
                let index = (id - ECL_OPERAND_INT_0) as usize;
                self.enemy.ecl_variables.integers.get_mut(index)
            }
            _ => None,
        }
    }

    fn read_ecl_float(&mut self, id: i32) -> f32 {
        match id {
            ECL_OPERAND_RANDOM_U32 => self.world.anm.rng.next_u32() as f32,
            ECL_OPERAND_RANDOM_UNIT => self.world.anm.rng.next_f32(),
            ECL_OPERAND_RANDOM_SIGNED => self.world.anm.rng.next_f32_signed(),
            ECL_OPERAND_RANDOM_ANGLE => {
                self.world.anm.rng.next_f32_signed() * fmath::PI
            }
            ECL_OPERAND_PLAYER_X_A | ECL_OPERAND_PLAYER_X_B => {
                self.world.player.draw_position.x
            }
            ECL_OPERAND_PLAYER_Y_A | ECL_OPERAND_PLAYER_Y_B => {
                self.world.player.draw_position.y
            }
            ECL_OPERAND_ANGLE_TO_PLAYER_WORLD => {
                angle_from_player(self.world.player, self.enemy.world_motion.position)
            }
            ECL_OPERAND_UPDATE_TIMER => self.enemy.update_timer.subframe,
            ECL_OPERAND_FLAG_10000 => ((self.enemy.flags >> 16) & 1) as f32,
            ECL_OPERAND_INT_0 => self.enemy.ecl_variables.integers[0] as f32,
            ECL_OPERAND_INT_1 => self.enemy.ecl_variables.integers[1] as f32,
            ECL_OPERAND_INT_2 => self.enemy.ecl_variables.integers[2] as f32,
            ECL_OPERAND_INT_3 => self.enemy.ecl_variables.integers[3] as f32,
            ECL_OPERAND_FLOAT_0 => self.enemy.ecl_variables.floats[0],
            ECL_OPERAND_FLOAT_1 => self.enemy.ecl_variables.floats[1],
            ECL_OPERAND_FLOAT_2 => self.enemy.ecl_variables.floats[2],
            ECL_OPERAND_FLOAT_3 => self.enemy.ecl_variables.floats[3],
            ECL_OPERAND_WORLD_X_A | ECL_OPERAND_WORLD_X_B => {
                self.enemy.world_motion.position.x
            }
            ECL_OPERAND_POSITION_Y_A | ECL_OPERAND_POSITION_Y_B => {
                self.enemy.world_motion.position.y
            }
            ECL_OPERAND_OFFSET_X_A | ECL_OPERAND_OFFSET_X_B => {
                self.enemy.offset_motion.position.x
            }
            ECL_OPERAND_OFFSET_Y_A | ECL_OPERAND_OFFSET_Y_B => {
                self.enemy.offset_motion.position.y
            }
            ECL_OPERAND_BASE_X_A | ECL_OPERAND_BASE_X_B => {
                self.enemy.base_motion.position.x
            }
            ECL_OPERAND_BASE_Y_A | ECL_OPERAND_BASE_Y_B => {
                self.enemy.base_motion.position.y
            }
            ECL_OPERAND_OFFSET_VALUE1C => self.enemy.offset_motion.angle,
            ECL_OPERAND_BASE_VALUE1C => self.enemy.base_motion.angle,
            ECL_OPERAND_WORLD_VELOCITY_ANGLE => fmath::atan2_f(
                self.enemy.world_motion.velocity.y,
                self.enemy.world_motion.velocity.x,
            ),
            ECL_OPERAND_OFFSET_VALUE18 => self.enemy.offset_motion.speed,
            ECL_OPERAND_BASE_VALUE18 => self.enemy.base_motion.speed,
            ECL_OPERAND_OFFSET_VALUE20 => self.enemy.offset_motion.radial_speed,
            ECL_OPERAND_BASE_VALUE20 => self.enemy.base_motion.radial_speed,
            ECL_OPERAND_SPECIAL_ENEMY_X => self
                .special_enemy_position(0)
                .map_or(0.0, |p| p.x),
            ECL_OPERAND_SPECIAL_ENEMY_Y => self
                .special_enemy_position(0)
                .map_or(0.0, |p| p.y),
            ECL_OPERAND_RANK => self.world.score.rank as f32,
            ECL_OPERAND_DIFFICULTY => self.world.score.difficulty as f32,
            ECL_OPERAND_ONE => 1.0,
            ECL_OPERAND_ANGLE_TO_PLAYER_OFFSET => {
                angle_from_player(self.world.player, self.enemy.offset_motion.position)
            }
            ECL_OPERAND_ANGLE_TO_PLAYER_BASE => {
                angle_from_player(self.world.player, self.enemy.base_motion.position)
            }
            ECL_OPERAND_LIFE => self.enemy.life as f32,
            ECL_OPERAND_DIFFICULTY_IS_0 => f32::from(u8::from(self.difficulty() == 0)),
            ECL_OPERAND_DIFFICULTY_IS_1 => f32::from(u8::from(self.difficulty() == 1)),
            ECL_OPERAND_DIFFICULTY_IS_2 => f32::from(u8::from(self.difficulty() == 2)),
            ECL_OPERAND_DIFFICULTY_IS_3 => f32::from(u8::from(self.difficulty() == 3)),
            _ => 0.0,
        }
    }

    fn resolve_ecl_float(&mut self, id: i32) -> Option<&mut f32> {
        match id {
            ECL_OPERAND_FLOAT_0..=ECL_OPERAND_FLOAT_3 => {
                let index = (id - ECL_OPERAND_FLOAT_0) as usize;
                self.enemy.ecl_variables.floats.get_mut(index)
            }
            _ => None,
        }
    }

    fn spawn_thread(
        &mut self,
        vm: &mut EclVmContext,
        db: &EclDatabase,
        thread_id: i32,
        first_argument: u32,
    ) {
        let mut context = EclVmContext::new();
        context.thread_id = thread_id;
        context.difficulty_mask = vm.difficulty_mask;
        context.current_time = 0.0;
        context.instruction = None;
        EclVmContext::start_subroutine_from(
            vm,
            &mut context,
            self,
            db,
            first_argument,
        );
        self.enemy.threads.push(EnemyThread { vm: context });
    }

    fn stop_thread(&mut self, id: i32) {
        if self.enemy.primary_vm.thread_id == id {
            self.enemy.primary_vm.instruction = None;
        }
        for thread in &mut self.enemy.threads {
            if thread.vm.thread_id == id {
                thread.vm.instruction = None;
            }
        }
    }

    fn set_thread_flag(&mut self, id: i32, on: bool) {
        if self.enemy.primary_vm.thread_id == id {
            if on {
                self.enemy.primary_vm.flags |= 1;
            } else {
                self.enemy.primary_vm.flags &= !1;
            }
        }
        for thread in &mut self.enemy.threads {
            if thread.vm.thread_id == id {
                if on {
                    thread.vm.flags |= 1;
                } else {
                    thread.vm.flags &= !1;
                }
            }
        }
    }

    fn set_thread_control(&mut self, id: i32, value: i32) {
        if self.enemy.primary_vm.thread_id == id {
            self.enemy.primary_vm.thread_control = value;
        }
        for thread in &mut self.enemy.threads {
            if thread.vm.thread_id == id {
                thread.vm.thread_control = value;
            }
        }
    }

    fn stop_all_threads(&mut self) {
        for thread in &mut self.enemy.threads {
            thread.vm.instruction = None;
        }
    }

    fn dispatch_ecl(
        &mut self,
        vm: &mut EclVmContext,
        db: &EclDatabase,
        ins: Instruction,
    ) -> i32 {
        let opcode = ins.opcode as u32;
        match opcode {
            // Enemy spawning -------------------------------------------------
            0x100 | 0x101 | 0x104 | 0x105 | 0x109 | 0x10a | 0x10b | 0x10c
            | 0x10e | 0x10f => {
                self.spawn_enemy_request(vm, db, ins, opcode);
            }
            0x102 => {
                self.enemy.selected_anm_resource_index = self.arg_int(vm, db, ins, 0);
            }
            0x103 => {
                let slot = self.arg_int(vm, db, ins, 0);
                let script = self.arg_int(vm, db, ins, 1);
                if let Ok(index) = usize::try_from(slot) {
                    self.release_managed_vm(index);
                    if script >= 0 {
                        self.create_managed_vm(index, script);
                        if index == 0 {
                            self.enemy.primary_anm_script_index = script;
                            self.enemy.primary_anm_resource_index =
                                self.enemy.selected_anm_resource_index;
                        }
                    }
                }
            }
            0x106 => {
                let slot = self.arg_int(vm, db, ins, 0);
                let script = self.arg_int(vm, db, ins, 1);
                if let Ok(index) = usize::try_from(slot)
                    && index < self.enemy.managed_vm_ids.len()
                {
                    self.release_managed_vm(index);
                    self.create_managed_vm(index, script);
                    if index == 0 {
                        self.enemy.flags |= ENEMY_FLAG_FACES;
                        self.enemy.animation_base_script = script;
                        self.enemy.primary_anm_script_index = script;
                        self.enemy.animation_direction = 0;
                        self.enemy.primary_anm_resource_index =
                            self.enemy.selected_anm_resource_index;
                    }
                }
            }
            0x10d => {
                let slot = self.arg_int(vm, db, ins, 0);
                if let Ok(index) = usize::try_from(slot)
                    && index < self.enemy.managed_vm_ids.len()
                {
                    self.release_managed_vm(index);
                    let script = self.enemy.animation_base_script.wrapping_add(5);
                    self.create_managed_vm(index, script);
                }
            }
            0x107 => {
                let file = self.arg_int(vm, db, ins, 0);
                let script = self.arg_int(vm, db, ins, 1);
                let id = self.create_effect_vm(file, script);
                self.setup_effect_position(id);
            }
            0x110 => {
                let file = self.arg_int(vm, db, ins, 0);
                let script = self.arg_int(vm, db, ins, 1);
                let id = self.loaded_resource(file).map_or(0, |loaded| {
                    self.world
                        .anm
                        .create_vm_variant0(loaded, script, ENEMY_EFFECT_VM_LAYER)
                });
                self.setup_effect_position(id);
            }
            0x108 => {
                let file = self.arg_int(vm, db, ins, 0);
                let script = self.arg_int(vm, db, ins, 1);
                let _ = self.create_effect_vm(file, script);
            }
            0x111 => {
                let file = self.arg_int(vm, db, ins, 0);
                let script = self.arg_int(vm, db, ins, 1);
                let rotation = self.arg_float(vm, db, ins, 2);
                let id = self.create_effect_vm(file, script);
                self.setup_effect_position(id);
                if id != 0 {
                    self.world.anm.set_vm_rotation_z(id, rotation);
                    self.world
                        .anm
                        .set_vm_flag_by_id(id, F_UPDATE_ROTATION, true);
                }
            }

            // Motion ---------------------------------------------------------
            0x118 | 0x11a => {
                let offset = opcode == 0x118;
                let x = self.arg_float(vm, db, ins, 0);
                let y = self.arg_float(vm, db, ins, 1);
                let motion = if offset {
                    &mut self.enemy.offset_motion
                } else {
                    &mut self.enemy.base_motion
                };
                if decoded_unset(x) {
                    motion.position.x = x;
                }
                if decoded_unset(y) {
                    motion.position.y = y;
                }
                motion.flags &= !1;
                self.enemy.world_motion.position = self
                    .enemy
                    .base_motion
                    .position
                    .add(self.enemy.offset_motion.position);
            }
            0x128 | 0x129 => {
                let offset = opcode == 0x128;
                let x = self.arg_float(vm, db, ins, 0);
                let y = self.arg_float(vm, db, ins, 1);
                let z = self.arg_float(vm, db, ins, 2);
                let motion = if offset {
                    &mut self.enemy.offset_motion
                } else {
                    &mut self.enemy.base_motion
                };
                motion.position.x += x;
                motion.position.y += y;
                motion.position.z += z;
            }
            0x119 | 0x11b => {
                let offset = opcode == 0x119;
                let x = self.arg_float(vm, db, ins, 2);
                let y = self.arg_float(vm, db, ins, 3);
                let duration = self.arg_int(vm, db, ins, 0);
                let mode = self.arg_int(vm, db, ins, 1);
                let motion = if offset {
                    &mut self.enemy.offset_motion
                } else {
                    &mut self.enemy.base_motion
                };
                let initial = motion.position;
                motion.flags &= !1;
                let goal = Float3::new(
                    if decoded_unset(x) { x } else { motion.position.x },
                    if decoded_unset(y) { y } else { motion.position.y },
                    0.0,
                );
                let interp = if offset {
                    &mut self.enemy.position_interpolation0
                } else {
                    &mut self.enemy.position_interpolation1
                };
                interp.duration = duration;
                interp.initial_tangent = Float3::ZERO;
                interp.final_tangent = Float3::ZERO;
                interp.mode = mode;
                interp.initial = initial;
                interp.final_value = goal;
                reset_interpolation_timer(&mut interp.timer);
            }
            0x11c | 0x11e => {
                let offset = opcode == 0x11c;
                let mut angle = self.arg_float(vm, db, ins, 0);
                let speed = self.arg_float(vm, db, ins, 1);
                if decoded_unset(angle) {
                    if self.enemy.flags & ENEMY_FLAG_MIRRORED != 0 {
                        angle = wrap_angle(
                            fmath::PI * 0.5
                                - wrap_angle(angle - fmath::PI * 0.5),
                        );
                    }
                    let motion = if offset {
                        &mut self.enemy.offset_motion
                    } else {
                        &mut self.enemy.base_motion
                    };
                    motion.angle = wrap_angle(angle);
                }
                let motion = if offset {
                    &mut self.enemy.offset_motion
                } else {
                    &mut self.enemy.base_motion
                };
                if decoded_unset(speed) {
                    motion.speed = speed;
                }
                motion.flags &= !1;
            }
            0x11d | 0x11f => {
                let offset = opcode == 0x11d;
                let angle = self.arg_float(vm, db, ins, 2);
                let speed = self.arg_float(vm, db, ins, 3);
                let duration = self.arg_int(vm, db, ins, 0);
                let mode = self.arg_int(vm, db, ins, 1);
                let motion_snapshot = if offset {
                    self.enemy.offset_motion
                } else {
                    self.enemy.base_motion
                };
                let goal = if mode != 7 {
                    let goal_angle = if decoded_unset(angle) {
                        if self.enemy.flags & ENEMY_FLAG_MIRRORED != 0 {
                            wrap_angle(
                                fmath::PI * 0.5
                                    - wrap_angle(angle - fmath::PI * 0.5),
                            )
                        } else {
                            angle
                        }
                    } else {
                        motion_snapshot.angle
                    };
                    let goal_speed = if decoded_unset(speed) {
                        speed
                    } else {
                        motion_snapshot.speed
                    };
                    Float2::new(goal_angle, goal_speed)
                } else {
                    Float2::new(
                        if decoded_unset(angle) { angle } else { 0.0 },
                        if decoded_unset(speed) { speed } else { 0.0 },
                    )
                };
                let mut initial = Float2::new(motion_snapshot.angle, motion_snapshot.speed);
                let mut goal = goal;
                if (initial.x - goal.x).abs() >= fmath::PI {
                    if initial.x < goal.x {
                        initial.x += fmath::TWO_PI;
                    } else {
                        goal.x += fmath::TWO_PI;
                    }
                }
                let interp = if offset {
                    &mut self.enemy.scalar_interpolation0
                } else {
                    &mut self.enemy.scalar_interpolation1
                };
                interp.mode = mode;
                interp.duration = duration;
                interp.initial = initial;
                interp.final_value = goal;
                interp.initial_tangent = Float2::default();
                interp.final_tangent = Float2::default();
                reset_interpolation_timer(&mut interp.timer);
                if offset {
                    self.enemy.offset_motion.flags &= !1;
                } else {
                    self.enemy.base_motion.flags &= !1;
                }
            }
            0x120 | 0x122 => {
                let offset = opcode == 0x120;
                let angle = self.arg_float(vm, db, ins, 0);
                let speed = self.arg_float(vm, db, ins, 1);
                let radial = self.arg_float(vm, db, ins, 2);
                let angular = self.arg_float(vm, db, ins, 3);
                let motion = if offset {
                    &mut self.enemy.offset_motion
                } else {
                    &mut self.enemy.base_motion
                };
                if motion.flags & 1 == 0 {
                    motion.velocity = motion.position;
                }
                if decoded_unset(angle) {
                    motion.angle = wrap_angle(angle);
                }
                if decoded_unset(speed) {
                    motion.speed = speed;
                }
                if decoded_unset(radial) {
                    motion.radial_speed = radial;
                }
                if decoded_unset(angular) {
                    motion.angular_speed = angular;
                }
                motion.flags |= 1;
            }
            0x121 | 0x123 => {
                let offset = opcode == 0x121;
                let angle = self.arg_float(vm, db, ins, 2);
                let speed = self.arg_float(vm, db, ins, 3);
                let radial = self.arg_float(vm, db, ins, 4);
                let angular = self.arg_float(vm, db, ins, 5);
                let duration = self.arg_int(vm, db, ins, 0);
                let mode = self.arg_int(vm, db, ins, 1);
                let motion_snapshot = if offset {
                    self.enemy.offset_motion
                } else {
                    self.enemy.base_motion
                };
                let direction_initial =
                    Float2::new(motion_snapshot.angle, motion_snapshot.speed);
                let direction_goal = Float2::new(
                    if decoded_unset(angle) { angle } else { motion_snapshot.angle },
                    if decoded_unset(speed) { speed } else { motion_snapshot.speed },
                );
                let orbit_initial = Float2::new(
                    motion_snapshot.radial_speed,
                    motion_snapshot.angular_speed,
                );
                let orbit_goal = Float2::new(
                    if decoded_unset(radial) {
                        radial
                    } else {
                        motion_snapshot.radial_speed
                    },
                    if decoded_unset(angular) {
                        angular
                    } else {
                        motion_snapshot.angular_speed
                    },
                );
                {
                    let direction = if offset {
                        &mut self.enemy.scalar_interpolation0
                    } else {
                        &mut self.enemy.scalar_interpolation1
                    };
                    direction.duration = duration;
                    direction.mode = mode;
                    direction.initial = direction_initial;
                    direction.final_value = direction_goal;
                    direction.initial_tangent = Float2::default();
                    direction.final_tangent = Float2::default();
                    reset_interpolation_timer(&mut direction.timer);
                }
                {
                    let orbit = if offset {
                        &mut self.enemy.scalar_interpolation2
                    } else {
                        &mut self.enemy.scalar_interpolation3
                    };
                    orbit.duration = duration;
                    orbit.mode = mode;
                    orbit.initial = orbit_initial;
                    orbit.final_value = orbit_goal;
                    orbit.initial_tangent = Float2::default();
                    orbit.final_tangent = Float2::default();
                    reset_interpolation_timer(&mut orbit.timer);
                }
                let motion = if offset {
                    &mut self.enemy.offset_motion
                } else {
                    &mut self.enemy.base_motion
                };
                motion.velocity = motion.position;
                motion.flags |= 1;
            }
            0x12a | 0x12b | 0x126 | 0x127 => {
                if matches!(opcode, 0x12a | 0x12b) {
                    let offset = opcode == 0x12a;
                    let x = self.arg_float(vm, db, ins, 0);
                    let y = self.arg_float(vm, db, ins, 1);
                    let motion = if offset {
                        &mut self.enemy.offset_motion
                    } else {
                        &mut self.enemy.base_motion
                    };
                    if decoded_unset(x) {
                        motion.velocity.x = x;
                    }
                    if decoded_unset(y) {
                        motion.velocity.y = y;
                    }
                }
                let boss_pos = self.special_enemy_position(0).unwrap_or(Float3::ZERO);
                if opcode == 0x127 {
                    self.enemy.base_motion.position = boss_pos;
                } else {
                    self.enemy.offset_motion.position = boss_pos;
                }
            }
            0x124 | 0x125 => {
                let offset = opcode == 0x124;
                let mut angle;
                let wx = self.enemy.world_motion.position.x;
                let wy = self.enemy.world_motion.position.y;
                let rng_roll = self.world.anm.rng.next_f32_signed();
                if self.enemy.movement_bounds_center_x
                    - self.enemy.movement_bounds_size_x * 0.25
                    > wx
                {
                    angle = rng_roll * (fmath::PI / 3.0);
                } else if self.enemy.movement_bounds_size_x * 0.25
                    + self.enemy.movement_bounds_center_x
                    < wx
                {
                    angle = wrap_angle((rng_roll * fmath::PI) * 0.333_333_34 + fmath::PI);
                } else if wx < self.world.player.draw_position.x {
                    angle = rng_roll * (fmath::PI / 2.0);
                } else {
                    angle = wrap_angle((rng_roll * fmath::PI) * 0.5 + fmath::PI);
                }
                if self.enemy.movement_bounds_center_y
                    - self.enemy.movement_bounds_size_y * 0.25
                    > wy
                {
                    angle = angle.abs();
                } else if self.enemy.movement_bounds_size_y * 0.25
                    + self.enemy.movement_bounds_center_y
                    < wy
                {
                    angle = -angle.abs();
                }
                let duration = self.arg_int(vm, db, ins, 0);
                let mode = self.arg_int(vm, db, ins, 1);
                let speed = self.arg_float(vm, db, ins, 2);
                let interp = if offset {
                    &mut self.enemy.scalar_interpolation0
                } else {
                    &mut self.enemy.scalar_interpolation1
                };
                interp.mode = mode;
                interp.initial = Float2::new(angle, speed);
                interp.final_value = Float2::new(angle, 0.0);
                interp.initial_tangent = Float2::default();
                interp.final_tangent = Float2::default();
                interp.duration = duration;
                reset_interpolation_timer(&mut interp.timer);
                if offset {
                    self.enemy.offset_motion.flags &= !1;
                } else {
                    self.enemy.base_motion.flags &= !1;
                }
            }
            0x144 => {
                self.enemy.flags |= ENEMY_FLAG_LIMITED;
                self.enemy.movement_bounds_center_x = self.arg_float(vm, db, ins, 0);
                self.enemy.movement_bounds_center_y = self.arg_float(vm, db, ins, 1);
                self.enemy.movement_bounds_size_x = self.arg_float(vm, db, ins, 2);
                self.enemy.movement_bounds_size_y = self.arg_float(vm, db, ins, 3);
            }
            0x145 => self.enemy.flags &= !ENEMY_FLAG_LIMITED,
            0x15a => {
                let range = self.arg_float(vm, db, ins, 0);
                self.enemy.bullet_protection_radius_squared = range * range;
            }

            // Hitboxes, flags, drops, life, boss state ------------------------
            0x140 => {
                self.enemy.damage_hitbox.x = self.arg_float(vm, db, ins, 0);
                self.enemy.damage_hitbox.y = self.arg_float(vm, db, ins, 1);
            }
            0x141 => {
                self.enemy.player_collision_hitbox.x = self.arg_float(vm, db, ins, 0);
                self.enemy.player_collision_hitbox.y = self.arg_float(vm, db, ins, 1);
            }
            0x142 => {
                let bits = self.arg_int(vm, db, ins, 0) as u32;
                self.enemy.flags |= bits;
                if self.enemy.flags & ENEMY_FLAG_INTANGIBLE != 0 {
                    for id in self.enemy.managed_vm_ids {
                        if id != 0 {
                            self.world.anm.clear_vm_flag2(id);
                        }
                    }
                }
            }
            0x143 => {
                let bits = self.arg_int(vm, db, ins, 0) as u32;
                self.enemy.flags &= !bits;
                if self.enemy.flags & ENEMY_FLAG_INTANGIBLE == 0 {
                    for id in self.enemy.managed_vm_ids {
                        if id != 0 {
                            self.world.anm.set_vm_flag2(id);
                        }
                    }
                }
            }
            0x146 => {
                self.enemy.item_drops.counts_by_kind = [0; 11];
                self.enemy.item_drops.unknown_030 = 0;
            }
            0x147 => {
                let mut kind = self.arg_int(vm, db, ins, 0);
                if self.enemy.flags & ENEMY_FLAG_BOSS != 0 {
                    if kind == 1 {
                        kind = 10;
                    } else if kind == 4 {
                        kind = 11;
                    }
                }
                let count = self.arg_int(vm, db, ins, 1);
                if (1..=11).contains(&kind) {
                    self.enemy.item_drops.counts_by_kind[(kind - 1) as usize] = count;
                }
            }
            0x148 => {
                let width = self.arg_float(vm, db, ins, 0);
                let height = self.arg_float(vm, db, ins, 1);
                self.enemy.item_drops.radius_x = width;
                self.enemy.item_drops.radius_y = height;
            }
            0x149 => self.drop_flush(),
            0x14a => {
                let mut kind = self.arg_int(vm, db, ins, 0);
                if self.enemy.flags & ENEMY_FLAG_BOSS != 0 {
                    if kind == 1 {
                        kind = 10;
                    } else if kind == 4 {
                        kind = 11;
                    }
                }
                self.enemy.item_drops.main_item_type = kind;
            }
            0x14b => {
                let life = self.arg_int(vm, db, ins, 0);
                self.enemy.life = life;
                self.enemy.life_gauge_reference = life;
                self.manager.globals.gauge_markers = [(0.0, 0); 4];
                self.enemy.life_to_next_callback = life;
            }
            0x14c => {
                let index = self.arg_int(vm, db, ins, 0);
                if index < 0 {
                    if self.enemy.flags & ENEMY_FLAG_BOSS != 0 {
                        let slot = self.enemy.manager_slot;
                        if slot >= 0 && (slot as usize) < self.manager.special_enemy_slots.len() {
                            if self.manager.special_enemy_slots[slot as usize] == Some(self.enemy.id)
                            {
                                self.manager.special_enemy_slots[slot as usize] = None;
                            }
                        }
                    }
                    self.enemy.flags &= !ENEMY_FLAG_BOSS;
                } else {
                    self.enemy.flags |= ENEMY_FLAG_BOSS;
                    if let Ok(slot) = usize::try_from(index)
                        && slot < self.manager.special_enemy_slots.len()
                    {
                        self.manager.special_enemy_slots[slot] = Some(self.enemy.id);
                    }
                    self.enemy.manager_slot = index;
                }
            }
            0x14d => self.enemy.update_timer.set_current(0),
            0x14e => {
                let slot = self.arg_int(vm, db, ins, 0);
                let life = self.arg_int(vm, db, ins, 1);
                let timer = self.arg_int(vm, db, ins, 2);
                let name = inline_name_at(db, ins, 0x20);
                self.configure_interrupt(slot, life, timer, name);
            }
            0x14f => {
                let value = self.arg_int(vm, db, ins, 0);
                self.enemy.damage_reduction_timer.set_current(value);
            }
            0x150 => {
                let cue = self.arg_int(vm, db, ins, 0);
                let x = self.enemy.world_motion.position.x;
                self.manager.events.push(EnemyEvent::Sound {
                    cue,
                    position_x: x,
                });
            }
            0x151 => {
                let a = self.arg_int(vm, db, ins, 0);
                let b = self.arg_int(vm, db, ins, 1);
                let c = self.arg_int(vm, db, ins, 2);
                self.manager.events.push(EnemyEvent::TransitionEffect {
                    param0: a,
                    param1: b,
                    param2: c,
                });
            }
            0x152 => {
                let dialog = self.arg_int(vm, db, ins, 0);
                self.manager.events.push(EnemyEvent::StartDialog { index: dialog });
                // `EnemyReadDialog` creates GuiView.message synchronously:
                // a following wait opcode (0x153) in the same ECL update must
                // already observe the active dialogue and block.
                self.manager.globals.dialogue_waiting = true;
                self.manager.events.push(EnemyEvent::ClearBullets { to_items: false });
                self.kill_all_enemies();
            }
            0x153 => {
                if self.manager.globals.dialogue_waiting {
                    return -1;
                }
            }
            0x154 => {
                if self.manager.has_boss() {
                    return -1;
                }
            }
            0x155 => {
                let slot = self.arg_int(vm, db, ins, 0);
                let name = inline_name_at(db, ins, 0x18);
                if let Ok(index) = usize::try_from(slot)
                    && index < self.enemy.callback_thresholds.len()
                {
                    self.enemy.callback_thresholds[index].timer_callback_name = name;
                }
            }
            0x156 | 0x15c | 0x165 | 0x166 | 0x167 => {
                let mut id = self.arg_int(vm, db, ins, 0);
                let duration = self.arg_int(vm, db, ins, 1);
                let _arg2 = self.arg_int(vm, db, ins, 2);
                match opcode {
                    0x165 => id += self.difficulty(),
                    0x166 => id += self.difficulty() - 1,
                    0x167 => id += self.difficulty() - 2,
                    _ => {}
                }
                if let Some(name) = decode_spell_name(db, ins) {
                    self.start_spell(id, name, duration);
                }
            }
            0x157 => self.end_spell(),
            0x158 => {
                let chapter = self.arg_int(vm, db, ins, 0);
                self.set_chapter(chapter);
            }
            0x159 => self.kill_all_enemies(),
            0x15b => {
                let marker = self.arg_int(vm, db, ins, 0);
                let amount = self.arg_float(vm, db, ins, 1);
                let color = self.arg_int(vm, db, ins, 2);
                let full = self.enemy.life_gauge_reference;
                if (0..4).contains(&marker) {
                    let value = if full != 0 {
                        amount / full as f32
                    } else {
                        0.0
                    };
                    self.manager.globals.gauge_markers[marker as usize] = (value, color);
                }
            }
            0x15d => {
                let value = if self.rank() >= 0x200 {
                    self.arg_float(vm, db, ins, 2)
                } else {
                    self.arg_float(vm, db, ins, 0)
                };
                self.write_float_arg(vm, db, ins, 0, value);
            }
            0x15e => {
                let value = if self.rank() >= 600 {
                    self.arg_float(vm, db, ins, 4)
                } else if self.rank() >= 200 {
                    self.arg_float(vm, db, ins, 3)
                } else if self.rank() >= -200 {
                    self.arg_float(vm, db, ins, 2)
                } else if self.rank() >= -400 {
                    self.arg_float(vm, db, ins, 1)
                } else {
                    self.arg_float(vm, db, ins, 0)
                };
                self.write_float_arg(vm, db, ins, 0, value);
            }
            0x15f => {
                let low = self.arg_float(vm, db, ins, 1);
                let high = self.arg_float(vm, db, ins, 2);
                let value = (self.rank() as f32 + 1024.0) * (high - low) / 2048.0 + low;
                self.write_float_arg(vm, db, ins, 0, value);
            }
            0x160 => {
                let value = if self.rank() >= 0x200 {
                    self.arg_int(vm, db, ins, 2)
                } else {
                    self.arg_int(vm, db, ins, 0)
                };
                self.write_int_arg(vm, db, ins, 0, value);
            }
            0x161 => {
                let value = if self.rank() >= 600 {
                    self.arg_int(vm, db, ins, 4)
                } else if self.rank() >= 200 {
                    self.arg_int(vm, db, ins, 3)
                } else if self.rank() >= -200 {
                    self.arg_int(vm, db, ins, 2)
                } else if self.rank() >= -400 {
                    self.arg_int(vm, db, ins, 1)
                } else {
                    self.arg_int(vm, db, ins, 0)
                };
                self.write_int_arg(vm, db, ins, 0, value);
            }
            0x162 => {
                let low = self.arg_int(vm, db, ins, 1);
                let high = self.arg_int(vm, db, ins, 2);
                let value = high
                    .wrapping_sub(low)
                    .wrapping_mul(self.rank().wrapping_add(1024))
                    / 2048
                    + low;
                self.write_int_arg(vm, db, ins, 0, value);
            }
            0x163 => {
                let value = match self.difficulty() {
                    0 => self.arg_int(vm, db, ins, 1),
                    1 => self.arg_int(vm, db, ins, 2),
                    2 => self.arg_int(vm, db, ins, 3),
                    3 | 4 => self.arg_int(vm, db, ins, 4),
                    _ => self.arg_int(vm, db, ins, 0),
                };
                self.write_int_arg(vm, db, ins, 0, value);
            }
            0x164 => {
                let value = match self.difficulty() {
                    0 => self.arg_float(vm, db, ins, 1),
                    1 => self.arg_float(vm, db, ins, 2),
                    2 => self.arg_float(vm, db, ins, 3),
                    3 | 4 => self.arg_float(vm, db, ins, 4),
                    _ => self.arg_float(vm, db, ins, 0),
                };
                self.write_float_arg(vm, db, ins, 0, value);
            }
            0x168 => {
                let value = self.arg_int(vm, db, ins, 0);
                self.manager.globals.boss_gauge_segment_count = value;
            }
            0x169 => {
                let value = self.arg_int(vm, db, ins, 0);
                self.enemy.player_collision_timer.set_current(value);
            }
            0x16a => self.manager.globals.flags_378c |= 8,
            0x16b => {
                self.manager.globals.flags_378c |= 0x10;
            }
            0x16c => {
                let value = self.arg_int(vm, db, ins, 0) as u32 & 1;
                self.enemy.flags = (self.enemy.flags & !(1 << 19)) | (value << 19);
            }
            0x16d => {}
            0x16e => {
                let value = self.arg_int(vm, db, ins, 0) as u32;
                self.enemy.flags ^= ((value << 20) ^ self.enemy.flags) & 0x100000;
                self.enemy.animation_script_primary = self.arg_int(vm, db, ins, 1);
                self.enemy.flags &= !0x200000;
                self.enemy.animation_script_alternate = self.enemy.animation_base_script;
            }
            0x16f => {
                let speed = self.arg_float(vm, db, ins, 0);
                set_anm_game_speed(speed);
            }
            0x170 => {
                let wait = match self.difficulty() {
                    0 => self.arg_int(vm, db, ins, 0),
                    1 => self.arg_int(vm, db, ins, 1),
                    2 => self.arg_int(vm, db, ins, 2),
                    _ => self.arg_int(vm, db, ins, 3),
                };
                vm.current_time -= wait as f32;
            }

            // Shooters -----------------------------------------------------
            0x190 => {
                let index = self.arg_int(vm, db, ins, 0);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index] = EnemyBulletPattern::default();
                    let p = &mut self.enemy.bullet_patterns[index];
                    p.angle_a = 0.0;
                    p.count_a = 1;
                    p.count_b = 1;
                    p.speed_a = 2.0;
                    p.spawn_sound = 7;
                    p.transform_sound = 0x18;
                    p.transform_flags = 0x203;
                    self.enemy.bullet_pattern_offsets[index] = Float3::ZERO;
                }
            }
            0x19b => {
                let dst = self.arg_int(vm, db, ins, 0);
                let src = self.arg_int(vm, db, ins, 1);
                if let (Ok(dst), Ok(src)) = (usize::try_from(dst), usize::try_from(src))
                    && dst < self.enemy.bullet_patterns.len()
                    && src < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[dst] =
                        self.enemy.bullet_patterns[src].clone();
                }
            }
            0x191 => {
                let index = self.arg_int(vm, db, ins, 0);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    let position = self.enemy.world_motion.position.add(
                        self.enemy.bullet_pattern_offsets[index],
                    );
                    self.enemy.bullet_patterns[index].position = position;
                    let protection = self.enemy.bullet_protection_radius_squared;
                    if protection != 0.0 {
                        let dx = position.x - self.world.player.draw_position.x;
                        let dy = position.y - self.world.player.draw_position.y;
                        if protection > dx * dx + dy * dy {
                            return 0;
                        }
                    }
                    let pattern = self.enemy.bullet_patterns[index].clone();
                    self.manager.events.push(EnemyEvent::FireBulletPattern { pattern, position });
                }
            }
            0x192 => {
                let index = self.arg_int(vm, db, ins, 0);
                let kind = self.arg_int(vm, db, ins, 1);
                let color = self.arg_int(vm, db, ins, 2);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].sprite_id = kind as u16;
                    self.enemy.bullet_patterns[index].sprite_variant = color as u16;
                }
            }
            0x193 => {
                let index = self.arg_int(vm, db, ins, 0);
                let x = self.arg_float(vm, db, ins, 1);
                let y = self.arg_float(vm, db, ins, 2);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_pattern_offsets.len()
                {
                    self.enemy.bullet_pattern_offsets[index].x = x;
                    self.enemy.bullet_pattern_offsets[index].y = y;
                }
            }
            0x194 => {
                let index = self.arg_int(vm, db, ins, 0);
                let a = self.arg_float(vm, db, ins, 1);
                let b = self.arg_float(vm, db, ins, 2);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].angle_a = a;
                    self.enemy.bullet_patterns[index].angle_b = b;
                }
            }
            0x195 => {
                let index = self.arg_int(vm, db, ins, 0);
                let a = self.arg_float(vm, db, ins, 1);
                let b = self.arg_float(vm, db, ins, 2);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].speed_a = a;
                    self.enemy.bullet_patterns[index].speed_b = b;
                }
            }
            0x196 => {
                let index = self.arg_int(vm, db, ins, 0);
                let a = self.arg_int(vm, db, ins, 1);
                let b = self.arg_int(vm, db, ins, 2);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].count_a = a as u16;
                    self.enemy.bullet_patterns[index].count_b = b as u16;
                }
            }
            0x197 => {
                let index = self.arg_int(vm, db, ins, 0);
                let aim = self.arg_int(vm, db, ins, 1);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].aim_mode = aim as u16;
                }
            }
            0x198 => {
                let index = self.arg_int(vm, db, ins, 0);
                let sound = self.arg_int(vm, db, ins, 1);
                let sound2 = self.arg_int(vm, db, ins, 2);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].spawn_sound = sound;
                    self.enemy.bullet_patterns[index].transform_sound = sound2;
                }
            }
            0x199 => {
                let index = self.arg_int(vm, db, ins, 0);
                let entry = self.arg_int(vm, db, ins, 1);
                let allow = self.arg_int(vm, db, ins, 2);
                let kind = self.arg_int(vm, db, ins, 3);
                let int0 = self.arg_int(vm, db, ins, 4);
                let int1 = self.arg_int(vm, db, ins, 5);
                let float0 = self.arg_float(vm, db, ins, 6);
                let float1 = self.arg_float(vm, db, ins, 7);
                if let (Ok(index), Ok(entry)) =
                    (usize::try_from(index), usize::try_from(entry))
                    && index < self.enemy.bullet_patterns.len()
                    && entry < self.enemy.bullet_patterns[index].transforms.len()
                {
                    self.enemy.bullet_patterns[index].transforms[entry] = BulletTransform::new(
                        float0, float1, int0, int1, kind, allow,
                    );
                }
            }
            0x1b3 => {
                let index = self.arg_int(vm, db, ins, 0);
                let values = [
                    self.arg_float(vm, db, ins, 1),
                    self.arg_float(vm, db, ins, 2),
                    self.arg_float(vm, db, ins, 3),
                    self.arg_float(vm, db, ins, 4),
                    self.arg_float(vm, db, ins, 5),
                    self.arg_float(vm, db, ins, 6),
                    self.arg_float(vm, db, ins, 7),
                    self.arg_float(vm, db, ins, 8),
                ];
                let pick = match self.difficulty() {
                    0..=2 => self.difficulty() as usize,
                    _ => 3,
                };
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].speed_a = values[pick];
                    self.enemy.bullet_patterns[index].speed_b = values[4 + pick];
                }
            }
            0x1b4 => {
                let index = self.arg_int(vm, db, ins, 0);
                let values = [
                    self.arg_int(vm, db, ins, 1),
                    self.arg_int(vm, db, ins, 2),
                    self.arg_int(vm, db, ins, 3),
                    self.arg_int(vm, db, ins, 4),
                    self.arg_int(vm, db, ins, 5),
                    self.arg_int(vm, db, ins, 6),
                    self.arg_int(vm, db, ins, 7),
                    self.arg_int(vm, db, ins, 8),
                ];
                let pick = match self.difficulty() {
                    0..=2 => self.difficulty() as usize,
                    _ => 3,
                };
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].count_a = values[pick] as u16;
                    self.enemy.bullet_patterns[index].count_b = values[4 + pick] as u16;
                }
            }
            0x1a6 => {
                let index = self.arg_int(vm, db, ins, 0);
                let (a, b) = if self.rank() >= 0x200 {
                    (
                        self.arg_float(vm, db, ins, 5),
                        self.arg_float(vm, db, ins, 6),
                    )
                } else if self.rank() >= -0x200 {
                    (
                        self.arg_float(vm, db, ins, 3),
                        self.arg_float(vm, db, ins, 4),
                    )
                } else {
                    (
                        self.arg_float(vm, db, ins, 1),
                        self.arg_float(vm, db, ins, 2),
                    )
                };
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].speed_a = a;
                    self.enemy.bullet_patterns[index].speed_b = b;
                }
            }
            0x1a7 => {
                let index = self.arg_int(vm, db, ins, 0);
                let (lo, hi) = if self.rank() >= 600 {
                    (9, 10)
                } else if self.rank() >= 200 {
                    (7, 8)
                } else if self.rank() >= -200 {
                    (5, 6)
                } else if self.rank() >= -600 {
                    (3, 4)
                } else {
                    (1, 2)
                };
                let a = self.arg_float(vm, db, ins, lo);
                let b = self.arg_float(vm, db, ins, hi);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].speed_a = a;
                    self.enemy.bullet_patterns[index].speed_b = b;
                }
            }
            0x1a8 => {
                let index = self.arg_int(vm, db, ins, 0);
                let low_a = self.arg_float(vm, db, ins, 1);
                let low_b = self.arg_float(vm, db, ins, 2);
                let high_a = self.arg_float(vm, db, ins, 3);
                let high_b = self.arg_float(vm, db, ins, 4);
                let factor = (self.rank() as f32 + 1024.0) / 2048.0;
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].speed_a =
                        factor * (high_a - low_a) + low_a;
                    self.enemy.bullet_patterns[index].speed_b =
                        factor * (high_b - low_b) + low_b;
                }
            }
            0x1a9 => {
                let index = self.arg_int(vm, db, ins, 0);
                let (a, b) = if self.rank() >= 0x200 {
                    (
                        self.arg_int(vm, db, ins, 5),
                        self.arg_int(vm, db, ins, 6),
                    )
                } else if self.rank() >= -0x200 {
                    (
                        self.arg_int(vm, db, ins, 3),
                        self.arg_int(vm, db, ins, 4),
                    )
                } else {
                    (
                        self.arg_int(vm, db, ins, 1),
                        self.arg_int(vm, db, ins, 2),
                    )
                };
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].count_a = a as u16;
                    self.enemy.bullet_patterns[index].count_b = b as u16;
                }
            }
            0x1aa => {
                let index = self.arg_int(vm, db, ins, 0);
                let (lo, hi) = if self.rank() >= 600 {
                    (9, 10)
                } else if self.rank() >= 200 {
                    (7, 8)
                } else if self.rank() >= -200 {
                    (5, 6)
                } else if self.rank() >= -600 {
                    (3, 4)
                } else {
                    (1, 2)
                };
                let a = self.arg_int(vm, db, ins, lo);
                let b = self.arg_int(vm, db, ins, hi);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].count_a = a as u16;
                    self.enemy.bullet_patterns[index].count_b = b as u16;
                }
            }
            0x1ab => {
                let index = self.arg_int(vm, db, ins, 0);
                let low_a = self.arg_int(vm, db, ins, 1);
                let low_b = self.arg_int(vm, db, ins, 2);
                let high_a = self.arg_int(vm, db, ins, 3);
                let high_b = self.arg_int(vm, db, ins, 4);
                let factor = self.rank().wrapping_add(1024);
                if let Ok(index) = usize::try_from(index)
                    && index < self.enemy.bullet_patterns.len()
                {
                    self.enemy.bullet_patterns[index].count_a =
                        (high_a.wrapping_sub(low_a).wrapping_mul(factor) / 2048
                            + low_a) as u16;
                    self.enemy.bullet_patterns[index].count_b =
                        (high_b.wrapping_sub(low_b).wrapping_mul(factor) / 2048
                            + low_b) as u16;
                }
            }
            0x19a => {
                self.manager
                    .events
                    .push(EnemyEvent::ClearBullets { to_items: true });
            }
            0x1a4 | 0x1a5 => {
                let radius = self.arg_float(vm, db, ins, 0);
                self.manager.events.push(EnemyEvent::ClearRadius {
                    position: self.enemy.world_motion.position,
                    radius,
                    to_items: opcode == 0x1a4,
                });
            }

            // Lasers -------------------------------------------------------
            0x19c | 0x1af | 0x1ac | 0x1b1 => {
                let flagged = matches!(opcode, 0x19c | 0x1af);
                let with_ex = matches!(opcode, 0x1af | 0x1b1);
                let position = self.enemy.world_motion.position.add(
                    self.enemy.bullet_pattern_offsets[0],
                );
                let kind = self.arg_int(vm, db, ins, 0);
                let color = self.arg_int(vm, db, ins, 1);
                let f0c = self.arg_float(vm, db, ins, 2);
                let f20 = self.arg_float(vm, db, ins, 3);
                let f14 = self.arg_float(vm, db, ins, 4);
                let f10 = self.arg_float(vm, db, ins, 5);
                let f18 = self.arg_float(vm, db, ins, 6);
                let f1c = self.arg_float(vm, db, ins, 7);
                let transforms = if with_ex {
                    self.enemy.bullet_patterns[0].transforms
                } else {
                    [BulletTransform::default(); 18]
                };
                if let Some(id) = self.manager.allocate_laser_id() {
                    self.manager.events.push(EnemyEvent::LaserLine {
                        id,
                        position,
                        kind,
                        color,
                        f0c,
                        f20,
                        f14,
                        f10,
                        f18,
                        f1c,
                        flags: u32::from(flagged),
                        transforms,
                    });
                }
            }
            0x19d | 0x1b0 | 0x1ad | 0x1b2 => {
                let flagged = matches!(opcode, 0x19d | 0x1b0);
                let with_ex = matches!(opcode, 0x1b0 | 0x1b2);
                let position = self.enemy.world_motion.position.add(
                    self.enemy.bullet_pattern_offsets[0],
                );
                let bullet_type = self.arg_int(vm, db, ins, 1);
                let color = self.arg_int(vm, db, ins, 2);
                let f18 = self.arg_float(vm, db, ins, 3);
                let f24 = self.arg_float(vm, db, ins, 4);
                let f20 = self.arg_float(vm, db, ins, 5);
                let f30 = self.arg_int(vm, db, ins, 6);
                let f34 = self.arg_int(vm, db, ins, 7);
                let f38 = self.arg_int(vm, db, ins, 8);
                let f3c = self.arg_int(vm, db, ins, 9);
                let f28 = self.arg_float(vm, db, ins, 10);
                let flags = if flagged {
                    self.arg_int(vm, db, ins, 11) as u32 | 2
                } else {
                    self.arg_int(vm, db, ins, 11) as u32 & !2
                };
                let transforms = if with_ex {
                    self.enemy.bullet_patterns[0].transforms
                } else {
                    [BulletTransform::default(); 18]
                };
                let id = self.manager.allocate_laser_id().unwrap_or(0);
                self.write_int_arg(vm, db, ins, 0, id as i32);
                if id != 0 {
                    self.manager.events.push(EnemyEvent::LaserBeam {
                        id,
                        position,
                        bullet_type,
                        color,
                        f18,
                        f24,
                        f20,
                        f30,
                        f34,
                        f38,
                        f3c,
                        f28,
                        flags,
                        transforms,
                    });
                }
            }
            0x19e => {
                let id = self.arg_int(vm, db, ins, 0);
                let x = self.arg_float(vm, db, ins, 1);
                let y = self.arg_float(vm, db, ins, 2);
                self.manager.events.push(EnemyEvent::LaserSetPosition { id, x, y });
            }
            0x19f => {
                let id = self.arg_int(vm, db, ins, 0);
                let x = self.arg_float(vm, db, ins, 1);
                let y = self.arg_float(vm, db, ins, 2);
                self.manager.events.push(EnemyEvent::LaserSetVector { id, x, y });
            }
            0x1a0..=0x1a3 => {
                let id = self.arg_int(vm, db, ins, 0);
                let value = self.arg_float(vm, db, ins, 1);
                self.manager.events.push(EnemyEvent::LaserSetScalar {
                    id,
                    field: (opcode - 0x19e) as u8,
                    value,
                });
            }
            0x1ae => {
                let player_x = self.world.player.draw_position.x;
                let origin_x = self.arg_float(vm, db, ins, 1);
                let player_y = self.world.player.draw_position.y;
                let origin_y = self.arg_float(vm, db, ins, 2);
                let angle = fmath::atan2_f(player_y - origin_y, player_x - origin_x);
                self.write_float_arg(vm, db, ins, 0, angle);
            }
            _ => {}
        }
        0
    }
}

/// Standalone spawn helper so recursive ECL CREATE opcodes can construct and
/// immediately run a new enemy while the parent's host borrows the manager.
fn spawn_enemy(
    manager: &mut EnemyManager,
    world: &mut EnemyWorld<'_>,
    name: &[u8],
    request: EnemySpawnRequest,
) -> Option<u64> {
    let id = manager.next_enemy_id;
    manager.next_enemy_id = manager.next_enemy_id.wrapping_add(1).max(1);
    let difficulty_mask = match world.score.difficulty {
        0..=3 => 1u8 << (world.score.difficulty as u8),
        _ => 0xff,
    };
    let mut enemy = Enemy::new(id, name, &manager.db, &request);
    enemy.ecl_difficulty_mask = difficulty_mask;
    enemy.primary_vm.difficulty_mask = difficulty_mask;
    let _ = enemy_runtime_update(&mut enemy, manager, world);
    enemy.death_sound_id = (manager.spawn_counter & 1) + 2;
    enemy.death_effect_script = 0x167;
    if enemy.primary_anm_resource_index == 1 {
        enemy.death_effect_script = match enemy.primary_anm_script_index {
            0 | 20 | 49 => 0x167,
            5 | 25 | 50 => 0x164,
            15 | 35 | 52 => 0x16d,
            10 | 30 | 51 => 0x16a,
            _ => 0x167,
        };
    }
    enemy.death_effect_resource_index = 0;
    if enemy.flags & ENEMY_FLAG_BOSS != 0 {
        match enemy.item_drops.main_item_type {
            1 => enemy.item_drops.main_item_type = 10,
            4 => enemy.item_drops.main_item_type = 11,
            _ => {}
        }
    }
    manager.enemies.push(enemy);
    manager.active_enemy_count = manager.active_enemy_count.wrapping_add(1);
    manager.spawn_counter = manager.spawn_counter.wrapping_add(1);
    Some(id)
}

/// Builds the SCPT database for an enemy package (`EnemyEclResourceView::
/// LoadPackage`): the main stage ECL file followed by each included ECLI
/// script file. Animation path names are returned in package order so the
/// owner can preload them into ANM slots 9.. and publish resource IDs 1.. .
pub fn load_ecl_database(
    main: EclFile,
    mut read_named: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<(EclDatabase, Vec<String>), String> {
    let package = main.package.clone();
    let mut db = EclDatabase::new();
    db.add_file(main).map_err(|e| e.to_string())?;
    let animations = package
        .animations
        .iter()
        .filter_map(|raw| {
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            String::from_utf8(raw[..end].to_vec()).ok()
        })
        .collect::<Vec<_>>();
    for name_bytes in &package.ecl_files {
        let end = name_bytes
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(name_bytes.len());
        let Ok(name) = String::from_utf8(name_bytes[..end].to_vec()) else {
            continue;
        };
        let Some(raw) = read_named(&name) else {
            continue;
        };
        let file = EclFile::parse(raw).map_err(|e| e.to_string())?;
        db.add_file(file).map_err(|e| e.to_string())?;
    }
    Ok((db, animations))
}

/// Re-exported callback/script helper for tooling and tests.
pub fn decode_spell_name_for_test(db: &EclDatabase, ins: Instruction) -> Option<Vec<u8>> {
    decode_spell_name(db, ins)
}

pub fn enemy_difficulty_mask_for_difficulty(difficulty: i32) -> u8 {
    match difficulty {
        0..=3 => 1u8 << (difficulty as u8),
        _ => 0xff,
    }
}

// Keep direct imports meaningful for the public data helpers/tests.
#[allow(dead_code)]
fn _layout_assertions() {
    let _ = Float2::new(0.0, 0.0);
    let _ = F_DRAW_ENABLED;
    let _ = PLAYER_VM_LAYER;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::ecl::HEADER_SIZE;
    use crate::formats::sht::PlayerOptionData;

    fn emit(code: &mut Vec<u8>, time: i32, opcode: i16, operands: &[u32], flags: u16) {
        let size = 0x10 + operands.len() * 4;
        let off = code.len();
        code.resize(off + size, 0);
        code[off..off + 4].copy_from_slice(&time.to_le_bytes());
        code[off + 4..off + 6].copy_from_slice(&opcode.to_le_bytes());
        code[off + 6..off + 8].copy_from_slice(&(size as u16).to_le_bytes());
        code[off + 8..off + 10].copy_from_slice(&flags.to_le_bytes());
        code[off + 0x0a] = 0xff;
        code[off + 0x0b] = operands.len() as u8;
        for (i, &op) in operands.iter().enumerate() {
            code[off + 0x10 + i * 4..off + 0x14 + i * 4].copy_from_slice(&op.to_le_bytes());
        }
    }

    fn emit_raw(code: &mut Vec<u8>, time: i32, opcode: i16, payload: &[u8], flags: u16) {
        assert_eq!(payload.len() % 4, 0);
        let size = 0x10 + payload.len();
        let off = code.len();
        code.resize(off + size, 0);
        code[off..off + 4].copy_from_slice(&time.to_le_bytes());
        code[off + 4..off + 6].copy_from_slice(&opcode.to_le_bytes());
        code[off + 6..off + 8].copy_from_slice(&(size as u16).to_le_bytes());
        code[off + 8..off + 10].copy_from_slice(&flags.to_le_bytes());
        code[off + 0x0a] = 0xff;
        code[off + 0x0b] = (payload.len() / 4) as u8;
        code[off + 0x10..off + size].copy_from_slice(payload);
    }

    fn scpt(subroutines: &[(&str, Vec<u8>)]) -> EclDatabase {
        let header_size = HEADER_SIZE;
        let table_end = header_size + subroutines.len() * 4;
        let names_len: usize = subroutines.iter().map(|(n, _)| n.len() + 1).sum();
        let bodies_start = table_end + names_len;
        let mut offsets = Vec::new();
        let mut cursor = bodies_start;
        for (_, body) in subroutines {
            offsets.push(cursor as u32);
            cursor += 0x10 + body.len();
        }
        let mut raw = vec![0u8; cursor];
        raw[0..4].copy_from_slice(&crate::formats::ecl::MAGIC.to_le_bytes());
        raw[4..6].copy_from_slice(&crate::formats::ecl::VERSION.to_le_bytes());
        raw[0x10..0x12].copy_from_slice(&(subroutines.len() as u16).to_le_bytes());
        let mut pos = header_size;
        for &off in &offsets {
            raw[pos..pos + 4].copy_from_slice(&off.to_le_bytes());
            pos += 4;
        }
        for (name, _) in subroutines {
            raw[pos..pos + name.len()].copy_from_slice(name.as_bytes());
            pos += name.len();
            raw[pos] = 0;
            pos += 1;
        }
        for ((_, body), &off) in subroutines.iter().zip(offsets.iter()) {
            let body_start = off as usize + 0x10;
            raw[body_start..body_start + body.len()].copy_from_slice(body);
        }
        let file = EclFile::parse(raw).expect("unexpected unwrap");
        let mut db = EclDatabase::new();
        db.add_file(file).expect("unexpected unwrap");
        db
    }

    fn test_world<'a>(
        anm: &'a mut AnmManager,
        player: &'a mut Player,
        score: &'a mut GameScoreState,
    ) -> EnemyWorld<'a> {
        EnemyWorld {
            anm,
            player,
            score,
            camera: None,
            bomb: None,
        }
    }

    fn test_player() -> Player {
        let data = PlayerOptionData::parse(vec![0u8; 0x120]).expect("unexpected unwrap");
        Player::new(data, 0, 0, 0)
    }

    #[test]
    fn motion_advance_linear_polar_and_snap() {
        let mut linear = EnemyMotion {
            position: Float3::new(0.129, -0.005, 0.0),
            velocity: Float3::new(1.0, -1.0, 0.0),
            ..EnemyMotion::default()
        };
        linear.advance();
        assert!((linear.position.x - 1.12).abs() < 1e-4);
        assert!((linear.position.y - (-1.01)).abs() < 1e-4);

        let mut polar = EnemyMotion {
            position: Float3::new(0.0, 0.0, 0.0),
            velocity: Float3::new(10.0, 20.0, 0.0),
            angle: fmath::PI * 0.5,
            radial_speed: 5.0,
            flags: 1,
            ..EnemyMotion::default()
        };
        polar.advance();
        assert!((polar.position.x - 10.0).abs() < 1e-4);
        assert!((polar.position.y - 25.0).abs() < 1e-4);
    }

    #[test]
    fn spawn_runs_initial_ecl_and_creates_child() {
        let mut main_code = Vec::new();
        emit(&mut main_code, 0, 0x2a, &[50], 0); // PUSH_INT 50
        emit(&mut main_code, 0, 0x2b, &[(-9985i32) as u32], 1); // STORE_INT host int0
        emit(&mut main_code, 0, 0x14b, &[(-9985i32) as u32], 1); // SET_LIFE int0
        emit(&mut main_code, 0, 0x14c, &[0], 0); // SET_BOSS 0
        let mut payload = Vec::new();
        let name = b"child\0\0\0";
        payload.extend_from_slice(&(name.len() as u32).to_le_bytes());
        payload.extend_from_slice(name);
        payload.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        payload.extend_from_slice(&2.0f32.to_bits().to_le_bytes());
        payload.extend_from_slice(&7i32.to_le_bytes());
        payload.extend_from_slice(&1000i32.to_le_bytes());
        payload.extend_from_slice(&0i32.to_le_bytes());
        emit_raw(&mut main_code, 0, 0x101, &payload, 0);
        emit(&mut main_code, 999_999, 0x00, &[], 0);

        let mut child_code = Vec::new();
        emit(&mut child_code, 999_999, 0x00, &[], 0);
        let db = scpt(&[("main", main_code), ("child", child_code)]);

        let mut manager = EnemyManager::new(db, vec![None]);
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut score = GameScoreState::default();
        let mut world = test_world(&mut anm, &mut player, &mut score);
        let mut request = EnemySpawnRequest::default();
        request.ecl_variables.integers[0] = 42;
        let parent_id = manager.spawn(&mut world, b"main", request).expect("unexpected unwrap");
        assert_eq!(manager.enemies.len(), 2);
        let parent = manager.enemies.iter().find(|e| e.id == parent_id).expect("unexpected unwrap");
        assert_eq!(parent.life, 50);
        assert!(parent.flags & ENEMY_FLAG_BOSS != 0);
        assert_eq!(manager.special_enemy_slots[0], Some(parent_id));
        let child = manager.enemies.iter().find(|e| e.id != parent_id).expect("unexpected unwrap");
        assert_eq!(child.life, 7);
        assert_eq!(child.score_reward, 1000);
        // CREATE copies the parent's current variables after main wrote INT0.
        assert_eq!(child.ecl_variables.integers[0], 50);
        assert!((child.world_motion.position.x - 1.0).abs() < 1e-4);
        assert!((child.world_motion.position.y - 2.0).abs() < 1e-4);
        assert!(manager.enemies.iter().all(|e| e.flags & 0x400 != 0));
    }

    #[test]
    fn start_dialog_sets_wait_gate_synchronously_for_following_wait_opcode() {
        let mut main_code = Vec::new();
        emit(&mut main_code, 0, 0x28, &[0], 0); // ENTER_FRAME 0
        emit(&mut main_code, 0, 0x152, &[0], 0); // START_DIALOG 0
        emit(&mut main_code, 0, 0x153, &[], 0); // WAIT_DIALOG
        emit(&mut main_code, 0, 0x152, &[1], 0); // START_DIALOG 1
        emit(&mut main_code, 0, 0x00, &[], 0);
        let db = scpt(&[("main", main_code)]);
        let mut manager = EnemyManager::new(db, vec![None]);
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut score = GameScoreState::default();
        let mut world = test_world(&mut anm, &mut player, &mut score);
        let _ = manager
            .spawn(&mut world, b"main", EnemySpawnRequest::default())
            .expect("unexpected unwrap");
        assert!(manager.globals.dialogue_waiting);
        let dialogs: Vec<i32> = manager
            .events
            .iter()
            .filter_map(|event| match event {
                EnemyEvent::StartDialog { index } => Some(*index),
                _ => None,
            })
            .collect();
        assert_eq!(dialogs, vec![0]);
        // Clear the spawn-time update guard, then release the dialogue and
        // verify the following StartDialog opcode executes.
        manager.update(&mut world);
        manager.globals.dialogue_waiting = false;
        manager.update(&mut world);
        let dialogs: Vec<i32> = manager
            .events
            .iter()
            .filter_map(|event| match event {
                EnemyEvent::StartDialog { index } => Some(*index),
                _ => None,
            })
            .collect();
        assert_eq!(dialogs, vec![0, 1]);
    }

    #[test]
    fn drop_scatter_consumes_two_rng_draws_per_item_and_preserves_radii() {
        let mut drops = EnemyItemDropState {
            main_item_type: 0,
            counts_by_kind: [0; 11],
            unknown_030: 7,
            radius_x: 24.0,
            radius_y: 12.0,
        };
        drops.counts_by_kind[0] = 1;
        drops.counts_by_kind[2] = 2;
        let mut rng = Rng::seeded(0x1234);
        let mut events = Vec::new();
        drop_item_counts_core(Float3::new(3.0, 4.0, 0.0), &mut drops, &mut rng, &mut events);
        assert_eq!(events.len(), 3);
        // initial signed angle draw (2 u16) + two u32 draws per item.
        assert_eq!(rng.generation_count, 2 + 3 * 2 * 2);
        let kinds: Vec<i32> = events
            .iter()
            .map(|e| match e {
                EnemyEvent::ItemSpawn { kind, .. } => *kind,
                _ => unreachable!("unexpected event"),
            })
            .collect();
        assert_eq!(kinds, vec![1, 3, 3]);
        assert_eq!(drops.counts_by_kind, [0; 11]);
        assert_eq!(drops.unknown_030, 0);
        assert_eq!(drops.radius_x, 24.0);
        assert_eq!(drops.radius_y, 12.0);
    }

    #[test]
    fn callback_threshold_and_timer_fire_once() {
        let mut enemy = Enemy::default();
        enemy.life = 150;
        enemy.callback_thresholds[0].life_threshold = 100;
        enemy.callback_thresholds[0].timer_threshold = 60;
        enemy.callback_thresholds[0].life_callback_name = Some(b"life".to_vec());
        enemy.callback_thresholds[0].timer_callback_name = Some(b"timer".to_vec());
        let mut manager = EnemyManager::new(EclDatabase::new(), vec![None]);
        enemy.life = 90;
        let cb = resolve_runtime_callback(&mut enemy, &mut manager);
        assert_eq!(cb.as_deref(), Some(b"life".as_slice()));
        assert_eq!(enemy.life, 100);
        assert_eq!(enemy.callback_thresholds[0].life_threshold, -1);

        enemy.life = 200;
        enemy.callback_thresholds[1].life_threshold = 100;
        enemy.callback_thresholds[1].timer_threshold = 60;
        enemy.callback_thresholds[1].timer_callback_name = Some(b"timeout".to_vec());
        enemy.update_timer.set_current(30);
        assert!(resolve_runtime_callback(&mut enemy, &mut manager).is_none());
        assert_eq!(manager.globals.spell_seconds, 1);
        enemy.update_timer.set_current(60);
        let cb = resolve_runtime_callback(&mut enemy, &mut manager);
        assert_eq!(cb.as_deref(), Some(b"timeout".as_slice()));
        assert_eq!(enemy.life, 100);
        assert!(enemy.flags & 0x10000 != 0);
    }
    #[test]
    fn enemy_update_applies_player_shot_damage_and_death_rewards() {
        let mut code = Vec::new();
        emit(&mut code, 999_999, 0x00, &[], 0);
        let db = scpt(&[("main", code)]);
        let mut manager = EnemyManager::new(db, vec![None]);
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut score = GameScoreState::default();
        score.faith = 5000;
        let mut world = test_world(&mut anm, &mut player, &mut score);
        let mut request = EnemySpawnRequest {
            position: Float3::new(0.0, 30.0, 0.0),
            life: 10,
            score_reward: 1000,
            item_drop_type: 1,
            ..EnemySpawnRequest::default()
        };
        request.set_flag_0800 = 0;
        let id = manager.spawn(&mut world, b"main", request).expect("unexpected unwrap");
        assert_eq!(manager.enemies.len(), 1);
        // Prepare one active player shot overlapping the enemy's hitbox.
        world.player.shots[0].state = crate::core::player::PLAYER_SHOT_ACTIVE;
        world.player.shots[0].descriptor.damage = 15;
        world.player.shots[0].descriptor.hitbox_extent_x = 18.0;
        world.player.shots[0].descriptor.hitbox_extent_y = 48.0;
        world.player.shots[0].motion.position = Float3::new(0.0, 30.0, 0.0);
        world.player.update_timer1.set_current(1);
        world.player.update_timer1.previous = 0;
        // First manager pass clears the spawn-time update guard.
        manager.update(&mut world);
        assert!(manager.enemies.iter().any(|e| e.id == id));
        // The spawn-time damage-reduction timer blocks the first live hit.
        world.player.update_timer1.set_current(2);
        world.player.update_timer1.previous = 1;
        manager.update(&mut world);
        assert!(manager.enemies.iter().any(|e| e.id == id));
        assert_eq!(
            world.player.shots[0].state,
            crate::core::player::PLAYER_SHOT_HIT_TRANSITION
        );
        // The blocked hit still consumed that shot; fire a fresh one.
        world.player.shots[0].state = crate::core::player::PLAYER_SHOT_ACTIVE;
        world.player.shots[0].motion.position = Float3::new(0.0, 30.0, 0.0);
        world.player.shots[0].motion.speed_or_angle_step = 8.0;
        world.player.shots[0].collision_vm_transition_pending = 0;
        world.player.update_timer1.set_current(3);
        world.player.update_timer1.previous = 2;
        manager.update(&mut world);
        assert!(manager.enemies.is_empty());
        assert_eq!(world.score.score, 102);
        assert!(manager
            .events
            .iter()
            .any(|e| matches!(e, EnemyEvent::ItemSpawn { kind: 1, .. })));
        assert!(manager.events.iter().any(|e| matches!(e, EnemyEvent::Sound { .. })));
        assert!(world.score.timer.current > 0);
    }

    #[test]
    fn ecl_world_anchor_offsets_publishes_point_and_sets_flag() {
        let mut anchor = EclWorldAnchor::default();
        assert_eq!(anchor.flags, 0);
        let point = anchor.publish(Float3::new(12.5, -3.25, 77.0));
        assert_eq!(point, Float3::new(236.5, 12.75, 77.0));
        assert_eq!(anchor.position, point);
        assert_eq!(anchor.flags, EclWorldAnchor::ENABLED);
        // Subsequent publishes keep the already-set flag and replace x/y/z.
        let point = anchor.publish(Float3::new(-224.0, -16.0, 5.0));
        assert_eq!(point, Float3::new(0.0, 0.0, 5.0));
        assert_eq!(anchor.flags, EclWorldAnchor::ENABLED);
    }

}
