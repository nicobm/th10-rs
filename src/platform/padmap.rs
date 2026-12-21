//! Fixed Xbox-layout gamepad mapping matching th06-rs / th07-rs / th08-rs.

use crate::core::input::PadState;

pub const DPAD_UP: usize = 12;
pub const DPAD_DOWN: usize = 13;
pub const DPAD_LEFT: usize = 14;
pub const DPAD_RIGHT: usize = 15;

/// Virtual `th10.cfg` button index for canonical physical button `code` on a
/// semantic gamepad. TH10's default `controllerMappings` bindings are
/// `[shot=0, bomb=1, focus=2, menu=3, ..., skip=4]`, so map:
/// A=Shot(0), B=Bomb(1), RB=Focus(2), Start=Menu/Pause(3), X=Skip(4).
fn virtual_button(code: usize) -> Option<usize> {
    Some(match code {
        0 => 0,
        1 => 1,
        2 => 4,
        3 => 5,
        4 => 6,
        5 => 2,
        6 => 7,
        7 => 8,
        8 => 9,
        9 => 3,
        10 => 10,
        11 => 11,
        _ => return None,
    })
}

pub fn map(phys: u32, axis: [i32; 2], semantic: bool) -> PadState {
    let buttons = if semantic {
        (0..32).filter(|&code| phys >> code & 1 != 0).fold(0, |b, code| {
            virtual_button(code).map_or(b, |v| b | 1 << v)
        })
    } else {
        phys & 0xFFFF
    };
    PadState {
        buttons,
        x: axis[0],
        y: axis[1],
        x_threshold: 600,
        y_threshold: 600,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::input::{
        BOMB, FOCUS, FRONT_END_INPUT_CANCEL, InputBinding, PAUSE, SHOT, SKIP,
        merge_joystick_input,
    };

    fn mapped_word(phys_bit: u32) -> u16 {
        let pad = map(phys_bit, [0, 0], true);
        let binding = InputBinding::default();
        merge_joystick_input(0, &binding, &pad)
    }

    #[test]
    fn xbox_layout_matches_port_actions_and_menu_cancel_mask() {
        assert_eq!(mapped_word(1 << 0), SHOT); // A
        assert_eq!(mapped_word(1 << 1), BOMB); // B
        assert_eq!(mapped_word(1 << 5), FOCUS); // RB
        assert_eq!(mapped_word(1 << 2), SKIP); // X
        assert_eq!(mapped_word(1 << 9), PAUSE); // Start
        assert_eq!(mapped_word(1 << 3), 0); // Y unassigned
        // X is dialogue skip, not a front-end cancel (B / Start are cancel).
        assert_eq!(mapped_word(1 << 2) & FRONT_END_INPUT_CANCEL, 0);
        assert_ne!(mapped_word(1 << 1) & FRONT_END_INPUT_CANCEL, 0);
        assert_ne!(mapped_word(1 << 9) & FRONT_END_INPUT_CANCEL, 0);
    }
}
