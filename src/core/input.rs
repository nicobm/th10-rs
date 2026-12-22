//! TH10 input state (`InputPolling.cpp` 0x44A190/0x44A5F0, `InputState.cpp` 0x40AC20).
//!
//! Bit layout (shared by PollInputFrame, replay records and gameplay):
//! 0 Shot, 1 Bomb, 2 Focus, 3 Menu/Pause, 4 Up, 5 Down, 6 Left, 7 Right,
//! 8 Skip, 9 Q, 10 S, 11 Home/P, 12 Enter, 13 D, 14 R.

pub const SHOT: u16 = 1 << 0;
pub const BOMB: u16 = 1 << 1;
pub const FOCUS: u16 = 1 << 2;
pub const PAUSE: u16 = 1 << 3;
pub const UP: u16 = 1 << 4;
pub const DOWN: u16 = 1 << 5;
pub const LEFT: u16 = 1 << 6;
pub const RIGHT: u16 = 1 << 7;
pub const SKIP: u16 = 1 << 8;
pub const KEY_Q: u16 = 1 << 9;
pub const KEY_S: u16 = 1 << 10;
pub const KEY_HOME: u16 = 1 << 11;
pub const ENTER: u16 = 1 << 12;
pub const KEY_D: u16 = 1 << 13;
pub const KEY_R: u16 = 1 << 14;

pub const FRONT_END_INPUT_UP: u16 = 0x10;
pub const FRONT_END_INPUT_DOWN: u16 = 0x20;
pub const FRONT_END_INPUT_LEFT: u16 = 0x40;
pub const FRONT_END_INPUT_RIGHT: u16 = 0x80;
pub const FRONT_END_INPUT_CANCEL: u16 = 0x0a;
pub const FRONT_END_INPUT_CONFIRM: u16 = 0x1001;

pub const KEY_CONFIG_ACTIONS: usize = 5;
pub const REPLAY_MASK: u16 = 0x01f7;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadState {
    /// Button n is set in bit n (raw DirectInput button high bits / WinMM).
    pub buttons: u32,
    pub x: i32,
    pub y: i32,
    pub x_threshold: i32,
    pub y_threshold: i32,
}

impl PadState {
    pub fn button(&self, n: i16) -> bool {
        if n < 0 {
            return false;
        }
        let idx = (n as u32) & 31;
        (self.buttons >> idx) & 1 != 0
    }

    pub fn first_button(&self) -> i16 {
        if self.buttons == 0 {
            -1
        } else {
            self.buttons.trailing_zeros() as i16
        }
    }
}

/// Complete observed 0x6a-byte `InputBindingSetView`. The `FrontEndInputView`
/// aliases the same storage (its `current` dword is `current | previous << 16`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputBinding {
    pub current: u16,
    pub previous: u16,
    pub repeated: u16,
    pub pressed: u16,
    pub released: u16,
    pub hold_counters: [u16; 16],
    /// `FrontEndInputView::replayHoldCounter` at +0x2a.
    pub replay_hold_counter: u16,
    pub previous_raw: u16,
    pub previous_held: u16,
    pub repeat_flags: u16,
    pub frame_mask_032: u16,
    pub frame_mask_034: u16,
    pub unknown_036: u16,
    pub repeat_counters: [u16; 16],
    pub controller_mappings: [i16; 9],
}

impl Default for InputBinding {
    fn default() -> Self {
        Self {
            current: 0,
            previous: 0,
            repeated: 0,
            pressed: 0,
            released: 0,
            hold_counters: [0; 16],
            replay_hold_counter: 0,
            previous_raw: 0,
            previous_held: 0,
            repeat_flags: 0,
            frame_mask_032: 0,
            frame_mask_034: 0,
            unknown_036: 0,
            repeat_counters: [0; 16],
            controller_mappings: [0, 1, 2, 3, -1, -1, -1, -1, 4],
        }
    }
}

impl InputBinding {
    pub fn current_dword(&self) -> u32 {
        u32::from(self.current) | (u32::from(self.previous) << 16)
    }

    pub fn is_active_inline(&self, mask: u16) -> bool {
        (self.pressed & mask) != 0 || (self.repeated & mask) != 0
    }

    /// `FrontEndInputView::IsRepeated` 0x40ACE0.
    pub fn is_repeated(&self, mask: u16) -> bool {
        (self.pressed & mask) != 0 || (self.repeated & mask) != 0
    }

    /// `FrontEndInputView::UpdateDebugRepeat` 0x40AC20.
    pub fn update_debug_repeat(&mut self) {
        let mut bits = self.previous_raw;
        self.repeated = 0;
        for i in 0..16 {
            if bits & 1 != 0 {
                self.repeat_counters[i] = self.repeat_counters[i].wrapping_add(1);
                if self.repeat_counters[i] >= 26 {
                    self.repeat_flags |= 1;
                    self.repeat_counters[i] -= 8;
                }
            } else {
                self.repeat_counters[i] = 0;
            }
            bits >>= 1;
        }
        let changed = self.previous_raw ^ self.previous_held;
        self.frame_mask_032 = changed & self.previous_raw;
        self.frame_mask_034 = changed & !self.previous_raw;
    }
}

/// `MergeDirectButton`: button index into the 128-byte DirectInput array
/// (`signed char` high bit set when pressed).
pub fn merge_direct_button(out: &mut u16, button: i16, action: u16, buttons: &[u8; 128]) -> u32 {
    if button < 0 {
        return 0;
    }
    let pressed = buttons.get(button as usize).is_some_and(|&b| b & 0x80 != 0);
    if pressed {
        *out |= action;
        u32::from(action)
    } else {
        0
    }
}

fn merge_winmm_button(out: &mut u16, button: i16, action: u16, buttons: u32) -> u32 {
    if button < 0 {
        return 0;
    }
    let mask = 1u32 << ((button as u32) & 31);
    if buttons & mask != 0 {
        *out |= action;
        u32::from(action)
    } else {
        0
    }
}

/// `MergeJoystickInput` with the standard DirectInput pad state (0x44A190).
pub fn merge_joystick_input(buttons: u16, binding: &InputBinding, pad: &PadState) -> u16 {
    let mut out = buttons;
    let m = &binding.controller_mappings;
    for (button, action) in [
        (m[0], SHOT),
        (m[1], BOMB),
        (m[3], PAUSE),
        (m[2], FOCUS),
        (m[8], SKIP),
    ] {
        if button >= 0 {
            let mask = 1u32 << ((button as u32) & 31);
            if pad.buttons & mask != 0 {
                out |= action;
            }
        }
    }
    if pad.x < -pad.x_threshold {
        out |= LEFT;
    }
    if pad.y < -pad.y_threshold {
        out |= UP;
    }
    if pad.x > pad.x_threshold {
        out |= RIGHT;
    }
    if pad.y > pad.y_threshold {
        out |= DOWN;
    }
    out
}

/// WinMM joystick merge (the non-DirectInput branch of `MergeJoystickInput`).
pub fn merge_joystick_input_winmm(buttons: u16, binding: &InputBinding, raw: u32) -> u16 {
    let mut out = buttons;
    let m = &binding.controller_mappings;
    let _ = merge_winmm_button(&mut out, m[0], SHOT, raw);
    let _ = merge_winmm_button(&mut out, m[1], BOMB, raw);
    let _ = merge_winmm_button(&mut out, m[3], PAUSE, raw);
    let _ = merge_winmm_button(&mut out, m[2], FOCUS, raw);
    let _ = merge_winmm_button(&mut out, m[8], SKIP, raw);
    out
}

/// Decodes the Win32 VK state array exactly like the `PollInputFrame` Win32 branch.
pub fn keyboard_word_from_vk(state: &[u8; 256]) -> u16 {
    let mut keys: u8 = 0;
    for &vk in &[0x5au8, 0x58, 0x10, 0x1b, 0x26, 0x28, 0x25, 0x27] {
        keys = (keys >> 1) | (state[vk as usize] & 0x80);
    }
    let mut extra: u16 = 0;
    extra = (extra << 1) | u16::from(state[0x52] & 0x80);
    extra = (extra << 1) | u16::from(state[0x44] & 0x80);
    extra = (extra << 1) | u16::from(state[0x0d] & 0x80);
    extra = (extra << 1) | u16::from((state[0x24] | state[0x50]) & 0x80);
    extra = (extra << 1) | u16::from(state[0x53] & 0x80);
    extra = (extra << 1) | u16::from(state[0x51] & 0x80);
    extra = (extra << 1) | u16::from(state[0x11] & 0x80);
    let mut mask = u16::from(keys) | (extra << 1);
    if state[0x69] & 0x80 != 0 {
        mask |= 0x90;
    }
    if state[0x67] & 0x80 != 0 {
        mask |= 0x50;
    }
    if state[0x61] & 0x80 != 0 {
        mask |= 0x60;
    }
    if state[0x63] & 0x80 != 0 {
        mask |= 0xa0;
    }
    mask
}

/// Decodes the DirectInput DIK state array exactly like the direct branch.
pub fn keyboard_word_from_dik(state: &[u8; 256]) -> u16 {
    let mut keys: u8 = 0;
    for &dik in &[0x2cu8, 0x2d, 0x2a, 0x01, 0x48, 0x50, 0x4b, 0x4d] {
        let v = if dik == 0x48 || dik == 0x50 || dik == 0x4b || dik == 0x4d {
            state[dik as usize] | state[(dik - 0x80) as usize]
        } else {
            state[dik as usize]
        };
        keys = (keys >> 1) | (v & 0x80);
    }
    let mut extra: u16 = 0;
    extra = (extra << 1) | u16::from(state[0x13] & 0x80);
    extra = (extra << 1) | u16::from(state[0x20] & 0x80);
    extra = (extra << 1) | u16::from(state[0x1c] & 0x80);
    extra = (extra << 1) | u16::from((state[0x47] | state[0x19]) & 0x80);
    extra = (extra << 1) | u16::from(state[0x1f] & 0x80);
    extra = (extra << 1) | u16::from(state[0x10] & 0x80);
    extra = (extra << 1) | u16::from(state[0x1d] & 0x80);
    let mut mask = u16::from(keys) | (extra << 1);
    if state[0x49] & 0x80 != 0 {
        mask |= 0x90;
    }
    if state[0x47] & 0x80 != 0 {
        mask |= 0x50;
    }
    if state[0x4f] & 0x80 != 0 {
        mask |= 0x60;
    }
    if state[0x51] & 0x80 != 0 {
        mask |= 0xa0;
    }
    mask
}

/// `PollInputFrame` 0x44A5F0 for one binding: merges keyboard and pad,
/// updates hold repeat counters, edge flags and returns the current word.
pub fn poll_input_frame(binding: &mut InputBinding, keyboard_mask: u16, pad: &PadState) -> u16 {
    let merged = merge_joystick_input(keyboard_mask, binding, pad);
    binding.previous = binding.current;
    binding.current = merged;
    let mut repeat: u16 = 1;
    let mut bits = merged;
    binding.repeated = 0;
    for i in 0..16 {
        if bits & 1 != 0 {
            binding.hold_counters[i] = binding.hold_counters[i].wrapping_add(1);
            if binding.hold_counters[i] >= 26 {
                binding.repeated |= repeat;
                binding.hold_counters[i] -= 8;
            }
        } else {
            binding.hold_counters[i] = 0;
        }
        bits >>= 1;
        repeat <<= 1;
    }
    let current = binding.current;
    let changed = current ^ binding.previous;
    binding.pressed = changed & current;
    binding.released = changed & !current;
    merged
}

/// Replay recording update (`ReplayManager::ProcessFrame`, 0x4296D0): feeds the
/// held input word into the debug-repeat counters with the optional hold to
/// focus bit.
pub fn replay_record_input(
    input: &mut InputBinding,
    current_word: u16,
    behavior_flags: u32,
) {
    input.previous_held = input.previous_raw;
    input.previous_raw = current_word & REPLAY_MASK;
    if behavior_flags & 0x0200 != 0 {
        if input.previous_raw & SHOT != 0 {
            input.replay_hold_counter = input.replay_hold_counter.wrapping_add(1);
            if input.replay_hold_counter >= 8 {
                input.previous_raw |= FOCUS;
                input.replay_hold_counter = 8;
            }
        } else {
            input.replay_hold_counter = 0;
        }
    }
    input.update_debug_repeat();
}

/// Key name to TH10 input word used by `TH10_SCRIPT_KEYS`. Names match the
/// fixed TH10 keyboard map; multiple keys can be joined with `+` and numeric
/// masks in decimal or `0x` hex are accepted.
pub fn script_key_mask(name: &str) -> u16 {
    fn numeric(text: &str) -> Option<u16> {
        if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
            u16::from_str_radix(hex, 16).ok()
        } else if text.chars().all(|c| c.is_ascii_digit()) && !text.is_empty() {
            text.parse::<u16>().ok()
        } else {
            None
        }
    }
    let mut mask = 0u16;
    for part in name.split('+') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let lower = part.to_ascii_lowercase();
        let bit = match lower.as_str() {
            "up" | "w" => UP,
            "down" | "s" => DOWN | KEY_S,
            "left" | "a" => LEFT,
            "right" | "d" => RIGHT | KEY_D,
            "shoot" | "shot" | "j" | "z" => SHOT,
            "bomb" | "k" | "x" => BOMB,
            "focus" | "l" | "shift" => FOCUS,
            "menu" | "pause" | "esc" => PAUSE,
            "skip" | "i" | "u" | "ctrl" => SKIP,
            "enter" | "return" => ENTER,
            "q" => KEY_Q,
            "r" => KEY_R,
            "home" | "p" => KEY_HOME,
            other => numeric(other).unwrap_or(0),
        };
        mask |= bit;
    }
    mask
}

/// `TH10_SCRIPT_KEYS`: comma/newline-separated `frame:key`, `start-end:key`
/// ranges (inclusive frames), with optional `#` comments. Key names use
/// [`script_key_mask`]. Returns `None` for malformed specs or unknown keys.
pub fn parse_key_ranges(spec: &str) -> Option<Vec<(u32, u32, u16)>> {
    let mut entries = Vec::new();
    for line in spec.lines() {
        let line = line.split('#').next().unwrap_or("");
        for raw in line.split(',') {
            let item = raw.trim();
            if item.is_empty() {
                continue;
            }
            let (range, key) = item.split_once(':')?;
            let (start, end) = match range.split_once('-') {
                Some((a, b)) => (a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?),
                None => {
                    let frame = range.trim().parse::<u32>().ok()?;
                    (frame, frame)
                }
            };
            if end < start {
                return None;
            }
            let mask = script_key_mask(key);
            if mask == 0 {
                return None;
            }
            entries.push((start, end, mask));
        }
    }
    Some(entries)
}

/// Resolve the scripted input mask active at a logical frame.
pub fn script_keys_mask(entries: &[(u32, u32, u16)], frame: u64) -> u16 {
    let Ok(frame) = u32::try_from(frame) else {
        return 0;
    };
    entries
        .iter()
        .filter(|&&(start, end, _)| frame >= start && frame <= end)
        .fold(0u16, |mask, &(_, _, bits)| mask | bits)
}

/// Debug input script (`TH10_INPUT`): whitespace/comma-separated `mask` or
/// `frames:mask` entries, `#` comments; decimal or 0x hex.
pub fn parse_script(s: &str) -> Option<Vec<u16>> {
    let parse_num = |t: &str| {
        t.strip_prefix("0x")
            .map_or_else(|| t.parse::<u16>().ok(), |h| u16::from_str_radix(h, 16).ok())
    };
    let mut out = Vec::new();
    for line in s.lines() {
        let line = line.split('#').next().unwrap_or("");
        for item in line.split([',', ' ', '\t']).filter(|t| !t.is_empty()) {
            let (frames, mask) = match item.split_once(':') {
                Some((n, m)) => (n.parse::<usize>().ok()?, parse_num(m)?),
                None => (1, parse_num(item)?),
            };
            out.extend(std::iter::repeat_n(mask, frames));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk_mapping_bits() {
        let mut state = [0u8; 256];
        state[0x5a] = 0x80; // Z = shot
        state[0x58] = 0x80; // X = bomb
        state[0x10] = 0x80; // shift = focus
        state[0x1b] = 0x80; // esc = pause
        assert_eq!(
            keyboard_word_from_vk(&state),
            SHOT | BOMB | FOCUS | PAUSE
        );
        state[0x0d] = 0x80; // enter
        state[0x11] = 0x80; // ctrl = skip
        state[0x51] = 0x80; // Q
        state[0x53] = 0x80; // S
        state[0x50] = 0x80; // P = home
        state[0x44] = 0x80; // D
        state[0x52] = 0x80; // R
        state[0x26] = 0x80; // up
        state[0x28] = 0x80; // down
        state[0x25] = 0x80; // left
        state[0x27] = 0x80; // right
        assert_eq!(
            keyboard_word_from_vk(&state),
            SHOT
                | BOMB
                | FOCUS
                | PAUSE
                | UP
                | DOWN
                | LEFT
                | RIGHT
                | SKIP
                | KEY_Q
                | KEY_S
                | KEY_HOME
                | ENTER
                | KEY_D
                | KEY_R
        );
    }

    #[test]
    fn poll_repeat_timing() {
        let mut b = InputBinding::default();
        let pad = PadState::default();
        for frame in 1..=25 {
            let w = poll_input_frame(&mut b, SHOT, &pad);
            assert_eq!(w, SHOT);
            assert_eq!(b.pressed, if frame == 1 { SHOT } else { 0 });
            assert_eq!(b.repeated, 0);
        }
        // On the 26th held frame the counter reaches 26, repeated set, counter 18.
        let _ = poll_input_frame(&mut b, SHOT, &pad);
        assert_eq!(b.hold_counters[0], 18);
        assert_ne!(b.repeated & SHOT, 0);
        for _ in 0..8 {
            let _ = poll_input_frame(&mut b, SHOT, &pad);
        }
        assert_ne!(b.repeated & SHOT, 0);
    }

    #[test]
    fn debug_repeat_only_sets_bit_zero_of_repeat_flags() {
        let mut b = InputBinding::default();
        b.previous_raw = 0x0003;
        for _ in 0..30 {
            b.update_debug_repeat();
        }
        assert_eq!(b.repeat_flags, 1);
        assert_eq!(b.repeated, 0);
        assert!(b.repeat_counters[0] < 26 && b.repeat_counters[1] < 26);
    }

    #[test]
    fn joystick_merge_direct_mapping() {
        let mut b = InputBinding::default();
        b.controller_mappings = [0, 1, 2, 3, -1, -1, -1, -1, 4];
        let pad = PadState {
            buttons: 0b11111,
            x: 700,
            y: -700,
            x_threshold: 600,
            y_threshold: 600,
        };
        assert_eq!(
            merge_joystick_input(0, &b, &pad),
            SHOT | BOMB | FOCUS | PAUSE | SKIP | RIGHT | UP
        );
    }

    #[test]
    fn script_parser() {
        let v = parse_script("2:0x11, 1:0x1001 # comment\n3:0").expect("unexpected unwrap");
        assert_eq!(v, vec![0x11, 0x11, 0x1001, 0, 0, 0]);
    }

    #[test]
    fn script_key_ranges_parse_and_resolve_by_frame() {
        let ranges = parse_key_ranges(
            "20-23:z,30:enter,40-43:s+focus,50-51:0x1001 # comment\n60-61:esc",
        )
        .expect("key ranges");
        assert_eq!(ranges.len(), 5);
        assert_eq!(script_keys_mask(&ranges, 19), 0);
        assert_eq!(script_keys_mask(&ranges, 20), SHOT);
        assert_eq!(script_keys_mask(&ranges, 23), SHOT);
        assert_eq!(script_keys_mask(&ranges, 24), 0);
        assert_eq!(script_keys_mask(&ranges, 30), ENTER);
        assert_eq!(script_keys_mask(&ranges, 40), DOWN | KEY_S | FOCUS);
        assert_eq!(script_keys_mask(&ranges, 50), 0x1001);
        assert_eq!(script_keys_mask(&ranges, 60), PAUSE);
        assert_eq!(script_keys_mask(&ranges, u64::from(u32::MAX) + 1), 0);
        assert!(parse_key_ranges("x:z").is_none());
        assert!(parse_key_ranges("10-5:z").is_none());
        assert!(parse_key_ranges("10:not-a-key").is_none());
        assert_eq!(parse_key_ranges("  # empty\n").expect("empty"), Vec::new());
    }
}
