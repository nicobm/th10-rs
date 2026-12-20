//! Pure-Rust Wayland CSD font selector for the Japanese window title.
//!
//! Compositors without server-side decorations draw window titles through
//! `winit`/`sctk-adwaita` (`ab_glyph`), which asks fontconfig for a single
//! font without glyph fallback. We locate a system CJK+Latin font and point
//! `FONTCONFIG_FILE` at a temporary directory containing only that font.

use std::path::{Path, PathBuf};

fn font_supports_title(path: &Path, title: &str) -> bool {
    use ab_glyph::{Font, FontRef, PxScale, ScaleFont, VariableFont};
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    for bold in [false, true] {
        let Ok(mut font) = FontRef::try_from_slice(&bytes) else {
            return false;
        };
        if bold {
            font.set_variation(b"wght", 700.0);
        }
        if font.pt_to_px_scale(11.0).is_none() {
            return false;
        }
        let scaled = font.as_scaled(PxScale::from(16.0));
        for c in title.chars() {
            if c.is_control() {
                continue;
            }
            if font.glyph_id(c).0 == 0 {
                return false;
            }
            if !c.is_whitespace() && scaled.outline_glyph(scaled.scaled_glyph(c)).is_none() {
                return false;
            }
        }
    }
    true
}

fn cjk_font_sort_key(path: &Path) -> (u8, String) {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    let tier = if lower.contains("sans") && !lower.contains("mono") {
        0
    } else if lower.contains("gothic") || lower.contains("wqy") || lower.contains("droidsansfallback") {
        1
    } else if !lower.contains("serif") && !lower.contains("mono") {
        2
    } else if lower.contains("serif") {
        3
    } else {
        4
    };
    (tier, lower)
}

fn collect_candidates(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_candidates(&path, out, depth + 1);
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "ttc" | "otf") {
            continue;
        }
        let lower = path.to_string_lossy().to_ascii_lowercase();
        if [
            "cjk", "noto", "gothic", "wqy", "droidsansfallback", "ipa", "vlgothic", "mplus",
        ]
        .iter()
        .any(|k| lower.contains(k))
        {
            out.push(path);
        }
    }
}

fn find_font(title: &str) -> Option<PathBuf> {
    let fast = [
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Medium.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "/usr/share/fonts/droid/DroidSansJapanese.ttf",
    ];
    for path in fast {
        let p = Path::new(path);
        if p.is_file() && font_supports_title(p, title) {
            return Some(p.to_path_buf());
        }
    }
    if let Ok(output) = std::process::Command::new("fc-list")
        .args([":lang=ja", "-f", "%{file}\n"])
        .output()
        && output.status.success()
    {
        let mut paths: Vec<PathBuf> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        paths.sort_by_key(|p| cjk_font_sort_key(p));
        paths.dedup();
        for p in paths {
            if font_supports_title(&p, title) {
                return Some(p);
            }
        }
    }
    let mut roots = vec![
        PathBuf::from("/usr/share/fonts"),
        PathBuf::from("/usr/local/share/fonts"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".local/share/fonts"));
    }
    let mut walked = Vec::new();
    for root in roots {
        collect_candidates(&root, &mut walked, 0);
    }
    walked.sort_by_key(|p| cjk_font_sort_key(p));
    walked.dedup();
    walked.into_iter().find(|p| font_supports_title(p, title))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn write_conf(base: &Path, font_path: &Path) -> Option<PathBuf> {
    let font_dir = base.join("fonts");
    let cache_dir = base.join("cache");
    std::fs::create_dir_all(&font_dir).ok()?;
    std::fs::create_dir_all(&cache_dir).ok()?;
    let ext = font_path.extension().and_then(|e| e.to_str()).unwrap_or("ttf");
    let link = font_dir.join(format!("title.{ext}"));
    let _ = std::fs::remove_file(&link);
    if std::os::unix::fs::symlink(font_path, &link).is_err() {
        std::fs::copy(font_path, &link).ok()?;
    }
    let conf = base.join("fonts.conf");
    let text = format!(
        "<?xml version=\"1.0\"?>\n<fontconfig><dir>{}</dir><cachedir>{}</cachedir></fontconfig>\n",
        xml_escape(&font_dir.to_string_lossy()),
        xml_escape(&cache_dir.to_string_lossy())
    );
    std::fs::write(&conf, text).ok()?;
    Some(conf)
}

/// Writes a fontconfig file pointing at one verified CJK+Latin font for
/// Wayland CSD window title bars, or returns `None` when not needed.
pub fn configure(title: &str) -> Option<PathBuf> {
    if std::env::var_os("FONTCONFIG_FILE").is_some() || title.is_ascii() {
        return None;
    }
    let font = find_font(title)?;
    let base = std::env::temp_dir().join(format!("th10-csd-font-{}", std::process::id()));
    write_conf(&base, &font)
}
