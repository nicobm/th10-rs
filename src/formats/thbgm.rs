//! `thbgm.fmt` 0x34-byte track records and the `thbgm.dat` ZWAV header.
//!
//! `ThBgmFormat`: name[16], startOffset (+0x10), preloadAllocSize (+0x14),
//! introLength (+0x18), totalLength (+0x1c), WAVEFORMATEX at +0x20.

use crate::formats::reader::{Reader, u16_at, u32_at};

pub const RECORD_SIZE: usize = 0x34;
pub const ZWAV_MAGIC: u32 = u32::from_le_bytes(*b"ZWAV");
pub const ZWAV_VERSION: u32 = 1;
pub const ZWAV_FORMAT: u32 = 0x800;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WavFormat {
    pub format_tag: u16,
    pub channels: u16,
    pub samples_per_sec: u32,
    pub avg_bytes_per_sec: u32,
    pub block_align: u16,
    pub bits_per_sample: u16,
    pub cb_size: u16,
}

impl WavFormat {
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < 18 {
            return None;
        }
        Some(Self {
            format_tag: u16_at(b, 0)?,
            channels: u16_at(b, 2)?,
            samples_per_sec: u32_at(b, 4)?,
            avg_bytes_per_sec: u32_at(b, 8)?,
            block_align: u16_at(b, 12)?,
            bits_per_sample: u16_at(b, 14)?,
            cb_size: u16_at(b, 16)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub name: String,
    pub start_offset: u32,
    pub preload_alloc_size: u32,
    pub intro_length: u32,
    pub total_length: u32,
    pub format: WavFormat,
    pub format_word: u16,
}

impl Track {
    pub fn loop_start_frame(&self) -> usize {
        self.intro_length as usize / 4
    }

    pub fn total_frames(&self) -> usize {
        self.total_length as usize / 4
    }
}

pub fn parse_fmt(data: &[u8]) -> Vec<Track> {
    data.as_chunks::<RECORD_SIZE>()
        .0
        .iter()
        .take_while(|e| e[0] != 0)
        .map(|e| {
            let name_end = e[..16].iter().position(|&b| b == 0).unwrap_or(16);
            Track {
                name: crate::formats::sjis::decode(&e[..name_end]),
                start_offset: u32_at(e, 0x10).unwrap_or(0),
                preload_alloc_size: u32_at(e, 0x14).unwrap_or(0),
                intro_length: u32_at(e, 0x18).unwrap_or(0),
                total_length: u32_at(e, 0x1c).unwrap_or(0),
                format: WavFormat::parse(&e[0x20..]).unwrap_or_default(),
                format_word: u16_at(e, 0x20).unwrap_or(0),
            }
        })
        .collect()
}

pub fn bgm_header_valid(header: &[u8]) -> bool {
    let mut r = Reader::new(header);
    r.u32() == Ok(ZWAV_MAGIC)
        && r.u32() == Ok(ZWAV_VERSION)
        && r.u32() == Ok(ZWAV_FORMAT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fmt_records() {
        let mut d = vec![0u8; RECORD_SIZE * 2];
        d[..11].copy_from_slice(b"th10_01.wav");
        d[0x10..0x14].copy_from_slice(&0x100u32.to_le_bytes());
        d[0x14..0x18].copy_from_slice(&0x200u32.to_le_bytes());
        d[0x18..0x1c].copy_from_slice(&0x40u32.to_le_bytes());
        d[0x1c..0x20].copy_from_slice(&0x400u32.to_le_bytes());
        d[0x20..0x22].copy_from_slice(&1u16.to_le_bytes());
        d[0x22..0x24].copy_from_slice(&2u16.to_le_bytes());
        d[0x24..0x28].copy_from_slice(&44100u32.to_le_bytes());
        let tracks = parse_fmt(&d);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].name, "th10_01.wav");
        assert_eq!(tracks[0].start_offset, 0x100);
        assert_eq!(tracks[0].loop_start_frame(), 16);
        assert_eq!(tracks[0].total_frames(), 256);
        assert_eq!(tracks[0].format.channels, 2);
        assert_eq!(tracks[0].format.samples_per_sec, 44100);
    }

    #[test]
    fn header_probe() {
        let mut h = b"ZWAV".to_vec();
        h.extend_from_slice(&1u32.to_le_bytes());
        h.extend_from_slice(&0x800u32.to_le_bytes());
        assert!(bgm_header_valid(&h));
        assert!(!bgm_header_valid(&h[..8]));
    }
}
