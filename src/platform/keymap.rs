//! Fixed keyboard mapping over the TH10 input word: WASD + JKLI plus the
//! classic arrow / Z / X / Shift / Ctrl bindings, matching th06-rs / th07-rs /
//! th08-rs and the TH10 `PollInputFrame` VK table.

use crate::core::input::*;
use winit::keyboard::KeyCode;

pub fn table() -> &'static [(KeyCode, u16)] {
    &[
        (KeyCode::KeyW, UP),
        (KeyCode::ArrowUp, UP),
        (KeyCode::Numpad8, UP),
        (KeyCode::KeyS, DOWN | KEY_S),
        (KeyCode::ArrowDown, DOWN),
        (KeyCode::Numpad2, DOWN),
        (KeyCode::KeyA, LEFT),
        (KeyCode::ArrowLeft, LEFT),
        (KeyCode::Numpad4, LEFT),
        (KeyCode::KeyD, RIGHT | KEY_D),
        (KeyCode::ArrowRight, RIGHT),
        (KeyCode::Numpad6, RIGHT),
        (KeyCode::KeyJ, SHOT),
        (KeyCode::KeyZ, SHOT),
        (KeyCode::KeyK, BOMB),
        (KeyCode::KeyX, BOMB),
        (KeyCode::KeyL, FOCUS),
        (KeyCode::ShiftLeft, FOCUS),
        (KeyCode::ShiftRight, FOCUS),
        (KeyCode::Escape, PAUSE),
        (KeyCode::KeyI, SKIP),
        (KeyCode::ControlLeft, SKIP),
        (KeyCode::ControlRight, SKIP),
        (KeyCode::Enter, ENTER),
        (KeyCode::NumpadEnter, ENTER),
        (KeyCode::KeyQ, KEY_Q),
        (KeyCode::KeyR, KEY_R),
        (KeyCode::Home, KEY_HOME),
        (KeyCode::KeyP, KEY_HOME),
        (KeyCode::Numpad7, UP | LEFT),
        (KeyCode::Numpad9, UP | RIGHT),
        (KeyCode::Numpad1, DOWN | LEFT),
        (KeyCode::Numpad3, DOWN | RIGHT),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_include_wasd_jkli_and_classic() {
        let t = table();
        let bits = |k| t.iter().find(|e| e.0 == k).map_or(0, |e| e.1);
        assert_eq!(bits(KeyCode::KeyW), UP);
        assert_eq!(bits(KeyCode::KeyS), DOWN | KEY_S);
        assert_eq!(bits(KeyCode::KeyA), LEFT);
        assert_eq!(bits(KeyCode::KeyD), RIGHT | KEY_D);
        assert_eq!(bits(KeyCode::KeyJ), SHOT);
        assert_eq!(bits(KeyCode::KeyK), BOMB);
        assert_eq!(bits(KeyCode::KeyL), FOCUS);
        assert_eq!(bits(KeyCode::KeyI), SKIP);
        assert_eq!(bits(KeyCode::ArrowUp), UP);
        assert_eq!(bits(KeyCode::KeyZ), SHOT);
        assert_eq!(bits(KeyCode::KeyX), BOMB);
        assert_eq!(bits(KeyCode::ShiftLeft), FOCUS);
        assert_eq!(bits(KeyCode::Enter), ENTER);
    }
}
