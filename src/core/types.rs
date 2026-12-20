//! Shared TH10 value types: vectors, colours, matrix and timer-compatible scalars.

use crate::core::fmath;

pub const SCREEN_W: f32 = 640.0;
pub const SCREEN_H: f32 = 480.0;
pub const PLAYFIELD_W: f32 = 384.0;
pub const PLAYFIELD_H: f32 = 448.0;
pub const PLAYFIELD_X: f32 = 32.0;
pub const PLAYFIELD_Y: f32 = 16.0;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Float2 {
    pub x: f32,
    pub y: f32,
}

impl Float2 {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

impl std::ops::Add for Float2 {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y)
    }
}

impl std::ops::Sub for Float2 {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y)
    }
}

impl std::ops::Mul<f32> for Float2 {
    type Output = Self;
    fn mul(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Float3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Float3 {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }

    pub fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }

    pub fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    pub fn add_assign(&mut self, o: Self) {
        self.x += o.x;
        self.y += o.y;
        self.z += o.z;
    }

    pub fn from_angle_magnitude(&mut self, angle: f32, magnitude: f32) {
        let (s, c) = (fmath::sin_f(angle), fmath::cos_f(angle));
        self.x = c * magnitude;
        self.y = s * magnitude;
    }

    pub fn length_squared(self) -> f32 {
        self.x * self.x + self.y * self.y + self.z * self.z
    }

    pub fn length(self) -> f32 {
        fmath::sqrt_f(self.length_squared())
    }

    pub fn normalized(self) -> [f32; 3] {
        let len = self.length();
        if len == 0.0 {
            [0.0; 3]
        } else {
            [self.x / len, self.y / len, self.z / len]
        }
    }
}

impl std::ops::Add for Float3 {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl std::ops::Sub for Float3 {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl std::ops::Mul<f32> for Float3 {
    type Output = Self;
    fn mul(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }
}

impl std::ops::AddAssign for Float3 {
    fn add_assign(&mut self, o: Self) {
        self.x += o.x;
        self.y += o.y;
        self.z += o.z;
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Float4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Float4 {
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }
}

/// Packed BGRA colour (D3DCOLOR 0xAARRGGBB, little-endian B,G,R,A).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color {
    pub b: u8,
    pub g: u8,
    pub r: u8,
    pub a: u8,
}

impl Color {
    pub const WHITE: Self = Self {
        b: 255,
        g: 255,
        r: 255,
        a: 255,
    };
    pub const BLACK: Self = Self {
        b: 0,
        g: 0,
        r: 0,
        a: 255,
    };

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { b, g, r, a }
    }

    pub const fn from_bgra_bytes(bytes: [u8; 4]) -> Self {
        Self {
            b: bytes[0],
            g: bytes[1],
            r: bytes[2],
            a: bytes[3],
        }
    }

    pub const fn to_bgra_bytes(self) -> [u8; 4] {
        [self.b, self.g, self.r, self.a]
    }

    pub const fn from_argb(argb: u32) -> Self {
        let [b, g, r, a] = argb.to_le_bytes();
        Self { b, g, r, a }
    }

    pub const fn to_argb(self) -> u32 {
        u32::from_le_bytes([self.b, self.g, self.r, self.a])
    }

    pub fn mix_channel(source: u8, multiplier: u8) -> u8 {
        let mixed = (u32::from(source) * u32::from(multiplier)) / 128;
        if mixed >= 256 { 255 } else { mixed as u8 }
    }

    pub fn mix(self, other: Self) -> Self {
        Self {
            b: Self::mix_channel(self.b, other.b),
            g: Self::mix_channel(self.g, other.g),
            r: Self::mix_channel(self.r, other.r),
            a: Self::mix_channel(self.a, other.a),
        }
    }

    pub fn scale_alpha(self, alpha: u8) -> Self {
        Self {
            a: ((u32::from(self.a) * u32::from(alpha)) / 255) as u8,
            ..self
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FloatRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Int3 {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl Default for Int3 {
    fn default() -> Self {
        Self { x: 0, y: 0, z: 0 }
    }
}

impl Int3 {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    pub fn add(self, o: Self) -> Self {
        Self::new(self.x.wrapping_add(o.x), self.y.wrapping_add(o.y), self.z.wrapping_add(o.z))
    }

    pub fn sub(self, o: Self) -> Self {
        Self::new(self.x.wrapping_sub(o.x), self.y.wrapping_sub(o.y), self.z.wrapping_sub(o.z))
    }

    pub fn scale(self, s: f32) -> Self {
        Self::new(
            (self.x as f32 * s) as i32,
            (self.y as f32 * s) as i32,
            (self.z as f32 * s) as i32,
        )
    }

    pub fn add_scaled(self, o: Self, s: f32) -> Self {
        Self::new(
            (self.x as f32 + (o.x as f32 * s)) as i32,
            (self.y as f32 + (o.y as f32 * s)) as i32,
            (self.z as f32 + (o.z as f32 * s)) as i32,
        )
    }
}

/// D3D-style 4×4 row-major matrix (`AnmMatrixView`, 64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub values: [f32; 16],
}

impl Default for Matrix {
    fn default() -> Self {
        Self::identity()
    }
}

impl Matrix {
    pub const fn identity() -> Self {
        Self {
            values: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
        }
    }

    pub fn set_identity(&mut self) {
        *self = Self::identity();
    }

    pub fn multiply(a: &Self, b: &Self) -> Self {
        let mut out = [0.0f32; 16];
        for r in 0..4 {
            for c in 0..4 {
                let mut s = 0.0;
                for k in 0..4 {
                    s += a.values[r * 4 + k] * b.values[k * 4 + c];
                }
                out[r * 4 + c] = s;
            }
        }
        Self { values: out }
    }

    pub fn translation(x: f32, y: f32, z: f32) -> Self {
        let mut m = Self::identity();
        m.values[12] = x;
        m.values[13] = y;
        m.values[14] = z;
        m
    }

    pub fn scaling(x: f32, y: f32, z: f32) -> Self {
        let mut m = Self::identity();
        m.values[0] = x;
        m.values[5] = y;
        m.values[10] = z;
        m
    }

    pub fn rotation_z(angle: f32) -> Self {
        let (s, c) = (fmath::sin_f(angle), fmath::cos_f(angle));
        let mut m = Self::identity();
        m.values[0] = c;
        m.values[1] = s;
        m.values[4] = -s;
        m.values[5] = c;
        m
    }

    pub fn rotation_x(angle: f32) -> Self {
        let (s, c) = (fmath::sin_f(angle), fmath::cos_f(angle));
        let mut m = Self::identity();
        m.values[5] = c;
        m.values[6] = s;
        m.values[9] = -s;
        m.values[10] = c;
        m
    }

    pub fn rotation_y(angle: f32) -> Self {
        let (s, c) = (fmath::sin_f(angle), fmath::cos_f(angle));
        let mut m = Self::identity();
        m.values[0] = c;
        m.values[2] = -s;
        m.values[8] = s;
        m.values[10] = c;
        m
    }

    pub fn transform_point(&self, p: Float3) -> Float4 {
        let v = &self.values;
        Float4::new(
            p.x * v[0] + p.y * v[4] + p.z * v[8] + v[12],
            p.x * v[1] + p.y * v[5] + p.z * v[9] + v[13],
            p.x * v[2] + p.y * v[6] + p.z * v[10] + v[14],
            p.x * v[3] + p.y * v[7] + p.z * v[11] + v[15],
        )
    }
}
