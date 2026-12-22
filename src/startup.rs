//! Neutral start-up and game-folder helpers.

use std::fs;
use std::path::{Path, PathBuf};

pub fn version_line() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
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
use crate::render::text::TextRenderBuffer;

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
    let text_buffer = TextRenderBuffer::create_text_buffer_with_rng(&mut rng);
    Ok(StartupRuntime {
        version,
        time_tick,
        text_color,
        rng,
        alternate_rng_seed: seed,
        published_camera,
        secondary_camera,
        text_buffer,
    })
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
        let version = game_load_startup_version(&mut host).unwrap();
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
        let runtime = game_initialize_runtime_systems(&mut host).unwrap();
        assert_eq!(runtime.version.data, b"version-a");
        assert_eq!(runtime.time_tick, 0x1234_5678);
        assert_eq!(runtime.text_color, 0xff00_0000);
        assert_eq!(runtime.alternate_rng_seed, 0x5678);
        assert_eq!(runtime.rng, expected_rng);
        assert_eq!(runtime.text_buffer.unknown_000.as_slice(), expected_prefix.as_slice());
        assert_eq!(runtime.text_buffer.format, crate::render::text::TEXT_FORMAT_A4R4G4B4);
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
}
