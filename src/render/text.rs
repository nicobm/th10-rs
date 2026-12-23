//! Pure-Rust text renderer with an `ab_glyph` platform font backend (no GDI,
//! no FreeType C).
//!
//! The target's `TextRenderer.cpp` / `TextBufferInvertAlpha.cpp` /
//! `TextSurfaceComposite.cpp` pipeline is translated into safe Rust:
//! [`TextRenderBuffer`] owns the 1024x64 format-switched DIB state, the
//! product `g_TextRenderFormats` table drives allocation, [`TextHelper`]
//! models `CreateTextBuffer`/fifteen-size font resources, shadow and alternate
//! `RenderTextToTexture` passes, alpha inversion/bleed and the source-rect
//! upload contract. The Windows GDI `HFONT`/`TextOutA` face backend is replaced
//! by the pure-Rust `ab_glyph` CJK font service; rasterized overlays are
//! emitted through `DrawCmd::Text`.

use std::sync::Arc;
use std::sync::OnceLock;

use crate::core::rng::Rng;
use crate::out::drawlist::{Recorder, TexId, TextureData};

const FONT_PATHS: &[&str] = &[
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Medium.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc",
    "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    "/usr/share/fonts/droid/DroidSansJapanese.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
];

static FONT_BYTES: OnceLock<Option<Vec<u8>>> = OnceLock::new();

pub const TEXT_FORMAT_X8R8G8B8: u32 = 0x16;
pub const TEXT_FORMAT_R5G6B5: u32 = 0x17;
pub const TEXT_FORMAT_X1R5G5B5: u32 = 0x18;
pub const TEXT_FORMAT_A8R8G8B8: u32 = 0x15;
pub const TEXT_FORMAT_A1R5G5B5: u32 = 0x19;
pub const TEXT_FORMAT_A4R4G4B4: u32 = 0x1a;

pub const TEXT_FONT_COUNT: usize = 15;
/// `CreateFontA` height arguments for the fifteen glyph-width buckets
/// `g_TextFont17`..`g_TextFont31`.
pub const TEXT_FONT_HEIGHTS: [u32; TEXT_FONT_COUNT] = [
    32, 34, 36, 38, 40, 42, 44, 46, 48, 50, 52, 54, 56, 58, 60,
];
/// CP932 face requested by `CreateFontA`.
pub const TEXT_FONT_FACE_CP932: &str = "ＭＳ ゴシック";

/// `TextRenderFormatInfo` from `g_TextRenderFormats` (ProductData).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRenderFormatInfo {
    pub format: i32,
    pub bit_count: u32,
    pub alpha_mask: u32,
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
}

pub const TEXT_RENDER_FORMATS: [TextRenderFormatInfo; 7] = [
    TextRenderFormatInfo {
        format: 0x16,
        bit_count: 32,
        alpha_mask: 0,
        red_mask: 0x00ff_0000,
        green_mask: 0x0000_ff00,
        blue_mask: 0x0000_00ff,
    },
    TextRenderFormatInfo {
        format: 0x15,
        bit_count: 32,
        alpha_mask: 0xff00_0000,
        red_mask: 0x00ff_0000,
        green_mask: 0x0000_ff00,
        blue_mask: 0x0000_00ff,
    },
    TextRenderFormatInfo {
        format: 0x18,
        bit_count: 16,
        alpha_mask: 0,
        red_mask: 0x7c00,
        green_mask: 0x03e0,
        blue_mask: 0x001f,
    },
    TextRenderFormatInfo {
        format: 0x17,
        bit_count: 16,
        alpha_mask: 0,
        red_mask: 0xf800,
        green_mask: 0x07e0,
        blue_mask: 0x001f,
    },
    TextRenderFormatInfo {
        format: 0x19,
        bit_count: 16,
        alpha_mask: 0x8000,
        red_mask: 0x7c00,
        green_mask: 0x03e0,
        blue_mask: 0x001f,
    },
    TextRenderFormatInfo {
        format: 0x1a,
        bit_count: 16,
        alpha_mask: 0xf000,
        red_mask: 0x0f00,
        green_mask: 0x00f0,
        blue_mask: 0x000f,
    },
    TextRenderFormatInfo {
        format: -1,
        bit_count: 0,
        alpha_mask: 0,
        red_mask: 0,
        green_mask: 0,
        blue_mask: 0,
    },
];

/// `FindTextRenderFormat` (0x436? helper): an explicit `-1` request returns
/// NULL, otherwise walk `g_TextRenderFormats` to the first matching row or
/// the terminating sentinel row.
pub fn find_text_render_format(format: i32) -> Option<&'static TextRenderFormatInfo> {
    if format == -1 {
        return None;
    }
    TEXT_RENDER_FORMATS
        .iter()
        .find(|info| info.format == format || info.format == -1)
}

fn load_font() -> Option<&'static [u8]> {
    FONT_BYTES
        .get_or_init(|| {
            let custom = std::env::var("TH10_FONT").ok().filter(|s| !s.is_empty());
            custom
                .into_iter()
                .chain(FONT_PATHS.iter().map(|s| (*s).to_owned()))
                .find_map(|p| {
                    let bytes = std::fs::read(&p).ok()?;
                    ab_glyph::FontRef::try_from_slice(&bytes).ok()?;
                    log::info!("text font: {p}");
                    Some(bytes)
                })
        })
        .as_deref()
}

/// TH10 text bitmap owner (`TextRenderBufferView`). The original keeps one
/// 1024x64 DIB at a time and switches between 32-bit A8R8G8B8 and 16-bit
/// A4R4G4B4 pixels.
#[derive(Clone, Debug)]
pub struct TextRenderBuffer {
    /// `TextRenderBufferView::unknown000[0x100]` random prefix initialized by
    /// `CreateTextBuffer`; preserved across `ReleaseBuffer`.
    pub unknown_000: [u8; 256],
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub image_size: u32,
    pub pitch: i32,
    pub pixels: Vec<u8>,
    allocated: bool,
}

impl Default for TextRenderBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRenderBuffer {
    pub fn new() -> Self {
        Self {
            unknown_000: [0; 256],
            format: u32::MAX,
            width: 0,
            height: 0,
            image_size: 0,
            pitch: 0,
            pixels: Vec::new(),
            allocated: false,
        }
    }

    /// `TextHelperView::CreateTextBuffer` allocation attempt: prefer
    /// A4R4G4B4, then fall back to A8R8G8B8.
    pub fn create_text_buffer() -> Self {
        Self::try_allocate_buffer(1024, 64, TEXT_FORMAT_A4R4G4B4)
            .or_else(|| Self::try_allocate_buffer(1024, 64, TEXT_FORMAT_A8R8G8B8))
            .unwrap_or_default()
    }

    /// `TextHelperView::CreateTextBuffer` (0x437A00): allocate the 1024x64
    /// 4444 buffer (with 8888 fallback) and fill the 256-byte RNG prefix
    /// from the shared RNG's upper seven bits.
    pub fn create_text_buffer_with_rng(rng: &mut Rng) -> Self {
        let mut buffer = Self::create_text_buffer();
        for byte in &mut buffer.unknown_000 {
            *byte = (rng.next_u16() >> 9) as u8;
        }
        buffer
    }

    /// `TextRenderBufferView::TryAllocateBuffer` (0x436AF0): row pitch is
    /// `((width * bitCount) / 8 + 3) / 4 * 4` (DWORD-aligned), and the
    /// requested DIB format is validated through `g_TextRenderFormats`.
    pub fn try_allocate_buffer(
        requested_width: u32,
        requested_height: u32,
        requested_format: u32,
    ) -> Option<Self> {
        let requested = i32::try_from(requested_format).ok()?;
        let format_info = find_text_render_format(requested)?;
        if format_info.format == -1 || format_info.bit_count == 0 {
            return None;
        }
        let row_pitch = (requested_width.wrapping_mul(format_info.bit_count) / 8)
            .wrapping_add(3)
            / 4
            * 4;
        let image_size = row_pitch.wrapping_mul(requested_height);
        Some(Self {
            unknown_000: [0; 256],
            format: requested_format,
            width: requested_width,
            height: requested_height,
            image_size,
            pitch: row_pitch as i32,
            pixels: vec![0; image_size as usize],
            allocated: true,
        })
    }

    /// `TextRenderBufferView::ReleaseBuffer` (0x436A30).
    pub fn release_buffer(&mut self) -> bool {
        let was_allocated = self.allocated;
        if was_allocated {
            self.width = 0;
            self.height = 0;
            self.pitch = 0;
            self.image_size = 0;
            self.pixels.clear();
            self.format = u32::MAX;
            self.allocated = false;
        }
        was_allocated
    }

    /// `TextRenderBufferView::FillColor` (0x43A730): fill 16-bit pixels
    /// with the high RGB nibbles of a D3DCOLOR (`AARRGGBB`), leaving the
    /// alpha nibble clear.
    pub fn fill_color(&mut self, color: u32) {
        let value = ((((color >> 20) & 15) << 4 | ((color >> 12) & 15)) << 4)
            | ((color >> 4) & 15);
        let value = value as u16;
        for chunk in self.pixels.as_chunks_mut::<2>().0 {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
    }

    /// `TextRenderBufferView::InvertAlpha` (0x437160).
    pub fn invert_alpha(&mut self, processed_rows: i32) -> bool {
        let byte_count = (self.pitch as i64 * processed_rows as i64).max(0) as usize;
        let byte_count = byte_count.min(self.pixels.len());
        match self.format {
            TEXT_FORMAT_A4R4G4B4 => {
                let mut index = 1usize;
                while index < byte_count {
                    self.pixels[index] ^= 0xf0;
                    index += 2;
                }
            }
            TEXT_FORMAT_A1R5G5B5 => {
                let mut index = 0usize;
                while index + 1 < byte_count {
                    let mut pixel = u16::from_le_bytes([
                        self.pixels[index],
                        self.pixels[index + 1],
                    ]);
                    pixel ^= 0x8000;
                    if pixel & 0x8000 == 0 {
                        pixel = 0;
                    }
                    let bytes = pixel.to_le_bytes();
                    self.pixels[index] = bytes[0];
                    self.pixels[index + 1] = bytes[1];
                    index += 2;
                }
            }
            TEXT_FORMAT_A8R8G8B8 => {
                let mut index = 3usize;
                while index < byte_count {
                    self.pixels[index] = !self.pixels[index];
                    index += 4;
                }
            }
            _ => return false,
        }
        true
    }

    fn pixel_at(&self, index: usize) -> &[u8] {
        &self.pixels[index..index + 4]
    }

    /// `TextRenderBufferApplyAlphaBleed` (0x436DA0). Transparent pixels copy
    /// the averaged RGB of nonzero-alpha four-neighbours; their alpha stays
    /// zero. The 4444 path reprocesses the target's quirky nibble halving.
    pub fn apply_alpha_bleed(&mut self, processed_rows: u32) -> bool {
        match self.format {
            TEXT_FORMAT_A8R8G8B8 => {
                let pitch = self.pitch.max(0) as usize;
                if pitch == 0 {
                    return true;
                }
                let width = self.width as usize;
                let height = self.height as usize;
                let rows = (processed_rows as usize).min(height);
                for y in 0..rows {
                    for x in 0..width {
                        let index = y * pitch + x * 4;
                        if index + 4 > self.pixels.len() {
                            continue;
                        }
                        if self.pixels[index + 3] != 0 {
                            continue;
                        }
                        let mut sums = [0u32; 3];
                        let mut count = 0u32;
                        let mut accumulate = |neighbor: usize| {
                            if neighbor + 4 > self.pixels.len() {
                                return;
                            }
                            let p = self.pixel_at(neighbor);
                            if p[3] != 0 {
                                sums[0] += u32::from(p[2]);
                                sums[1] += u32::from(p[1]);
                                sums[2] += u32::from(p[0]);
                                count += 1;
                            }
                        };
                        if x > 0 {
                            accumulate(index - 4);
                        }
                        if x + 1 < width {
                            accumulate(index + 4);
                        }
                        if y > 0 {
                            accumulate(index - pitch);
                        }
                        if y + 1 < height {
                            accumulate(index + pitch);
                        }
                        if count > 1 {
                            sums[0] /= count;
                            sums[1] /= count;
                            sums[2] /= count;
                        }
                        self.pixels[index + 2] = sums[0] as u8;
                        self.pixels[index + 1] = sums[1] as u8;
                        self.pixels[index] = sums[2] as u8;
                    }
                }
            }
            TEXT_FORMAT_A4R4G4B4 => {
                let pitch = self.pitch.max(0) as usize;
                if pitch < 2 {
                    return true;
                }
                let width = self.width as usize;
                let height = self.height as usize;
                let rows = (processed_rows as usize).min(height);
                for y in 0..rows {
                    for x in 0..width {
                        let index = y * pitch + x * 2;
                        if index + 2 > self.pixels.len() {
                            continue;
                        }
                        let pixel = u16::from_le_bytes([
                            self.pixels[index],
                            self.pixels[index + 1],
                        ]);
                        if pixel & 0xf000 != 0 {
                            continue;
                        }
                        let mut sums = [0u32; 3];
                        let mut count = 0u32;
                        let mut accumulate = |neighbor: usize| {
                            if neighbor + 2 > self.pixels.len() {
                                return;
                            }
                            let p = u16::from_le_bytes([
                                self.pixels[neighbor],
                                self.pixels[neighbor + 1],
                            ]);
                            if p & 0xf000 != 0 {
                                sums[0] += u32::from((p >> 8) & 0x0f);
                                sums[1] += u32::from((p >> 4) & 0x0f);
                                sums[2] += u32::from(p & 0x0f);
                                count += 1;
                            }
                        };
                        if x > 0 {
                            accumulate(index - 2);
                        }
                        if x + 1 < width {
                            accumulate(index + 2);
                        }
                        if y > 0 {
                            accumulate(index - pitch);
                        }
                        if y + 1 < height {
                            accumulate(index + pitch);
                        }
                        if count > 1 {
                            sums[0] /= count;
                            sums[1] /= count;
                            sums[2] /= count;
                        }
                        // TH10 halves each averaged four-bit channel here.
                        sums[0] >>= 1;
                        sums[1] >>= 1;
                        sums[2] >>= 1;
                        let out = (pixel & 0xf000)
                            | (((sums[0] & 0xf) as u16) << 8)
                            | (((sums[1] & 0xf) as u16) << 4)
                            | ((sums[2] & 0xf) as u16);
                        let bytes = out.to_le_bytes();
                        self.pixels[index] = bytes[0];
                        self.pixels[index + 1] = bytes[1];
                    }
                }
            }
            _ => {}
        }
        true
    }

    /// `BlendTextBitmapToSurface` (0x437750). Copies/blends this buffer into
    /// a destination surface of the same pixel format, matching the original
    /// format-dependent arithmetic byte for byte.
    #[allow(clippy::too_many_arguments)]
    pub fn blend_to_surface(
        &self,
        destination: &mut [u8],
        destination_pitch: usize,
        destination_format: u32,
        column: usize,
        row: usize,
        pixel_width: usize,
        rows: usize,
    ) -> bool {
        if !self.allocated || destination_format != self.format {
            return false;
        }
        let source_pitch = self.pitch.max(0) as usize;
        match self.format {
            TEXT_FORMAT_A8R8G8B8 => {
                for y in 0..rows {
                    let src_row = y * source_pitch;
                    let dst_row = (row + y) * destination_pitch + column * 4;
                    for x in 0..pixel_width {
                        let s = src_row + x * 4;
                        let d = dst_row + x * 4;
                        if s + 4 > self.pixels.len() || d + 4 > destination.len() {
                            return false;
                        }
                        let opacity = u32::from(self.pixels[s + 3]);
                        for c in 0..3 {
                            let src = u32::from(self.pixels[s + c]);
                            let dst = u32::from(destination[d + c]);
                            let mixed = (src.wrapping_sub(dst)).wrapping_mul(opacity) >> 8;
                            destination[d + c] = destination[d + c].wrapping_add(mixed as u8);
                        }
                    }
                }
            }
            TEXT_FORMAT_A1R5G5B5 => {
                for y in 0..rows {
                    let src_row = y * source_pitch;
                    let dst_row = (row + y) * destination_pitch + column * 2;
                    for x in 0..pixel_width {
                        let s = src_row + x * 2;
                        let d = dst_row + x * 2;
                        if s + 2 > self.pixels.len() || d + 2 > destination.len() {
                            return false;
                        }
                        let pixel = u16::from_le_bytes([self.pixels[s], self.pixels[s + 1]]);
                        if pixel & 0x8000 != 0 {
                            destination[d..d + 2].copy_from_slice(&pixel.to_le_bytes());
                        }
                    }
                }
            }
            TEXT_FORMAT_A4R4G4B4 => {
                for y in 0..rows {
                    let src_row = y * source_pitch;
                    let dst_row = (row + y) * destination_pitch + column * 2;
                    for x in 0..pixel_width {
                        let s = src_row + x * 2;
                        let d = dst_row + x * 2;
                        if s + 2 > self.pixels.len() || d + 2 > destination.len() {
                            return false;
                        }
                        let src0 = self.pixels[s];
                        let src1 = self.pixels[s + 1];
                        let alpha = u32::from(src1 >> 4);
                        let source_high = i32::from(src0 >> 4);
                        let dest_high = i32::from(destination[d] >> 4);
                        let high = dest_high
                            + (((source_high - dest_high) * alpha as i32) >> 4);
                        destination[d] = (high << 4) as u8;
                        destination[d] |= ((u32::from(src0 & 15) * alpha) >> 4) as u8;
                        let original_high_byte = u32::from(destination[d + 1]);
                        let mut new_alpha = ((original_high_byte >> 2) & 0x3c) + alpha;
                        if new_alpha > 15 {
                            new_alpha = 15;
                        }
                        let prior_low = (original_high_byte & 15) as i32;
                        let replacement_low = prior_low
                            + (((i32::from(src1 & 15) - prior_low) * alpha as i32) >> 4);
                        destination[d + 1] =
                            ((new_alpha << 4) | replacement_low as u32) as u8;
                    }
                }
            }
            _ => return false,
        }
        true
    }
}

/// Pixel rectangle passed to the text helper (`D3d9RectView`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl TextRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
}

/// Platform sink for `D3DXLoadSurfaceFromMemory` in the text helper. The
/// concrete wgpu texture path is separate; tests record the upload rectangle,
/// format and buffer bytes supplied by the renderer stages.
pub trait TextTextureUpload {
    #[allow(clippy::too_many_arguments)]
    fn upload_text_surface(
        &mut self,
        destination: TextRect,
        pixels: &[u8],
        format: u32,
        pitch: i32,
        source: TextRect,
        filter: u32,
        color_key: u32,
    );
}

/// `D3DXLoadSurfaceFromMemory` sink writing into one `Recorder` texture.
pub struct RecorderTextureUpload<'a> {
    pub recorder: &'a mut Recorder,
    pub texture: TexId,
}

fn sample_text_pixel(
    pixels: &[u8],
    pitch: usize,
    format: u32,
    x: i32,
    y: i32,
) -> Option<[u8; 4]> {
    if x < 0 || y < 0 {
        return None;
    }
    match format {
        TEXT_FORMAT_A4R4G4B4 => {
            let index = y as usize * pitch + x as usize * 2;
            let src = pixels.get(index..index + 2)?;
            let pixel = u16::from_le_bytes([src[0], src[1]]);
            let a = ((pixel >> 12) & 0xf) as u8 * 17;
            let r = ((pixel >> 8) & 0xf) as u8 * 17;
            let g = ((pixel >> 4) & 0xf) as u8 * 17;
            let b = (pixel & 0xf) as u8 * 17;
            Some([r, g, b, a])
        }
        TEXT_FORMAT_A8R8G8B8 => {
            let index = y as usize * pitch + x as usize * 4;
            let src = pixels.get(index..index + 4)?;
            Some([src[2], src[1], src[0], src[3]])
        }
        _ => None,
    }
}

impl TextTextureUpload for RecorderTextureUpload<'_> {
    fn upload_text_surface(
        &mut self,
        destination: TextRect,
        pixels: &[u8],
        format: u32,
        pitch: i32,
        source: TextRect,
        _filter: u32,
        _color_key: u32,
    ) {
        let dst_w = destination.right - destination.left;
        let dst_h = destination.bottom - destination.top;
        let src_w = source.right - source.left;
        let src_h = source.bottom - source.top;
        if dst_w <= 0 || dst_h <= 0 || src_w <= 0 || src_h <= 0 || pitch <= 0 {
            return;
        }
        let Some(texture) = self.recorder.textures.get(self.texture.index()).cloned() else {
            return;
        };
        let mut rgba = texture.rgba.to_vec();
        let pitch = pitch as usize;
        for dy in 0..dst_h {
            let ty = destination.top + dy;
            if ty < 0 || ty as u32 >= texture.height {
                continue;
            }
            // D3DX linear sampling of texel centers from the source rectangle
            // into the destination sprite rectangle.
            let sy = (dy as f32 + 0.5) * src_h as f32 / dst_h as f32 - 0.5;
            let y0 = sy.floor() as i32;
            let wy = sy - sy.floor();
            let clamp_y = |v: i32| {
                v.clamp(source.top, source.top + src_h - 1)
            };
            let y0c = clamp_y(source.top + y0);
            let y1c = clamp_y(source.top + y0 + 1);
            for dx in 0..dst_w {
                let tx = destination.left + dx;
                if tx < 0 || tx as u32 >= texture.width {
                    continue;
                }
                let sx = (dx as f32 + 0.5) * src_w as f32 / dst_w as f32 - 0.5;
                let x0 = sx.floor() as i32;
                let wx = sx - sx.floor();
                let clamp_x = |v: i32| {
                    v.clamp(source.left, source.left + src_w - 1)
                };
                let x0c = clamp_x(source.left + x0);
                let x1c = clamp_x(source.left + x0 + 1);
                let Some(c00) = sample_text_pixel(pixels, pitch, format, x0c, y0c) else {
                    continue;
                };
                let Some(c10) = sample_text_pixel(pixels, pitch, format, x1c, y0c) else {
                    continue;
                };
                let Some(c01) = sample_text_pixel(pixels, pitch, format, x0c, y1c) else {
                    continue;
                };
                let Some(c11) = sample_text_pixel(pixels, pitch, format, x1c, y1c) else {
                    continue;
                };
                let dst = (ty as usize * texture.width as usize + tx as usize) * 4;
                for c in 0..4 {
                    let top = f32::from(c00[c]) * (1.0 - wx) + f32::from(c10[c]) * wx;
                    let bottom = f32::from(c01[c]) * (1.0 - wx) + f32::from(c11[c]) * wx;
                    rgba[dst + c] = (top * (1.0 - wy) + bottom * wy)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
        }
        self.recorder.set_texture(
            self.texture,
            TextureData {
                width: texture.width,
                height: texture.height,
                rgba: Arc::from(rgba),
                label: texture.label,
            },
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextFont {
    /// Inclusive lower glyph-width bucket (`g_TextFont17`..`g_TextFont31`).
    pub glyph_width: u32,
    /// GDI `CreateFontA` height argument (`32`..`60`, step 2).
    pub height: u32,
    pub face: &'static str,
    pub alive: bool,
}

/// Pure-Rust counterpart of the fifteen shared `HFONT` globals. The GDI
/// handle table is represented by optional font descriptors; `CreateFontA`
/// fills all fifteen slots and `DeleteObject` retires them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextFontResources {
    pub fonts: [Option<TextFont>; TEXT_FONT_COUNT],
}

impl Default for TextFontResources {
    fn default() -> Self {
        Self::new()
    }
}

impl TextFontResources {
    pub fn new() -> Self {
        Self {
            fonts: [None; TEXT_FONT_COUNT],
        }
    }

    /// The fifteen `CreateFontA` calls in `TextHelperView::CreateTextBuffer`.
    pub fn create_all(&mut self) {
        for (index, height) in TEXT_FONT_HEIGHTS.iter().copied().enumerate() {
            self.fonts[index] = Some(TextFont {
                glyph_width: 17 + index as u32,
                height,
                face: TEXT_FONT_FACE_CP932,
                alive: true,
            });
        }
    }

    /// `DeleteObject` sweep performed by `TextReleaseFontResources`.
    pub fn release_all(&mut self) {
        for slot in &mut self.fonts {
            if let Some(font) = slot.as_mut() {
                font.alive = false;
            }
            *slot = None;
        }
    }

    pub fn select_for_glyph_width(&self, glyph_width: i32) -> Option<TextFont> {
        self.fonts
            .get(font_index_for_glyph_width(glyph_width))
            .copied()
            .flatten()
            .filter(|font| font.alive)
    }

    pub fn active_count(&self) -> usize {
        self.fonts
            .iter()
            .filter(|font| font.is_some_and(|f| f.alive))
            .count()
    }
}

/// Font table order from the target's `if (glyphWidth <= N)` ladder:
/// width <=17 selects font17, 18 selects font18, ..., 31+ selects font31.
pub fn font_index_for_glyph_width(glyph_width: i32) -> usize {
    let clamped = glyph_width.max(17);
    (clamped - 17).min(14) as usize
}

/// `TextHelperView` owner: shared text bitmap plus the fifteen font slots.
#[derive(Clone, Debug)]
pub struct TextHelper {
    pub buffer: TextRenderBuffer,
    pub fonts: TextFontResources,
}

impl Default for TextHelper {
    fn default() -> Self {
        Self::new()
    }
}

impl TextHelper {
    pub fn new() -> Self {
        Self {
            buffer: TextRenderBuffer::new(),
            fonts: TextFontResources::new(),
        }
    }

    /// `TextHelperView::CreateTextBuffer` (0x437A00): allocate the 1024x64
    /// A4R4G4B4 text bitmap (falling back to A8R8G8B8), fill the 256-byte
    /// RNG prefix, then create all fifteen fixed-pitch font slots.
    pub fn create_text_buffer(rng: &mut Rng) -> Self {
        let buffer = TextRenderBuffer::create_text_buffer_with_rng(rng);
        let mut fonts = TextFontResources::new();
        fonts.create_all();
        Self { buffer, fonts }
    }

    /// `TextReleaseFontResources` (0x437D10): release the bitmap buffer and
    /// delete all fifteen font slots, with no null checks on the font slots.
    pub fn release_font_resources(&mut self) -> bool {
        let released = self.buffer.release_buffer();
        self.fonts.release_all();
        released
    }

    fn upload_rendered_text(
        &self,
        rectangle: TextRect,
        glyph_width: i32,
        target: &mut impl TextTextureUpload,
    ) {
        let width_delta = (rectangle.right as u32).wrapping_sub(rectangle.left as u32);
        let mut source_right = width_delta
            .wrapping_mul(2)
            .wrapping_add(22) as i32;
        if source_right > 1024 {
            source_right = 1024;
        }
        let source = TextRect {
            left: 0,
            top: 0,
            right: source_right,
            bottom: (glyph_width as u32)
                .wrapping_mul(2)
                .wrapping_add(2) as i32,
        };
        target.upload_text_surface(
            rectangle,
            &self.buffer.pixels,
            self.buffer.format,
            self.buffer.pitch,
            source,
            4,
            0,
        );
    }

    /// `TextHelperView::RenderTextToTexture` (0x437DB0): shadow pass at
    /// `(x*2+2, 2)` with color 0, foreground pass at `(x*2, 0)`, alpha
    /// inversion before/after, alpha bleed and source-rect texture upload.
    #[allow(clippy::too_many_arguments)]
    pub fn render_text_to_texture(
        &mut self,
        rectangle: TextRect,
        x: i32,
        glyph_width: i32,
        color: u32,
        text: &str,
        target: &mut impl TextTextureUpload,
    ) -> bool {
        if self.buffer.pixels.is_empty() {
            return false;
        }
        let font = self.fonts.select_for_glyph_width(glyph_width);
        let height = font
            .map_or(TEXT_FONT_HEIGHTS[font_index_for_glyph_width(glyph_width)], |f| {
                f.height
            }) as f32;
        let glyph_width = glyph_width.max(17);
        self.buffer.pixels.fill(0);
        let processed_rows = (glyph_width as u32).wrapping_mul(2).wrapping_add(6);
        self.buffer.invert_alpha(processed_rows as i32);
        draw_text_coverage(&mut self.buffer, x.wrapping_mul(2).wrapping_add(2), 2, text, height, 0);
        draw_text_coverage(&mut self.buffer, x.wrapping_mul(2), 0, text, height, color);
        self.buffer.invert_alpha(processed_rows as i32);
        self.buffer.apply_alpha_bleed(processed_rows);
        self.upload_rendered_text(rectangle, glyph_width, target);
        true
    }

    /// `TextHelperView::RenderTextToTextureAlternate` (0x437FE0): fill the
    /// 16-bit buffer with the high color nibbles, run a single foreground
    /// pass and the same inversion/bleed/upload sequence.
    #[allow(clippy::too_many_arguments)]
    pub fn render_text_to_texture_alternate(
        &mut self,
        rectangle: TextRect,
        x: i32,
        glyph_width: i32,
        color: u32,
        text: &str,
        target: &mut impl TextTextureUpload,
    ) -> bool {
        if self.buffer.pixels.is_empty() {
            return false;
        }
        let font = self.fonts.select_for_glyph_width(glyph_width);
        let height = font
            .map_or(TEXT_FONT_HEIGHTS[font_index_for_glyph_width(glyph_width)], |f| {
                f.height
            }) as f32;
        let glyph_width = glyph_width.max(17);
        self.buffer.fill_color(color);
        let processed_rows = (glyph_width as u32).wrapping_mul(2).wrapping_add(6);
        self.buffer.invert_alpha(processed_rows as i32);
        draw_text_coverage(&mut self.buffer, x.wrapping_mul(2), 0, text, height, color);
        self.buffer.invert_alpha(processed_rows as i32);
        self.buffer.apply_alpha_bleed(processed_rows);
        self.upload_rendered_text(rectangle, glyph_width, target);
        true
    }
}

fn write_coverage_pixel(
    buffer: &mut TextRenderBuffer,
    px: i32,
    py: i32,
    color: u32,
    coverage: u8,
) {
    if coverage == 0 || px < 0 || py < 0 {
        return;
    }
    let width = buffer.width as i32;
    let height = buffer.height as i32;
    if px >= width || py >= height {
        return;
    }
    let pitch = buffer.pitch.max(0) as usize;
    let pixel_size = match buffer.format {
        TEXT_FORMAT_A4R4G4B4 => 2usize,
        TEXT_FORMAT_A8R8G8B8 | TEXT_FORMAT_X8R8G8B8 => 4usize,
        _ => return,
    };
    let index = py as usize * pitch + px as usize * pixel_size;
    if index + pixel_size > buffer.pixels.len() {
        return;
    }
    match buffer.format {
        TEXT_FORMAT_A4R4G4B4 => {
            let rgb = (((color >> 20) & 15) << 8)
                | (((color >> 12) & 15) << 4)
                | ((color >> 4) & 15);
            let cov = (u32::from(coverage) * 15 + 127) / 255;
            let pre_alpha = (15 - cov) as u16;
            let pixel = (pre_alpha << 12) | (rgb as u16 & 0x0fff);
            buffer.pixels[index..index + 2].copy_from_slice(&pixel.to_le_bytes());
        }
        TEXT_FORMAT_A8R8G8B8 | TEXT_FORMAT_X8R8G8B8 => {
            let b = (color & 0xff) as u8;
            let g = ((color >> 8) & 0xff) as u8;
            let r = ((color >> 16) & 0xff) as u8;
            let pre_alpha = 255u8.saturating_sub(coverage);
            buffer.pixels[index] = b;
            buffer.pixels[index + 1] = g;
            buffer.pixels[index + 2] = r;
            buffer.pixels[index + 3] = pre_alpha;
        }
        _ => {}
    }
}

fn draw_text_coverage(
    buffer: &mut TextRenderBuffer,
    dest_x: i32,
    dest_y: i32,
    text: &str,
    cell: f32,
    color: u32,
) {
    let Some((mask_width, _, mask)) = rasterize_coverage(text, cell) else {
        return;
    };
    let mask_width = (mask_width as usize).max(1);
    for (index, &coverage) in mask.iter().enumerate() {
        if coverage == 0 {
            continue;
        }
        let px = dest_x + (index % mask_width) as i32;
        let py = dest_y + (index / mask_width) as i32;
        write_coverage_pixel(buffer, px, py, color, coverage);
    }
}

fn rgba8_alpha_bleed(pixels: &mut [u8], width: usize, height: usize) {
    if width == 0 || height == 0 || pixels.len() < width * height * 4 {
        return;
    }
    for y in 0..height {
        for x in 0..width {
            let index = (y * width + x) * 4;
            if pixels[index + 3] != 0 {
                continue;
            }
            let mut sums = [0u32; 3];
            let mut count = 0u32;
            let mut accumulate = |neighbor: usize| {
                if pixels[neighbor + 3] != 0 {
                    sums[0] += u32::from(pixels[neighbor]);
                    sums[1] += u32::from(pixels[neighbor + 1]);
                    sums[2] += u32::from(pixels[neighbor + 2]);
                    count += 1;
                }
            };
            if x > 0 {
                accumulate(index - 4);
            }
            if x + 1 < width {
                accumulate(index + 4);
            }
            if y > 0 {
                accumulate(index - width * 4);
            }
            if y + 1 < height {
                accumulate(index + width * 4);
            }
            if count > 1 {
                sums[0] /= count;
                sums[1] /= count;
                sums[2] /= count;
            }
            pixels[index] = sums[0] as u8;
            pixels[index + 1] = sums[1] as u8;
            pixels[index + 2] = sums[2] as u8;
        }
    }
}

fn rasterize_coverage(text: &str, cell: f32) -> Option<(u32, u32, Vec<u8>)> {
    use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
    let bytes = load_font()?;
    let font = FontRef::try_from_slice(bytes).ok()?;
    let cell = cell.max(1.0);
    let scale = PxScale::from(cell);
    let scaled = font.as_scaled(scale);
    let mut width = 0.0f32;
    for ch in text.chars() {
        width += scaled.h_advance(font.glyph_id(ch));
    }
    let w = width.ceil().max(1.0) as u32 + 2;
    let h = (cell * 1.5).ceil().max(1.0) as u32 + 2;
    let mut coverage = vec![0u8; w as usize * h as usize];
    let baseline = cell * 0.86 + 1.0;
    let mut pen = 1.0f32;
    for ch in text.chars() {
        let id = font.glyph_id(ch);
        let g = id.with_scale_and_position(scale, point(pen, baseline));
        pen += scaled.h_advance(id);
        let Some(outline) = font.outline_glyph(g) else {
            continue;
        };
        let bounds = outline.px_bounds();
        outline.draw(|gx, gy, coverage_value| {
            let px = bounds.min.x as i32 + gx as i32;
            let py = bounds.min.y as i32 + gy as i32;
            if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                let a = (coverage_value.clamp(0.0, 1.0) * 255.0) as u8;
                coverage[py as usize * w as usize + px as usize] = a;
            }
        });
    }
    Some((w, h, coverage))
}

/// Rasterizes one line of text into white RGBA8 with coverage in the alpha
/// channel. `cell` is the glyph cell height in pixels (e.g. 16.0 * scale).
pub fn rasterize(text: &str, cell: f32) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, coverage) = rasterize_coverage(text, cell)?;
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    for (index, &alpha) in coverage.iter().enumerate() {
        let off = index * 4;
        rgba[off] = 255;
        rgba[off + 1] = 255;
        rgba[off + 2] = 255;
        rgba[off + 3] = alpha;
    }
    // Mirror the original post-raster alpha bleed so linear filtering does
    // not sample black RGB from transparent texels at glyph edges.
    rgba8_alpha_bleed(&mut rgba, w as usize, h as usize);
    Some((w, h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_color_and_invert_alpha_match_4444_and_8888_layouts() {
        let mut buffer =
            TextRenderBuffer::try_allocate_buffer(4, 2, TEXT_FORMAT_A4R4G4B4).expect("unexpected unwrap");
        assert_eq!(buffer.pitch, 8);
        assert_eq!(buffer.image_size, 16);
        buffer.fill_color(0xaa_12_de_34);
        // High nibbles 1, d, 3 -> 0x1d3 per 16-bit pixel.
        assert_eq!(
            u16::from_le_bytes([buffer.pixels[0], buffer.pixels[1]]),
            0x01d3
        );
        assert!(buffer.invert_alpha(2));
        assert_eq!(
            u16::from_le_bytes([buffer.pixels[0], buffer.pixels[1]]),
            0xf1d3
        );

        let mut a1555 =
            TextRenderBuffer::try_allocate_buffer(2, 1, TEXT_FORMAT_A1R5G5B5).expect("unexpected unwrap");
        a1555.pixels[0..2].copy_from_slice(&0x7c00u16.to_le_bytes());
        assert!(a1555.invert_alpha(1));
        assert_eq!(
            u16::from_le_bytes([a1555.pixels[0], a1555.pixels[1]]),
            0xfc00
        );
        assert!(a1555.invert_alpha(1));
        assert_eq!(
            u16::from_le_bytes([a1555.pixels[0], a1555.pixels[1]]),
            0x0000
        );

        let mut a8888 =
            TextRenderBuffer::try_allocate_buffer(1, 1, TEXT_FORMAT_A8R8G8B8).expect("unexpected unwrap");
        a8888.pixels.copy_from_slice(&[1, 2, 3, 0]);
        assert!(a8888.invert_alpha(1));
        assert_eq!(a8888.pixels, vec![1, 2, 3, 255]);
    }

    #[test]
    fn alpha_bleed_averages_nonzero_neighbours_and_keeps_alpha_zero() {
        let mut buffer =
            TextRenderBuffer::try_allocate_buffer(3, 3, TEXT_FORMAT_A8R8G8B8).expect("unexpected unwrap");
        let set = |buf: &mut TextRenderBuffer, x: usize, y: usize, rgba: [u8; 4]| {
            let off = (y * 3 + x) * 4;
            buf.pixels[off..off + 4].copy_from_slice(&rgba);
        };
        set(&mut buffer, 1, 0, [100, 0, 0, 255]);
        set(&mut buffer, 0, 1, [0, 200, 0, 255]);
        set(&mut buffer, 2, 1, [0, 0, 60, 255]);
        set(&mut buffer, 1, 2, [40, 40, 40, 0]);
        assert!(buffer.apply_alpha_bleed(3));
        // Center pixel averages R=100, G=200, B=60 over four valid neighbours;
        // the bottom neighbour has zero alpha and is ignored.
        let off = (1 * 3 + 1) * 4;
        assert_eq!(&buffer.pixels[off..off + 4], &[33, 66, 20, 0]);

        // 4444 path halves the averaged nibble channels after averaging.
        let mut b4444 =
            TextRenderBuffer::try_allocate_buffer(4, 3, TEXT_FORMAT_A4R4G4B4).expect("unexpected unwrap");
        let pitch = b4444.pitch as usize;
        let set4444 = |buf: &mut TextRenderBuffer, x: usize, y: usize, pixel: u16| {
            let off = y * pitch + x * 2;
            buf.pixels[off..off + 2].copy_from_slice(&pixel.to_le_bytes());
        };
        set4444(&mut b4444, 1, 0, 0xf00f);
        set4444(&mut b4444, 0, 1, 0xf0f0);
        set4444(&mut b4444, 2, 1, 0xf00f);
        assert!(b4444.apply_alpha_bleed(3));
        let off = pitch + 2;
        let center = u16::from_le_bytes([b4444.pixels[off], b4444.pixels[off + 1]]);
        // R=(0+0+0)/3=0, G=(15+0+0)/3=5 -> >>1=2, B=(0+15+15)/3=10 -> >>1=5;
        // alpha nibble remains zero.
        assert_eq!(center, 0x0025);
    }

    #[test]
    fn blend_to_surface_matches_per_format_pixel_rules() {
        let mut src = TextRenderBuffer::try_allocate_buffer(2, 1, TEXT_FORMAT_A8R8G8B8).expect("unexpected unwrap");
        src.pixels.copy_from_slice(&[0, 100, 200, 128, 50, 50, 50, 0]);
        let mut dst = [10u8, 20, 30, 255, 40, 50, 60, 255];
        assert!(src.blend_to_surface(
            &mut dst,
            8,
            TEXT_FORMAT_A8R8G8B8,
            0,
            0,
            2,
            1
        ));
        assert_eq!(&dst[0..4], &[5, 60, 115, 255]);
        assert_eq!(&dst[4..8], &[40, 50, 60, 255]);

        let mut src16 = TextRenderBuffer::try_allocate_buffer(1, 1, TEXT_FORMAT_A1R5G5B5).expect("unexpected unwrap");
        src16.pixels[0..2].copy_from_slice(&0x8000u16.to_le_bytes());
        let mut dst16 = 0x7fffu16.to_le_bytes();
        assert!(src16.blend_to_surface(
            &mut dst16,
            2,
            TEXT_FORMAT_A1R5G5B5,
            0,
            0,
            1,
            1
        ));
        assert_eq!(dst16, 0x8000u16.to_le_bytes());
    }
    #[test]
    fn create_text_buffer_fills_rng_prefix_without_touching_pixels() {
        let mut rng = Rng::seeded(0x1234);
        let mut expected = Rng::seeded(0x1234);
        let expected_prefix: Vec<u8> =
            (0..256).map(|_| (expected.next_u16() >> 9) as u8).collect();
        let buffer = TextRenderBuffer::create_text_buffer_with_rng(&mut rng);
        assert_eq!(buffer.unknown_000.as_slice(), expected_prefix.as_slice());
        assert_eq!(buffer.format, TEXT_FORMAT_A4R4G4B4);
        assert_eq!((buffer.width, buffer.height), (1024, 64));
        assert_eq!(rng, expected);
        assert!(buffer.pixels.iter().all(|&b| b == 0));
    }


    #[derive(Default)]
    struct RecordingUpload {
        calls: Vec<UploadCall>,
    }

    struct UploadCall {
        destination: TextRect,
        pixels_len: usize,
        format: u32,
        pitch: i32,
        source: TextRect,
        filter: u32,
        color_key: u32,
        pixels: Vec<u8>,
    }

    impl TextTextureUpload for RecordingUpload {
        fn upload_text_surface(
            &mut self,
            destination: TextRect,
            pixels: &[u8],
            format: u32,
            pitch: i32,
            source: TextRect,
            filter: u32,
            color_key: u32,
        ) {
            self.calls.push(UploadCall {
                destination,
                pixels_len: pixels.len(),
                format,
                pitch,
                source,
                filter,
                color_key,
                pixels: pixels.to_vec(),
            });
        }
    }

    #[test]
    fn format_table_matches_product_data_and_allocation_uses_bit_count() {
        assert!(find_text_render_format(-1).is_none());
        assert_eq!(find_text_render_format(0x16).expect("fmt 16").red_mask, 0x00ff_0000);
        assert_eq!(find_text_render_format(0x15).expect("fmt 15").alpha_mask, 0xff00_0000);
        assert_eq!(find_text_render_format(0x1a).expect("fmt 1a").alpha_mask, 0xf000);
        assert_eq!(find_text_render_format(0x99).expect("sentinel").format, -1);
        for info in &TEXT_RENDER_FORMATS[..6] {
            let buffer = TextRenderBuffer::try_allocate_buffer(3, 2, info.format as u32)
                .expect("supported format");
            let expected_pitch = (3u32 * info.bit_count / 8).div_ceil(4) * 4;
            assert_eq!(buffer.pitch, expected_pitch as i32, "format {:#x}", info.format);
            assert_eq!(buffer.image_size, expected_pitch * 2);
            assert_eq!(buffer.format, info.format as u32);
        }
        assert!(TextRenderBuffer::try_allocate_buffer(1, 1, 0x99).is_none());
        assert!(TextRenderBuffer::try_allocate_buffer(1, 1, u32::MAX).is_none());
        let mut buffer = TextRenderBuffer::try_allocate_buffer(4, 2, TEXT_FORMAT_A4R4G4B4)
            .expect("allocate");
        assert!(buffer.release_buffer());
        assert!(!buffer.release_buffer());
        assert!(!buffer.allocated);
        assert_eq!(buffer.format, u32::MAX);
        assert!(buffer.pixels.is_empty());
    }

    #[test]
    fn text_helper_creates_fifteen_fonts_and_release_clears_resources() {
        let mut rng = Rng::seeded(0x1234);
        let mut helper = TextHelper::create_text_buffer(&mut rng);
        assert_eq!(helper.fonts.active_count(), 15);
        let first = helper.fonts.fonts[0].expect("font17");
        assert_eq!(first.glyph_width, 17);
        assert_eq!(first.height, 32);
        assert_eq!(first.face, TEXT_FONT_FACE_CP932);
        let last = helper.fonts.fonts[14].expect("font31");
        assert_eq!(last.glyph_width, 31);
        assert_eq!(last.height, 60);
        assert_eq!(font_index_for_glyph_width(0), 0);
        assert_eq!(font_index_for_glyph_width(17), 0);
        assert_eq!(font_index_for_glyph_width(18), 1);
        assert_eq!(font_index_for_glyph_width(22), 5);
        assert_eq!(font_index_for_glyph_width(30), 13);
        assert_eq!(font_index_for_glyph_width(31), 14);
        assert_eq!(font_index_for_glyph_width(200), 14);
        assert_eq!(helper.fonts.select_for_glyph_width(22).expect("font22").height, 42);
        assert_eq!(helper.buffer.format, TEXT_FORMAT_A4R4G4B4);
        assert!(helper.release_font_resources());
        assert_eq!(helper.fonts.active_count(), 0);
        assert!(helper.fonts.select_for_glyph_width(17).is_none());
        assert!(!helper.buffer.allocated);
        assert!(!helper.release_font_resources());
    }

    #[test]
    fn recorder_texture_upload_scales_4444_source_pixels_into_destination_rect() {
        let mut rec = Recorder::new();
        let tex = rec.add_texture(4, 2, Arc::from(vec![0u8; 4 * 2 * 4]), Some("text".into()));
        // Two 4444 pixels: alpha=F red=A green=B blue=C.
        let pixels = [0xBC, 0xFA, 0xBC, 0xFA];
        let mut upload = RecorderTextureUpload {
            recorder: &mut rec,
            texture: tex,
        };
        upload.upload_text_surface(
            TextRect::new(1, 1, 3, 2),
            &pixels,
            TEXT_FORMAT_A4R4G4B4,
            4,
            TextRect::new(0, 0, 2, 1),
            4,
            0,
        );
        let data = &rec.textures[tex.index()];
        for x in 1..3usize {
            let o = (1 * 4 + x) * 4;
            assert_eq!(&data.rgba[o..o + 4], &[170, 187, 204, 255]);
        }
        assert_eq!(&data.rgba[0..4], &[0, 0, 0, 0]);
    }

    #[test]
    fn render_text_to_texture_runs_shadow_foreground_bleed_and_upload_rect() {
        let mut rng = Rng::seeded(7);
        let mut helper = TextHelper::create_text_buffer(&mut rng);
        let rect = TextRect::new(0, 0, 100, 20);
        let mut upload = RecordingUpload::default();
        assert!(helper.render_text_to_texture(
            rect,
            2,
            17,
            0x00ff_0000,
            "A",
            &mut upload
        ));
        assert_eq!(upload.calls.len(), 1);
        let call = &upload.calls[0];
        assert_eq!(call.destination, rect);
        assert_eq!(call.pixels_len, 1024 * 64 * 2);
        assert_eq!(call.format, TEXT_FORMAT_A4R4G4B4);
        assert_eq!(call.pitch, 2048);
        assert_eq!(call.source, TextRect::new(0, 0, 222, 36));
        assert_eq!(call.filter, 4);
        assert_eq!(call.color_key, 0);
        if rasterize_coverage("A", 32.0).is_some() {
            // Post-invert glyph pixels carry nonzero alpha nibbles, while
            // far-away pixels stayed transparent.
            assert!(call.pixels.iter().skip(1).step_by(2).any(|b| b & 0xf0 != 0));
        }

        // Clamp source right edge to 1024, clamp tiny glyph width to 17, and
        // select the >=31 font bucket bottom row.
        let mut upload_clamped = RecordingUpload::default();
        assert!(helper.render_text_to_texture(
            TextRect::new(0, 0, 600, 20),
            0,
            5,
            0x00ff_ffff,
            "B",
            &mut upload_clamped
        ));
        let call = upload_clamped.calls.last().expect("clamped upload");
        assert_eq!(call.source, TextRect::new(0, 0, 1024, 36));
        let mut upload_w31 = RecordingUpload::default();
        assert!(helper.render_text_to_texture(
            rect,
            0,
            31,
            0x00ff_ffff,
            "C",
            &mut upload_w31
        ));
        let call = upload_w31.calls.last().expect("w31 upload");
        assert_eq!(call.source.bottom, 64);
        assert!(call.source.right <= 1024);
    }

    #[test]
    fn render_text_to_texture_alternate_uses_fill_path_and_same_upload_contract() {
        let mut rng = Rng::seeded(9);
        let mut helper = TextHelper::create_text_buffer(&mut rng);
        let rect = TextRect::new(1, 2, 65, 22);
        let mut upload = RecordingUpload::default();
        assert!(helper.render_text_to_texture_alternate(
            rect,
            1,
            20,
            0x0012_3456,
            "B",
            &mut upload
        ));
        let call = upload.calls.last().expect("alternate upload");
        assert_eq!(call.destination, rect);
        let expected_right = ((65i32 as u32).wrapping_sub(1) * 2 + 22) as i32;
        assert_eq!(
            call.source,
            TextRect::new(0, 0, expected_right, 20 * 2 + 2)
        );
        assert_eq!(call.format, TEXT_FORMAT_A4R4G4B4);
        assert_eq!(call.pitch, 2048);
        if rasterize_coverage("B", 40.0).is_some() {
            assert_ne!(
                helper.buffer.pixels.iter().filter(|&&b| b != 0).count(),
                0
            );
        }
    }

}
