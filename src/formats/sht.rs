//! Player `.sht` shot data (`PlayerLoadOptionData` 0x426520).
//!
//! Header (`PlayerOptionDataView`, 0x20 bytes) followed by option positions
//! and, at +0x110, `entryCount` 8-byte `(descriptor_offset, unknown)` entries.
//! Each entry points (relative to the file start) at an array of 0x34-byte
//! `PlayerShotDescriptorView` records terminated by a negative `fireInterval`.

use crate::formats::reader::{Reader, f32_at, u32_at};

pub const HEADER_SIZE: usize = 0x20;
pub const OPTION_POSITIONS_LOW: usize = 0x20;
pub const OPTION_POSITIONS_HIGH: usize = 0x98;
pub const OPTION_POSITION_SIZE: usize = 0x0c;
pub const OPTION_POSITION_COUNT: usize = 10;
pub const ENTRY_TABLE_OFFSET: usize = 0x110;
pub const ENTRY_SIZE: usize = 0x08;
pub const DESCRIPTOR_SIZE: usize = 0x34;

#[derive(Debug, thiserror::Error)]
pub enum ShtError {
    #[error("sht header truncated")]
    Truncated,
    #[error("sht entry table out of bounds")]
    BadEntryTable,
    #[error("sht descriptor offset {0:#x} out of bounds")]
    BadDescriptorOffset(usize),
}

pub type Result<T> = std::result::Result<T, ShtError>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OptionPosition {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl OptionPosition {
    pub fn parse(b: &[u8]) -> Option<Self> {
        Some(Self {
            x: f32_at(b, 0)?,
            y: f32_at(b, 4)?,
            z: f32_at(b, 8)?,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShotDescriptor {
    pub fire_interval: i8,
    pub fire_frame: i8,
    pub damage: i16,
    pub spawn_offset_x: f32,
    pub spawn_offset_y: f32,
    pub hitbox_extent_x: f32,
    pub hitbox_extent_y: f32,
    pub angle: f32,
    pub speed: f32,
    pub source_index: i8,
    pub shot_type: u8,
    pub animation_script: i16,
    pub hit_animation_script: i16,
    pub sound_id: i16,
    pub spawn_callback: u32,
    pub update_callback: u32,
    pub unknown_2c: u32,
    pub collision_callback: u32,
}

impl ShotDescriptor {
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < DESCRIPTOR_SIZE {
            return None;
        }
        Some(Self {
            fire_interval: b[0] as i8,
            fire_frame: b[1] as i8,
            damage: i16::from_le_bytes([b[2], b[3]]),
            spawn_offset_x: f32_at(b, 4)?,
            spawn_offset_y: f32_at(b, 8)?,
            hitbox_extent_x: f32_at(b, 0x0c)?,
            hitbox_extent_y: f32_at(b, 0x10)?,
            angle: f32_at(b, 0x14)?,
            speed: f32_at(b, 0x18)?,
            source_index: b[0x1c] as i8,
            shot_type: b[0x1d],
            animation_script: i16::from_le_bytes([b[0x1e], b[0x1f]]),
            hit_animation_script: i16::from_le_bytes([b[0x20], b[0x21]]),
            sound_id: i16::from_le_bytes([b[0x22], b[0x23]]),
            spawn_callback: u32_at(b, 0x24)?,
            update_callback: u32_at(b, 0x28)?,
            unknown_2c: u32_at(b, 0x2c)?,
            collision_callback: u32_at(b, 0x30)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShotEntry {
    pub descriptor_offset: u32,
    pub unknown_04: u32,
    pub descriptors: Vec<ShotDescriptor>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerOptionData {
    pub unknown_000: u16,
    pub entry_count: u16,
    pub value_04: f32,
    pub value_08: f32,
    pub value_0c: f32,
    pub axis_speed_mode0: f32,
    pub axis_speed_mode1: f32,
    pub diagonal_speed_mode0: f32,
    pub diagonal_speed_mode1: f32,
    pub option_positions_low: [OptionPosition; OPTION_POSITION_COUNT],
    pub option_positions_high: [OptionPosition; OPTION_POSITION_COUNT],
    pub entries: Vec<ShotEntry>,
    /// Raw file image retained for option-position lookups.
    pub raw: Vec<u8>,
}

impl PlayerOptionData {
    pub fn parse(raw: Vec<u8>) -> Result<Self> {
        if raw.len() < HEADER_SIZE {
            return Err(ShtError::Truncated);
        }
        let mut r = Reader::new(&raw);
        let unknown_000 = r.u16().map_err(|_| ShtError::Truncated)?;
        let entry_count = r.u16().map_err(|_| ShtError::Truncated)?;
        let value_04 = r.f32().map_err(|_| ShtError::Truncated)?;
        let value_08 = r.f32().map_err(|_| ShtError::Truncated)?;
        let value_0c = r.f32().map_err(|_| ShtError::Truncated)?;
        let axis_speed_mode0 = r.f32().map_err(|_| ShtError::Truncated)?;
        let axis_speed_mode1 = r.f32().map_err(|_| ShtError::Truncated)?;
        let diagonal_speed_mode0 = r.f32().map_err(|_| ShtError::Truncated)?;
        let diagonal_speed_mode1 = r.f32().map_err(|_| ShtError::Truncated)?;
        let mut option_positions_low = [OptionPosition::default(); OPTION_POSITION_COUNT];
        let mut option_positions_high = [OptionPosition::default(); OPTION_POSITION_COUNT];
        for (i, slot) in option_positions_low.iter_mut().enumerate() {
            let off = OPTION_POSITIONS_LOW + i * OPTION_POSITION_SIZE;
            if off + OPTION_POSITION_SIZE <= raw.len() {
                *slot = OptionPosition::parse(&raw[off..]).unwrap_or_default();
            }
        }
        for (i, slot) in option_positions_high.iter_mut().enumerate() {
            let off = OPTION_POSITIONS_HIGH + i * OPTION_POSITION_SIZE;
            if off + OPTION_POSITION_SIZE <= raw.len() {
                *slot = OptionPosition::parse(&raw[off..]).unwrap_or_default();
            }
        }
        let table_end = ENTRY_TABLE_OFFSET
            .checked_add(usize::from(entry_count) * ENTRY_SIZE)
            .ok_or(ShtError::BadEntryTable)?;
        if table_end > raw.len() {
            return Err(ShtError::BadEntryTable);
        }
        let mut entries = Vec::with_capacity(entry_count as usize);
        for i in 0..entry_count as usize {
            let off = ENTRY_TABLE_OFFSET + i * ENTRY_SIZE;
            let descriptor_offset = u32_at(&raw, off).ok_or(ShtError::BadEntryTable)?;
            let unknown_04 = u32_at(&raw, off + 4).ok_or(ShtError::BadEntryTable)?;
            let base = descriptor_offset as usize;
            if base >= raw.len() {
                return Err(ShtError::BadDescriptorOffset(base));
            }
            let mut descriptors = Vec::new();
            let mut cursor = base;
            loop {
                if cursor + DESCRIPTOR_SIZE > raw.len() {
                    break;
                }
                let descriptor = ShotDescriptor::parse(&raw[cursor..])
                    .ok_or(ShtError::BadDescriptorOffset(cursor))?;
                if descriptor.fire_interval < 0 {
                    break;
                }
                descriptors.push(descriptor);
                cursor += DESCRIPTOR_SIZE;
            }
            entries.push(ShotEntry {
                descriptor_offset,
                unknown_04,
                descriptors,
            });
        }
        Ok(Self {
            unknown_000,
            entry_count,
            value_04,
            value_08,
            value_0c,
            axis_speed_mode0,
            axis_speed_mode1,
            diagonal_speed_mode0,
            diagonal_speed_mode1,
            option_positions_low,
            option_positions_high,
            entries,
            raw,
        })
    }
}

/// The six shot-data filenames (`g_PlayerShotDataFilenames`), indexed
/// `character * 3 + shot_type`.
pub const SHOT_DATA_FILENAMES: [&str; 6] = [
    "pl00a.sht", "pl00b.sht", "pl00c.sht", "pl01a.sht", "pl01b.sht", "pl01c.sht",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_single_entry() {
        let mut raw = vec![0u8; 0x180];
        raw[2..4].copy_from_slice(&1u16.to_le_bytes());
        raw[4..8].copy_from_slice(&1.5f32.to_le_bytes());
        raw[0x10..0x14].copy_from_slice(&4.0f32.to_le_bytes());
        raw[0x14..0x18].copy_from_slice(&2.0f32.to_le_bytes());
        raw[ENTRY_TABLE_OFFSET..ENTRY_TABLE_OFFSET + 4]
            .copy_from_slice(&0x30u32.to_le_bytes());
        let d = 0x30usize;
        raw[d] = 5;
        raw[d + 1] = 1;
        raw[d + 2..d + 4].copy_from_slice(&100i16.to_le_bytes());
        raw[d + 0x14..d + 0x18].copy_from_slice(&0.5f32.to_le_bytes());
        raw[d + 0x18..d + 0x1c].copy_from_slice(&7.0f32.to_le_bytes());
        raw[d + 0x28..d + 0x2c].copy_from_slice(&3u32.to_le_bytes());
        // terminator descriptor with fireInterval -1
        let t = d + DESCRIPTOR_SIZE;
        raw[t] = 0xff;
        let sht = PlayerOptionData::parse(raw).expect("unexpected unwrap");
        assert_eq!(sht.entry_count, 1);
        assert_eq!(sht.value_04, 1.5);
        assert_eq!(sht.axis_speed_mode0, 4.0);
        assert_eq!(sht.entries[0].descriptors.len(), 1);
        let desc = sht.entries[0].descriptors[0];
        assert_eq!(desc.fire_interval, 5);
        assert_eq!(desc.damage, 100);
        assert_eq!(desc.angle, 0.5);
        assert_eq!(desc.speed, 7.0);
        assert_eq!(desc.update_callback, 3);
    }
}
