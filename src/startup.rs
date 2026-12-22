//! Neutral start-up and game-folder helpers.

use std::fs;
use std::path::{Path, PathBuf};

pub fn version_line() -> String {
    let version = option_env!("TH10_VERSION")
        .filter(|value| !value.is_empty())
        .unwrap_or(env!("CARGO_PKG_VERSION"));
    match option_env!("TH10_BUILD_REVISION") {
        Some(revision) if !revision.is_empty() && revision != "unknown" => {
            format!("{version} (commit {revision})")
        }
        _ => version.to_owned(),
    }
}

/// A game folder holds `th10.dat` (any letter case).
pub fn is_game_dir(dir: &Path) -> bool {
    crate::sources::find_file(dir, "th10.dat").is_file()
}

/// Standard system SoundFont search directories.
pub fn soundfont_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = [
        "/usr/share/soundfonts",
        "/usr/share/sounds/sf2",
        "/usr/share/sf2",
        "/usr/local/share/soundfonts",
        "/usr/local/share/sounds/sf2",
    ]
    .iter()
    .map(Into::into)
    .collect();
    if let Some(base) = directories::BaseDirs::new() {
        dirs.push(base.data_dir().join("soundfonts"));
    }
    dirs
}

fn canonical_game_dir(path: &Path, label: &str) -> Result<PathBuf, String> {
    if !is_game_dir(path) {
        return Err(format!(
            "{label} {}: no th10.dat in this folder",
            path.display()
        ));
    }
    fs::canonicalize(path).map_err(|e| format!("cannot resolve {label} {}: {e}", path.display()))
}

/// Resolves the folder to run directly, without any chooser: explicit
/// `--assets`, `TH10_ASSETS_DIR` / `TH10_DIR`, installed
/// `$XDG_DATA_HOME/th10-rs`, then the current directory.
pub fn resolve_game_dir(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(dir) = explicit {
        return canonical_game_dir(dir, "assets directory");
    }
    for key in ["TH10_ASSETS_DIR", "TH10_DIR"] {
        if let Some(dir) = std::env::var_os(key).filter(|v| !v.is_empty()) {
            return canonical_game_dir(Path::new(&dir), key);
        }
    }
    if let Some(dir) = crate::installer::installed_data_dir() {
        return canonical_game_dir(&dir, "installed assets directory");
    }
    if let Ok(cwd) = std::env::current_dir()
        && is_game_dir(&cwd)
    {
        return canonical_game_dir(&cwd, "current directory");
    }
    Err("no game assets found (need th10.dat; thbgm.dat is optional)".to_owned())
}

use crate::core::rng::Rng;
use crate::core::stage::StageCamera;
use crate::core::timer::set_anm_game_speed;
use crate::render::text::{TextFontResources, TextHelper, TextRenderBuffer};

pub const STARTUP_ARCHIVE_FILENAME: &str = "th10.dat";
pub const STARTUP_VERSION_NUMBER: u32 = 0x100;
pub const STARTUP_VERSION_LETTER: char = 'a';

/// Services replacing the original global `PbgArchive`, `FileSystem`,
/// Win32 timing/thread startup and render/text-resource initialization.
pub trait StartupHost {
    fn load_startup_archive(&mut self, filename: &str) -> bool;
    fn open_startup_file(&mut self, filename: &str) -> Option<Vec<u8>>;
    fn time_get_time(&mut self) -> u32 {
        0
    }
    fn start_sound_data_loader(&mut self) {}
    fn create_fps_counter(&mut self) {}
    fn start_input_device_thread(&mut self) {}
    fn setup_vertex_buffer(&mut self) {}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupError {
    ArchiveLoadFailed,
    VersionFileOpenFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupVersion {
    pub data: Vec<u8>,
    pub size: i32,
}

#[derive(Debug)]
pub struct StartupRuntime {
    pub version: StartupVersion,
    pub time_tick: u32,
    pub text_color: u32,
    /// Shared RNG seeded from the low 16 bits of `timeGetTime`; it has also
    /// consumed the 256 `CreateTextBuffer` prefix draws by return.
    pub rng: Rng,
    pub alternate_rng_seed: u16,
    pub published_camera: StageCamera,
    pub secondary_camera: StageCamera,
    pub text_buffer: TextRenderBuffer,
    pub text_fonts: TextFontResources,
}

/// `g_GameStartupVersionFilenameFormat` formatting (`th10_%.4x%c.ver`).
pub fn startup_version_filename(version: u32, suffix: char) -> String {
    format!("th10_{version:04x}{suffix}.ver")
}

/// `GameLoadStartupVersion` (0x420100): load `th10.dat` then read
/// `th10_0100a.ver` from the archive; failures latch fatal diagnostics in the
/// original and return -1 without a disk fallback.
pub fn game_load_startup_version(
    host: &mut dyn StartupHost,
) -> Result<StartupVersion, StartupError> {
    if !host.load_startup_archive(STARTUP_ARCHIVE_FILENAME) {
        return Err(StartupError::ArchiveLoadFailed);
    }
    let version_file =
        startup_version_filename(STARTUP_VERSION_NUMBER, STARTUP_VERSION_LETTER);
    let Some(data) = host.open_startup_file(&version_file) else {
        return Err(StartupError::VersionFileOpenFailed);
    };
    let size = data.len() as i32;
    Ok(StartupVersion { data, size })
}

/// `GameInitializeRuntimeSystems` (0x4201B0): load the startup version,
/// reset global speed/cameras, seed both RNGs from `timeGetTime`, start the
/// sound/FPS/input subsystems in target order, then allocate vertex/text
/// resources (including the 256-byte RNG prefix).
pub fn game_initialize_runtime_systems(
    host: &mut dyn StartupHost,
) -> Result<StartupRuntime, StartupError> {
    let version = game_load_startup_version(host)?;
    set_anm_game_speed(1.0);
    let text_color = 0xff00_0000;
    let (published_camera, secondary_camera) = StageCamera::reset_published_cameras();
    let time_tick = host.time_get_time();
    let seed = time_tick as u16;
    let mut rng = Rng::seeded(seed);
    host.start_sound_data_loader();
    host.create_fps_counter();
    host.start_input_device_thread();
    host.setup_vertex_buffer();
    let text_helper = TextHelper::create_text_buffer(&mut rng);
    Ok(StartupRuntime {
        version,
        time_tick,
        text_color,
        rng,
        alternate_rng_seed: seed,
        published_camera,
        secondary_camera,
        text_buffer: text_helper.buffer,
        text_fonts: text_helper.fonts,
    })
}

use crate::core::chain::{Chain, ChainId, FLAG_ENABLED};
use crate::core::types::Float3;
use crate::core::worker::ScriptViewerWorker;

pub const STARTUP_TEXT_ERROR: &[u8] =
    b"error : \x95\xb6\x8e\x9a\x82\xcc\x8f\x89\x8a\xfa\x89\xbb\x82\xc9\x8e\xb8\x94\x73\x82\xb5\x82\xdc\x82\xb5\x82\xbd\r\n";
pub const STARTUP_BGM_ERROR: &[u8] =
    b"error : BGM \x82\xcc\x8f\x89\x8a\xfa\x89\xbb\x82\xc9\x8e\xb8\x94\x73\x82\xb5\x82\xdc\x82\xb5\x82\xbd\r\n";
pub const STARTUP_FRONT_ERROR: &[u8] =
    b"\x83\x66\x81\x5b\x83\x5e\x82\xaa\x89\xf3\x82\xea\x82\xc4\x82\xa2\x82\xdc\x82\xb7\r\n";
pub const STARTUP_BULLET_ERROR: &[u8] =
    b"\x93\x47\x92\x65\x83\x66\x81\x5b\x83\x5e\x82\xaa\x8c\xa9\x82\xc2\x82\xa9\x82\xe8\x82\xdc\x82\xb9\x82\xf1\x81\x42\x83\x66\x81\x5b\x83\x5e\x82\xaa\x89\xf3\x82\xea\x82\xc4\x82\xa2\x82\xdc\x82\xb7\r\n";

pub const STARTUP_CALC_PRIORITY: i32 = 3;
pub const STARTUP_DRAW_PRIORITY: i32 = 2;

/// Host services used by `StartupWorkerView`: ANM preload/release, ascii
/// manager lifecycle, BGM format/disk state, error logging, supervisor mode
/// updates, statistics and VM creation.
pub trait StartupWorkerHost {
    fn preload_anm(&mut self, slot: i32, filename: &str) -> Option<usize>;
    fn release_anm(&mut self, slot: i32);
    fn create_ascii_manager(&mut self) -> bool;
    fn release_ascii_manager(&mut self);
    fn load_bgm_formats(&mut self, path: &str) -> bool;
    fn prepare_sound_playback(&mut self);
    fn disk_bgm_exists(&mut self, name: &str) -> bool;
    fn config_options(&self) -> u32;
    fn open_disk_bgm(&mut self, name: &str);
    fn set_bgm_path_slot(&mut self, name: &str);
    fn log_error(&mut self, message: &[u8]);
    fn set_next_game_mode(&mut self, mode: i32);
    fn clear_supervisor_flag(&mut self, mask: u32);
    fn enable_ascii_callbacks(&mut self);
    fn create_statistics(&mut self);
    fn finalize_statistics(&mut self);
    fn release_bank(&mut self, slot: i32);
    fn create_signature_vm(&mut self, loaded_anm: usize) -> u32;
    fn create_auxiliary_text_vm(&mut self, position: Float3) -> u32;
    fn start_worker_thread(&mut self) {}
}

fn startup_thread_placeholder() -> i32 {
    0
}

fn set_chain_task_enabled(chain: &mut Chain, id: Option<ChainId>, enabled: bool) {
    let Some(id) = id else {
        return;
    };
    for elem in chain.calc_list_mut() {
        if elem.id == id {
            if enabled {
                elem.flags |= FLAG_ENABLED;
            } else {
                elem.flags &= !FLAG_ENABLED;
            }
        }
    }
    for elem in chain.draw_list_mut() {
        if elem.id == id {
            if enabled {
                elem.flags |= FLAG_ENABLED;
            } else {
                elem.flags &= !FLAG_ENABLED;
            }
        }
    }
}

/// `StartupWorkerView` (allocation 0x3f0): async startup resource loader,
/// two chain tasks and signature/text-ready draw progression.
#[derive(Debug)]
pub struct StartupWorker {
    pub flags: u32,
    pub calc_element: Option<ChainId>,
    pub draw_element: Option<ChainId>,
    pub worker: ScriptViewerWorker,
    pub unknown_02c: u32,
    pub signature_vm_id: u32,
    pub signature_anm: Option<usize>,
    pub signature_ready: i32,
    pub text_ready: i32,
    pub frames: i32,
    pub auxiliary_vm_89a4: u32,
    pub music_comment_anm: Option<usize>,
    pub cleaned: bool,
}

impl Default for StartupWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl StartupWorker {
    /// `StartupWorkerView::StartupWorkerView` (0x41F850): zero fields and
    /// set construction flag bit 1.
    pub fn new() -> Self {
        Self {
            flags: 2,
            calc_element: None,
            draw_element: None,
            worker: ScriptViewerWorker::new(),
            unknown_02c: 0,
            signature_vm_id: 0,
            signature_anm: None,
            signature_ready: 0,
            text_ready: 0,
            frames: 0,
            auxiliary_vm_89a4: 0,
            music_comment_anm: None,
            cleaned: false,
        }
    }

    /// `StartupWorkerView::RegisterTasks` (0x41FAC0): register calc task at
    /// priority 3 and draw task at priority 2, both with pending-removal
    /// bit 2 cleared (enabled), then launch the startup worker callback.
    pub fn register_tasks(
        &mut self,
        chain: &mut Chain,
        host: &mut dyn StartupWorkerHost,
    ) -> i32 {
        let mut calc = chain.alloc(0);
        calc.flags &= !FLAG_ENABLED;
        chain.add_to_calc(calc.clone(), STARTUP_CALC_PRIORITY);
        self.calc_element = Some(calc.id);

        let mut draw = chain.alloc(0);
        draw.flags &= !FLAG_ENABLED;
        chain.add_to_draw(draw.clone(), STARTUP_DRAW_PRIORITY);
        self.draw_element = Some(draw.id);

        self.worker.stop();
        self.worker.entry_018 = Some(startup_thread_placeholder);
        self.worker.running = true;
        self.worker.stop_requested = false;
        host.start_worker_thread();
        0
    }

    /// `StartupWorkerView::StartupThread` (0x41F990): preload sig.anm and
    /// text.anm, create ascii manager, open BGM formats/disk stream, finalize
    /// front/bullet ANM slots and create statistics. Failures set supervisor
    /// mode 3 and enable the calc task.
    pub fn startup_thread(
        &mut self,
        chain: &mut Chain,
        host: &mut dyn StartupWorkerHost,
    ) -> i32 {
        let Some(signature) = host.preload_anm(1, "sig.anm") else {
            return self.startup_fail(chain, host);
        };
        self.signature_anm = Some(signature);
        set_chain_task_enabled(chain, self.draw_element, true);
        self.signature_ready = 1;
        if !host.create_ascii_manager() {
            host.log_error(STARTUP_TEXT_ERROR);
            return self.startup_fail(chain, host);
        }
        self.text_ready = 1;
        let Some(text_anm) = host.preload_anm(0, "text.anm") else {
            return self.startup_fail(chain, host);
        };
        self.music_comment_anm = Some(text_anm);
        if !host.load_bgm_formats("../../bgm/thbgm.fmt") {
            host.log_error(STARTUP_BGM_ERROR);
        }
        host.prepare_sound_playback();
        if host.disk_bgm_exists("thbgm.dat") {
            if host.config_options() & 0x10 == 0 {
                host.open_disk_bgm("thbgm.dat");
            } else {
                host.set_bgm_path_slot("thbgm.dat");
            }
        }
        let _ = self.finalize_startup_resources(host);
        set_chain_task_enabled(chain, self.calc_element, true);
        host.create_statistics();
        0
    }

    fn startup_fail(&mut self, chain: &mut Chain, host: &mut dyn StartupWorkerHost) -> i32 {
        host.set_next_game_mode(3);
        set_chain_task_enabled(chain, self.calc_element, true);
        0
    }

    /// `StartupWorkerView::FinalizeStartupResources` (0x41F8D0).
    pub fn finalize_startup_resources(&mut self, host: &mut dyn StartupWorkerHost) -> i32 {
        if host.preload_anm(6, "front.anm").is_none() {
            host.log_error(STARTUP_FRONT_ERROR);
            return -1;
        }
        if host.preload_anm(7, "bullet.anm").is_none() {
            host.log_error(STARTUP_BULLET_ERROR);
            return -1;
        }
        0
    }

    /// `StartupWorkerView::OnUpdate` (0x41FEB0): once construction flag bit 1
    /// is still set, enable ascii manager callbacks, clear supervisor flag
    /// 0x1000, request mode 4 and clear the flag.
    pub fn on_update(&mut self, host: &mut dyn StartupWorkerHost) -> i32 {
        if self.flags & 2 != 0 {
            host.enable_ascii_callbacks();
            host.clear_supervisor_flag(0x1000);
            host.set_next_game_mode(4);
            self.flags &= !2;
        }
        1
    }

    /// `StartupWorkerView::OnDraw` (0x41FEF0).
    pub fn on_draw(&mut self, host: &mut dyn StartupWorkerHost) -> i32 {
        self.draw(host)
    }

    /// `StartupWorkerView::Draw` (0x41FDD0): first draw creates the layer-15
    /// signature VM; first text-ready draw creates the ascii.anm auxiliary VM
    /// at (480,392,0); every call increments the frame counter.
    pub fn draw(&mut self, host: &mut dyn StartupWorkerHost) -> i32 {
        if self.signature_ready == 1 {
            if let Some(anm) = self.signature_anm {
                self.signature_vm_id = host.create_signature_vm(anm);
                self.signature_ready += 1;
            }
        }
        if self.text_ready == 1 {
            let position = Float3::new(480.0, 392.0, 0.0);
            if self.auxiliary_vm_89a4 == 0 {
                self.auxiliary_vm_89a4 = host.create_auxiliary_text_vm(position);
            }
            self.text_ready += 1;
        }
        self.frames += 1;
        1
    }

    /// `StartupWorkerView::~StartupWorkerView` (0x41FB50): stop worker,
    /// unregister both tasks, release startup resources/banks, ascii manager
    /// and statistics in target order.
    pub fn cleanup(&mut self, chain: &mut Chain, host: &mut dyn StartupWorkerHost) {
        self.worker.stop();
        if let Some(id) = self.calc_element.take() {
            chain.unregister(id);
        }
        if let Some(id) = self.draw_element.take() {
            chain.unregister(id);
        }
        let _ = release_startup_resources(host);
        host.release_bank(1);
        host.release_ascii_manager();
        host.release_bank(0);
        host.finalize_statistics();
        self.cleaned = true;
    }
}

/// `ReleaseStartupResources` (0x41F930): release front/bullet slot 6/7.
pub fn release_startup_resources(host: &mut dyn StartupWorkerHost) -> i32 {
    host.release_anm(6);
    host.release_anm(7);
    0
}

/// `CreateStartupWorker` (0x41FD00): construct and register tasks; task
/// registration failure runs the cleanup path.
pub fn create_startup_worker(
    chain: &mut Chain,
    host: &mut dyn StartupWorkerHost,
) -> Option<Box<StartupWorker>> {
    let mut worker = Box::new(StartupWorker::new());
    if worker.register_tasks(chain, host) != 0 {
        worker.cleanup(chain, host);
        return None;
    }
    Some(worker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::timer::anm_game_speed;

    struct TestStartupHost {
        archive_ok: bool,
        missing_version: bool,
        tick: u32,
        calls: Vec<String>,
    }

    impl StartupHost for TestStartupHost {
        fn load_startup_archive(&mut self, filename: &str) -> bool {
            self.calls.push(format!("load_archive:{filename}"));
            self.archive_ok
        }

        fn open_startup_file(&mut self, filename: &str) -> Option<Vec<u8>> {
            self.calls.push(format!("open_file:{filename}"));
            if self.missing_version {
                None
            } else {
                Some(b"version-a".to_vec())
            }
        }

        fn time_get_time(&mut self) -> u32 {
            self.calls.push("time_get_time".into());
            self.tick
        }

        fn start_sound_data_loader(&mut self) {
            self.calls.push("sound_loader".into());
        }

        fn create_fps_counter(&mut self) {
            self.calls.push("fps_counter".into());
        }

        fn start_input_device_thread(&mut self) {
            self.calls.push("input_thread".into());
        }

        fn setup_vertex_buffer(&mut self) {
            self.calls.push("vertex_buffer".into());
        }
    }

    #[test]
    fn startup_version_loads_archive_and_exact_version_name() {
        let mut host = TestStartupHost {
            archive_ok: true,
            missing_version: false,
            tick: 0,
            calls: Vec::new(),
        };
        let version = game_load_startup_version(&mut host).expect("unexpected unwrap");
        assert_eq!(version.data, b"version-a");
        assert_eq!(version.size, 9);
        assert_eq!(
            host.calls,
            vec![
                "load_archive:th10.dat".to_owned(),
                "open_file:th10_0100a.ver".to_owned()
            ]
        );
        assert_eq!(
            startup_version_filename(STARTUP_VERSION_NUMBER, STARTUP_VERSION_LETTER),
            "th10_0100a.ver"
        );
    }

    #[test]
    fn startup_version_reports_archive_and_file_failures() {
        let mut archive_fail = TestStartupHost {
            archive_ok: false,
            missing_version: false,
            tick: 0,
            calls: Vec::new(),
        };
        assert_eq!(
            game_load_startup_version(&mut archive_fail),
            Err(StartupError::ArchiveLoadFailed)
        );
        assert_eq!(archive_fail.calls, vec!["load_archive:th10.dat"]);

        let mut file_fail = TestStartupHost {
            archive_ok: true,
            missing_version: true,
            tick: 0,
            calls: Vec::new(),
        };
        assert_eq!(
            game_load_startup_version(&mut file_fail),
            Err(StartupError::VersionFileOpenFailed)
        );
        assert_eq!(
            file_fail.calls,
            vec![
                "load_archive:th10.dat".to_owned(),
                "open_file:th10_0100a.ver".to_owned()
            ]
        );
    }

    #[test]
    fn runtime_initialization_matches_global_order_and_rng_prefix() {
        let mut host = TestStartupHost {
            archive_ok: true,
            missing_version: false,
            tick: 0x1234_5678,
            calls: Vec::new(),
        };
        let mut expected_rng = Rng::seeded(0x5678);
        let expected_prefix: Vec<u8> =
            (0..256).map(|_| (expected_rng.next_u16() >> 9) as u8).collect();
        let runtime = game_initialize_runtime_systems(&mut host).expect("unexpected unwrap");
        assert_eq!(runtime.version.data, b"version-a");
        assert_eq!(runtime.time_tick, 0x1234_5678);
        assert_eq!(runtime.text_color, 0xff00_0000);
        assert_eq!(runtime.alternate_rng_seed, 0x5678);
        assert_eq!(runtime.rng, expected_rng);
        assert_eq!(runtime.text_buffer.unknown_000.as_slice(), expected_prefix.as_slice());
        assert_eq!(runtime.text_buffer.format, crate::render::text::TEXT_FORMAT_A4R4G4B4);
        assert_eq!(runtime.text_fonts.active_count(), 15);
        assert_eq!(runtime.published_camera.viewport, crate::out::drawlist::Rect::PLAYFIELD);
        assert_eq!(
            runtime.secondary_camera.viewport,
            crate::out::drawlist::Rect::FULL
        );
        assert_eq!(anm_game_speed(), 1.0);
        assert_eq!(
            host.calls,
            vec![
                "load_archive:th10.dat".to_owned(),
                "open_file:th10_0100a.ver".to_owned(),
                "time_get_time".to_owned(),
                "sound_loader".to_owned(),
                "fps_counter".to_owned(),
                "input_thread".to_owned(),
                "vertex_buffer".to_owned()
            ]
        );
    }

    struct TestWorkerHost {
        events: Vec<String>,
        errors: Vec<Vec<u8>>,
        fail_preload: Option<i32>,
        ascii_ok: bool,
        bgm_formats_ok: bool,
        disk_bgm: bool,
        options: u32,
        signature_vm: u32,
        aux_vm: u32,
    }

    impl TestWorkerHost {
        fn new() -> Self {
            Self {
                events: Vec::new(),
                errors: Vec::new(),
                fail_preload: None,
                ascii_ok: true,
                bgm_formats_ok: true,
                disk_bgm: true,
                options: 0,
                signature_vm: 777,
                aux_vm: 888,
            }
        }
    }

    impl StartupWorkerHost for TestWorkerHost {
        fn preload_anm(&mut self, slot: i32, filename: &str) -> Option<usize> {
            self.events.push(format!("preload:{slot}:{filename}"));
            if self.fail_preload == Some(slot) {
                None
            } else {
                Some(0x100 + slot as usize)
            }
        }

        fn release_anm(&mut self, slot: i32) {
            self.events.push(format!("release_anm:{slot}"));
        }

        fn create_ascii_manager(&mut self) -> bool {
            self.events.push("create_ascii".into());
            self.ascii_ok
        }

        fn release_ascii_manager(&mut self) {
            self.events.push("release_ascii".into());
        }

        fn load_bgm_formats(&mut self, path: &str) -> bool {
            self.events.push(format!("load_bgm:{path}"));
            self.bgm_formats_ok
        }

        fn prepare_sound_playback(&mut self) {
            self.events.push("prepare_sound".into());
        }

        fn disk_bgm_exists(&mut self, name: &str) -> bool {
            self.events.push(format!("disk_exists:{name}"));
            self.disk_bgm
        }

        fn config_options(&self) -> u32 {
            self.options
        }

        fn open_disk_bgm(&mut self, name: &str) {
            self.events.push(format!("open_disk:{name}"));
        }

        fn set_bgm_path_slot(&mut self, name: &str) {
            self.events.push(format!("bgm_path:{name}"));
        }

        fn log_error(&mut self, message: &[u8]) {
            self.errors.push(message.to_vec());
            self.events.push("log_error".into());
        }

        fn set_next_game_mode(&mut self, mode: i32) {
            self.events.push(format!("mode:{mode}"));
        }

        fn clear_supervisor_flag(&mut self, mask: u32) {
            self.events.push(format!("clear_flag:{mask:x}"));
        }

        fn enable_ascii_callbacks(&mut self) {
            self.events.push("enable_ascii_callbacks".into());
        }

        fn create_statistics(&mut self) {
            self.events.push("create_statistics".into());
        }

        fn finalize_statistics(&mut self) {
            self.events.push("finalize_statistics".into());
        }

        fn release_bank(&mut self, slot: i32) {
            self.events.push(format!("release_bank:{slot}"));
        }

        fn create_signature_vm(&mut self, loaded_anm: usize) -> u32 {
            self.events.push(format!("create_signature_vm:{loaded_anm}"));
            self.signature_vm
        }

        fn create_auxiliary_text_vm(&mut self, position: Float3) -> u32 {
            self.events.push(format!(
                "create_aux_vm:{:.1},{:.1},{:.1}",
                position.x, position.y, position.z
            ));
            self.aux_vm
        }

        fn start_worker_thread(&mut self) {
            self.events.push("start_worker_thread".into());
        }
    }

    #[test]
    fn startup_worker_registers_disabled_tasks_and_cleans_up_in_order() {
        let mut chain = Chain::new();
        let mut host = TestWorkerHost::new();
        let mut worker = create_startup_worker(&mut chain, &mut host).expect("unexpected unwrap");
        assert_eq!(worker.flags & 2, 2);
        assert_eq!(chain.calc_list().len(), 1);
        assert_eq!(chain.draw_list().len(), 1);
        assert_eq!(chain.calc_list()[0].prio, 3);
        assert_eq!(chain.draw_list()[0].prio, 2);
        assert_eq!(chain.calc_list()[0].flags & FLAG_ENABLED, 0);
        assert_eq!(chain.draw_list()[0].flags & FLAG_ENABLED, 0);
        assert!(worker.worker.running);
        assert!(worker.worker.entry_018.is_some());
        assert_eq!(host.events, vec!["start_worker_thread"]);

        host.events.clear();
        worker.cleanup(&mut chain, &mut host);
        assert!(worker.cleaned);
        assert!(chain.calc_list().is_empty());
        assert!(chain.draw_list().is_empty());
        assert_eq!(
            host.events,
            vec![
                "release_anm:6",
                "release_anm:7",
                "release_bank:1",
                "release_ascii",
                "release_bank:0",
                "finalize_statistics"
            ]
        );
    }

    #[test]
    fn startup_thread_loads_resources_enables_tasks_and_draws_vms() {
        let mut chain = Chain::new();
        let mut host = TestWorkerHost::new();
        let mut worker = create_startup_worker(&mut chain, &mut host).expect("unexpected unwrap");
        host.events.clear();
        assert_eq!(worker.startup_thread(&mut chain, &mut host), 0);
        assert_eq!(
            host.events,
            vec![
                "preload:1:sig.anm",
                "create_ascii",
                "preload:0:text.anm",
                "load_bgm:../../bgm/thbgm.fmt",
                "prepare_sound",
                "disk_exists:thbgm.dat",
                "open_disk:thbgm.dat",
                "preload:6:front.anm",
                "preload:7:bullet.anm",
                "create_statistics"
            ]
        );
        assert_eq!(chain.calc_list()[0].flags & FLAG_ENABLED, FLAG_ENABLED);
        assert_eq!(chain.draw_list()[0].flags & FLAG_ENABLED, FLAG_ENABLED);
        assert_eq!(worker.signature_anm, Some(0x101));
        assert_eq!(worker.music_comment_anm, Some(0x100));
        assert_eq!(worker.signature_ready, 1);
        assert_eq!(worker.text_ready, 1);

        host.events.clear();
        assert_eq!(worker.on_draw(&mut host), 1);
        assert_eq!(
            host.events,
            vec![
                "create_signature_vm:257",
                "create_aux_vm:480.0,392.0,0.0"
            ]
        );
        assert_eq!(worker.signature_vm_id, 777);
        assert_eq!(worker.auxiliary_vm_89a4, 888);
        assert_eq!(worker.signature_ready, 2);
        assert_eq!(worker.text_ready, 2);
        assert_eq!(worker.frames, 1);
        host.events.clear();
        worker.on_draw(&mut host);
        assert!(host.events.is_empty());
        assert_eq!(worker.frames, 2);

        host.events.clear();
        assert_eq!(worker.on_update(&mut host), 1);
        assert_eq!(
            host.events,
            vec!["enable_ascii_callbacks", "clear_flag:1000", "mode:4"]
        );
        assert_eq!(worker.flags & 2, 0);
        host.events.clear();
        worker.on_update(&mut host);
        assert!(host.events.is_empty());
    }

    #[test]
    fn startup_thread_failure_paths_log_and_enable_calc_task() {
        let mut chain = Chain::new();
        let mut host = TestWorkerHost::new();
        host.fail_preload = Some(1);
        let mut worker = create_startup_worker(&mut chain, &mut host).expect("unexpected unwrap");
        host.events.clear();
        assert_eq!(worker.startup_thread(&mut chain, &mut host), 0);
        assert_eq!(host.events, vec!["preload:1:sig.anm", "mode:3"]);
        assert!(host.errors.is_empty());
        assert_eq!(worker.signature_anm, None);
        assert_eq!(worker.signature_ready, 0);
        assert_eq!(chain.draw_list()[0].flags & FLAG_ENABLED, 0);
        assert_eq!(chain.calc_list()[0].flags & FLAG_ENABLED, FLAG_ENABLED);

        let mut chain = Chain::new();
        let mut host = TestWorkerHost::new();
        host.ascii_ok = false;
        let mut worker = create_startup_worker(&mut chain, &mut host).expect("unexpected unwrap");
        host.events.clear();
        worker.startup_thread(&mut chain, &mut host);
        assert_eq!(
            host.events,
            vec![
                "preload:1:sig.anm",
                "create_ascii",
                "log_error",
                "mode:3"
            ]
        );
        assert_eq!(host.errors, vec![STARTUP_TEXT_ERROR.to_vec()]);
        assert_eq!(worker.signature_ready, 1);
        assert_eq!(worker.text_ready, 0);
        assert_eq!(chain.draw_list()[0].flags & FLAG_ENABLED, FLAG_ENABLED);
        assert_eq!(chain.calc_list()[0].flags & FLAG_ENABLED, FLAG_ENABLED);

        let mut chain = Chain::new();
        let mut host = TestWorkerHost::new();
        host.fail_preload = Some(0);
        let mut worker = create_startup_worker(&mut chain, &mut host).expect("unexpected unwrap");
        host.events.clear();
        worker.startup_thread(&mut chain, &mut host);
        assert_eq!(
            host.events,
            vec![
                "preload:1:sig.anm",
                "create_ascii",
                "preload:0:text.anm",
                "mode:3"
            ]
        );
        assert!(host.errors.is_empty());
        assert_eq!(worker.text_ready, 1);
        assert_eq!(worker.music_comment_anm, None);
    }

    #[test]
    fn startup_bgm_fallback_and_finalize_failures() {
        let mut chain = Chain::new();
        let mut host = TestWorkerHost::new();
        host.bgm_formats_ok = false;
        host.options = 0x10;
        let mut worker = create_startup_worker(&mut chain, &mut host).expect("unexpected unwrap");
        host.events.clear();
        worker.startup_thread(&mut chain, &mut host);
        assert!(host.events.contains(&"log_error".to_owned()));
        assert_eq!(host.errors, vec![STARTUP_BGM_ERROR.to_vec()]);
        assert!(host.events.contains(&"bgm_path:thbgm.dat".to_owned()));
        assert!(!host.events.contains(&"open_disk:thbgm.dat".to_owned()));
        assert_eq!(
            host.events.last().map(String::as_str),
            Some("create_statistics")
        );
        assert_eq!(chain.calc_list()[0].flags & FLAG_ENABLED, FLAG_ENABLED);

        let mut host = TestWorkerHost::new();
        host.fail_preload = Some(6);
        assert_eq!(worker.finalize_startup_resources(&mut host), -1);
        assert_eq!(host.errors, vec![STARTUP_FRONT_ERROR.to_vec()]);
        let mut host = TestWorkerHost::new();
        host.fail_preload = Some(7);
        assert_eq!(worker.finalize_startup_resources(&mut host), -1);
        assert_eq!(host.errors, vec![STARTUP_BULLET_ERROR.to_vec()]);
        host.fail_preload = None;
        assert_eq!(worker.finalize_startup_resources(&mut host), 0);
        host.events.clear();
        assert_eq!(release_startup_resources(&mut host), 0);
        assert_eq!(host.events, vec!["release_anm:6", "release_anm:7"]);
    }
}
