//! wgpu renderer executing `out::drawlist::Recorder` command lists (pure
//! Vulkan by default or pure OpenGL/EGL with the `gl` feature).

#[cfg(feature = "platform")]
pub mod gfx;
pub mod text;
