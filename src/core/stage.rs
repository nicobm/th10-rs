//! TH10 `.std` stage runtime (`StageScript.cpp` 0x403C80, `StageLifecycle.cpp`,
//! `StageDraw.cpp`).
//!
//! Implements the stage camera/fog interpolation state, stage script opcodes
//! 0..14, object VM updates, instance drawing and the camera matrix setup.

use crate::core::anm::{AnmManager, AnmVm, F_UPDATE_SCALE};
use crate::core::fmath;
use crate::core::timer::Timer;
use crate::core::types::{Float3, Matrix};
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
        mgr.active_camera = Some(self.published_camera);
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

    /// Renders stage objects and the eight script VMs for the early draw pass
    /// (camera matrix/instance layers 0..7).
    pub fn draw_early(&mut self, mgr: &mut AnmManager, rec: &mut Recorder) {
        if self.flags & 8 != 0 {
            return;
        }
        self.published_camera = self.camera;
        self.published_camera.configure();
        mgr.active_camera = Some(self.published_camera);
        rec.set_scissor(Some(Rect::PLAYFIELD));
        // Clear playfield to the camera fog color (RGB low 24 bits).
        let fog = self.camera.fog.packed_color;
        rec.clear(
            Rect::PLAYFIELD,
            [fog as u8, (fog >> 8) as u8, (fog >> 16) as u8, 255],
        );
        self.visible_object_count = 0;
        self.culled_object_count = 0;
        self.draw_count = 0;
        if self.flags & 1 != 0 {
            for vm in &mut self.script_vms {
                if vm.loaded_sprite.is_some() {
                    mgr.draw_external_vm(vm, rec);
                }
            }
            for layer in 0..8 {
                self.draw_instances(layer, mgr, rec);
            }
        }
    }

    pub fn draw_late(&mut self, mgr: &mut AnmManager, rec: &mut Recorder) {
        if self.flags & 8 != 0 {
            return;
        }
        self.published_camera = self.camera;
        self.published_camera.configure();
        mgr.active_camera = Some(self.published_camera);
        mgr.draw_layer(17, rec);
        mgr.draw_layer(18, rec);
        if self.flags & 1 != 0 {
            for layer in 8..12 {
                self.draw_instances(layer, mgr, rec);
            }
        }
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
}
