//! TH10 `.std` stage data (`StageLifecycle.cpp` `LoadData` 0x403850,
//! `StageScriptView`, `StageDraw.cpp`).
//!
//! Layout: a 0x90-byte `StageDataHeaderView`, an array of `objectCount` u32
//! object offsets relative to the stage data start, then objects, instances,
//! and the stage script. Instances are terminated by a negative `objectIndex`;
//! primitives inside an object are terminated by a negative `type`.

use crate::formats::reader::{f32_at, u16_at, u32_at};
use crate::formats::sjis;

pub const HEADER_SIZE: usize = 0x90;
pub const OBJECT_MIN_SIZE: usize = 0x20;
pub const PRIMITIVE_HEADER_SIZE: usize = 8;
pub const QUAD_SIZE: usize = 0x1c;
pub const INSTANCE_SIZE: usize = 0x10;
pub const SCRIPT_INSTRUCTION_HEADER: usize = 8;
pub const SCRIPT_ARGS_WORDS: usize = 11;

#[derive(Debug, thiserror::Error)]
pub enum StdError {
    #[error("std stage truncated")]
    Truncated,
    #[error("std object offset {0:#x} out of bounds")]
    BadObjectOffset(usize),
    #[error("std primitive byteSize {0} invalid")]
    BadPrimitiveSize(i16),
    #[error("std instance offset {0:#x} out of bounds")]
    BadInstancesOffset(usize),
}

pub type Result<T> = std::result::Result<T, StdError>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub fn read(data: &[u8], off: usize) -> Option<Self> {
        Some(Self {
            x: f32_at(data, off)?,
            y: f32_at(data, off + 4)?,
            z: f32_at(data, off + 8)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StageHeader {
    pub object_count: i16,
    pub object_vm_count: i16,
    pub instances_offset: u32,
    pub script_offset: u32,
    pub unknown_00c: u32,
    pub anm_path: String,
}

impl StageHeader {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < HEADER_SIZE {
            return Err(StdError::Truncated);
        }
        let anm_raw = &data[0x10..HEADER_SIZE];
        let len = anm_raw.iter().position(|&b| b == 0).unwrap_or(anm_raw.len());
        Ok(Self {
            object_count: i16::from_le_bytes([data[0], data[1]]),
            object_vm_count: i16::from_le_bytes([data[2], data[3]]),
            instances_offset: u32_at(data, 4).ok_or(StdError::Truncated)?,
            script_offset: u32_at(data, 8).ok_or(StdError::Truncated)?,
            unknown_00c: u32_at(data, 12).ok_or(StdError::Truncated)?,
            anm_path: sjis::decode(&anm_raw[..len]),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrimitiveHeader {
    pub kind: i16,
    pub byte_size: i16,
    pub unknown_004: i16,
    pub vm_index: i16,
}

impl PrimitiveHeader {
    pub fn parse(data: &[u8], off: usize) -> Option<Self> {
        Some(Self {
            kind: i16::from_le_bytes(data.get(off..off + 2)?.try_into().ok()?),
            byte_size: i16::from_le_bytes(data.get(off + 2..off + 4)?.try_into().ok()?),
            unknown_004: i16::from_le_bytes(data.get(off + 4..off + 6)?.try_into().ok()?),
            vm_index: i16::from_le_bytes(data.get(off + 6..off + 8)?.try_into().ok()?),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Primitive {
    /// Type 0, 0x1c bytes: a textured quad.
    Quad {
        header: PrimitiveHeader,
        position: Vec3,
        width: f32,
        height: f32,
    },
    Other {
        header: PrimitiveHeader,
        raw: Vec<u8>,
    },
}

impl Primitive {
    pub fn header(&self) -> PrimitiveHeader {
        match self {
            Self::Quad { header, .. } | Self::Other { header, .. } => *header,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StageObject {
    pub id: i16,
    pub layer: u8,
    pub flags: u8,
    pub position: Vec3,
    pub extent: Vec3,
    pub primitives: Vec<Primitive>,
}

impl StageObject {
    pub fn parse(data: &[u8], off: usize) -> Result<Self> {
        if off + OBJECT_MIN_SIZE > data.len() {
            return Err(StdError::BadObjectOffset(off));
        }
        let id = i16::from_le_bytes([data[off], data[off + 1]]);
        let layer = data[off + 2];
        let flags = data[off + 3];
        let position = Vec3::read(data, off + 4).ok_or(StdError::Truncated)?;
        let extent = Vec3::read(data, off + 0x10).ok_or(StdError::Truncated)?;
        let mut primitives = Vec::new();
        let mut cursor = off + 0x1c;
        loop {
            let Some(header) = PrimitiveHeader::parse(data, cursor) else {
                return Err(StdError::Truncated);
            };
            if header.kind < 0 {
                break;
            }
            if header.byte_size < PRIMITIVE_HEADER_SIZE as i16 {
                return Err(StdError::BadPrimitiveSize(header.byte_size));
            }
            let size = header.byte_size as usize;
            let raw = data
                .get(cursor..cursor + size)
                .ok_or(StdError::Truncated)?
                .to_vec();
            if header.kind == 0 && size >= QUAD_SIZE {
                primitives.push(Primitive::Quad {
                    header,
                    position: Vec3::read(&raw, 8).ok_or(StdError::Truncated)?,
                    width: f32_at(&raw, 0x14).ok_or(StdError::Truncated)?,
                    height: f32_at(&raw, 0x18).ok_or(StdError::Truncated)?,
                });
            } else {
                primitives.push(Primitive::Other { header, raw });
            }
            cursor += size;
        }
        Ok(Self {
            id,
            layer,
            flags,
            position,
            extent,
            primitives,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Instance {
    pub object_index: i16,
    pub unknown_002: i16,
    pub position: Vec3,
}

impl Instance {
    pub fn parse(data: &[u8], off: usize) -> Option<Self> {
        Some(Self {
            object_index: i16::from_le_bytes(data.get(off..off + 2)?.try_into().ok()?),
            unknown_002: i16::from_le_bytes(data.get(off + 2..off + 4)?.try_into().ok()?),
            position: Vec3::read(data, off + 4)?,
        })
    }
}

/// Parsed stage file. `raw` retains the rest of the file (scripts are read on
/// demand from `script_offset`).
#[derive(Clone, Debug, PartialEq)]
pub struct StageData {
    pub header: StageHeader,
    pub objects: Vec<StageObject>,
    pub instances: Vec<Instance>,
    pub script_offset: usize,
    pub raw: Vec<u8>,
}

impl StageData {
    pub fn parse(raw: Vec<u8>) -> Result<Self> {
        let header = StageHeader::parse(&raw)?;
        let object_count = header.object_count.max(0) as usize;
        let table_end = HEADER_SIZE
            .checked_add(object_count * 4)
            .ok_or(StdError::Truncated)?;
        if table_end > raw.len() {
            return Err(StdError::Truncated);
        }
        let mut objects = Vec::with_capacity(object_count);
        for i in 0..object_count {
            let off = u32_at(&raw, HEADER_SIZE + i * 4).ok_or(StdError::Truncated)? as usize;
            if off >= raw.len() {
                return Err(StdError::BadObjectOffset(off));
            }
            objects.push(StageObject::parse(&raw, off)?);
        }
        let inst_off = header.instances_offset as usize;
        if inst_off >= raw.len() {
            return Err(StdError::BadInstancesOffset(inst_off));
        }
        let mut instances = Vec::new();
        let mut cursor = inst_off;
        loop {
            let Some(inst) = Instance::parse(&raw, cursor) else {
                return Err(StdError::Truncated);
            };
            if inst.object_index < 0 {
                break;
            }
            instances.push(inst);
            cursor += INSTANCE_SIZE;
            if cursor + INSTANCE_SIZE > raw.len() {
                return Err(StdError::Truncated);
            }
        }
        let script_offset = header.script_offset as usize;
        if script_offset > raw.len() {
            return Err(StdError::Truncated);
        }
        Ok(Self {
            header,
            objects,
            instances,
            script_offset,
            raw,
        })
    }

    pub fn script_slice(&self) -> &[u8] {
        &self.raw[self.script_offset..]
    }
}

/// Stage script instruction header (`StageInstructionView`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptInstruction {
    pub off: usize,
    pub time: i32,
    pub opcode: i16,
    pub byte_size: i16,
}

impl ScriptInstruction {
    pub fn parse(script: &[u8], off: usize) -> Option<Self> {
        if off + SCRIPT_INSTRUCTION_HEADER > script.len() {
            return None;
        }
        Some(Self {
            off,
            time: i32::from_le_bytes(script[off..off + 4].try_into().ok()?),
            opcode: i16::from_le_bytes(script[off + 4..off + 6].try_into().ok()?),
            byte_size: i16::from_le_bytes(script[off + 6..off + 8].try_into().ok()?),
        })
    }

    pub fn args_i32(script: &[u8], off: usize, index: usize) -> Option<i32> {
        let o = off + 8 + index * 4;
        Some(i32::from_le_bytes(script.get(o..o + 4)?.try_into().ok()?))
    }

    pub fn args_f32(script: &[u8], off: usize, index: usize) -> Option<f32> {
        Self::args_i32(script, off, index).map(|v| f32::from_bits(v as u32))
    }

    pub fn args_argb(script: &[u8], off: usize, index: usize) -> Option<u32> {
        let o = off + 8 + index * 4;
        Some(u32::from_le_bytes(script.get(o..o + 4)?.try_into().ok()?))
    }
}

/// Parses the file table's raw word (used by tools/tests).
pub fn raw_u16_at(data: &[u8], off: usize) -> Option<u16> {
    u16_at(data, off)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_minimal_stage_with_quad() {
        let mut data = vec![0u8; 0x40];
        data[0..2].copy_from_slice(&1i16.to_le_bytes()); // objectCount
        data[2..4].copy_from_slice(&1i16.to_le_bytes()); // objectVmCount
        // Layout: header 0x90, object offset table 4 bytes, object at 0x94, instance at 0xc0, script at 0xd0.
        data.resize(0x160, 0);
        let object_off = 0x94usize;
        let instances_off = 0xd0usize;
        let script_off = 0xf0usize;
        data[4..8].copy_from_slice(&(instances_off as u32).to_le_bytes());
        data[8..12].copy_from_slice(&(script_off as u32).to_le_bytes());
        data[0x10..0x18].copy_from_slice(b"stg01.an");
        data[0x18] = 0;
        data[HEADER_SIZE..HEADER_SIZE + 4].copy_from_slice(&(object_off as u32).to_le_bytes());
        // object
        data[object_off..object_off + 2].copy_from_slice(&7i16.to_le_bytes());
        data[object_off + 2] = 3;
        data[object_off + 3] = 1;
        // quad primitive at +0x1c
        let prim = object_off + 0x1c;
        data[prim..prim + 2].copy_from_slice(&0i16.to_le_bytes());
        data[prim + 2..prim + 4].copy_from_slice(&(QUAD_SIZE as i16).to_le_bytes());
        data[prim + 4..prim + 6].copy_from_slice(&0i16.to_le_bytes());
        data[prim + 6..prim + 8].copy_from_slice(&0i16.to_le_bytes());
        data[prim + 8..prim + 12].copy_from_slice(&1.0f32.to_le_bytes());
        data[prim + 0x14..prim + 0x18].copy_from_slice(&64.0f32.to_le_bytes());
        data[prim + 0x18..prim + 0x1c].copy_from_slice(&32.0f32.to_le_bytes());
        // terminator at prim + QUAD_SIZE
        data[prim + QUAD_SIZE..prim + QUAD_SIZE + 2].copy_from_slice(&(-1i16).to_le_bytes());
        // instance
        data[instances_off..instances_off + 2].copy_from_slice(&0i16.to_le_bytes());
        data[instances_off + 4..instances_off + 8].copy_from_slice(&10.0f32.to_le_bytes());
        // terminator instance
        let inst_end = instances_off + INSTANCE_SIZE;
        data[inst_end..inst_end + 2].copy_from_slice(&(-1i16).to_le_bytes());
        // script instruction at 0xd0: time=0 op=2 size=0x34 with 3 floats
        data[script_off..script_off + 4].copy_from_slice(&0i32.to_le_bytes());
        data[script_off + 4..script_off + 6].copy_from_slice(&2i16.to_le_bytes());
        data[script_off + 6..script_off + 8].copy_from_slice(&0x34i16.to_le_bytes());
        data[script_off + 8..script_off + 12].copy_from_slice(&5.0f32.to_le_bytes());

        let stage = StageData::parse(data).expect("unexpected unwrap");
        assert_eq!(stage.header.object_count, 1);
        assert_eq!(stage.header.anm_path, "stg01.an");
        assert_eq!(stage.objects.len(), 1);
        assert_eq!(stage.objects[0].id, 7);
        assert_eq!(stage.objects[0].layer, 3);
        assert_eq!(stage.objects[0].primitives.len(), 1);
        match &stage.objects[0].primitives[0] {
            Primitive::Quad {
                position,
                width,
                height,
                ..
            } => {
                assert_eq!(position.x, 1.0);
                assert_eq!(*width, 64.0);
                assert_eq!(*height, 32.0);
            }
            _ => unreachable!("expected quad"),
        }
        assert_eq!(stage.instances.len(), 1);
        assert_eq!(stage.instances[0].position.x, 10.0);
        let script = stage.script_slice();
        let ins = ScriptInstruction::parse(script, 0).expect("unexpected unwrap");
        assert_eq!(ins.opcode, 2);
        assert_eq!(ins.byte_size, 0x34);
        assert_eq!(ScriptInstruction::args_f32(script, 0, 0), Some(5.0));
    }
}
