//! TH10 ANM virtual machine and render manager (`AnmManager.cpp`).
//!
//! The deterministic core keeps loaded ANM resources, a pool of `AnmVm`
//! records, the intrusive manager/layer lists (as indices), the 20 draw-layer
//! buckets, the full script executor and the 2D draw paths. Rendering is
//! emitted to [`crate::out::drawlist::Recorder`].

use std::sync::Arc;

use crate::core::fmath;
use crate::core::rng::Rng;
use crate::core::stage::{StageCamera, StageFog};
use crate::core::timer::{Timer, anm_game_speed, set_anm_game_speed};
use crate::core::types::{Color, Float2, Float3, Int3, Matrix};
use crate::formats::anm::{
    AnmFile, Chunk, Instruction, OP_ALPHA1, OP_ALPHA1_TIME, OP_ALPHA1_TIME_LINEAR, OP_ALPHA2,
    OP_ALPHA2_TIME, OP_ALLOC_VERTICES, OP_ALTERNATE_RNG, OP_ANGULAR_VELOCITY, OP_BLEND_MODE,
    OP_COLOR1, OP_COLOR1_TIME, OP_COLOR2, OP_COLOR2_TIME, OP_COMMIT_POSITION, OP_CREATE_CHILD_88,
    OP_CREATE_CHILD_90, OP_CREATE_CHILD_91, OP_CREATE_CHILD_92, OP_DELETE, OP_END, OP_FLAG13,
    OP_FLAG27, OP_FLAG28, OP_FLIP_X, OP_FLIP_Y, OP_F_ACOS, OP_F_ADD, OP_F_ATAN, OP_F_COS, OP_F_DIV,
    OP_F_JUMP_EQ, OP_F_JUMP_GE, OP_F_JUMP_GT, OP_F_JUMP_LE, OP_F_JUMP_LT, OP_F_JUMP_NE, OP_F_MOD,
    OP_F_MUL, OP_F_SET, OP_F_SET_ADD, OP_F_SET_DIV, OP_F_SET_MOD, OP_F_SET_MUL, OP_F_SET_RANDOM,
    OP_F_SET_SUB, OP_F_SIN, OP_F_SUB, OP_F_TAN, OP_I_ADD, OP_I_DIV, OP_I_JUMP_EQ, OP_I_JUMP_GE,
    OP_I_JUMP_GT, OP_I_JUMP_LE, OP_I_JUMP_LT, OP_I_JUMP_NE, OP_I_MOD, OP_I_MUL, OP_I_SET,
    OP_I_SET_ADD, OP_I_SET_DIV, OP_I_SET_MOD, OP_I_SET_MUL, OP_I_SET_RANDOM, OP_I_SET_SUB,
    OP_I_SUB, OP_INTERRUPT_LABEL, OP_JUMP, OP_JUMP_DEC, OP_NOP, OP_NORMALIZE_ANGLE, OP_POINT_TEXTURE_FILTER,
    OP_POSITION, OP_POSITION_TIME, OP_RENDER_LAYER, OP_RENDER_MODE, OP_RENDER_STATE, OP_RETURN,
    OP_ROTATION, OP_ROTATION_TIME, OP_SCALE, OP_SCALE_GROWTH, OP_SCALE_TIME, OP_SPRITE, OP_STATIC,
    OP_STOP, OP_STOP_HIDE, OP_UNIT_SPEED, OP_U_SCROLL, OP_VISIBLE, OP_V_SCROLL, OP_WAIT,
    OP_Z_WRITE_DISABLE, OP_USE_SECONDARY_COLOR, INTERP_ADD, INTERP_ACCELERATE, INTERP_HERMITE,
};
use crate::out::drawlist::{Blend, Recorder, TexId, Vertex};
use crate::core::types::FloatRect;

/// `DrawColoredRectangle` (0x43BDA0): untextured screen-space rectangle with
/// one diffuse colour and inverse-source-alpha destination blending.
pub fn draw_colored_rectangle(rec: &mut Recorder, rect: FloatRect, color: u32) {
    let bgra = Color::from_argb(color).to_bgra_bytes();
    rec.draw_rect(
        crate::out::drawlist::Rect::new(
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        ),
        bgra,
        Blend::Alpha,
    );
}

/// `AnmFloatRectView::DrawGradient` (0x43BFA0): four independent per-corner
/// diffuse colours in top-left, top-right, bottom-left, bottom-right order.
pub fn draw_gradient_rectangle(rec: &mut Recorder, rect: FloatRect, colors: [u32; 4]) {
    rec.draw_rect_gradient(
        crate::out::drawlist::Rect::new(
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        ),
        colors.map(|color| Color::from_argb(color).to_bgra_bytes()),
        Blend::Alpha,
    );
}

pub type LoadedId = usize;

// Flags (AnmVmView::flags35C).
pub const F_VISIBLE: u32 = 1 << 0;
pub const F_DRAW_ENABLED: u32 = 1 << 1;
pub const F_UPDATE_ROTATION: u32 = 1 << 2;
pub const F_UPDATE_SCALE: u32 = 1 << 3;
pub const F_BLEND_SHIFT: u32 = 4;
pub const F_USE_ALTERNATE_POSITION: u32 = 1 << 8;
pub const F_FLIP_X: u32 = 1 << 9;
pub const F_FLIP_Y: u32 = 1 << 10;
pub const F_ZWRITE_DISABLED: u32 = 1 << 11;
pub const F_STOPPED: u32 = 1 << 12;
pub const F_FLAG13: u32 = 1 << 13;
pub const F_USE_STATIC_MATRIX: u32 = 1 << 14;
pub const F_USE_SECONDARY_COLOR: u32 = 1 << 15;
pub const F_SCRIPT_DISABLED: u32 = 1 << 17;
pub const F_RENDER_STATE_A_SHIFT: u32 = 18;
pub const F_RENDER_STATE_B_SHIFT: u32 = 20;
pub const F_RENDER_MODE_SHIFT: u32 = 22;
pub const F_FLAG27: u32 = 1 << 27;
pub const F_FLAG28: u32 = 1 << 28;
pub const F_USE_UNIT_SPEED: u32 = 1 << 29;
pub const F_USE_ALTERNATE_RNG: u32 = 1 << 30;
pub const F_USE_POINT_TEXTURE_FILTER: u32 = 1 << 31;
pub const F_DELETION_PENDING: u32 = 1 << 26; // 0x04000000

pub const ANM_VAR_I0: i32 = 10000;
pub const ANM_VAR_I1: i32 = 10001;
pub const ANM_VAR_I2: i32 = 10002;
pub const ANM_VAR_I3: i32 = 10003;
pub const ANM_VAR_F0: i32 = 10004;
pub const ANM_VAR_F1: i32 = 10005;
pub const ANM_VAR_F2: i32 = 10006;
pub const ANM_VAR_F3: i32 = 10007;
pub const ANM_VAR_IC0: i32 = 10008;
pub const ANM_VAR_IC1: i32 = 10009;
pub const ANM_VAR_RANDOM_ANGLE: i32 = 10010;
pub const ANM_VAR_RANDOM: i32 = 10011;
pub const ANM_VAR_RANDOM_SIGNED: i32 = 10012;
pub const ANM_VAR_POSITION_X: i32 = 10013;
pub const ANM_VAR_POSITION_Y: i32 = 10014;
pub const ANM_VAR_POSITION_Z: i32 = 10015;
pub const ANM_VAR_GLOBAL_1_X: i32 = 10016;
pub const ANM_VAR_GLOBAL_1_Y: i32 = 10017;
pub const ANM_VAR_GLOBAL_1_Z: i32 = 10018;
pub const ANM_VAR_GLOBAL_2_X: i32 = 10019;
pub const ANM_VAR_GLOBAL_2_Y: i32 = 10020;
pub const ANM_VAR_GLOBAL_2_Z: i32 = 10021;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Float3Interpolation {
    pub initial: Float3,
    pub final_value: Float3,
    pub initial_tangent: Float3,
    pub final_tangent: Float3,
    pub timer: Timer,
    pub duration: i32,
    pub mode: i32,
}

impl Float3Interpolation {
    pub fn reset_timer(&mut self) {
        self.timer.set_current(0);
    }

    pub fn evaluate(&mut self) -> Float3 {
        if self.duration > 0 {
            self.timer.tick();
            if self.timer.current >= self.duration {
                self.timer.set_current(self.duration);
                self.duration = 0;
                if self.mode != INTERP_ADD {
                    return self.final_value;
                }
                return self.initial;
            }
        }
        if self.mode == INTERP_ADD {
            let v = self.initial;
            self.initial = v.add(self.final_value);
            return self.initial;
        }
        if self.mode == INTERP_ACCELERATE {
            let v = self.initial;
            self.initial = v.add(self.final_tangent);
            self.final_tangent = self.final_tangent.add(self.final_value);
            return self.initial;
        }
        if self.mode == INTERP_HERMITE {
            let value = self.timer.subframe / self.duration as f32;
            let twice = value + value;
            let minus_one = value - 1.0;
            let initial_weight = (1.0 + twice) * minus_one * minus_one;
            let final_weight = (3.0 - twice) * value * value;
            let initial_tangent_weight = (1.0 - value) * (1.0 - value) * value;
            let final_tangent_weight = minus_one * value * value;
            return self.initial.scale(initial_weight)
                .add(self.final_value.scale(final_weight))
                .add(self.initial_tangent.scale(initial_tangent_weight))
                .add(self.final_tangent.scale(final_tangent_weight));
        }
        let value = fmath::calculate_anm_interpolation(
            self.mode,
            self.timer.subframe,
            self.duration as f32,
        );
        self.final_value.sub(self.initial).scale(value).add(self.initial)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColorInterpolation {
    pub initial: Int3,
    pub final_value: Int3,
    pub initial_tangent: Int3,
    pub final_tangent: Int3,
    pub timer: Timer,
    pub duration: i32,
    pub mode: i32,
}

impl ColorInterpolation {
    pub fn evaluate(&mut self) -> Int3 {
        if self.duration > 0 {
            self.timer.tick();
            if self.timer.current >= self.duration {
                self.timer.set_current(self.duration);
                self.duration = 0;
                if self.mode != INTERP_ADD {
                    return self.final_value;
                }
                return self.initial;
            }
        }
        if self.mode == INTERP_ADD {
            let v = self.initial;
            self.initial = v.add(self.final_value);
            return self.initial;
        }
        if self.mode == INTERP_ACCELERATE {
            let v = self.initial;
            self.initial = v.add(self.final_tangent);
            self.final_tangent = self.final_tangent.add(self.final_value);
            return self.initial;
        }
        if self.mode == INTERP_HERMITE {
            let value = self.timer.subframe / self.duration as f32;
            let twice = value + value;
            let initial_weight = (1.0 + twice) * (value - 1.0) * (value - 1.0);
            let final_weight = (3.0 - twice) * value * value;
            let initial_tangent_weight = (1.0 - value) * (1.0 - value) * value;
            let final_tangent_weight = (value - 1.0) * value * value;
            let a = self.initial.scale(initial_weight);
            let b = self.final_value.scale(final_weight);
            let c = self.initial_tangent.scale(initial_tangent_weight);
            let d = self.final_tangent.scale(final_tangent_weight);
            return a.add(b).add(c).add(d);
        }
        let value = fmath::calculate_anm_interpolation(
            self.mode,
            self.timer.subframe,
            self.duration as f32,
        );
        self.final_value.sub(self.initial).scale(value).add(self.initial)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AlphaInterpolation {
    pub initial: i32,
    pub final_value: i32,
    pub initial_tangent: i32,
    pub final_tangent: i32,
    pub timer: Timer,
    pub duration: i32,
    pub mode: i32,
}

impl AlphaInterpolation {
    pub fn evaluate(&mut self) -> i32 {
        if self.duration > 0 {
            self.timer.tick();
            if self.timer.current >= self.duration {
                self.timer.set_current(self.duration);
                self.duration = 0;
                return if self.mode == INTERP_ADD {
                    self.initial
                } else {
                    self.final_value
                };
            }
        }
        if self.mode == INTERP_ADD {
            self.initial += self.final_value;
            return self.initial;
        }
        if self.mode == INTERP_ACCELERATE {
            self.initial += self.initial_tangent;
            self.final_tangent += self.final_value;
            return self.initial;
        }
        if self.mode == INTERP_HERMITE {
            let value = self.timer.subframe / self.duration as f32;
            let twice = value + value;
            let minus_one = value - 1.0;
            let initial_weight = (1.0 + twice) * minus_one * minus_one;
            let final_weight = (3.0 - twice) * value * value;
            let initial_tangent_weight = (1.0 - value) * (1.0 - value) * value;
            let final_tangent_weight = minus_one * value * value;
            let mut result = final_weight * self.final_value as f32;
            result += final_tangent_weight * self.final_tangent as f32;
            result += initial_tangent_weight * self.initial_tangent as f32;
            result += initial_weight * self.initial as f32;
            return result as i32;
        }
        let initial = self.initial;
        let value = fmath::calculate_anm_interpolation(
            self.mode,
            self.timer.subframe,
            self.duration as f32,
        );
        ((self.final_value - initial) as f32 * value + initial as f32) as i32
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Float2Interpolation {
    pub initial: Float2,
    pub final_value: Float2,
    pub initial_tangent: Float2,
    pub final_tangent: Float2,
    pub timer: Timer,
    pub duration: i32,
    pub mode: i32,
}

impl Float2Interpolation {
    pub fn evaluate(&mut self) -> Float2 {
        if self.duration > 0 {
            self.timer.tick();
            if self.timer.current >= self.duration {
                self.timer.set_current(self.duration);
                self.duration = 0;
                if self.mode != INTERP_ADD {
                    return self.final_value;
                }
                return self.initial;
            }
        }
        if self.mode == INTERP_ADD {
            let v = self.initial;
            self.initial = v + self.final_value;
            return self.initial;
        }
        if self.mode == INTERP_ACCELERATE {
            let v = self.initial;
            self.initial = v + self.initial_tangent;
            self.final_tangent = self.final_tangent + self.final_value;
            return self.initial;
        }
        if self.mode == INTERP_HERMITE {
            let value = self.timer.subframe / self.duration as f32;
            let twice = value + value;
            let minus_one = value - 1.0;
            let initial_weight = (1.0 + twice) * minus_one * minus_one;
            let final_weight = (3.0 - twice) * value * value;
            let initial_tangent_weight = (1.0 - value) * (1.0 - value) * value;
            let final_tangent_weight = minus_one * value * value;
            return self.initial * initial_weight
                + self.final_value * final_weight
                + self.initial_tangent * initial_tangent_weight
                + self.final_tangent * final_tangent_weight;
        }
        let value = fmath::calculate_anm_interpolation(
            self.mode,
            self.timer.subframe,
            self.duration as f32,
        );
        (self.final_value - self.initial) * value + self.initial
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlatSprite {
    pub texture: TexId,
    pub source_x: f32,
    pub source_y: f32,
    pub source_right: f32,
    pub source_bottom: f32,
    pub texture_width: f32,
    pub texture_height: f32,
    pub u_start: f32,
    pub v_start: f32,
    pub u_end: f32,
    pub v_end: f32,
    pub width: f32,
    pub height: f32,
    pub horizontal_scale: f32,
    pub vertical_scale: f32,
}

#[derive(Clone, Debug)]
pub struct AnmLoaded {
    pub file_index: i32,
    pub path: String,
    pub chunks: Vec<Chunk>,
    pub sprites: Vec<FlatSprite>,
    pub scripts: Vec<Arc<Vec<u8>>>,
    pub textures: Vec<TexId>,
}

impl AnmLoaded {
    pub fn sprite(&self, index: usize) -> Option<&FlatSprite> {
        self.sprites.get(index)
    }

    pub fn script(&self, index: usize) -> Option<Arc<Vec<u8>>> {
        self.scripts.get(index).cloned()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TrailVertex {
    pub position: Float3,
    pub uv: [f32; 2],
    pub color: Color,
}

/// `AnmPhotoBlendView` (0x491E78): aliases the active published stage
/// camera's `StageFogView` (`g_AnmPhotoBlend` overlaps `g_StagePublishedCamera`
/// at offset 0xfc). Render modes 6 and 7 fade RGB toward the fog colour and
/// use the packed colour as their far-plane colour.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AnmPhotoBlend {
    pub near_distance: f32,
    pub far_distance: f32,
    pub blue: f32,
    pub green: f32,
    pub red: f32,
    pub unknown14: f32,
    pub far_color: Color,
}

impl AnmPhotoBlend {
    pub fn from_stage_fog(fog: &StageFog) -> Self {
        Self {
            near_distance: fog.start,
            far_distance: fog.end,
            blue: fog.blue,
            green: fog.green,
            red: fog.red,
            unknown14: fog.alpha,
            far_color: Color::from_argb(fog.packed_color),
        }
    }
}

/// One of the renderer's 32 surface slots (`surfaces[]` /
/// `secondarySurfaces[]`) as an RGBA8 pixel buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnmSurface {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl AnmSurface {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgba: vec![0; width as usize * height as usize * 4],
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_surface_rect(
    dst: &mut [u8],
    dst_width: u32,
    dst_height: u32,
    dst_x: i32,
    dst_y: i32,
    dst_rect_width: i32,
    dst_rect_height: i32,
    src: &[u8],
    src_width: u32,
    src_height: u32,
    src_x: i32,
    src_y: i32,
    src_rect_width: i32,
    src_rect_height: i32,
) {
    if dst_rect_width <= 0
        || dst_rect_height <= 0
        || src_rect_width <= 0
        || src_rect_height <= 0
        || dst_width == 0
        || dst_height == 0
        || src_width == 0
        || src_height == 0
    {
        return;
    }
    for dy in 0..dst_rect_height {
        let sy = src_y
            + ((i64::from(dy) * i64::from(src_rect_height)) / i64::from(dst_rect_height)) as i32;
        let ty = dst_y + dy;
        if sy < 0 || sy >= src_height as i32 || ty < 0 || ty >= dst_height as i32 {
            continue;
        }
        for dx in 0..dst_rect_width {
            let sx = src_x
                + ((i64::from(dx) * i64::from(src_rect_width)) / i64::from(dst_rect_width)) as i32;
            let tx = dst_x + dx;
            if sx < 0 || sx >= src_width as i32 || tx < 0 || tx >= dst_width as i32 {
                continue;
            }
            let s = (sy as usize * src_width as usize + sx as usize) * 4;
            let d = (ty as usize * dst_width as usize + tx as usize) * 4;
            if s + 4 <= src.len() && d + 4 <= dst.len() {
                dst[d..d + 4].copy_from_slice(&src[s..s + 4]);
            }
        }
    }
}

/// `PulsingRadialTrailDataView` (0x4b0 bytes in the original): 33 fan
/// vertices (centre + 31 rim vertices + duplicated closing vertex),
/// per-rim radii/radial velocities and the UV scroll rate.
#[derive(Clone, Debug, PartialEq)]
pub struct PulsingRadialTrailData {
    pub vertices: [TrailVertex; 33],
    pub radii: [f32; 33],
    pub radial_velocities: [f32; 33],
    pub uv_velocity: [f32; 2],
}

impl Default for PulsingRadialTrailData {
    fn default() -> Self {
        Self {
            vertices: std::array::from_fn(|_| TrailVertex::default()),
            radii: [0.0; 33],
            radial_velocities: [0.0; 33],
            uv_velocity: [0.0; 2],
        }
    }
}

/// `g_ArctanTable` radial trail step: float32(2*pi/31), originally
/// `0.2026834041f` in the reconstructed C++.
const PULSING_TRAIL_ANGLE_STEP: f32 = 0.2026834;

fn trail_scroll_trail_axis(
    trail: &mut PulsingRadialTrailData,
    index: usize,
    axis: usize,
    scroll: f32,
) {
    trail.vertices[index].uv[axis] += scroll;
    if trail.vertices[index].uv[axis] < 0.0 {
        for vertex in &mut trail.vertices {
            vertex.uv[axis] += 1.0;
        }
    }
}

/// Mode 6 casts the fade-target float to `int` before subtracting, matching
/// `(color.blue - static_cast<int>(g_AnmPhotoBlend.blue)) * distance`.
fn fade_channel_integer_target(channel: u8, target: f32, distance: f32) -> u8 {
    let target = fmath::ftol(target);
    let delta = i32::from(channel) - target;
    channel.wrapping_sub(fmath::ftol(delta as f32 * distance) as u8)
}

/// Mode 7 keeps the fade-target as float and converts only the scaled delta.
fn fade_channel_float_target(channel: u8, target: f32, distance: f32) -> u8 {
    channel.wrapping_sub(fmath::ftol((f32::from(channel) - target) * distance) as u8)
}

/// D3D9 `D3DFOG_LINEAR` vertex fog factor for an eye-space depth: 1 near,
/// 0 far, clamped to [0, 1].
fn linear_fog_factor(depth: f32, start: f32, end: f32) -> f32 {
    if end == start {
        return if depth >= end { 0.0 } else { 1.0 };
    }
    ((end - depth) / (end - start)).clamp(0.0, 1.0)
}

#[derive(Clone, Debug)]
pub struct AnmVm {
    pub id: u32,
    pub render_layer: u32,
    pub rotation: Float3,
    pub angular_velocity: Float3,
    pub scale_x: f32,
    pub scale_y: f32,
    pub scale_growth: Float2,
    pub sprite_width: f32,
    pub sprite_height: f32,
    pub uv_scroll_x: f32,
    pub uv_scroll_y: f32,
    pub script_timer: Timer,
    pub position_interpolation: Float3Interpolation,
    pub primary_color_interpolation: ColorInterpolation,
    pub primary_alpha_interpolation: AlphaInterpolation,
    pub rotation_interpolation: Float3Interpolation,
    pub scale_interpolation: Float2Interpolation,
    pub secondary_color_interpolation: ColorInterpolation,
    pub secondary_alpha_interpolation: AlphaInterpolation,
    pub uv_scroll_velocity_x: f32,
    pub uv_scroll_velocity_y: f32,
    pub matrix_23c: Matrix,
    pub matrix_27c: Matrix,
    pub texture_matrix_2bc: Matrix,
    pub primary_color: Color,
    pub secondary_color: Color,
    pub pending_interrupt: i16,
    pub unknown_306: i16,
    pub anm_file: Option<LoadedId>,
    pub int_var: [i32; 4],
    pub float_var: [f32; 4],
    pub counter_var: [i32; 2],
    pub position: Float3,
    pub position_offset: Float3,
    pub alternate_position: Float3,
    pub flags: u32,
    pub text_flags: u32,
    pub interrupt_return_timer: Timer,
    pub interrupt_return_instruction: Option<usize>,
    pub time_of_last_sprite_set: i32,
    pub active_sprite_index: i16,
    pub anm_file_index: i16,
    pub base_sprite_index: i16,
    pub script_index: i16,
    pub beginning_of_script: usize,
    pub current_instruction: Option<usize>,
    pub loaded_sprite: Option<FlatSprite>,
    pub glyph_width: u8,
    pub glyph_height: u8,
    pub drawn_text: Option<String>,
    pub drawn_text_color: u32,
    pub drawn_text_align: u8,
    pub script_data: Arc<Vec<u8>>,
    pub generated_vertex_count: i32,
    pub generated_vertices: Vec<Vertex>,
    pub trail: Option<PulsingRadialTrailData>,
    pub position_callback: Option<VmCallback>,
    pub draw_callback: Option<VmCallback>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VmCallback {
    PulsingRadialTrailUpdate,
    PulsingRadialTrailDraw,
}

impl Default for AnmVm {
    fn default() -> Self {
        Self {
            id: 0,
            render_layer: 0,
            rotation: Float3::ZERO,
            angular_velocity: Float3::ZERO,
            scale_x: 1.0,
            scale_y: 1.0,
            scale_growth: Float2::default(),
            sprite_width: 0.0,
            sprite_height: 0.0,
            uv_scroll_x: 0.0,
            uv_scroll_y: 0.0,
            script_timer: Timer::new(),
            position_interpolation: Float3Interpolation::default(),
            primary_color_interpolation: ColorInterpolation::default(),
            primary_alpha_interpolation: AlphaInterpolation::default(),
            rotation_interpolation: Float3Interpolation::default(),
            scale_interpolation: Float2Interpolation::default(),
            secondary_color_interpolation: ColorInterpolation::default(),
            secondary_alpha_interpolation: AlphaInterpolation::default(),
            uv_scroll_velocity_x: 0.0,
            uv_scroll_velocity_y: 0.0,
            matrix_23c: Matrix::identity(),
            matrix_27c: Matrix::identity(),
            texture_matrix_2bc: Matrix::identity(),
            primary_color: Color::WHITE,
            secondary_color: Color::default(),
            pending_interrupt: 0,
            unknown_306: 0,
            anm_file: None,
            int_var: [0; 4],
            float_var: [0.0; 4],
            counter_var: [0; 2],
            position: Float3::ZERO,
            position_offset: Float3::ZERO,
            alternate_position: Float3::ZERO,
            flags: 7,
            text_flags: 0,
            interrupt_return_timer: Timer::new(),
            interrupt_return_instruction: None,
            time_of_last_sprite_set: 0,
            active_sprite_index: -1,
            anm_file_index: 0,
            base_sprite_index: 0,
            script_index: 0,
            beginning_of_script: 0,
            current_instruction: None,
            loaded_sprite: None,
            glyph_width: 0x10,
            glyph_height: 0x10,
            drawn_text: None,
            drawn_text_color: 0xffff_ffff,
            drawn_text_align: 0,
            script_data: Arc::new(Vec::new()),
            generated_vertex_count: 0,
            generated_vertices: Vec::new(),
            trail: None,
            position_callback: None,
            draw_callback: None,
        }
    }
}

impl AnmVm {
    /// `AnmVmView::Initialize` (`AnmVmInitialize.inl`): preserves position
    /// offset and render layer.
    pub fn initialize(&mut self) {
        let saved_offset = self.position_offset;
        let saved_layer = self.render_layer;
        *self = Self::default();
        self.render_layer = saved_layer;
        self.position_offset = saved_offset;
        self.primary_color = Color::WHITE;
        self.scale_x = 1.0;
        self.scale_y = 1.0;
        self.matrix_23c = Matrix::identity();
        self.flags = 7;
        self.script_timer.initialize();
        self.active_sprite_index = -1;
    }

    /// `AnmVmView::InitializePulsingRadialTrail` (0x4452F0): allocate the
    /// 33-vertex pulsing radial fan, draw the initial random parameters from
    /// the gameplay RNG and install its update/draw callbacks.
    pub fn initialize_pulsing_radial_trail(&mut self, rng: &mut Rng) {
        self.generated_vertex_count = 0;
        self.generated_vertices.clear();
        self.position_callback = Some(VmCallback::PulsingRadialTrailUpdate);
        self.draw_callback = Some(VmCallback::PulsingRadialTrailDraw);

        let mut trail = PulsingRadialTrailData::default();
        // Both components are drawn even though TH10 later uses uvVelocity.x
        // for U and V alike; keep the RNG sequence identical to retail.
        trail.uv_velocity[0] = rng.next_f32_signed() * (1.0 / 120.0);
        trail.uv_velocity[1] = rng.next_f32_signed() * (1.0 / 120.0);

        let origin = self.position + self.position_offset;
        let mut angle = -fmath::PI;
        trail.vertices[0].position = origin;
        trail.vertices[0].uv = [0.5, 0.5];
        trail.vertices[0].color = self.primary_color;
        let mut rim = self.primary_color;
        rim.a = 0;

        let mut radial_velocity = rng.next_f32_signed() * (1.0 / 15.0);
        for i in 1..32usize {
            if angle >= fmath::PI {
                angle -= fmath::TWO_PI;
            }
            let (sin, cos) = (fmath::sin_f(angle), fmath::cos_f(angle));
            trail.vertices[i].uv = [cos * 0.5 + 0.5, sin * 0.5 + 0.5];
            trail.radii[i] = rng.next_f32_signed() * 8.0 + 80.0;
            trail.radial_velocities[i] = radial_velocity;
            radial_velocity += rng.next_f32_signed() * (1.0 / 30.0);
            radial_velocity = radial_velocity.clamp(-(1.0 / 15.0), 1.0 / 15.0);
            let radius = trail.radii[i];
            trail.vertices[i].position =
                Float3::new(cos * radius, sin * radius, 0.0) + origin;
            trail.vertices[i].color = rim;
            angle += PULSING_TRAIL_ANGLE_STEP;
        }
        self.trail = Some(trail);
    }

    /// `UpdatePulsingRadialTrail` (0x445620): scroll the fan UVs with the X
    /// velocity on both axes, grow rim radii, rebuild the ring around the
    /// owner and close the fan by duplicating rim vertex 1 into slot 32.
    pub fn update_pulsing_radial_trail(&mut self) {
        let origin = self.position + self.position_offset;
        let primary = self.primary_color;
        let Some(trail) = self.trail.as_mut() else {
            return;
        };
        let scroll = trail.uv_velocity[0];

        trail.vertices[0].position = origin;
        trail_scroll_trail_axis(trail, 0, 0, scroll);
        trail_scroll_trail_axis(trail, 0, 1, scroll);
        trail.vertices[0].color = primary;

        let mut rim = primary;
        rim.a = 0;
        let mut angle = -fmath::PI;
        for i in 1..32usize {
            trail_scroll_trail_axis(trail, i, 0, scroll);
            trail_scroll_trail_axis(trail, i, 1, scroll);
            trail.radii[i] += trail.radial_velocities[i];
            let radius = trail.radii[i];
            let (sin, cos) = (fmath::sin_f(angle), fmath::cos_f(angle));
            let vertex = &mut trail.vertices[i];
            vertex.color = rim;
            vertex.position.x = cos * radius + origin.x;
            vertex.position.y = sin * radius + origin.y;
            // Faithful original quirk: rim Z accumulates the owner origin Z
            // every frame instead of being reset to it.
            vertex.position.z += origin.z;
            angle += PULSING_TRAIL_ANGLE_STEP;
        }
        trail.vertices[32] = trail.vertices[1];
    }

    pub fn has_flag(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    pub fn set_flag(&mut self, flag: u32, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    pub fn blend_mode(&self) -> u32 {
        (self.flags >> F_BLEND_SHIFT) & 3
    }

    pub fn render_state_a(&self) -> u32 {
        (self.flags >> F_RENDER_STATE_A_SHIFT) & 3
    }

    pub fn render_state_b(&self) -> u32 {
        (self.flags >> F_RENDER_STATE_B_SHIFT) & 3
    }

    pub fn render_mode(&self) -> u32 {
        (self.flags >> F_RENDER_MODE_SHIFT) & 0xf
    }

    pub fn set_render_mode(&mut self, mode: u32) {
        self.flags = (self.flags & !(0xf << F_RENDER_MODE_SHIFT)) | ((mode & 0xf) << F_RENDER_MODE_SHIFT);
    }

    pub fn visible(&self) -> bool {
        self.flags & F_VISIBLE != 0
    }

    pub fn draw_enabled(&self) -> bool {
        self.flags & F_DRAW_ENABLED != 0
    }

    pub fn use_alternate_position(&self) -> bool {
        self.flags & F_USE_ALTERNATE_POSITION != 0
    }

    pub fn use_secondary_color(&self) -> bool {
        self.flags & F_USE_SECONDARY_COLOR != 0
    }

    pub fn use_point_filter(&self) -> bool {
        self.flags & F_USE_POINT_TEXTURE_FILTER != 0
    }

    pub fn use_unit_speed(&self) -> bool {
        self.flags & F_USE_UNIT_SPEED != 0
    }

    pub fn use_alternate_rng(&self) -> bool {
        self.flags & F_USE_ALTERNATE_RNG != 0
    }

    pub fn flag13(&self) -> bool {
        self.flags & F_FLAG13 != 0
    }
}

#[derive(Clone, Debug)]
pub struct VmSlot {
    pub used: bool,
    pub vm: AnmVm,
    pub layer_next: Option<usize>,
    pub layer_prev: Option<usize>,
}

impl Default for VmSlot {
    fn default() -> Self {
        Self {
            used: false,
            vm: AnmVm::default(),
            layer_next: None,
            layer_prev: None,
        }
    }
}

pub struct AnmManager {
    pub loadeds: Vec<AnmLoaded>,
    pub loaded_slots: Vec<Option<LoadedId>>,
    pub vms: Vec<VmSlot>,
    pub primary_order: Vec<usize>,
    pub secondary_order: Vec<usize>,
    pub draw_layers: Vec<Vec<usize>>,
    pub next_vm_id: u32,
    pub next_pool_index: usize,
    pub rng: Rng,
    pub alternate_rng: Rng,
    pub background_camera_position: Float3,
    /// `g_AnmPhotoBlend`: the published camera's fog state used by render
    /// modes 6 and 7.
    pub photo_blend: AnmPhotoBlend,
    pub position_491da0: Float3,
    pub position_offset_delta: Float3,
    pub screen_shake_x: f32,
    pub screen_shake_y: f32,
    pub viewport: FloatRect,
    pub mix_color: Option<Color>,
    pub active_camera: Option<StageCamera>,
    /// Supervisor fog render-state cache (`MainSupervisorView::SetFogEnabled`).
    pub fog_enabled: bool,
    /// `AnmRenderManagerView::currentCameraMode`; `StageDrawInstances` sets 1.
    pub current_camera_mode: i32,
    pub scripts_started_this_frame: u32,
    pub vms_processed_this_frame: u32,
    pub capture_anm_index: i32,
    pub capture_surface_index: i32,
    pub capture_destination_x: i32,
    pub capture_destination_y: i32,
    pub capture_destination_width: i32,
    pub capture_destination_height: i32,
    pub capture_source_x: i32,
    pub capture_source_y: i32,
    pub capture_source_width: i32,
    pub capture_source_height: i32,
    pub capture_request_state: i32,
    pub transition_viewport_unknown_2c: i32,
    pub transition_viewport_unknown_30: i32,
    pub transition_viewport_width: i32,
    pub transition_viewport_height: i32,
    pub transition_viewport_unknown_3c: i32,
    pub transition_viewport_unknown_40: i32,
    pub transition_viewport_width2: i32,
    pub transition_viewport_height2: i32,
    /// `AnmRenderManagerView::surfaces[32]`: primary render-target surfaces.
    pub surfaces: Vec<Option<AnmSurface>>,
    /// `secondarySurfaces[32]`: offscreen backups restored after device loss.
    pub secondary_surfaces: Vec<Option<AnmSurface>>,
    /// `surfaceData[32]`: raw staged image bytes awaiting `LoadSurface`.
    pub surface_data: Vec<Option<Vec<u8>>>,
    /// `surfaceInfo[32]`: surface dimensions published by load/capture.
    pub surface_info: Vec<(u32, u32)>,
}

impl Default for AnmManager {
    fn default() -> Self {
        Self::new()
    }
}

impl AnmManager {
    pub fn new() -> Self {
        Self {
            loadeds: Vec::new(),
            loaded_slots: vec![None; 33],
            vms: Vec::new(),
            primary_order: Vec::new(),
            secondary_order: Vec::new(),
            draw_layers: vec![Vec::new(); 20],
            next_vm_id: 0,
            next_pool_index: 0,
            rng: Rng::default(),
            alternate_rng: Rng::default(),
            background_camera_position: Float3::new(0.0, 0.0, 1000.0),
            photo_blend: AnmPhotoBlend::default(),
            position_491da0: Float3::ZERO,
            position_offset_delta: Float3::ZERO,
            screen_shake_x: 0.0,
            screen_shake_y: 0.0,
            viewport: FloatRect {
                left: 0.0,
                top: 0.0,
                right: 640.0,
                bottom: 480.0,
            },
            mix_color: None,
            active_camera: None,
            fog_enabled: false,
            current_camera_mode: 0,
            scripts_started_this_frame: 0,
            vms_processed_this_frame: 0,
            capture_anm_index: -1,
            capture_surface_index: -1,
            capture_destination_x: 0,
            capture_destination_y: 0,
            capture_destination_width: 0,
            capture_destination_height: 0,
            capture_source_x: 0,
            capture_source_y: 0,
            capture_source_width: 0,
            capture_source_height: 0,
            capture_request_state: 0,
            transition_viewport_unknown_2c: 0,
            transition_viewport_unknown_30: 0,
            transition_viewport_width: 0,
            transition_viewport_height: 0,
            transition_viewport_unknown_3c: 0,
            transition_viewport_unknown_40: 0,
            transition_viewport_width2: 0,
            transition_viewport_height2: 0,
            surfaces: vec![None; 32],
            secondary_surfaces: vec![None; 32],
            surface_data: vec![None; 32],
            surface_info: vec![(0, 0); 32],
        }
    }

    /// Publishes `g_StagePublishedCamera` fields that alias ANM globals:
    /// `g_AnmBackgroundCameraPosition` (position) and `g_AnmPhotoBlend` (fog).
    pub fn publish_stage_camera(&mut self, camera: &StageCamera) {
        self.background_camera_position = camera.position;
        self.photo_blend = AnmPhotoBlend::from_stage_fog(&camera.fog);
    }

    /// Publishes the camera globals and installs the active projection camera
    /// (`g_StagePublishedCamera.InstallViewport`).
    pub fn install_stage_camera(&mut self, camera: StageCamera) {
        self.publish_stage_camera(&camera);
        self.active_camera = Some(camera);
    }

    /// Loads an ANM into slot `index` (0..33). `resolve_external` supplies
    /// standalone `.jpg`/`.png` bytes for entries without embedded THTX data.
    pub fn load_anm(
        &mut self,
        rec: &mut Recorder,
        index: usize,
        path: &str,
        raw: Vec<u8>,
        mut resolve_external: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<LoadedId, String> {
        if index >= self.loaded_slots.len() {
            return Err(format!("ANM slot {index} out of range"));
        }
        let anm = AnmFile::parse(raw).map_err(|e| e.to_string())?;
        let embedded = anm.textures().map_err(|e| e.to_string())?;
        let mut textures = Vec::with_capacity(anm.chunks.len());
        for (ci, chunk) in anm.chunks.iter().enumerate() {
            let (w, h) = (chunk.width.max(1), chunk.height.max(1));
            let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
            if chunk.has_texture {
                if let Some(Some(tex)) = embedded.get(ci) {
                    let cw = w.min(tex.width) as usize;
                    let ch = h.min(tex.height) as usize;
                    for y in 0..ch {
                        let src = y * tex.width as usize * 4;
                        let dst = y * w as usize * 4;
                        let row = cw * 4;
                        if src + row <= tex.rgba.len() && dst + row <= rgba.len() {
                            rgba[dst..dst + row].copy_from_slice(&tex.rgba[src..src + row]);
                        }
                    }
                }
            } else if chunk.name.starts_with('@') {
                // Blank render-target texture.
            } else if !chunk.name.is_empty() {
                if let Some(bytes) = resolve_external(&chunk.name) {
                    if let Ok(img) = image::load_from_memory(&bytes) {
                        let rgb = img.to_rgba8();
                        let iw = rgb.width().min(w);
                        let ih = rgb.height().min(h);
                        for y in 0..ih as usize {
                            let src = y * rgb.width() as usize * 4;
                            let dst = y * w as usize * 4;
                            rgba[dst..dst + iw as usize * 4]
                                .copy_from_slice(&rgb.as_raw()[src..src + iw as usize * 4]);
                        }
                    }
                }
            }
            let tex_id = rec.add_texture(w, h, Arc::from(rgba), Some(format!("{path}#{ci}")));
            textures.push(tex_id);
        }
        let mut sprites = Vec::new();
        let mut scripts = Vec::new();
        for (ci, chunk) in anm.chunks.iter().enumerate() {
            let texture = textures[ci];
            let tw = chunk.width.max(1) as f32;
            let th = chunk.height.max(1) as f32;
            for spr in &chunk.sprites {
                let source_x = spr.x;
                let source_y = spr.y;
                let source_right = spr.x + spr.w;
                let source_bottom = spr.y + spr.h;
                // `AnmLoadedView::LoadSprite` normalizes the exact source
                // rectangle. Do not inset UVs: squeezing a sub-sprite by a
                // whole texel makes linear sampling blend neighbouring texels
                // across every pixel and visibly blurs the asset. Edge bleed
                // is handled by clamp-to-edge samplers in the renderer.
                sprites.push(FlatSprite {
                    texture,
                    source_x,
                    source_y,
                    source_right,
                    source_bottom,
                    texture_width: tw,
                    texture_height: th,
                    u_start: source_x / tw,
                    u_end: source_right / tw,
                    v_start: source_y / th,
                    v_end: source_bottom / th,
                    width: spr.w,
                    height: spr.h,
                    horizontal_scale: 1.0,
                    vertical_scale: 1.0,
                });
            }
            for script in &chunk.scripts {
                scripts.push(Arc::new(script.data.clone()));
            }
        }
        let id = self.loadeds.len();
        self.loadeds.push(AnmLoaded {
            file_index: index as i32,
            path: path.to_owned(),
            chunks: anm.chunks,
            sprites,
            scripts,
            textures,
        });
        self.loaded_slots[index] = Some(id);
        Ok(id)
    }

    /// `PreloadAnm`: returns an existing slot or loads it.
    #[allow(clippy::too_many_arguments)]
    pub fn preload_anm(
        &mut self,
        rec: &mut Recorder,
        index: usize,
        path: &str,
        raw: Option<Vec<u8>>,
        resolve_external: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Option<LoadedId>, String> {
        if index < self.loaded_slots.len()
            && let Some(id) = self.loaded_slots[index]
        {
            return Ok(Some(id));
        }
        let Some(raw) = raw else {
            return Ok(None);
        };
        self.load_anm(rec, index, path, raw, resolve_external)
            .map(Some)
    }

    pub fn release_anm(&mut self, index: usize) {
        if let Some(slot) = self.loaded_slots.get_mut(index)
            && let Some(id) = slot.take()
        {
            for s in &mut self.vms {
                if s.used && s.vm.anm_file == Some(id) {
                    s.vm.flags |= F_DELETION_PENDING;
                }
            }
        }
    }

    pub fn loaded(&self, id: LoadedId) -> Option<&AnmLoaded> {
        self.loadeds.get(id)
    }

    pub fn allocate_vm(&mut self) -> usize {
        let start = self.next_pool_index % 0x1000;
        for step in 0..0x1000 {
            let idx = (start + step) % 0x1000;
            if idx < self.vms.len() && !self.vms[idx].used {
                self.vms[idx] = VmSlot {
                    used: true,
                    vm: AnmVm::default(),
                    layer_next: None,
                    layer_prev: None,
                };
                self.vms[idx].vm.initialize();
                self.next_pool_index = (idx + 1) % 0x1000;
                return idx;
            }
        }
        // Heap fallback beyond the 4096-entry pool.
        let idx = self.vms.len();
        let mut vm = AnmVm::default();
        vm.initialize();
        self.vms.push(VmSlot {
            used: true,
            vm,
            layer_next: None,
            layer_prev: None,
        });
        self.next_pool_index = (self.next_pool_index + 1) % 0x1000;
        idx
    }

    fn next_id(&mut self) -> u32 {
        self.next_vm_id = self.next_vm_id.wrapping_add(1);
        if self.next_vm_id == 0 {
            self.next_vm_id = 1;
        }
        self.next_vm_id
    }

    pub fn add_vm(&mut self, slot: usize, variant: u32) -> u32 {
        let id = self.next_id();
        self.vms[slot].vm.id = id;
        // Do not clear `layer_next`/`layer_prev`: InitializeVm executes the
        // script before AddVmVariant0, and child scripts attached through
        // AttachScriptChild must remain linked to their root (C++ keeps the
        // separate `layerNode` chain intact while adding to the manager list).
        match variant {
            0 => self.primary_order.push(slot),
            1 => self.secondary_order.push(slot),
            2 => self.primary_order.insert(0, slot),
            3 => self.secondary_order.insert(0, slot),
            _ => self.primary_order.push(slot),
        }
        id
    }

    pub fn find_vm_slot(&self, id: u32) -> Option<usize> {
        if id == 0 {
            return None;
        }
        for &slot in self.primary_order.iter().chain(self.secondary_order.iter()) {
            if let Some(s) = self.vms.get(slot)
                && s.used
                && s.vm.id == id
            {
                return Some(slot);
            }
        }
        None
    }

    pub fn attach_child(&mut self, parent_slot: usize, child_id: u32, vm_position: Float3, vm_offset: Float3) {
        let Some(child) = self.find_vm_slot(child_id) else {
            return;
        };
        if parent_slot == child || parent_slot >= self.vms.len() {
            return;
        }
        let old_next = self.vms[parent_slot].layer_next;
        self.vms[child].layer_prev = Some(parent_slot);
        self.vms[child].layer_next = old_next;
        if let Some(next) = old_next {
            self.vms[next].layer_prev = Some(child);
        }
        self.vms[parent_slot].layer_next = Some(child);
        self.vms[child].vm.alternate_position = vm_position;
        self.vms[child].vm.position_offset = vm_offset;
    }

    pub fn mark_for_deletion(&mut self, id: u32) {
        let Some(slot) = self.find_vm_slot(id) else {
            return;
        };
        self.vms[slot].vm.flags |= F_DELETION_PENDING;
        if self.vms[slot].layer_prev.is_some() {
            return;
        }
        let mut node = self.vms[slot].layer_next;
        while let Some(n) = node {
            self.vms[n].vm.flags |= F_DELETION_PENDING;
            node = self.vms[n].layer_next;
        }
    }

    pub fn mark_loaded_vms_for_deletion(&mut self, loaded: LoadedId) {
        for s in &mut self.vms {
            if s.used && s.vm.anm_file == Some(loaded) {
                s.vm.flags |= F_DELETION_PENDING;
            }
        }
    }

    pub fn vm_exists(&self, id: u32) -> bool {
        self.find_vm_slot(id).is_some()
    }

    /// Finds a VM in the root's layer-child chain with the given script index.
    /// Mirrors `FindChildVmId` / `FindAnimationChild`: the parent itself is
    /// checked first, then its `layerNode.next` siblings/children.
    pub fn find_child_vm_id(&self, parent_id: u32, script_index: i32) -> u32 {
        let Some(parent) = self.find_vm_slot(parent_id) else {
            return 0;
        };
        let mut node = Some(parent);
        while let Some(slot) = node {
            if slot < self.vms.len() && self.vms[slot].used {
                if i32::from(self.vms[slot].vm.script_index) == script_index {
                    return self.vms[slot].vm.id;
                }
                node = self.vms[slot].layer_next;
            } else {
                break;
            }
        }
        0
    }

    pub fn set_vm_text_by_id(&mut self, id: u32, color: u32, text: &str, align: u8) -> bool {
        let Some(slot) = self.find_vm_slot(id) else {
            return false;
        };
        let text: String = text.chars().take(127).collect();
        let vm = &mut self.vms[slot].vm;
        vm.drawn_text = Some(text);
        vm.drawn_text_color = color;
        vm.drawn_text_align = align;
        vm.flags |= F_DRAW_ENABLED;
        true
    }

    pub fn draw_text_left_vm(&mut self, id: u32, color: u32, text: &str) -> bool {
        self.set_vm_text_by_id(id, color, text, 1)
    }

    pub fn draw_text_centered_vm(&mut self, id: u32, color: u32, text: &str) -> bool {
        self.set_vm_text_by_id(id, color, text, 0)
    }

    pub fn draw_text_right_vm(&mut self, id: u32, color: u32, text: &str) -> bool {
        self.set_vm_text_by_id(id, color, text, 2)
    }

    pub fn set_vm_sprite_by_id(&mut self, id: u32, sprite_index: i32) -> bool {
        let Some(slot) = self.find_vm_slot(id) else {
            return false;
        };
        let mut vm = std::mem::take(&mut self.vms[slot].vm);
        let ok = self.set_sprite(&mut vm, sprite_index) == 0;
        if slot < self.vms.len() && self.vms[slot].used {
            self.vms[slot].vm = vm;
        }
        ok
    }

    /// `AnmVmIdView::SetSpriteWithAnm` (0x4496A0): resolve the sprite from an
    /// explicit loaded ANM while keeping the VM's own script/resource identity.
    pub fn set_vm_sprite_with_anm_by_id(
        &mut self,
        id: u32,
        loaded_id: LoadedId,
        sprite_index: i32,
    ) -> bool {
        let Some(slot) = self.find_vm_slot(id) else {
            return false;
        };
        if sprite_index < 0 {
            return false;
        }
        let Some(sprite) = self
            .loadeds
            .get(loaded_id)
            .and_then(|loaded| loaded.sprites.get(sprite_index as usize))
            .copied()
        else {
            return false;
        };
        let vm = &mut self.vms[slot].vm;
        vm.active_sprite_index = sprite_index as i16;
        vm.loaded_sprite = Some(sprite);
        vm.sprite_width = sprite.width;
        vm.sprite_height = sprite.height;
        vm.matrix_23c.set_identity();
        vm.texture_matrix_2bc.set_identity();
        vm.matrix_23c.values[0] = vm.sprite_width * (1.0 / 256.0);
        vm.matrix_23c.values[5] = vm.sprite_height * (1.0 / 256.0);
        vm.texture_matrix_2bc.values[0] =
            sprite.horizontal_scale / sprite.texture_width * vm.sprite_width;
        vm.texture_matrix_2bc.values[5] =
            sprite.vertical_scale / sprite.texture_height * vm.sprite_height;
        vm.matrix_27c = vm.matrix_23c;
        true
    }

    pub fn set_vm_flag_by_id(&mut self, id: u32, flag: u32, on: bool) -> bool {
        let Some(slot) = self.find_vm_slot(id) else {
            return false;
        };
        self.vms[slot].vm.set_flag(flag, on);
        true
    }

    /// `AnmVmIdView::ClearFlag2` (0x4495E0): clear draw-enabled on the VM and,
    /// when it is a root, on every node in its child chain.
    pub fn clear_vm_flag2(&mut self, id: u32) {
        let Some(slot) = self.find_vm_slot(id) else {
            return;
        };
        self.vms[slot].vm.flags &= !F_DRAW_ENABLED;
        if self.vms[slot].layer_prev.is_some() {
            return;
        }
        let mut node = self.vms[slot].layer_next;
        while let Some(n) = node {
            if n >= self.vms.len() {
                break;
            }
            self.vms[n].vm.flags &= !F_DRAW_ENABLED;
            node = self.vms[n].layer_next;
        }
    }

    /// `AnmVmIdView::SetFlag2` (0x449590): set draw-enabled on the VM and,
    /// when it is a root, on every node in its child chain.
    pub fn set_vm_flag2(&mut self, id: u32) {
        let Some(slot) = self.find_vm_slot(id) else {
            return;
        };
        self.vms[slot].vm.flags |= F_DRAW_ENABLED;
        if self.vms[slot].layer_prev.is_some() {
            return;
        }
        let mut node = self.vms[slot].layer_next;
        while let Some(n) = node {
            if n >= self.vms.len() {
                break;
            }
            self.vms[n].vm.flags |= F_DRAW_ENABLED;
            node = self.vms[n].layer_next;
        }
    }

    /// `AnmSetVmScriptIndexAndExecute` (0x4496D0): preserve the VM's loaded
    /// resource and switch to another script of that resource.
    pub fn rescript_vm_by_id(&mut self, id: u32, script_index: i32) -> bool {
        let Some(slot) = self.find_vm_slot(id) else {
            return false;
        };
        let Some(loaded) = self.vms[slot].vm.anm_file else {
            return false;
        };
        self.set_and_execute_script_idx(slot, loaded, script_index);
        true
    }

    /// Direct assignment to a single VM's `rotation.z` (shot impact VMs).
    pub fn set_vm_rotation_z(&mut self, id: u32, angle: f32) -> bool {
        let Some(slot) = self.find_vm_slot(id) else {
            return false;
        };
        self.vms[slot].vm.rotation.z = angle;
        true
    }

    /// Direct assignment to a single VM's `positionOffset` (ECL world anchor).
    pub fn set_vm_position_offset(&mut self, id: u32, offset: Float3) -> bool {
        let Some(slot) = self.find_vm_slot(id) else {
            return false;
        };
        self.vms[slot].vm.position_offset = offset;
        true
    }

    /// `AnmRenderManagerView::SetVmPosition` (0x4492B0): publish the position
    /// as `positionOffset` on the VM and, for a root VM, all root children.
    pub fn set_vm_position(&mut self, id: u32, position: Float3) -> bool {
        let Some(slot) = self.find_vm_slot(id) else {
            return false;
        };
        self.vms[slot].vm.position_offset = position;
        if self.vms[slot].layer_prev.is_some() {
            return true;
        }
        let mut node = self.vms[slot].layer_next;
        while let Some(n) = node {
            if n >= self.vms.len() {
                break;
            }
            self.vms[n].vm.position_offset = position;
            node = self.vms[n].layer_next;
        }
        true
    }

    /// Direct assignment to a single VM's `position` (player shot VMs and
    /// music-room row layout write this field rather than `SetVmPosition`).
    pub fn set_vm_position_direct(&mut self, id: u32, position: Float3) -> bool {
        let Some(slot) = self.find_vm_slot(id) else {
            return false;
        };
        self.vms[slot].vm.position = position;
        true
    }

    /// `AnmRenderManagerView::SetVmWorldPosition` (0x449350): add the
    /// playfield origin (+224, +16) to a world position and publish it as
    /// `positionOffset` on the VM and its root child chain.
    pub fn set_vm_world_position(&mut self, id: u32, position: Float3) -> bool {
        let Some(slot) = self.find_vm_slot(id) else {
            return false;
        };
        let offset = Float3::new(position.x + 224.0, position.y + 16.0, position.z);
        self.vms[slot].vm.position_offset = offset;
        if self.vms[slot].layer_prev.is_some() {
            return true;
        }
        let mut node = self.vms[slot].layer_next;
        while let Some(n) = node {
            if n >= self.vms.len() {
                break;
            }
            self.vms[n].vm.position_offset = offset;
            node = self.vms[n].layer_next;
        }
        true
    }

    pub fn set_pending_interrupt(&mut self, id: u32, interrupt: i16) {
        let Some(slot) = self.find_vm_slot(id) else {
            return;
        };
        self.vms[slot].vm.pending_interrupt = interrupt;
        if self.vms[slot].layer_prev.is_some() {
            return;
        }
        let mut node = self.vms[slot].layer_next;
        while let Some(n) = node {
            self.vms[n].vm.pending_interrupt = interrupt;
            node = self.vms[n].layer_next;
        }
    }

    pub fn set_pending_interrupt_and_execute(&mut self, id: u32, interrupt: i16) {
        let Some(slot) = self.find_vm_slot(id) else {
            return;
        };
        self.vms[slot].vm.pending_interrupt = interrupt;
        self.execute_script(slot);
        if self.vms[slot].layer_prev.is_some() {
            return;
        }
        let mut node = self.vms[slot].layer_next;
        while let Some(n) = node {
            self.vms[n].vm.pending_interrupt = interrupt;
            self.execute_script(n);
            node = self.vms[n].layer_next;
        }
    }

    pub fn remove_vm(&mut self, slot: usize) {
        if slot >= self.vms.len() || !self.vms[slot].used {
            return;
        }
        self.primary_order.retain(|&s| s != slot);
        self.secondary_order.retain(|&s| s != slot);
        let prev = self.vms[slot].layer_prev.take();
        let next = self.vms[slot].layer_next.take();
        if let Some(p) = prev {
            self.vms[p].layer_next = next;
        }
        if let Some(n) = next {
            self.vms[n].layer_prev = prev;
        }
        self.vms[slot].used = false;
        self.vms[slot].vm = AnmVm::default();
        if slot >= 0x1000 {
            // Keep the vector stable; heap slots simply become reusable free entries.
        }
    }

    /// `AnmRenderManagerView::RequestCaptureRectangle` (0x424480): snapshot
    /// the source sprite crop and publish destination/capture ANM fields.
    pub fn request_capture_rectangle(
        &mut self,
        id: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> i32 {
        let Some(slot) = self.find_vm_slot(id) else {
            return -1;
        };
        let vm = &self.vms[slot].vm;
        let Some(sprite) = vm.loaded_sprite else {
            return -1;
        };
        let source_height = sprite.height as i32;
        let source_width = sprite.width as i32;
        let source_y = sprite.source_y as i32;
        let source_x = sprite.source_x as i32;
        let file_index = vm
            .anm_file
            .and_then(|loaded| self.loadeds.get(loaded))
            .map_or(-1, |loaded| loaded.file_index);
        if self.capture_surface_index >= 0 {
            return -1;
        }
        self.capture_surface_index = file_index;
        self.capture_destination_x = x;
        self.capture_destination_y = y;
        self.capture_destination_width = width;
        self.capture_destination_height = height;
        self.capture_source_x = source_x;
        self.capture_source_height = source_height;
        self.capture_source_y = source_y;
        self.capture_source_width = source_width;
        self.capture_request_state = 0;
        0
    }

    /// `AnmRenderManagerView::CaptureToTexture` (0x448270), driven from
    /// `MainServiceAnmScreenshots`: copy the requested backbuffer rectangle
    /// (`capture_destination_*`, screen space) into the capture ANM's texture
    /// entry at the stored destination crop (`capture_source_*`). The screen
    /// rectangle uses the first request fields (the native labels swap the
    /// source/destination names); the texture entry index is
    /// `capture_request_state`. Consumes the texture request even on failure.
    pub fn service_capture_to_texture(
        &mut self,
        rec: &mut Recorder,
        frame_width: u32,
        frame_height: u32,
        frame_rgba: &[u8],
    ) -> bool {
        if self.capture_surface_index < 0 {
            return false;
        }
        let file_index = self.capture_surface_index;
        let entry = self.capture_request_state;
        self.capture_surface_index = -1;
        if frame_width == 0
            || frame_height == 0
            || frame_rgba.len() < (frame_width as usize) * (frame_height as usize) * 4
        {
            return false;
        }
        let Ok(entry) = usize::try_from(entry) else {
            return false;
        };
        let Some(tex_id) = self
            .loadeds
            .iter()
            .find(|loaded| loaded.file_index == file_index)
            .and_then(|loaded| loaded.textures.get(entry))
            .copied()
        else {
            return false;
        };
        let Some(tex) = rec.textures.get(tex_id.index()).cloned() else {
            return false;
        };
        let src_x = self.capture_destination_x;
        let src_y = self.capture_destination_y;
        let src_w = self.capture_destination_width;
        let src_h = self.capture_destination_height;
        let dst_x = self.capture_source_x;
        let dst_y = self.capture_source_y;
        let dst_w = self.capture_source_width;
        let dst_h = self.capture_source_height;
        if src_w <= 0 || src_h <= 0 || dst_w <= 0 || dst_h <= 0 {
            return false;
        }
        let mut rgba = tex.rgba.to_vec();
        let tw = tex.width as i32;
        let th = tex.height as i32;
        for dy in 0..dst_h {
            let sy = src_y + ((i64::from(dy) * i64::from(src_h)) / i64::from(dst_h)) as i32;
            let ty = dst_y + dy;
            if sy < 0 || sy >= frame_height as i32 || ty < 0 || ty >= th {
                continue;
            }
            for dx in 0..dst_w {
                let sx = src_x + ((i64::from(dx) * i64::from(src_w)) / i64::from(dst_w)) as i32;
                let tx = dst_x + dx;
                if sx < 0 || sx >= frame_width as i32 || tx < 0 || tx >= tw {
                    continue;
                }
                let s = (sy as usize * frame_width as usize + sx as usize) * 4;
                let d = (ty as usize * tex.width as usize + tx as usize) * 4;
                rgba[d..d + 4].copy_from_slice(&frame_rgba[s..s + 4]);
            }
        }
        rec.set_texture(
            tex_id,
            crate::out::drawlist::TextureData {
                width: tex.width,
                height: tex.height,
                rgba: Arc::from(rgba),
                label: tex.label,
            },
        );
        true
    }

    /// `AnmRenderManagerView::ReleaseSurface` (0x447F70): release the primary
    /// surface, its offscreen backup and any still-staged file buffer.
    pub fn release_surface(&mut self, surface_index: usize) -> bool {
        if surface_index >= 32 {
            return false;
        }
        let had = self.surfaces[surface_index].is_some()
            || self.secondary_surfaces[surface_index].is_some()
            || self.surface_data[surface_index].is_some();
        self.surfaces[surface_index] = None;
        self.secondary_surfaces[surface_index] = None;
        self.surface_data[surface_index] = None;
        had
    }

    /// `AnmRenderManagerView::PreloadSurface` (0x447EC0): stage raw image
    /// bytes for a later `LoadSurface` call. File I/O is supplied by the
    /// caller; releasing an existing primary surface happens first.
    pub fn preload_surface(&mut self, surface_index: usize, bytes: Vec<u8>) -> bool {
        if surface_index >= 32 {
            return false;
        }
        if self.surfaces[surface_index].is_some() {
            self.release_surface(surface_index);
        }
        self.surface_data[surface_index] = Some(bytes);
        true
    }

    /// `AnmRenderManagerView::LoadSurface` (0x447C80): consume staged bytes
    /// (or `resolve(path)`) as an image, publish `surfaceInfo` dimensions and
    /// create identical primary plus offscreen backup surfaces.
    pub fn load_surface(
        &mut self,
        surface_index: usize,
        path: &str,
        resolve: impl FnOnce(&str) -> Option<Vec<u8>>,
    ) -> bool {
        if surface_index >= 32 {
            return false;
        }
        if self.surfaces[surface_index].is_some() {
            self.release_surface(surface_index);
        }
        let Some(bytes) = self.surface_data[surface_index]
            .take()
            .or_else(|| resolve(path))
        else {
            return false;
        };
        let Ok(image) = image::load_from_memory(&bytes) else {
            return false;
        };
        let rgba = image.to_rgba8();
        let (width, height) = rgba.dimensions();
        if width == 0 || height == 0 {
            return false;
        }
        let surface = AnmSurface {
            width,
            height,
            rgba: rgba.into_raw(),
        };
        self.surface_info[surface_index] = (width, height);
        self.secondary_surfaces[surface_index] = Some(surface.clone());
        self.surfaces[surface_index] = Some(surface);
        true
    }

    /// Restore a missing primary surface from its offscreen backup, as both
    /// `CopySurfaceToBackbuffer` implementations do before `UpdateSurface`.
    fn restore_primary_surface(&mut self, surface_index: usize) -> bool {
        if surface_index >= 32 || self.secondary_surfaces[surface_index].is_none() {
            return false;
        }
        if self.surfaces[surface_index].is_none() {
            self.surfaces[surface_index] = self.secondary_surfaces[surface_index].clone();
        }
        self.surfaces[surface_index].is_some()
    }

    /// `AnmRenderManagerView::CopySurfaceToBackbuffer` (0x447FD0): update the
    /// suffix `(left, top)..(width, height)` of a surface to a backbuffer
    /// point, lazily restoring the primary surface from the backup.
    pub fn copy_surface_to_backbuffer(
        &mut self,
        surface_index: usize,
        left: i32,
        top: i32,
        x: i32,
        y: i32,
        backbuffer: &mut AnmSurface,
    ) -> bool {
        if !self.restore_primary_surface(surface_index) {
            return false;
        }
        let Some(primary) = self.surfaces[surface_index].as_ref() else {
            return false;
        };
        let width = primary.width as i32 - left;
        let height = primary.height as i32 - top;
        if width <= 0 || height <= 0 {
            return false;
        }
        let dst_x = x;
        let dst_y = y;
        let src = primary.clone();
        blit_surface_rect(
            &mut backbuffer.rgba,
            backbuffer.width,
            backbuffer.height,
            dst_x,
            dst_y,
            width,
            height,
            &src.rgba,
            src.width,
            src.height,
            left,
            top,
            width,
            height,
        );
        true
    }

    /// `AnmRenderManagerView::CopySurfaceToBackbuffer2` (0x448120): bounded
    /// source rectangle variant of `CopySurfaceToBackbuffer`.
    #[allow(clippy::too_many_arguments)]
    pub fn copy_surface_to_backbuffer2(
        &mut self,
        surface_index: usize,
        destination_x: i32,
        destination_y: i32,
        source_x: i32,
        source_y: i32,
        width: i32,
        height: i32,
        backbuffer: &mut AnmSurface,
    ) -> bool {
        if !self.restore_primary_surface(surface_index) || width <= 0 || height <= 0 {
            return false;
        }
        let Some(primary) = self.surfaces[surface_index].as_ref() else {
            return false;
        };
        let src = primary.clone();
        blit_surface_rect(
            &mut backbuffer.rgba,
            backbuffer.width,
            backbuffer.height,
            destination_x,
            destination_y,
            width,
            height,
            &src.rgba,
            src.width,
            src.height,
            source_x,
            source_y,
            width,
            height,
        );
        true
    }

    /// `AnmRenderManagerView::CaptureToSurface` (0x448450): copy one
    /// backbuffer rectangle into a fresh primary surface of
    /// `destination_width`×`destination_height` and mirror it into the
    /// offscreen backup used after device loss.
    #[allow(clippy::too_many_arguments)]
    pub fn capture_to_surface(
        &mut self,
        surface_index: usize,
        source_x: i32,
        source_y: i32,
        source_width: i32,
        source_height: i32,
        destination_x: i32,
        destination_y: i32,
        destination_width: i32,
        destination_height: i32,
        frame_width: u32,
        frame_height: u32,
        frame_rgba: &[u8],
    ) -> bool {
        if surface_index >= 32 {
            return false;
        }
        if self.surfaces[surface_index].is_some() {
            self.release_surface(surface_index);
        }
        if frame_width == 0
            || frame_height == 0
            || frame_rgba.len() < frame_width as usize * frame_height as usize * 4
            || destination_width <= 0
            || destination_height <= 0
            || source_width <= 0
            || source_height <= 0
        {
            return false;
        }
        let width = destination_width as u32;
        let height = destination_height as u32;
        self.surface_info[surface_index] = (width, height);
        let mut primary = AnmSurface::new(width, height);
        blit_surface_rect(
            &mut primary.rgba,
            primary.width,
            primary.height,
            destination_x,
            destination_y,
            destination_width,
            destination_height,
            frame_rgba,
            frame_width,
            frame_height,
            source_x,
            source_y,
            source_width,
            source_height,
        );
        let secondary = primary.clone();
        self.surfaces[surface_index] = Some(primary);
        self.secondary_surfaces[surface_index] = Some(secondary);
        true
    }

    /// `AnmRenderManagerView::CopyTextureRect` (0x448360): copy a source
    /// rectangle between two loaded ANM texture entries (full or partial
    /// overlap; missing entries return without modifying anything).
    #[allow(clippy::too_many_arguments)]
    pub fn copy_texture_rect(
        &self,
        rec: &mut Recorder,
        destination_anm_index: i32,
        destination_entry_index: usize,
        source_anm_index: i32,
        source_entry_index: usize,
        destination_left: i32,
        destination_top: i32,
        destination_right: i32,
        destination_bottom: i32,
        source_left: i32,
        source_top: i32,
        source_right: i32,
        source_bottom: i32,
    ) -> bool {
        let Some(destination_texture) = self
            .loadeds
            .iter()
            .find(|loaded| loaded.file_index == destination_anm_index)
            .and_then(|loaded| loaded.textures.get(destination_entry_index))
            .copied()
        else {
            return false;
        };
        let Some(source_texture) = self
            .loadeds
            .iter()
            .find(|loaded| loaded.file_index == source_anm_index)
            .and_then(|loaded| loaded.textures.get(source_entry_index))
            .copied()
        else {
            return false;
        };
        let Some(destination_data) = rec.textures.get(destination_texture.index()).cloned() else {
            return false;
        };
        let Some(source_data) = rec.textures.get(source_texture.index()).cloned() else {
            return false;
        };
        let width = destination_right - destination_left;
        let height = destination_bottom - destination_top;
        let source_width = source_right - source_left;
        let source_height = source_bottom - source_top;
        if width <= 0 || height <= 0 || source_width <= 0 || source_height <= 0 {
            return false;
        }
        let mut rgba = destination_data.rgba.to_vec();
        blit_surface_rect(
            &mut rgba,
            destination_data.width,
            destination_data.height,
            destination_left,
            destination_top,
            width,
            height,
            &source_data.rgba,
            source_data.width,
            source_data.height,
            source_left,
            source_top,
            source_width,
            source_height,
        );
        rec.set_texture(
            destination_texture,
            crate::out::drawlist::TextureData {
                width: destination_data.width,
                height: destination_data.height,
                rgba: Arc::from(rgba),
                label: destination_data.label,
            },
        );
        true
    }

    pub fn set_sprite(&self, vm: &mut AnmVm, sprite_index: i32) -> i32 {
        let Some(loaded_id) = vm.anm_file else {
            return -1;
        };
        let Some(loaded) = self.loadeds.get(loaded_id) else {
            return -1;
        };
        if sprite_index < 0 {
            return -1;
        }
        let Some(sprite) = loaded.sprites.get(sprite_index as usize).copied() else {
            return -1;
        };
        vm.active_sprite_index = sprite_index as i16;
        vm.loaded_sprite = Some(sprite);
        vm.sprite_width = sprite.width;
        vm.sprite_height = sprite.height;
        vm.matrix_23c.set_identity();
        vm.texture_matrix_2bc.set_identity();
        vm.matrix_23c.values[0] = vm.sprite_width * (1.0 / 256.0);
        vm.matrix_23c.values[5] = vm.sprite_height * (1.0 / 256.0);
        vm.texture_matrix_2bc.values[0] =
            sprite.horizontal_scale / sprite.texture_width * vm.sprite_width;
        vm.texture_matrix_2bc.values[5] =
            sprite.vertical_scale / sprite.texture_height * vm.sprite_height;
        vm.matrix_27c = vm.matrix_23c;
        0
    }

    /// `AnmLoadedView::SetAndExecuteScriptIndex` (0x43E7E0): used by
    /// `InitializeVm`.
    pub fn set_and_execute_script_index(&mut self, slot: usize, loaded_id: LoadedId, script_index: i32) {
        let Some(loaded) = self.loadeds.get(loaded_id) else {
            return;
        };
        let Some(data) = loaded.script(script_index as usize) else {
            self.vms[slot].vm = AnmVm::default();
            return;
        };
        let vm = &mut self.vms[slot].vm;
        vm.script_index = script_index as i16;
        vm.anm_file_index = loaded.file_index as i16;
        vm.anm_file = Some(loaded_id);
        vm.flags &= !0x600;
        vm.beginning_of_script = 0;
        vm.current_instruction = Some(0);
        vm.script_timer.set_current(0);
        vm.visible_flag_set(false);
        vm.script_data = data;
        self.execute_script(slot);
        self.scripts_started_this_frame += 1;
    }

    /// `AnmLoadedView::SetAndExecuteScriptIdx` (0x43E8B0): switches an
    /// existing VM to a new script, retaining its placement/list identity.
    pub fn set_and_execute_script_idx(&mut self, slot: usize, loaded_id: LoadedId, script_index: i32) {
        let Some(loaded) = self.loadeds.get(loaded_id) else {
            return;
        };
        let Some(data) = loaded.script(script_index as usize) else {
            return;
        };
        {
            let vm = &mut self.vms[slot].vm;
            vm.script_index = script_index as i16;
            vm.anm_file = Some(loaded_id);
            if vm.flags & 0x200 != 0 {
                vm.flags |= 8;
                vm.scale_x *= -1.0;
                vm.flags ^= 0x200;
            }
            vm.flags = (vm.flags & !0xffff) | 7;
            vm.primary_color = Color::WHITE;
            vm.script_timer.initialize();
            vm.position_interpolation.duration = 0;
            vm.primary_color_interpolation.duration = 0;
            vm.primary_alpha_interpolation.duration = 0;
            vm.rotation_interpolation.duration = 0;
            vm.scale_interpolation.duration = 0;
            vm.secondary_color_interpolation.duration = 0;
            vm.secondary_alpha_interpolation.duration = 0;
            vm.anm_file_index = loaded.file_index as i16;
            vm.flags &= !0x600;
            vm.beginning_of_script = 0;
            vm.current_instruction = Some(0);
            vm.script_timer.activate();
            vm.script_timer.current = 0;
            vm.script_timer.subframe = 0.0;
            vm.script_timer.previous = -1;
            vm.visible_flag_set(false);
            vm.script_data = data;
        }
        self.execute_script(slot);
        self.scripts_started_this_frame += 1;
    }

    /// `AnmLoadedView::InitializeVm` (0x449870).
    pub fn initialize_vm(&mut self, slot: usize, loaded_id: LoadedId, script_index: i32) {
        let Some(loaded) = self.loadeds.get(loaded_id) else {
            return;
        };
        let file_index = loaded.file_index as i16;
        let slot_vm = &mut self.vms[slot];
        slot_vm.vm.position_offset = Float3::ZERO;
        slot_vm.vm.position = Float3::ZERO;
        slot_vm.vm.flags |= 0x40000000;
        slot_vm.vm.script_index = script_index as i16;
        slot_vm.vm.alternate_position = Float3::ZERO;
        slot_vm.vm.glyph_height = 0x10;
        slot_vm.vm.glyph_width = 0x10;
        slot_vm.vm.anm_file_index = file_index;
        self.set_and_execute_script_index(slot, loaded_id, script_index);
    }

    /// `LoadScript_0043e710`: initializes a VM and starts a script from a
    /// loaded resource preserving its render layer and position offset.
    pub fn start_loaded_script(&mut self, slot: usize, loaded_id: LoadedId, script_index: i32) {
        let Some(loaded) = self.loadeds.get(loaded_id) else {
            return;
        };
        let Some(data) = loaded.script(script_index as usize) else {
            self.vms[slot].vm = AnmVm::default();
            return;
        };
        let file_index = loaded.file_index as i16;
        self.vms[slot].vm.initialize();
        {
            let vm = &mut self.vms[slot].vm;
            let mask = vm.flags & 0xffff_f9ff;
            vm.script_index = script_index as i16;
            vm.anm_file_index = file_index;
            vm.anm_file = Some(loaded_id);
            vm.flags = mask;
            vm.beginning_of_script = 0;
            vm.current_instruction = Some(0);
            vm.script_data = data;
            vm.script_timer.activate();
            vm.script_timer.current = 0;
            vm.script_timer.subframe = 0.0;
            vm.script_timer.previous = -1;
            vm.flags &= !1;
        }
        self.execute_script(slot);
        self.scripts_started_this_frame += 1;
    }

    fn create_vm(&mut self, loaded_id: LoadedId, script_index: i32, render_layer: u32, variant: u32) -> u32 {
        let slot = self.allocate_vm();
        self.vms[slot].vm.render_layer = render_layer;
        self.vms[slot].vm.flags |= 0x40000000;
        self.initialize_vm(slot, loaded_id, script_index);
        self.add_vm(slot, variant)
    }

    pub fn create_vm_variant0(&mut self, loaded_id: LoadedId, script_index: i32, render_layer: u32) -> u32 {
        self.create_vm(loaded_id, script_index, render_layer, 0)
    }

    pub fn create_vm_variant1(&mut self, loaded_id: LoadedId, script_index: i32, render_layer: u32) -> u32 {
        self.create_vm(loaded_id, script_index, render_layer, 1)
    }

    pub fn create_vm_variant2(&mut self, loaded_id: LoadedId, script_index: i32, render_layer: u32) -> u32 {
        self.create_vm(loaded_id, script_index, render_layer, 2)
    }

    pub fn create_vm_variant3(&mut self, loaded_id: LoadedId, script_index: i32, render_layer: u32) -> u32 {
        self.create_vm(loaded_id, script_index, render_layer, 3)
    }

    fn create_vm_at(&mut self, loaded_id: LoadedId, script_index: i32, position: Float3, world: bool, variant: u32) -> u32 {
        let slot = self.allocate_vm();
        self.vms[slot].vm.flags |= 0x40000000;
        self.vms[slot].vm.render_layer = 0;
        if world {
            self.vms[slot].vm.position_offset = Float3::new(position.x + 224.0, position.y + 16.0, position.z);
        } else {
            self.vms[slot].vm.position_offset = position;
        }
        self.start_loaded_script(slot, loaded_id, script_index);
        self.add_vm(slot, variant)
    }

    pub fn create_vm_at_screen(&mut self, loaded_id: LoadedId, script_index: i32, pos: Float3, variant: u32) -> u32 {
        self.create_vm_at(loaded_id, script_index, pos, false, variant)
    }

    pub fn create_vm_at_world(&mut self, loaded_id: LoadedId, script_index: i32, pos: Float3, variant: u32) -> u32 {
        self.create_vm_at(loaded_id, script_index, pos, true, variant)
    }


    /// Executes a standalone VM (stage/player/gui embedded VMs) that is not
    /// part of the manager's primary/secondary slot lists.
    pub fn execute_standalone_vm(&mut self, vm: &mut AnmVm) -> i32 {
        self.execute_script_inner(usize::MAX, vm)
    }

    /// Reference form of [`Self::initialize_vm`].
    pub fn initialize_vm_ref(
        &mut self,
        vm: &mut AnmVm,
        loaded_id: LoadedId,
        script_index: i32,
    ) {
        let Some(loaded) = self.loadeds.get(loaded_id) else {
            return;
        };
        let Some(data) = loaded.script(script_index as usize) else {
            return;
        };
        let file_index = loaded.file_index as i16;
        vm.position_offset = Float3::ZERO;
        vm.position = Float3::ZERO;
        vm.flags |= 0x40000000;
        vm.script_index = script_index as i16;
        vm.alternate_position = Float3::ZERO;
        vm.glyph_height = 0x10;
        vm.glyph_width = 0x10;
        vm.anm_file_index = file_index;
        vm.anm_file = Some(loaded_id);
        vm.flags &= !0x600;
        vm.beginning_of_script = 0;
        vm.current_instruction = Some(0);
        vm.script_timer.set_current(0);
        vm.set_flag(F_VISIBLE, false);
        vm.script_data = data;
        self.execute_script_inner(usize::MAX, vm);
        self.scripts_started_this_frame += 1;
    }

    /// Reference form of [`Self::start_loaded_script`] (`AnmVmStartScript`).
    pub fn load_script_ref(
        &mut self,
        vm: &mut AnmVm,
        loaded_id: LoadedId,
        script_index: i32,
    ) -> bool {
        let Some(loaded) = self.loadeds.get(loaded_id) else {
            return false;
        };
        let Some(data) = loaded.script(script_index as usize) else {
            return false;
        };
        let file_index = loaded.file_index as i16;
        vm.initialize();
        let mask = vm.flags & 0xffff_f9ff;
        vm.script_index = script_index as i16;
        vm.anm_file_index = file_index;
        vm.anm_file = Some(loaded_id);
        vm.flags = mask;
        vm.beginning_of_script = 0;
        vm.current_instruction = Some(0);
        vm.script_data = data;
        vm.script_timer.activate();
        vm.script_timer.current = 0;
        vm.script_timer.subframe = 0.0;
        vm.script_timer.previous = -1;
        vm.flags &= !1;
        self.scripts_started_this_frame += 1;
        true
    }

    pub fn start_loaded_script_ref(
        &mut self,
        vm: &mut AnmVm,
        loaded_id: LoadedId,
        script_index: i32,
    ) {
        if self.load_script_ref(vm, loaded_id, script_index) {
            self.execute_script_inner(usize::MAX, vm);
        }
    }

    /// Executes one VM stored outside the manager (drawing helpers may use
    /// this for embedded VMs).
    pub fn draw_external_vm(&mut self, vm: &mut AnmVm, rec: &mut Recorder) {
        self.draw_vm(vm, rec);
    }

    /// Draws an object VM stored inside a stage (applies its current world
    /// position/scale through the same draw path).
    pub fn draw_stage_object_vm(&mut self, vm: &mut AnmVm, rec: &mut Recorder) {
        self.draw_vm(vm, rec);
    }

    pub fn execute_script(&mut self, slot: usize) -> i32 {
        if slot >= self.vms.len() || !self.vms[slot].used {
            return 1;
        }
        let mut vm = std::mem::take(&mut self.vms[slot].vm);
        let result = self.execute_script_inner(slot, &mut vm);
        if slot < self.vms.len() && self.vms[slot].used && self.vms[slot].vm.id == vm.id {
            self.vms[slot].vm = vm;
        } else if slot < self.vms.len() && self.vms[slot].used && self.vms[slot].vm.id == 0 {
            // Slot still owned by this script execution.
            self.vms[slot].vm = vm;
        }
        result
    }

    fn read_ins_arg(script: &[u8], off: usize, index: usize) -> u32 {
        Instruction::arg_raw(script, off, index).unwrap_or(0)
    }

    fn var_int(vm: &AnmVm, variable: i32) -> i32 {
        match variable {
            ANM_VAR_I0..=ANM_VAR_I3 => vm.int_var[(variable - ANM_VAR_I0) as usize],
            ANM_VAR_F0..=ANM_VAR_F3 => vm.float_var[(variable - ANM_VAR_F0) as usize] as i32,
            ANM_VAR_IC0 => vm.counter_var[0],
            ANM_VAR_IC1 => vm.counter_var[1],
            other => other,
        }
    }

    fn var_float(&mut self, vm: &AnmVm, variable: f32) -> f32 {
        let key = variable as i32;
        match key {
            ANM_VAR_I0..=ANM_VAR_I3 => vm.int_var[(key - ANM_VAR_I0) as usize] as f32,
            ANM_VAR_F0..=ANM_VAR_F3 => vm.float_var[(key - ANM_VAR_F0) as usize],
            ANM_VAR_IC0 => vm.counter_var[0] as f32,
            ANM_VAR_IC1 => vm.counter_var[1] as f32,
            ANM_VAR_RANDOM => {
                if vm.use_alternate_rng() {
                    // %ANM_RNG%
                    self.peek_random_f32(true)
                } else {
                    self.peek_random_f32(false)
                }
            }
            ANM_VAR_RANDOM_SIGNED => self.peek_random_f32_signed(vm.use_alternate_rng()),
            ANM_VAR_RANDOM_ANGLE => self.peek_random_f32_signed(vm.use_alternate_rng()) * fmath::PI,
            ANM_VAR_POSITION_X => vm.position.x,
            ANM_VAR_POSITION_Y => vm.position.y,
            ANM_VAR_POSITION_Z => vm.position.z,
            ANM_VAR_GLOBAL_1_X => self.background_camera_position.x,
            ANM_VAR_GLOBAL_1_Y => self.background_camera_position.y,
            ANM_VAR_GLOBAL_1_Z => self.background_camera_position.z,
            ANM_VAR_GLOBAL_2_X => self.position_491da0.x,
            ANM_VAR_GLOBAL_2_Y => self.position_491da0.y,
            ANM_VAR_GLOBAL_2_Z => self.position_491da0.z,
            _ => variable,
        }
    }

    fn peek_random_f32(&mut self, alternate: bool) -> f32 {
        if alternate {
            self.alternate_rng.next_f32()
        } else {
            self.rng.next_f32()
        }
    }

    fn peek_random_f32_signed(&mut self, alternate: bool) -> f32 {
        if alternate {
            self.alternate_rng.next_f32_signed()
        } else {
            self.rng.next_f32_signed()
        }
    }

    fn read_int_var(&mut self, vm: &AnmVm, ins: Instruction, script: &[u8], arg: usize) -> i32 {
        let raw = Self::read_ins_arg(script, ins.off, arg) as i32;
        if ins.selects_variable(arg) {
            Self::var_int(vm, raw)
        } else {
            raw
        }
    }

    fn read_float_var(&mut self, vm: &AnmVm, ins: Instruction, script: &[u8], arg: usize) -> f32 {
        let raw = Self::read_ins_arg(script, ins.off, arg);
        let value = f32::from_bits(raw);
        if ins.selects_variable(arg) {
            self.var_float(vm, value)
        } else {
            value
        }
    }

    fn read_timed_vector_float(&mut self, vm: &AnmVm, ins: Instruction, script: &[u8], arg: usize) -> f32 {
        // Target uses target[arg-2] encoded at scalarArgs[arg].
        self.read_float_var(vm, ins, script, arg)
    }

    fn int_var_dest(ins: Instruction, script: &[u8], arg: usize) -> VarDest {
        let raw = Self::read_ins_arg(script, ins.off, arg);
        if !ins.selects_variable(arg) {
            return VarDest::ScriptWord(ins.off + 8 + arg * 4);
        }
        match raw as i32 {
            ANM_VAR_I0..=ANM_VAR_I3 => VarDest::IntVar((raw as i32 - ANM_VAR_I0) as usize),
            ANM_VAR_IC0 => VarDest::Counter(0),
            ANM_VAR_IC1 => VarDest::Counter(1),
            _ => VarDest::ScriptWord(ins.off + 8 + arg * 4),
        }
    }

    fn float_var_dest(ins: Instruction, script: &[u8], arg: usize) -> VarDest {
        let raw = Self::read_ins_arg(script, ins.off, arg);
        if !ins.selects_variable(arg) {
            return VarDest::ScriptWord(ins.off + 8 + arg * 4);
        }
        match f32::from_bits(raw) as i32 {
            ANM_VAR_F0..=ANM_VAR_F3 => {
                VarDest::FloatVar((f32::from_bits(raw) as i32 - ANM_VAR_F0) as usize)
            }
            ANM_VAR_POSITION_X => VarDest::Position(0),
            ANM_VAR_POSITION_Y => VarDest::Position(1),
            ANM_VAR_POSITION_Z => VarDest::Position(2),
            _ => VarDest::ScriptWord(ins.off + 8 + arg * 4),
        }
    }

    fn write_int_var(vm: &mut AnmVm, dest: VarDest, value: i32) {
        match dest {
            VarDest::IntVar(i) => vm.int_var[i] = value,
            VarDest::Counter(i) => vm.counter_var[i] = value,
            VarDest::ScriptWord(off) => Self::write_script_word(vm, off, value as u32),
            _ => {}
        }
    }

    fn write_float_var(vm: &mut AnmVm, dest: VarDest, value: f32) {
        match dest {
            VarDest::FloatVar(i) => vm.float_var[i] = value,
            VarDest::Position(i) => match i {
                0 => vm.position.x = value,
                1 => vm.position.y = value,
                _ => vm.position.z = value,
            },
            VarDest::ScriptWord(off) => Self::write_script_word(vm, off, value.to_bits()),
            _ => {}
        }
    }

    fn write_script_word(vm: &mut AnmVm, off: usize, bits: u32) {
        if let Some(slot) = Arc::make_mut(&mut vm.script_data).get_mut(off..off + 4) {
            slot.copy_from_slice(&bits.to_le_bytes());
        }
    }

    fn start_primary_alpha_interpolation(vm: &mut AnmVm, duration: i32, mode: i32, initial: u8, final_value: u8) {
        vm.primary_alpha_interpolation.initial_tangent = 0;
        vm.primary_alpha_interpolation.final_tangent = 0;
        vm.primary_alpha_interpolation.duration = duration;
        vm.primary_alpha_interpolation.mode = mode;
        vm.primary_alpha_interpolation.initial = i32::from(initial);
        vm.primary_alpha_interpolation.final_value = i32::from(final_value);
        vm.primary_alpha_interpolation.timer.set_current(0);
    }

    fn start_secondary_alpha_interpolation(vm: &mut AnmVm, duration: i32, mode: i32, initial: u8, final_value: u8) {
        vm.secondary_alpha_interpolation.duration = duration;
        vm.secondary_alpha_interpolation.mode = mode;
        vm.secondary_alpha_interpolation.initial = i32::from(initial);
        vm.secondary_alpha_interpolation.final_value = i32::from(final_value);
        vm.secondary_alpha_interpolation.timer.set_current(0);
    }

    fn start_color_interpolation(interp: &mut ColorInterpolation, initial: Color, final_color: Color, duration: i32, mode: i32) {
        interp.duration = duration;
        interp.initial_tangent = Int3::default();
        interp.final_tangent = Int3::default();
        interp.mode = mode;
        interp.initial = Int3::new(i32::from(initial.b), i32::from(initial.g), i32::from(initial.r));
        interp.final_value = Int3::new(
            i32::from(final_color.b),
            i32::from(final_color.g),
            i32::from(final_color.r),
        );
        interp.timer.set_current(0);
    }


    fn execute_script_inner(&mut self, vm_slot: usize, vm: &mut AnmVm) -> i32 {
        if vm.current_instruction.is_none() {
            return 1;
        }
        if vm.has_flag(F_SCRIPT_DISABLED) {
            return 0;
        }
        let saved_speed = anm_game_speed();
        if vm.use_unit_speed() {
            set_anm_game_speed(1.0);
        }
        let script = vm.script_data.clone();
        let mut finished = false;
        let mut stop_early = false;
        if vm.pending_interrupt != 0 {
            if self.handle_interrupt(vm, &script) {
                stop_early = true;
            }
        }
        while !stop_early {
            let Some(off) = vm.current_instruction else {
                break;
            };
            let Some(ins) = Instruction::read(&script, off) else {
                vm.current_instruction = None;
                break;
            };
            if f32::from(ins.time) > vm.script_timer.current as f32 {
                break;
            }
            let mut jumped = false;
            let mut advanced_by_jump_continue = false;
            match ins.opcode {
                OP_END | OP_DELETE => {
                    if ins.opcode == OP_DELETE {
                        vm.set_flag(F_VISIBLE, false);
                    }
                    vm.current_instruction = None;
                    finished = true;
                }
                OP_STATIC => {
                    vm.current_instruction = None;
                    finished = true;
                }
                OP_UNIT_SPEED => {
                    let v = self.read_int_var(vm, ins, &script, 0);
                    vm.set_flag(F_USE_UNIT_SPEED, v & 1 != 0);
                }
                OP_CREATE_CHILD_88 | OP_CREATE_CHILD_90 | OP_CREATE_CHILD_91 | OP_CREATE_CHILD_92 => {
                    let script_idx = self.read_int_var(vm, ins, &script, 0);
                    let variant = match ins.opcode {
                        OP_CREATE_CHILD_88 => 0,
                        OP_CREATE_CHILD_90 => 1,
                        OP_CREATE_CHILD_91 => 2,
                        _ => 3,
                    };
                    if let Some(loaded_id) = vm.anm_file {
                        let child_id = self.create_vm(loaded_id, script_idx, vm.render_layer, variant);
                        self.attach_child(vm_slot, child_id, vm.position, vm.position_offset);
                    }
                }
                OP_SPRITE => {
                    let idx = self.read_int_var(vm, ins, &script, 0);
                    vm.set_flag(F_VISIBLE, true);
                    self.set_sprite(vm, idx);
                    vm.time_of_last_sprite_set = vm.script_timer.current;
                }
                OP_SCALE => {
                    vm.scale_x = self.read_float_var(vm, ins, &script, 0);
                    vm.scale_y = self.read_float_var(vm, ins, &script, 1);
                    vm.set_flag(F_UPDATE_SCALE, true);
                }
                OP_ALPHA1 => {
                    let v = self.read_int_var(vm, ins, &script, 0);
                    vm.primary_color.a = v as u8;
                }
                OP_COLOR1 => {
                    vm.primary_color.r = self.read_int_var(vm, ins, &script, 0) as u8;
                    vm.primary_color.g = self.read_int_var(vm, ins, &script, 1) as u8;
                    vm.primary_color.b = self.read_int_var(vm, ins, &script, 2) as u8;
                }
                OP_ALPHA2 => {
                    vm.secondary_color.a = self.read_int_var(vm, ins, &script, 0) as u8;
                }
                OP_COLOR2 => {
                    vm.secondary_color.r = self.read_int_var(vm, ins, &script, 0) as u8;
                    vm.secondary_color.g = self.read_int_var(vm, ins, &script, 1) as u8;
                    vm.secondary_color.b = self.read_int_var(vm, ins, &script, 2) as u8;
                }
                OP_JUMP => {
                    let delta = Self::read_ins_arg(&script, off, 0) as i32;
                    let time = Self::read_ins_arg(&script, off, 1) as i32;
                    vm.script_timer.set_current(time);
                    vm.current_instruction = Some(vm.beginning_of_script.wrapping_add_signed(delta as isize));
                    continue;
                }
                OP_JUMP_DEC => {
                    let dest = Self::int_var_dest(ins, &script, 0);
                    let old = Self::read_var_dest_int(vm, dest);
                    Self::write_int_var(vm, dest, old.wrapping_sub(1));
                    let value = self.read_int_var(vm, ins, &script, 0);
                    if value > 0 {
                        let delta = Self::read_ins_arg(&script, off, 1) as i32;
                        let time = Self::read_ins_arg(&script, off, 2) as i32;
                        vm.script_timer.set_current(time);
                        vm.current_instruction = Some(vm.beginning_of_script.wrapping_add_signed(delta as isize));
                        continue;
                    }
                }
                OP_FLIP_X => {
                    vm.flags ^= F_FLIP_X;
                    vm.flags |= F_UPDATE_SCALE;
                    vm.scale_x *= -1.0;
                }
                OP_FLIP_Y => {
                    vm.flags ^= F_FLIP_Y;
                    vm.flags |= F_UPDATE_SCALE;
                    vm.scale_y *= -1.0;
                }
                OP_ROTATION => {
                    vm.rotation = Float3::new(
                        self.read_float_var(vm, ins, &script, 0),
                        self.read_float_var(vm, ins, &script, 1),
                        self.read_float_var(vm, ins, &script, 2),
                    );
                    vm.set_flag(F_UPDATE_ROTATION, true);
                }
                OP_ANGULAR_VELOCITY => {
                    vm.angular_velocity = Float3::new(
                        self.read_float_var(vm, ins, &script, 0),
                        self.read_float_var(vm, ins, &script, 1),
                        self.read_float_var(vm, ins, &script, 2),
                    );
                    vm.set_flag(F_UPDATE_ROTATION, true);
                }
                OP_SCALE_GROWTH => {
                    vm.scale_growth.x = self.read_float_var(vm, ins, &script, 0);
                    vm.scale_growth.y = self.read_float_var(vm, ins, &script, 1);
                }
                OP_ALPHA1_TIME_LINEAR => {
                    let duration = self.read_int_var(vm, ins, &script, 1);
                    let final_alpha = Self::read_ins_arg(&script, off, 0) as u8;
                    Self::start_primary_alpha_interpolation(vm, duration, 0, vm.primary_color.a, final_alpha);
                }
                OP_BLEND_MODE => {
                    let v = Self::read_ins_arg(&script, off, 0);
                    vm.flags = (vm.flags & !(3 << F_BLEND_SHIFT)) | ((v & 3) << F_BLEND_SHIFT);
                }
                OP_POSITION => {
                    let pos = Float3::new(
                        self.read_float_var(vm, ins, &script, 0),
                        self.read_float_var(vm, ins, &script, 1),
                        self.read_float_var(vm, ins, &script, 2),
                    );
                    if !vm.use_alternate_position() {
                        vm.position = pos;
                    } else {
                        vm.alternate_position = pos;
                    }
                }
                OP_NOP | OP_INTERRUPT_LABEL => {}
                OP_WAIT => {
                    let v = self.read_int_var(vm, ins, &script, 0);
                    vm.script_timer.decrement(v);
                }
                OP_STOP_HIDE | OP_STOP => {
                    if ins.opcode == OP_STOP_HIDE {
                        vm.set_flag(F_VISIBLE, false);
                    }
                    if vm.pending_interrupt == 0 {
                        vm.set_flag(F_STOPPED, true);
                        vm.script_timer.add(-1.0);
                        stop_early = true;
                    } else if self.handle_interrupt(vm, &script) {
                        stop_early = true;
                    } else {
                        advanced_by_jump_continue = true;
                    }
                }
                OP_RETURN => {
                    vm.script_timer = vm.interrupt_return_timer;
                    if let Some(ret) = vm.interrupt_return_instruction {
                        vm.current_instruction = Some(ret);
                        advanced_by_jump_continue = true;
                    } else {
                        vm.current_instruction = None;
                        break;
                    }
                }
                OP_VISIBLE => {
                    let v = Self::read_ins_arg(&script, off, 0);
                    vm.set_flag(F_VISIBLE, v & 1 != 0);
                }
                OP_RENDER_STATE => {
                    // One payload dword holds two native u16 fields:
                    // stateA at +0x08 (low word), stateB at +0x0A (high word).
                    let raw = Self::read_ins_arg(&script, off, 0);
                    let a = (raw & 0xffff) as u16;
                    let b = (raw >> 16) as u16;
                    vm.flags = (vm.flags & !(3 << F_RENDER_STATE_A_SHIFT))
                        | (u32::from(a & 3) << F_RENDER_STATE_A_SHIFT);
                    vm.flags = (vm.flags & !(3 << F_RENDER_STATE_B_SHIFT))
                        | (u32::from(b & 3) << F_RENDER_STATE_B_SHIFT);
                }
                OP_U_SCROLL => {
                    vm.uv_scroll_velocity_x = self.read_float_var(vm, ins, &script, 0);
                }
                OP_V_SCROLL => {
                    vm.uv_scroll_velocity_y = self.read_float_var(vm, ins, &script, 0);
                }
                OP_Z_WRITE_DISABLE => {
                    let v = Self::read_ins_arg(&script, off, 0);
                    vm.set_flag(F_ZWRITE_DISABLED, v & 1 != 0);
                }
                OP_FLAG13 => {
                    let v = Self::read_ins_arg(&script, off, 0);
                    vm.set_flag(F_FLAG13, v & 1 != 0);
                }
                OP_POINT_TEXTURE_FILTER => {
                    let v = Self::read_ins_arg(&script, off, 0);
                    vm.set_flag(F_USE_POINT_TEXTURE_FILTER, v & 1 != 0);
                }
                OP_POSITION_TIME => {
                    let duration = self.read_int_var(vm, ins, &script, 0);
                    let mode = Self::read_ins_arg(&script, off, 1) as i32;
                    let initial = if !vm.use_alternate_position() {
                        vm.position
                    } else {
                        vm.alternate_position
                    };
                    let final_value = Float3::new(
                        self.read_timed_vector_float(vm, ins, &script, 2),
                        self.read_timed_vector_float(vm, ins, &script, 3),
                        self.read_timed_vector_float(vm, ins, &script, 4),
                    );
                    vm.position_interpolation.duration = duration;
                    vm.position_interpolation.initial_tangent = Float3::ZERO;
                    vm.position_interpolation.final_tangent = Float3::ZERO;
                    vm.position_interpolation.mode = mode;
                    vm.position_interpolation.initial = initial;
                    vm.position_interpolation.final_value = final_value;
                    vm.position_interpolation.reset_timer();
                }
                OP_COLOR1_TIME => {
                    let initial = vm.primary_color;
                    let final_color = Color::new(
                        self.read_int_var(vm, ins, &script, 2) as u8,
                        self.read_int_var(vm, ins, &script, 3) as u8,
                        self.read_int_var(vm, ins, &script, 4) as u8,
                        initial.a,
                    );
                    let duration = self.read_int_var(vm, ins, &script, 0);
                    let mode = script.get(off + 12).copied().unwrap_or(0) as i32;
                    Self::start_color_interpolation(
                        &mut vm.primary_color_interpolation,
                        initial,
                        final_color,
                        duration,
                        mode,
                    );
                }
                OP_ALPHA1_TIME => {
                    let duration = self.read_int_var(vm, ins, &script, 0);
                    let mode = script.get(off + 12).copied().unwrap_or(0) as i32;
                    let final_alpha = self.read_int_var(vm, ins, &script, 2) as u8;
                    Self::start_primary_alpha_interpolation(vm, duration, mode, vm.primary_color.a, final_alpha);
                }
                OP_COLOR2_TIME => {
                    let initial = vm.secondary_color;
                    let final_color = Color::new(
                        self.read_int_var(vm, ins, &script, 2) as u8,
                        self.read_int_var(vm, ins, &script, 3) as u8,
                        self.read_int_var(vm, ins, &script, 4) as u8,
                        initial.a,
                    );
                    let duration = self.read_int_var(vm, ins, &script, 0);
                    let mode = script.get(off + 12).copied().unwrap_or(0) as i32;
                    Self::start_color_interpolation(
                        &mut vm.secondary_color_interpolation,
                        initial,
                        final_color,
                        duration,
                        mode,
                    );
                }
                OP_ALPHA2_TIME => {
                    let duration = self.read_int_var(vm, ins, &script, 0);
                    let mode = script.get(off + 12).copied().unwrap_or(0) as i32;
                    let final_alpha = self.read_int_var(vm, ins, &script, 2) as u8;
                    Self::start_secondary_alpha_interpolation(vm, duration, mode, vm.secondary_color.a, final_alpha);
                }
                OP_ROTATION_TIME => {
                    let duration = self.read_int_var(vm, ins, &script, 0);
                    let mode = Self::read_ins_arg(&script, off, 1) as i32;
                    let final_rotation = Float3::new(
                        self.read_timed_vector_float(vm, ins, &script, 2),
                        self.read_timed_vector_float(vm, ins, &script, 3),
                        self.read_timed_vector_float(vm, ins, &script, 4),
                    );
                    vm.rotation_interpolation.duration = duration;
                    vm.rotation_interpolation.initial_tangent = Float3::ZERO;
                    vm.rotation_interpolation.final_tangent = Float3::ZERO;
                    vm.rotation_interpolation.mode = mode;
                    vm.rotation_interpolation.initial = vm.rotation;
                    vm.rotation_interpolation.final_value = final_rotation;
                    vm.rotation_interpolation.reset_timer();
                    vm.set_flag(F_UPDATE_ROTATION, true);
                }
                OP_SCALE_TIME => {
                    let duration = self.read_int_var(vm, ins, &script, 0);
                    let mode = script.get(off + 12).copied().unwrap_or(0) as i32;
                    let final_scale = Float2::new(
                        self.read_float_var(vm, ins, &script, 2),
                        self.read_float_var(vm, ins, &script, 3),
                    );
                    vm.scale_interpolation.duration = duration;
                    vm.scale_interpolation.mode = mode;
                    vm.scale_interpolation.initial = Float2::new(vm.scale_x, vm.scale_y);
                    vm.scale_interpolation.final_value = final_scale;
                    vm.scale_interpolation.timer.set_current(0);
                    vm.set_flag(F_UPDATE_SCALE, true);
                }
                OP_RENDER_MODE => {
                    let mode = Self::read_ins_arg(&script, off, 0) & 0xf;
                    vm.set_render_mode(mode);
                    if mode == 10 {
                        vm.initialize_pulsing_radial_trail(&mut self.rng);
                    }
                }
                OP_COMMIT_POSITION => {
                    vm.position = vm.position_offset;
                    vm.position_offset = Float3::ZERO;
                }
                OP_ALLOC_VERTICES => {
                    let count = self.read_int_var(vm, ins, &script, 0);
                    vm.set_render_mode(9);
                    let pairs = count.max(0) as usize;
                    vm.generated_vertex_count = count;
                    vm.generated_vertices = vec![Vertex::screen(0.0, 0.0, 0.0, 0.0, 0.0, [255; 4]); pairs * 2];
                }
                OP_I_SET => {
                    let value = self.read_int_var(vm, ins, &script, 1);
                    let dest = Self::int_var_dest(ins, &script, 0);
                    Self::write_int_var(vm, dest, value);
                }
                OP_F_SET => {
                    let value = self.read_float_var(vm, ins, &script, 1);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, value);
                }
                OP_I_SET_ADD => {
                    let a = self.read_int_var(vm, ins, &script, 1);
                    let b = self.read_int_var(vm, ins, &script, 2);
                    let dest = Self::int_var_dest(ins, &script, 0);
                    Self::write_int_var(vm, dest, a.wrapping_add(b));
                }
                OP_F_SET_ADD => {
                    let a = self.read_float_var(vm, ins, &script, 1);
                    let b = self.read_float_var(vm, ins, &script, 2);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, a + b);
                }
                OP_I_SET_SUB => {
                    let a = self.read_int_var(vm, ins, &script, 1);
                    let b = self.read_int_var(vm, ins, &script, 2);
                    let dest = Self::int_var_dest(ins, &script, 0);
                    Self::write_int_var(vm, dest, a.wrapping_sub(b));
                }
                OP_F_SET_SUB => {
                    let a = self.read_float_var(vm, ins, &script, 1);
                    let b = self.read_float_var(vm, ins, &script, 2);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, a - b);
                }
                OP_I_SET_MUL => {
                    let a = self.read_int_var(vm, ins, &script, 1);
                    let b = self.read_int_var(vm, ins, &script, 2);
                    let dest = Self::int_var_dest(ins, &script, 0);
                    Self::write_int_var(vm, dest, a.wrapping_mul(b));
                }
                OP_F_SET_MUL => {
                    let a = self.read_float_var(vm, ins, &script, 1);
                    let b = self.read_float_var(vm, ins, &script, 2);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, a * b);
                }
                OP_I_SET_DIV => {
                    let a = self.read_int_var(vm, ins, &script, 1);
                    let b = self.read_int_var(vm, ins, &script, 2);
                    let dest = Self::int_var_dest(ins, &script, 0);
                    Self::write_int_var(vm, dest, a.checked_div(b).unwrap_or(0));
                }
                OP_F_SET_DIV => {
                    let a = self.read_float_var(vm, ins, &script, 1);
                    let b = self.read_float_var(vm, ins, &script, 2);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, a / b);
                }
                OP_I_SET_MOD => {
                    let a = self.read_int_var(vm, ins, &script, 1);
                    let b = self.read_int_var(vm, ins, &script, 2);
                    let dest = Self::int_var_dest(ins, &script, 0);
                    Self::write_int_var(vm, dest, a.checked_rem(b).unwrap_or(0));
                }
                OP_F_SET_MOD => {
                    let a = self.read_float_var(vm, ins, &script, 1);
                    let b = self.read_float_var(vm, ins, &script, 2);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, fmath::fmod_f(a, b));
                }
                OP_I_ADD => {
                    let dest = Self::int_var_dest(ins, &script, 0);
                    let old = Self::read_var_dest_int(vm, dest);
                    let b = self.read_int_var(vm, ins, &script, 1);
                    Self::write_int_var(vm, dest, old.wrapping_add(b));
                }
                OP_F_ADD => {
                    let dest = Self::float_var_dest(ins, &script, 0);
                    let old = Self::read_var_dest_float(vm, dest);
                    let b = self.read_float_var(vm, ins, &script, 1);
                    Self::write_float_var(vm, dest, old + b);
                }
                OP_I_SUB => {
                    let dest = Self::int_var_dest(ins, &script, 0);
                    let old = Self::read_var_dest_int(vm, dest);
                    let b = self.read_int_var(vm, ins, &script, 1);
                    Self::write_int_var(vm, dest, old.wrapping_sub(b));
                }
                OP_F_SUB => {
                    let dest = Self::float_var_dest(ins, &script, 0);
                    let old = Self::read_var_dest_float(vm, dest);
                    let b = self.read_float_var(vm, ins, &script, 1);
                    Self::write_float_var(vm, dest, old - b);
                }
                OP_I_MUL => {
                    let dest = Self::int_var_dest(ins, &script, 0);
                    let old = Self::read_var_dest_int(vm, dest);
                    let b = self.read_int_var(vm, ins, &script, 1);
                    Self::write_int_var(vm, dest, old.wrapping_mul(b));
                }
                OP_F_MUL => {
                    let dest = Self::float_var_dest(ins, &script, 0);
                    let old = Self::read_var_dest_float(vm, dest);
                    let b = self.read_float_var(vm, ins, &script, 1);
                    Self::write_float_var(vm, dest, old * b);
                }
                OP_I_DIV => {
                    let dest = Self::int_var_dest(ins, &script, 0);
                    let old = Self::read_var_dest_int(vm, dest);
                    let b = self.read_int_var(vm, ins, &script, 1);
                    Self::write_int_var(vm, dest, old.checked_div(b).unwrap_or(0));
                }
                OP_F_DIV => {
                    let dest = Self::float_var_dest(ins, &script, 0);
                    let old = Self::read_var_dest_float(vm, dest);
                    let b = self.read_float_var(vm, ins, &script, 1);
                    Self::write_float_var(vm, dest, old / b);
                }
                OP_I_MOD => {
                    let dest = Self::int_var_dest(ins, &script, 0);
                    let old = Self::read_var_dest_int(vm, dest);
                    let b = self.read_int_var(vm, ins, &script, 1);
                    Self::write_int_var(vm, dest, old.checked_rem(b).unwrap_or(0));
                }
                OP_F_MOD => {
                    let a = self.read_float_var(vm, ins, &script, 0);
                    let b = self.read_float_var(vm, ins, &script, 1);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, fmath::fmod_f(a, b));
                }
                OP_I_SET_RANDOM => {
                    let range = self.read_int_var(vm, ins, &script, 1) as u32;
                    let value = if vm.use_alternate_rng() {
                        self.alternate_rng.anm_u32_in_range(range) as i32
                    } else {
                        self.rng.anm_u32_in_range(range) as i32
                    };
                    let dest = Self::int_var_dest(ins, &script, 0);
                    Self::write_int_var(vm, dest, value);
                }
                OP_F_SET_RANDOM => {
                    let range = self.read_float_var(vm, ins, &script, 1);
                    let random = if vm.use_alternate_rng() {
                        self.alternate_rng.next_f32()
                    } else {
                        self.rng.next_f32()
                    };
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, range * random);
                }
                OP_F_SIN => {
                    let v = self.read_float_var(vm, ins, &script, 1);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, fmath::sin_f(v));
                }
                OP_F_COS => {
                    let v = self.read_float_var(vm, ins, &script, 1);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, fmath::cos_f(v));
                }
                OP_F_TAN => {
                    let v = self.read_float_var(vm, ins, &script, 1);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, fmath::tan_f(v));
                }
                OP_F_ACOS => {
                    let v = self.read_float_var(vm, ins, &script, 1);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, fmath::acos_f(v));
                }
                OP_F_ATAN => {
                    let v = self.read_float_var(vm, ins, &script, 1);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, fmath::atan_f(v));
                }
                OP_NORMALIZE_ANGLE => {
                    let v = self.read_float_var(vm, ins, &script, 0);
                    let dest = Self::float_var_dest(ins, &script, 0);
                    Self::write_float_var(vm, dest, fmath::add_normalize_angle(v, 0.0));
                }
                OP_FLAG28 => {
                    let v = Self::read_ins_arg(&script, off, 0);
                    vm.set_flag(F_FLAG28, v & 1 != 0);
                }
                OP_RENDER_LAYER => {
                    vm.render_layer = u32::from(Self::read_ins_arg(&script, off, 0) as u8);
                }
                OP_USE_SECONDARY_COLOR => {
                    let v = Self::read_ins_arg(&script, off, 0);
                    vm.set_flag(F_USE_SECONDARY_COLOR, v & 1 != 0);
                }
                OP_FLAG27 => {
                    let v = Self::read_ins_arg(&script, off, 0);
                    vm.set_flag(F_FLAG27, v & 1 != 0);
                }
                OP_ALTERNATE_RNG => {
                    let v = Self::read_ins_arg(&script, off, 0);
                    vm.set_flag(F_USE_ALTERNATE_RNG, v & 1 != 0);
                }
                OP_I_JUMP_EQ | OP_I_JUMP_NE | OP_I_JUMP_LT | OP_I_JUMP_LE
                | OP_I_JUMP_GT | OP_I_JUMP_GE => {
                    let a = self.read_int_var(vm, ins, &script, 0);
                    let b = self.read_int_var(vm, ins, &script, 1);
                    let take = match ins.opcode {
                        OP_I_JUMP_EQ => a == b,
                        OP_I_JUMP_NE => a != b,
                        OP_I_JUMP_LT => a < b,
                        OP_I_JUMP_LE => a <= b,
                        OP_I_JUMP_GT => a > b,
                        _ => a >= b,
                    };
                    if take {
                        let delta = Self::read_ins_arg(&script, off, 2) as i32;
                        let time = Self::read_ins_arg(&script, off, 3) as i32;
                        vm.script_timer.set_current(time);
                        vm.current_instruction = Some(vm.beginning_of_script.wrapping_add_signed(delta as isize));
                        jumped = true;
                    }
                }
                OP_F_JUMP_EQ | OP_F_JUMP_NE | OP_F_JUMP_LT | OP_F_JUMP_LE
                | OP_F_JUMP_GT | OP_F_JUMP_GE => {
                    let a = self.read_float_var(vm, ins, &script, 0);
                    let b = self.read_float_var(vm, ins, &script, 1);
                    let take = match ins.opcode {
                        OP_F_JUMP_EQ => a == b,
                        OP_F_JUMP_NE => a != b,
                        OP_F_JUMP_LT => a < b,
                        OP_F_JUMP_LE => a <= b,
                        OP_F_JUMP_GT => a > b,
                        _ => a >= b,
                    };
                    if take {
                        let delta = Self::read_ins_arg(&script, off, 2) as i32;
                        let time = Self::read_ins_arg(&script, off, 3) as i32;
                        vm.script_timer.set_current(time);
                        vm.current_instruction = Some(vm.beginning_of_script.wrapping_add_signed(delta as isize));
                        jumped = true;
                    }
                }
                _ => {}
            }
            if finished || stop_early {
                break;
            }
            if jumped || advanced_by_jump_continue {
                if advanced_by_jump_continue && vm.current_instruction.is_none() {
                    break;
                }
                continue;
            }
            let next = off.wrapping_add(usize::from(ins.size));
            vm.current_instruction = Some(next);
        }

        if finished {
            set_anm_game_speed(saved_speed);
            return 1;
        }
        self.post_script_update(vm);
        vm.script_timer.tick();
        set_anm_game_speed(saved_speed);
        0
    }

    fn read_var_dest_int(vm: &AnmVm, dest: VarDest) -> i32 {
        match dest {
            VarDest::IntVar(i) => vm.int_var[i],
            VarDest::Counter(i) => vm.counter_var[i],
            VarDest::ScriptWord(off) => vm
                .script_data
                .get(off..off + 4)
                .and_then(|b| b.try_into().ok())
                .map_or(0, i32::from_le_bytes),
            _ => 0,
        }
    }

    fn read_var_dest_float(vm: &AnmVm, dest: VarDest) -> f32 {
        match dest {
            VarDest::FloatVar(i) => vm.float_var[i],
            VarDest::Position(i) => match i {
                0 => vm.position.x,
                1 => vm.position.y,
                _ => vm.position.z,
            },
            VarDest::ScriptWord(off) => vm
                .script_data
                .get(off..off + 4)
                .and_then(|b| b.try_into().ok())
                .map_or(0.0, |b| f32::from_bits(u32::from_le_bytes(b))),
            _ => 0.0,
        }
    }

    /// Returns true when execution must stop at the script-stop point.
    fn handle_interrupt(&mut self, vm: &mut AnmVm, script: &[u8]) -> bool {
        let mut cursor = vm.beginning_of_script;
        let mut fallback: Option<usize> = None;
        loop {
            let Some(ins) = Instruction::read(script, cursor) else {
                vm.pending_interrupt = 0;
                vm.set_flag(F_STOPPED, true);
                vm.script_timer.add(-1.0);
                return true;
            };
            if ins.opcode == OP_INTERRUPT_LABEL {
                let label = Instruction::arg_i32(script, cursor, 0).unwrap_or(0);
                if i32::from(vm.pending_interrupt) == label {
                    break;
                }
                if label == -1 {
                    fallback = Some(cursor);
                }
            }
            if ins.opcode == OP_END {
                break;
            }
            if ins.size == 0 {
                break;
            }
            cursor = cursor.wrapping_add(usize::from(ins.size));
        }
        vm.pending_interrupt = 0;
        vm.set_flag(F_STOPPED, false);
        let Some(found) = Instruction::read(script, cursor) else {
            return true;
        };
        if found.opcode != OP_INTERRUPT_LABEL {
            let Some(fb) = fallback else {
                vm.script_timer.add(-1.0);
                return true;
            };
            cursor = fb;
        }
        vm.interrupt_return_timer = vm.script_timer;
        vm.interrupt_return_instruction = vm.current_instruction;
        let Some(label_ins) = Instruction::read(script, cursor) else {
            return true;
        };
        vm.script_timer.set_current(i32::from(label_ins.time));
        vm.current_instruction = Some(cursor.wrapping_add(usize::from(label_ins.size)));
        vm.set_flag(F_VISIBLE, true);
        false
    }

    fn post_script_update(&mut self, vm: &mut AnmVm) {
        let g = anm_game_speed();
        if vm.angular_velocity.x != 0.0 {
            vm.rotation.x = fmath::add_normalize_angle(vm.rotation.x, g * vm.angular_velocity.x);
            vm.set_flag(F_UPDATE_ROTATION, true);
        }
        if vm.angular_velocity.y != 0.0 {
            vm.rotation.y = fmath::add_normalize_angle(vm.rotation.y, g * vm.angular_velocity.y);
            vm.set_flag(F_UPDATE_ROTATION, true);
        }
        if vm.angular_velocity.z != 0.0 {
            vm.rotation.z = fmath::add_normalize_angle(vm.rotation.z, g * vm.angular_velocity.z);
            vm.set_flag(F_UPDATE_ROTATION, true);
        }
        if vm.scale_growth.y != 0.0 {
            vm.scale_y += g * vm.scale_growth.y;
            vm.set_flag(F_UPDATE_SCALE, true);
        }
        if vm.scale_growth.x != 0.0 {
            vm.scale_x += g * vm.scale_growth.x;
            vm.set_flag(F_UPDATE_SCALE, true);
            vm.set_flag(F_UPDATE_ROTATION, true);
        }
        vm.uv_scroll_x += g * vm.uv_scroll_velocity_x;
        if vm.uv_scroll_x >= 1.0 {
            vm.uv_scroll_x -= 1.0;
        } else if vm.uv_scroll_x < 0.0 {
            vm.uv_scroll_x += 1.0;
        }
        vm.uv_scroll_y += g * vm.uv_scroll_velocity_y;
        if vm.uv_scroll_y >= 1.0 {
            vm.uv_scroll_y -= 1.0;
        } else if vm.uv_scroll_y < 0.0 {
            vm.uv_scroll_y += 1.0;
        }
        if vm.flag13() {
            vm.position_offset += self.position_offset_delta * g;
        }
        if vm.position_interpolation.duration != 0 {
            let value = vm.position_interpolation.evaluate();
            if !vm.use_alternate_position() {
                vm.position = value;
            } else {
                vm.alternate_position = value;
            }
        }
        if vm.primary_color_interpolation.duration != 0 {
            let value = vm.primary_color_interpolation.evaluate();
            vm.primary_color.r = value.z as u8;
            vm.primary_color.g = value.y as u8;
            vm.primary_color.b = value.x as u8;
        }
        if vm.primary_alpha_interpolation.duration != 0 {
            vm.primary_color.a = vm.primary_alpha_interpolation.evaluate() as u8;
        }
        if vm.scale_interpolation.duration != 0 {
            let value = vm.scale_interpolation.evaluate();
            vm.scale_x = value.x;
            vm.scale_y = value.y;
            vm.set_flag(F_UPDATE_SCALE, true);
        }
        if vm.rotation_interpolation.duration != 0 {
            vm.rotation = vm.rotation_interpolation.evaluate();
            vm.set_flag(F_UPDATE_ROTATION, true);
        }
        if vm.secondary_color_interpolation.duration != 0 {
            let value = vm.secondary_color_interpolation.evaluate();
            vm.secondary_color.r = value.z as u8;
            vm.secondary_color.g = value.y as u8;
            vm.secondary_color.b = value.x as u8;
        }
        if vm.secondary_alpha_interpolation.duration != 0 {
            vm.secondary_color.a = vm.secondary_alpha_interpolation.evaluate() as u8;
        }
        if vm.render_mode() == 9 && vm.generated_vertex_count > 1 {
            // Generated vertex ring (render mode 9), matching the native
            // `vertexCount = intVar0` loop and duplicated closing pair.
            let vertex_count = vm.generated_vertex_count;
            let count = vertex_count.wrapping_sub(1);
            if count > 0 {
                let angle_step = fmath::TWO_PI / count as f32;
                let texture_step = vm.int_var[1] as f32 / count as f32;
                let mut texture_v = 0.0;
                let mut angle = vm.rotation.z;
                if let Some(sprite) = vm.loaded_sprite {
                    let radius0 = vm.scale_x * 0.5 + vm.scale_y;
                    let radius1 = vm.scale_y - vm.scale_x * 0.5;
                    let translation =
                        Float3::new(vm.position.x + vm.position_offset.x, vm.position.y + vm.position_offset.y, vm.position.z + vm.position_offset.z);
                    let color = vm.primary_color.to_bgra_bytes();
                    for i in 0..count as usize {
                        let (sin, cos) = (fmath::sin_f(angle), fmath::cos_f(angle));
                        let x0 = cos * radius0 + translation.x;
                        let y0 = sin * radius0 + translation.y;
                        let x1 = cos * radius1 + translation.x;
                        let y1 = sin * radius1 + translation.y;
                        if let Some(pair) = vm.generated_vertices.get_mut(i * 2..i * 2 + 2) {
                            pair[0] = Vertex::screen(
                                x0,
                                y0,
                                translation.z,
                                sprite.u_start + vm.uv_scroll_x,
                                texture_v + vm.uv_scroll_y,
                                color,
                            );
                            pair[1] = Vertex::screen(
                                x1,
                                y1,
                                translation.z,
                                sprite.u_end + vm.uv_scroll_x,
                                texture_v + vm.uv_scroll_y,
                                color,
                            );
                        }
                        texture_v += texture_step;
                        angle = fmath::add_normalize_angle(angle, angle_step);
                    }
                    // The original closes the strip by copying pair 0 into
                    // the final pair, overwriting both V coordinates with the
                    // accumulated end V.
                    let last = count as usize * 2;
                    if let (Some(mut first0), Some(mut first1)) = (
                        vm.generated_vertices.first().copied(),
                        vm.generated_vertices.get(1).copied(),
                    ) {
                        let end_v = texture_v + vm.uv_scroll_y;
                        first0.uv[1] = end_v;
                        first1.uv[1] = end_v;
                        if let Some(pair) = vm.generated_vertices.get_mut(last..last + 2) {
                            pair[0] = first0;
                            pair[1] = first1;
                        }
                    }
                }
            }
        }
    }

    pub fn update_primary(&mut self) {
        self.scripts_started_this_frame = 0;
        for layer in &mut self.draw_layers {
            layer.clear();
        }
        self.vms_processed_this_frame = 0;
        let order = self.primary_order.clone();
        for slot in order {
            if slot >= self.vms.len() || !self.vms[slot].used {
                continue;
            }
            if self.vms[slot].vm.flags & F_DELETION_PENDING != 0 {
                self.remove_vm(slot);
                continue;
            }
            let callback = self.vms[slot].vm.position_callback;
            if callback.is_some() {
                self.run_vm_callback(slot);
            }
            let result = self.execute_script(slot);
            if result != 0 {
                self.remove_vm(slot);
            } else if slot < self.vms.len() && self.vms[slot].used {
                let layer = self.vms[slot].vm.render_layer as usize;
                if layer < self.draw_layers.len() {
                    self.draw_layers[layer].push(slot);
                } else {
                    self.draw_layers[19].push(slot);
                }
            }
            self.vms_processed_this_frame += 1;
        }
    }

    pub fn update_secondary(&mut self) {
        if let Some(layer19) = self.draw_layers.get_mut(19) {
            layer19.clear();
        }
        self.vms_processed_this_frame = 0;
        let order = self.secondary_order.clone();
        for slot in order {
            if slot >= self.vms.len() || !self.vms[slot].used {
                continue;
            }
            if self.vms[slot].vm.flags & F_DELETION_PENDING != 0 {
                self.remove_vm(slot);
                continue;
            }
            let callback = self.vms[slot].vm.position_callback;
            if callback.is_some() {
                self.run_vm_callback(slot);
            }
            let result = self.execute_script(slot);
            if result != 0 {
                self.remove_vm(slot);
            } else if slot < self.vms.len() && self.vms[slot].used {
                self.draw_layers[19].push(slot);
            }
            self.vms_processed_this_frame += 1;
        }
    }

    fn run_vm_callback(&mut self, slot: usize) {
        let Some(callback) = self.vms.get(slot).and_then(|s| s.vm.position_callback) else {
            return;
        };
        if callback == VmCallback::PulsingRadialTrailUpdate {
            if let Some(slot) = self.vms.get_mut(slot) {
                slot.vm.update_pulsing_radial_trail();
            }
        }
    }

    pub fn draw_layer(&mut self, layer: usize, rec: &mut Recorder) {
        // Original registered layer callbacks: layer 14 clears the screen
        // shake; layers 15/16/19 install the full-screen UI camera/viewport
        // (cameraRecords[1]) instead of the stage's playfield camera.
        if layer == 14 {
            self.screen_shake_x = 0.0;
            self.screen_shake_y = 0.0;
        } else if matches!(layer, 15 | 16 | 19) {
            self.active_camera = None;
        }
        let Some(slots) = self.draw_layers.get(layer).cloned() else {
            return;
        };
        for slot in slots {
            if slot >= self.vms.len() || !self.vms[slot].used {
                continue;
            }
            if self.vms[slot].vm.flags & F_DELETION_PENDING != 0 {
                continue;
            }
            let draw_cb = self.vms[slot].vm.draw_callback;
            if draw_cb == Some(VmCallback::PulsingRadialTrailDraw) {
                self.draw_generated_fan(slot, rec);
                continue;
            }
            self.draw_vm_slot(slot, rec);
        }
    }

    fn draw_generated_fan(&self, slot: usize, rec: &mut Recorder) {
        let vm = &self.vms[slot].vm;
        let Some(sprite) = vm.loaded_sprite else {
            return;
        };
        let Some(trail) = vm.trail.as_ref() else {
            return;
        };
        let vertex = |v: &TrailVertex| {
            Vertex::screen(
                v.position.x,
                v.position.y,
                v.position.z,
                v.uv[0],
                v.uv[1],
                v.color.to_bgra_bytes(),
            )
        };
        let center = vertex(&trail.vertices[0]);
        let blend = if vm.blend_mode() == 0 {
            Blend::Alpha
        } else {
            Blend::Add
        };
        // 33-vertex triangle fan = 31 triangles sharing the centre vertex;
        // the closing vertex 32 duplicates rim vertex 1.
        for i in 1..32usize {
            let a = vertex(&trail.vertices[i]);
            let b = vertex(&trail.vertices[i + 1]);
            rec.draw_quad(
                Some(sprite.texture),
                [center, a, b, b],
                blend,
                vm.use_point_filter(),
            );
        }
    }

    pub fn draw_vm_slot(&mut self, slot: usize, rec: &mut Recorder) {
        if slot >= self.vms.len() || !self.vms[slot].used {
            return;
        }
        let mut vm = std::mem::take(&mut self.vms[slot].vm);
        self.draw_vm(&mut vm, rec);
        if slot < self.vms.len() && self.vms[slot].used {
            self.vms[slot].vm = vm;
        }
    }

    fn draw_vm_text_overlay(&self, vm: &AnmVm, rec: &mut Recorder) {
        let Some(text) = vm.drawn_text.as_deref() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let cx = vm.position.x
            + vm.position_offset.x
            + vm.alternate_position.x
            + self.screen_shake_x;
        let cy = vm.position.y
            + vm.position_offset.y
            + vm.alternate_position.y
            + self.screen_shake_y;
        let scale = vm.scale_y.max(0.01);
        let glyph_w = if vm.glyph_width == 0 {
            16.0
        } else {
            f32::from(vm.glyph_width)
        };
        let width = text.chars().count() as f32 * glyph_w * vm.scale_x;
        let x = match vm.drawn_text_align {
            1 => cx,
            2 => cx - width,
            _ => cx - width * 0.5,
        };
        let y = cy - 8.0 * vm.scale_y;
        let raw = vm.drawn_text_color;
        let rgb = raw & 0x00ff_ffff;
        let alpha = if raw >> 24 == 0 { 0xff } else { raw >> 24 };
        let env_alpha = u32::from(vm.primary_color.a);
        let alpha = (alpha * env_alpha / 255).min(255);
        let color = Color::from_argb((alpha << 24) | rgb);
        rec.draw_text(x, y, text.to_owned(), color.to_bgra_bytes(), scale);
    }

    pub fn draw_vm(&mut self, vm: &mut AnmVm, rec: &mut Recorder) {
        if !vm.visible() || !vm.draw_enabled() {
            return;
        }
        if vm.primary_color.a == 0 {
            return;
        }
        self.draw_vm_text_overlay(vm, rec);
        if vm.loaded_sprite.is_none() {
            return;
        }
        match vm.render_mode() {
            0 => self.draw_no_rotation(vm, rec, true),
            2 => self.draw_no_rotation(vm, rec, false),
            1 | 3 => self.draw_2d(vm, rec),
            4 => self.draw_camera_facing_quad(vm, rec),
            6 => self.draw_mode6(vm, rec),
            5 => self.draw_projected_3d_quad(vm, rec),
            7 => self.draw_mode7(vm, rec),
            8 => self.draw_3d(vm, rec),
            9 => self.draw_generated_vertices(vm, rec),
            _ => {}
        }
    }

    fn draw_generated_vertices(&self, vm: &AnmVm, rec: &mut Recorder) {
        let Some(sprite) = vm.loaded_sprite else {
            return;
        };
        let count = vm.generated_vertex_count.max(0) as usize;
        for i in 0..count.saturating_sub(1) {
            let Some(a) = vm.generated_vertices.get(i * 2) else {
                break;
            };
            let Some(b) = vm.generated_vertices.get(i * 2 + 1) else {
                break;
            };
            let Some(c) = vm.generated_vertices.get((i + 1) * 2) else {
                break;
            };
            let Some(d) = vm.generated_vertices.get((i + 1) * 2 + 1) else {
                break;
            };
            rec.draw_quad(
                Some(sprite.texture),
                [*a, *b, *c, *d],
                if vm.blend_mode() == 0 {
                    Blend::Alpha
                } else {
                    Blend::Add
                },
                vm.use_point_filter(),
            );
        }
    }

    fn resolve_color(&self, vm: &AnmVm) -> Color {
        let mut color = if vm.use_secondary_color() {
            vm.secondary_color
        } else {
            vm.primary_color
        };
        if let Some(mix) = self.mix_color {
            color = color.mix(mix);
        }
        color
    }

    fn draw_inner(&self, vm: &AnmVm, quad: [Float3; 4], rec: &mut Recorder, round: bool) {
        self.draw_inner_with_colors(vm, quad, rec, round, None, None);
    }

    /// `AnmRenderManagerView::DrawInner` (0x442670): the optional colours
    /// stand in for the `flags & 2` branch of render modes 6 and 7, which
    /// precompute per-vertex vertex colours and ask DrawInner to preserve them.
    /// Optional per-vertex fog factors implement the D3D9 linear vertex fog
    /// enabled for render mode 8 by `StageDrawInstances`.
    fn draw_inner_with_colors(
        &self,
        vm: &AnmVm,
        quad: [Float3; 4],
        rec: &mut Recorder,
        round: bool,
        colors: Option<[Color; 4]>,
        fog_factors: Option<[f32; 4]>,
    ) {
        let Some(sprite) = vm.loaded_sprite else {
            return;
        };
        let mut xs = [0.0f32; 4];
        let mut ys = [0.0f32; 4];
        let mut zs = [0.0f32; 4];
        for i in 0..4 {
            xs[i] = quad[i].x + self.screen_shake_x;
            ys[i] = quad[i].y + self.screen_shake_y;
            zs[i] = quad[i].z;
        }
        if round {
            let max_x = fmath::floor_f(xs[0] + 0.5) - 0.5;
            let min_x = fmath::floor_f(xs[1] + 0.5) - 0.5;
            let max_y = fmath::floor_f(ys[0] + 0.5) - 0.5;
            let min_y = fmath::floor_f(ys[2] + 0.5) - 0.5;
            ys[2] = min_y;
            ys[3] = min_y;
            ys[0] = max_y;
            ys[1] = max_y;
            xs[1] = min_x;
            xs[3] = min_x;
            xs[0] = max_x;
            xs[2] = max_x;
        }
        let mut max_x = xs[0].max(xs[1]).max(xs[2]).max(xs[3]);
        let min_x = xs[0].min(xs[1]).min(xs[2]).min(xs[3]);
        let max_y = ys[0].max(ys[1]).max(ys[2]).max(ys[3]);
        let min_y = ys[0].min(ys[1]).min(ys[2]).min(ys[3]);
        let _ = &mut max_x;
        let clip = self
            .active_camera
            .as_ref()
            .map(|camera| FloatRect {
                left: camera.viewport.x,
                top: camera.viewport.y,
                right: camera.viewport.x + camera.viewport.w,
                bottom: camera.viewport.y + camera.viewport.h,
            })
            .unwrap_or(self.viewport);
        if max_x < clip.left
            || max_y < clip.top
            || min_x > clip.right
            || min_y > clip.bottom
        {
            return;
        }
        let uvs = [
            [sprite.u_start + vm.uv_scroll_x, sprite.v_start + vm.uv_scroll_y],
            [sprite.u_end + vm.uv_scroll_x, sprite.v_start + vm.uv_scroll_y],
            [sprite.u_start + vm.uv_scroll_x, sprite.v_end + vm.uv_scroll_y],
            [sprite.u_end + vm.uv_scroll_x, sprite.v_end + vm.uv_scroll_y],
        ];
        let colors = colors.unwrap_or_else(|| [self.resolve_color(vm); 4]);
        let fog_color = self.photo_blend.far_color.to_bgra_bytes();
        let fog_factors = fog_factors.unwrap_or([1.0; 4]);
        let mut vertices = [Vertex::screen(0.0, 0.0, 0.0, 0.0, 0.0, [0; 4]); 4];
        for i in 0..4 {
            vertices[i] = Vertex::screen(
                xs[i],
                ys[i],
                zs[i],
                uvs[i][0],
                uvs[i][1],
                colors[i].to_bgra_bytes(),
            )
            .with_fog(fog_color, fog_factors[i]);
        }
        let blend = if vm.blend_mode() == 0 {
            Blend::Alpha
        } else {
            Blend::Add
        };
        rec.draw_quad(Some(sprite.texture), vertices, blend, vm.use_point_filter());
    }

    fn update_3d_matrix(vm: &mut AnmVm) {
        if vm.has_flag(F_USE_STATIC_MATRIX)
            || (!vm.has_flag(F_UPDATE_SCALE) && !vm.has_flag(F_UPDATE_ROTATION))
        {
            return;
        }
        vm.matrix_27c = vm.matrix_23c;
        vm.matrix_27c.values[0] *= vm.scale_x;
        vm.matrix_27c.values[5] *= vm.scale_y;
        vm.set_flag(F_UPDATE_SCALE, false);
        if vm.rotation.x != 0.0 {
            let rot = Matrix::rotation_x(vm.rotation.x);
            vm.matrix_27c = Matrix::multiply(&vm.matrix_27c, &rot);
        }
        if vm.rotation.y != 0.0 {
            let rot = Matrix::rotation_y(vm.rotation.y);
            vm.matrix_27c = Matrix::multiply(&vm.matrix_27c, &rot);
        }
        if vm.rotation.z != 0.0 {
            let rot = Matrix::rotation_z(vm.rotation.z);
            vm.matrix_27c = Matrix::multiply(&vm.matrix_27c, &rot);
        }
        vm.set_flag(F_UPDATE_ROTATION, false);
    }

    fn anchor_xy(vm: &AnmVm, half_width: f32, half_height: f32) -> ([f32; 4], [f32; 4]) {
        let vx = match vm.render_state_a() {
            1 => [0.0, half_width * 2.0, 0.0, half_width * 2.0],
            2 => [-half_width * 2.0, 0.0, -half_width * 2.0, 0.0],
            _ => [-half_width, half_width, -half_width, half_width],
        };
        let vy = match vm.render_state_b() {
            1 => [0.0, 0.0, half_height * 2.0, half_height * 2.0],
            2 => [-half_height * 2.0, -half_height * 2.0, 0.0, 0.0],
            _ => [-half_height, -half_height, half_height, half_height],
        };
        (vx, vy)
    }

    fn project_camera_facing_quad(
        vm: &AnmVm,
        camera: &StageCamera,
    ) -> Option<[Float3; 4]> {
        let tx = vm.alternate_position.x + vm.position_offset.x + vm.position.x;
        let ty = vm.alternate_position.y + vm.position_offset.y + vm.position.y;
        let tz = vm.alternate_position.z + vm.position_offset.z + vm.position.z;
        let world = Matrix::translation(tx, ty, tz);
        let projected = camera.project(Float3::ZERO, &world);
        if projected.z < 0.0 || projected.z > 1.0 {
            return None;
        }
        let origin = camera.project(camera.camera_right, &world);
        let delta = origin.sub(projected);
        let reference = delta.length() * 0.5;
        let sprite_width = vm.sprite_width * vm.scale_x * reference;
        let sprite_height = vm.sprite_height * vm.scale_y * reference;
        let sine = fmath::sin_f(vm.rotation.z);
        let cosine = fmath::cos_f(vm.rotation.z);
        let (vx, vy) = Self::anchor_xy(vm, sprite_width * 0.5, sprite_height * 0.5);
        let mut quad = [Float3::ZERO; 4];
        for i in 0..4 {
            quad[i] = Float3::new(
                vx[i] * cosine - vy[i] * sine + projected.x,
                vx[i] * sine + vy[i] * cosine + projected.y,
                projected.z,
            );
        }
        Some(quad)
    }

    /// `ProjectCameraFacingQuad` / render mode 4 (`DrawCameraFacingQuad`).
    fn draw_camera_facing_quad(&self, vm: &AnmVm, rec: &mut Recorder) {
        let Some(camera) = self.active_camera else {
            self.draw_no_rotation(vm, rec, false);
            return;
        };
        if vm.loaded_sprite.is_none() {
            return;
        }
        let Some(quad) = Self::project_camera_facing_quad(vm, &camera) else {
            return;
        };
        self.draw_inner(vm, quad, rec, false);
    }

    /// Render mode 6 (`DrawMode6`, 0x443FB0): camera-facing quad with
    /// distance photo blend into the published stage fog colour.
    fn draw_mode6(&self, vm: &AnmVm, rec: &mut Recorder) {
        let Some(camera) = self.active_camera else {
            self.draw_no_rotation(vm, rec, false);
            return;
        };
        if vm.loaded_sprite.is_none() {
            return;
        }
        let Some(quad) = Self::project_camera_facing_quad(vm, &camera) else {
            return;
        };
        let photo = self.photo_blend;
        let distance_range = photo.near_distance - photo.far_distance;
        let mut color = if vm.use_secondary_color() {
            vm.secondary_color
        } else {
            vm.primary_color
        };
        let delta = Float3::new(
            vm.position.x + vm.position_offset.x + vm.alternate_position.x
                - self.background_camera_position.x,
            vm.position.y + vm.position_offset.y + vm.alternate_position.y
                - self.background_camera_position.y,
            vm.position.z + vm.position_offset.z + vm.alternate_position.z
                - self.background_camera_position.z,
        );
        let mut distance = delta.length();
        if let Some(mix) = self.mix_color {
            color = color.mix(mix);
        }
        if photo.near_distance < distance {
            distance = (photo.near_distance - distance) / distance_range;
            if distance >= 1.0 {
                return;
            }
            color = Color {
                b: fade_channel_integer_target(color.b, photo.blue, distance),
                g: fade_channel_integer_target(color.g, photo.green, distance),
                r: fade_channel_integer_target(color.r, photo.red, distance),
                a: fmath::ftol((1.0 - distance) * f32::from(color.a)) as u8,
            };
        }
        self.draw_inner_with_colors(vm, quad, rec, false, Some([color; 4]), None);
    }

    fn project_3d_quad(
        vm: &mut AnmVm,
        camera: &StageCamera,
    ) -> Option<(Matrix, [Float3; 4])> {
        vm.loaded_sprite?;
        Self::update_3d_matrix(vm);
        let mut world = vm.matrix_27c;
        world.values[12] += vm.alternate_position.x + vm.position_offset.x + vm.position.x;
        world.values[13] += vm.alternate_position.y + vm.position_offset.y + vm.position.y;
        world.values[14] =
            vm.alternate_position.z + vm.position_offset.z + vm.position.z;
        let mut local_x = [-128.0f32, 128.0, -128.0, 128.0];
        match vm.render_state_a() {
            1 => {
                local_x = [0.0, 256.0, 0.0, 256.0];
            }
            2 => {
                local_x = [-256.0, 0.0, -256.0, 0.0];
            }
            _ => {}
        }
        let mut local_y = [-128.0f32, -128.0, 128.0, 128.0];
        match vm.render_state_b() {
            1 => {
                local_y = [0.0, 0.0, 256.0, 256.0];
            }
            2 => {
                local_y = [-256.0, -256.0, 0.0, 0.0];
            }
            _ => {}
        }
        let mut quad = [Float3::ZERO; 4];
        for i in 0..4 {
            quad[i] = camera.project(Float3::new(local_x[i], local_y[i], 0.0), &world);
        }
        Some((world, quad))
    }

    /// `Project3DQuad` / render mode 5 (`DrawProjected3DQuad`).
    fn draw_projected_3d_quad(&self, vm: &mut AnmVm, rec: &mut Recorder) {
        let Some(camera) = self.active_camera else {
            self.draw_no_rotation(vm, rec, false);
            return;
        };
        let Some((_, quad)) = Self::project_3d_quad(vm, &camera) else {
            return;
        };
        self.draw_inner(vm, quad, rec, false);
    }

    /// Render mode 7 (`DrawMode7`, 0x4445C0): projected 3D quad with an
    /// independent photo-blend distance for each fixed `untexturedVertices`
    /// corner transformed through the cached world matrix.
    fn draw_mode7(&self, vm: &mut AnmVm, rec: &mut Recorder) {
        let Some(camera) = self.active_camera else {
            self.draw_no_rotation(vm, rec, false);
            return;
        };
        let Some((world, quad)) = Self::project_3d_quad(vm, &camera) else {
            return;
        };
        let photo = self.photo_blend;
        let distance_range = photo.near_distance - photo.far_distance;
        let color = if vm.use_secondary_color() {
            vm.secondary_color
        } else {
            vm.primary_color
        };
        // SetupVertexBuffer fixes untexturedVertices at -128..+128 with
        // z = 0; mode 7 transforms those fixed locals (not renderStateA/B's
        // anchored projection inputs) to measure per-corner camera distance.
        let local = [
            Float3::new(-128.0, -128.0, 0.0),
            Float3::new(128.0, -128.0, 0.0),
            Float3::new(-128.0, 128.0, 0.0),
            Float3::new(128.0, 128.0, 0.0),
        ];
        let mut colors = [color; 4];
        for i in 0..4 {
            let transformed = world.transform_point(local[i]);
            let delta = Float3::new(
                transformed.x - self.background_camera_position.x,
                transformed.y - self.background_camera_position.y,
                transformed.z - self.background_camera_position.z,
            );
            let mut distance = delta.length();
            if photo.near_distance < distance {
                distance = (photo.near_distance - distance) / distance_range;
                if distance >= 1.0 {
                    let mut far = photo.far_color;
                    far.a = color.a;
                    colors[i] = far;
                } else {
                    colors[i] = Color {
                        b: fade_channel_float_target(color.b, photo.blue, distance),
                        g: fade_channel_float_target(color.g, photo.green, distance),
                        r: fade_channel_float_target(color.r, photo.red, distance),
                        a: color.a,
                    };
                }
            }
        }
        self.draw_inner_with_colors(vm, quad, rec, false, Some(colors), None);
    }

    /// Render mode 8 (`Draw3D`): project the fixed -128..+128 quad through
    /// the VM world matrix and active stage camera.
    fn draw_3d(&self, vm: &mut AnmVm, rec: &mut Recorder) {
        let Some(camera) = self.active_camera else {
            self.draw_no_rotation(vm, rec, false);
            return;
        };
        if vm.loaded_sprite.is_none() {
            return;
        }
        Self::update_3d_matrix(vm);
        let mut world = vm.matrix_27c;
        let half_w = (vm.sprite_width * vm.scale_x * 0.5).abs();
        let half_h = (vm.sprite_height * vm.scale_y * 0.5).abs();
        let base_x =
            vm.alternate_position.x + vm.position_offset.x + vm.position.x;
        let base_y =
            vm.alternate_position.y + vm.position_offset.y + vm.position.y;
        world.values[12] = match vm.render_state_a() {
            1 => base_x - half_w,
            2 => base_x + half_w,
            _ => base_x,
        };
        world.values[13] = match vm.render_state_b() {
            1 => base_y - half_h,
            2 => base_y + half_h,
            _ => base_y,
        };
        world.values[14] =
            vm.alternate_position.z + vm.position_offset.z + vm.position.z;
        let local = [
            Float3::new(-128.0, -128.0, 0.0),
            Float3::new(128.0, -128.0, 0.0),
            Float3::new(-128.0, 128.0, 0.0),
            Float3::new(128.0, 128.0, 0.0),
        ];
        let mut quad = [Float3::ZERO; 4];
        let mut fog_factors = [1.0f32; 4];
        if self.fog_enabled {
            let start = self.photo_blend.near_distance;
            let end = self.photo_blend.far_distance;
            let view = &camera.view_matrix.values;
            for i in 0..4 {
                let transformed = world.transform_point(local[i]);
                let depth = transformed.x * view[2]
                    + transformed.y * view[6]
                    + transformed.z * view[10]
                    + view[14];
                fog_factors[i] = linear_fog_factor(depth, start, end);
            }
        }
        for i in 0..4 {
            quad[i] = camera.project(local[i], &world);
        }
        self.draw_inner_with_colors(vm, quad, rec, false, None, Some(fog_factors));
    }

    fn draw_no_rotation(&self, vm: &AnmVm, rec: &mut Recorder, round: bool) {
        if vm.loaded_sprite.is_none() {
            return;
        }
        let sprite_width = vm.sprite_width * vm.scale_x;
        let sprite_height = vm.sprite_height * vm.scale_y;
        let sprite_half_height = sprite_height * 0.5;
        let mut qx0 = 0.0;
        let mut qx1 = 0.0;
        let mut qy0 = 0.0;
        let mut qy1 = 0.0;
        let cx = vm.position.x + vm.position_offset.x + vm.alternate_position.x;
        let cy = vm.position.y + vm.position_offset.y + vm.alternate_position.y;
        match vm.render_state_a() {
            1 => {
                qx0 = cx;
                qx1 = cx + sprite_width;
            }
            0 => {
                qx0 = fmath::floor_f(cx - sprite_width * 0.5);
                qx1 = qx0 + sprite_width;
            }
            2 => {
                qx0 = cx - sprite_width;
                qx1 = cx;
            }
            _ => {}
        }
        match vm.render_state_b() {
            1 => {
                qy0 = cy;
                qy1 = cy + sprite_height;
            }
            0 => {
                qy0 = fmath::floor_f(cy - sprite_half_height);
                qy1 = qy0 + sprite_height;
            }
            2 => {
                qy0 = cy - sprite_height;
                qy1 = cy;
            }
            _ => {}
        }
        if !round {
            match vm.render_state_a() {
                0 => {
                    qx0 = cx - sprite_width * 0.5;
                    qx1 = qx0 + sprite_width;
                }
                1 => {
                    qx0 = cx;
                    qx1 = cx + sprite_width;
                }
                2 => {
                    qx0 = cx - sprite_width;
                    qx1 = cx;
                }
                _ => {}
            }
            match vm.render_state_b() {
                0 => {
                    qy0 = cy - sprite_half_height;
                    qy1 = qy0 + sprite_height;
                }
                1 => {
                    qy0 = cy;
                    qy1 = cy + sprite_height;
                }
                2 => {
                    qy0 = cy - sprite_height;
                    qy1 = cy;
                }
                _ => {}
            }
        }
        let z = if round {
            vm.alternate_position.z + vm.position_offset.z + vm.position.z
        } else {
            // TH10 quirk: the no-round path reads alternatePosition.y.
            vm.alternate_position.y + vm.position_offset.z + vm.position.z
        };
        let quad = [
            Float3::new(qx0, qy0, z),
            Float3::new(qx1, qy0, z),
            Float3::new(qx0, qy1, z),
            Float3::new(qx1, qy1, z),
        ];
        self.draw_inner(vm, quad, rec, round);
    }

    fn draw_2d(&self, vm: &AnmVm, rec: &mut Recorder) {
        if vm.rotation.z == 0.0 {
            self.draw_no_rotation(vm, rec, false);
            return;
        }
        if vm.loaded_sprite.is_none() {
            return;
        }
        let sine = fmath::sin_f(vm.rotation.z);
        let cosine = fmath::cos_f(vm.rotation.z);
        let x_offset = vm.alternate_position.x + vm.position_offset.x + vm.position.x;
        let y_offset = vm.alternate_position.y + vm.position_offset.y + vm.position.y;
        let sprite_width = vm.sprite_width * vm.scale_x;
        let sprite_height = vm.sprite_height * vm.scale_y;
        let mut vx = [0.0f32; 4];
        let mut vy = [0.0f32; 4];
        match vm.render_state_a() {
            1 => {
                vx[0] = 0.0;
                vx[1] = sprite_width;
                vx[2] = 0.0;
                vx[3] = sprite_width;
            }
            0 => {
                vx[0] = -sprite_width * 0.5;
                vx[1] = sprite_width * 0.5;
                vx[2] = -sprite_width * 0.5;
                vx[3] = sprite_width * 0.5;
            }
            _ => {
                vx[0] = -sprite_width;
                vx[1] = 0.0;
                vx[2] = -sprite_width;
                vx[3] = 0.0;
            }
        }
        match vm.render_state_b() {
            1 => {
                vy[0] = 0.0;
                vy[1] = 0.0;
                vy[2] = sprite_height;
                vy[3] = sprite_height;
            }
            0 => {
                vy[0] = -sprite_height * 0.5;
                vy[1] = -sprite_height * 0.5;
                vy[2] = sprite_height * 0.5;
                vy[3] = sprite_height * 0.5;
            }
            _ => {
                vy[0] = -sprite_height;
                vy[1] = -sprite_height;
                vy[2] = 0.0;
                vy[3] = 0.0;
            }
        }
        let z = vm.alternate_position.z + vm.position_offset.z + vm.position.z;
        let mut quad = [Float3::ZERO; 4];
        for i in 0..4 {
            quad[i].x = vx[i] * cosine - vy[i] * sine + x_offset;
            quad[i].y = vx[i] * sine + vy[i] * cosine + y_offset;
            quad[i].z = z;
        }
        self.draw_inner(vm, quad, rec, false);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VarDest {
    IntVar(usize),
    FloatVar(usize),
    Counter(usize),
    Position(usize),
    ScriptWord(usize),
}

impl AnmVm {
    fn visible_flag_set(&mut self, on: bool) {
        self.set_flag(F_VISIBLE, on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::anm::{
        ANM_VERSION, OP_CREATE_CHILD_88, OP_DELETE, OP_F_ADD, OP_F_SET, OP_INTERRUPT_LABEL,
        OP_RENDER_MODE, OP_RENDER_STATE, OP_SPRITE, OP_STOP,
    };

    fn emit_ins(code: &mut Vec<u8>, opcode: i16, mask: u16, args: &[u32]) {
        let off = code.len();
        let size = 8 + args.len() * 4;
        code.resize(off + size, 0);
        code[off..off + 2].copy_from_slice(&opcode.to_le_bytes());
        code[off + 2..off + 4].copy_from_slice(&(size as u16).to_le_bytes());
        code[off + 4..off + 6].copy_from_slice(&0i16.to_le_bytes());
        code[off + 6..off + 8].copy_from_slice(&mask.to_le_bytes());
        for (i, &a) in args.iter().enumerate() {
            code[off + 8 + i * 4..off + 12 + i * 4].copy_from_slice(&a.to_le_bytes());
        }
    }

    fn photo_test_vm(render_mode: u32) -> AnmVm {
        let mut vm = AnmVm::default();
        vm.initialize();
        vm.set_flag(F_VISIBLE, true);
        vm.set_flag(F_DRAW_ENABLED, true);
        vm.loaded_sprite = Some(FlatSprite {
            texture: TexId(0),
            source_x: 0.0,
            source_y: 0.0,
            source_right: 2.0,
            source_bottom: 2.0,
            texture_width: 2.0,
            texture_height: 2.0,
            u_start: 0.0,
            v_start: 0.0,
            u_end: 1.0,
            v_end: 1.0,
            width: 2.0,
            height: 2.0,
            horizontal_scale: 1.0,
            vertical_scale: 1.0,
        });
        vm.sprite_width = 2.0;
        vm.sprite_height = 2.0;
        vm.matrix_23c = Matrix::identity();
        vm.matrix_27c = Matrix::identity();
        vm.set_render_mode(render_mode);
        vm
    }

    fn build_anm() -> Vec<u8> {
        let mut script = Vec::new();
        emit_ins(&mut script, OP_F_SET, 1, &[10004.0f32.to_bits(), 2.5f32.to_bits()]);
        emit_ins(&mut script, OP_F_ADD, 1, &[10004.0f32.to_bits(), 1.5f32.to_bits()]);
        emit_ins(&mut script, OP_SPRITE, 0, &[0]);
        emit_ins(&mut script, OP_STOP, 0, &[]);
        let script_off = 0xA0usize;
        let texture_off = 0x180usize;
        let name_off = 0x1C0usize;
        let mut b = vec![0u8; 0x1D0];
        // Entry header.
        b[0..4].copy_from_slice(&1u32.to_le_bytes());
        b[4..8].copy_from_slice(&1u32.to_le_bytes());
        b[0x0c..0x10].copy_from_slice(&2u32.to_le_bytes());
        b[0x10..0x14].copy_from_slice(&2u32.to_le_bytes());
        b[0x14..0x18].copy_from_slice(&1u32.to_le_bytes());
        b[0x1c..0x20].copy_from_slice(&(name_off as u32).to_le_bytes());
        b[0x28..0x2c].copy_from_slice(&ANM_VERSION.to_le_bytes());
        b[0x30..0x34].copy_from_slice(&(texture_off as u32).to_le_bytes());
        b[0x34] = 1;
        // Sprite offset table and script table.
        b[0x40..0x44].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x48..0x4c].copy_from_slice(&(script_off as u32).to_le_bytes());
        // Sprite.
        let s = 0x80usize;
        b[s + 4..s + 8].copy_from_slice(&0.0f32.to_le_bytes());
        b[s + 8..s + 12].copy_from_slice(&0.0f32.to_le_bytes());
        b[s + 12..s + 16].copy_from_slice(&2.0f32.to_le_bytes());
        b[s + 16..s + 20].copy_from_slice(&2.0f32.to_le_bytes());
        b[script_off..script_off + script.len()].copy_from_slice(&script);
        // Embedded THTX (format 1, 2x2).
        let t = texture_off;
        b[t..t + 4].copy_from_slice(b"THTX");
        b[t + 6..t + 8].copy_from_slice(&1u16.to_le_bytes());
        b[t + 8..t + 10].copy_from_slice(&2u16.to_le_bytes());
        b[t + 10..t + 12].copy_from_slice(&2u16.to_le_bytes());
        for i in 0..4usize {
            let p = t + 16 + i * 4;
            b[p..p + 4].copy_from_slice(&[10, 20, 30, 255]);
        }
        b[name_off..name_off + 2].copy_from_slice(b"t\0");
        b
    }

    #[test]
    fn vm_executes_script_variables_sprite_and_draws() {
        let mut mgr = AnmManager::new();
        let mut rec = Recorder::new();
        let loaded = mgr
            .load_anm(&mut rec, 0, "test.anm", build_anm(), |_| None)
            .expect("unexpected unwrap");
        let id = mgr.create_vm_variant0(loaded, 0, 0);
        let slot = mgr.find_vm_slot(id).expect("unexpected unwrap");
        assert_eq!(mgr.vms[slot].vm.float_var[0], 4.0);
        assert!(mgr.vms[slot].vm.loaded_sprite.is_some());
        assert_eq!(mgr.vms[slot].vm.sprite_width, 2.0);
        assert!(mgr.vms[slot].vm.visible());
        mgr.update_primary();
        mgr.update_secondary();
        mgr.draw_layer(0, &mut rec);
        assert_eq!(rec.cmds.len(), 1);
        match &rec.cmds[0] {
            crate::out::drawlist::DrawCmd::Quad { texture, vertices, .. } => {
                assert!(texture.is_some());
                assert_eq!(vertices[0].color, Color::WHITE.to_bgra_bytes());
            }
            _ => unreachable!("expected quad"),
        }
        assert_eq!(rec.textures.len(), 2);
        assert_eq!((rec.textures[1].width, rec.textures[1].height), (2, 2));
    }

    #[test]
    fn stage_3d_render_modes_project_through_active_camera() {
        use crate::core::stage::{StageCamera, StageFog};
        use crate::core::types::{Float3, Matrix};

        fn tiny_vm(render_mode: u32) -> AnmVm {
            let mut vm = AnmVm::default();
            vm.initialize();
            vm.set_flag(F_VISIBLE, true);
            vm.set_flag(F_DRAW_ENABLED, true);
            vm.loaded_sprite = Some(FlatSprite {
                texture: TexId(0),
                source_x: 0.0,
                source_y: 0.0,
                source_right: 2.0,
                source_bottom: 2.0,
                texture_width: 2.0,
                texture_height: 2.0,
                u_start: 0.0,
                v_start: 0.0,
                u_end: 1.0,
                v_end: 1.0,
                width: 2.0,
                height: 2.0,
                horizontal_scale: 1.0,
                vertical_scale: 1.0,
            });
            vm.sprite_width = 2.0;
            vm.sprite_height = 2.0;
            vm.matrix_23c = Matrix::identity();
            vm.matrix_23c.values[0] = 2.0 / 256.0;
            vm.matrix_23c.values[5] = 2.0 / 256.0;
            vm.matrix_27c = vm.matrix_23c;
            vm.set_render_mode(render_mode);
            vm
        }

        let mut camera = StageCamera::default();
        camera.position = Float3::new(0.0, 0.0, 100.0);
        camera.direction = Float3::new(0.0, 0.0, -100.0);
        camera.up = Float3::new(0.0, 1.0, 0.0);
        camera.fog = StageFog::new(50.0, 500.0, 10.0, 20.0, 30.0, 40.0);
        camera.configure();

        let mut mgr = AnmManager::new();
        mgr.install_stage_camera(camera);
        for mode in [4, 5, 6, 7, 8] {
            let mut vm = tiny_vm(mode);
            let mut rec = Recorder::new();
            mgr.draw_vm(&mut vm, &mut rec);
            assert_eq!(rec.cmds.len(), 1, "render mode {mode} should emit a quad");
            let crate::out::drawlist::DrawCmd::Quad { vertices, .. } = &rec.cmds[0] else {
                unreachable!("expected quad for mode {mode}");
            };
            assert!(vertices[0].pos[0].is_finite());
            assert!(vertices[0].pos[1].is_finite());
        }
    }

    #[test]
    fn render_mode_6_photo_blend_fades_and_drops_past_far() {
        use crate::core::stage::{StageCamera, StageFog};
        use crate::core::types::Float3;

        let mut camera = StageCamera::default();
        camera.position = Float3::new(0.0, 0.0, -1000.0);
        camera.direction = Float3::new(0.0, 0.0, 1.0);
        camera.up = Float3::new(0.0, 1.0, 0.0);
        // Non-integer blue target proves the mode-6 integer cast path.
        camera.fog = StageFog::new(800.0, 1200.0, 0.9, 100.0, 90.0, 0.0);
        camera.configure();
        let mut mgr = AnmManager::new();
        mgr.install_stage_camera(camera);

        let mut vm = photo_test_vm(6);
        vm.position = Float3::new(0.0, 0.0, 0.0);
        vm.primary_color = Color::new(10, 20, 30, 200);
        let mut rec = Recorder::new();
        mgr.draw_vm(&mut vm, &mut rec);
        assert_eq!(rec.cmds.len(), 1);
        let crate::out::drawlist::DrawCmd::Quad { vertices, .. } = &rec.cmds[0] else {
            unreachable!("expected quad");
        };
        let expected = Color::new(50, 60, 15, 100).to_bgra_bytes();
        for vertex in vertices {
            assert_eq!(vertex.color, expected);
        }

        // Distance 1000 <= near keeps the selected colour (with mixColor).
        mgr.photo_blend = AnmPhotoBlend {
            near_distance: 1200.0,
            far_distance: 1500.0,
            ..mgr.photo_blend
        };
        mgr.mix_color = Some(Color::new(64, 64, 64, 64));
        let mut vm = photo_test_vm(6);
        vm.primary_color = Color::new(80, 100, 120, 200);
        let mut rec = Recorder::new();
        mgr.draw_vm(&mut vm, &mut rec);
        let crate::out::drawlist::DrawCmd::Quad { vertices, .. } = &rec.cmds[0] else {
            unreachable!("expected quad");
        };
        let expected = Color::new(80, 100, 120, 200)
            .mix(Color::new(64, 64, 64, 64))
            .to_bgra_bytes();
        assert_eq!(vertices[0].color, expected);
        mgr.mix_color = None;

        // Fade >= 1 (beyond farDistance) makes DrawMode6 return -1: no quad.
        mgr.photo_blend = AnmPhotoBlend {
            near_distance: 800.0,
            far_distance: 900.0,
            ..mgr.photo_blend
        };
        let mut vm = photo_test_vm(6);
        vm.position = Float3::new(0.0, 0.0, 0.0);
        let mut rec = Recorder::new();
        mgr.draw_vm(&mut vm, &mut rec);
        assert!(rec.cmds.is_empty());
    }

    #[test]
    fn render_mode_7_photo_blends_each_fixed_quad_corner_by_distance() {
        use crate::core::stage::{StageCamera, StageFog};
        use crate::core::types::Float3;

        let mut camera = StageCamera::default();
        camera.position = Float3::new(0.0, 0.0, -1000.0);
        camera.direction = Float3::new(0.0, 0.0, 1.0);
        camera.up = Float3::new(0.0, 1.0, 0.0);
        camera.fog = StageFog::new(1060.0, 1080.0, 11.0, 22.0, 33.0, 77.0);
        camera.configure();
        let mut mgr = AnmManager::new();
        mgr.install_stage_camera(camera);
        // Mode 7 ignores the global mix colour.
        mgr.mix_color = Some(Color::new(255, 255, 255, 255));

        let mut vm = photo_test_vm(7);
        vm.position = Float3::new(300.0, 0.0, 0.0);
        let source = Color::new(10, 20, 30, 200);
        vm.primary_color = source;
        let mut rec = Recorder::new();
        mgr.draw_vm(&mut vm, &mut rec);
        assert_eq!(rec.cmds.len(), 1);
        let crate::out::drawlist::DrawCmd::Quad { vertices, .. } = &rec.cmds[0] else {
            unreachable!("expected quad");
        };
        // Fixed locals (-128,-128)..(+128,+128) offset by the VM translation:
        // left corners x=172 (distance 1022.7 <= near 1060) stay unfaded;
        // right corners x=428 (distance 1095.25) put fade >= 1 (near 1060,
        // far 1080) and receive farColor RGB with the VM's alpha preserved.
        let far = Color::new(33, 22, 11, 200).to_bgra_bytes();
        assert_eq!(vertices[0].color, source.to_bgra_bytes());
        assert_eq!(vertices[1].color, far);
        assert_eq!(vertices[2].color, source.to_bgra_bytes());
        assert_eq!(vertices[3].color, far);

        // Between near and far, right vertices use the float-target formula
        // including fractional channel targets and preserved alpha.
        mgr.photo_blend = AnmPhotoBlend {
            near_distance: 1050.0,
            far_distance: 1200.0,
            blue: 0.9,
            green: 100.0,
            red: 90.0,
            ..mgr.photo_blend
        };
        let mut vm = photo_test_vm(7);
        vm.position = Float3::new(300.0, 0.0, 0.0);
        vm.primary_color = source;
        let mut rec = Recorder::new();
        mgr.draw_vm(&mut vm, &mut rec);
        let crate::out::drawlist::DrawCmd::Quad { vertices, .. } = &rec.cmds[0] else {
            unreachable!("expected quad");
        };
        assert_eq!(vertices[0].color, source.to_bgra_bytes());
        assert_eq!(vertices[2].color, source.to_bgra_bytes());
        let right_distance = fmath::sqrt_f(428.0f32 * 428.0 + 128.0 * 128.0 + 1000.0 * 1000.0);
        let fade = (1050.0 - right_distance) / (1050.0 - 1200.0);
        let expected_b =
            source.b.wrapping_sub(fmath::ftol((f32::from(source.b) - 0.9) * fade) as u8);
        let expected_g = source
            .g
            .wrapping_sub(fmath::ftol((f32::from(source.g) - 100.0) * fade) as u8);
        let expected_r = source
            .r
            .wrapping_sub(fmath::ftol((f32::from(source.r) - 90.0) * fade) as u8);
        let expected = Color {
            b: expected_b,
            g: expected_g,
            r: expected_r,
            a: source.a,
        }
        .to_bgra_bytes();
        assert_eq!(vertices[1].color, expected);
        assert_eq!(vertices[3].color, expected);
        assert_ne!(vertices[1].color, source.to_bgra_bytes());
    }

    #[test]
    fn render_mode_8_applies_per_vertex_linear_fog_when_enabled() {
        use crate::core::stage::{StageCamera, StageFog};
        use crate::core::types::{Float3, Matrix};

        let mut camera = StageCamera::default();
        camera.position = Float3::new(0.0, 0.0, -1000.0);
        camera.direction = Float3::new(0.0, 0.0, 1.0);
        camera.up = Float3::new(0.0, 1.0, 0.0);
        camera.fog = StageFog::new(900.0, 1200.0, 10.0, 20.0, 30.0, 255.0);
        camera.configure();
        let mut mgr = AnmManager::new();
        mgr.install_stage_camera(camera);
        mgr.fog_enabled = true;

        let angle = 0.4f32;
        let mut vm = photo_test_vm(8);
        vm.set_flag(F_UPDATE_ROTATION, false);
        vm.set_flag(F_UPDATE_SCALE, false);
        vm.matrix_27c = Matrix::rotation_x(angle);
        vm.primary_color = Color::new(40, 50, 60, 200);
        let mut rec = Recorder::new();
        mgr.draw_vm(&mut vm, &mut rec);
        assert_eq!(rec.cmds.len(), 1);
        let crate::out::drawlist::DrawCmd::Quad { vertices, .. } = &rec.cmds[0] else {
            unreachable!("expected quad");
        };
        let local_y = [-128.0f32, -128.0, 128.0, 128.0];
        let sin = fmath::sin_f(angle);
        for i in 0..4 {
            let depth = local_y[i] * sin + 1000.0;
            let expected = ((1200.0 - depth) / (1200.0 - 900.0)).clamp(0.0, 1.0);
            assert!((vertices[i].fog_factor - expected).abs() < 1e-6);
            assert_eq!(vertices[i].fog_color, Color::new(30, 20, 10, 255).to_bgra_bytes());
        }
        assert_ne!(vertices[0].fog_factor, vertices[2].fog_factor);

        // Without the supervisor fog state, mode 8 vertices stay unfogged.
        mgr.fog_enabled = false;
        let mut rec = Recorder::new();
        mgr.draw_vm(&mut vm, &mut rec);
        let crate::out::drawlist::DrawCmd::Quad { vertices, .. } = &rec.cmds[0] else {
            unreachable!("expected quad");
        };
        for vertex in vertices {
            assert_eq!(vertex.fog_factor, 1.0);
        }
    }

    #[test]
    fn sprite_uvs_use_exact_source_rectangle() {
        let mut mgr = AnmManager::new();
        let mut rec = Recorder::new();
        let mut raw = build_anm();
        // Grow the embedded THTX and entry texture to 4x4, and place the 2x2
        // sprite at (1,1): exact UVs are (0.25, 0.25)..(0.75, 0.75).
        raw[0x0c..0x10].copy_from_slice(&4u32.to_le_bytes());
        raw[0x10..0x14].copy_from_slice(&4u32.to_le_bytes());
        let texture = 0x180usize;
        raw[texture + 8..texture + 10].copy_from_slice(&4u16.to_le_bytes());
        raw[texture + 10..texture + 12].copy_from_slice(&4u16.to_le_bytes());
        let sprite_off = 0x80usize;
        raw[sprite_off + 4..sprite_off + 8].copy_from_slice(&1.0f32.to_le_bytes());
        raw[sprite_off + 8..sprite_off + 12].copy_from_slice(&1.0f32.to_le_bytes());
        mgr.load_anm(&mut rec, 0, "test.anm", raw, |_| None)
            .expect("unexpected unwrap");
        let sprite = mgr.loadeds[0].sprites[0];
        assert_eq!(sprite.u_start, 0.25);
        assert_eq!(sprite.v_start, 0.25);
        assert_eq!(sprite.u_end, 0.75);
        assert_eq!(sprite.v_end, 0.75);
    }

    #[test]
    fn pulsing_radial_trail_initializes_from_global_rng() {
        let mut vm = AnmVm::default();
        vm.position = Float3::new(100.0, 50.0, 7.0);
        vm.position_offset = Float3::new(10.0, 5.0, 3.0);
        vm.primary_color = Color::new(10, 20, 30, 200);
        let mut rng = Rng::seeded(0x1234);
        vm.initialize_pulsing_radial_trail(&mut rng);
        assert_eq!(rng.generation_count, 130);
        assert_eq!(vm.position_callback, Some(VmCallback::PulsingRadialTrailUpdate));
        assert_eq!(vm.draw_callback, Some(VmCallback::PulsingRadialTrailDraw));
        let trail = vm.trail.as_ref().expect("unexpected unwrap");
        assert_eq!(trail.vertices[0].position, Float3::new(110.0, 55.0, 10.0));
        assert_eq!(trail.vertices[0].uv, [0.5, 0.5]);
        assert!(trail.uv_velocity[0].abs() <= 1.0 / 120.0 + 1e-6);
        assert!(trail.uv_velocity[1].abs() <= 1.0 / 120.0 + 1e-6);
        let mut rim = vm.primary_color;
        rim.a = 0;
        for i in 1..32usize {
            assert!((72.0..=88.0).contains(&trail.radii[i]));
            assert!(trail.radial_velocities[i].abs() <= 1.0 / 15.0 + 1e-6);
            assert!(trail.vertices[i].uv[0] >= 0.0 && trail.vertices[i].uv[0] <= 1.0);
            assert!(trail.vertices[i].uv[1] >= 0.0 && trail.vertices[i].uv[1] <= 1.0);
            assert_eq!(trail.vertices[i].position.z, 10.0);
            assert_eq!(trail.vertices[i].color, rim);
        }
        assert_eq!(trail.vertices[32], TrailVertex::default());
    }

    #[test]
    fn pulsing_radial_trail_update_matches_original_scroll_and_geometry() {
        let mut vm = AnmVm::default();
        vm.position = Float3::new(100.0, 50.0, 7.0);
        vm.position_offset = Float3::new(10.0, 5.0, 3.0);
        vm.primary_color = Color::new(10, 20, 30, 200);
        let mut trail = PulsingRadialTrailData::default();
        // TH10 uses uvVelocity.x for both U and V.
        trail.uv_velocity = [0.25, 0.75];
        for vertex in &mut trail.vertices {
            vertex.uv = [0.2, -0.3];
            vertex.position = Float3::new(0.0, 0.0, 1.0);
            vertex.color = Color::WHITE;
        }
        trail.vertices[1].uv[0] = -0.3;
        trail.radii.fill(80.0);
        trail.radii[2] = 81.0;
        trail.radial_velocities[1] = 0.5;
        trail.radial_velocities[2] = -0.25;
        vm.trail = Some(trail);
        vm.update_pulsing_radial_trail();
        let trail = vm.trail.as_ref().expect("unexpected unwrap");
        assert_eq!(trail.vertices[0].position, Float3::new(110.0, 55.0, 10.0));
        assert_eq!(trail.vertices[0].color, vm.primary_color);
        let mut rim = vm.primary_color;
        rim.a = 0;
        assert_eq!(trail.vertices[1].color, rim);
        // Centre U: 0.2 + 0.25 = 0.45, then rim vertex 1 wraps all U by +1.
        assert!((trail.vertices[0].uv[0] - 1.45).abs() < 1e-6);
        assert!((trail.vertices[1].uv[0] - 0.95).abs() < 1e-6);
        assert!((trail.vertices[2].uv[0] - 1.45).abs() < 1e-6);
        // Centre V uses the X velocity: -0.3 + 0.25 < 0 wraps all V.
        assert!((trail.vertices[0].uv[1] - 0.95).abs() < 1e-6);
        assert!((trail.vertices[1].uv[1] - 0.95).abs() < 1e-6);
        // Rim 1 radius 80.5 at angle -pi; rim 2 radius 80.75 at -pi + step.
        assert!((trail.radii[1] - 80.5).abs() < 1e-6);
        assert!((trail.vertices[1].position.x - 29.5).abs() < 1e-4);
        assert!((trail.vertices[1].position.y - 55.0).abs() < 1e-3);
        let expected_angle = -fmath::PI + PULSING_TRAIL_ANGLE_STEP;
        assert!(
            (trail.vertices[2].position.x - (110.0 + fmath::cos_f(expected_angle) * 80.75)).abs()
                < 1e-4
        );
        assert!(
            (trail.vertices[2].position.y - (55.0 + fmath::sin_f(expected_angle) * 80.75)).abs()
                < 1e-4
        );
        // Original Z accumulation quirk and closing vertex duplicate.
        assert_eq!(trail.vertices[1].position.z, 11.0);
        assert_eq!(trail.vertices[2].position.z, 11.0);
        assert_eq!(trail.vertices[32], trail.vertices[1]);
    }

    #[test]
    fn render_mode_10_script_installs_pulsing_radial_trail() {
        let mut script = Vec::new();
        emit_ins(&mut script, OP_RENDER_MODE, 0, &[10]);
        emit_ins(&mut script, OP_STOP, 0, &[]);
        let mut mgr = AnmManager::new();
        mgr.rng = Rng::seeded(7);
        let mut rec = Recorder::new();
        let loaded = mgr
            .load_anm(&mut rec, 0, "trail.anm", build_script_anm(&script), |_| None)
            .expect("unexpected unwrap");
        let id = mgr.create_vm_variant0(loaded, 0, 0);
        let slot = mgr.find_vm_slot(id).expect("unexpected unwrap");
        let vm = &mgr.vms[slot].vm;
        assert_eq!(vm.render_mode(), 10);
        assert!(vm.trail.is_some());
        assert_eq!(mgr.rng.generation_count, 130);
    }

    #[test]
    fn generated_vertex_strip_closes_and_has_no_vertical_offset() {
        let mut vm = AnmVm::default();
        vm.set_render_mode(9);
        vm.generated_vertex_count = 3;
        vm.generated_vertices = vec![Vertex::screen(0.0, 0.0, 0.0, 0.0, 0.0, [0; 4]); 6];
        vm.int_var[1] = 2;
        vm.rotation.z = 0.0;
        vm.scale_x = 2.0;
        vm.scale_y = 4.0;
        vm.position = Float3::new(10.0, 20.0, 30.0);
        vm.position_offset = Float3::new(1.0, 2.0, 3.0);
        vm.primary_color = Color::new(1, 2, 3, 4);
        vm.uv_scroll_x = 0.01;
        vm.uv_scroll_y = 0.02;
        vm.loaded_sprite = Some(FlatSprite {
            texture: TexId(0),
            source_x: 0.0,
            source_y: 0.0,
            source_right: 2.0,
            source_bottom: 2.0,
            texture_width: 2.0,
            texture_height: 2.0,
            u_start: 0.1,
            v_start: 0.0,
            u_end: 0.2,
            v_end: 1.0,
            width: 2.0,
            height: 2.0,
            horizontal_scale: 1.0,
            vertical_scale: 1.0,
        });
        let mut mgr = AnmManager::new();
        mgr.post_script_update(&mut vm);
        let color = Color::new(1, 2, 3, 4).to_bgra_bytes();
        let expected0 = Vertex::screen(16.0, 22.0, 33.0, 0.11, 0.02, color);
        let expected1 = Vertex::screen(14.0, 22.0, 33.0, 0.21, 0.02, color);
        let p0 = vm.generated_vertices[0];
        let p1 = vm.generated_vertices[1];
        assert!((p0.pos[0] - expected0.pos[0]).abs() < 1e-6);
        assert!((p0.pos[1] - expected0.pos[1]).abs() < 1e-6);
        assert!((p0.pos[2] - expected0.pos[2]).abs() < 1e-6);
        assert_eq!(p0.color, color);
        assert!((p0.uv[0] - 0.11).abs() < 1e-6);
        assert!((p0.uv[1] - 0.02).abs() < 1e-6);
        assert!((p1.pos[0] - expected1.pos[0]).abs() < 1e-6);
        assert!((p1.pos[1] - expected1.pos[1]).abs() < 1e-6);
        assert!((p1.pos[2] - expected1.pos[2]).abs() < 1e-6);
        assert_eq!(p1.color, color);
        assert!((p1.uv[0] - 0.21).abs() < 1e-6);
        assert!((p1.uv[1] - 0.02).abs() < 1e-6);
        // Closing pair copies pair 0 but uses the accumulated final V.
        let last0 = vm.generated_vertices[4];
        let last1 = vm.generated_vertices[5];
        assert_eq!(last0.pos, p0.pos);
        assert_eq!(last1.pos, p1.pos);
        assert_eq!(last0.color, p0.color);
        assert!((last0.uv[0] - 0.11).abs() < 1e-6);
        assert!((last0.uv[1] - 2.02).abs() < 1e-6);
        assert!((last1.uv[0] - 0.21).abs() < 1e-6);
        assert!((last1.uv[1] - 2.02).abs() < 1e-6);
    }

    #[test]
    fn pulsing_radial_trail_draw_emits_31_alpha_quads() {        let mut vm = AnmVm::default();
        vm.primary_color = Color::new(10, 20, 30, 200);
        vm.loaded_sprite = Some(FlatSprite {
            texture: TexId(0),
            source_x: 0.0,
            source_y: 0.0,
            source_right: 2.0,
            source_bottom: 2.0,
            texture_width: 2.0,
            texture_height: 2.0,
            u_start: 0.0,
            v_start: 0.0,
            u_end: 1.0,
            v_end: 1.0,
            width: 2.0,
            height: 2.0,
            horizontal_scale: 1.0,
            vertical_scale: 1.0,
        });
        let mut rng = Rng::seeded(3);
        vm.initialize_pulsing_radial_trail(&mut rng);
        vm.update_pulsing_radial_trail();
        let mut mgr = AnmManager::new();
        mgr.vms.push(VmSlot {
            used: true,
            vm,
            ..VmSlot::default()
        });
        mgr.draw_layers[0].push(0);
        let mut rec = Recorder::new();
        mgr.draw_layer(0, &mut rec);
        assert_eq!(rec.cmds.len(), 31);
        let rim = Color::new(10, 20, 30, 0).to_bgra_bytes();
        for cmd in &rec.cmds {
            match cmd {
                crate::out::drawlist::DrawCmd::Quad {
                    texture,
                    vertices,
                    blend,
                    ..
                } => {
                    assert_eq!(*texture, Some(TexId(0)));
                    assert_eq!(*blend, Blend::Alpha);
                    assert_eq!(vertices[0].color, Color::new(10, 20, 30, 200).to_bgra_bytes());
                    assert_eq!(vertices[1].color, rim);
                    assert_eq!(vertices[2].color, rim);
                    assert_eq!(vertices[3], vertices[2]);
                }
                other => unreachable!("unexpected command: {other:?}"),
            }
        }
    }

    fn build_script_anm(script: &[u8]) -> Vec<u8> {
        let script_off = 0x60usize;
        let mut raw = vec![0u8; script_off + script.len()];
        raw[4..8].copy_from_slice(&1u32.to_le_bytes());
        raw[0x0c..0x10].copy_from_slice(&1u32.to_le_bytes());
        raw[0x10..0x14].copy_from_slice(&1u32.to_le_bytes());
        raw[0x14..0x18].copy_from_slice(&1u32.to_le_bytes());
        raw[0x28..0x2c].copy_from_slice(&ANM_VERSION.to_le_bytes());
        raw[0x40..0x44].copy_from_slice(&0i32.to_le_bytes());
        raw[0x44..0x48].copy_from_slice(&(script_off as u32).to_le_bytes());
        raw[script_off..].copy_from_slice(script);
        raw
    }

    #[test]
    fn render_state_decodes_low_and_high_u16_words() {
        let mut script = Vec::new();
        // stateA is the low word (+0x08), stateB the high word (+0x0A).
        emit_ins(&mut script, OP_RENDER_STATE, 0, &[0x0001_0002]);
        emit_ins(&mut script, OP_STOP, 0, &[]);
        let mut mgr = AnmManager::new();
        let mut rec = Recorder::new();
        let loaded = mgr
            .load_anm(
                &mut rec,
                0,
                "render_state.anm",
                build_script_anm(&script),
                |_| None,
            )
            .expect("unexpected unwrap");
        let id = mgr.create_vm_variant0(loaded, 0, 15);
        let slot = mgr.find_vm_slot(id).expect("unexpected unwrap");
        assert_eq!(mgr.vms[slot].vm.render_state_a(), 2);
        assert_eq!(mgr.vms[slot].vm.render_state_b(), 1);
    }

    #[test]
    fn ui_layers_switch_to_full_screen_viewport_and_layer14_clears_shake() {
        use crate::core::stage::StageCamera;

        let mut mgr = AnmManager::new();
        let mut rec = Recorder::new();
        let loaded = mgr
            .load_anm(&mut rec, 0, "ui.anm", build_anm(), |_| None)
            .expect("unexpected unwrap");
        let id = mgr.create_vm_variant0(loaded, 0, 15);
        let slot = mgr.find_vm_slot(id).expect("unexpected unwrap");
        mgr.vms[slot].vm.position = Float3::new(500.0, 300.0, 0.0);
        mgr.active_camera = Some(StageCamera::default());
        mgr.screen_shake_x = 7.0;
        mgr.screen_shake_y = -5.0;
        // Layer 14 clears the world shake but keeps the playfield camera.
        mgr.draw_layer(14, &mut rec);
        assert_eq!((mgr.screen_shake_x, mgr.screen_shake_y), (0.0, 0.0));
        assert!(mgr.active_camera.is_some());
        // Layer 15 installs the 640x480 UI camera so the frame sprite at
        // (500,300) is not culled by the 32,16..416,464 playfield bounds.
        mgr.update_primary();
        rec.begin_frame();
        mgr.draw_layer(15, &mut rec);
        assert!(mgr.active_camera.is_none());
        assert!(matches!(
            rec.cmds.last(),
            Some(crate::out::drawlist::DrawCmd::Quad { .. })
        ));
    }

    #[test]
    fn add_vm_preserves_attached_child_chain_and_interrupts() {
        let mut script0 = Vec::new();
        emit_ins(&mut script0, OP_CREATE_CHILD_88, 0, &[1]);
        emit_ins(&mut script0, OP_STOP, 0, &[]);
        let mut script1 = Vec::new();
        emit_ins(&mut script1, OP_STOP, 0, &[]);
        emit_ins(&mut script1, OP_INTERRUPT_LABEL, 0, &[5]);
        let label_off = script1.len() - 12;
        script1[label_off + 4..label_off + 6].copy_from_slice(&73i16.to_le_bytes());
        emit_ins(&mut script1, OP_DELETE, 0, &[]);

        let off0 = 0x70usize;
        let off1 = off0 + script0.len();
        let mut raw = vec![0u8; off1 + script1.len()];
        raw[4..8].copy_from_slice(&2u32.to_le_bytes());
        raw[0x0c..0x10].copy_from_slice(&1u32.to_le_bytes());
        raw[0x10..0x14].copy_from_slice(&1u32.to_le_bytes());
        raw[0x14..0x18].copy_from_slice(&1u32.to_le_bytes());
        raw[0x28..0x2c].copy_from_slice(&ANM_VERSION.to_le_bytes());
        raw[0x40..0x44].copy_from_slice(&0i32.to_le_bytes());
        raw[0x44..0x48].copy_from_slice(&(off0 as u32).to_le_bytes());
        raw[0x48..0x4c].copy_from_slice(&1i32.to_le_bytes());
        raw[0x4c..0x50].copy_from_slice(&(off1 as u32).to_le_bytes());
        raw[off0..off1].copy_from_slice(&script0);
        raw[off1..].copy_from_slice(&script1);

        let mut mgr = AnmManager::new();
        let mut rec = Recorder::new();
        let loaded = mgr
            .load_anm(&mut rec, 0, "children.anm", raw, |_| None)
            .expect("unexpected unwrap");
        let parent = mgr.create_vm_variant0(loaded, 0, 0);
        let parent_slot = mgr.find_vm_slot(parent).expect("unexpected unwrap");
        let child_slot = mgr.vms[parent_slot]
            .layer_next
            .expect("child must remain attached after add_vm");
        let child_id = mgr.vms[child_slot].vm.id;
        assert_ne!(child_id, 0);
        assert_eq!(mgr.vms[child_slot].layer_prev, Some(parent_slot));
        assert_eq!(mgr.vms[child_slot].vm.script_index, 1);

        mgr.set_pending_interrupt(parent, 5);
        assert_eq!(mgr.vms[parent_slot].vm.pending_interrupt, 5);
        assert_eq!(mgr.vms[child_slot].vm.pending_interrupt, 5);

        // SetVmPosition publishes positionOffset to the root and children.
        assert!(mgr.set_vm_position(parent, Float3::new(10.0, 20.0, 0.0)));
        assert_eq!(
            mgr.vms[parent_slot].vm.position_offset,
            Float3::new(10.0, 20.0, 0.0)
        );
        assert_eq!(
            mgr.vms[child_slot].vm.position_offset,
            Float3::new(10.0, 20.0, 0.0)
        );
        // The direct setter only touches the VM's own position.
        assert!(mgr.set_vm_position_direct(parent, Float3::new(1.0, 2.0, 0.0)));
        assert_eq!(
            mgr.vms[parent_slot].vm.position,
            Float3::new(1.0, 2.0, 0.0)
        );
        assert_eq!(
            mgr.vms[child_slot].vm.position,
            Float3::new(0.0, 0.0, 0.0)
        );

        mgr.update_primary();
        assert!(mgr.vm_exists(parent));
        assert!(!mgr.vm_exists(child_id));
    }

    #[test]
    fn capture_to_texture_copies_screen_rect_into_capture_anm_texture() {
        let mut anm = AnmManager::new();
        let mut rec = Recorder::new();
        let tex = rec.add_texture(8, 6, Arc::from(vec![0u8; 8 * 6 * 4]), Some("capture".into()));
        anm.loadeds.push(AnmLoaded {
            file_index: 3,
            path: "capture.anm".to_owned(),
            chunks: Vec::new(),
            sprites: Vec::new(),
            scripts: Vec::new(),
            textures: vec![tex],
        });
        // Source frame 4x3 at (1,2) copied to texture destination (2,1).
        let mut frame = vec![0u8; 4 * 3 * 4];
        for y in 0..3usize {
            for x in 0..4usize {
                let o = (y * 4 + x) * 4;
                frame[o..o + 4].copy_from_slice(&[(x * 20) as u8, (y * 30) as u8, 77, 255]);
            }
        }
        anm.capture_surface_index = 3;
        anm.capture_destination_x = 0;
        anm.capture_destination_y = 0;
        anm.capture_destination_width = 4;
        anm.capture_destination_height = 3;
        anm.capture_source_x = 2;
        anm.capture_source_y = 1;
        anm.capture_source_width = 4;
        anm.capture_source_height = 3;
        anm.capture_request_state = 0;
        assert!(anm.service_capture_to_texture(&mut rec, 4, 3, &frame));
        assert_eq!(anm.capture_surface_index, -1);
        let data = &rec.textures[tex.index()];
        for y in 0..3usize {
            for x in 0..4usize {
                let d = ((y + 1) * 8 + (x + 2)) * 4;
                assert_eq!(
                    &data.rgba[d..d + 4],
                    &[(x * 20) as u8, (y * 30) as u8, 77, 255]
                );
            }
        }
        // Unrelated texture pixels stay untouched.
        assert_eq!(&data.rgba[0..4], &[0, 0, 0, 0]);
    }

    fn tiny_png_rgba() -> Vec<u8> {
        let img = image::RgbaImage::from_fn(2, 2, |x, y| {
            image::Rgba([
                (x * 100 + 1) as u8,
                (y * 100 + 2) as u8,
                77,
                200,
            ])
        });
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("encode png");
        png.into_inner()
    }

    #[test]
    fn surface_preload_load_release_and_backbuffer_restore_copy() {
        let png = tiny_png_rgba();
        let mut anm = AnmManager::new();
        assert!(anm.preload_surface(0, png.clone()));
        assert!(anm.surface_data[0].is_some());
        assert!(anm.surfaces[0].is_none());
        assert!(anm.load_surface(0, "unused.png", |_| None));
        assert!(anm.surface_data[0].is_none());
        assert_eq!(anm.surface_info[0], (2, 2));
        let primary = anm.surfaces[0].clone().expect("primary surface");
        let backup = anm.secondary_surfaces[0].clone().expect("backup surface");
        assert_eq!(primary, backup);
        assert_eq!(primary.width, 2);
        assert_eq!(primary.height, 2);
        assert_eq!(&primary.rgba[0..4], &[1, 2, 77, 200]);
        assert_eq!(&primary.rgba[12..16], &[101, 102, 77, 200]);

        // Synchronous load uses the resolver when no bytes were staged.
        assert!(anm.load_surface(1, "file.png", |path| {
            (path == "file.png").then(|| png.clone())
        }));
        assert!(anm.surfaces[1].is_some());
        assert!(!anm.load_surface(2, "missing.png", |_| None));
        assert!(anm.surfaces[2].is_none());

        // CopySurfaceToBackbuffer restores a lost primary from the backup.
        anm.surfaces[0] = None;
        let mut backbuffer = AnmSurface::new(4, 4);
        assert!(anm.copy_surface_to_backbuffer(0, 1, 1, 2, 1, &mut backbuffer));
        assert!(anm.surfaces[0].is_some());
        let dst = (1 * 4 + 2) * 4;
        let src = (1 * 2 + 1) * 4;
        assert_eq!(
            &backbuffer.rgba[dst..dst + 4],
            &anm.surfaces[0].as_ref().expect("restored").rgba[src..src + 4]
        );
        // Bounded variant copies a sub-rectangle to a selected point.
        anm.surfaces[0] = None;
        assert!(anm.copy_surface_to_backbuffer2(0, 0, 3, 0, 1, 2, 1, &mut backbuffer));
        let dst = (3 * 4) * 4..(3 * 4 + 2) * 4;
        let restored = &anm.surfaces[0].as_ref().expect("restored").rgba;
        assert_eq!(&backbuffer.rgba[dst], &restored[8..16]);

        assert!(anm.release_surface(0));
        assert!(anm.surfaces[0].is_none());
        assert!(anm.secondary_surfaces[0].is_none());
        assert!(anm.surface_data[0].is_none());
        assert!(!anm.release_surface(0));
    }

    #[test]
    fn capture_to_surface_captures_backbuffer_rect_and_mirrors_backup() {
        let mut anm = AnmManager::new();
        let mut frame = vec![0u8; 4 * 4 * 4];
        for y in 0..4usize {
            for x in 0..4usize {
                let o = (y * 4 + x) * 4;
                frame[o..o + 4].copy_from_slice(&[(x * 20) as u8, (y * 30) as u8, 77, 255]);
            }
        }
        assert!(anm.capture_to_surface(
            8, 0, 0, 4, 3, 0, 0, 4, 3, 4, 4, &frame
        ));
        assert_eq!(anm.surface_info[8], (4, 3));
        let primary = anm.surfaces[8].clone().expect("primary");
        let backup = anm.secondary_surfaces[8].clone().expect("backup");
        assert_eq!(primary, backup);
        assert_eq!(primary.width, 4);
        assert_eq!(primary.height, 3);
        for y in 0..3usize {
            for x in 0..4usize {
                let o = (y * 4 + x) * 4;
                assert_eq!(&primary.rgba[o..o + 4], &frame[o..o + 4]);
            }
        }

        // A later capture releases the previous surface and replaces it.
        let mut small = vec![0u8; 2 * 2 * 4];
        for px in small.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[9, 8, 7, 6]);
        }
        assert!(anm.capture_to_surface(
            8, 0, 0, 2, 2, 0, 0, 2, 2, 2, 2, &small
        ));
        assert_eq!(anm.surface_info[8], (2, 2));
        assert_eq!(anm.surfaces[8].as_ref().expect("surface").rgba, small);

        // Failure releases any existing primary, as the target does before
        // checking GetBackBuffer/render-target creation.
        assert!(!anm.capture_to_surface(
            8, 0, 0, 2, 2, 0, 0, 2, 2, 0, 0, &[]
        ));
        assert!(anm.surfaces[8].is_none());
        assert!(anm.secondary_surfaces[8].is_none());
    }

    #[test]
    fn copy_texture_rect_copies_between_loaded_anm_texture_entries() {
        let mut rec = Recorder::new();
        let dest = rec.add_texture(4, 4, Arc::from(vec![0u8; 4 * 4 * 4]), Some("dst".into()));
        let source_pixels: Vec<u8> = (0..2usize * 2 * 4)
            .map(|i| (i * 7 + 1) as u8)
            .collect();
        let src = rec.add_texture(2, 2, Arc::from(source_pixels.clone()), Some("src".into()));
        let mut anm = AnmManager::new();
        anm.loadeds.push(AnmLoaded {
            file_index: 5,
            path: "dst.anm".into(),
            chunks: Vec::new(),
            sprites: Vec::new(),
            scripts: Vec::new(),
            textures: vec![dest],
        });
        anm.loadeds.push(AnmLoaded {
            file_index: 6,
            path: "src.anm".into(),
            chunks: Vec::new(),
            sprites: Vec::new(),
            scripts: Vec::new(),
            textures: vec![src],
        });
        assert!(anm.copy_texture_rect(
            &mut rec, 5, 0, 6, 0, 1, 1, 3, 3, 0, 0, 2, 2
        ));
        let data = &rec.textures[dest.index()];
        for y in 0..2usize {
            for x in 0..2usize {
                let d = ((y + 1) * 4 + (x + 1)) * 4;
                let s = (y * 2 + x) * 4;
                assert_eq!(&data.rgba[d..d + 4], &source_pixels[s..s + 4]);
            }
        }
        assert_eq!(&data.rgba[0..4], &[0, 0, 0, 0]);
        assert!(!anm.copy_texture_rect(
            &mut rec, 5, 0, 99, 0, 0, 0, 1, 1, 0, 0, 1, 1
        ));
    }
    #[test]
    fn anm_rectangle_helpers_emit_untextured_colored_quads() {
        use crate::core::types::FloatRect;
        use crate::out::drawlist::DrawCmd;

        let rect = FloatRect {
            left: 10.5,
            top: 20.0,
            right: 110.5,
            bottom: 70.25,
        };
        let mut rec = Recorder::new();
        draw_colored_rectangle(&mut rec, rect, 0x8033_cc99);
        match &rec.cmds[0] {
            DrawCmd::Quad {
                texture: None,
                vertices,
                blend: Blend::Alpha,
                point_filter: false,
            } => {
                for vertex in vertices {
                    assert_eq!(vertex.color, [0x99, 0xcc, 0x33, 0x80]);
                }
                assert_eq!(vertices[0].pos[1], 1.0 - 20.0 / 240.0);
                assert_eq!(vertices[3].pos[1], 1.0 - 70.25 / 240.0);
            }
            other => unreachable!("unexpected command: {other:?}"),
        }

        rec.begin_frame();
        draw_gradient_rectangle(
            &mut rec,
            rect,
            [0xff00_0001, 0xff00_0100, 0xff01_0000, 0xff11_2233],
        );
        match &rec.cmds[0] {
            DrawCmd::Quad {
                texture: None,
                vertices,
                blend: Blend::Alpha,
                ..
            } => {
                assert_eq!(vertices[0].color, [0x01, 0x00, 0x00, 0xff]);
                assert_eq!(vertices[1].color, [0x00, 0x01, 0x00, 0xff]);
                assert_eq!(vertices[2].color, [0x00, 0x00, 0x01, 0xff]);
                assert_eq!(vertices[3].color, [0x33, 0x22, 0x11, 0xff]);
            }
            other => unreachable!("unexpected command: {other:?}"),
        }
    }

}
