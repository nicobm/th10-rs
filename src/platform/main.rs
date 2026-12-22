//! Pure-Rust model of TH10's Win32/D3D main-loop runtime (`Main.cpp`,
//! `SupervisorModes.cpp`, `MainLifecycle.cpp`, `MainViewport.cpp`,
//! `MainConfiguration.cpp`, `GameManagerLifecycle.cpp`).
//!
//! The Wayland/wgpu app in [`crate::app`] is the production platform layer.
//! This module preserves the observable platform algorithms and state
//! transitions in safe Rust so they can be unit-tested without Windows, a
//! window system, or a GPU: window procedure messages, timestamps/render
//! scheduling, D3D fallback selection/render-state defaults, screenshots,
//! config loading, single-instance checks, checksum/shortcut helpers,
//! system-parameter save/restore, supervisor lifecycle and chain registration.

use std::fs;
use std::path::{Path, PathBuf};

use crate::app::encode_bmp_24_rgba;
use crate::core::ascii::AsciiManager;
use crate::core::chain::{Chain, ChainId, FLAG_ENABLED};
use crate::core::fmath::tan_f;
use crate::core::supervisor::{Supervisor, MODE_QUIT};
use crate::core::timing::FpsCounter;
use crate::core::types::{Float3, Matrix};
use crate::core::worker::{ScriptViewerWorker, WorkerEntry};
use crate::formats::cfg::Config;
use crate::out::drawlist::{Rect, SCREEN_H, SCREEN_W};

pub const MAIN_RENDER_KEEP_RUNNING: i32 = 0;
pub const MAIN_RENDER_EXIT: i32 = 1;
pub const MAIN_RENDER_RESTART: i32 = 2;
pub const MAIN_RENDER_ERROR: i32 = -1;

pub const MAIN_FLAG_HARDWARE_VERTEX_PROCESSING: u32 = 0x001;
pub const MAIN_FLAG_LOCKABLE_BACKBUFFER: u32 = 0x002;
pub const MAIN_FLAG_32BIT_TEXTURES: u32 = 0x004;
pub const MAIN_FLAG_DEVICE_NEEDS_RESET: u32 = 0x010;
pub const MAIN_FLAG_NO_STARTUP_TITLE: u32 = 0x040;
pub const MAIN_FLAG_CLOSE_REQUESTED: u32 = 0x080;
pub const MAIN_FLAG_RESTART_NEXT_FRAME: u32 = 0x1000;

pub const MAIN_D3D_FORMAT_X8R8G8B8: u32 = 0x16;
pub const MAIN_D3D_FORMAT_R5G6B5: u32 = 0x17;
pub const MAIN_D3D_FORMAT_D16: u32 = 0x50;
pub const MAIN_D3D_PRESENT_INTERVAL_IMMEDIATE: u32 = 0x8000_0000;
pub const MAIN_D3D_PRESENT_INTERVAL_ONE: u32 = 0x0000_0001;
pub const MAIN_D3D_PRESENT_LOCKABLE_BACKBUFFER: u32 = 0x0000_0001;
pub const MAIN_D3D_SWAP_DISCARD: u32 = 1;
pub const MAIN_D3D_SWAP_COPY: u32 = 3;
pub const MAIN_D3D_DEVICE_LOST: i32 = 0x8876_0869u32 as i32;

pub const MM_MOM_DONE: u32 = 0x03C9;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_SETCURSOR: u32 = 0x0020;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_ERASEBKGND: u32 = 0x0014;
pub const WM_ACTIVATEAPP: u32 = 0x001C;
pub const WM_COMMAND: u32 = 0x0111;
pub const WM_INITDIALOG: u32 = 0x0110;
pub const IDYES: u32 = 6;
pub const IDNO: u32 = 7;

pub const SNAPSHOT_WIDTH: u32 = 640;
pub const SNAPSHOT_HEIGHT: u32 = 480;
pub const SNAPSHOT_PIXEL_BYTES: usize = 640 * 480 * 3;
pub const SCREEN_WIDTH: i32 = 640;
pub const SCREEN_HEIGHT: i32 = 480;
pub const SCREEN_HEIGHT_F: f32 = 480.0;

// ---------------------------------------------------------------------------
// FPS owner and draw callback (`Main.cpp` 0x413350..0x413699)
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct FpsCounterOwner {
    pub flags: u32,
    pub counter: FpsCounter,
    pub draw_task: Option<ChainId>,
    pub display_mode: i32,
}

/// `CreateFpsCounter` (0x413350): set owner flags 2, allocate a chain element
/// with flags 3 for the draw callback and register it at draw priority 47.
pub fn create_fps_counter(chain: &mut Chain, display_mode: i32) -> FpsCounterOwner {
    let mut task = chain.alloc(0);
    task.flags |= 3;
    chain.add_to_draw(task.clone(), 47);
    FpsCounterOwner {
        flags: 2,
        counter: FpsCounter::new(),
        draw_task: Some(task.id),
        display_mode,
    }
}

/// `DeleteFpsCounter` (0x413450): unregister the draw element under critical
/// section 0, clear the published timing source and delete the counter.
pub fn delete_fps_counter(
    chain: &mut Chain,
    owner: &mut Option<FpsCounterOwner>,
    lock_counts: &mut [i32; 7],
) {
    let Some(existing) = owner.take() else {
        return;
    };
    if let Some(id) = existing.draw_task {
        lock_counts[0] += 1;
        chain.unregister(id);
        lock_counts[0] -= 1;
    }
}

/// `FpsCounterView::DrawFpsCounter` / `FpsCounterDrawCallback`
/// (0x4135D0 / 0x413690): sample/advance FPS, draw `"%2.1ffps"` at
/// (590, 470) unless display mode 14 hides it or the ASCII manager is NULL,
/// and add `frameskip + 1` to the frame counter.
pub fn fps_counter_draw_callback(
    owner: &mut FpsCounterOwner,
    now: f64,
    frameskip: u32,
    sample_gate_blocked: bool,
    ascii: Option<&mut AsciiManager>,
) -> i32 {
    owner
        .counter
        .draw_frame(now, frameskip, sample_gate_blocked);
    if owner.display_mode != 14
        && let Some(ascii) = ascii
    {
        let fps = owner.counter.current_fps;
        ascii.color = owner.counter.display_color(fps);
        ascii.add_small_string(Float3::new(590.0, 470.0, 0.0), format!("{fps:2.1}fps"));
        ascii.color = 0xffff_ffff;
    }
    1
}

// ---------------------------------------------------------------------------
// Screenshot capture (`Main.cpp` 0x420540 / 0x420670)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenshotOutcome {
    Pending,
    Unsupported16Bit,
    UnexpectedFormat,
    AllocationError,
}

impl ScreenshotOutcome {
    /// Target return value of `MainTakeScreenshot`: only the unknown-format
    /// arm returns 1; valid and known-unsupported formats return 0.
    pub fn return_code(&self) -> i32 {
        match self {
            Self::Pending
            | Self::Unsupported16Bit
            | Self::AllocationError => 0,
            Self::UnexpectedFormat => 1,
        }
    }
}

/// Pending state copied from the target's `MainScreenshotContextView`.
#[derive(Clone, Debug, Default)]
pub struct ScreenshotPending {
    pub filename: Option<PathBuf>,
    pub file_header: Vec<u8>,
    pub bitmap_info: Vec<u8>,
    pub pixels: Vec<u8>,
    pub pending: bool,
}

fn bmp_file_header(bf_size: u32) -> Vec<u8> {
    let mut header = vec![0u8; 14];
    header[0..2].copy_from_slice(b"BM");
    header[2..6].copy_from_slice(&bf_size.to_le_bytes());
    header[10..14].copy_from_slice(&54u32.to_le_bytes());
    header
}

/// `MainTakeScreenshot` (0x420670): inspect the back-buffer format, convert
/// X8R8G8B8 frames into a 24-bit BMP staged as header/info/pixels for the
/// asynchronous snapshot worker, or report the target's 16-bit/unknown format.
pub fn main_take_screenshot(
    pending: &mut ScreenshotPending,
    frame_rgba: &[u8],
    format: u32,
    path: &Path,
) -> ScreenshotOutcome {
    pending.pending = false;
    pending.filename = Some(path.to_path_buf());
    pending.file_header = bmp_file_header(54);
    pending.bitmap_info.clear();
    pending.pixels.clear();
    match format {
        MAIN_D3D_FORMAT_X8R8G8B8 => {
            let required = (SNAPSHOT_WIDTH as usize) * (SNAPSHOT_HEIGHT as usize) * 4;
            if frame_rgba.len() < required {
                return ScreenshotOutcome::AllocationError;
            }
            let mut bmp = encode_bmp_24_rgba(SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT, frame_rgba);
            if bmp.len() < 14 + 40 + SNAPSHOT_PIXEL_BYTES {
                return ScreenshotOutcome::AllocationError;
            }
            pending.pixels = bmp.split_off(54);
            pending.bitmap_info = bmp.split_off(14);
            pending.file_header = bmp;
            pending.pending = true;
            ScreenshotOutcome::Pending
        }
        MAIN_D3D_FORMAT_R5G6B5 => ScreenshotOutcome::Unsupported16Bit,
        _ => ScreenshotOutcome::UnexpectedFormat,
    }
}

/// `MainScreenshotWorker` (0x420540): write the staged BMP bytes, retire both
/// heap buffers and clear the screenshot thread handle.
pub fn main_screenshot_worker(pending: &mut ScreenshotPending) -> bool {
    let Some(path) = pending.filename.clone() else {
        pending.pending = false;
        return false;
    };
    let mut bytes =
        Vec::with_capacity(pending.file_header.len() + 40 + SNAPSHOT_PIXEL_BYTES);
    bytes.extend_from_slice(&pending.file_header);
    bytes.extend_from_slice(&pending.bitmap_info[..pending.bitmap_info.len().min(40)]);
    bytes.extend_from_slice(&pending.pixels[..pending.pixels.len().min(SNAPSHOT_PIXEL_BYTES)]);
    let ok = fs::write(path, bytes).is_ok();
    pending.file_header.clear();
    pending.bitmap_info.clear();
    pending.pixels.clear();
    pending.filename = None;
    pending.pending = false;
    ok
}

/// Snapshot path search performed by `GameWindowView::Present`: create
/// `snapshot/`, then pick the first unused `th000.bmp`..`th999.bmp`.
pub fn next_snapshot_path(root: &Path) -> Option<PathBuf> {
    let dir = root.join("snapshot");
    let _ = fs::create_dir_all(&dir);
    for index in 0..1000u32 {
        let path = dir.join(format!("th{index:03}.bmp"));
        if !path.exists() {
            return Some(path);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// System power parameters (`Main.cpp` 0x4392E0 / 0x439350)
// ---------------------------------------------------------------------------

/// Saved Windows power/screensaver state around the game loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemParameters {
    pub screen_save_active: bool,
    pub low_power_active: bool,
    pub power_off_active: bool,
    pub disabled: bool,
    pub ime_enabled: bool,
    pub performance_frequency: u64,
    pub performance_start: u64,
}

impl Default for SystemParameters {
    fn default() -> Self {
        Self {
            screen_save_active: true,
            low_power_active: true,
            power_off_active: true,
            disabled: false,
            ime_enabled: true,
            performance_frequency: 0,
            performance_start: 0,
        }
    }
}

/// `MainInitializeSystemParameters` (0x4392E0): capture the three active
/// power flags, disable them and initialize the performance timer.
pub fn main_initialize_system_parameters(
    params: &mut SystemParameters,
    active: (bool, bool, bool),
    performance_frequency: u64,
    performance_start: u64,
) {
    params.screen_save_active = active.0;
    params.low_power_active = active.1;
    params.power_off_active = active.2;
    params.disabled = true;
    params.performance_frequency = performance_frequency;
    params.performance_start = performance_start;
}

/// `MainRestoreSystemParameters` (0x439350): restore captured flags and IME.
pub fn main_restore_system_parameters(params: &mut SystemParameters) -> (bool, bool, bool) {
    params.disabled = false;
    params.ime_enabled = true;
    (
        params.screen_save_active,
        params.low_power_active,
        params.power_off_active,
    )
}

// ---------------------------------------------------------------------------
// Game window and message procedure (`Main.cpp` 0x439730 / 0x4390E0 / 0x43A1B0)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameWindow {
    pub title: String,
    pub windowed: bool,
    pub width: i32,
    pub height: i32,
    pub window_active: bool,
    pub window_inactive: bool,
    pub cursor_visible: bool,
    pub uses_relative_path: bool,
    pub foreground_activations: u32,
}

impl Default for GameWindow {
    fn default() -> Self {
        Self {
            title: "東方風神録　～ Mountain of Faith.".to_owned(),
            windowed: false,
            width: SCREEN_WIDTH,
            height: SCREEN_HEIGHT,
            window_active: true,
            window_inactive: false,
            cursor_visible: true,
            uses_relative_path: false,
            foreground_activations: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateGameWindowOutcome {
    pub window: GameWindow,
    pub result: i32,
    pub minimize_sent: bool,
    pub restore_sent: bool,
    pub sleep_ms: u32,
}

/// `GameWindowView::CreateGameWindow` (0x439730): windowed dimensions add
/// frame metrics around the 640x480 client area; fullscreen is exactly
/// 640x480. On success the target sends minimize/restore and sleeps 16 ms.
pub fn create_game_window(
    windowed: bool,
    caption_height: i32,
    frame_x: i32,
    frame_y: i32,
    creation_succeeds: bool,
) -> CreateGameWindowOutcome {
    let (width, height) = if windowed {
        (
            frame_x * 2 + SCREEN_WIDTH,
            frame_y * 2 + caption_height + SCREEN_HEIGHT,
        )
    } else {
        (SCREEN_WIDTH, SCREEN_HEIGHT)
    };
    let window = GameWindow {
        windowed,
        width,
        height,
        window_active: true,
        window_inactive: false,
        ..GameWindow::default()
    };
    CreateGameWindowOutcome {
        window,
        result: if creation_succeeds { 0 } else { 1 },
        minimize_sent: creation_succeeds,
        restore_sent: creation_succeeds,
        sleep_ms: if creation_succeeds { 16 } else { 0 },
    }
}

/// `GameWindowView::ActivateWindow` (0x43A1B0).
pub fn activate_window(window: &mut GameWindow) {
    window.window_active = true;
    window.foreground_activations = window.foreground_activations.wrapping_add(1);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowProcResult {
    pub result: i32,
    pub unprepare_midi_header: bool,
}

/// `GameWindowView::WindowProc` (0x4390E0). Returns the message result;
/// `DefWindowProcA` is modeled as 0. `WM_LBUTTONDOWN` calls `ActivateWindow`,
/// `MM_MOM_DONE` unprepares a MIDI header when `musicOwner != NULL`,
/// `WM_SETCURSOR` hides the cursor only in fullscreen while active, and
/// `WM_CLOSE` only sets supervisor flag 0x80.
pub fn window_proc(
    window: &mut GameWindow,
    supervisor_flags: &mut u32,
    message: u32,
    wparam: usize,
    music_owner_present: bool,
) -> WindowProcResult {
    match message {
        WM_LBUTTONDOWN => {
            activate_window(window);
            WindowProcResult::default()
        }
        MM_MOM_DONE => WindowProcResult {
            result: 0,
            unprepare_midi_header: music_owner_present,
        },
        WM_SETCURSOR => {
            window.cursor_visible = !(!window.windowed && !window.window_inactive);
            WindowProcResult {
                result: 1,
                unprepare_midi_header: false,
            }
        }
        WM_CLOSE => {
            *supervisor_flags |= MAIN_FLAG_CLOSE_REQUESTED;
            WindowProcResult {
                result: 1,
                unprepare_midi_header: false,
            }
        }
        WM_ERASEBKGND => WindowProcResult {
            result: 1,
            unprepare_midi_header: false,
        },
        WM_ACTIVATEAPP => {
            window.window_inactive = wparam == 0;
            window.window_active = wparam != 0;
            WindowProcResult::default()
        }
        _ => WindowProcResult::default(),
    }
}

// ---------------------------------------------------------------------------
// Timestamps and render scheduling (`Main.cpp` 0x439540 / 0x439660 / 0x439390)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClockState {
    pub performance_frequency: u64,
    pub performance_start: u64,
    pub time_origin: f64,
}

impl ClockState {
    fn qpc_timestamp(&mut self, counter: u64) -> f64 {
        let timestamp = counter.wrapping_sub(self.performance_start) as f64
            / self.performance_frequency as f64;
        if self.time_origin > timestamp {
            self.time_origin = timestamp;
        }
        timestamp - self.time_origin
    }

    /// `GameWindowView::GetTimestamp` (0x439540): locked branch. The QPC path
    /// measures seconds; the `timeGetTime` fallback keeps the original mixed
    /// millisecond/second comparison and scaling.
    pub fn get_timestamp(&mut self, counter: u64) -> f64 {
        if self.performance_frequency != 0 {
            return self.qpc_timestamp(counter);
        }
        let timestamp = counter as f64;
        if self.time_origin > timestamp {
            self.time_origin = timestamp;
        }
        let origin_ms = self.time_origin * 1000.0;
        (timestamp - origin_ms) / 1000.0
    }

    /// `MainGetTimestampUnlocked` (0x439660): unlocked branch scales the
    /// `timeGetTime` fallback to seconds before clamping and subtracting.
    pub fn timestamp_unlocked(&mut self, counter: u64) -> f64 {
        if self.performance_frequency != 0 {
            return self.qpc_timestamp(counter);
        }
        let timestamp = counter as f64 * 0.001;
        if self.time_origin > timestamp {
            self.time_origin = timestamp;
        }
        timestamp - self.time_origin
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RenderState {
    pub current_timestamp: f64,
    pub last_timestamp: f64,
    pub last_frame_time: f64,
    pub frames_since_redraw: i32,
    pub last_frame_duration: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStep {
    pub result: i32,
    pub entered_frame: bool,
    pub did_calc: bool,
    pub stopped_worker: bool,
    pub drew_frame: bool,
    pub should_present: bool,
    pub slept: bool,
}

/// `GameWindowView::Render` (0x439390) timestamp/frameskip/calc-result
/// decision. Positive timestamps configure the camera and run the calculation
/// chain; `calc_result` 0 and -1 stop the mode worker and request exit or
/// restart. Redraw presents only once `frameskip + 1` frames have elapsed.
pub fn render_frame(
    state: &mut RenderState,
    timestamp: f64,
    frameskip: u32,
    calc_result: i32,
    end_timestamp: f64,
) -> RenderStep {
    state.current_timestamp = timestamp;
    if state.current_timestamp < state.last_timestamp {
        state.last_frame_time = state.current_timestamp;
    }
    state.last_timestamp = state.current_timestamp;
    if state.current_timestamp <= state.last_frame_time {
        return RenderStep {
            result: MAIN_RENDER_KEEP_RUNNING,
            slept: true,
            ..RenderStep::default()
        };
    }
    while state.last_frame_time < state.current_timestamp {
        state.last_frame_time += 1.0 / 60.0;
    }
    if calc_result == 0 {
        return RenderStep {
            result: MAIN_RENDER_EXIT,
            entered_frame: true,
            did_calc: true,
            stopped_worker: true,
            ..RenderStep::default()
        };
    }
    if calc_result == -1 {
        return RenderStep {
            result: MAIN_RENDER_RESTART,
            entered_frame: true,
            did_calc: true,
            stopped_worker: true,
            ..RenderStep::default()
        };
    }
    state.frames_since_redraw += 1;
    let should_present = state.frames_since_redraw > frameskip as i32;
    if should_present {
        state.frames_since_redraw = 0;
    }
    state.last_frame_duration = end_timestamp - state.current_timestamp;
    RenderStep {
        result: MAIN_RENDER_KEEP_RUNNING,
        entered_frame: true,
        did_calc: true,
        drew_frame: should_present,
        should_present,
        ..RenderStep::default()
    }
}

/// `WinMain` loop result mapping for render return values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinMainExit {
    Success,
    Restart,
    Error,
}

pub fn win_main_outcome(render_result: i32) -> WinMainExit {
    match render_result {
        MAIN_RENDER_EXIT => WinMainExit::Success,
        MAIN_RENDER_RESTART => WinMainExit::Restart,
        _ => WinMainExit::Error,
    }
}

// ---------------------------------------------------------------------------
// Startup checks, checksum, shortcut and configuration dialog
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunningInstanceError {
    AlreadyRunning,
    MutexCreationFailed,
}

/// `GameWindowView::CheckForRunningGameInstance` (0x439FF0) without Win32
/// mutex/file APIs. A non-null startup title always clears flag 0x40; `.lnk`
/// titles are resolved repeatedly until the extension is no longer `.lnk`.
pub fn check_for_running_game_instance(
    mutex_already_exists: bool,
    mutex_created: bool,
    startup_title: Option<&str>,
    module_filename: &str,
    flags: &mut u32,
    file_exists: impl Fn(&str) -> bool,
    mut resolve_shortcut: impl FnMut(&str) -> Option<String>,
) -> Result<bool, RunningInstanceError> {
    if mutex_already_exists {
        return Err(RunningInstanceError::AlreadyRunning);
    }
    let mut uses_relative_path = false;
    match startup_title {
        Some(title) => {
            let extension = title.rfind('.').map(|at| &title[at..]);
            if file_exists(title) && extension.is_some() {
                if extension.is_some_and(|ext| ext.eq_ignore_ascii_case(".lnk")) {
                    let mut current = title.to_owned();
                    while current
                        .rfind('.')
                        .is_some_and(|at| current[at..].eq_ignore_ascii_case(".lnk"))
                    {
                        let Some(next) = resolve_shortcut(&current) else {
                            break;
                        };
                        current = next;
                    }
                    if current != module_filename {
                        uses_relative_path = true;
                    }
                } else if title != module_filename {
                    uses_relative_path = true;
                }
            }
            *flags &= !MAIN_FLAG_NO_STARTUP_TITLE;
        }
        None => *flags |= MAIN_FLAG_NO_STARTUP_TITLE,
    }
    if !mutex_created {
        return Err(RunningInstanceError::MutexCreationFailed);
    }
    Ok(uses_relative_path)
}

const LINK_FLAG_HAS_LINK_TARGET_ID_LIST: u32 = 0x0000_0001;
const LINK_FLAG_HAS_LINK_INFO: u32 = 0x0000_0002;
const LINK_FLAG_HAS_RELATIVE_PATH: u32 = 0x0000_0008;
const LINK_FLAG_IS_UNICODE: u32 = 0x0000_0080;
const LINK_FLAG_FORCE_NO_LINK_INFO: u32 = 0x0000_0100;
const LINK_INFO_VOLUME_ID_AND_LOCAL_BASE_PATH: u32 = 1;

fn read_u16_le(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32_le(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_ansi_z(data: &[u8], offset: usize, limit: usize) -> Option<String> {
    let slice = data.get(offset..limit)?;
    let end = slice.iter().position(|byte| *byte == 0).unwrap_or(slice.len());
    Some(String::from_utf8_lossy(&slice[..end]).into_owned())
}

fn read_utf16_z(data: &[u8], offset: usize, limit: usize) -> Option<String> {
    let slice = data.get(offset..limit)?;
    let mut units = Vec::new();
    for chunk in slice.as_chunks::<2>().0 {
        let unit = u16::from_le_bytes(*chunk);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    Some(String::from_utf16_lossy(&units))
}

/// Resolve the local target path from the MS-SHLLINK byte stream used by
/// Windows `.lnk` files. LinkInfo local base paths and relative-path string
/// data cover the startup-title shortcut chain handled by `ResolveShortcut`.
pub fn resolve_shell_link_bytes(data: &[u8]) -> Option<String> {
    if data.len() < 0x4C || read_u32_le(data, 0)? != 0x4C {
        return None;
    }
    let flags = read_u32_le(data, 0x14)?;
    let mut pos = 0x4Cusize;
    if flags & LINK_FLAG_HAS_LINK_TARGET_ID_LIST != 0 {
        let id_list_size = usize::from(read_u16_le(data, pos)?);
        if id_list_size < 2 || pos + id_list_size > data.len() {
            return None;
        }
        pos += id_list_size;
    }
    if flags & LINK_FLAG_HAS_LINK_INFO != 0 && flags & LINK_FLAG_FORCE_NO_LINK_INFO == 0 {
        let start = pos;
        let info_size = read_u32_le(data, start)? as usize;
        let header_size = read_u32_le(data, start + 4)? as usize;
        let info_flags = read_u32_le(data, start + 8)?;
        if info_size < 0x1C || start + info_size > data.len() {
            return None;
        }
        let limit = start + info_size;
        if info_flags & LINK_INFO_VOLUME_ID_AND_LOCAL_BASE_PATH != 0 {
            let ansi_base = read_u32_le(data, start + 0x10)? as usize;
            let ansi_suffix = read_u32_le(data, start + 0x18)? as usize;
            let mut base = String::new();
            let mut suffix = String::new();
            let mut used_unicode = false;
            if header_size >= 0x24 {
                let unicode_base = read_u32_le(data, start + 0x1C)? as usize;
                let unicode_suffix = read_u32_le(data, start + 0x20)? as usize;
                if unicode_base != 0 {
                    base = read_utf16_z(data, start + unicode_base, limit)?;
                    suffix = if unicode_suffix != 0 {
                        read_utf16_z(data, start + unicode_suffix, limit)?
                    } else {
                        String::new()
                    };
                    used_unicode = true;
                }
            }
            if !used_unicode {
                if ansi_base != 0 {
                    base = read_ansi_z(data, start + ansi_base, limit)?;
                }
                if ansi_suffix != 0 {
                    suffix = read_ansi_z(data, start + ansi_suffix, limit)?;
                }
            }
            if !base.is_empty() {
                let mut resolved = base;
                resolved.push_str(&suffix);
                if !resolved.is_empty() {
                    return Some(resolved);
                }
            }
        }
        pos = limit;
    }
    if flags & LINK_FLAG_HAS_RELATIVE_PATH != 0 {
        // StringData precedes the relative path only with NameString; skip it.
        if flags & 0x4 != 0 {
            let chars = usize::from(read_u16_le(data, pos)?);
            let bytes = if flags & LINK_FLAG_IS_UNICODE != 0 {
                chars * 2
            } else {
                chars
            };
            pos = pos.checked_add(2 + bytes)?;
            if pos > data.len() {
                return None;
            }
        }
        let chars = usize::from(read_u16_le(data, pos)?);
        let bytes = if flags & LINK_FLAG_IS_UNICODE != 0 {
            chars * 2
        } else {
            chars
        };
        let raw = data.get(pos + 2..pos + 2 + bytes)?;
        let relative = if flags & LINK_FLAG_IS_UNICODE != 0 {
            let mut units = Vec::new();
            for chunk in raw.as_chunks::<2>().0 {
                let unit = u16::from_le_bytes(*chunk);
                if unit == 0 {
                    break;
                }
                units.push(unit);
            }
            String::from_utf16_lossy(&units)
        } else {
            let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
            String::from_utf8_lossy(&raw[..end]).into_owned()
        };
        if !relative.is_empty() {
            return Some(relative);
        }
    }
    None
}

/// `ResolveShortcut` (0x43A290): Windows Shell Link COM resolution is
/// replaced by a pure-Rust MS-SHLLINK reader when the shortcut path names a
/// readable `.lnk` file; startup path checks also accept an injected callback.
pub fn resolve_shortcut(shortcut: &str) -> Option<String> {
    let data = fs::read(shortcut).ok()?;
    resolve_shell_link_bytes(&data)
}

/// `GameWindowView::CalcExecutableChecksum` (0x43A1C0): sum every complete
/// dword except the final dword; return `(checksum, file_size)`.
pub fn calc_executable_checksum(bytes: &[u8]) -> (u32, u32) {
    let remaining_dwords = (bytes.len() / 4).saturating_sub(1);
    let mut checksum = 0u32;
    for index in 0..remaining_dwords {
        let off = index * 4;
        let word = u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        checksum = checksum.wrapping_add(word);
    }
    (checksum, bytes.len() as u32)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogProcOutcome {
    pub return_value: i32,
    pub checked_control: Option<(u32, bool)>,
    pub end_dialog: Option<u32>,
}

/// `MainConfigurationDialogProc` (0x43A3A0): WM_INITDIALOG checks item 202;
/// WM_COMMAND 201/203 toggle configuration option 0x100 from that checkbox
/// and end the dialog with IDYES/IDNO. Every path returns zero.
pub fn main_configuration_dialog_proc(
    message: u32,
    command: u32,
    checked: bool,
    options: &mut u32,
) -> DialogProcOutcome {
    match message {
        WM_INITDIALOG => DialogProcOutcome {
            return_value: 0,
            checked_control: Some((202, true)),
            end_dialog: None,
        },
        WM_COMMAND => match command {
            201 => {
                if checked {
                    *options |= 0x100;
                } else {
                    *options &= !0x100;
                }
                DialogProcOutcome {
                    return_value: 0,
                    checked_control: None,
                    end_dialog: Some(IDYES),
                }
            }
            203 => {
                if checked {
                    *options |= 0x100;
                } else {
                    *options &= !0x100;
                }
                DialogProcOutcome {
                    return_value: 0,
                    checked_control: None,
                    end_dialog: Some(IDNO),
                }
            }
            _ => DialogProcOutcome {
                return_value: 0,
                checked_control: None,
                end_dialog: None,
            },
        },
        _ => DialogProcOutcome {
            return_value: 0,
            checked_control: None,
            end_dialog: None,
        },
    }
}

// ---------------------------------------------------------------------------
// Direct3D interface, device selection and render-state defaults
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevicePath {
    Hardware,
    Software,
    Reference,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct D3DRenderInitConfig {
    pub windowed: bool,
    pub options: u32,
    pub color_mode: i8,
    pub disable_vsync: bool,
    pub uses_relative_path: bool,
    pub display_format: u32,
    pub hardware_available: bool,
    pub software_available: bool,
    pub reference_available: bool,
    pub texture_format_supported: bool,
    pub texture_operation_supported: bool,
    pub max_texture_size: u32,
}

impl Default for D3DRenderInitConfig {
    fn default() -> Self {
        Self {
            windowed: false,
            options: 0,
            color_mode: 0,
            disable_vsync: false,
            uses_relative_path: false,
            display_format: MAIN_D3D_FORMAT_X8R8G8B8,
            hardware_available: true,
            software_available: false,
            reference_available: false,
            texture_format_supported: true,
            texture_operation_supported: true,
            max_texture_size: 0x200,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderStateDefaults {
    pub render_states: Vec<(u32, u32)>,
    pub texture_stage_states: Vec<(u32, u32)>,
    pub sampler_states: Vec<(u32, u32)>,
    pub current_blend_mode: u32,
    pub current_color_operation: u32,
    pub current_vertex_shader: u32,
    pub current_texture: Option<u32>,
    pub current_camera_mode: u32,
}

/// `GameWindowView::ResetRenderState` (0x439D20): ordered D3D9 state defaults.
pub fn reset_render_state() -> RenderStateDefaults {
    let one = 1.0f32.to_bits();
    let thousand = 1000.0f32.to_bits();
    let five_thousand = 5000.0f32.to_bits();
    RenderStateDefaults {
        render_states: vec![
            (0x07, 1),
            (0x89, 0),
            (0x16, 1),
            (0x1b, 1),
            (0x09, 2),
            (0x13, 5),
            (0x14, 6),
            (0x17, 8),
            (0x0f, 1),
            (0x18, 1),
            (0x19, 7),
            (0x1c, 1),
            (0x26, one),
            (0x23, 0),
            (0x8c, 3),
            (0x22, 0xffa0_a0a0),
            (0x24, thousand),
            (0x25, five_thousand),
            (0xa1, 0),
        ],
        texture_stage_states: vec![
            (0x04, 4),
            (0x05, 2),
            (0x06, 3),
            (0x01, 4),
            (0x02, 2),
            (0x03, 3),
            (0x18, 2),
            (0x0b, 0),
        ],
        sampler_states: vec![
            (0x07, 0),
            (0x05, 2),
            (0x06, 2),
            (0x03, 3),
            (0x01, 1),
            (0x02, 1),
        ],
        current_blend_mode: 3,
        current_color_operation: 0xff,
        current_vertex_shader: 0xff,
        current_texture: None,
        current_camera_mode: 0xff,
    }
}

pub fn init_d3d_interface(available: bool) -> Result<(), &'static str> {
    if available {
        Ok(())
    } else {
        Err("Direct3DCreate9 failed")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct D3DRenderInitOutcome {
    pub path: DevicePath,
    pub format: u32,
    pub color_mode: i8,
    pub windowed: bool,
    pub refresh_rate: u32,
    pub interval: u32,
    pub swap_effect: u32,
    pub flags: u32,
    pub options: u32,
    pub disable_vsync: bool,
    pub could_set_refresh_rate: bool,
    pub present_flags: u32,
    pub auto_depth_stencil_format: u32,
    pub texture_format_retry_forced: bool,
    pub view_matrix: Matrix,
    pub projection_matrix: Matrix,
    pub render_state: RenderStateDefaults,
    pub screen_color: ScreenColorState,
    pub window_closing: bool,
    pub last_render_time: f64,
    pub logs: Vec<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct D3DRenderInitError {
    pub message: &'static str,
    pub logs: Vec<&'static str>,
    pub released_interface: bool,
}

/// `GameWindowView::InitD3DRendering` (0x439890) fallback ladder,
/// presentation-parameter selection, fixed camera setup, capability checks,
/// texture-format retry, render-state reset and initial screen clear.
pub fn init_d3d_rendering(config: &D3DRenderInitConfig) -> Result<D3DRenderInitOutcome, D3DRenderInitError> {
    let mut logs = Vec::new();
    let mut flags = 0u32;
    let mut options = config.options;
    let mut color_mode = config.color_mode;
    let mut disable_vsync = config.disable_vsync;
    let mut windowed = config.windowed;
    let mut refresh_rate = 0u32;
    let mut interval = 0u32;
    let mut swap_effect: u32;
    let format;
    if !windowed {
        if config.options & 1 != 0 {
            format = MAIN_D3D_FORMAT_R5G6B5;
            color_mode = 1;
        } else if color_mode == -1 {
            format = MAIN_D3D_FORMAT_X8R8G8B8;
            color_mode = 0;
            logs.push("32-bit mode fallback");
        } else {
            format = if color_mode == 0 {
                MAIN_D3D_FORMAT_X8R8G8B8
            } else {
                MAIN_D3D_FORMAT_R5G6B5
            };
        }
        if config.uses_relative_path || disable_vsync {
            if config.uses_relative_path {
                disable_vsync = true;
            }
            refresh_rate = 0;
            swap_effect = MAIN_D3D_SWAP_DISCARD;
            interval = MAIN_D3D_PRESENT_INTERVAL_IMMEDIATE;
            logs.push("immediate present");
        } else {
            refresh_rate = 60;
            swap_effect = MAIN_D3D_SWAP_DISCARD;
            interval = MAIN_D3D_PRESENT_INTERVAL_ONE;
            logs.push("60 Hz present");
        }
    } else {
        format = config.display_format;
        swap_effect = MAIN_D3D_SWAP_DISCARD;
        windowed = true;
    }
    flags |= MAIN_FLAG_LOCKABLE_BACKBUFFER;
    let mut could_set_refresh_rate = true;
    let mut failed_to_set_refresh_rate = false;
    let mut using_hardware_renderer = true;
    let path;
    loop {
        if options & 2 == 0 {
            if config.hardware_available {
                path = DevicePath::Hardware;
                logs.push("hardware vertex processing");
                flags |= MAIN_FLAG_HARDWARE_VERTEX_PROCESSING;
                break;
            }
            if failed_to_set_refresh_rate {
                logs.push("hardware unavailable after refresh retry");
            }
            if config.software_available {
                // The target clears the hardware flag but leaves
                // usingHardwareRenderer true on the HAL software path.
                path = DevicePath::Software;
                logs.push("software vertex processing");
                flags &= !MAIN_FLAG_HARDWARE_VERTEX_PROCESSING;
                break;
            }
            if failed_to_set_refresh_rate {
                logs.push("software unavailable after refresh retry");
            }
        }
        if config.reference_available {
            path = DevicePath::Reference;
            logs.push("reference rasterizer");
            flags &= !MAIN_FLAG_HARDWARE_VERTEX_PROCESSING;
            using_hardware_renderer = false;
            break;
        }
        if !disable_vsync {
            logs.push("refresh-set failure; retry without vsync");
            refresh_rate = 0;
            could_set_refresh_rate = false;
            failed_to_set_refresh_rate = true;
            continue;
        }
        if interval == MAIN_D3D_PRESENT_INTERVAL_IMMEDIATE {
            logs.push("immediate present failed; retry copy");
            interval = MAIN_D3D_PRESENT_INTERVAL_ONE;
            swap_effect = MAIN_D3D_SWAP_COPY;
            continue;
        }
        logs.push("D3D device creation failed");
        return Err(D3DRenderInitError {
            message: "D3D device creation failed",
            logs,
            released_interface: true,
        });
    }

    if !config.texture_operation_supported {
        logs.push("texture operation unsupported");
    }
    if config.max_texture_size <= 0x100 {
        logs.push("texture size at most 256");
    }
    let mut texture_format_retry_forced = false;
    if options & 1 == 0 && using_hardware_renderer {
        if config.texture_format_supported {
            flags |= MAIN_FLAG_32BIT_TEXTURES;
        } else {
            flags &= !MAIN_FLAG_32BIT_TEXTURES;
            options |= 1;
            texture_format_retry_forced = true;
            logs.push("32-bit texture unsupported; forcing 16-bit options");
        }
    }

    let field_of_view = 0.5235988f32;
    let eye = Float3::new(
        320.0,
        -240.0,
        -(240.0 / tan_f(field_of_view / 2.0)),
    );
    let at = Float3::new(320.0, -240.0, 0.0);
    let up = Float3::new(0.0, 1.0, 0.0);
    let view_matrix = look_at_lh(eye, at, up);
    let projection_matrix = perspective_fov_lh(field_of_view, 640.0 / 480.0, 100.0, 10000.0);
    let render_state = reset_render_state();
    let mut screen_color = ScreenColorState::default();
    main_set_screen_color(&mut screen_color, 0xff00_0000, false, false);

    Ok(D3DRenderInitOutcome {
        path,
        format,
        color_mode,
        windowed,
        refresh_rate,
        interval,
        swap_effect,
        flags,
        options,
        disable_vsync,
        could_set_refresh_rate,
        present_flags: MAIN_D3D_PRESENT_LOCKABLE_BACKBUFFER,
        auto_depth_stencil_format: MAIN_D3D_FORMAT_D16,
        texture_format_retry_forced,
        view_matrix,
        projection_matrix,
        render_state,
        screen_color,
        window_closing: false,
        last_render_time: 0.0,
        logs,
    })
}

// ---------------------------------------------------------------------------
// Main camera, gameplay viewport and supervisor fog
// ---------------------------------------------------------------------------

/// `MainConfigureCamera` (0x421480) and `MainConfigureGameplayViewport`
/// (0x405300) state. The camera uses an upward-negative screen coordinate
/// system, FOV pi/10, near 1 and far 10000.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MainViewportState {
    pub viewport: Rect,
    pub view_matrix: Matrix,
    pub projection_matrix: Matrix,
    pub screen_shake_x: f32,
    pub screen_shake_y: f32,
    pub configured_index: i32,
    pub vertex_buffer_flushes: u32,
}

impl Default for MainViewportState {
    fn default() -> Self {
        Self {
            viewport: Rect::new(0.0, 0.0, 640.0, 480.0),
            view_matrix: Matrix::identity(),
            projection_matrix: Matrix::identity(),
            screen_shake_x: 0.0,
            screen_shake_y: 0.0,
            configured_index: 0,
            vertex_buffer_flushes: 0,
        }
    }
}

impl MainViewportState {
    /// `MainConfigureCamera` (0x421480).
    pub fn configure_camera(&mut self, screen_shake_x: f32, screen_shake_y: f32) {
        self.vertex_buffer_flushes = self.vertex_buffer_flushes.wrapping_add(1);
        let width = self.viewport.w;
        let height = self.viewport.h;
        let half_width = width * 0.5;
        let half_height = height * 0.5;
        let aspect = width / height;
        let eye = Float3::new(
            half_width,
            half_height,
            half_height / tan_f(3.1415927f32 / 20.0),
        );
        let at = Float3::new(half_width, half_height, 0.0);
        let up = Float3::new(0.0, -1.0, 0.0);
        self.view_matrix = look_at_lh(eye, at, up);
        self.projection_matrix = perspective_fov_lh(3.1415927f32 / 10.0, aspect, 1.0, 10000.0);
        self.screen_shake_x = screen_shake_x;
        self.screen_shake_y = screen_shake_y;
    }

    /// `MainConfigureGameplayViewport` (0x405300).
    pub fn configure_gameplay_viewport(&mut self, index: i32, shake_x: f32, shake_y: f32) {
        self.configured_index = index;
        self.configure_camera(shake_x, shake_y);
    }

    /// `StageDisableSupervisorFog` (0x420CD0): a nonzero cached fog flag
    /// flushes the vertex buffer and clears the cache; zero leaves it alone.
    pub fn disable_supervisor_fog(&mut self, cached_fog_enabled: &mut u32) -> bool {
        if *cached_fog_enabled != 0 {
            self.vertex_buffer_flushes = self.vertex_buffer_flushes.wrapping_add(1);
            *cached_fog_enabled = 0;
            true
        } else {
            false
        }
    }
}

fn look_at_lh(eye: Float3, at: Float3, up: Float3) -> Matrix {
    let z = at.sub(eye);
    let z = if z.length() != 0.0 {
        z.scale(1.0 / z.length())
    } else {
        Float3::ZERO
    };
    let x = [
        up.y * z.z - up.z * z.y,
        up.z * z.x - up.x * z.z,
        up.x * z.y - up.y * z.x,
    ];
    let x_len = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
    let (x0, x1, x2) = if x_len != 0.0 {
        (x[0] / x_len, x[1] / x_len, x[2] / x_len)
    } else {
        (0.0, 0.0, 0.0)
    };
    let y = [
        z.y * x2 - z.z * x1,
        z.z * x0 - z.x * x2,
        z.x * x1 - z.y * x0,
    ];
    Matrix {
        values: [
            x0,
            y[0],
            z.x,
            0.0,
            x1,
            y[1],
            z.y,
            0.0,
            x2,
            y[2],
            z.z,
            0.0,
            -(x0 * eye.x + x1 * eye.y + x2 * eye.z),
            -(y[0] * eye.x + y[1] * eye.y + y[2] * eye.z),
            -(z.x * eye.x + z.y * eye.y + z.z * eye.z),
            1.0,
        ],
    }
}

fn perspective_fov_lh(fov: f32, aspect: f32, near: f32, far: f32) -> Matrix {
    let y_scale = crate::core::fmath::cos_f(fov * 0.5)
        / crate::core::fmath::sin_f(fov * 0.5);
    let x_scale = if aspect != 0.0 { y_scale / aspect } else { y_scale };
    let range = far / (far - near);
    Matrix {
        values: [
            x_scale,
            0.0,
            0.0,
            0.0,
            0.0,
            y_scale,
            0.0,
            0.0,
            0.0,
            0.0,
            range,
            1.0,
            0.0,
            0.0,
            -range * near,
            0.0,
        ],
    }
}

// ---------------------------------------------------------------------------
// Clear/present and screen color (`Main.cpp` 0x43BC40 / 0x43BCD0)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentState {
    pub clear_calls: u32,
    pub present_calls: u32,
    pub reset_calls: u32,
    pub last_clear_color: u32,
}

/// `MainClearPresentTwice` (0x43BC40): two full-screen clears/presents;
/// each failed present resets the device with the stored present parameters.
pub fn main_clear_present_twice(state: &mut PresentState, color: u32, present_fails: bool) {
    for _ in 0..2 {
        state.clear_calls = state.clear_calls.wrapping_add(1);
        state.last_clear_color = color;
        state.present_calls = state.present_calls.wrapping_add(1);
        if present_fails {
            state.reset_calls = state.reset_calls.wrapping_add(1);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenColorState {
    pub viewport: Rect,
    pub viewport_min_z: f32,
    pub viewport_max_z: f32,
    pub flushed_vertex_buffer: bool,
    pub present: PresentState,
}

impl Default for ScreenColorState {
    fn default() -> Self {
        Self {
            viewport: Rect::new(0.0, 0.0, SCREEN_W, SCREEN_H),
            viewport_min_z: 0.0,
            viewport_max_z: 1.0,
            flushed_vertex_buffer: false,
            present: PresentState::default(),
        }
    }
}

/// `MainSetScreenColor` (0x43BCD0): optional vertex-buffer flush, publish the
/// full 640x480 viewport with 0..1 depth range, then clear/present twice.
pub fn main_set_screen_color(
    state: &mut ScreenColorState,
    color: u32,
    present_fails: bool,
    flush_vertex_buffer: bool,
) {
    state.flushed_vertex_buffer = flush_vertex_buffer;
    state.viewport = Rect::new(0.0, 0.0, SCREEN_W, SCREEN_H);
    state.viewport_min_z = 0.0;
    state.viewport_max_z = 1.0;
    main_clear_present_twice(&mut state.present, color, present_fails);
}

// ---------------------------------------------------------------------------
// ANM surfaces, capture requests and `Present` (`Main.cpp` 0x438A30..0x438ACE)
// ---------------------------------------------------------------------------

/// `MainReleaseAnmSurfaces` (0x438A30): release and clear all 32 slots.
pub fn main_release_anm_surfaces(surfaces: &mut [Option<u32>; 32]) -> usize {
    let mut released = 0;
    for slot in surfaces {
        if slot.take().is_some() {
            released += 1;
        }
    }
    released
}

/// Target layout of the ANM manager capture request prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnmCaptureRequest {
    pub surface_index: i32,
    pub anm_index: i32,
    pub texture_source_x: i32,
    pub texture_source_y: i32,
    pub texture_source_width: i32,
    pub texture_source_height: i32,
    pub texture_destination_x: i32,
    pub texture_destination_y: i32,
    pub texture_destination_width: i32,
    pub texture_destination_height: i32,
    pub texture_index: i32,
    pub surface_source_x: i32,
    pub surface_source_y: i32,
    pub surface_source_width: i32,
    pub surface_source_height: i32,
    pub surface_destination_x: i32,
    pub surface_destination_y: i32,
    pub surface_destination_width: i32,
    pub surface_destination_height: i32,
}

impl Default for AnmCaptureRequest {
    fn default() -> Self {
        Self {
            surface_index: -1,
            anm_index: -1,
            texture_source_x: 0,
            texture_source_y: 0,
            texture_source_width: 0,
            texture_source_height: 0,
            texture_destination_x: 0,
            texture_destination_y: 0,
            texture_destination_width: 0,
            texture_destination_height: 0,
            texture_index: 0,
            surface_source_x: 0,
            surface_source_y: 0,
            surface_source_width: 0,
            surface_source_height: 0,
            surface_destination_x: 0,
            surface_destination_y: 0,
            surface_destination_width: 0,
            surface_destination_height: 0,
        }
    }
}

pub trait AnmCaptureTarget {
    #[allow(clippy::too_many_arguments)]
    fn capture_to_texture(
        &mut self,
        anm_index: i32,
        texture_index: i32,
        src_x: i32,
        src_y: i32,
        src_w: i32,
        src_h: i32,
        dst_x: i32,
        dst_y: i32,
        dst_w: i32,
        dst_h: i32,
    );
    #[allow(clippy::too_many_arguments)]
    fn capture_to_surface(
        &mut self,
        surface_index: i32,
        src_x: i32,
        src_y: i32,
        src_w: i32,
        src_h: i32,
        dst_x: i32,
        dst_y: i32,
        dst_w: i32,
        dst_h: i32,
    );
}

/// `MainServiceAnmScreenshots` (0x438A60): service the texture request when
/// `anmIndex >= 0`, then the surface request when `surfaceIndex >= 0`,
/// clearing each index after its call.
pub fn main_service_anm_screenshots(
    request: &mut AnmCaptureRequest,
    target: &mut impl AnmCaptureTarget,
) {
    if request.anm_index >= 0 {
        target.capture_to_texture(
            request.anm_index,
            request.texture_index,
            request.texture_source_x,
            request.texture_source_y,
            request.texture_source_width,
            request.texture_source_height,
            request.texture_destination_x,
            request.texture_destination_y,
            request.texture_destination_width,
            request.texture_destination_height,
        );
        request.anm_index = -1;
    }
    if request.surface_index >= 0 {
        target.capture_to_surface(
            request.surface_index,
            request.surface_source_x,
            request.surface_source_y,
            request.surface_source_width,
            request.surface_source_height,
            request.surface_destination_x,
            request.surface_destination_y,
            request.surface_destination_width,
            request.surface_destination_height,
        );
        request.surface_index = -1;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresentEffects {
    pub released_surfaces: usize,
    pub device_reset_attempted: bool,
    pub reset_render_state: bool,
    pub screen_transition_countdown: i32,
    pub serviced_screenshots: bool,
    pub snapshot_path: Option<PathBuf>,
    pub screenshot_outcome: Option<ScreenshotOutcome>,
}

/// `GameWindowView::Present` (0x4391F0): failed present releases the ANM
/// surfaces, resets the device and render state, and sets the transition
/// countdown to 2. Capture requests are always serviced; input edge 0x800
/// creates `snapshot/`, picks the first of `th000.bmp`..`th999.bmp`, and calls
/// `MainTakeScreenshot`.
pub fn game_window_present(
    present_failed: bool,
    input_snapshot_edge: bool,
    surfaces: &mut [Option<u32>; 32],
    request: &mut AnmCaptureRequest,
    capture: &mut impl AnmCaptureTarget,
    snapshot_root: &Path,
    take_screenshot: &mut impl FnMut(&Path) -> ScreenshotOutcome,
) -> PresentEffects {
    let mut effects = PresentEffects::default();
    if present_failed {
        effects.released_surfaces = main_release_anm_surfaces(surfaces);
        effects.device_reset_attempted = true;
        effects.reset_render_state = true;
        effects.screen_transition_countdown = 2;
    }
    main_service_anm_screenshots(request, capture);
    effects.serviced_screenshots = true;
    if input_snapshot_edge {
        if let Some(path) = next_snapshot_path(snapshot_root) {
            effects.screenshot_outcome = Some(take_screenshot(&path));
            effects.snapshot_path = Some(path);
        }
    }
    effects
}

// ---------------------------------------------------------------------------
// Configuration loading (`MainConfiguration.cpp` 0x420870)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigLoadOutcome {
    pub result: i32,
    pub wrote: bool,
    pub logs: Vec<&'static str>,
}

/// `MainLoadConfiguration` (0x420870): reset defaults, parse/validate
/// `th10.cfg`, log the option bits, publish option 0x20 to `disableVsync`,
/// and write the configuration back. A write failure returns -1.
pub fn main_load_configuration(
    path: &Path,
    config: &mut Config,
    disable_vsync: &mut bool,
) -> ConfigLoadOutcome {
    let mut logs = Vec::new();
    *config = Config::reset_defaults();
    match fs::read(path) {
        Ok(data) => match Config::from_bytes(&data) {
            Some(parsed) => *config = parsed,
            None => {
                logs.push("invalid config; defaults restored");
                *config = Config::reset_defaults();
            }
        },
        Err(_) => {
            logs.push("config missing; defaults restored");
            *config = Config::reset_defaults();
        }
    }
    *disable_vsync = false;
    if config.options & 4 != 0 {
        logs.push("option 004");
    }
    if config.options & 1 != 0 {
        logs.push("option 001");
    }
    if config.windowed != 0 {
        logs.push("windowed mode");
    }
    if config.options & 2 != 0 {
        logs.push("option 002");
    }
    if config.options & 8 != 0 {
        logs.push("option 008");
    }
    if config.options & 0x10 != 0 {
        logs.push("option 010");
    }
    if config.options & 0x20 != 0 {
        logs.push("option 020");
        *disable_vsync = true;
    }
    if config.options & 0x40 != 0 {
        logs.push("option 040");
    }
    let wrote = fs::write(path, config.to_bytes()).is_ok();
    if !wrote {
        logs.push("config write error");
        logs.push("config write advice");
        return ConfigLoadOutcome {
            result: -1,
            wrote,
            logs,
        };
    }
    ConfigLoadOutcome {
        result: 0,
        wrote,
        logs,
    }
}

// ---------------------------------------------------------------------------
// Supervisor update, chain registration and mode-thread lifecycle
// ---------------------------------------------------------------------------

/// `MainSupervisorView::OnUpdate` (0x41FF80) pure mode/gate decision. Sound
/// fade service and input polling happen before the preload check; a nonzero
/// `preloaded_service_result` returns 4, update gate 2 returns 4 and any other
/// nonzero gate returns 1. Otherwise the supervisor mode graph runs.
pub fn main_on_update(
    supervisor: &mut Supervisor,
    mode_worker_running: bool,
    preloaded_service_result: i32,
    startup_ok: bool,
    game_init_mode: i32,
) -> i32 {
    if supervisor.flags & 0x80 != 0 && !mode_worker_running {
        supervisor.next_mode = MODE_QUIT;
    }
    if preloaded_service_result != 0 {
        return 4;
    }
    if supervisor.update_gate != 0 {
        return if supervisor.update_gate == 2 { 4 } else { 1 };
    }
    let step = supervisor.update_game_mode(startup_ok, game_init_mode);
    if step.result != 1 { step.result } else { 1 }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MainChainIds {
    pub calc: Option<ChainId>,
    pub draw_early: Option<ChainId>,
    pub draw_late: Option<ChainId>,
    pub draw_final: Option<ChainId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MainChainRegistration {
    pub result: i32,
    pub ids: MainChainIds,
}

/// `MainRegisterChain` (0x420470): reset the supervisor mode fields to
/// current -2 / next 0 / unknown398 0, add the calc owner callback at
/// priority 1, then add draw callbacks at 1, 40 and 50. All elements carry
/// flag 2 (`FLAG_ENABLED`).
pub fn main_register_chain(chain: &mut Chain, supervisor: &mut Supervisor) -> MainChainRegistration {
    supervisor.current_mode = -2;
    supervisor.next_mode = 0;
    supervisor.unknown_398 = 0;
    let mut ids = MainChainIds::default();
    let mut task = chain.alloc(0);
    task.flags |= FLAG_ENABLED;
    chain.add_to_calc(task.clone(), 1);
    ids.calc = Some(task.id);
    let install_draw = |chain: &mut Chain, priority: i32, slot: &mut Option<ChainId>| {
        let mut task = chain.alloc(0);
        task.flags |= FLAG_ENABLED;
        chain.add_to_draw(task.clone(), priority);
        *slot = Some(task.id);
    };
    install_draw(chain, 1, &mut ids.draw_early);
    install_draw(chain, 40, &mut ids.draw_late);
    install_draw(chain, 50, &mut ids.draw_final);
    MainChainRegistration { result: 0, ids }
}

/// `MainSupervisorView::LeaveLock` (0x421C50): leave section `index` and
/// decrement its lock counter.
pub fn main_leave_lock(lock_counts: &mut [i32; 7], index: usize) {
    if let Some(depth) = lock_counts.get_mut(index) {
        *depth -= 1;
    }
}

/// `MainSupervisorView::StartModeThread` (0x420EA0): under critical section
/// 6, stop the existing mode worker, publish/start the new entry thread and
/// release the lock.
pub fn start_mode_thread(
    lock_counts: &mut [i32; 7],
    worker: &mut ScriptViewerWorker,
    entry: WorkerEntry,
) -> i32 {
    lock_counts[6] += 1;
    worker.start(0, entry);
    lock_counts[6] -= 1;
    0
}

// ---------------------------------------------------------------------------
// Lifecycle teardown (`MainLifecycle.cpp` 0x4203F0 / 0x420270)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MainLifecycle {
    pub game: bool,
    pub frontend: bool,
    pub startup: bool,
    pub ending: bool,
    pub replay: bool,
    pub fps_counter: bool,
    pub text_resources: bool,
    pub input_device0: bool,
    pub input_device1: bool,
    pub input_interface: bool,
    pub timer_owner: bool,
    pub archive: bool,
    pub scan_worker_running: bool,
    pub mode_worker_running: bool,
    pub buffer764: bool,
    pub vertex_buffer: bool,
    pub dummy_bgm_queued: bool,
    pub sound_data_load_state: u8,
}

impl MainLifecycle {
    pub fn active() -> Self {
        Self {
            game: true,
            frontend: true,
            startup: true,
            ending: true,
            replay: true,
            fps_counter: true,
            text_resources: true,
            input_device0: true,
            input_device1: true,
            input_interface: true,
            timer_owner: true,
            archive: true,
            scan_worker_running: true,
            mode_worker_running: true,
            buffer764: true,
            vertex_buffer: true,
            dummy_bgm_queued: false,
            sound_data_load_state: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseGameOutcome {
    pub result: i32,
    pub events: Vec<&'static str>,
}

/// `ReleaseModeOwners` (0x4203F0): game, frontend, startup, ending, replay.
pub fn release_mode_owners(lifecycle: &mut MainLifecycle) -> Vec<&'static str> {
    let mut released = Vec::new();
    if lifecycle.game {
        lifecycle.game = false;
        released.push("release_game_manager");
    }
    if lifecycle.frontend {
        lifecycle.frontend = false;
        released.push("release_frontend");
    }
    if lifecycle.startup {
        lifecycle.startup = false;
        released.push("release_startup_worker");
    }
    if lifecycle.ending {
        lifecycle.ending = false;
        released.push("release_ending");
    }
    if lifecycle.replay {
        lifecycle.replay = false;
        released.push("release_replay_manager");
    }
    released
}

/// `MainSupervisorView::ReleaseGame` (0x420270): stop scan/mode workers,
/// publish sound load state 2, free buffer764, release mode owners/FPS/
/// vertex buffer, queue the dummy BGM command, release text resources,
/// input devices/interface, timer and archive in target order.
pub fn release_game(lifecycle: &mut MainLifecycle) -> ReleaseGameOutcome {
    let mut events = Vec::new();
    lifecycle.scan_worker_running = false;
    events.push("stop_scan_worker");
    lifecycle.sound_data_load_state = 2;
    events.push("sound_data_load_state_2");
    lifecycle.mode_worker_running = false;
    events.push("stop_mode_worker");
    if lifecycle.buffer764 {
        lifecycle.buffer764 = false;
        events.push("free_buffer764");
    }
    let mut owners = release_mode_owners(lifecycle);
    events.append(&mut owners);
    if lifecycle.fps_counter {
        lifecycle.fps_counter = false;
        events.push("delete_fps_counter");
    }
    if lifecycle.vertex_buffer {
        lifecycle.vertex_buffer = false;
        events.push("release_vertex_buffer");
    }
    lifecycle.dummy_bgm_queued = true;
    events.push("queue_dummy_bgm");
    if lifecycle.text_resources {
        lifecycle.text_resources = false;
        events.push("release_text_resources");
    }
    if lifecycle.input_device0 {
        lifecycle.input_device0 = false;
        events.push("input0_call020");
        events.push("input0_release");
    }
    if lifecycle.input_device1 {
        lifecycle.input_device1 = false;
        events.push("input1_call020");
        events.push("input1_release");
    }
    if lifecycle.input_interface {
        lifecycle.input_interface = false;
        events.push("release_input_interface");
    }
    if lifecycle.timer_owner {
        lifecycle.timer_owner = false;
        events.push("stop_timer");
        events.push("delete_timer");
    }
    if lifecycle.archive {
        lifecycle.archive = false;
        events.push("release_pbg_archive");
    }
    ReleaseGameOutcome { result: 0, events }
}

// ---------------------------------------------------------------------------
// `WinMain` boot / restart / device-loss / shutdown model (0x438AD0)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinMainFrame {
    Message,
    DeviceLost { reset_succeeds: bool },
    DeviceReady { render_result: i32 },
    DeviceStatusNoAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WinMainAttempt {
    pub init_d3d_interface_ok: bool,
    pub create_game_window_ok: bool,
    pub init_d3d_rendering_ok: bool,
    pub register_chain_result: i32,
    pub frames: Vec<WinMainFrame>,
}

impl Default for WinMainAttempt {
    fn default() -> Self {
        Self {
            init_d3d_interface_ok: true,
            create_game_window_ok: true,
            init_d3d_rendering_ok: true,
            register_chain_result: MAIN_RENDER_KEEP_RUNNING,
            frames: vec![WinMainFrame::DeviceReady {
                render_result: MAIN_RENDER_EXIT,
            }],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WinMainScenario {
    pub running_instance_result: i32,
    pub config_load_result: i32,
    pub config_options: u32,
    pub config_windowed: bool,
    pub config_dialog_result: u32,
    pub checksum_result: i32,
    pub attempts: Vec<WinMainAttempt>,
}

impl Default for WinMainScenario {
    fn default() -> Self {
        Self {
            running_instance_result: 0,
            config_load_result: 0,
            config_options: 0x100,
            config_windowed: false,
            config_dialog_result: IDYES,
            checksum_result: 0,
            attempts: vec![WinMainAttempt::default()],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WinMainOutcome {
    pub events: Vec<&'static str>,
    pub render_result: i32,
    pub restarts: u32,
    pub returned: i32,
    pub windowed: bool,
    pub device_reset_countdown: i32,
    pub device_needs_reset: bool,
    pub frames_since_redraw: i32,
    pub config_written: bool,
    pub system_parameters_restored: bool,
    pub allocation_registry_deleted: bool,
}

fn win_main_release_game(out: &mut WinMainOutcome) {
    out.events.push("release_game");
    out.events.push("delete_chain");
    out.events.push("drain_sound_queues");
}

fn win_main_stop(out: &mut WinMainOutcome) {
    out.events.push("request_sound_stop");
    out.events.push("join_sound_thread");
    out.events.push("release_sound");
    out.events.push("delete_anm_manager");
    out.events.push("release_d3d_device");
    out.events.push("release_d3d_interface");
    out.events.push("destroy_window");
    out.events.push("show_cursor");
}

fn win_main_restart_if_needed(out: &mut WinMainOutcome) -> bool {
    if out.render_result != MAIN_RENDER_RESTART {
        return false;
    }
    out.events.push("reset_error_buffer");
    out.events.push("log_restart");
    if !out.windowed {
        out.events.push("ime_enabled_for_restart");
    }
    out.events.push("restart_message_pump");
    out.restarts += 1;
    true
}

fn win_main_finalize(_scenario: &WinMainScenario, mut out: WinMainOutcome) -> WinMainOutcome {
    // The target ignores CalcExecutableChecksum's return and always writes the
    // configuration on every non-restart shutdown path.
    out.events.push("write_configuration");
    out.config_written = true;
    out.events.push("stop_music_owner");
    out.events.push("flush_error_log");
    out.events.push("delete_critical_sections");
    out.events.push("restore_system_parameters");
    out.system_parameters_restored = true;
    out.events.push("enable_ime");
    out.events.push("delete_allocation_registry");
    out.allocation_registry_deleted = true;
    out.returned = 0;
    out
}

/// `WinMain` (0x438AD0): startup checks/configuration, restartable D3D
/// window/device setup, message/device status loop, `ReleaseGame`, stop
/// cleanup, restart message pump and final configuration/system restore.
pub fn win_main(scenario: &WinMainScenario) -> WinMainOutcome {
    let mut out = WinMainOutcome {
        windowed: scenario.config_windowed,
        ..WinMainOutcome::default()
    };
    out.events.push("allocate_registry");
    out.events.push("initialize_critical_sections");
    out.events.push("log_startup");
    if scenario.running_instance_result != MAIN_RENDER_KEEP_RUNNING {
        out.events.push("stop_early_running_instance");
        win_main_stop(&mut out);
        return win_main_finalize(scenario, out);
    }
    out.events.push("set_instance");
    out.events.push("initialize_system_parameters");
    if scenario.config_load_result != 0 {
        out.events.push("stop_early_config_load");
        win_main_stop(&mut out);
        return win_main_finalize(scenario, out);
    }
    out.events.push("load_configuration");
    if scenario.config_options & 0x100 != 0 {
        out.events.push("configuration_dialog");
        out.windowed = scenario.config_dialog_result != IDYES;
        out.events
            .push(if out.windowed { "dialog_windowed" } else { "dialog_fullscreen" });
    }
    out.events.push("calc_executable_checksum");

    let mut attempt_index = 0usize;
    loop {
        let Some(attempt) = scenario.attempts.get(attempt_index) else {
            out.events.push("attempts_exhausted");
            win_main_stop(&mut out);
            return win_main_finalize(scenario, out);
        };
        attempt_index += 1;
        out.events.push("create_chain");
        if !attempt.init_d3d_interface_ok {
            out.events.push("init_d3d_interface_failed");
            win_main_stop(&mut out);
            if win_main_restart_if_needed(&mut out) {
                continue;
            }
            return win_main_finalize(scenario, out);
        }
        out.events.push("init_d3d_interface");
        if !attempt.create_game_window_ok {
            out.events.push("create_game_window_failed");
            win_main_stop(&mut out);
            if win_main_restart_if_needed(&mut out) {
                continue;
            }
            return win_main_finalize(scenario, out);
        }
        out.events.push("create_game_window");
        out.events.push("clear_sound_owner");
        out.events.push("start_sound_thread");
        if !attempt.init_d3d_rendering_ok {
            out.events.push("init_d3d_rendering_failed");
            win_main_stop(&mut out);
            if win_main_restart_if_needed(&mut out) {
                continue;
            }
            return win_main_finalize(scenario, out);
        }
        out.events.push("init_d3d_rendering");
        out.events.push("initialize_controller_caps");
        out.events.push("reset_input");
        out.events.push("create_anm_manager");
        if !out.windowed {
            out.events.push("hide_cursor_disable_ime");
        }
        out.events.push("reset_timestamps");
        out.events.push("foreground_window");

        let chain_result = attempt.register_chain_result;
        if chain_result != MAIN_RENDER_KEEP_RUNNING {
            out.events.push("register_chain_failed");
            out.render_result = if chain_result == MAIN_RENDER_ERROR {
                MAIN_RENDER_ERROR
            } else {
                MAIN_RENDER_RESTART
            };
        } else {
            out.events.push("register_chain");
            out.render_result = MAIN_RENDER_KEEP_RUNNING;
            out.frames_since_redraw = -4;
            for frame in &attempt.frames {
                match *frame {
                    WinMainFrame::Message => out.events.push("pump_message"),
                    WinMainFrame::DeviceStatusNoAction => {
                        out.events.push("device_status_no_action")
                    }
                    WinMainFrame::DeviceReady { render_result } => {
                        out.events.push("render");
                        if render_result != MAIN_RENDER_KEEP_RUNNING {
                            out.render_result = render_result;
                            out.events.push("render_stopped");
                            break;
                        }
                        out.device_needs_reset = false;
                    }
                    WinMainFrame::DeviceLost { reset_succeeds } => {
                        out.events.push("release_anm_surfaces");
                        if !reset_succeeds {
                            out.events.push("device_reset_failed");
                            break;
                        }
                        out.events.push("device_reset");
                        out.events.push("reset_render_state");
                        out.device_reset_countdown = 3;
                        out.device_needs_reset = true;
                    }
                }
            }
        }
        win_main_release_game(&mut out);
        win_main_stop(&mut out);
        if win_main_restart_if_needed(&mut out) {
            continue;
        }
        return win_main_finalize(scenario, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_root(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "th10-main-test-{}-{label}-{}",
            std::process::id(),
            id
        ));
        fs::create_dir_all(&path).expect("temp root");
        path
    }

    #[derive(Default)]
    struct RecordingCapture {
        events: Vec<String>,
    }

    impl AnmCaptureTarget for RecordingCapture {
        fn capture_to_texture(
            &mut self,
            anm_index: i32,
            texture_index: i32,
            src_x: i32,
            src_y: i32,
            src_w: i32,
            src_h: i32,
            dst_x: i32,
            dst_y: i32,
            dst_w: i32,
            dst_h: i32,
        ) {
            self.events.push(format!(
                "texture:{anm_index}:{texture_index}:{src_x},{src_y},{src_w},{src_h}:{dst_x},{dst_y},{dst_w},{dst_h}"
            ));
        }

        fn capture_to_surface(
            &mut self,
            surface_index: i32,
            src_x: i32,
            src_y: i32,
            src_w: i32,
            src_h: i32,
            dst_x: i32,
            dst_y: i32,
            dst_w: i32,
            dst_h: i32,
        ) {
            self.events.push(format!(
                "surface:{surface_index}:{src_x},{src_y},{src_w},{src_h}:{dst_x},{dst_y},{dst_w},{dst_h}"
            ));
        }
    }

    #[test]
    fn fps_owner_create_draw_hide_and_delete_lifecycle() {
        let mut chain = Chain::new();
        let mut owner = Some(create_fps_counter(&mut chain, 0));
        {
            let value = owner.as_ref().expect("owner");
            assert_eq!(value.flags, 2);
            let id = value.draw_task.expect("task");
            let task = chain
                .draw_list()
                .iter()
                .find(|elem| elem.id == id)
                .expect("draw task");
            assert_eq!(task.prio, 47);
            assert_eq!(task.flags, 3);
        }
        let mut ascii = AsciiManager::new(None);
        let owner_ref = owner.as_mut().expect("owner");
        assert_eq!(
            fps_counter_draw_callback(owner_ref, 0.0, 0, false, Some(&mut ascii)),
            1
        );
        assert_eq!(ascii.strings.len(), 1);
        assert_eq!(ascii.strings[0].text, "0.0fps");
        assert_eq!(ascii.strings[0].position, Float3::new(590.0, 470.0, 0.0));
        assert_eq!(ascii.strings[0].color, 0xff50_50ff);
        assert!(ascii.strings[0].small_font);
        assert_eq!(ascii.color, 0xffff_ffff);
        assert_eq!(owner_ref.counter.fps_frame_count, 1);

        ascii.strings.clear();
        owner_ref.display_mode = 14;
        assert_eq!(
            fps_counter_draw_callback(owner_ref, 0.0, 1, false, Some(&mut ascii)),
            1
        );
        assert!(ascii.strings.is_empty());
        assert_eq!(owner_ref.counter.fps_frame_count, 3);
        assert_eq!(
            fps_counter_draw_callback(owner_ref, 0.0, 0, false, None),
            1
        );

        let mut locks = [0i32; 7];
        delete_fps_counter(&mut chain, &mut owner, &mut locks);
        assert!(owner.is_none());
        assert!(chain.draw_list().is_empty());
        assert_eq!(locks[0], 0);
        // Deleting an already cleared owner is a no-op.
        delete_fps_counter(&mut chain, &mut owner, &mut locks);
    }

    #[test]
    fn screenshot_take_validates_format_stages_bmp_and_worker_writes() {
        let root = temp_root("shot");
        let path = root.join("shot.bmp");
        let mut rgba = vec![0u8; SNAPSHOT_WIDTH as usize * SNAPSHOT_HEIGHT as usize * 4];
        // Top-left screen pixel is red; bottom-left is blue. BMP rows are
        // bottom-up, so the first BGR triad is blue (255,0,0 bytes).
        rgba[0..4].copy_from_slice(&[255, 0, 0, 255]);
        let bottom = ((SNAPSHOT_HEIGHT - 1) * SNAPSHOT_WIDTH * 4) as usize;
        rgba[bottom..bottom + 4].copy_from_slice(&[0, 0, 255, 255]);
        let mut pending = ScreenshotPending::default();
        assert_eq!(
            main_take_screenshot(&mut pending, &rgba, MAIN_D3D_FORMAT_X8R8G8B8, &path),
            ScreenshotOutcome::Pending
        );
        assert!(pending.pending);
        assert_eq!(pending.filename.as_deref(), Some(path.as_path()));
        assert_eq!(pending.file_header.len(), 14);
        assert_eq!(pending.bitmap_info.len(), 40);
        assert_eq!(pending.pixels.len(), SNAPSHOT_PIXEL_BYTES);
        assert_eq!(&pending.file_header[0..2], b"BM");
        let size = u32::from_le_bytes([
            pending.file_header[2],
            pending.file_header[3],
            pending.file_header[4],
            pending.file_header[5],
        ]);
        assert_eq!(size as usize, 54 + SNAPSHOT_PIXEL_BYTES);
        assert_eq!(&pending.bitmap_info[0..4], &40u32.to_le_bytes());
        assert_eq!(&pending.bitmap_info[4..8], &640i32.to_le_bytes());
        assert_eq!(&pending.bitmap_info[8..12], &480i32.to_le_bytes());
        assert_eq!(&pending.pixels[0..3], &[255, 0, 0]);
        // The bottom-up file's final row is the top screen row; its first
        // pixel (top-left) is the red source pixel.
        let top_row = (SNAPSHOT_HEIGHT as usize - 1) * SNAPSHOT_WIDTH as usize * 3;
        assert_eq!(&pending.pixels[top_row..top_row + 3], &[0, 0, 255]);

        assert!(main_screenshot_worker(&mut pending));
        assert!(!pending.pending);
        assert!(pending.filename.is_none());
        assert!(pending.file_header.is_empty());
        assert!(pending.bitmap_info.is_empty());
        assert!(pending.pixels.is_empty());
        let written = fs::read(&path).expect("bmp written");
        assert_eq!(written.len(), 54 + SNAPSHOT_PIXEL_BYTES);
        assert_eq!(&written[0..2], b"BM");
        assert_eq!(&written[14..18], &40u32.to_le_bytes());

        let mut unsupported = ScreenshotPending::default();
        let unsupported_outcome = main_take_screenshot(
            &mut unsupported,
            &rgba,
            MAIN_D3D_FORMAT_R5G6B5,
            &path,
        );
        assert_eq!(unsupported_outcome, ScreenshotOutcome::Unsupported16Bit);
        assert_eq!(unsupported_outcome.return_code(), 0);
        assert!(!unsupported.pending);
        assert_eq!(unsupported.file_header.len(), 14);
        assert!(unsupported.pixels.is_empty());

        let mut unknown = ScreenshotPending::default();
        let unknown_outcome = main_take_screenshot(&mut unknown, &rgba, 0x99, &path);
        assert_eq!(unknown_outcome, ScreenshotOutcome::UnexpectedFormat);
        assert_eq!(unknown_outcome.return_code(), 1);
        assert!(!unknown.pending);

        let mut short = ScreenshotPending::default();
        let short_outcome =
            main_take_screenshot(&mut short, &[], MAIN_D3D_FORMAT_X8R8G8B8, &path);
        assert_eq!(short_outcome, ScreenshotOutcome::AllocationError);
        assert!(!short.pending);
        assert_eq!(short_outcome.return_code(), 0);

        // Worker with no staged filename retires pending without I/O.
        let mut empty = ScreenshotPending {
            pending: true,
            ..ScreenshotPending::default()
        };
        assert!(!main_screenshot_worker(&mut empty));
        assert!(!empty.pending);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn system_parameters_capture_disable_and_restore() {
        let mut params = SystemParameters::default();
        main_initialize_system_parameters(&mut params, (true, false, true), 10_000_000, 123);
        assert!(params.screen_save_active);
        assert!(!params.low_power_active);
        assert!(params.power_off_active);
        assert!(params.disabled);
        assert_eq!(params.performance_frequency, 10_000_000);
        assert_eq!(params.performance_start, 123);
        let restored = main_restore_system_parameters(&mut params);
        assert_eq!(restored, (true, false, true));
        assert!(!params.disabled);
        assert!(params.ime_enabled);
    }

    #[test]
    fn game_window_creation_messages_and_activation() {
        let created = create_game_window(true, 19, 8, 4, true);
        assert_eq!(created.result, 0);
        assert_eq!(created.window.width, 656);
        assert_eq!(created.window.height, 4 * 2 + 19 + 480);
        assert!(created.window.window_active);
        assert!(!created.window.window_inactive);
        assert!(created.window.windowed);
        assert!(created.minimize_sent && created.restore_sent);
        assert_eq!(created.sleep_ms, 16);
        let failed = create_game_window(false, 19, 8, 4, false);
        assert_eq!(failed.result, 1);
        assert_eq!((failed.window.width, failed.window.height), (640, 480));
        assert!(!failed.minimize_sent && !failed.restore_sent);
        assert_eq!(failed.sleep_ms, 0);

        let mut window = created.window;
        let mut flags = 0u32;
        let message = window_proc(&mut window, &mut flags, WM_LBUTTONDOWN, 0, false);
        assert_eq!(message, WindowProcResult::default());
        assert_eq!(window.foreground_activations, 1);
        assert!(window.window_active);

        window.cursor_visible = true;
        let close = window_proc(&mut window, &mut flags, WM_CLOSE, 0, false);
        assert_eq!(close.result, 1);
        assert_eq!(flags & MAIN_FLAG_CLOSE_REQUESTED, MAIN_FLAG_CLOSE_REQUESTED);
        assert!(window.cursor_visible);

        window.windowed = false;
        window.window_inactive = false;
        let cursor = window_proc(&mut window, &mut flags, WM_SETCURSOR, 0, false);
        assert_eq!(cursor.result, 1);
        assert!(!window.cursor_visible);
        window.window_inactive = true;
        window_proc(&mut window, &mut flags, WM_SETCURSOR, 0, false);
        assert!(window.cursor_visible);
        window.windowed = true;
        window.window_inactive = false;
        window_proc(&mut window, &mut flags, WM_SETCURSOR, 0, false);
        assert!(window.cursor_visible);

        window_proc(&mut window, &mut flags, WM_ACTIVATEAPP, 0, false);
        assert!(window.window_inactive);
        assert!(!window.window_active);
        window_proc(&mut window, &mut flags, WM_ACTIVATEAPP, 1, false);
        assert!(!window.window_inactive);
        assert!(window.window_active);
        assert_eq!(
            window_proc(&mut window, &mut flags, WM_ERASEBKGND, 0, false).result,
            1
        );
        assert_eq!(
            window_proc(&mut window, &mut flags, 0x1234, 0, false).result,
            0
        );
        assert!(!window_proc(&mut window, &mut flags, MM_MOM_DONE, 0, false).unprepare_midi_header);
        assert!(window_proc(&mut window, &mut flags, MM_MOM_DONE, 0, true).unprepare_midi_header);
    }

    #[test]
    fn timestamp_qpc_fallback_and_unlocked_clamp_difference() {
        let mut qpc = ClockState {
            performance_frequency: 2_000_000,
            performance_start: 100,
            time_origin: 0.0,
        };
        assert_eq!(qpc.get_timestamp(2_000_100), 1.0);
        // Moving the counter backwards clamps the origin to the new time.
        assert_eq!(qpc.get_timestamp(100), 0.0);
        assert_eq!(qpc.time_origin, 0.0);
        assert_eq!(qpc.timestamp_unlocked(2_000_100), 1.0);

        let mut fallback = ClockState::default();
        assert_eq!(fallback.get_timestamp(2500), 2.5);
        assert_eq!(fallback.timestamp_unlocked(2500), 2.5);
        // Locked fallback compares origin (seconds) against milliseconds,
        // whereas the unlocked body clamps after converting to seconds.
        let mut locked = ClockState {
            time_origin: 2.0,
            ..ClockState::default()
        };
        assert_eq!(locked.get_timestamp(1500), -0.5);
        assert_eq!(locked.time_origin, 2.0);
        let mut unlocked = ClockState {
            time_origin: 2.0,
            ..ClockState::default()
        };
        assert_eq!(unlocked.timestamp_unlocked(1500), 0.0);
        assert_eq!(unlocked.time_origin, 1.5);
    }

    #[test]
    fn render_schedule_sleep_calc_stop_frameskip_and_redraw() {
        let mut state = RenderState {
            frames_since_redraw: -4,
            ..RenderState::default()
        };
        let sleep = render_frame(&mut state, 0.0, 0, 1, 0.0);
        assert_eq!(sleep.result, MAIN_RENDER_KEEP_RUNNING);
        assert!(sleep.slept);
        assert!(!sleep.entered_frame);

        let mut drew = RenderStep::default();
        for tick in 1..=5 {
            let timestamp = tick as f64 / 60.0;
            drew = render_frame(&mut state, timestamp, 0, 1, timestamp + 0.002);
            if tick < 5 {
                assert!(!drew.drew_frame);
            }
        }
        assert!(drew.did_calc);
        assert!(drew.drew_frame);
        assert!(drew.should_present);
        assert_eq!(state.frames_since_redraw, 0);
        assert!((state.last_frame_duration - 0.002).abs() < 1e-9);

        let skip = render_frame(&mut state, 6.0 / 60.0, 1, 1, 6.0 / 60.0 + 0.001);
        assert!(!skip.drew_frame);
        assert_eq!(state.frames_since_redraw, 1);
        let second = render_frame(&mut state, 7.0 / 60.0, 1, 1, 7.0 / 60.0 + 0.001);
        assert!(second.drew_frame);
        assert_eq!(state.frames_since_redraw, 0);

        state.last_frame_time = 0.0;
        state.last_timestamp = 0.0;
        let exit = render_frame(&mut state, 8.0 / 60.0, 0, 0, 0.0);
        assert_eq!(exit.result, MAIN_RENDER_EXIT);
        assert!(exit.stopped_worker);
        state.last_frame_time = 0.0;
        state.last_timestamp = 0.0;
        let restart = render_frame(&mut state, 9.0 / 60.0, 0, -1, 0.0);
        assert_eq!(restart.result, MAIN_RENDER_RESTART);
        assert!(restart.stopped_worker);
        // Clock went backwards: reset lastFrameTime to the current time, so
        // the strictly-greater check sleeps for this frame.
        state.last_timestamp = 10.0;
        let reset = render_frame(&mut state, 2.0, 0, 1, 2.0);
        assert!(reset.slept);
        assert_eq!(state.last_frame_time, 2.0);
    }

    #[test]
    fn running_instance_shutdown_checks_and_config_dialog() {
        let mut flags = MAIN_FLAG_NO_STARTUP_TITLE | 0x200;
        let uses = check_for_running_game_instance(
            false,
            true,
            Some("C:\\games\\th10.exe"),
            "C:\\games\\th10.exe",
            &mut flags,
            |_| true,
            |_| None,
        );
        assert_eq!(uses, Ok(false));
        assert_eq!(flags & MAIN_FLAG_NO_STARTUP_TITLE, 0);
        assert_eq!(flags & 0x200, 0x200);

        // A non-null title clears flag 0x40 even when the file is missing.
        let mut missing_flags = MAIN_FLAG_NO_STARTUP_TITLE;
        assert_eq!(
            check_for_running_game_instance(
                false,
                true,
                Some("missing.exe"),
                "module.exe",
                &mut missing_flags,
                |_| false,
                |_| None,
            ),
            Ok(false)
        );
        assert_eq!(missing_flags & MAIN_FLAG_NO_STARTUP_TITLE, 0);

        let mut none_flags = 0u32;
        assert_eq!(
            check_for_running_game_instance(
                false,
                true,
                None,
                "module.exe",
                &mut none_flags,
                |_| false,
                |_| None,
            ),
            Ok(false)
        );
        assert_eq!(none_flags & MAIN_FLAG_NO_STARTUP_TITLE, MAIN_FLAG_NO_STARTUP_TITLE);

        let mut lnk_flags = 0u32;
        let seen = RefCell::new(Vec::new());
        let uses = check_for_running_game_instance(
            false,
            true,
            Some("start.lnk"),
            "target.exe",
            &mut lnk_flags,
            |_| true,
            |current| {
                seen.borrow_mut().push(current.to_owned());
                match current {
                    "start.lnk" => Some("alias.lnk".to_owned()),
                    "alias.lnk" => Some("target.exe".to_owned()),
                    _ => None,
                }
            },
        );
        assert_eq!(uses, Ok(false));
        assert_eq!(*seen.borrow(), vec!["start.lnk", "alias.lnk"]);

        let mut other_flags = 0u32;
        let uses = check_for_running_game_instance(
            false,
            true,
            Some("C:\\other\\th10.exe"),
            "C:\\games\\th10.exe",
            &mut other_flags,
            |_| true,
            |_| None,
        );
        assert_eq!(uses, Ok(true));

        let mut already_flags = 0u32;
        assert_eq!(
            check_for_running_game_instance(
                true,
                false,
                Some("x.lnk"),
                "module.exe",
                &mut already_flags,
                |_| true,
                |_| None,
            ),
            Err(RunningInstanceError::AlreadyRunning)
        );
        assert_eq!(already_flags, 0);
        assert_eq!(
            check_for_running_game_instance(
                false,
                false,
                None,
                "module.exe",
                &mut none_flags,
                |_| false,
                |_| None,
            ),
            Err(RunningInstanceError::MutexCreationFailed)
        );
        assert_eq!(resolve_shortcut("anything.lnk"), None);
        let lnk_root = temp_root("lnk");
        let lnk_path = lnk_root.join("link.lnk");
        let local = b"C:\\Games\\th10.exe\0";
        let suffix = b"\0";
        let header_size = 0x24usize;
        let info_size = header_size + local.len() + suffix.len();
        let mut lnk = vec![0u8; 0x4C + info_size];
        lnk[0..4].copy_from_slice(&0x4Cu32.to_le_bytes());
        lnk[0x14..0x18].copy_from_slice(&0x2u32.to_le_bytes());
        let info = 0x4Cusize;
        lnk[info..info + 4].copy_from_slice(&(info_size as u32).to_le_bytes());
        lnk[info + 4..info + 8].copy_from_slice(&(header_size as u32).to_le_bytes());
        lnk[info + 8..info + 12].copy_from_slice(&1u32.to_le_bytes());
        lnk[info + 0x10..info + 0x14]
            .copy_from_slice(&(header_size as u32).to_le_bytes());
        lnk[info + 0x18..info + 0x1C]
            .copy_from_slice(&((header_size + local.len()) as u32).to_le_bytes());
        lnk[info + header_size..info + header_size + local.len()].copy_from_slice(local);
        lnk[info + header_size + local.len()..].copy_from_slice(suffix);
        assert_eq!(
            resolve_shell_link_bytes(&lnk),
            Some("C:\\Games\\th10.exe".to_owned())
        );
        fs::write(&lnk_path, &lnk).expect("write lnk");
        assert_eq!(
            resolve_shortcut(lnk_path.to_str().expect("utf8 lnk path")),
            Some("C:\\Games\\th10.exe".to_owned())
        );
        let _ = fs::remove_dir_all(&lnk_root);

        let mut options = 0u32;
        let init = main_configuration_dialog_proc(WM_INITDIALOG, 0, false, &mut options);
        assert_eq!(init.return_value, 0);
        assert_eq!(init.checked_control, Some((202, true)));
        assert!(init.end_dialog.is_none());
        let yes = main_configuration_dialog_proc(WM_COMMAND, 201, true, &mut options);
        assert_eq!(yes.return_value, 0);
        assert_eq!(yes.end_dialog, Some(IDYES));
        assert_eq!(options & 0x100, 0x100);
        let no = main_configuration_dialog_proc(WM_COMMAND, 203, false, &mut options);
        assert_eq!(no.end_dialog, Some(IDNO));
        assert_eq!(options & 0x100, 0);
        let none = main_configuration_dialog_proc(WM_COMMAND, 999, true, &mut options);
        assert!(none.end_dialog.is_none());
        let other = main_configuration_dialog_proc(0xFFFF, 0, false, &mut options);
        assert_eq!(other.return_value, 0);
        assert!(other.end_dialog.is_none());
    }

    #[test]
    fn executable_checksum_sums_completed_dwords_except_last() {
        let bytes = [
            1u8, 0, 0, 0, // 1
            2, 0, 0, 0, // +2 = 3 (last complete dword skipped)
            0xff, 0xff, 0xff, 0xff, // trailing bytes are ignored
        ];
        assert_eq!(calc_executable_checksum(&bytes), (3, 12));
        // Three complete dwords: first two summed, third skipped even if more
        // trailing bytes follow.
        let longer = [
            1u8, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 9, 9,
        ];
        assert_eq!(calc_executable_checksum(&longer), (3, 14));
        assert_eq!(calc_executable_checksum(&[]), (0, 0));
        assert_eq!(calc_executable_checksum(&[1, 2, 3]), (0, 3));
    }

    #[test]
    fn render_state_defaults_and_d3d_interface_result() {
        let defaults = reset_render_state();
        assert_eq!(defaults.render_states.len(), 19);
        assert_eq!(defaults.texture_stage_states.len(), 8);
        assert_eq!(defaults.sampler_states.len(), 6);
        assert_eq!(defaults.render_states[0], (0x07, 1));
        assert_eq!(defaults.render_states[12].0, 0x26);
        assert_eq!(defaults.render_states[12].1, 1.0f32.to_bits());
        assert_eq!(defaults.render_states[15], (0x22, 0xffa0_a0a0));
        assert_eq!(defaults.render_states[16].0, 0x24);
        assert_eq!(defaults.render_states[16].1, 1000.0f32.to_bits());
        assert_eq!(defaults.render_states[17].0, 0x25);
        assert_eq!(defaults.render_states[17].1, 5000.0f32.to_bits());
        assert_eq!(defaults.render_states[18], (0xa1, 0));
        assert_eq!(defaults.texture_stage_states[7], (0x0b, 0));
        assert_eq!(defaults.sampler_states[5], (0x02, 1));
        assert_eq!(defaults.current_blend_mode, 3);
        assert_eq!(defaults.current_color_operation, 0xff);
        assert_eq!(defaults.current_vertex_shader, 0xff);
        assert_eq!(defaults.current_texture, None);
        assert_eq!(defaults.current_camera_mode, 0xff);
        assert_eq!(init_d3d_interface(true), Ok(()));
        assert!(init_d3d_interface(false).is_err());
    }

    #[test]
    fn d3d_init_fullscreen_hardware_software_reference_and_retries() {
        let hardware =
            init_d3d_rendering(&D3DRenderInitConfig::default()).expect("hardware init");
        assert_eq!(hardware.path, DevicePath::Hardware);
        assert_eq!(hardware.format, MAIN_D3D_FORMAT_X8R8G8B8);
        assert_eq!(hardware.color_mode, 0);
        assert!(!hardware.windowed);
        assert_eq!(hardware.refresh_rate, 60);
        assert_eq!(hardware.interval, MAIN_D3D_PRESENT_INTERVAL_ONE);
        assert_eq!(hardware.swap_effect, MAIN_D3D_SWAP_DISCARD);
        assert_eq!(
            hardware.flags,
            MAIN_FLAG_LOCKABLE_BACKBUFFER
                | MAIN_FLAG_HARDWARE_VERTEX_PROCESSING
                | MAIN_FLAG_32BIT_TEXTURES
        );
        assert!(hardware.could_set_refresh_rate);
        assert_eq!(hardware.present_flags, MAIN_D3D_PRESENT_LOCKABLE_BACKBUFFER);
        assert_eq!(hardware.auto_depth_stencil_format, MAIN_D3D_FORMAT_D16);
        assert_eq!(hardware.render_state.render_states.len(), 19);
        assert_eq!(hardware.screen_color.present.clear_calls, 2);
        assert_eq!(hardware.screen_color.present.present_calls, 2);
        assert_eq!(
            hardware.screen_color.present.last_clear_color,
            0xff00_0000
        );
        assert!(!hardware.window_closing);
        assert_eq!(hardware.last_render_time, 0.0);
        assert_ne!(hardware.view_matrix, Matrix::identity());
        assert_ne!(hardware.projection_matrix, Matrix::identity());
        assert!(hardware.logs.contains(&"hardware vertex processing"));

        let mut fallback_config = D3DRenderInitConfig {
            color_mode: -1,
            ..D3DRenderInitConfig::default()
        };
        let fallback = init_d3d_rendering(&fallback_config).expect("id fallback");
        assert_eq!(fallback.color_mode, 0);
        assert!(fallback.logs.contains(&"32-bit mode fallback"));

        fallback_config.options = 1;
        fallback_config.texture_format_supported = false;
        let forced = init_d3d_rendering(&fallback_config).expect("option 1");
        assert_eq!(forced.format, MAIN_D3D_FORMAT_R5G6B5);
        assert_eq!(forced.color_mode, 1);
        assert_eq!(forced.options, 1);
        assert_eq!(
            forced.flags,
            MAIN_FLAG_LOCKABLE_BACKBUFFER | MAIN_FLAG_HARDWARE_VERTEX_PROCESSING
        );
        assert!(!forced.texture_format_retry_forced);

        let windowed = init_d3d_rendering(&D3DRenderInitConfig {
            windowed: true,
            display_format: MAIN_D3D_FORMAT_R5G6B5,
            ..D3DRenderInitConfig::default()
        })
        .expect("windowed");
        assert_eq!(windowed.path, DevicePath::Hardware);
        assert_eq!(windowed.format, MAIN_D3D_FORMAT_R5G6B5);
        assert!(windowed.windowed);
        assert_eq!(windowed.refresh_rate, 0);
        assert_eq!(windowed.interval, 0);
        assert_eq!(windowed.swap_effect, MAIN_D3D_SWAP_DISCARD);

        let immediate = init_d3d_rendering(&D3DRenderInitConfig {
            uses_relative_path: true,
            ..D3DRenderInitConfig::default()
        })
        .expect("relative path immediate");
        assert!(immediate.disable_vsync);
        assert_eq!(immediate.interval, MAIN_D3D_PRESENT_INTERVAL_IMMEDIATE);
        assert_eq!(immediate.refresh_rate, 0);
        assert_eq!(immediate.swap_effect, MAIN_D3D_SWAP_DISCARD);

        let software = init_d3d_rendering(&D3DRenderInitConfig {
            hardware_available: false,
            software_available: true,
            ..D3DRenderInitConfig::default()
        })
        .expect("software");
        assert_eq!(software.path, DevicePath::Software);
        // Target clears the hardware flag but still runs the texture check
        // because usingHardwareRenderer remains true on HAL software.
        assert_eq!(software.flags & MAIN_FLAG_HARDWARE_VERTEX_PROCESSING, 0);
        assert_eq!(software.flags & MAIN_FLAG_32BIT_TEXTURES, MAIN_FLAG_32BIT_TEXTURES);

        let reference = init_d3d_rendering(&D3DRenderInitConfig {
            hardware_available: false,
            software_available: false,
            reference_available: true,
            disable_vsync: true,
            ..D3DRenderInitConfig::default()
        })
        .expect("reference");
        assert_eq!(reference.path, DevicePath::Reference);
        assert_eq!(reference.flags & MAIN_FLAG_HARDWARE_VERTEX_PROCESSING, 0);
        assert_eq!(reference.flags & MAIN_FLAG_32BIT_TEXTURES, 0);

        let unsupported = init_d3d_rendering(&D3DRenderInitConfig {
            texture_format_supported: false,
            texture_operation_supported: false,
            max_texture_size: 0x100,
            ..D3DRenderInitConfig::default()
        })
        .expect("texture retry");
        assert!(unsupported.texture_format_retry_forced);
        assert_eq!(unsupported.options & 1, 1);
        assert_eq!(unsupported.flags & MAIN_FLAG_32BIT_TEXTURES, 0);
        assert!(unsupported.logs.contains(&"texture operation unsupported"));
        assert!(unsupported.logs.contains(&"texture size at most 256"));

        // Immediate presentation on a failed reference attempt retries once
        // with interval one and SWAP_COPY, then reports fatal failure.
        let failed = init_d3d_rendering(&D3DRenderInitConfig {
            uses_relative_path: true,
            options: 2,
            hardware_available: false,
            software_available: false,
            reference_available: false,
            ..D3DRenderInitConfig::default()
        })
        .expect_err("fatal D3D failure");
        assert_eq!(failed.message, "D3D device creation failed");
        assert!(failed.released_interface);
        assert!(failed.logs.contains(&"immediate present failed; retry copy"));
        assert!(failed.logs.contains(&"D3D device creation failed"));
    }

    #[test]
    fn gameplay_viewport_camera_matrices_and_fog_cache() {
        let mut viewport = MainViewportState::default();
        viewport.configure_camera(2.5, -1.5);
        assert_eq!(viewport.vertex_buffer_flushes, 1);
        assert_eq!((viewport.screen_shake_x, viewport.screen_shake_y), (2.5, -1.5));
        assert_ne!(viewport.view_matrix, Matrix::identity());
        assert_ne!(viewport.projection_matrix, Matrix::identity());
        // Perspective x_scale = cot(pi/20) / (640/480).
        let expected_y_scale = crate::core::fmath::cos_f(3.1415927f32 / 20.0)
            / crate::core::fmath::sin_f(3.1415927f32 / 20.0);
        assert!((viewport.projection_matrix.values[0] - expected_y_scale / (4.0 / 3.0)).abs() < 1e-4);
        assert!((viewport.projection_matrix.values[5] - expected_y_scale).abs() < 1e-4);
        assert_eq!(viewport.projection_matrix.values[11], 1.0);

        viewport.configure_gameplay_viewport(1, -3.0, 4.0);
        assert_eq!(viewport.configured_index, 1);
        assert_eq!(viewport.vertex_buffer_flushes, 2);
        assert_eq!((viewport.screen_shake_x, viewport.screen_shake_y), (-3.0, 4.0));

        let mut fog = 0u32;
        assert!(!viewport.disable_supervisor_fog(&mut fog));
        assert_eq!(viewport.vertex_buffer_flushes, 2);
        fog = 0xff;
        assert!(viewport.disable_supervisor_fog(&mut fog));
        assert_eq!(fog, 0);
        assert_eq!(viewport.vertex_buffer_flushes, 3);
        assert!(!viewport.disable_supervisor_fog(&mut fog));
        assert_eq!(viewport.vertex_buffer_flushes, 3);
    }

    #[test]
    fn clear_present_twice_and_screen_color_state() {
        let mut present = PresentState::default();
        main_clear_present_twice(&mut present, 0x1122_3344, false);
        assert_eq!(present.clear_calls, 2);
        assert_eq!(present.present_calls, 2);
        assert_eq!(present.reset_calls, 0);
        assert_eq!(present.last_clear_color, 0x1122_3344);
        main_clear_present_twice(&mut present, 0x5566_7788, true);
        assert_eq!(present.clear_calls, 4);
        assert_eq!(present.present_calls, 4);
        assert_eq!(present.reset_calls, 2);
        assert_eq!(present.last_clear_color, 0x5566_7788);

        let mut state = ScreenColorState {
            viewport: Rect::new(3.0, 4.0, 5.0, 6.0),
            viewport_min_z: 0.5,
            viewport_max_z: 0.75,
            flushed_vertex_buffer: false,
            present: PresentState::default(),
        };
        main_set_screen_color(&mut state, 0xff00_0000, true, true);
        assert_eq!(state.viewport, Rect::new(0.0, 0.0, 640.0, 480.0));
        assert_eq!(state.viewport_min_z, 0.0);
        assert_eq!(state.viewport_max_z, 1.0);
        assert!(state.flushed_vertex_buffer);
        assert_eq!(state.present.clear_calls, 2);
        assert_eq!(state.present.present_calls, 2);
        assert_eq!(state.present.reset_calls, 2);
        assert_eq!(state.present.last_clear_color, 0xff00_0000);
    }

    #[test]
    fn anm_surface_release_capture_service_and_present_search() {
        let mut surfaces = [None; 32];
        surfaces[0] = Some(10);
        surfaces[31] = Some(20);
        assert_eq!(main_release_anm_surfaces(&mut surfaces), 2);
        assert!(surfaces.iter().all(Option::is_none));
        assert_eq!(main_release_anm_surfaces(&mut surfaces), 0);

        let mut request = AnmCaptureRequest {
            surface_index: 3,
            anm_index: 8,
            texture_source_x: 1,
            texture_source_y: 2,
            texture_source_width: 3,
            texture_source_height: 4,
            texture_destination_x: 5,
            texture_destination_y: 6,
            texture_destination_width: 7,
            texture_destination_height: 8,
            texture_index: 9,
            surface_source_x: 10,
            surface_source_y: 11,
            surface_source_width: 12,
            surface_source_height: 13,
            surface_destination_x: 14,
            surface_destination_y: 15,
            surface_destination_width: 16,
            surface_destination_height: 17,
        };
        let mut capture = RecordingCapture::default();
        main_service_anm_screenshots(&mut request, &mut capture);
        assert_eq!(request.anm_index, -1);
        assert_eq!(request.surface_index, -1);
        assert_eq!(
            capture.events,
            vec![
                "texture:8:9:1,2,3,4:5,6,7,8".to_owned(),
                "surface:3:10,11,12,13:14,15,16,17".to_owned()
            ]
        );
        capture.events.clear();
        main_service_anm_screenshots(&mut request, &mut capture);
        assert!(capture.events.is_empty());

        let root = temp_root("present");
        let snapshot_dir = root.join("snapshot");
        fs::create_dir_all(&snapshot_dir).expect("snapshot dir");
        fs::write(snapshot_dir.join("th000.bmp"), b"x").expect("th000");
        fs::write(snapshot_dir.join("th001.bmp"), b"x").expect("th001");
        assert_eq!(
            next_snapshot_path(&root),
            Some(snapshot_dir.join("th002.bmp"))
        );

        let mut surfaces = [Some(1); 32];
        let mut request = AnmCaptureRequest {
            anm_index: 2,
            ..AnmCaptureRequest::default()
        };
        let mut capture = RecordingCapture::default();
        let mut shot_path = None;
        let effects = game_window_present(
            true,
            true,
            &mut surfaces,
            &mut request,
            &mut capture,
            &root,
            &mut |path| {
                shot_path = Some(path.to_path_buf());
                ScreenshotOutcome::Pending
            },
        );
        assert_eq!(effects.released_surfaces, 32);
        assert!(effects.device_reset_attempted);
        assert!(effects.reset_render_state);
        assert_eq!(effects.screen_transition_countdown, 2);
        assert!(effects.serviced_screenshots);
        assert_eq!(
            effects.snapshot_path,
            Some(snapshot_dir.join("th002.bmp"))
        );
        assert_eq!(effects.screenshot_outcome, Some(ScreenshotOutcome::Pending));
        assert_eq!(shot_path, effects.snapshot_path);
        assert_eq!(request.anm_index, -1);
        assert_eq!(capture.events.len(), 1);
        assert!(surfaces.iter().all(Option::is_none));

        let no_effect = game_window_present(
            false,
            false,
            &mut surfaces,
            &mut request,
            &mut capture,
            &root,
            &mut |_| ScreenshotOutcome::Pending,
        );
        assert_eq!(no_effect.released_surfaces, 0);
        assert!(!no_effect.device_reset_attempted);
        assert!(no_effect.snapshot_path.is_none());
        assert!(no_effect.screenshot_outcome.is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn configuration_load_valid_invalid_missing_and_write_failure() {
        let root = temp_root("cfg");
        let path = root.join("th10.cfg");
        let mut config = Config::default();
        let mut disable_vsync = true;
        let missing = main_load_configuration(&path, &mut config, &mut disable_vsync);
        assert_eq!(missing.result, 0);
        assert!(missing.wrote);
        assert!(!disable_vsync);
        assert_eq!(config, Config::reset_defaults());
        assert!(missing.logs.contains(&"config missing; defaults restored"));

        let mut custom = Config::reset_defaults();
        custom.windowed = 1;
        custom.options = 0x100 | 0x20 | 0x2 | 0x4;
        custom.bgm_volume = 55;
        fs::write(&path, custom.to_bytes()).expect("write custom config");
        let loaded = main_load_configuration(&path, &mut config, &mut disable_vsync);
        assert_eq!(loaded.result, 0);
        assert!(loaded.wrote);
        assert!(disable_vsync);
        assert_eq!(config, custom);
        assert_eq!(
            loaded.logs,
            vec![
                "option 004",
                "windowed mode",
                "option 002",
                "option 020"
            ]
        );
        assert_eq!(fs::read(&path).expect("read back"), custom.to_bytes());

        let mut invalid = custom.to_bytes();
        invalid[0x1d] = 9;
        fs::write(&path, invalid).expect("write invalid");
        let fallback = main_load_configuration(&path, &mut config, &mut disable_vsync);
        assert_eq!(fallback.result, 0);
        assert_eq!(config, Config::reset_defaults());
        assert!(!disable_vsync);
        assert!(fallback.logs.contains(&"invalid config; defaults restored"));
        assert_eq!(
            fs::read(&path).expect("read rewritten defaults"),
            Config::reset_defaults().to_bytes()
        );

        let bad_path = root.join("missing-dir").join("th10.cfg");
        let failed = main_load_configuration(&bad_path, &mut config, &mut disable_vsync);
        assert_eq!(failed.result, -1);
        assert!(!failed.wrote);
        assert!(failed.logs.contains(&"config write error"));
        assert!(failed.logs.contains(&"config write advice"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn supervisor_on_update_chain_registration_locks_and_mode_thread() {
        let mut supervisor = Supervisor::new();
        supervisor.current_mode = 7;
        supervisor.next_mode = 7;
        supervisor.flags = 0x80;
        assert_eq!(
            main_on_update(&mut supervisor, false, 0, true, 0),
            4
        );
        assert_eq!(supervisor.next_mode, MODE_QUIT);

        let mut preload = Supervisor::new();
        preload.flags = 0x80;
        assert_eq!(main_on_update(&mut preload, false, 1, true, 0), 4);
        assert_eq!(preload.next_mode, MODE_QUIT);

        let mut gate = Supervisor::new();
        gate.next_mode = 4;
        gate.update_gate = 1;
        assert_eq!(main_on_update(&mut gate, true, 0, true, 0), 1);
        assert_eq!(gate.next_mode, 4);
        gate.update_gate = 2;
        assert_eq!(main_on_update(&mut gate, true, 0, true, 0), 4);
        gate.update_gate = 0;
        assert_eq!(main_on_update(&mut gate, true, 0, true, 0), 1);
        assert_eq!(gate.current_mode, 4);

        let mut chain = Chain::new();
        let mut supervisor = Supervisor::new();
        supervisor.current_mode = 99;
        supervisor.next_mode = 99;
        supervisor.unknown_398 = 7;
        let registration = main_register_chain(&mut chain, &mut supervisor);
        assert_eq!(registration.result, 0);
        assert_eq!(supervisor.current_mode, -2);
        assert_eq!(supervisor.next_mode, 0);
        assert_eq!(supervisor.unknown_398, 0);
        assert_eq!(chain.calc_list().len(), 1);
        assert_eq!(chain.calc_list()[0].prio, 1);
        assert_eq!(chain.calc_list()[0].flags, 3);
        assert_eq!(registration.ids.calc, Some(chain.calc_list()[0].id));
        let draw: Vec<(i32, u32)> = chain
            .draw_list()
            .iter()
            .map(|elem| (elem.prio, elem.flags))
            .collect();
        assert_eq!(draw, vec![(1, 3), (40, 3), (50, 3)]);
        assert_eq!(
            registration.ids.draw_early,
            Some(chain.draw_list()[0].id)
        );
        assert_eq!(
            registration.ids.draw_late,
            Some(chain.draw_list()[1].id)
        );
        assert_eq!(
            registration.ids.draw_final,
            Some(chain.draw_list()[2].id)
        );

        let mut locks = [1, 2, 3, 4, 5, 6, 7];
        main_leave_lock(&mut locks, 2);
        assert_eq!(locks, [1, 2, 2, 4, 5, 6, 7]);
        main_leave_lock(&mut locks, 99);
        assert_eq!(locks, [1, 2, 2, 4, 5, 6, 7]);

        fn test_mode_entry() -> i32 {
            42
        }
        let mut worker = ScriptViewerWorker::new();
        let mut locks = [0, 0, 0, 0, 0, 0, 3];
        assert_eq!(start_mode_thread(&mut locks, &mut worker, test_mode_entry), 0);
        assert_eq!(locks[6], 3);
        assert!(worker.running);
        assert!(!worker.stop_requested);
        assert!(worker.thread_id != 0);
        assert!(worker.entry_018.is_some());
        worker.stop();
        assert!(!worker.running);
    }

    #[test]
    fn release_mode_owners_and_release_game_order() {
        let mut owners = MainLifecycle::active();
        let released = release_mode_owners(&mut owners);
        assert_eq!(
            released,
            vec![
                "release_game_manager",
                "release_frontend",
                "release_startup_worker",
                "release_ending",
                "release_replay_manager"
            ]
        );
        assert!(release_mode_owners(&mut owners).is_empty());

        let mut lifecycle = MainLifecycle::active();
        let outcome = release_game(&mut lifecycle);
        assert_eq!(outcome.result, 0);
        assert_eq!(
            outcome.events,
            vec![
                "stop_scan_worker",
                "sound_data_load_state_2",
                "stop_mode_worker",
                "free_buffer764",
                "release_game_manager",
                "release_frontend",
                "release_startup_worker",
                "release_ending",
                "release_replay_manager",
                "delete_fps_counter",
                "release_vertex_buffer",
                "queue_dummy_bgm",
                "release_text_resources",
                "input0_call020",
                "input0_release",
                "input1_call020",
                "input1_release",
                "release_input_interface",
                "stop_timer",
                "delete_timer",
                "release_pbg_archive"
            ]
        );
        assert!(!lifecycle.scan_worker_running);
        assert!(!lifecycle.mode_worker_running);
        assert_eq!(lifecycle.sound_data_load_state, 2);
        assert!(lifecycle.dummy_bgm_queued);
        assert!(!lifecycle.buffer764);
        assert!(!lifecycle.game && !lifecycle.archive);

        let mut empty = MainLifecycle::default();
        let outcome = release_game(&mut empty);
        assert_eq!(outcome.result, 0);
        assert_eq!(
            outcome.events,
            vec![
                "stop_scan_worker",
                "sound_data_load_state_2",
                "stop_mode_worker",
                "queue_dummy_bgm"
            ]
        );
    }

    #[test]
    fn win_main_boot_device_loss_restart_and_shutdown_model() {
        let scenario = WinMainScenario {
            attempts: vec![WinMainAttempt {
                frames: vec![
                    WinMainFrame::Message,
                    WinMainFrame::DeviceStatusNoAction,
                    WinMainFrame::DeviceLost {
                        reset_succeeds: true,
                    },
                    WinMainFrame::DeviceReady {
                        render_result: MAIN_RENDER_KEEP_RUNNING,
                    },
                    WinMainFrame::DeviceReady {
                        render_result: MAIN_RENDER_EXIT,
                    },
                ],
                ..WinMainAttempt::default()
            }],
            ..WinMainScenario::default()
        };
        let outcome = win_main(&scenario);
        assert_eq!(outcome.returned, 0);
        assert_eq!(outcome.render_result, MAIN_RENDER_EXIT);
        assert_eq!(outcome.device_reset_countdown, 3);
        assert!(!outcome.device_needs_reset);
        assert_eq!(outcome.frames_since_redraw, -4);
        assert!(outcome.config_written);
        assert!(outcome.system_parameters_restored);
        assert!(outcome.allocation_registry_deleted);
        let events = &outcome.events;
        let pos = |name: &str| events.iter().position(|event| *event == name).expect(name);
        assert!(pos("release_anm_surfaces") < pos("device_reset"));
        assert!(pos("device_reset") < pos("reset_render_state"));
        assert!(pos("reset_render_state") < pos("release_game"));
        assert!(pos("release_game") < pos("delete_chain"));
        assert!(pos("delete_chain") < pos("drain_sound_queues"));
        assert!(pos("drain_sound_queues") < pos("request_sound_stop"));
        assert!(pos("flush_error_log") < pos("restore_system_parameters"));
        assert!(
            pos("restore_system_parameters") < pos("delete_allocation_registry")
        );

        // Early startup failure skips configuration and D3D setup.
        let stopped = win_main(&WinMainScenario {
            running_instance_result: -1,
            ..WinMainScenario::default()
        });
        assert!(stopped.events.contains(&"stop_early_running_instance"));
        assert!(!stopped.events.contains(&"create_chain"));
        assert!(!stopped.events.contains(&"release_game"));
        assert!(stopped.config_written);
        assert!(stopped.system_parameters_restored);

        // Dialog IDYES (6) selects fullscreen; IDNO selects windowed.
        let fullscreen = win_main(&WinMainScenario {
            config_options: 0x100,
            config_dialog_result: IDYES,
            ..WinMainScenario::default()
        });
        assert!(!fullscreen.windowed);
        assert!(fullscreen.events.contains(&"dialog_fullscreen"));
        let windowed = win_main(&WinMainScenario {
            config_options: 0x100,
            config_dialog_result: IDNO,
            ..WinMainScenario::default()
        });
        assert!(windowed.windowed);
        assert!(windowed.events.contains(&"dialog_windowed"));
        assert!(!windowed.events.contains(&"hide_cursor_disable_ime"));

        // A register-chain nonzero other than -1 becomes a restart, releasing
        // game resources and re-entering the restart label with a new attempt.
        let restarted = win_main(&WinMainScenario {
            attempts: vec![
                WinMainAttempt {
                    register_chain_result: 9,
                    ..WinMainAttempt::default()
                },
                WinMainAttempt::default(),
            ],
            ..WinMainScenario::default()
        });
        assert_eq!(restarted.restarts, 1);
        assert_eq!(restarted.render_result, MAIN_RENDER_EXIT);
        assert_eq!(
            restarted
                .events
                .iter()
                .filter(|event| **event == "create_chain")
                .count(),
            2
        );
        assert!(restarted.events.contains(&"reset_error_buffer"));
        assert!(restarted.events.contains(&"ime_enabled_for_restart"));

        // -1 stays MAIN_RENDER_ERROR and does not restart; init failure after
        // chain creation jumps to stop cleanup without ReleaseGame.
        let error = win_main(&WinMainScenario {
            attempts: vec![WinMainAttempt {
                register_chain_result: MAIN_RENDER_ERROR,
                ..WinMainAttempt::default()
            }],
            ..WinMainScenario::default()
        });
        assert_eq!(error.restarts, 0);
        assert_eq!(error.render_result, MAIN_RENDER_ERROR);
        let init_fail = win_main(&WinMainScenario {
            attempts: vec![WinMainAttempt {
                init_d3d_interface_ok: false,
                ..WinMainAttempt::default()
            }],
            ..WinMainScenario::default()
        });
        assert!(init_fail.events.contains(&"init_d3d_interface_failed"));
        assert!(!init_fail.events.contains(&"release_game"));
        assert!(init_fail.events.contains(&"request_sound_stop"));
        let checksum_failed = win_main(&WinMainScenario {
            checksum_result: -1,
            ..WinMainScenario::default()
        });
        assert!(checksum_failed.config_written);
        assert!(checksum_failed.events.contains(&"write_configuration"));
        assert_eq!(win_main_outcome(MAIN_RENDER_EXIT), WinMainExit::Success);
        assert_eq!(win_main_outcome(MAIN_RENDER_RESTART), WinMainExit::Restart);
        assert_eq!(win_main_outcome(MAIN_RENDER_ERROR), WinMainExit::Error);
    }
}
