//! Fixed Xbox-layout gamepad mapping matching th06-rs / th07-rs / th08-rs.

use crate::core::input::PadState;

pub const DPAD_UP: usize = 12;
pub const DPAD_DOWN: usize = 13;
pub const DPAD_LEFT: usize = 14;
pub const DPAD_RIGHT: usize = 15;

/// Virtual `th10.cfg` button index for canonical physical button `code` on
/// a semantic gamepad: A=Shot(0), B=Bomb(1), X=Skip(3), RB=Focus(2),
/// Start=Pause(4).
fn virtual_button(code: usize) -> Option<usize> {
    Some(match code {
        0 => 0,
        1 => 1,
        2 => 3,
        3 => 5,
        4 => 6,
        5 => 2,
        6 => 7,
        7 => 8,
        8 => 9,
        9 => 4,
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
