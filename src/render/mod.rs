//! wgpu renderer executing `out::drawlist::Recorder` command lists using
//! Vulkan.

#[cfg(feature = "platform")]
pub mod gfx;
pub mod text;
