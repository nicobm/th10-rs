//! Player configuration (0x34-byte `th10.cfg`, `GameConfigurationView`).

pub use crate::formats::cfg::{Config, DEFAULT_KEY_BINDINGS, SIZE, VERSION};

impl Config {
    pub fn key_binding(&self, index: usize) -> i16 {
        self.key_bindings.get(index).copied().unwrap_or(-1)
    }

    pub fn load(data: Option<&[u8]>) -> Self {
        data.and_then(Self::from_bytes).unwrap_or_default()
    }
}
