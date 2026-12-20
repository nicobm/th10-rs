//! Wayland app_id setup matching the desktop entry (`assets/th10-rs.svg`).

use winit::window::WindowAttributes;

const APP_ID: &str = "th10";

pub fn attrs(attrs: WindowAttributes) -> WindowAttributes {
    winit::platform::wayland::WindowAttributesExtWayland::with_name(attrs, APP_ID, APP_ID)
}
