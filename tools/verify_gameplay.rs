//! End-to-end headless Wayland verifier for th10-rs using real TH10 assets.
//! It tests the single backend compiled into the binary: pure Vulkan by
//! default, or pure OpenGL/EGL when built with
//! `--no-default-features --features gl`.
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
use th10::core::game_state::GameScoreState;
use th10::core::replay_runtime::ReplayRuntime;
use th10::core::rng::Rng;
use th10::formats::score::Statistics;

const CASE_TITLE: &str = "title_boot_render";
const CASE_MENU: &str = "main_menu_navigation";
const CASE_OPTIONS: &str = "options_and_key_config_live";
const CASE_SELECTION: &str = "difficulty_and_start_game_live";
const CASE_STAGE1: &str = "stage1_playfield_and_enemies";
const CASE_PAUSE: &str = "pause_and_retry_live";
const CASE_PRACTICE_MUSIC: &str = "practice_and_music_room_live";
const CASE_GAMEOVER: &str = "death_gameover_and_result_live";
const CASE_SCORE_SAVE: &str = "score_entry_and_replay_save_live";
const CASE_REPLAY: &str = "replay_playback_live";
const CASE_BOSS: &str = "stage1_boss_dialogue_and_spellcard";
const CASE_STAGES: &str = "stages2_to6_and_extra_live";
const CASE_AUDIO: &str = "live_audio_bgm_and_sfx";
const CASE_ENDING: &str = "ending_playback_live";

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
        .env("TH10_SEED", "1")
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

fn write_low_score(sandbox: &Path) -> Result<()> {
    let mut rng = Rng::seeded(0);
    let mut stats = Statistics::new(&mut rng);
    for record in &mut stats.records {
        for group in &mut record.rank_scores {
            for slot in group {
                slot.score = 0;
                slot.active = 0;
                slot.status = 0;
                slot.player_name = [0; 9];
                slot.extra = 0;
            }
        }
    }
    let bytes = stats.save().context("serialize blank scoreth10.dat")?;
    fs::write(sandbox.join("scoreth10.dat"), bytes).context("write blank scoreth10.dat")?;
    Ok(())
}

fn write_sample_replay(sandbox: &Path) -> Result<()> {
    let score = GameScoreState::default();
    let mut runtime = ReplayRuntime::new_record("VERIFY", 0, 0, 0);
    runtime.begin_record_stage(&score, 0x1234, 1, true);
    for frame in 0..240u32 {
        let input = match frame % 120 {
            20..=80 => 1u16,
            90..=100 => 0x80,
            _ => 0,
        };
        runtime.append_record(input, 0, 0);
        runtime.append_fps_sample(60);
    }
    let bytes = runtime.save().context("serialize sample replay")?;
    fs::write(sandbox.join("replay/th10_01.rpy"), bytes).context("write sample replay")?;
    Ok(())
}

fn write_multi_stage_replay(sandbox: &Path) -> Result<()> {
    let score = GameScoreState::default();
    let mut runtime = ReplayRuntime::new_record("STAGES", 0, 0, 0);
    for stage_index in 1..=7 {
        runtime.begin_record_stage(&score, 0x1200 + stage_index as u16, stage_index, true);
        for frame in 0..180u32 {
            let input = if frame % 60 < 20 { 1u16 } else { 0 };
            runtime.append_record(input, 0, 0);
            runtime.append_fps_sample(60);
        }
    }
    let bytes = runtime.save().context("serialize multi-stage replay")?;
    fs::write(sandbox.join("replay/th10_01.rpy"), bytes)
        .context("write multi-stage replay")?;
    Ok(())
}

fn write_unlocked_score(sandbox: &Path) -> Result<()> {
    let mut rng = Rng::seeded(0);
    let mut stats = Statistics::new(&mut rng);
    for shot in 0..6 {
        stats.set_profile_byte(
            th10::formats::score::PROFILE_EXTRA_SHOT_CLEARS + shot,
            1,
        );
    }
    let bytes = stats.save().context("serialize unlocked scoreth10.dat")?;
    fs::write(sandbox.join("scoreth10.dat"), bytes)
        .context("write unlocked scoreth10.dat")?;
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

    println!("[1/14] {CASE_TITLE}: Capturing title screen...");
    let title_png = temp_png("title");
    run_case(binary, CASE_TITLE, assets_dir, &title_png, 25, 35, None)?;
    let title = load_capture(&title_png)?;
    ensure_rich(&title, "title")?;

    println!("[2/14] {CASE_MENU}: Opening main menu with scripted confirm...");
    let menu_png = temp_png("menu");
    let menu_script = "20-23:enter";
    run_case(binary, CASE_MENU, assets_dir, &menu_png, 110, 120, Some(menu_script))?;
    let menu = load_capture(&menu_png)?;
    ensure_rich(&menu, "menu")?;
    ensure_diff(&title, &menu, "title vs menu", 5.0)?;

    println!("[3/14] {CASE_OPTIONS}: Navigating options and key configuration...");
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

    println!("[4/14] {CASE_SELECTION}: Difficulty, character, shot type and gameplay start...");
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

    println!("[5/14] {CASE_STAGE1}: Stage 1 playfield, movement, shooting and enemies...");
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

    println!("[6/14] {CASE_PAUSE}: Pausing, resuming and retrying from Stage 1...");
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

    println!("[7/14] {CASE_PRACTICE_MUSIC}: Practice records and music room...");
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

    println!("[8/14] {CASE_GAMEOVER}: Dying in Stage 1, Game Over and result menu...");
    let gameover_png = temp_png("gameover");
    run_case(
        binary,
        CASE_GAMEOVER,
        assets_dir,
        &gameover_png,
        2400,
        2410,
        Some(START_GAME_SCRIPT),
    )?;
    let gameover = load_capture(&gameover_png)?;
    ensure_rich(&gameover, "game over")?;
    ensure_diff(&stage_start, &gameover, "stage 1 vs game over", 5.0)?;
    let result_png = temp_png("result_menu");
    let result_script = format!("{START_GAME_SCRIPT},3000-3003:enter");
    run_case(
        binary,
        CASE_GAMEOVER,
        assets_dir,
        &result_png,
        3150,
        3160,
        Some(&result_script),
    )?;
    let result = load_capture(&result_png)?;
    ensure_rich(&result, "result menu")?;
    ensure_diff(&gameover, &result, "game over vs result menu", 0.5)?;

    println!("[9/14] {CASE_SCORE_SAVE}: Score entry, name editing and replay save...");
    let score_entry_png = temp_png("score_entry");
    let score_sandbox = fresh_sandbox(assets_dir, "score_entry")?;
    write_low_score(&score_sandbox)?;
    let score_entry_script = format!("{START_GAME_SCRIPT},2000-2003:enter");
    let (code, log) = run_case_in_sandbox(
        binary,
        CASE_SCORE_SAVE,
        &score_sandbox,
        &score_entry_png,
        2200,
        2210,
        Some(&score_entry_script),
        &[],
    )?;
    ensure!(
        code == 0,
        "score entry run exited with {code}: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    let score_entry = load_capture(&score_entry_png)?;
    ensure_rich(&score_entry, "score entry")?;
    ensure_diff(&gameover, &score_entry, "game over vs score entry", 0.5)?;
    let _ = fs::remove_dir_all(&score_sandbox);

    let replay_list_png = temp_png("replay_save_list");
    let save_sandbox = fresh_sandbox(assets_dir, "replay_save")?;
    write_low_score(&save_sandbox)?;
    let save_script = format!(
        "{START_GAME_SCRIPT},2000-2003:enter,2300:enter,2308:enter,2316:enter,2324:enter,2332:enter,2340:enter,2348:enter,2356:enter,2380-2383:enter,2420-2423:down,2450-2453:enter,2480-2483:enter,2520:enter,2528:enter,2536:enter,2544:enter,2552:enter,2560:enter,2568:enter,2576:enter,2600-2603:enter"
    );
    let (code, log) = run_case_in_sandbox(
        binary,
        CASE_SCORE_SAVE,
        &save_sandbox,
        &replay_list_png,
        2700,
        2710,
        Some(&save_script),
        &[],
    )?;
    ensure!(
        code == 0,
        "replay save run exited with {code}: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    let saved_replay_path = save_sandbox.join("replay/th10_01.rpy");
    ensure!(
        saved_replay_path.is_file(),
        "replay save did not create {}",
        saved_replay_path.display()
    );
    let raw = fs::read(&saved_replay_path).context("read saved replay")?;
    ensure!(raw.len() > 0x100, "saved replay is unexpectedly small ({})", raw.len());
    let parsed = th10::formats::replay::Replay::parse(&raw)
        .map_err(|e| anyhow::anyhow!("saved replay failed to parse: {e}"))?;
    ensure!(
        parsed.data.name_string() == "AAAAAAAA",
        "saved replay name mismatch: {:?}",
        parsed.data.name_string()
    );
    ensure!(
        parsed.stages.len() == 1 && !parsed.stages[0].records.is_empty(),
        "saved replay missing stage records"
    );
    let replay_list = load_capture(&replay_list_png)?;
    ensure_rich(&replay_list, "replay save list")?;
    ensure_diff(&score_entry, &replay_list, "score entry vs replay save list", 5.0)?;
    let _ = fs::remove_dir_all(&save_sandbox);

    println!("[10/14] {CASE_REPLAY}: Loading the saved .rpy and live replay playback...");
    let playback_png = temp_png("replay_playback");
    let playback_sandbox = fresh_sandbox(assets_dir, "replay")?;
    write_sample_replay(&playback_sandbox)?;
    let playback_script = "20-23:enter,70-73:down,80-83:down,90-93:enter,150-153:enter,180-183:enter";
    let (code, log) = run_case_in_sandbox(
        binary,
        CASE_REPLAY,
        &playback_sandbox,
        &playback_png,
        350,
        360,
        Some(playback_script),
        &[("RUST_LOG", Some("info"))],
    )?;
    ensure!(
        code == 0,
        "replay playback run exited with {code}: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    ensure!(
        log.contains("replay selected: th10_01.rpy stage 1"),
        "playback log did not report replay selection"
    );
    ensure!(
        log.contains("frontend requested game mode 12"),
        "playback log did not report replay launch mode"
    );
    let playback = load_capture(&playback_png)?;
    ensure_rich(&playback, "replay playback")?;
    ensure_diff(&title, &playback, "title vs replay playback", 10.0)?;
    let _ = fs::remove_dir_all(&playback_sandbox);

    println!("[11/14] {CASE_BOSS}: Stage 1 boss dialogue and spell-card flow...");
    let boss_script = format!("{START_GAME_SCRIPT},260-16000:z");
    let dialogue_png = temp_png("boss_dialogue");
    let (code, log) = run_case_with_env(
        binary,
        CASE_BOSS,
        assets_dir,
        &dialogue_png,
        8000,
        8010,
        Some(&boss_script),
        &[("TH10_INVULN", Some("1"))],
    )?;
    ensure!(
        code == 0,
        "boss dialogue run exited with {code}: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    let dialogue = load_capture(&dialogue_png)?;
    ensure_rich(&dialogue, "boss dialogue")?;
    ensure_diff(&stage_start, &dialogue, "stage 1 start vs boss dialogue", 5.0)?;
    let spell_png = temp_png("boss_spellcard");
    let (code, log) = run_case_with_env(
        binary,
        CASE_BOSS,
        assets_dir,
        &spell_png,
        12000,
        12010,
        Some(&boss_script),
        &[("TH10_INVULN", Some("1"))],
    )?;
    ensure!(
        code == 0,
        "boss spell-card run exited with {code}: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    let spell = load_capture(&spell_png)?;
    ensure_rich(&spell, "boss spell card")?;
    ensure_diff(&dialogue, &spell, "boss dialogue vs spell card", 5.0)?;

    println!("[12/14] {CASE_STAGES}: Stages 2-6 replay playback and Extra Start flow...");
    let stages_sandbox = fresh_sandbox(assets_dir, "stages_replay")?;
    write_multi_stage_replay(&stages_sandbox)?;
    let mut stage_captures = Vec::new();
    for stage in 2..=6u32 {
        let downs = stage - 1;
        let mut script = String::from(
            "20-23:enter,70-73:down,80-83:down,90-93:enter,150-153:enter",
        );
        for i in 0..downs {
            script.push_str(&format!(",{}-{}:down", 180 + i * 20, 183 + i * 20));
        }
        script.push_str(",300-303:enter");
        let png = temp_png(&format!("stage{stage}_replay"));
        let (code, log) = run_case_in_sandbox(
            binary,
            CASE_STAGES,
            &stages_sandbox,
            &png,
            450,
            460,
            Some(&script),
            &[("RUST_LOG", Some("info"))],
        )?;
        ensure!(
            code == 0,
            "stage {stage} replay run exited with {code}: {}",
            log.chars().rev().take(800).collect::<String>()
        );
        ensure!(
            log.contains(&format!("replay selected: th10_01.rpy stage {stage}")),
            "stage {stage} replay selection missing from log"
        );
        ensure!(
            log.contains(&format!("started stage {stage}: stage{stage:02}.std")),
            "stage {stage} start missing from log"
        );
        let capture = load_capture(&png)?;
        ensure_rich(&capture, &format!("stage {stage} replay"))?;
        let previous = stage_captures.last().unwrap_or(&stage_start);
        ensure_diff(
            previous,
            &capture,
            &format!("previous stage vs stage {stage}"),
            5.0,
        )?;
        stage_captures.push(capture);
    }
    let stage6_capture = stage_captures.last().context("stage 6 capture")?;
    let extra_sandbox = fresh_sandbox(assets_dir, "extra_flow")?;
    write_unlocked_score(&extra_sandbox)?;
    let extra_png = temp_png("extra_flow");
    let extra_script =
        "20-23:enter,70-73:down,80-83:enter,120-123:enter,160-163:enter,200-203:enter";
    let (code, log) = run_case_in_sandbox(
        binary,
        CASE_STAGES,
        &extra_sandbox,
        &extra_png,
        360,
        370,
        Some(extra_script),
        &[("RUST_LOG", Some("info"))],
    )?;
    ensure!(
        code == 0,
        "Extra flow run exited with {code}: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    ensure!(
        log.contains("frontend requested game mode 7"),
        "Extra flow did not request stage mode 7"
    );
    ensure!(
        log.contains("started stage 7: stage07.std"),
        "Extra flow did not start stage 7"
    );
    let extra = load_capture(&extra_png)?;
    ensure_rich(&extra, "Extra stage 7")?;
    ensure_diff(stage6_capture, &extra, "stage 6 vs Extra stage 7", 5.0)?;
    let _ = fs::remove_dir_all(&stages_sandbox);
    let _ = fs::remove_dir_all(&extra_sandbox);

    println!("[13/14] {CASE_AUDIO}: Live PulseAudio stream with BGM and SE...");
    let audio_png = temp_png("audio_menu");
    let (code, log) = run_case_with_env(
        binary,
        CASE_AUDIO,
        assets_dir,
        &audio_png,
        110,
        120,
        Some("20-23:enter"),
        &[
            ("TH10_NO_AUDIO", None),
            ("TH10_SE_LOG", Some("1")),
            ("RUST_LOG", Some("info")),
        ],
    )?;
    ensure!(
        code == 0,
        "audio run exited with {code}: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    ensure!(
        log.contains("audio: oxisound-pulse 44100 Hz × 2"),
        "live oxisound-pulse stream did not open"
    );
    ensure!(
        log.contains("audio: BGM th10_02.wav samples="),
        "title BGM sample data was not loaded into the live mixer"
    );
    ensure!(
        log.contains("audio: SE 32 "),
        "menu confirm SE 32 was not triggered on the live mixer"
    );
    ensure!(
        !log.contains("audio disabled"),
        "audio fell back to disabled: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    ensure!(
        !log.contains("pulseaudio::client::reactor") && !log.contains("Reactor error"),
        "audio shutdown logged a PulseAudio reactor error: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    let audio_capture = load_capture(&audio_png)?;
    ensure_rich(&audio_capture, "audio-enabled menu")?;
    ensure_diff(&title, &audio_capture, "title vs audio-enabled menu", 5.0)?;

    println!("[14/14] {CASE_ENDING}: Live ending script and animation playback...");
    let ending_start_png = temp_png("ending_start");
    let (code, log) = run_case_with_env(
        binary,
        CASE_ENDING,
        assets_dir,
        &ending_start_png,
        60,
        70,
        None,
        &[("TH10_VERIFY_ENDING", Some("1"))],
    )?;
    ensure!(
        code == 0,
        "ending start run exited with {code}: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    let ending_start = load_capture(&ending_start_png)?;
    ensure_rich(&ending_start, "ending start")?;
    ensure_diff(&title, &ending_start, "title vs ending start", 5.0)?;
    let ending_later_png = temp_png("ending_later");
    let (code, log) = run_case_with_env(
        binary,
        CASE_ENDING,
        assets_dir,
        &ending_later_png,
        500,
        510,
        None,
        &[("TH10_VERIFY_ENDING", Some("1"))],
    )?;
    ensure!(
        code == 0,
        "ending later run exited with {code}: {}",
        log.chars().rev().take(800).collect::<String>()
    );
    let ending_later = load_capture(&ending_later_png)?;
    ensure_rich(&ending_later, "ending animation")?;
    ensure_diff(&ending_start, &ending_later, "ending start vs later animation", 5.0)?;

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
