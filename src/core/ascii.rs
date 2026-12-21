//! TH10 `AsciiManagerView` string queues and glyph drawing
//! (`AnmManager.cpp` AsciiManager lifecycle/draw bodies).
//!
//! Regular strings use up to 256 entries and the GUI queue up to 64 entries.
//! Glyphs come from `ascii.anm` sprite banks (`smallFont * 0x62 + ch - ' '`);
//! spaces advance by `spaceWidth * scaleX`, newlines by 14 (9 small) * scaleY.

use crate::core::anm::{AnmManager, AnmVm, LoadedId};
use crate::core::types::{Color, Float3};
use crate::out::drawlist::Recorder;

pub const ASCII_MAX_STRINGS: usize = 256;
pub const ASCII_MAX_GUI_STRINGS: usize = 64;
pub const ASCII_SMALL_FONT_BANK: usize = 0x62;

#[derive(Clone, Debug, PartialEq)]
pub struct AsciiString {
    pub position: Float3,
    pub text: String,
    pub color: u32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub viewport_index: i32,
    pub small_font: bool,
    pub draw_shadow: bool,
}

impl Default for AsciiString {
    fn default() -> Self {
        Self {
            position: Float3::ZERO,
            text: String::new(),
            color: 0xffff_ffff,
            scale_x: 1.0,
            scale_y: 1.0,
            viewport_index: 0,
            small_font: false,
            draw_shadow: false,
        }
    }
}

pub struct AsciiManager {
    pub strings: Vec<AsciiString>,
    pub gui_strings: Vec<AsciiString>,
    pub frame_counter: u32,
    pub color: u32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub viewport_index: i32,
    pub space_width: f32,
    pub draw_shadow: bool,
    pub ascii_anm: Option<LoadedId>,
}

impl Default for AsciiManager {
    fn default() -> Self {
        Self::new(None)
    }
}

impl AsciiManager {
    pub fn new(ascii_anm: Option<LoadedId>) -> Self {
        Self {
            strings: Vec::new(),
            gui_strings: Vec::new(),
            frame_counter: 0,
            color: 0xffff_ffff,
            scale_x: 1.0,
            scale_y: 1.0,
            viewport_index: 0,
            space_width: 9.0,
            draw_shadow: false,
            ascii_anm,
        }
    }

    /// `AsciiManagerView::OnUpdate` (0x4014F0): clear both queues and bump
    /// the wrapping frame counter.
    pub fn update(&mut self) {
        self.strings.clear();
        self.gui_strings.clear();
        self.frame_counter = self.frame_counter.wrapping_add(1);
    }

    /// `AsciiManagerView::ResetStrings` (0x4014D0).
    pub fn reset_strings(&mut self) {
        self.update();
    }

    pub fn add_string(&mut self, position: Float3, text: impl Into<String>) {
        if self.strings.len() >= ASCII_MAX_STRINGS {
            return;
        }
        let mut text = text.into();
        if text.len() >= 512 {
            text.truncate(512);
        }
        self.strings.push(AsciiString {
            position,
            text,
            color: self.color,
            scale_x: self.scale_x,
            scale_y: self.scale_y,
            viewport_index: self.viewport_index,
            small_font: false,
            draw_shadow: self.draw_shadow,
        });
    }

    pub fn add_small_string(&mut self, position: Float3, text: impl Into<String>) {
        let before = self.strings.len();
        self.add_string(position, text);
        if self.strings.len() > before
            && let Some(last) = self.strings.last_mut()
        {
            last.small_font = true;
        }
    }

    pub fn add_gui_string(&mut self, position: Float3, text: impl Into<String>) {
        if self.gui_strings.len() >= ASCII_MAX_GUI_STRINGS {
            return;
        }
        let mut text = text.into();
        if text.len() >= 512 {
            text.truncate(512);
        }
        self.gui_strings.push(AsciiString {
            position,
            text,
            color: self.color,
            scale_x: self.scale_x,
            scale_y: self.scale_y,
            viewport_index: self.viewport_index,
            small_font: false,
            draw_shadow: false,
        });
    }

    fn draw_strings(
        &self,
        anm: &mut AnmManager,
        rec: &mut Recorder,
        strings: &[AsciiString],
        gui_mode: bool,
    ) {
        let Some(loaded) = self.ascii_anm else {
            return;
        };
        let mut vm = AnmVm::default();
        vm.anm_file = Some(loaded);
        vm.flags = (vm.flags & 0xffd7_ffff) | 0x0014_0001;
        for string in strings {
            vm.position = string.position;
            vm.scale_x = string.scale_x;
            vm.scale_y = string.scale_y;
            vm.flags |= 8;
            let small = !gui_mode && string.small_font;
            let (space_width, line_height) = if small {
                (7.0, 9.0)
            } else {
                (self.space_width * string.scale_x, 14.0)
            };
            for byte in string.text.bytes() {
                if byte == b'\n' {
                    vm.position.y += line_height * string.scale_y;
                    vm.position.x = string.position.x;
                    continue;
                }
                if byte == b' ' {
                    vm.position.x += space_width;
                    continue;
                }
                let sprite_index = if small {
                    ASCII_SMALL_FONT_BANK + usize::from(byte.saturating_sub(b' '))
                } else {
                    usize::from(byte.saturating_sub(b' '))
                };
                if anm.set_sprite(&mut vm, sprite_index as i32) != 0 {
                    continue;
                }
                vm.flags |= 8;
                if !gui_mode && string.draw_shadow {
                    let alpha = ((string.color >> 24) / 2) as u8;
                    vm.primary_color = Color::new(0, 0, 0, alpha);
                    vm.position.x += 2.0;
                    vm.position.y += 2.0;
                    anm.draw_external_vm(&mut vm, rec);
                    vm.position.x -= 2.0;
                    vm.position.y -= 2.0;
                }
                vm.primary_color = Color::from_argb(string.color);
                anm.draw_external_vm(&mut vm, rec);
                vm.position.x += space_width;
            }
        }
    }

    /// `AsciiManagerDrawStrings` (0x401760): regular queue.
    pub fn draw_strings_queue(&self, anm: &mut AnmManager, rec: &mut Recorder) {
        self.draw_strings(anm, rec, &self.strings, false);
    }

    /// Draws one transient small-font string immediately (used by the FPS
    /// counter draw callback at priority 47, which does not use the queues).
    pub fn draw_immediate_small_string(
        &self,
        anm: &mut AnmManager,
        rec: &mut Recorder,
        position: Float3,
        text: &str,
        color: u32,
    ) {
        let string = AsciiString {
            position,
            text: text.to_owned(),
            color,
            small_font: true,
            ..AsciiString::default()
        };
        self.draw_strings(anm, rec, std::slice::from_ref(&string), false);
    }

    /// `AsciiManagerDrawGuiStrings` (0x401A50): GUI queue (no shadow/small).
    pub fn draw_gui_strings_queue(&self, anm: &mut AnmManager, rec: &mut Recorder) {
        self.draw_strings(anm, rec, &self.gui_strings, true);
    }
}

pub fn glyph_sprite_index(small_font: bool, byte: u8) -> usize {
    let offset = usize::from(byte.saturating_sub(b' '));
    if small_font {
        ASCII_SMALL_FONT_BANK + offset
    } else {
        offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_clears_queues_and_increments_frame_counter() {
        let mut ascii = AsciiManager::new(None);
        ascii.color = 0x80ff_8040;
        ascii.scale_x = 1.5;
        ascii.viewport_index = 1;
        ascii.draw_shadow = true;
        ascii.add_string(Float3::new(1.0, 2.0, 0.0), "hello");
        ascii.add_small_string(Float3::new(3.0, 4.0, 0.0), "small");
        ascii.add_gui_string(Float3::new(5.0, 6.0, 0.0), "gui");
        assert_eq!(ascii.strings.len(), 2);
        assert_eq!(ascii.strings[0].color, 0x80ff_8040);
        assert_eq!(ascii.strings[0].scale_x, 1.5);
        assert!(ascii.strings[0].draw_shadow);
        assert!(!ascii.strings[0].small_font);
        assert!(ascii.strings[1].small_font);
        assert_eq!(ascii.gui_strings.len(), 1);
        assert!(!ascii.gui_strings[0].draw_shadow);
        ascii.update();
        assert!(ascii.strings.is_empty());
        assert!(ascii.gui_strings.is_empty());
        assert_eq!(ascii.frame_counter, 1);
    }

    #[test]
    fn queue_caps_are_enforced() {
        let mut ascii = AsciiManager::new(None);
        for i in 0..300 {
            ascii.add_string(Float3::ZERO, format!("s{i}"));
        }
        assert_eq!(ascii.strings.len(), ASCII_MAX_STRINGS);
        for i in 0..80 {
            ascii.add_gui_string(Float3::ZERO, format!("g{i}"));
        }
        assert_eq!(ascii.gui_strings.len(), ASCII_MAX_GUI_STRINGS);
    }

    #[test]
    fn glyph_banks_and_long_text_limit() {
        assert_eq!(glyph_sprite_index(false, b' '), 0);
        assert_eq!(glyph_sprite_index(false, b'A'), 33);
        assert_eq!(glyph_sprite_index(true, b' '), 0x62);
        assert_eq!(glyph_sprite_index(true, b'A'), 0x62 + 33);
        let mut ascii = AsciiManager::new(None);
        ascii.add_string(Float3::ZERO, "x".repeat(600));
        assert_eq!(ascii.strings[0].text.len(), 512);
    }
}
