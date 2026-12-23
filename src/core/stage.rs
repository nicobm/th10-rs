//! TH10 `.std` stage runtime (`StageScript.cpp` 0x403C80, `StageLifecycle.cpp`,
//! `StageDraw.cpp`).
//!
//! Implements the stage camera/fog interpolation state, stage script opcodes
//! 0..14, object VM updates, instance drawing and the camera matrix setup.

use crate::core::anm::{AnmManager, AnmVm, F_UPDATE_SCALE};
use crate::core::fmath;
use crate::core::timer::Timer;
use crate::core::types::{Color, Float3, Matrix};
use crate::formats::std::{
    Primitive, ScriptInstruction, StageData, StageHeader, StageObject, Vec3,
};
use crate::out::drawlist::{Rect, Recorder};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StageFog {
    pub start: f32,
    pub end: f32,
    pub blue: f32,
    pub green: f32,
    pub red: f32,
    pub alpha: f32,
    pub packed_color: u32,
}

impl StageFog {
    pub fn set(mut self, start: f32, end: f32, blue: f32, green: f32, red: f32, alpha: f32) -> Self {
        self.start = start;
        self.end = end;
        self.blue = blue;
        self.green = green;
        self.red = red;
        self.alpha = alpha;
        let bytes = [
            blue as i32 as u8,
            green as i32 as u8,
            red as i32 as u8,
            alpha as i32 as u8,
        ];
        self.packed_color = u32::from_le_bytes(bytes);
        self
    }

    pub fn new(start: f32, end: f32, blue: f32, green: f32, red: f32, alpha: f32) -> Self {
        Self::default().set(start, end, blue, green, red, alpha)
    }

    pub fn add(self, other: Self) -> Self {
        Self::new(
            self.start + other.start,
            self.end + other.end,
            self.blue + other.blue,
            self.green + other.green,
            self.red + other.red,
            self.alpha + other.alpha,
        )
    }

    pub fn sub(self, other: Self) -> Self {
        Self::new(
            self.start - other.start,
            self.end - other.end,
            self.blue - other.blue,
            self.green - other.green,
            self.red - other.red,
            self.alpha - other.alpha,
        )
    }

    pub fn scale(self, s: f32) -> Self {
        Self::new(
            self.start * s,
            self.end * s,
            self.blue * s,
            self.green * s,
            self.red * s,
            self.alpha * s,
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FogInterpolation {
    pub initial: StageFog,
    pub final_value: StageFog,
    pub initial_tangent: StageFog,
    pub final_tangent: StageFog,
    pub timer: Timer,
    pub duration: i32,
    pub mode: i32,
}

impl FogInterpolation {
    pub fn evaluate(&mut self) -> StageFog {
        if self.duration > 0 {
            self.timer.tick();
            if self.timer.current >= self.duration {
                self.timer.set_current(self.duration);
                self.duration = 0;
                return if self.mode == 7 {
                    self.initial
                } else {
                    self.final_value
                };
            }
        }
        if self.mode == 7 {
            let v = self.initial;
            self.initial = v.add(self.final_value);
            return self.initial;
        }
        if self.mode == 17 {
            let v = self.initial;
            self.initial = v.add(self.final_tangent);
            self.final_tangent = self.final_tangent.add(self.final_value);
            return self.initial;
        }
        if self.mode == 8 {
            let value = self.timer.subframe / self.duration as f32;
            let twice = value + value;
            let minus_one = value - 1.0;
            let initial_weight = (1.0 + twice) * minus_one * minus_one;
            let final_weight = (3.0 - twice) * value * value;
            let initial_tangent_weight = (1.0 - value) * (1.0 - value) * value;
            let final_tangent_weight = minus_one * value * value;
            return self
                .initial
                .scale(initial_weight)
                .add(self.final_value.scale(final_weight))
                .add(self.initial_tangent.scale(initial_tangent_weight))
                .add(self.final_tangent.scale(final_tangent_weight));
        }
        let value = fmath::calculate_anm_interpolation(
            self.mode,
            self.timer.subframe,
            self.duration as f32,
        );
        self.final_value
            .sub(self.initial)
            .scale(value)
            .add(self.initial)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageCamera {
    pub position: Float3,
    pub direction: Float3,
    pub up: Float3,
    pub normalized_direction: Float3,
    pub camera_right: Float3,
    pub rocking_offset: Float3,
    pub value_048: f32,
    pub view_matrix: Matrix,
    pub projection_matrix: Matrix,
    pub viewport: Rect,
    pub viewport_min_z: f32,
    pub viewport_max_z: f32,
    pub value_0e4: u32,
    pub value_0e8: f32,
    pub value_0ec: f32,
    pub position_delta: Float3,
    pub fog: StageFog,
}

impl Default for StageCamera {
    fn default() -> Self {
        Self {
            position: Float3::new(0.0, 0.0, 1000.0),
            direction: Float3::ZERO,
            up: Float3::new(0.0, 1.0, 0.0),
            normalized_direction: Float3::ZERO,
            camera_right: Float3::ZERO,
            rocking_offset: Float3::ZERO,
            value_048: 0.523_598_8,
            view_matrix: Matrix::identity(),
            projection_matrix: Matrix::identity(),
            viewport: Rect::PLAYFIELD,
            viewport_min_z: 0.0,
            viewport_max_z: 1.0,
            value_0e4: 0,
            value_0e8: 0.0,
            value_0ec: 0.0,
            position_delta: Float3::ZERO,
            fog: StageFog::default(),
        }
    }
}

impl StageCamera {
    /// `StageResetPublishedCameras` (0x4216F0): default for the secondary
    /// full-screen 640x480 camera view.
    pub fn secondary_default() -> Self {
        Self {
            position: Float3::new(0.0, 0.0, 1000.0),
            direction: Float3::ZERO,
            up: Float3::new(0.0, 1.0, 0.0),
            value_048: 0.523_598_8,
            viewport: Rect::new(0.0, 0.0, 640.0, 480.0),
            viewport_min_z: 0.0,
            viewport_max_z: 1.0,
            value_0e4: 1,
            rocking_offset: Float3::ZERO,
            ..Self::default()
        }
    }

    /// `StageResetPublishedCameras` (0x4216F0): resets both adjacent
    /// published camera views and returns `(published, secondary)`.
    pub fn reset_published_cameras() -> (Self, Self) {
        (Self::default(), Self::secondary_default())
    }

    /// `StageCameraStateView::ConfigureCamera`.
    pub fn configure(&mut self) {
        let eye = self.position.add(self.rocking_offset);
        let at = self.position.add(self.direction);
        self.view_matrix = look_at_lh(eye, at, self.up);
        let aspect = if self.viewport.h > 0.0 {
            self.viewport.w / self.viewport.h
        } else {
            1.0
        };
        self.projection_matrix = perspective_fov_lh(self.value_048, aspect, 30.0, 1800.0);
        let cross = [
            self.direction.y * self.up.z - self.direction.z * self.up.y,
            self.direction.z * self.up.x - self.direction.x * self.up.z,
            self.direction.x * self.up.y - self.direction.y * self.up.x,
        ];
        let len = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
        self.camera_right = if len != 0.0 {
            Float3::new(cross[0] / len, cross[1] / len, cross[2] / len)
        } else {
            Float3::ZERO
        };
    }

    /// D3D `D3DXVec3Project` for a world point using this camera.
    pub fn project(&self, p: Float3, world: &Matrix) -> Float3 {
        let v = world.transform_point(p);
        let out = Vec3 {
            x: v.x,
            y: v.y,
            z: v.z,
        };
        let f = &self.view_matrix.values;
        let vx = out.x * f[0] + out.y * f[4] + out.z * f[8] + f[12];
        let vy = out.x * f[1] + out.y * f[5] + out.z * f[9] + f[13];
        let vz = out.x * f[2] + out.y * f[6] + out.z * f[10] + f[14];
        let vw = out.x * f[3] + out.y * f[7] + out.z * f[11] + f[15];
        let p = &self.projection_matrix.values;
        let px = vx * p[0] + vy * p[4] + vz * p[8] + vw * p[12];
        let py = vx * p[1] + vy * p[5] + vz * p[9] + vw * p[13];
        let pz = vx * p[2] + vy * p[6] + vz * p[10] + vw * p[14];
        let pw = vx * p[3] + vy * p[7] + vz * p[11] + vw * p[15];
        if pw == 0.0 {
            return Float3::new(0.0, 0.0, 0.0);
        }
        let ndc_x = px / pw;
        let ndc_y = py / pw;
        let ndc_z = pz / pw;
        Float3::new(
            (ndc_x + 1.0) * 0.5 * self.viewport.w + self.viewport.x,
            (1.0 - ndc_y) * 0.5 * self.viewport.h + self.viewport.y,
            ndc_z,
        )
    }
}

fn look_at_lh(eye: Float3, at: Float3, up: Float3) -> Matrix {
    let z = at.sub(eye);
    let z = if z.length() != 0.0 {
        z.scale(1.0 / z.length())
    } else {
        Float3::ZERO
    };
    let x = [
        up.y * z.z - up.z * z.y,
        up.z * z.x - up.x * z.z,
        up.x * z.y - up.y * z.x,
    ];
    let x_len = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
    let (x0, x1, x2) = if x_len != 0.0 {
        (x[0] / x_len, x[1] / x_len, x[2] / x_len)
    } else {
        (0.0, 0.0, 0.0)
    };
    let y = [
        z.y * x2 - z.z * x1,
        z.z * x0 - z.x * x2,
        z.x * x1 - z.y * x0,
    ];
    Matrix {
        values: [
            x0,
            y[0],
            z.x,
            0.0,
            x1,
            y[1],
            z.y,
            0.0,
            x2,
            y[2],
            z.z,
            0.0,
            -(x0 * eye.x + x1 * eye.y + x2 * eye.z),
            -(y[0] * eye.x + y[1] * eye.y + y[2] * eye.z),
            -(z.x * eye.x + z.y * eye.y + z.z * eye.z),
            1.0,
        ],
    }
}

fn perspective_fov_lh(fov: f32, aspect: f32, near: f32, far: f32) -> Matrix {
    let y_scale = fmath::cos_f(fov * 0.5) / fmath::sin_f(fov * 0.5);
    let x_scale = if aspect != 0.0 { y_scale / aspect } else { y_scale };
    let range = far / (far - near);
    Matrix {
        values: [
            x_scale,
            0.0,
            0.0,
            0.0,
            0.0,
            y_scale,
            0.0,
            0.0,
            0.0,
            0.0,
            range,
            1.0,
            0.0,
            0.0,
            -range * near,
            0.0,
        ],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageInstruction {
    pub time: i32,
    pub opcode: i16,
    pub byte_size: i16,
    pub args: [i32; 11],
}

impl StageInstruction {
    pub fn parse(script: &[u8], off: usize) -> Option<Self> {
        let h = ScriptInstruction::parse(script, off)?;
        let mut args = [0i32; 11];
        for (i, a) in args.iter_mut().enumerate() {
            *a = ScriptInstruction::args_i32(script, off, i).unwrap_or(0);
        }
        Some(Self {
            time: h.time,
            opcode: h.opcode,
            byte_size: h.byte_size,
            args,
        })
    }

    pub fn float(&self, index: usize) -> f32 {
        f32::from_bits(self.args.get(index).copied().unwrap_or(0) as u32)
    }
}

/// Deferred `StageCreateTransitionEffect` request emitted by stage draw
/// callbacks (`GameEnterMenuState`, `StageDrawEarly`) for the app to apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageTransitionRequest {
    pub priority: i32,
    pub kind: i32,
    pub frames: i32,
    pub value0: u32,
    pub value1: u32,
    pub value2: u32,
}

#[derive(Clone, Debug)]
pub struct Stage {
    pub header: StageHeader,
    pub objects: Vec<StageObject>,
    pub instances: Vec<crate::formats::std::Instance>,
    pub script_base: Vec<u8>,
    pub instruction_offset: usize,
    pub rocking_mode: u8,
    pub rocking_timer: Timer,
    pub script_timer: Timer,
    pub direction_interpolation: crate::core::anm::Float3Interpolation,
    pub position_interpolation: crate::core::anm::Float3Interpolation,
    pub fog_interpolation: FogInterpolation,
    pub anm: Option<usize>,
    pub object_vms: Vec<AnmVm>,
    pub script_vms: [AnmVm; 8],
    pub auxiliary_vms: [AnmVm; 3],
    pub cull_distance_squared: f32,
    pub tint: u32,
    pub auxiliary_active: i32,
    pub auxiliary_position: Float3,
    pub auxiliary_direction: Float3,
    pub visible_object_count: i32,
    pub culled_object_count: i32,
    pub draw_count: i32,
    pub flags: u32,
    pub transition_timer: Timer,
    pub frame: i32,
    pub clear_color: u32,
    pub unknown_1ee4: i32,
    pub unknown_2a30: i32,
    pub pending_transitions: Vec<StageTransitionRequest>,
    pub camera: StageCamera,
    pub published_camera: StageCamera,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            header: StageHeader {
                object_count: 0,
                object_vm_count: 0,
                instances_offset: 0,
                script_offset: 0,
                unknown_00c: 0,
                anm_path: String::new(),
            },
            objects: Vec::new(),
            instances: Vec::new(),
            script_base: Vec::new(),
            instruction_offset: 0,
            rocking_mode: 0,
            rocking_timer: Timer::new(),
            script_timer: Timer::new(),
            direction_interpolation: Default::default(),
            position_interpolation: Default::default(),
            fog_interpolation: Default::default(),
            anm: None,
            object_vms: Vec::new(),
            script_vms: std::array::from_fn(|_| AnmVm::default()),
            auxiliary_vms: std::array::from_fn(|_| AnmVm::default()),
            cull_distance_squared: 0.0,
            tint: 0,
            auxiliary_active: 0,
            auxiliary_position: Float3::ZERO,
            auxiliary_direction: Float3::ZERO,
            visible_object_count: 0,
            culled_object_count: 0,
            draw_count: 0,
            flags: 0,
            transition_timer: Timer::new(),
            frame: 0,
            clear_color: 0,
            unknown_1ee4: 0,
            unknown_2a30: 0,
            pending_transitions: Vec::new(),
            camera: StageCamera::default(),
            published_camera: StageCamera::default(),
        }
    }
}

impl Stage {
    /// Builds a stage from parsed `.std` data. The `anm` loaded id must be set
    /// by the caller after preloading `header.anm_path`.
    pub fn from_data(data: StageData) -> Self {
        let script_base = data.raw[data.script_offset..].to_vec();
        let mut stage = Self {
            header: data.header.clone(),
            objects: data.objects,
            instances: data.instances,
            script_base,
            ..Self::default()
        };
        stage.reset_camera();
        stage
    }

    pub fn reset_camera(&mut self) {
        let (published, _secondary) = StageCamera::reset_published_cameras();
        self.camera = published;
        self.published_camera = published;
        self.camera.position = Float3::new(0.0, 0.0, -600.0);
        self.camera.direction = Float3::new(0.0, 300.0, 600.0);
        self.camera.up = Float3::new(0.0, 1.0, 0.0);
        self.camera.rocking_offset = Float3::ZERO;
        self.cull_distance_squared = 9_610_000.0;
        self.frame = 0;
        self.script_timer.set_current(0);
        self.flags |= 1;
        self.direction_interpolation.duration = 0;
        self.position_interpolation.duration = 0;
        self.fog_interpolation.duration = 0;
    }

    /// `GamePrepareAnimationSlots` (0x404450): starts each object VM on the
    /// script index stored in its first primitive and resets the stage script.
    pub fn prepare_animation_slots(&mut self, mgr: &mut AnmManager) {
        let Some(loaded_id) = self.anm else {
            return;
        };
        let vm_total = self.header.object_vm_count.max(0) as usize;
        self.object_vms.clear();
        self.object_vms
            .resize_with(vm_total, || {
                let mut vm = AnmVm::default();
                vm.initialize();
                vm
            });
        let mut vm_index = 0usize;
        for object in &mut self.objects {
            object.flags = 1;
            for primitive in &mut object.primitives {
                let script_index = primitive.header().unknown_004 as i32;
                if let Some(vm) = self.object_vms.get_mut(vm_index) {
                    mgr.start_loaded_script_ref(vm, loaded_id, script_index);
                    match primitive {
                        Primitive::Quad { header, .. } | Primitive::Other { header, .. } => {
                            header.vm_index = vm_index as i16;
                        }
                    }
                }
                vm_index += 1;
            }
        }
        self.instruction_offset = 0;
    }

    pub fn update_object_vms(&mut self, mgr: &mut AnmManager) {
        for object in &mut self.objects {
            if object.flags & 1 == 0 {
                continue;
            }
            let mut active = 0;
            for primitive in &object.primitives {
                let index = primitive.header().vm_index.max(0) as usize;
                if let Some(vm) = self.object_vms.get_mut(index) {
                    mgr.execute_standalone_vm(vm);
                    if vm.current_instruction.is_some() {
                        active += 1;
                    }
                }
            }
            if active == 0 {
                object.flags &= !1;
            }
        }
    }

    /// `StageExecuteScript` (0x403C80).
    pub fn execute_script(&mut self, mgr: &mut AnmManager) {
        let mut skip_tick = false;
        loop {
            let Some(ins) = StageInstruction::parse(&self.script_base, self.instruction_offset)
            else {
                break;
            };
            if ins.time > self.script_timer.current {
                break;
            }
            let mut consumed = true;
            match ins.opcode {
                0 => {
                    skip_tick = true;
                    break;
                }
                1 => {
                    self.script_timer.set_current(ins.args[1]);
                    let target = ins.args[0];
                    if target < 0 {
                        break;
                    }
                    self.instruction_offset = target as usize;
                    consumed = false;
                }
                2 => {
                    self.camera.position_delta = self.camera.position;
                    self.camera.position = Float3::new(ins.float(0), ins.float(1), ins.float(2));
                    self.camera.position_delta =
                        self.camera.position.sub(self.camera.position_delta);
                }
                3 => {
                    self.position_interpolation.duration = ins.args[0];
                    self.position_interpolation.mode = ins.args[1];
                    self.position_interpolation.initial = self.camera.position;
                    self.position_interpolation.final_value =
                        Float3::new(ins.float(2), ins.float(3), ins.float(4));
                    self.position_interpolation.reset_timer();
                }
                4 => {
                    self.camera.direction = Float3::new(ins.float(0), ins.float(1), ins.float(2));
                }
                5 => {
                    self.direction_interpolation.duration = ins.args[0];
                    self.direction_interpolation.mode = ins.args[1];
                    self.direction_interpolation.initial = self.camera.direction;
                    self.direction_interpolation.final_value =
                        Float3::new(ins.float(2), ins.float(3), ins.float(4));
                    self.direction_interpolation.reset_timer();
                }
                6 => {
                    self.camera.up = Float3::new(ins.float(0), ins.float(1), ins.float(2));
                }
                7 => {
                    self.camera.value_048 = ins.float(0);
                }
                8 => {
                    self.camera.fog.packed_color = ins.args[0] as u32;
                    let [b, g, r, a] = self.camera.fog.packed_color.to_le_bytes();
                    self.camera.fog.blue = f32::from(b);
                    self.camera.fog.green = f32::from(g);
                    self.camera.fog.red = f32::from(r);
                    self.camera.fog.alpha = f32::from(a);
                    self.camera.fog.start = ins.float(1);
                    self.camera.fog.end = ins.float(2);
                }
                9 => {
                    let bytes = ins.args[2].to_le_bytes();
                    let final_fog = StageFog::new(
                        ins.float(3),
                        ins.float(4),
                        f32::from(bytes[0]),
                        f32::from(bytes[1]),
                        f32::from(bytes[2]),
                        f32::from(bytes[3]),
                    );
                    self.fog_interpolation.duration = ins.args[0];
                    self.fog_interpolation.mode = ins.args[1];
                    self.fog_interpolation.initial = self.camera.fog;
                    self.fog_interpolation.final_value = final_fog;
                    self.fog_interpolation.timer.set_current(0);
                }
                10 => {
                    self.position_interpolation.duration = ins.args[0];
                    self.position_interpolation.initial = self.camera.position;
                    self.position_interpolation.initial_tangent =
                        Float3::new(ins.float(2), ins.float(3), ins.float(4));
                    self.position_interpolation.final_value =
                        Float3::new(ins.float(5), ins.float(6), ins.float(7));
                    self.position_interpolation.mode = 8;
                    self.position_interpolation.final_tangent =
                        Float3::new(ins.float(8), ins.float(9), ins.float(10));
                    self.position_interpolation.reset_timer();
                }
                11 => {
                    self.direction_interpolation.duration = ins.args[0];
                    self.direction_interpolation.initial = self.camera.direction;
                    self.direction_interpolation.initial_tangent =
                        Float3::new(ins.float(2), ins.float(3), ins.float(4));
                    self.direction_interpolation.final_value =
                        Float3::new(ins.float(5), ins.float(6), ins.float(7));
                    self.direction_interpolation.mode = 8;
                    self.direction_interpolation.final_tangent =
                        Float3::new(ins.float(8), ins.float(9), ins.float(10));
                    self.direction_interpolation.reset_timer();
                }
                12 => {
                    self.rocking_mode = ins.args[0] as u8;
                    self.rocking_timer.set_current(0);
                }
                13 => {
                    self.clear_color = ins.args[0] as u32;
                }
                14 => {
                    let vm_index = ins.args[0];
                    let script_index = ins.args[1];
                    if let Some(vm) = usize::try_from(vm_index)
                        .ok()
                        .and_then(|i| self.script_vms.get_mut(i))
                    {
                        if script_index >= 0 {
                            if let Some(loaded_id) = self.anm {
                                mgr.start_loaded_script_ref(vm, loaded_id, script_index);
                            }
                        } else {
                            vm.set_flag(crate::core::anm::F_VISIBLE, false);
                        }
                    }
                }
                _ => {}
            }
            if consumed {
                let size = ins.byte_size;
                if size <= 0 {
                    break;
                }
                self.instruction_offset = self.instruction_offset.wrapping_add(size as usize);
            }
            if self.instruction_offset >= self.script_base.len() {
                break;
            }
        }
        if !skip_tick {
            self.script_timer.tick();
        }
        if self.direction_interpolation.duration != 0 {
            self.camera.direction = self.direction_interpolation.evaluate();
        }
        if self.position_interpolation.duration != 0 {
            self.camera.position = self.position_interpolation.evaluate();
        }
        if self.fog_interpolation.duration != 0 {
            self.camera.fog = self.fog_interpolation.evaluate();
        }
        if self.rocking_mode != 0 && self.rocking_mode == 1 {
            self.camera.rocking_offset.x = fmath::sin_f(
                self.rocking_timer.subframe * 0.012_271_847 - 3.141_592_7,
            ) * -100.0;
            self.rocking_timer.tick();
            if self.rocking_timer.current >= 512 {
                self.rocking_timer.set_current(0);
            }
        }
    }

    /// `StageScriptView::Update` (0x402720).
    pub fn update(&mut self, mgr: &mut AnmManager) -> i32 {
        if self.flags & 8 != 0 || (self.flags & 4 != 0 && self.transition_timer.current >= 60) {
            return 1;
        }
        self.camera.position_delta = Float3::ZERO;
        self.camera.value_0e8 = 0.0;
        self.camera.value_0ec = 0.0;
        let n = self.camera.direction.normalized();
        self.camera.normalized_direction = Float3::new(n[0], n[1], n[2]);
        self.tint = 0x808080;
        self.update_object_vms(mgr);
        self.execute_script(mgr);
        for vm in &mut self.script_vms {
            mgr.execute_standalone_vm(vm);
        }
        if self.auxiliary_active != 0 {
            let saved = crate::core::timer::anm_game_speed();
            crate::core::timer::set_anm_game_speed(1.0);
            for vm in &mut self.auxiliary_vms {
                mgr.execute_standalone_vm(vm);
            }
            crate::core::timer::set_anm_game_speed(saved);
        }
        self.auxiliary_active = 0;
        self.published_camera = self.camera;
        mgr.publish_stage_camera(&self.published_camera);
        self.frame = self.frame.wrapping_add(1);
        1
    }

    /// `StageObjectView::BoundsCulled` (0x403090): distance reject followed
    /// by projecting all eight object bounds corners and checking the
    /// playfield screen rectangle. The target leaves `minimumX` above
    /// `maximumX` until a corner in front of the camera updates it.
    pub fn bounds_culled(
        object: &crate::formats::std::StageObject,
        instance_position: Float3,
        camera: &StageCamera,
        cull_distance_squared: f32,
    ) -> bool {
        let object_position = Float3::new(
            object.position.x,
            object.position.y,
            object.position.z,
        );
        let delta = object_position
            .add(instance_position)
            .sub(camera.position.add(camera.rocking_offset));
        if delta.x * delta.x + delta.y * delta.y + delta.z * delta.z > cull_distance_squared {
            return true;
        }
        let half = Float3::new(
            object.extent.x * 0.5,
            object.extent.y * 0.5,
            object.extent.z * 0.5,
        );
        let corners = [
            Float3::new(object_position.x + half.x, object_position.y + half.y, object_position.z + half.z),
            Float3::new(object_position.x + half.x, object_position.y + half.y, object_position.z - half.z),
            Float3::new(object_position.x + half.x, object_position.y - half.y, object_position.z + half.z),
            Float3::new(object_position.x + half.x, object_position.y - half.y, object_position.z - half.z),
            Float3::new(object_position.x - half.x, object_position.y + half.y, object_position.z + half.z),
            Float3::new(object_position.x - half.x, object_position.y + half.y, object_position.z - half.z),
            Float3::new(object_position.x - half.x, object_position.y - half.y, object_position.z + half.z),
            Float3::new(object_position.x - half.x, object_position.y - half.y, object_position.z - half.z),
        ];
        let world = Matrix::translation(instance_position.x, instance_position.y, instance_position.z);
        let mut minimum_x = 424.0f32;
        let mut maximum_x = 24.0f32;
        let mut minimum_y = 472.0f32;
        let mut maximum_y = 8.0f32;
        for corner in corners {
            let projected = camera.project(corner, &world);
            if projected.z >= 0.0 && projected.z <= 1.0 {
                if projected.x < minimum_x {
                    minimum_x = projected.x;
                } else if projected.x > maximum_x {
                    maximum_x = projected.x;
                }
                if projected.y < minimum_y {
                    minimum_y = projected.y;
                } else if projected.y > maximum_y {
                    maximum_y = projected.y;
                }
            }
        }
        !(maximum_x >= 32.0
            && minimum_x <= 416.0
            && maximum_y >= 16.0
            && minimum_y <= 464.0)
    }

    /// `StageDrawInstances` (0x403A30).
    pub fn draw_instances(
        &mut self,
        layer: i32,
        mgr: &mut AnmManager,
        rec: &mut Recorder,
    ) {
        self.published_camera.configure();
        mgr.install_stage_camera(self.published_camera);
        mgr.current_camera_mode = 1;
        let mut visible = 0;
        let mut culled = 0;
        let mut draws = 0;
        let objects = self.objects.clone();
        let instances = self.instances.clone();
        for instance in instances {
            let Some(object) = objects.get(instance.object_index.max(0) as usize) else {
                continue;
            };
            if (object.layer as i8) as i32 != layer {
                continue;
            }
            let position = Float3::new(instance.position.x, instance.position.y, instance.position.z);
            if Self::bounds_culled(
                object,
                position,
                &self.published_camera,
                self.cull_distance_squared,
            ) {
                culled += 1;
                continue;
            }
            for primitive in &object.primitives {
                let vm_index = primitive.header().vm_index.max(0) as usize;
                let Some(vm) = self.object_vms.get_mut(vm_index) else {
                    continue;
                };
                if primitive.header().kind == 0 {
                    if let Primitive::Quad {
                        position: quad_pos,
                        width,
                        height,
                        ..
                    } = primitive
                    {
                        if (vm.flags & 0x3c00000) >= 0x1000000 {
                            vm.position_offset.x = quad_pos.x + instance.position.x;
                            vm.position_offset.y = quad_pos.y + instance.position.y;
                            vm.position_offset.z = quad_pos.z + instance.position.z;
                            if *width != 0.0 && vm.sprite_width != 0.0 {
                                vm.scale_x = *width / vm.sprite_width;
                                vm.set_flag(F_UPDATE_SCALE, true);
                            }
                            if *height != 0.0 && vm.sprite_height != 0.0 {
                                vm.scale_y = *height / vm.sprite_height;
                                vm.set_flag(F_UPDATE_SCALE, true);
                            }
                        }
                    }
                    mgr.fog_enabled = (vm.flags & 0x3c00000) == 0x2000000;
                    mgr.draw_external_vm(vm, rec);
                    draws += 1;
                }
            }
            visible += 1;
        }
        self.visible_object_count += visible;
        self.culled_object_count += culled;
        self.draw_count += draws;
    }

    /// `StageScriptView::~StageScriptView` (0x402440): release dynamic stage
    /// storage and, when requested, release ANM slot `(unknown2A30 & 1) + 4`.
    pub fn cleanup(&mut self, anm: Option<&mut AnmManager>) {
        self.object_vms.clear();
        self.objects.clear();
        self.instances.clear();
        self.script_base.clear();
        self.pending_transitions.clear();
        self.anm = None;
        if let Some(anm) = anm {
            anm.release_anm((4 + (self.unknown_2a30 & 1)) as usize);
        }
    }

    /// `GameEnterMenuState` (0x404530): spawn stage transition priority 15,
    /// kind 2, 30 frames; set transition timer to 30 and flag bit 1.
    pub fn enter_menu_state(&mut self) -> StageTransitionRequest {
        let request = StageTransitionRequest {
            priority: 15,
            kind: 2,
            frames: 30,
            value0: 0,
            value1: 0,
            value2: 0,
        };
        self.pending_transitions.push(request);
        self.transition_timer.set_current(30);
        self.flags |= 2;
        request
    }

    fn restore_mix_color(&self, mgr: &mut AnmManager) {
        mgr.mix_color = if self.auxiliary_active != 0 {
            Some(Color::from_argb(0xff40_4040))
        } else {
            None
        };
    }

    /// `StageDrawEarly` (0x402850): fog clear/setup, transition/tint state,
    /// viewport/fog render state and instance layers 0..7.
    pub fn draw_early(&mut self, mgr: &mut AnmManager, rec: &mut Recorder) -> i32 {
        if self.flags & 8 != 0 {
            return 1;
        }
        if self.flags & 4 == 0 || self.transition_timer.current < 60 {
            self.camera.value_0e8 = self.published_camera.value_0e8;
            self.camera.value_0ec = self.published_camera.value_0ec;
            self.published_camera = self.camera;
            self.published_camera.configure();
            mgr.install_stage_camera(self.published_camera);
            rec.set_scissor(Some(Rect::PLAYFIELD));
            // The target clears the playfield to the fog RGB (or black while
            // the early transition frame is below 34).
            let fog = self.camera.fog.packed_color;
            let clear = if self.flags & 4 != 0 && self.frame < 34 {
                [0, 0, 0, 255]
            } else {
                [fog as u8, (fog >> 8) as u8, (fog >> 16) as u8, 255]
            };
            rec.clear(Rect::PLAYFIELD, clear);
        }
        if self.flags & 4 != 0 {
            if self.transition_timer.current < 30 {
                self.pending_transitions.push(StageTransitionRequest {
                    priority: 15,
                    kind: 3,
                    frames: 30,
                    value0: 0,
                    value1: 0,
                    value2: 0,
                });
                self.flags |= 1;
                self.transition_timer.set_current(1);
            } else {
                self.tint &= 0x00ff_ffff;
                self.flags &= !1;
            }
        }
        if self.tint >> 24 != 0 {
            mgr.mix_color = Some(Color::from_argb(self.tint));
        }
        self.visible_object_count = 0;
        self.culled_object_count = 0;
        self.draw_count = 0;
        if self.flags & 1 != 0 {
            if self.script_vms[0].loaded_sprite.is_some() {
                mgr.fog_enabled = false;
                for vm in &mut self.script_vms {
                    if vm.loaded_sprite.is_some() {
                        mgr.draw_external_vm(vm, rec);
                    }
                }
            }
            mgr.fog_enabled = true;
            for layer in 0..8 {
                self.draw_instances(layer, mgr, rec);
            }
            if self.unknown_1ee4 != 0 {
                self.unknown_1ee4 += 1;
            }
        }
        self.restore_mix_color(mgr);
        mgr.fog_enabled = false;
        1
    }

    /// `StageDrawLate` (0x402CA0): late layers 17/18, layer-8..11 instances,
    /// mix/fog restore and transition countdown/tint completion.
    pub fn draw_late(&mut self, mgr: &mut AnmManager, rec: &mut Recorder) -> i32 {
        if self.flags & 8 != 0 {
            return 1;
        }
        if self.flags & 4 == 0 || self.transition_timer.current < 60 {
            self.camera.value_0e8 = self.published_camera.value_0e8;
            self.camera.value_0ec = self.published_camera.value_0ec;
            self.published_camera = self.camera;
            self.published_camera.configure();
            mgr.install_stage_camera(self.published_camera);
            mgr.fog_enabled = true;
            mgr.draw_layer(17, rec);
            mgr.fog_enabled = false;
            mgr.draw_layer(18, rec);
        }
        if self.flags & 4 != 0 && self.transition_timer.current >= 30 {
            self.tint &= 0x00ff_ffff;
        }
        if self.flags & 1 != 0 {
            mgr.fog_enabled = true;
            for layer in 8..12 {
                self.draw_instances(layer, mgr, rec);
            }
        }
        self.restore_mix_color(mgr);
        if self.transition_timer.current > 0 {
            self.transition_timer.add(-1.0);
            if self.transition_timer.current <= 0 {
                if self.flags & 2 != 0 {
                    self.flags |= 8;
                }
                self.tint = 0x00ff_ffff;
                self.flags &= !6;
            }
        }
        mgr.fog_enabled = false;
        1
    }
}

/// Bounds-culling and quad helper retained for tools/tests.
pub fn object_extents(position: Vec3, extent: Vec3) -> ([Float3; 2], Float3) {
    (
        [
            Float3::new(position.x - extent.x * 0.5, position.y - extent.y * 0.5, position.z),
            Float3::new(position.x + extent.x * 0.5, position.y + extent.y * 0.5, position.z),
        ],
        Float3::new(extent.x, extent.y, extent.z),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::std::Vec3;

    fn test_object(position: [f32; 3], extent: [f32; 3]) -> crate::formats::std::StageObject {
        crate::formats::std::StageObject {
            id: 0,
            layer: 0,
            flags: 0,
            position: Vec3 {
                x: position[0],
                y: position[1],
                z: position[2],
            },
            extent: Vec3 {
                x: extent[0],
                y: extent[1],
                z: extent[2],
            },
            primitives: Vec::new(),
        }
    }

    fn configured_camera() -> StageCamera {
        let mut camera = StageCamera::default();
        camera.position = Float3::new(0.0, 0.0, -600.0);
        camera.direction = Float3::new(0.0, 300.0, 600.0);
        camera.up = Float3::new(0.0, 1.0, 0.0);
        camera.configure();
        camera
    }

    #[test]
    fn published_and_secondary_camera_defaults_match_original() {
        let (published, secondary) = StageCamera::reset_published_cameras();
        assert_eq!(published.position, Float3::new(0.0, 0.0, 1000.0));
        assert_eq!(published.direction, Float3::ZERO);
        assert_eq!(published.up, Float3::new(0.0, 1.0, 0.0));
        assert_eq!(published.value_048, 0.523_598_8);
        assert_eq!(published.viewport, Rect::new(32.0, 16.0, 384.0, 448.0));
        assert_eq!(published.value_0e4, 0);
        assert_eq!(secondary.position, Float3::new(0.0, 0.0, 1000.0));
        assert_eq!(secondary.viewport, Rect::new(0.0, 0.0, 640.0, 480.0));
        assert_eq!(secondary.value_0e4, 1);
    }

    #[test]
    fn bounds_culling_projects_all_corners_and_rejects_far_or_offscreen_objects() {
        let camera = configured_camera();
        let visible = test_object([-32.0, 224.0, 0.0], [32.0, 32.0, 32.0]);
        assert!(!Stage::bounds_culled(
            &visible,
            Float3::ZERO,
            &camera,
            9_610_000.0
        ));
        // Distance rejection happens before the projected-bounds pass.
        let far = test_object([0.0, 0.0, 5000.0], [32.0, 32.0, 32.0]);
        assert!(Stage::bounds_culled(
            &far,
            Float3::ZERO,
            &camera,
            9_610_000.0
        ));
        // Well inside the distance sphere but behind the camera / outside
        // the projected playfield rectangle.
        let behind = test_object([0.0, 0.0, -1200.0], [32.0, 32.0, 32.0]);
        assert!(Stage::bounds_culled(
            &behind,
            Float3::ZERO,
            &camera,
            9_610_000.0
        ));
        // Instance translation participates in both the distance and world
        // projection, matching the target's D3DXMatrixTranslation input.
        let offscreen = test_object([4000.0, 224.0, 0.0], [32.0, 32.0, 32.0]);
        assert!(Stage::bounds_culled(
            &offscreen,
            Float3::ZERO,
            &camera,
            9_610_000.0
        ));
        assert!(!Stage::bounds_culled(
            &visible,
            Float3::new(0.0, 0.0, 0.0),
            &camera,
            f32::MAX
        ));
    }

    fn emit_stage(code: &mut Vec<u8>, time: i32, opcode: i16, args: &[u32]) {
        let size = 8 + args.len() * 4;
        let off = code.len();
        code.resize(off + size, 0);
        code[off..off + 4].copy_from_slice(&time.to_le_bytes());
        code[off + 4..off + 6].copy_from_slice(&opcode.to_le_bytes());
        code[off + 6..off + 8].copy_from_slice(&(size as i16).to_le_bytes());
        for (i, &arg) in args.iter().enumerate() {
            code[off + 8 + i * 4..off + 12 + i * 4].copy_from_slice(&arg.to_le_bytes());
        }
    }

    fn fbits(value: f32) -> u32 {
        value.to_bits()
    }

    #[test]
    fn stage_script_sets_camera_direction_fov_fog_and_clear_color() {
        let mut code = Vec::new();
        emit_stage(
            &mut code,
            0,
            2,
            &[fbits(10.0), fbits(20.0), fbits(30.0)],
        );
        emit_stage(&mut code, 0, 4, &[fbits(1.0), fbits(2.0), fbits(3.0)]);
        emit_stage(&mut code, 0, 6, &[fbits(0.0), fbits(1.0), fbits(0.5)]);
        emit_stage(&mut code, 0, 7, &[fbits(0.75)]);
        emit_stage(
            &mut code,
            0,
            8,
            &[0xff11_2233, fbits(15.0), fbits(250.0)],
        );
        emit_stage(&mut code, 0, 13, &[0x1234_5678]);
        let stop_off = code.len();
        emit_stage(&mut code, 0, 0, &[]);
        let mut stage = Stage::default();
        stage.script_base = code;
        let old_position = stage.camera.position;
        let mut mgr = AnmManager::new();
        stage.execute_script(&mut mgr);
        assert_eq!(stage.camera.position, Float3::new(10.0, 20.0, 30.0));
        assert_eq!(
            stage.camera.position_delta,
            stage.camera.position.sub(old_position)
        );
        assert_eq!(stage.camera.direction, Float3::new(1.0, 2.0, 3.0));
        assert_eq!(stage.camera.up, Float3::new(0.0, 1.0, 0.5));
        assert_eq!(stage.camera.value_048, 0.75);
        assert_eq!(stage.camera.fog.packed_color, 0xff11_2233);
        assert_eq!(stage.camera.fog.blue, 0x33 as f32);
        assert_eq!(stage.camera.fog.green, 0x22 as f32);
        assert_eq!(stage.camera.fog.red, 0x11 as f32);
        assert_eq!(stage.camera.fog.alpha, 255.0);
        assert_eq!(stage.camera.fog.start, 15.0);
        assert_eq!(stage.camera.fog.end, 250.0);
        assert_eq!(stage.clear_color, 0x1234_5678);
        // Opcode 0 stops without consuming the instruction or ticking timer.
        assert_eq!(stage.instruction_offset, stop_off);
        assert_eq!(stage.script_timer.current, 0);
    }

    #[test]
    fn stage_script_jump_sets_timer_and_target_offset() {
        let mut code = Vec::new();
        let target = 16usize;
        emit_stage(&mut code, 0, 1, &[target as u32, 7]);
        assert_eq!(code.len(), target);
        emit_stage(&mut code, 0, 0, &[]);
        let mut stage = Stage::default();
        stage.script_base = code;
        let mut mgr = AnmManager::new();
        stage.execute_script(&mut mgr);
        assert_eq!(stage.instruction_offset, target);
        assert_eq!(stage.script_timer.current, 7);
        assert_eq!(stage.script_timer.subframe, 7.0);
        assert_eq!(stage.script_timer.previous, 6);
    }

    #[test]
    fn fog_view_operations_and_interpolation_modes_match_target() {
        let fog = StageFog::new(1.0, 2.0, 3.5, 4.5, 5.5, 6.5);
        // Packed bytes truncate each channel via int conversion.
        assert_eq!(fog.packed_color, u32::from_le_bytes([3, 4, 5, 6]));
        let other = StageFog::new(0.25, 0.5, 1.0, 2.0, 3.0, 4.0);
        let sum = fog.add(other);
        assert_eq!(sum.start, 1.25);
        assert_eq!(sum.end, 2.5);
        assert_eq!(sum.blue, 4.5);
        assert_eq!(sum.alpha, 10.5);
        assert_eq!(sum.packed_color, u32::from_le_bytes([4, 6, 8, 10]));
        let diff = fog.sub(other);
        assert_eq!(diff.start, 0.75);
        assert_eq!(diff.end, 1.5);
        assert_eq!(diff.blue, 2.5);
        let scaled = fog.scale(2.0);
        assert_eq!(scaled.start, 2.0);
        assert_eq!(scaled.red, 11.0);
        assert_eq!(scaled.packed_color, u32::from_le_bytes([7, 9, 11, 13]));

        let initial = StageFog::new(1.0, 2.0, 3.0, 4.0, 5.0, 6.0);
        let final_value = StageFog::new(10.0, 20.0, 30.0, 40.0, 50.0, 60.0);
        let mut add = FogInterpolation {
            initial,
            final_value,
            duration: 0,
            mode: 7,
            ..FogInterpolation::default()
        };
        let first = add.evaluate();
        assert_eq!(first.start, 11.0);
        assert_eq!(first.end, 22.0);
        assert_eq!(first.blue, 33.0);
        let second = add.evaluate();
        assert_eq!(second.start, 21.0);
        assert_eq!(second.end, 42.0);

        let mut accel = FogInterpolation {
            initial,
            final_value,
            final_tangent: other,
            duration: 0,
            mode: 17,
            ..FogInterpolation::default()
        };
        let first = accel.evaluate();
        assert_eq!(first.start, 1.25);
        assert_eq!(first.end, 2.5);
        // initial += tangent; tangent += final
        let second = accel.evaluate();
        assert_eq!(second.start, 11.5);
        assert_eq!(second.end, 23.0);
    }

    fn quad_object(layer: u8, position: [f32; 3], extent: [f32; 3]) -> crate::formats::std::StageObject {
        use crate::formats::std::{Primitive, PrimitiveHeader, Vec3};
        crate::formats::std::StageObject {
            id: 1,
            layer,
            flags: 0,
            position: Vec3 {
                x: position[0],
                y: position[1],
                z: position[2],
            },
            extent: Vec3 {
                x: extent[0],
                y: extent[1],
                z: extent[2],
            },
            primitives: vec![Primitive::Quad {
                header: PrimitiveHeader {
                    kind: 0,
                    byte_size: 0x1c,
                    unknown_004: 0,
                    vm_index: 0,
                },
                position: Vec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                width: 64.0,
                height: 32.0,
            }],
        }
    }

    #[test]
    fn draw_instances_sets_camera_mode_fog_state_quad_scale_and_counts() {
        let mut stage = Stage::default();
        stage.objects = vec![quad_object(0, [-32.0, 224.0, 0.0], [32.0, 32.0, 32.0])];
        stage.instances = vec![crate::formats::std::Instance {
            object_index: 0,
            unknown_002: 0,
            position: crate::formats::std::Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        }];
        let mut vm = AnmVm::default();
        vm.flags |= 0x0200_0000;
        vm.sprite_width = 64.0;
        vm.sprite_height = 32.0;
        stage.object_vms = vec![vm];
        let mut camera = configured_camera();
        camera.fog = StageFog::new(100.0, 500.0, 11.0, 22.0, 33.0, 44.0);
        stage.published_camera = camera;
        stage.cull_distance_squared = 9_610_000.0;
        let mut mgr = AnmManager::new();
        let mut rec = Recorder::new();
        stage.draw_instances(0, &mut mgr, &mut rec);
        assert_eq!(mgr.current_camera_mode, 1);
        assert_eq!(mgr.background_camera_position, stage.published_camera.position);
        assert_eq!(
            mgr.photo_blend,
            crate::core::anm::AnmPhotoBlend::from_stage_fog(&stage.published_camera.fog)
        );
        assert!(mgr.fog_enabled);
        assert_eq!(stage.visible_object_count, 1);
        assert_eq!(stage.culled_object_count, 0);
        assert_eq!(stage.draw_count, 1);
        assert_eq!(stage.object_vms[0].scale_x, 1.0);
        assert_eq!(stage.object_vms[0].scale_y, 1.0);

        stage.object_vms[0].flags = 0x0100_0000;
        stage.draw_instances(0, &mut mgr, &mut rec);
        assert!(!mgr.fog_enabled);
        assert_eq!(stage.visible_object_count, 2);
        assert_eq!(stage.draw_count, 2);
    }

    #[test]
    fn stage_update_publishes_camera_and_fog_to_anm_globals() {
        let mut stage = Stage::default();
        stage.camera.position = Float3::new(10.0, 20.0, 30.0);
        stage.camera.fog = StageFog::new(15.0, 250.0, 33.0, 34.0, 17.0, 255.0);
        let mut mgr = AnmManager::new();
        assert_eq!(stage.update(&mut mgr), 1);
        assert_eq!(mgr.background_camera_position, Float3::new(10.0, 20.0, 30.0));
        assert_eq!(
            mgr.photo_blend,
            crate::core::anm::AnmPhotoBlend::from_stage_fog(&stage.camera.fog)
        );
    }

    #[test]
    fn update_object_vms_clears_object_flag_when_no_vm_remains_active() {
        use crate::formats::std::{Primitive, PrimitiveHeader, Vec3};
        let mut stage = Stage::default();
        let mut object = crate::formats::std::StageObject {
            id: 1,
            layer: 0,
            flags: 1,
            position: Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            extent: Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            primitives: vec![Primitive::Other {
                header: PrimitiveHeader {
                    kind: 1,
                    byte_size: 8,
                    unknown_004: 0,
                    vm_index: 0,
                },
                raw: Vec::new(),
            }],
        };
        object.flags = 1;
        stage.objects = vec![object];
        stage.object_vms = vec![AnmVm::default()];
        let mut mgr = AnmManager::new();
        stage.update_object_vms(&mut mgr);
        assert_eq!(stage.objects[0].flags & 1, 0);
    }

    #[test]
    fn stage_cleanup_clears_dynamic_owner_and_enter_menu_state_queues_effect() {
        let mut stage = Stage::default();
        stage.objects = vec![quad_object(0, [0.0, 0.0, 0.0], [1.0, 1.0, 1.0])];
        stage.instances = vec![crate::formats::std::Instance {
            object_index: 0,
            unknown_002: 0,
            position: crate::formats::std::Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        }];
        stage.object_vms = vec![AnmVm::default()];
        stage.script_base = vec![1, 2, 3];
        stage.anm = Some(0);
        let request = stage.enter_menu_state();
        assert_eq!(
            request,
            StageTransitionRequest {
                priority: 15,
                kind: 2,
                frames: 30,
                value0: 0,
                value1: 0,
                value2: 0,
            }
        );
        assert_eq!(stage.transition_timer.current, 30);
        assert_eq!(stage.flags & 2, 2);
        assert_eq!(stage.pending_transitions, vec![request]);
        let mut mgr = AnmManager::new();
        stage.unknown_2a30 = 1;
        stage.cleanup(Some(&mut mgr));
        assert!(stage.objects.is_empty());
        assert!(stage.instances.is_empty());
        assert!(stage.object_vms.is_empty());
        assert!(stage.script_base.is_empty());
        assert!(stage.pending_transitions.is_empty());
        assert!(stage.anm.is_none());
    }

    #[test]
    fn draw_early_late_transition_tint_clear_and_mix_state() {
        let mut stage = Stage::default();
        stage.camera.fog.packed_color = 0x0033_2211;
        stage.flags = 4 | 1;
        stage.frame = 10;
        stage.transition_timer.set_current(5);
        stage.auxiliary_active = 1;
        stage.unknown_1ee4 = 1;
        let mut mgr = AnmManager::new();
        let mut rec = Recorder::new();
        assert_eq!(stage.draw_early(&mut mgr, &mut rec), 1);
        assert_eq!(stage.pending_transitions.len(), 1);
        assert_eq!(stage.pending_transitions[0].priority, 15);
        assert_eq!(stage.pending_transitions[0].kind, 3);
        assert_eq!(stage.transition_timer.current, 1);
        assert_eq!(stage.unknown_1ee4, 2);
        assert_eq!(mgr.mix_color.map(Color::to_argb), Some(0xff40_4040));
        match rec.cmds.iter().find_map(|cmd| match cmd {
            crate::out::drawlist::DrawCmd::Clear { rect, color } => Some((*rect, *color)),
            _ => None,
        }) {
            Some((rect, color)) => {
                assert_eq!(rect, Rect::PLAYFIELD);
                assert_eq!(color, [0, 0, 0, 255]);
            }
            None => unreachable!("missing clear command"),
        }

        // Normal clear uses fog RGB; late countdown reaches zero and completes
        // the menu transition state.
        stage.pending_transitions.clear();
        stage.flags = 4 | 2;
        stage.frame = 40;
        stage.transition_timer.set_current(40);
        stage.auxiliary_active = 0;
        let mut rec = Recorder::new();
        stage.draw_early(&mut mgr, &mut rec);
        assert_eq!(stage.flags & 1, 0);
        match rec.cmds.iter().find_map(|cmd| match cmd {
            crate::out::drawlist::DrawCmd::Clear { rect, color } => Some((*rect, *color)),
            _ => None,
        }) {
            Some((rect, color)) => {
                assert_eq!(rect, Rect::PLAYFIELD);
                assert_eq!(color, [0x11, 0x22, 0x33, 255]);
            }
            None => unreachable!("missing clear command"),
        }
        assert_eq!(mgr.mix_color, None);

        stage.flags = 4 | 2;
        stage.transition_timer.set_current(1);
        let mut rec = Recorder::new();
        assert_eq!(stage.draw_late(&mut mgr, &mut rec), 1);
        assert_eq!(stage.transition_timer.current, 0);
        assert_eq!(stage.flags, 8);
        assert_eq!(stage.tint, 0x00ff_ffff);
        // Finished flag skips both draw passes.
        let mut rec = Recorder::new();
        assert_eq!(stage.draw_early(&mut mgr, &mut rec), 1);
        assert!(rec.cmds.is_empty());
        assert_eq!(stage.draw_late(&mut mgr, &mut rec), 1);
    }

    #[test]
    fn prepare_animation_slots_assigns_vm_indices_and_starts_scripts() {
        use crate::core::anm::AnmLoaded;
        use crate::formats::anm::{ANM_VERSION, OP_END, OP_SPRITE};
        use crate::formats::std::{Primitive, PrimitiveHeader};
        let mut script = vec![0u8; 16];
        script[0..2].copy_from_slice(&OP_END.to_le_bytes());
        script[2..4].copy_from_slice(&16u16.to_le_bytes());
        let _ = (ANM_VERSION, OP_SPRITE);
        let loaded = AnmLoaded {
            file_index: 0,
            path: "test.anm".into(),
            chunks: Vec::new(),
            sprites: Vec::new(),
            scripts: vec![std::sync::Arc::new(script)],
            textures: Vec::new(),
        };
        let mut mgr = AnmManager::new();
        mgr.loadeds.push(loaded);
        let mut stage = Stage::default();
        stage.anm = Some(0);
        stage.header.object_vm_count = 2;
        stage.objects = vec![crate::formats::std::StageObject {
            id: 0,
            layer: 0,
            flags: 0,
            position: crate::formats::std::Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            extent: crate::formats::std::Vec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
            primitives: vec![Primitive::Other {
                header: PrimitiveHeader {
                    kind: 1,
                    byte_size: 8,
                    unknown_004: 0,
                    vm_index: -1,
                },
                raw: Vec::new(),
            }],
        }];
        stage.prepare_animation_slots(&mut mgr);
        assert_eq!(stage.objects[0].flags, 1);
        assert_eq!(stage.objects[0].primitives[0].header().vm_index, 0);
        assert_eq!(stage.object_vms.len(), 2);
        assert_eq!(stage.object_vms[0].anm_file, Some(0));
        assert_eq!(mgr.scripts_started_this_frame, 1);
        assert_eq!(stage.instruction_offset, 0);
    }
}
