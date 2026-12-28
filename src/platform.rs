//! Platform services: Wayland keyboard state, Linux joystick polling and CSD
//! font configuration.

pub mod csd_font;
#[cfg(feature = "platform")]
pub mod keymap;
pub mod main;
pub mod padmap;

#[cfg(feature = "platform")]
use winit::keyboard::KeyCode;

/// Keyboard device over the fixed `keymap.rs` table. Focus loss models a
/// failing device read (all keys released).
#[cfg(feature = "platform")]
#[derive(Clone, Debug)]
pub struct Keyboard {
    table: &'static [(KeyCode, u16)],
    keys: u64,
    failed: bool,
}

#[cfg(feature = "platform")]
impl Default for Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "platform")]
impl Keyboard {
    pub fn new() -> Self {
        Self {
            table: keymap::table(),
            keys: 0,
            failed: false,
        }
    }

    pub fn set_focus(&mut self, focused: bool) {
        self.failed = !focused;
        if !focused {
            self.keys = 0;
        }
    }

    pub fn key(&mut self, code: KeyCode, pressed: bool) {
        if let Some(index) = self.table.iter().position(|&(k, _)| k == code) {
            let bit = 1u64 << index;
            if pressed {
                self.keys |= bit;
            } else {
                self.keys &= !bit;
            }
        }
    }

    pub fn word(&mut self) -> u16 {
        if self.failed {
            return 0;
        }
        let mut word = 0u16;
        for (i, &(_, bits)) in self.table.iter().enumerate() {
            if self.keys >> i & 1 != 0 {
                word |= bits;
            }
        }
        word
    }
}

#[cfg(all(test, feature = "platform"))]
pub fn map_key(k: KeyCode) -> u16 {
    keymap::table()
        .iter()
        .find(|e| e.0 == k)
        .map_or(0, |e| e.1)
}
