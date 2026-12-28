//! Pure safe Rust 2024 port (TH10 v1.00a) of 東方風神録　～ Mountain of Faith.
//!
//! Translated from the N0zoM1z0/th10 C++ reconstruction following the
//! architecture of th06-rs / th07-rs / th08-rs: Linux-only, Wayland-only,
//! compile-time pure Vulkan (`vulkan`) or pure OpenGL/EGL (`gl`) wgpu renderer,
//! pure-Rust oxisound-pulse audio, direct launch and rootless `~/.local`
//! installation.

#![forbid(unsafe_code)]

pub mod app;
pub mod audio;
pub mod core;
pub mod crashlog;
pub mod formats;
#[cfg(feature = "platform")]
pub mod icon;
pub mod installer;
pub mod joystick;
pub mod out;
pub mod pacer;
pub mod platform;
pub mod render;
pub mod settings;
pub mod sources;
pub mod startup;
pub mod version;

#[cfg(all(
    feature = "platform",
    not(any(feature = "vulkan", feature = "gl"))
))]
compile_error!("the `platform` feature requires either `vulkan` or `gl`");
#[cfg(all(feature = "vulkan", feature = "gl"))]
compile_error!(
    "the `vulkan` and `gl` features are mutually exclusive; use \
     `--no-default-features --features gl` for the pure OpenGL/EGL build"
);
