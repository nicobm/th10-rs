//! Pure-Rust text rasterization with `ab_glyph` (no GDI, no FreeType C).

use std::sync::OnceLock;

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
    Some((w, h, rgba))
}
