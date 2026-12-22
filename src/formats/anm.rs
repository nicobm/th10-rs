//! TH10 ANM container (version 4 entries) and ANM script instruction layout.
//!
//! `AnmRawEntryView` is 0x40 bytes, chained by `nextOffset` at +0x38. The
//! script/sprite offset tables begin at +0x40:
//! - `numSprites` u32 offsets to `AnmRawSpriteView` (id, x, y, w, h);
//! - `numScripts` pairs `{i32 id, u32 offset}` to script bytecode.
//!
//! Embedded textures use the `THTX` header at `rawEntry + textureOffset`;
//! external textures are named at `rawEntry + nameOffset` (a leading `@`
//! creates a blank render-target texture).

use crate::formats::reader::{f32_at, u16_at, u32_at};

pub const ENTRY_HEADER_SIZE: usize = 0x40;
pub const SPRITE_SIZE: usize = 0x14;
pub const ANM_VERSION: u32 = 4;

#[derive(Debug, thiserror::Error)]
pub enum AnmError {
    #[error("bad THTX magic")]
    BadThtxMagic,
    #[error("unknown THTX format {0}")]
    UnknownThtxFormat(u16),
    #[error("ANM entry version {0} != 4")]
    VersionMismatch(u32),
    #[error("ANM entry truncated")]
    Truncated,
    #[error("ANM texture truncated")]
    TextureTruncated,
}

pub type Result<T> = std::result::Result<T, AnmError>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sprite {
    pub id: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Script {
    pub id: i32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thtx {
    pub format: u16,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub num_sprites: usize,
    pub num_scripts: usize,
    pub texture_index: u32,
    pub width: u32,
    pub height: u32,
    pub format: i32,
    pub color_key: u32,
    /// External image filename or `@` render target; empty for embedded data.
    pub name: String,
    pub version: u32,
    pub priority: u32,
    pub texture_offset: u32,
    pub has_texture: bool,
    pub next_offset: u32,
    pub sprites: Vec<Sprite>,
    pub scripts: Vec<Script>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnmFile {
    pub chunks: Vec<Chunk>,
    pub raw: Vec<u8>,
}

fn entry_offsets(b: &[u8]) -> Result<Vec<usize>> {
    let mut out = Vec::new();
    let mut base = 0usize;
    loop {
        if base + ENTRY_HEADER_SIZE > b.len() {
            return Err(AnmError::Truncated);
        }
        let version = u32_at(b, base + 0x28).ok_or(AnmError::Truncated)?;
        if version != ANM_VERSION {
            return Err(AnmError::VersionMismatch(version));
        }
        out.push(base);
        let next = u32_at(b, base + 0x38).ok_or(AnmError::Truncated)? as usize;
        if next == 0 {
            return Ok(out);
        }
        base = base.checked_add(next).ok_or(AnmError::Truncated)?;
        if base >= b.len() {
            return Err(AnmError::Truncated);
        }
    }
}

impl AnmFile {
    pub fn parse(raw: Vec<u8>) -> Result<Self> {
        let bases = entry_offsets(&raw)?;
        let mut chunks = Vec::with_capacity(bases.len());
        for base in &bases {
            chunks.push(parse_entry(&raw, *base)?);
        }
        Ok(Self { chunks, raw })
    }

    pub fn textures(&self) -> Result<Vec<Option<Thtx>>> {
        let bases = entry_offsets(&self.raw)?;
        let mut out = Vec::with_capacity(bases.len());
        for base in bases {
            let thtx_off = u32_at(&self.raw, base + 0x30).ok_or(AnmError::Truncated)? as usize;
            let has_data = *self.raw.get(base + 0x34).ok_or(AnmError::Truncated)? != 0;
            if thtx_off == 0 || !has_data {
                out.push(None);
            } else {
                let start = base.checked_add(thtx_off).ok_or(AnmError::Truncated)?;
                let slice = self.raw.get(start..).ok_or(AnmError::Truncated)?;
                out.push(Some(decode_thtx(slice)?));
            }
        }
        Ok(out)
    }

    pub fn chunk(&self, index: usize) -> Option<&Chunk> {
        self.chunks.get(index)
    }

    pub fn sprite(&self, index: usize) -> Option<(usize, &Sprite)> {
        let mut passed = 0usize;
        for (ci, chunk) in self.chunks.iter().enumerate() {
            if index < passed + chunk.sprites.len() {
                return Some((ci, &chunk.sprites[index - passed]));
            }
            passed += chunk.sprites.len();
        }
        None
    }

    pub fn script(&self, index: usize) -> Option<(usize, &Script)> {
        let mut passed = 0usize;
        for (ci, chunk) in self.chunks.iter().enumerate() {
            if index < passed + chunk.scripts.len() {
                return Some((ci, &chunk.scripts[index - passed]));
            }
            passed += chunk.scripts.len();
        }
        None
    }
}

fn parse_entry(b: &[u8], base: usize) -> Result<Chunk> {
    if base + ENTRY_HEADER_SIZE > b.len() {
        return Err(AnmError::Truncated);
    }
    let c = &b[base..];
    let num_sprites = u32_at(c, 0).ok_or(AnmError::Truncated)? as usize;
    let num_scripts = u32_at(c, 4).ok_or(AnmError::Truncated)? as usize;
    let texture_index = u32_at(c, 8).ok_or(AnmError::Truncated)?;
    let width = u32_at(c, 0x0c).ok_or(AnmError::Truncated)?;
    let height = u32_at(c, 0x10).ok_or(AnmError::Truncated)?;
    let format = u32_at(c, 0x14).ok_or(AnmError::Truncated)? as i32;
    let color_key = u32_at(c, 0x18).ok_or(AnmError::Truncated)?;
    let name_off = u32_at(c, 0x1c).ok_or(AnmError::Truncated)? as usize;
    let version = u32_at(c, 0x28).ok_or(AnmError::Truncated)?;
    if version != ANM_VERSION {
        return Err(AnmError::VersionMismatch(version));
    }
    let priority = u32_at(c, 0x2c).ok_or(AnmError::Truncated)?;
    let texture_offset = u32_at(c, 0x30).ok_or(AnmError::Truncated)?;
    let has_texture = *c.get(0x34).ok_or(AnmError::Truncated)? != 0;
    let next_offset = u32_at(c, 0x38).ok_or(AnmError::Truncated)?;

    let name = if name_off != 0 && name_off < c.len() {
        let bytes = &c[name_off..];
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        crate::formats::sjis::decode(&bytes[..end])
    } else {
        String::new()
    };

    let sprite_table = 0x40usize;
    let script_table = sprite_table
        .checked_add(num_sprites.checked_mul(4).ok_or(AnmError::Truncated)?)
        .ok_or(AnmError::Truncated)?;
    if script_table
        .checked_add(num_scripts.checked_mul(8).ok_or(AnmError::Truncated)?)
        .is_none_or(|end| end > c.len())
    {
        return Err(AnmError::Truncated);
    }

    let mut sprites = Vec::with_capacity(num_sprites);
    for i in 0..num_sprites {
        let off = u32_at(c, sprite_table + i * 4)
            .ok_or(AnmError::Truncated)? as usize;
        if off + SPRITE_SIZE > c.len() {
            return Err(AnmError::Truncated);
        }
        sprites.push(Sprite {
            id: u32_at(c, off).ok_or(AnmError::Truncated)?,
            x: f32_at(c, off + 4).ok_or(AnmError::Truncated)?,
            y: f32_at(c, off + 8).ok_or(AnmError::Truncated)?,
            w: f32_at(c, off + 12).ok_or(AnmError::Truncated)?,
            h: f32_at(c, off + 16).ok_or(AnmError::Truncated)?,
        });
    }

    let mut script_heads = Vec::with_capacity(num_scripts);
    for i in 0..num_scripts {
        let id = u32_at(c, script_table + i * 8).ok_or(AnmError::Truncated)? as i32;
        let off = u32_at(c, script_table + i * 8 + 4).ok_or(AnmError::Truncated)? as usize;
        if off >= c.len() {
            return Err(AnmError::Truncated);
        }
        script_heads.push((id, off));
    }

    let limit = if texture_offset != 0 {
        (texture_offset as usize).min(c.len())
    } else if next_offset != 0 {
        (next_offset as usize).min(c.len())
    } else {
        c.len()
    };
    let mut sorted: Vec<usize> = script_heads.iter().map(|&(_, o)| o).collect();
    sorted.sort_unstable();
    let mut scripts = Vec::with_capacity(num_scripts);
    for (id, off) in script_heads {
        let end = sorted
            .iter()
            .copied()
            .find(|&e| e > off)
            .unwrap_or(limit)
            .min(limit)
            .max(off);
        scripts.push(Script {
            id,
            data: c[off..end].to_vec(),
        });
    }
    Ok(Chunk {
        num_sprites,
        num_scripts,
        texture_index,
        width,
        height,
        format,
        color_key,
        name,
        version,
        priority,
        texture_offset,
        has_texture,
        next_offset,
        sprites,
        scripts,
    })
}

/// Decodes an embedded THTX block into RGBA8.
pub fn decode_thtx(b: &[u8]) -> Result<Thtx> {
    if b.len() < 16 || &b[0..4] != b"THTX" {
        return Err(AnmError::BadThtxMagic);
    }
    let format = u16_at(b, 6).ok_or(AnmError::TextureTruncated)?;
    let width = u32::from(u16_at(b, 8).ok_or(AnmError::TextureTruncated)?);
    let height = u32::from(u16_at(b, 10).ok_or(AnmError::TextureTruncated)?);
    let px = &b[16..];
    let n = (width as usize).saturating_mul(height as usize);
    let mut rgba = Vec::with_capacity(n * 4);
    let x5 = |v: u16| ((v << 3) | (v >> 2)) as u8;
    let x6 = |v: u16| ((v << 2) | (v >> 4)) as u8;
    match format {
        1 => {
            if px.len() < n * 4 {
                return Err(AnmError::TextureTruncated);
            }
            for p in px[..n * 4].as_chunks::<4>().0 {
                rgba.extend([p[2], p[1], p[0], p[3]]);
            }
        }
        2 => {
            if px.len() < n * 2 {
                return Err(AnmError::TextureTruncated);
            }
            for p in px[..n * 2].as_chunks::<2>().0 {
                let v = u16::from_le_bytes(*p);
                rgba.extend([
                    x5((v >> 10) & 31),
                    x5((v >> 5) & 31),
                    x5(v & 31),
                    if v & 0x8000 != 0 { 255 } else { 0 },
                ]);
            }
        }
        3 => {
            if px.len() < n * 2 {
                return Err(AnmError::TextureTruncated);
            }
            for p in px[..n * 2].as_chunks::<2>().0 {
                let v = u16::from_le_bytes(*p);
                rgba.extend([x5(v >> 11), x6((v >> 5) & 63), x5(v & 31), 255]);
            }
        }
        4 => {
            if px.len() < n * 3 {
                return Err(AnmError::TextureTruncated);
            }
            for p in px[..n * 3].as_chunks::<3>().0 {
                rgba.extend([p[2], p[1], p[0], 255]);
            }
        }
        5 => {
            if px.len() < n * 2 {
                return Err(AnmError::TextureTruncated);
            }
            for p in px[..n * 2].as_chunks::<2>().0 {
                let v = u16::from_le_bytes(*p);
                let n4 = |s: u16| (((v >> s) & 15) * 17) as u8;
                rgba.extend([n4(8), n4(4), n4(0), n4(12)]);
            }
        }
        f => return Err(AnmError::UnknownThtxFormat(f)),
    }
    Ok(Thtx {
        format,
        width,
        height,
        rgba,
    })
}

// ANM opcode numbers (`AnmOpcodeView`).
pub const OP_END: i16 = -1;
pub const OP_NOP: i16 = 0;
pub const OP_DELETE: i16 = 1;
pub const OP_STATIC: i16 = 2;
pub const OP_SPRITE: i16 = 3;
pub const OP_JUMP: i16 = 4;
pub const OP_JUMP_DEC: i16 = 5;
pub const OP_I_SET: i16 = 6;
pub const OP_F_SET: i16 = 7;
pub const OP_I_ADD: i16 = 8;
pub const OP_F_ADD: i16 = 9;
pub const OP_I_SUB: i16 = 10;
pub const OP_F_SUB: i16 = 11;
pub const OP_I_MUL: i16 = 12;
pub const OP_F_MUL: i16 = 13;
pub const OP_I_DIV: i16 = 14;
pub const OP_F_DIV: i16 = 15;
pub const OP_I_MOD: i16 = 16;
pub const OP_F_MOD: i16 = 17;
pub const OP_I_SET_ADD: i16 = 18;
pub const OP_F_SET_ADD: i16 = 19;
pub const OP_I_SET_SUB: i16 = 20;
pub const OP_F_SET_SUB: i16 = 21;
pub const OP_I_SET_MUL: i16 = 22;
pub const OP_F_SET_MUL: i16 = 23;
pub const OP_I_SET_DIV: i16 = 24;
pub const OP_F_SET_DIV: i16 = 25;
pub const OP_I_SET_MOD: i16 = 26;
pub const OP_F_SET_MOD: i16 = 27;
pub const OP_I_JUMP_EQ: i16 = 28;
pub const OP_F_JUMP_EQ: i16 = 29;
pub const OP_I_JUMP_NE: i16 = 30;
pub const OP_F_JUMP_NE: i16 = 31;
pub const OP_I_JUMP_LT: i16 = 32;
pub const OP_F_JUMP_LT: i16 = 33;
pub const OP_I_JUMP_LE: i16 = 34;
pub const OP_F_JUMP_LE: i16 = 35;
pub const OP_I_JUMP_GT: i16 = 36;
pub const OP_F_JUMP_GT: i16 = 37;
pub const OP_I_JUMP_GE: i16 = 38;
pub const OP_F_JUMP_GE: i16 = 39;
pub const OP_I_SET_RANDOM: i16 = 40;
pub const OP_F_SET_RANDOM: i16 = 41;
pub const OP_F_SIN: i16 = 42;
pub const OP_F_COS: i16 = 43;
pub const OP_F_TAN: i16 = 44;
pub const OP_F_ACOS: i16 = 45;
pub const OP_F_ATAN: i16 = 46;
pub const OP_NORMALIZE_ANGLE: i16 = 47;
pub const OP_POSITION: i16 = 48;
pub const OP_ROTATION: i16 = 49;
pub const OP_SCALE: i16 = 50;
pub const OP_ALPHA1: i16 = 51;
pub const OP_COLOR1: i16 = 52;
pub const OP_ANGULAR_VELOCITY: i16 = 53;
pub const OP_SCALE_GROWTH: i16 = 54;
pub const OP_ALPHA1_TIME_LINEAR: i16 = 55;
pub const OP_POSITION_TIME: i16 = 56;
pub const OP_COLOR1_TIME: i16 = 57;
pub const OP_ALPHA1_TIME: i16 = 58;
pub const OP_ROTATION_TIME: i16 = 59;
pub const OP_SCALE_TIME: i16 = 60;
pub const OP_FLIP_X: i16 = 61;
pub const OP_FLIP_Y: i16 = 62;
pub const OP_STOP: i16 = 63;
pub const OP_INTERRUPT_LABEL: i16 = 64;
pub const OP_RENDER_STATE: i16 = 65;
pub const OP_BLEND_MODE: i16 = 66;
pub const OP_RENDER_MODE: i16 = 67;
pub const OP_RENDER_LAYER: i16 = 68;
pub const OP_STOP_HIDE: i16 = 69;
pub const OP_U_SCROLL: i16 = 70;
pub const OP_V_SCROLL: i16 = 71;
pub const OP_VISIBLE: i16 = 72;
pub const OP_Z_WRITE_DISABLE: i16 = 73;
pub const OP_FLAG13: i16 = 74;
pub const OP_WAIT: i16 = 75;
pub const OP_COLOR2: i16 = 76;
pub const OP_ALPHA2: i16 = 77;
pub const OP_COLOR2_TIME: i16 = 78;
pub const OP_ALPHA2_TIME: i16 = 79;
pub const OP_USE_SECONDARY_COLOR: i16 = 80;
pub const OP_RETURN: i16 = 81;
pub const OP_FLAG27: i16 = 82;
pub const OP_COMMIT_POSITION: i16 = 83;
pub const OP_ALLOC_VERTICES: i16 = 84;
pub const OP_FLAG28: i16 = 85;
pub const OP_UNIT_SPEED: i16 = 86;
pub const OP_ALTERNATE_RNG: i16 = 87;
pub const OP_CREATE_CHILD_88: i16 = 88;
pub const OP_POINT_TEXTURE_FILTER: i16 = 89;
pub const OP_CREATE_CHILD_90: i16 = 90;
pub const OP_CREATE_CHILD_91: i16 = 91;
pub const OP_CREATE_CHILD_92: i16 = 92;

pub const INTERP_LINEAR: i32 = 0;
pub const INTERP_EASE_IN: i32 = 1;
pub const INTERP_EASE_IN_CUBIC: i32 = 2;
pub const INTERP_EASE_IN_QUARTIC: i32 = 3;
pub const INTERP_EASE_OUT: i32 = 4;
pub const INTERP_EASE_OUT_CUBIC: i32 = 5;
pub const INTERP_EASE_OUT_QUARTIC: i32 = 6;
pub const INTERP_ADD: i32 = 7;
pub const INTERP_HERMITE: i32 = 8;
pub const INTERP_EASE_IN_OUT: i32 = 9;
pub const INTERP_EASE_IN_OUT_CUBIC: i32 = 10;
pub const INTERP_EASE_IN_OUT_QUARTIC: i32 = 11;
pub const INTERP_EASE_OUT_IN: i32 = 12;
pub const INTERP_EASE_OUT_IN_CUBIC: i32 = 13;
pub const INTERP_EASE_OUT_IN_QUARTIC: i32 = 14;
pub const INTERP_CONSTANT_ZERO: i32 = 15;
pub const INTERP_CONSTANT_ONE: i32 = 16;
pub const INTERP_ACCELERATE: i32 = 17;

#[cfg(test)]
mod tests {
    use super::*;

    fn build_anm() -> Vec<u8> {
        let mut b = vec![0u8; 0x200];
        // Entry 0 at 0x00: 1 sprite, 1 script, 64x32, embedded THTX.
        b[0..4].copy_from_slice(&1u32.to_le_bytes());
        b[4..8].copy_from_slice(&1u32.to_le_bytes());
        b[0x0c..0x10].copy_from_slice(&64u32.to_le_bytes());
        b[0x10..0x14].copy_from_slice(&32u32.to_le_bytes());
        b[0x14..0x18].copy_from_slice(&1u32.to_le_bytes());
        let name_off = 0x120u32;
        b[0x1c..0x20].copy_from_slice(&name_off.to_le_bytes());
        b[0x28..0x2c].copy_from_slice(&ANM_VERSION.to_le_bytes());
        b[0x30..0x34].copy_from_slice(&0x140u32.to_le_bytes());
        b[0x34] = 1;
        b[0x38..0x3c].copy_from_slice(&0u32.to_le_bytes());
        // sprite offset table at 0x40 -> sprite at 0x80
        b[0x40..0x44].copy_from_slice(&0x80u32.to_le_bytes());
        let s = 0x80usize;
        b[s..s + 4].copy_from_slice(&0u32.to_le_bytes());
        b[s + 4..s + 8].copy_from_slice(&1.0f32.to_le_bytes());
        b[s + 8..s + 12].copy_from_slice(&2.0f32.to_le_bytes());
        b[s + 12..s + 16].copy_from_slice(&10.0f32.to_le_bytes());
        b[s + 16..s + 20].copy_from_slice(&20.0f32.to_le_bytes());
        // script table at 0x44: id=0, offset 0xA0
        b[0x48..0x4c].copy_from_slice(&0xA0u32.to_le_bytes());
        // script: WAIT 5 (op 75 size 12 time 0), END (op -1 size 8)
        let sc = 0xA0usize;
        b[sc..sc + 2].copy_from_slice(&OP_WAIT.to_le_bytes());
        b[sc + 2..sc + 4].copy_from_slice(&12u16.to_le_bytes());
        b[sc + 4..sc + 6].copy_from_slice(&0i16.to_le_bytes());
        b[sc + 8..sc + 12].copy_from_slice(&5i32.to_le_bytes());
        let e = sc + 12;
        b[e..e + 2].copy_from_slice(&OP_END.to_le_bytes());
        b[e + 2..e + 4].copy_from_slice(&8u16.to_le_bytes());
        // name
        b[0x120..0x125].copy_from_slice(b"text\0");
        // THTX at 0x140: format 1, 2x2
        let t = 0x140usize;
        b[t..t + 4].copy_from_slice(b"THTX");
        b[t + 6..t + 8].copy_from_slice(&1u16.to_le_bytes());
        b[t + 8..t + 10].copy_from_slice(&2u16.to_le_bytes());
        b[t + 10..t + 12].copy_from_slice(&2u16.to_le_bytes());
        // 4 BGRA pixels at t+16
        for i in 0..4u8 {
            let p = t + 16 + i as usize * 4;
            b[p] = i;
            b[p + 1] = i;
            b[p + 2] = i;
            b[p + 3] = 255;
        }
        b
    }

    #[test]
    fn parse_anm_chunks_sprites_scripts_texture() {
        let raw = build_anm();
        let anm = AnmFile::parse(raw).expect("unexpected unwrap");
        assert_eq!(anm.chunks.len(), 1);
        let c = &anm.chunks[0];
        assert_eq!(c.name, "text");
        assert_eq!(c.width, 64);
        assert_eq!(c.height, 32);
        assert_eq!(c.sprites.len(), 1);
        assert_eq!(c.sprites[0].x, 1.0);
        assert_eq!(c.scripts.len(), 1);
        let ins = crate::formats::anm::instruction_at(&c.scripts[0].data, 0).expect("unexpected unwrap");
        assert_eq!(ins.opcode, OP_WAIT);
        assert_eq!(ins.size, 12);
        assert_eq!(Instruction::arg_i32(&c.scripts[0].data, ins.off, 0), Some(5));
        let textures = anm.textures().expect("unexpected unwrap");
        assert_eq!(textures.len(), 1);
        let tex = textures[0].as_ref().expect("unexpected unwrap");
        assert_eq!((tex.width, tex.height), (2, 2));
        assert_eq!(&tex.rgba[0..4], &[0, 0, 0, 255]);
        assert_eq!(&tex.rgba[12..16], &[3, 3, 3, 255]);
    }
}

// Instruction views over a script byte slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub off: usize,
    pub opcode: i16,
    pub size: u16,
    pub time: i16,
    pub variable_mask: u16,
}

impl Instruction {
    pub fn read(script: &[u8], off: usize) -> Option<Self> {
        let h = script.get(off..off + 8)?;
        Some(Self {
            off,
            opcode: i16::from_le_bytes(h[0..2].try_into().ok()?),
            size: u16::from_le_bytes(h[2..4].try_into().ok()?),
            time: i16::from_le_bytes(h[4..6].try_into().ok()?),
            variable_mask: u16::from_le_bytes(h[6..8].try_into().ok()?),
        })
    }

    pub fn next_offset(self) -> usize {
        self.off.wrapping_add(usize::from(self.size))
    }

    pub fn at_relative(self, distance: i32) -> usize {
        self.off.wrapping_add_signed(distance as isize)
    }

    pub fn arg_raw(script: &[u8], off: usize, index: usize) -> Option<u32> {
        let at = off + 8 + index * 4;
        u32_at(script, at)
    }

    pub fn arg_i32(script: &[u8], off: usize, index: usize) -> Option<i32> {
        Self::arg_raw(script, off, index).map(|v| v as i32)
    }

    pub fn arg_f32(script: &[u8], off: usize, index: usize) -> Option<f32> {
        Self::arg_raw(script, off, index).map(f32::from_bits)
    }

    pub fn arg_byte(script: &[u8], off: usize) -> Option<u8> {
        script.get(off + 8).copied()
    }

    pub fn selects_variable(self, argument: usize) -> bool {
        argument < 16 && (self.variable_mask & (1 << argument)) != 0
    }
}

pub fn instruction_at(script: &[u8], off: usize) -> Option<Instruction> {
    Instruction::read(script, off)
}

/// Human-readable disassembly used by `anmview`.
pub fn disasm(script: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut off = 0usize;
    let mut guard = 0usize;
    while let Some(ins) = Instruction::read(script, off) {
        let nargs = usize::from(ins.size.saturating_sub(8)) / 4;
        let mut args = Vec::new();
        for i in 0..nargs.min(10) {
            let raw = Instruction::arg_raw(script, off, i).unwrap_or(0);
            let v = raw as i32;
            if ins.selects_variable(i) {
                args.push(format!("${v}"));
            } else {
                args.push(format!("{v}"));
            }
        }
        out.push(format!(
            "@{off:<5} t={:<4} op{:<3} {}({})",
            ins.time,
            ins.opcode,
            ins.size,
            args.join(", ")
        ));
        if ins.opcode == OP_END || ins.size == 0 {
            break;
        }
        off = ins.next_offset();
        guard += 1;
        if guard > 100_000 || off >= script.len() {
            break;
        }
    }
    out
}
