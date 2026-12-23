//! `th10.cfg`: the 0x34-byte serialized `GameConfigurationView`.
//!
//! `MainLoadConfiguration` reads this raw little-endian record, validates its
//! version/ranges, and rewrites it on exit.

use crate::formats::reader::{Reader, put_i32};

pub const SIZE: usize = 0x34;
pub const VERSION: u32 = 0x0010_0003;
pub const DEFAULT_KEY_BINDINGS: [i16; 9] = [0, 1, 2, 3, -1, -1, -1, -1, 4];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub format: u32,
    pub key_bindings: [i16; 9],
    pub stick_threshold_x: u16,
    pub stick_threshold_y: u16,
    pub color_mode: i8,
    pub unknown_01b: u8,
    pub unknown_01c: u8,
    pub windowed: u8,
    pub frameskip: u8,
    pub unknown_01f: u8,
    pub bgm_volume: i8,
    pub sfx_volume: i8,
    pub hint_mode: i8,
    pub unknown_023: [u8; 13],
    pub options: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self::reset_defaults()
    }
}

impl Config {
    /// `GameConfigurationView::ResetDefaults` (0x418C40).
    pub fn reset_defaults() -> Self {
        Self {
            format: VERSION,
            key_bindings: DEFAULT_KEY_BINDINGS,
            stick_threshold_x: 600,
            stick_threshold_y: 600,
            color_mode: 0,
            unknown_01b: 1,
            unknown_01c: 1,
            windowed: 0,
            frameskip: 0,
            unknown_01f: 2,
            bgm_volume: 100,
            sfx_volume: 80,
            hint_mode: 0,
            unknown_023: [0; 13],
            options: 0x100,
        }
    }

    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        let config = Self::from_bytes_raw(data)?;
        // Validation from MainLoadConfiguration (0x420870).
        if (config.color_mode as u8) >= 2
            || config.unknown_01b >= 3
            || config.unknown_01c >= 2
            || config.windowed >= 2
            || config.frameskip >= 3
            || config.unknown_01f >= 3
        {
            return None;
        }
        Some(config)
    }

    /// Raw 0x34-byte record decode without the `th10.cfg` validation checks,
    /// matching the `memcpy` snapshot restoration in `ReplayManager`.
    pub fn from_bytes_raw(data: &[u8]) -> Option<Self> {
        if data.len() != SIZE {
            return None;
        }
        let mut r = Reader::new(data);
        let format = r.u32().ok()?;
        if format != VERSION {
            return None;
        }
        let mut key_bindings = [0i16; 9];
        for v in &mut key_bindings {
            *v = r.i16().ok()?;
        }
        let stick_threshold_x = r.u16().ok()?;
        let stick_threshold_y = r.u16().ok()?;
        let color_mode = r.i8().ok()?;
        let unknown_01b = r.u8().ok()?;
        let unknown_01c = r.u8().ok()?;
        let windowed = r.u8().ok()?;
        let frameskip = r.u8().ok()?;
        let unknown_01f = r.u8().ok()?;
        let bgm_volume = r.i8().ok()?;
        let sfx_volume = r.i8().ok()?;
        let hint_mode = r.i8().ok()?;
        let unknown_023: [u8; 13] = r.array().ok()?;
        let options = r.u32().ok()?;
        Some(Self {
            format,
            key_bindings,
            stick_threshold_x,
            stick_threshold_y,
            color_mode,
            unknown_01b,
            unknown_01c,
            windowed,
            frameskip,
            unknown_01f,
            bgm_volume,
            sfx_volume,
            hint_mode,
            unknown_023,
            options,
        })
    }

    pub fn to_bytes(&self) -> [u8; SIZE] {
        let mut b = [0u8; SIZE];
        put_i32(&mut b, 0x00, self.format as i32);
        for (i, v) in self.key_bindings.iter().enumerate() {
            b[0x04 + 2 * i..0x06 + 2 * i].copy_from_slice(&v.to_le_bytes());
        }
        b[0x16..0x18].copy_from_slice(&self.stick_threshold_x.to_le_bytes());
        b[0x18..0x1a].copy_from_slice(&self.stick_threshold_y.to_le_bytes());
        b[0x1a] = self.color_mode as u8;
        b[0x1b] = self.unknown_01b;
        b[0x1c] = self.unknown_01c;
        b[0x1d] = self.windowed;
        b[0x1e] = self.frameskip;
        b[0x1f] = self.unknown_01f;
        b[0x20] = self.bgm_volume as u8;
        b[0x21] = self.sfx_volume as u8;
        b[0x22] = self.hint_mode as u8;
        b[0x23..0x30].copy_from_slice(&self.unknown_023);
        b[0x30..0x34].copy_from_slice(&self.options.to_le_bytes());
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_roundtrip() {
        let c = Config::default();
        let bytes = c.to_bytes();
        assert_eq!(bytes.len(), SIZE);
        assert_eq!(Config::from_bytes(&bytes), Some(c));
    }

    #[test]
    fn invalid_size_or_version_falls_back() {
        let mut bytes = Config::default().to_bytes();
        assert!(Config::from_bytes(&bytes[..SIZE - 1]).is_none());
        bytes[0] ^= 1;
        assert!(Config::from_bytes(&bytes).is_none());
        let mut bytes = Config::default().to_bytes();
        bytes[0x1d] = 2; // windowed out of range
        assert!(Config::from_bytes(&bytes).is_none());
    }
}
