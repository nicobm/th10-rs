//! End-to-end checks for the headless CLI, direct-start resolution and
//! rootless installer.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct Sandbox {
    root: PathBuf,
    data: PathBuf,
    bin: PathBuf,
    cwd: PathBuf,
    home: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root = std::env::temp_dir().join(format!(
            "th10-cli-test-{}-{id}-{nanos}",
            std::process::id()
        ));
        let home = root.join("home");
        let data = root.join("data");
        let bin = root.join("bin");
        let cwd = root.join("cwd");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&cwd).unwrap();
        Self {
            root,
            data,
            bin,
            cwd,
            home,
        }
    }

    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_th10"));
        c.env_clear()
            .env("HOME", &self.home)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_BIN_HOME", &self.bin)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&self.cwd);
        c
    }

    fn installed_data(&self) -> PathBuf {
        self.data.join("th10-rs")
    }

    fn installed_bin(&self) -> PathBuf {
        self.bin.join("th10")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = fs::File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, data) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn help_and_version_without_home_or_display() {
    let sb = Sandbox::new();
    for args in [&["--help"][..], &["-h"][..], &["help"][..], &["--version"][..]] {
        let out = sb.command().args(args).output().unwrap();
        assert!(out.status.success(), "args {args:?}: {:?}", out);
    }
    assert!(!sb.installed_data().exists());
    assert!(!sb.installed_bin().exists());
}

#[test]
fn verify_and_install_directory_without_touching_real_home() {
    let sb = Sandbox::new();
    let src = sb.root.join("assets");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("TH10.DAT"), b"main-data").unwrap();
    fs::write(src.join("thbgm.dat"), b"bgm-data").unwrap();
    fs::write(src.join("readme.txt"), b"ignored").unwrap();

    let verify = sb.command().args(["verify"]).arg(&src).output().unwrap();
    assert!(verify.status.success(), "{verify:?}");
    let stdout = String::from_utf8_lossy(&verify.stdout);
    assert!(stdout.contains("th10.dat"));
    assert!(stdout.contains("thbgm.dat"));

    let install = sb.command().args(["install"]).arg(&src).output().unwrap();
    assert!(install.status.success(), "{install:?}");
    assert_eq!(fs::read(sb.installed_data().join("th10.dat")).unwrap(), b"main-data");
    assert_eq!(fs::read(sb.installed_data().join("thbgm.dat")).unwrap(), b"bgm-data");
    assert!(sb.installed_bin().is_file());
    assert!(sb.data.join("icons/hicolor/scalable/apps/th10-rs.svg").is_file());
    let desktop = fs::read_to_string(sb.data.join("applications/th10-rs.desktop")).unwrap();
    assert!(desktop.contains("Name=東方風神録 ～ Mountain of Faith.\n"));
    assert!(desktop.contains("StartupWMClass=th10\n"));
}

#[test]
fn verify_zip_and_reject_missing_main_content() {
    let sb = Sandbox::new();
    let good = sb.root.join("good.zip");
    write_zip(&good, &[("TH10/th10.dat", b"content"), ("thbgm.dat", b"bgm")]);
    let out = sb.command().args(["verify"]).arg(&good).output().unwrap();
    assert!(out.status.success(), "{out:?}");

    let bad = sb.root.join("bad.zip");
    write_zip(&bad, &[("only.txt", b"no content")]);
    let out = sb.command().args(["verify"]).arg(&bad).output().unwrap();
    assert!(!out.status.success());
    assert!(!sb.installed_data().exists());
}

#[test]
fn missing_assets_reports_help() {
    let sb = Sandbox::new();
    let out = sb.command().output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("th10.dat"));
    assert!(err.contains("install"));
}
