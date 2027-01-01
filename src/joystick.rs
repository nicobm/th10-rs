//! Pure-Rust Linux joystick backend (`/dev/input/js*`), zero `libudev`, zero
//! `unsafe`, plug-and-play hot-plugging.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

use crate::core::input::PadState;
use crate::platform::padmap::{DPAD_DOWN, DPAD_LEFT, DPAD_RIGHT, DPAD_UP};

const O_NONBLOCK: i32 = 0o4000;
const JS_EVENT_BUTTON: u8 = 0x01;
const JS_EVENT_AXIS: u8 = 0x02;
const JS_EVENT_INIT: u8 = 0x80;
const JS_SCAN_INTERVAL: Duration = Duration::from_secs(1);

pub const SELECT_BUTTON: usize = 8;

const BTN_MISC: u16 = 0x100;
const BTN_JOYSTICK: u16 = 0x120;
const BTN_A: u16 = 0x130;
const BTN_B: u16 = 0x131;
const BTN_X: u16 = 0x133;
const BTN_Y: u16 = 0x134;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_TL2: u16 = 0x138;
const BTN_TR2: u16 = 0x139;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;
const KEY_MAX: u16 = 0x2ff;

fn parse_linux_bitmask(text: &str) -> Vec<u16> {
    let word_bits = usize::BITS as usize;
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut set_bits = Vec::new();
    for (word_idx, word) in words.iter().rev().enumerate() {
        let Ok(val) = usize::from_str_radix(word, 16) else {
            continue;
        };
        if val == 0 {
            continue;
        }
        for bit in 0..word_bits {
            if (val & (1usize << bit)) != 0
                && let Ok(code) = u16::try_from(word_idx * word_bits + bit)
            {
                set_bits.push(code);
            }
        }
    }
    set_bits
}

fn joydev_button_map(key_bits: &[u16]) -> Vec<u16> {
    let mut out = Vec::new();
    for &code in key_bits {
        if (BTN_JOYSTICK..=KEY_MAX).contains(&code) {
            out.push(code);
        }
    }
    for &code in key_bits {
        if (BTN_MISC..BTN_JOYSTICK).contains(&code) {
            out.push(code);
        }
    }
    out
}

/// True when the device exposes buttons in the Linux gamepad range
/// (`BTN_JOYSTICK` 0x120 .. `BTN_THUMBR` 0x13e). Pointer/tablet joydev nodes
/// expose only mouse/touch codes and must not drive game input.
fn has_gamepad_buttons(codes: &[u16]) -> bool {
    codes
        .iter()
        .any(|&code| (BTN_JOYSTICK..=BTN_THUMBR).contains(&code))
}

fn canonical_button(code: u16) -> Option<usize> {
    Some(match code {
        BTN_A => 0,
        BTN_B => 1,
        BTN_X => 2,
        BTN_Y => 3,
        BTN_TL => 4,
        BTN_TR => 5,
        BTN_TL2 => 6,
        BTN_TR2 => 7,
        BTN_SELECT => SELECT_BUTTON,
        BTN_START => 9,
        BTN_THUMBL => 10,
        BTN_THUMBR => 11,
        BTN_DPAD_UP => DPAD_UP,
        BTN_DPAD_DOWN => DPAD_DOWN,
        BTN_DPAD_LEFT => DPAD_LEFT,
        BTN_DPAD_RIGHT => DPAD_RIGHT,
        _ => return None,
    })
}

struct LinuxJsDevice {
    file: File,
    name: String,
    button_map: Vec<u16>,
    semantic_gamepad: bool,
    buttons: u32,
    axis: [i32; 2],
    dpad: [i32; 2],
}

impl LinuxJsDevice {
    fn try_open() -> Option<Self> {
        for idx in 0..8 {
            let path = format!("/dev/input/js{idx}");
            if let Ok(file) = OpenOptions::new()
                .read(true)
                .custom_flags(O_NONBLOCK)
                .open(&path)
            {
                let name = std::fs::read_to_string(format!("/sys/class/input/js{idx}/device/name"))
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_else(|_| format!("Gamepad {idx}"));
                let button_map = std::fs::read_to_string(format!(
                    "/sys/class/input/js{idx}/device/capabilities/key"
                ))
                .map(|s| joydev_button_map(&parse_linux_bitmask(&s)))
                .unwrap_or_default();
                let semantic_gamepad = button_map.contains(&BTN_A);
                if !has_gamepad_buttons(&button_map) {
                    log::info!("ignoring non-gamepad js device: {name} ({path})");
                    continue;
                }
                log::info!("gamepad connected: {name} ({path})");
                return Some(Self {
                    file,
                    name,
                    button_map,
                    semantic_gamepad,
                    buttons: 0,
                    axis: [0, 0],
                    dpad: [0, 0],
                });
            }
        }
        None
    }

    fn map_button(&self, num: usize) -> Option<usize> {
        if self.semantic_gamepad {
            let code = *self.button_map.get(num)?;
            canonical_button(code)
        } else if num < 16 {
            Some(num)
        } else {
            None
        }
    }

    fn drain(&mut self) -> bool {
        let mut buf = [0u8; 8 * 16];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => return true,
                Ok(n) => {
                    for ev in buf[..n].as_chunks::<8>().0 {
                        let val = i16::from_le_bytes([ev[4], ev[5]]);
                        let kind = ev[6];
                        let num = ev[7] as usize;
                        match kind & !JS_EVENT_INIT {
                            JS_EVENT_BUTTON => {
                                if let Some(btn) = self.map_button(num) {
                                    if val != 0 {
                                        self.buttons |= 1 << btn;
                                    } else {
                                        self.buttons &= !(1 << btn);
                                    }
                                }
                            }
                            JS_EVENT_AXIS => {
                                let scaled = (i32::from(val) * 1000) / 32767;
                                match num {
                                    0 => self.axis[0] = scaled,
                                    1 => self.axis[1] = scaled,
                                    6 => self.dpad[0] = scaled,
                                    7 => self.dpad[1] = scaled,
                                    _ => {}
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return false,
                Err(_) => return true,
            }
        }
    }

    fn pad_state(&self) -> PadState {
        let mut axis = self.axis;
        let (mut dx, mut dy) = (self.dpad[0], self.dpad[1]);
        if self.semantic_gamepad {
            if self.buttons & (1 << DPAD_LEFT) != 0 {
                dx = -1000;
            }
            if self.buttons & (1 << DPAD_RIGHT) != 0 {
                dx = 1000;
            }
            if self.buttons & (1 << DPAD_UP) != 0 {
                dy = -1000;
            }
            if self.buttons & (1 << DPAD_DOWN) != 0 {
                dy = 1000;
            }
        }
        if dx < -300 {
            axis[0] = -1000;
        } else if dx > 300 {
            axis[0] = 1000;
        }
        if dy < -300 {
            axis[1] = -1000;
        } else if dy > 300 {
            axis[1] = 1000;
        }
        let mut pad = crate::platform::padmap::map(self.buttons, axis, self.semantic_gamepad);
        pad.x_threshold = 600;
        pad.y_threshold = 600;
        pad
    }

    fn start_held(&self) -> bool {
        self.semantic_gamepad && self.buttons & (1 << 9) != 0
    }
}

#[derive(Default)]
pub struct Joystick {
    dev: Option<LinuxJsDevice>,
    next_scan: Option<Instant>,
}

fn disabled() -> bool {
    std::env::var_os("TH10_NO_GAMEPAD").is_some()
}

impl Joystick {
    /// Number of verified gamepads currently opened by the hotplug monitor.
    #[must_use]
    pub fn connected_count(&self) -> usize {
        usize::from(self.dev.is_some())
    }

    pub fn new() -> Self {
        if disabled() {
            return Self::default();
        }
        Self {
            dev: LinuxJsDevice::try_open(),
            next_scan: Some(Instant::now() + JS_SCAN_INTERVAL),
        }
    }

    pub fn pump(&mut self) {
        if disabled() {
            return;
        }
        if let Some(dev) = &mut self.dev {
            let disconnected = dev.drain();
            if disconnected {
                log::info!("gamepad disconnected: {}", dev.name);
                self.dev = None;
                self.next_scan = Some(Instant::now() + JS_SCAN_INTERVAL);
            }
        } else {
            let now = Instant::now();
            if self.next_scan.is_none_or(|t| now >= t) {
                self.dev = LinuxJsDevice::try_open();
                self.next_scan = Some(now + JS_SCAN_INTERVAL);
            }
        }
    }

    pub fn poll(&mut self) -> (PadState, bool) {
        self.pump();
        if let Some(dev) = &self.dev {
            return (dev.pad_state(), dev.start_held());
        }
        (PadState::default(), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_button_index_matches_xbox_layout() {
        assert_eq!(SELECT_BUTTON, 8);
    }

    #[test]
    fn non_gamepad_pointer_devices_are_rejected() {
        const BTN_LEFT: u16 = 0x110;
        const BTN_EXTRA: u16 = 0x114;
        const BTN_TOUCH: u16 = 0x14a;
        let pointer_codes: Vec<u16> = (BTN_LEFT..=BTN_EXTRA).chain([BTN_TOUCH]).collect();
        assert!(!has_gamepad_buttons(&pointer_codes));
        assert!(!has_gamepad_buttons(&[]));
        assert!(has_gamepad_buttons(&[BTN_LEFT, BTN_A]));
        assert!(has_gamepad_buttons(&[BTN_JOYSTICK]));
        assert!(has_gamepad_buttons(&[BTN_THUMBR]));
    }

    #[test]
    fn xpad_semantic_mapping() {
        const BTN_MODE: u16 = 0x13c;
        let map = joydev_button_map(&[
            BTN_A,
            BTN_B,
            BTN_X,
            BTN_Y,
            BTN_TL,
            BTN_TR,
            BTN_SELECT,
            BTN_START,
            BTN_MODE,
            BTN_THUMBL,
            BTN_THUMBR,
        ]);
        let mapped: Vec<Option<usize>> = map.iter().copied().map(canonical_button).collect();
        assert_eq!(mapped[0], Some(0));
        assert_eq!(mapped[1], Some(1));
        assert_eq!(mapped[2], Some(2));
        assert_eq!(mapped[7], Some(9));
        assert_eq!(mapped[8], None);
    }
}
