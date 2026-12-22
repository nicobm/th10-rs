//! Pure-Rust text rasterization with `ab_glyph` (no GDI, no FreeType C).
//!
//! The CPU buffer stages of TH10's `TextRenderer.cpp` / `TextBufferInvertAlpha.cpp`
//! / `TextSurfaceComposite.cpp` are kept in safe Rust as [`TextRenderBuffer`];
//! glyph outlines still come from `ab_glyph` instead of GDI's MS Gothic bitmap
//! faces, and rasterized overlays are emitted through `DrawCmd::Text`.

use std::sync::OnceLock;

use crate::core::rng::Rng;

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

pub const TEXT_FORMAT_A8R8G8B8: u32 = 0x15;
pub const TEXT_FORMAT_A1R5G5B5: u32 = 0x19;
pub const TEXT_FORMAT_A4R4G4B4: u32 = 0x1a;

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

    /// `TextRenderBufferView::TryAllocateBuffer` (0x436AF0).
    pub fn try_allocate_buffer(
        requested_width: u32,
        requested_height: u32,
        requested_format: u32,
    ) -> Option<Self> {
        let bit_count = match requested_format {
            TEXT_FORMAT_A8R8G8B8 => 32u32,
            TEXT_FORMAT_A1R5G5B5 | TEXT_FORMAT_A4R4G4B4 => 16u32,
            _ => return None,
        };
        let row_pitch = (requested_width.wrapping_mul(bit_count) / 8).div_ceil(4) * 4;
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

/// Rasterizes one line of text into white RGBA8 with coverage in the alpha
/// channel. `cell` is the glyph cell height in pixels (e.g. 16.0 * scale).
pub fn rasterize(text: &str, cell: f32) -> Option<(u32, u32, Vec<u8>)> {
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
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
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
        outline.draw(|gx, gy, coverage| {
            let px = bounds.min.x as i32 + gx as i32;
            let py = bounds.min.y as i32 + gy as i32;
            if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                let a = (coverage.clamp(0.0, 1.0) * 255.0) as u8;
                let off = (py as usize * w as usize + px as usize) * 4;
                rgba[off] = 255;
                rgba[off + 1] = 255;
                rgba[off + 2] = 255;
                rgba[off + 3] = a;
            }
        });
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

}
