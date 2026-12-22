//! TH10 SCPT/ECL script format (`EclVm.cpp` `AddScriptData` 0x450220,
//! `FindSubroutine` 0x450580, `EnemyEclResourceView::LoadPackage` 0x40D400).
//!
//! File layout: a 0x24-byte header, an optional counted include package
//! (`ANIM` animation list + 4-byte aligned `ECLI` script list), an offset table
//! of `subroutineCount` u32 file offsets, then NUL-terminated subroutine names.
//! Each subroutine starts with a 16-byte opaque prefix; the first instruction
//! is at `+0x10`. Instructions are a 0x10-byte header followed by 32-bit
//! operands; `size` is the full byte stride.

use crate::formats::reader::{Reader, u16_at, u32_at};

pub const HEADER_SIZE: usize = 0x24;
pub const INSTRUCTION_HEADER_SIZE: usize = 0x10;
pub const PREFIX_SIZE: usize = 0x10;
pub const MAGIC: u32 = 0x5450_4353; // "SCPT"
pub const VERSION: u16 = 1;
pub const ANIM_MAGIC: u32 = 0x4d49_4e41; // "ANIM"
pub const ECLI_MAGIC: u32 = 0x494c_4345; // "ECLI"

#[derive(Debug, thiserror::Error)]
pub enum EclError {
    #[error("not a TH10 SCPT script")]
    BadMagic,
    #[error("unsupported SCPT version {0}")]
    Version(u16),
    #[error("SCPT header/table truncated")]
    Truncated,
    #[error("subroutine {0} offset {1:#x} out of bounds")]
    BadOffset(usize, usize),
    #[error("script database has 32 files")]
    TooManyFiles,
}

pub type Result<T> = std::result::Result<T, EclError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub file: usize,
    pub off: usize,
    pub time: i32,
    pub opcode: i16,
    pub size: u16,
    pub operand_flags: u16,
    pub difficulty_mask: u8,
    pub operand_count: u8,
}

impl Instruction {
    pub fn read(data: &[u8], off: usize) -> Option<Self> {
        let h = data.get(off..off + INSTRUCTION_HEADER_SIZE)?;
        Some(Self {
            file: 0,
            off,
            time: i32::from_le_bytes(h[0..4].try_into().ok()?),
            opcode: i16::from_le_bytes(h[4..6].try_into().ok()?),
            size: u16::from_le_bytes(h[6..8].try_into().ok()?),
            operand_flags: u16::from_le_bytes(h[8..10].try_into().ok()?),
            difficulty_mask: h[10],
            operand_count: h[11],
        })
    }

    pub fn in_file(mut self, file: usize) -> Self {
        self.file = file;
        self
    }

    pub fn next_offset(self) -> usize {
        self.off.wrapping_add(usize::from(self.size))
    }

    pub fn at_relative(self, distance: i32) -> usize {
        self.off.wrapping_add_signed(distance as isize)
    }

    pub fn operand_dword(data: &[u8], off: usize, index: usize) -> Option<u32> {
        let at = off + INSTRUCTION_HEADER_SIZE + index * 4;
        u32_at(data, at)
    }

    pub fn operand_i32(data: &[u8], off: usize, index: usize) -> Option<i32> {
        Self::operand_dword(data, off, index).map(|v| v as i32)
    }

    pub fn operand_f32(data: &[u8], off: usize, index: usize) -> Option<f32> {
        Self::operand_dword(data, off, index).map(f32::from_bits)
    }

    pub fn is_indirect(self, index: usize) -> bool {
        index < 16 && (self.operand_flags & (1 << index)) != 0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IncludePackage {
    pub animations: Vec<Vec<u8>>,
    pub ecl_files: Vec<Vec<u8>>,
}

impl IncludePackage {
    pub fn from_bytes(data: &[u8]) -> Self {
        let mut package = Self::default();
        if data.len() < 8 || u32_at(data, 0) != Some(ANIM_MAGIC) {
            return package;
        }
        let anim_count = u32_at(data, 4).unwrap_or(0) as usize;
        let mut cursor = 8usize;
        for _ in 0..anim_count {
            let Some(end) = data.get(cursor..).and_then(|s| s.iter().position(|&b| b == 0)) else {
                return package;
            };
            package.animations.push(data[cursor..cursor + end].to_vec());
            cursor += end + 1;
        }
        let rem = (cursor - 0) % 4;
        if rem != 0 {
            cursor += 4 - rem;
        }
        if data.len() >= cursor + 8 && u32_at(data, cursor) == Some(ECLI_MAGIC) {
            let ecl_count = u32_at(data, cursor + 4).unwrap_or(0) as usize;
            cursor += 8;
            for _ in 0..ecl_count {
                let Some(end) = data.get(cursor..).and_then(|s| s.iter().position(|&b| b == 0)) else {
                    return package;
                };
                package.ecl_files.push(data[cursor..cursor + end].to_vec());
                cursor += end + 1;
            }
        }
        package
    }
}

#[derive(Clone, Debug)]
pub struct EclFile {
    pub raw: Vec<u8>,
    pub include_length: u16,
    pub include_offset: u32,
    pub subroutine_count: u16,
    /// File offsets (relative to the start of the file) of each subroutine
    /// prefix; instructions start at offset + 0x10.
    pub subroutine_offsets: Vec<u32>,
    pub package: IncludePackage,
    /// `(name bytes, instruction offset)` in file-name order.
    pub entries: Vec<(Vec<u8>, usize)>,
}

impl EclFile {
    pub fn parse(raw: Vec<u8>) -> Result<Self> {
        if raw.len() < HEADER_SIZE {
            return Err(EclError::Truncated);
        }
        let mut r = Reader::new(&raw);
        let magic = r.u32().map_err(|_| EclError::Truncated)?;
        if magic != MAGIC {
            return Err(EclError::BadMagic);
        }
        let version = r.u16().map_err(|_| EclError::Truncated)?;
        if version != VERSION {
            return Err(EclError::Version(version));
        }
        let include_length = r.u16().map_err(|_| EclError::Truncated)?;
        let include_offset = r.u32().map_err(|_| EclError::Truncated)?;
        let _zero_0c = r.u32().map_err(|_| EclError::Truncated)?;
        let subroutine_count = r.u16().map_err(|_| EclError::Truncated)?;
        let _unknown_12 = r.u16().map_err(|_| EclError::Truncated)?;
        let _zero_14: [u32; 4] = [
            r.u32().map_err(|_| EclError::Truncated)?,
            r.u32().map_err(|_| EclError::Truncated)?,
            r.u32().map_err(|_| EclError::Truncated)?,
            r.u32().map_err(|_| EclError::Truncated)?,
        ];
        let table_start = HEADER_SIZE
            .checked_add(include_length as usize)
            .ok_or(EclError::Truncated)?;
        let offsets_bytes = (subroutine_count as usize)
            .checked_mul(4)
            .ok_or(EclError::Truncated)?;
        let names_start = table_start
            .checked_add(offsets_bytes)
            .ok_or(EclError::Truncated)?;
        if names_start > raw.len() {
            return Err(EclError::Truncated);
        }
        let mut subroutine_offsets = Vec::with_capacity(subroutine_count as usize);
        for i in 0..subroutine_count as usize {
            let off = u32_at(&raw, table_start + i * 4).ok_or(EclError::Truncated)?;
            subroutine_offsets.push(off);
        }
        let mut cursor = names_start;
        let mut entries = Vec::with_capacity(subroutine_count as usize);
        for (index, &sub_off) in subroutine_offsets.iter().enumerate() {
            let end = raw
                .get(cursor..)
                .and_then(|s| s.iter().position(|&b| b == 0))
                .ok_or(EclError::Truncated)?;
            let name = raw[cursor..cursor + end].to_vec();
            cursor += end + 1;
            let instr = sub_off as usize;
            if instr.checked_add(PREFIX_SIZE).is_none_or(|o| o >= raw.len()) {
                return Err(EclError::BadOffset(index, instr));
            }
            entries.push((name, instr + PREFIX_SIZE));
        }
        let package = if include_length != 0 {
            let end = HEADER_SIZE + include_length as usize;
            raw.get(HEADER_SIZE..end.min(raw.len()))
                .map(IncludePackage::from_bytes)
                .unwrap_or_default()
        } else {
            IncludePackage::default()
        };
        Ok(Self {
            raw,
            include_length,
            include_offset,
            subroutine_count,
            subroutine_offsets,
            package,
            entries,
        })
    }

    pub fn instruction(&self, offset: usize) -> Option<Instruction> {
        Instruction::read(&self.raw, offset)
    }

    pub fn instruction_in_file(&self, file: usize, offset: usize) -> Option<Instruction> {
        Instruction::read(&self.raw, offset).map(|i| i.in_file(file))
    }
}

#[derive(Clone, Debug)]
pub struct Subroutine {
    pub name: Vec<u8>,
    pub file: usize,
    pub instruction_offset: usize,
}

/// `EclVmScriptDatabase`: up to 32 SCPT files merged into one sorted table.
#[derive(Clone, Debug, Default)]
pub struct EclDatabase {
    pub files: Vec<EclFile>,
    pub subroutines: Vec<Subroutine>,
}

impl EclDatabase {
    pub fn new() -> Self {
        Self::default()
    }

    /// `EclVmScriptDatabase::AddScriptData` 0x450220.
    pub fn add_file(&mut self, file: EclFile) -> Result<usize> {
        if self.files.len() >= 32 {
            return Err(EclError::TooManyFiles);
        }
        let file_index = self.files.len();
        let entries: Vec<(Vec<u8>, usize)> = file.entries.clone();
        let mut kept = self.subroutines.len();
        for (name, instr) in entries {
            // The target inserts at the first index where `name <= existing`.
            let pos = self
                .subroutines
                .iter()
                .take(kept)
                .position(|s| name.as_slice() <= s.name.as_slice())
                .unwrap_or(kept);
            self.subroutines.insert(
                pos,
                Subroutine {
                    name,
                    file: file_index,
                    instruction_offset: instr,
                },
            );
            kept += 1;
        }
        self.files.push(file);
        Ok(file_index)
    }

    /// `EclVmScriptDatabase::FindSubroutine` 0x450580 (binary search).
    pub fn find_subroutine(&self, name: &[u8]) -> Option<(usize, usize)> {
        let mut lower = 0isize;
        let mut upper = self.subroutines.len() as isize - 1;
        while lower <= upper {
            let middle = (lower + upper) / 2;
            let mid = &self.subroutines[middle as usize];
            match name.cmp(mid.name.as_slice()) {
                std::cmp::Ordering::Equal => return Some((mid.file, mid.instruction_offset)),
                std::cmp::Ordering::Less => upper = middle - 1,
                std::cmp::Ordering::Greater => lower = middle + 1,
            }
        }
        None
    }

    pub fn file_data(&self, index: usize) -> Option<&[u8]> {
        self.files.get(index).map(|f| f.raw.as_slice())
    }
}

/// Convenience parser for a standalone file.
pub fn parse(raw: Vec<u8>) -> Result<EclFile> {
    EclFile::parse(raw)
}

/// Reads a little-endian u16 helper used by tests/tools.
pub fn instruction_header_u16(data: &[u8], off: usize) -> Option<u16> {
    u16_at(data, off)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_scpt(names: &[(&str, u32)]) -> Vec<u8> {
        let mut raw = vec![0u8; HEADER_SIZE];
        raw[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        raw[4..6].copy_from_slice(&VERSION.to_le_bytes());
        raw[0x10..0x12].copy_from_slice(&(names.len() as u16).to_le_bytes());
        for (_, off) in names {
            raw.extend_from_slice(&off.to_le_bytes());
        }
        for (name, _) in names {
            raw.extend_from_slice(name.as_bytes());
            raw.push(0);
        }
        let mut max_end = raw.len();
        for (_, off) in names {
            max_end = max_end.max(*off as usize + PREFIX_SIZE + INSTRUCTION_HEADER_SIZE);
        }
        raw.resize(max_end, 0);
        for (i, (_, off)) in names.iter().enumerate() {
            let o = *off as usize;
            let first = o + PREFIX_SIZE;
            raw[first..first + 4].copy_from_slice(&(i as i32 * 10).to_le_bytes());
            raw[first + 4..first + 6].copy_from_slice(&(i as i16).to_le_bytes());
            raw[first + 6..first + 8].copy_from_slice(&16u16.to_le_bytes());
            raw[first + 10] = 0xff;
        }
        raw
    }

    #[test]
    fn parse_and_lookup_sorted() {
        // Offsets place subroutine prefixes after the names table: 0x24 + 4*3,
        // names "alpha\0beta\0gamma\0" (17 bytes) = 0x41, align 0x44.
        let raw = build_scpt(&[("gamma", 0x50), ("alpha", 0x44), ("beta", 0x64)]);
        let file = EclFile::parse(raw).expect("unexpected unwrap");
        assert_eq!(file.subroutine_count, 3);
        assert_eq!(file.entries.len(), 3);
        let mut db = EclDatabase::new();
        db.add_file(file).expect("unexpected unwrap");
        let (fi, off) = db.find_subroutine(b"alpha").expect("unexpected unwrap");
        assert_eq!(fi, 0);
        let ins = Instruction::read(&db.files[fi].raw, off).expect("unexpected unwrap");
        assert_eq!(ins.opcode, 1);
        assert_eq!(ins.time, 10);
        assert_eq!(ins.difficulty_mask, 0xff);
        assert!(db.find_subroutine(b"delta").is_none());
        let names: Vec<&[u8]> = db.subroutines.iter().map(|s| s.name.as_slice()).collect();
        assert_eq!(names, vec![b"alpha".as_slice(), b"beta".as_slice(), b"gamma".as_slice()]);
    }

    #[test]
    fn include_package_parses_anim_and_ecli() {
        let mut include = Vec::new();
        include.extend_from_slice(&ANIM_MAGIC.to_le_bytes());
        include.extend_from_slice(&2u32.to_le_bytes());
        include.extend_from_slice(b"a.anm\0b.anm\0");
        while include.len() % 4 != 0 {
            include.push(0);
        }
        include.extend_from_slice(&ECLI_MAGIC.to_le_bytes());
        include.extend_from_slice(&1u32.to_le_bytes());
        include.extend_from_slice(b"e.ecl\0");
        let mut raw = vec![0u8; HEADER_SIZE];
        raw[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        raw[4..6].copy_from_slice(&VERSION.to_le_bytes());
        raw[6..8].copy_from_slice(&(include.len() as u16).to_le_bytes());
        raw[0x10..0x12].copy_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&include);
        let file = EclFile::parse(raw).expect("unexpected unwrap");
        assert_eq!(file.package.animations, vec![b"a.anm".to_vec(), b"b.anm".to_vec()]);
        assert_eq!(file.package.ecl_files, vec![b"e.ecl".to_vec()]);
    }

    #[test]
    fn rejects_bad_magic() {
        assert!(matches!(EclFile::parse(vec![0; 0x40]), Err(EclError::BadMagic)));
    }
}
