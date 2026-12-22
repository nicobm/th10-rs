//! End-to-end headless Wayland/Vulkan verifier for th10-rs using real TH10
//! assets.
//!
//! Usage:
//!     cargo run --example verify_gameplay -- /path/to/th10_assets
//!
//! Automated verification harness only: every case sets `TH10_HEADLESS=1`
//! (hidden Wayland toplevel, no fullscreen), `TH10_FAST_FRAMES=1` (60 Hz logic
//! without wall-clock waiting; swapchain presentation is skipped and only the
//! capture frame renders to an offscreen texture) and `TH10_SCRIPT_KEYS` for
//! scripted inputs. Normal human play/debugging must launch without these
//! variables so the visible fullscreen Wayland window remains intact.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, ensure};

const CASE_TITLE: &str = "title_boot_render";
const CASE_MENU: &str = "main_menu_navigation";
const CASE_OPTIONS: &str = "options_and_key_config_live";
const CASE_SELECTION: &str = "difficulty_and_start_game_live";
const CASE_STAGE1: &str = "stage1_playfield_and_enemies";
const CASE_PAUSE: &str = "pause_and_retry_live";
const CASE_PRACTICE_MUSIC: &str = "practice_and_music_room_live";

const START_GAME_SCRIPT: &str =
    "20-23:enter,70-73:enter,110-113:enter,150-153:enter,190-193:enter";

struct ImageStats {
    non_black_pct: f64,
    mean_luma: f64,
    colors_sampled: usize,
}

struct Capture {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
    stats: ImageStats,
}

fn resolve_binary() -> Result<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = env::current_exe()
        && let Some(profile_dir) = exe.parent().and_then(Path::parent)
    {
        candidates.push(profile_dir.join("th10"));
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(manifest.join("target/debug/th10"));
    candidates.push(manifest.join("target/release/th10"));
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }
    anyhow::bail!(
        "th10 binary not found (run `cargo build` or `cargo build --release` first; checked {:?})",
        candidates
    )
}

fn fresh_sandbox(assets_dir: &Path, tag: &str) -> Result<PathBuf> {
    let safe_tag: String = tag
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let sandbox = env::temp_dir().join(format!("th10_verify_{}_{}", std::process::id(), safe_tag));
    let _ = fs::remove_dir_all(&sandbox);
    fs::create_dir_all(sandbox.join("replay"))
        .with_context(|| format!("create sandbox {}", sandbox.display()))?;
    for entry in fs::read_dir(assets_dir)
        .with_context(|| format!("read assets dir {}", assets_dir.display()))?
    {
        let entry = entry.context("read asset entry")?;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if matches!(
            name_text.as_ref(),
            "th10.cfg" | "scoreth10.dat" | "th10.log" | "tmp.log" | "replay" | "snapshot"
        ) {
            continue;
        }
        if !entry.file_type().context("asset file type")?.is_file() {
            continue;
        }
        let src = entry.path();
        let dst = sandbox.join(&name);
        if fs::hard_link(&src, &dst).is_err() && symlink(&src, &dst).is_err() {
            fs::copy(&src, &dst)
                .with_context(|| format!("copy asset {} to sandbox", src.display()))?;
        }
    }
    Ok(sandbox)
}

#[allow(clippy::too_many_arguments)]
fn run_case_in_sandbox(
    binary: &Path,
    name: &str,
    sandbox: &Path,
    dump_path: &Path,
    dump_at: u32,
    exit_after: u32,
    script_keys: Option<&str>,
    extra_env: &[(&str, Option<&str>)],
) -> Result<(i32, String)> {
    if dump_path.exists() {
        let _ = fs::remove_file(dump_path);
    }
    let mut cmd = Command::new(binary);
    cmd.arg("--assets")
        .arg(sandbox)
        .current_dir(sandbox)
        .env("TH10_HEADLESS", "1")
        .env("TH10_FAST_FRAMES", "1")
        .env("TH10_FAST_BOOT", "1")
        .env("TH10_NO_AUDIO", "1")
        .env("TH10_NO_GAMEPAD", "1")
        .env("TH10_DUMP_FRAME", dump_path)
        .env("TH10_DUMP_AT_FRAME", dump_at.to_string())
        .env("TH10_EXIT_AFTER_FRAMES", exit_after.to_string());
    if env::var_os("WAYLAND_DISPLAY").is_none() {
        cmd.env("WAYLAND_DISPLAY", "wayland-0");
    }
    if env::var_os("XDG_RUNTIME_DIR").is_none() {
        cmd.env("XDG_RUNTIME_DIR", "/run/user/1000");
    }
    for key in [
        "TH10_SCRIPT_KEYS",
        "TH10_INPUT",
        "TH10_SHOT",
        "TH10_SHOT_SIZE",
        "TH10_TURBO",
        "TH10_SEED",
    ] {
        cmd.env_remove(key);
    }
    if let Some(keys) = script_keys
        && !keys.is_empty()
    {
        cmd.env("TH10_SCRIPT_KEYS", keys);
    }
    for &(key, value) in extra_env {
        match value {
            Some(value) => {
                cmd.env(key, value);
            }
            None => {
                cmd.env_remove(key);
            }
        }
    }
    let output = cmd
        .output()
        .with_context(|| format!("run {} for case {name}", binary.display()))?;
    let code = output.status.code().unwrap_or(-1);
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!(
        "[{name}] exit={code} dump={} script={}",
        dump_path.display(),
        script_keys.unwrap_or("")
    );
    if code != 0 {
        let tail_start = combined.len().saturating_sub(1600);
        eprintln!("{}", &combined[tail_start..]);
    }
    Ok((code, combined))
}

#[allow(clippy::too_many_arguments)]
fn run_case_with_env(
    binary: &Path,
    name: &str,
    assets_dir: &Path,
    dump_path: &Path,
    dump_at: u32,
    exit_after: u32,
    script_keys: Option<&str>,
    extra_env: &[(&str, Option<&str>)],
) -> Result<(i32, String)> {
    let sandbox = fresh_sandbox(assets_dir, name)?;
    let result = run_case_in_sandbox(
        binary,
        name,
        &sandbox,
        dump_path,
        dump_at,
        exit_after,
        script_keys,
        extra_env,
    );
    let _ = fs::remove_dir_all(&sandbox);
    result
}

#[allow(clippy::too_many_arguments)]
fn run_case(
    binary: &Path,
    name: &str,
    assets_dir: &Path,
    dump_path: &Path,
    dump_at: u32,
    exit_after: u32,
    script_keys: Option<&str>,
) -> Result<()> {
    let (code, combined) = run_case_with_env(
        binary,
        name,
        assets_dir,
        dump_path,
        dump_at,
        exit_after,
        script_keys,
        &[],
    )?;
    ensure!(
        code == 0,
        "case {name} exited with {code}: {}",
        combined.chars().rev().take(800).collect::<String>()
    );
    Ok(())
}

fn image_stats(rgb: &[u8]) -> ImageStats {
    let pixels = rgb.as_chunks::<3>().0;
    let n_pixels = pixels.len().max(1);
    let mut non_black = 0usize;
    let mut luma_sum = 0u64;
    let mut colors = HashSet::new();
    for (index, px) in pixels.iter().enumerate() {
        let (r, g, b) = (px[0], px[1], px[2]);
        if r > 8 || g > 8 || b > 8 {
            non_black += 1;
        }
        luma_sum += (u64::from(r) * 299 + u64::from(g) * 587 + u64::from(b) * 114) / 1000;
        if index % 7 == 0 && colors.len() < 4096 {
            colors.insert(((u32::from(r) >> 3) << 10) | ((u32::from(g) >> 3) << 5) | (u32::from(b) >> 3));
        }
    }
    ImageStats {
        non_black_pct: 100.0 * non_black as f64 / n_pixels as f64,
        mean_luma: luma_sum as f64 / (n_pixels as f64 * 255.0),
        colors_sampled: colors.len(),
    }
}

fn load_capture(path: &Path) -> Result<Capture> {
    ensure!(path.is_file(), "missing capture {}", path.display());
    let image = image::open(path).with_context(|| format!("decode PNG {}", path.display()))?;
    let rgb_image = image.to_rgb8();
    let (width, height) = rgb_image.dimensions();
    let rgb = rgb_image.into_raw();
    let stats = image_stats(&rgb);
    Ok(Capture {
        width,
        height,
        rgb,
        stats,
    })
}

fn ensure_rich(capture: &Capture, label: &str) -> Result<()> {
    println!(
        "  {label}: {}x{}, non-black {:.1}%, mean luma {:.3}, {} sampled colors",
        capture.width,
        capture.height,
        capture.stats.non_black_pct,
        capture.stats.mean_luma,
        capture.stats.colors_sampled
    );
    ensure!(
        capture.width > 0 && capture.height > 0,
        "{label}: capture has zero dimensions"
    );
    ensure!(
        capture.stats.non_black_pct > 20.0,
        "{label}: frame looks blank (non-black {:.1}%)",
        capture.stats.non_black_pct
    );
    ensure!(
        capture.stats.mean_luma > 0.04,
        "{label}: frame is too dark (mean luma {:.3})",
        capture.stats.mean_luma
    );
    ensure!(
        capture.stats.colors_sampled > 40,
        "{label}: frame has too few sampled colors ({})",
        capture.stats.colors_sampled
    );
    Ok(())
}

fn diff_pct(a: &Capture, b: &Capture) -> f64 {
    if a.width != b.width || a.height != b.height || a.rgb.len() != b.rgb.len() {
        return 100.0;
    }
    let pixels_a = a.rgb.as_chunks::<3>().0;
    let pixels_b = b.rgb.as_chunks::<3>().0;
    let mut changed = 0usize;
    for (pa, pb) in pixels_a.iter().zip(pixels_b) {
        let delta = pa[0].abs_diff(pb[0]) as u16
            + pa[1].abs_diff(pb[1]) as u16
            + pa[2].abs_diff(pb[2]) as u16;
        if delta > 15 {
            changed += 1;
        }
    }
    100.0 * changed as f64 / pixels_a.len().max(1) as f64
}

fn ensure_diff(a: &Capture, b: &Capture, label: &str, min_pct: f64) -> Result<()> {
    let diff = diff_pct(a, b);
    println!("  {label}: {:.2}% pixels differ (required >= {:.1}%)", diff, min_pct);
    ensure!(
        diff >= min_pct,
        "{label}: images are too similar ({:.2}% < {:.1}%)",
        diff,
        min_pct
    );
    Ok(())
}

fn temp_png(name: &str) -> PathBuf {
    env::temp_dir().join(format!("th10_verify_{name}.png"))
}

fn run(assets_dir: &Path, binary: &Path) -> Result<()> {
    ensure!(
        assets_dir.join("th10.dat").is_file() && assets_dir.join("thbgm.dat").is_file(),
        "assets dir {} must contain th10.dat and thbgm.dat",
        assets_dir.display()
    );

    println!("[1/7] {CASE_TITLE}: Capturing title screen...");
    let title_png = temp_png("title");
    run_case(binary, CASE_TITLE, assets_dir, &title_png, 25, 35, None)?;
    let title = load_capture(&title_png)?;
    ensure_rich(&title, "title")?;

    println!("[2/7] {CASE_MENU}: Opening main menu with scripted confirm...");
    let menu_png = temp_png("menu");
    let menu_script = "20-23:enter";
    run_case(binary, CASE_MENU, assets_dir, &menu_png, 110, 120, Some(menu_script))?;
    let menu = load_capture(&menu_png)?;
    ensure_rich(&menu, "menu")?;
    ensure_diff(&title, &menu, "title vs menu", 5.0)?;

    println!("[3/7] {CASE_OPTIONS}: Navigating options and key configuration...");
    let options_png = temp_png("options");
    let keyconfig_png = temp_png("keyconfig");
    let options_script = "20-23:enter,70-73:up,80-83:up,90-93:enter";
    run_case(binary, CASE_OPTIONS, assets_dir, &options_png, 135, 145, Some(options_script))?;
    let options = load_capture(&options_png)?;
    ensure_rich(&options, "options")?;
    ensure_diff(&menu, &options, "menu vs options", 1.0)?;
    let keyconfig_script = "20-23:enter,70-73:up,80-83:up,90-93:enter,125-128:down,135-138:down,145-148:down,155-158:enter";
    run_case(binary, CASE_OPTIONS, assets_dir, &keyconfig_png, 190, 200, Some(keyconfig_script))?;
    let keyconfig = load_capture(&keyconfig_png)?;
    ensure_rich(&keyconfig, "key config")?;
    ensure_diff(&options, &keyconfig, "options vs key config", 0.5)?;

    println!("[4/7] {CASE_SELECTION}: Difficulty, character, shot type and gameplay start...");
    let difficulty_png = temp_png("difficulty");
    let difficulty_script = "20-23:enter,70-73:enter";
    run_case(binary, CASE_SELECTION, assets_dir, &difficulty_png, 110, 120, Some(difficulty_script))?;
    let difficulty = load_capture(&difficulty_png)?;
    ensure_rich(&difficulty, "difficulty select")?;
    ensure_diff(&menu, &difficulty, "menu vs difficulty", 5.0)?;
    let character_png = temp_png("character");
    let character_script = "20-23:enter,70-73:enter,110-113:enter";
    run_case(binary, CASE_SELECTION, assets_dir, &character_png, 150, 160, Some(character_script))?;
    let character = load_capture(&character_png)?;
    ensure_rich(&character, "character select")?;
    ensure_diff(&difficulty, &character, "difficulty vs character", 5.0)?;
    let shot_png = temp_png("shottype");
    let shot_script = "20-23:enter,70-73:enter,110-113:enter,150-153:enter";
    run_case(binary, CASE_SELECTION, assets_dir, &shot_png, 190, 200, Some(shot_script))?;
    let shot = load_capture(&shot_png)?;
    ensure_rich(&shot, "shot selection")?;
    ensure_diff(&character, &shot, "character vs shot", 2.0)?;

    println!("[5/7] {CASE_STAGE1}: Stage 1 playfield, movement, shooting and enemies...");
    let stage_start_png = temp_png("stage1_start");
    let stage_start_script = START_GAME_SCRIPT;
    run_case(binary, CASE_STAGE1, assets_dir, &stage_start_png, 320, 335, Some(stage_start_script))?;
    let stage_start = load_capture(&stage_start_png)?;
    ensure_rich(&stage_start, "stage 1 start")?;
    ensure_diff(&shot, &stage_start, "shot select vs stage 1", 10.0)?;
    let stage_action_png = temp_png("stage1_action");
    let stage_action_script = "20-23:enter,70-73:enter,110-113:enter,150-153:enter,190-193:enter,260-420:z,300-340:right,360-400:left,430-470:up";
    run_case(binary, CASE_STAGE1, assets_dir, &stage_action_png, 520, 540, Some(stage_action_script))?;
    let stage_action = load_capture(&stage_action_png)?;
    ensure_rich(&stage_action, "stage 1 action")?;
    ensure_diff(&stage_start, &stage_action, "stage 1 start vs action", 3.0)?;

    println!("[6/7] {CASE_PAUSE}: Pausing, resuming and retrying from Stage 1...");
    let pause_png = temp_png("pause");
    let pause_script = "20-23:enter,70-73:enter,110-113:enter,150-153:enter,190-193:enter,280-283:esc";
    run_case(binary, CASE_PAUSE, assets_dir, &pause_png, 320, 335, Some(pause_script))?;
    let pause = load_capture(&pause_png)?;
    ensure_rich(&pause, "pause menu")?;
    ensure_diff(&stage_start, &pause, "stage 1 vs pause menu", 5.0)?;
    let resume_png = temp_png("resume");
    let resume_script = "20-23:enter,70-73:enter,110-113:enter,150-153:enter,190-193:enter,280-283:esc,330-333:enter";
    run_case(binary, CASE_PAUSE, assets_dir, &resume_png, 390, 405, Some(resume_script))?;
    let resume = load_capture(&resume_png)?;
    ensure_rich(&resume, "resumed stage 1")?;
    ensure_diff(&pause, &resume, "pause menu vs resumed", 5.0)?;
    let retry_png = temp_png("retry");
    let retry_script = "20-23:enter,70-73:enter,110-113:enter,150-153:enter,190-193:enter,280-283:esc,300-303:down,310-313:down,320-323:enter,360-363:up,370-373:enter";
    run_case(binary, CASE_PAUSE, assets_dir, &retry_png, 480, 500, Some(retry_script))?;
    let retry = load_capture(&retry_png)?;
    ensure_rich(&retry, "retried stage 1")?;
    ensure_diff(&pause, &retry, "pause menu vs retried stage 1", 5.0)?;
    ensure_diff(&stage_start, &retry, "stage 1 vs retried stage 1", 2.0)?;

    println!("[7/7] {CASE_PRACTICE_MUSIC}: Practice records and music room...");
    let practice_png = temp_png("practice");
    let practice_script = "20-23:enter,70-73:down,80-83:down,90-93:down,100-103:enter";
    run_case(binary, CASE_PRACTICE_MUSIC, assets_dir, &practice_png, 160, 175, Some(practice_script))?;
    let practice = load_capture(&practice_png)?;
    ensure_rich(&practice, "practice records")?;
    let music_png = temp_png("musicroom");
    let music_script = "20-23:enter,70-73:up,80-83:up,90-93:up,100-103:enter";
    run_case(binary, CASE_PRACTICE_MUSIC, assets_dir, &music_png, 170, 185, Some(music_script))?;
    let music = load_capture(&music_png)?;
    ensure_rich(&music, "music room")?;
    ensure_diff(&practice, &music, "practice vs music room", 5.0)?;

    println!("All headless live-asset verifications passed.");
    Ok(())
}

fn main() -> ExitCode {
    let assets_dir = env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .or_else(|| env::var_os("TH10_ASSETS_DIR").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/tmp/opencode/th10-assets"));
    match resolve_binary().and_then(|binary| {
        println!("Binary: {}", binary.display());
        println!("Assets: {}", assets_dir.display());
        run(&assets_dir, &binary)
    }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("verify_gameplay failed: {error:#}");
            ExitCode::FAILURE
        }
    }
}
