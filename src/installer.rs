//! Headless asset verification and rootless `~/.local` installation.
//!
//! Directory and `.zip` sources are scanned (bounded depth/size) for
//! `th10.dat`, optional `thbgm.dat`, and optional saves (`th10.cfg`,
//! `scoreth10.dat`). Unsafe archive entries, symlinks, duplicates, encrypted
//! entries and oversized files are rejected. Every write is staged and atomic.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

const ASSET_NAMES: [&str; 4] = ["th10.dat", "thbgm.dat", "th10.cfg", "scoreth10.dat"];
const SAVE_NAMES: [&str; 2] = ["th10.cfg", "scoreth10.dat"];
const CONTENT_NAMES: [&str; 1] = ["th10.dat"];
const BGM_NAMES: [&str; 1] = ["thbgm.dat"];
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_DIR_DEPTH: usize = 4;

pub const ICON_SVG: &str = include_str!("../assets/th10-rs.svg");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPaths {
    pub data_dir: PathBuf,
    pub bin_path: PathBuf,
    pub desktop_path: PathBuf,
    pub icon_path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyReport {
    pub source: PathBuf,
    pub from_zip: bool,
    pub files: Vec<FileInfo>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallReport {
    pub source: PathBuf,
    pub from_zip: bool,
    pub binary: FileInfo,
    pub files: Vec<FileInfo>,
    pub warnings: Vec<String>,
    pub paths: InstallPaths,
}

fn absolute_env_path(key: &str) -> Option<PathBuf> {
    let value = std::env::var_os(key)?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

pub fn install_paths_from(
    home: Option<&Path>,
    xdg_data_home: Option<&Path>,
    xdg_bin_home: Option<&Path>,
) -> Result<InstallPaths, String> {
    if let Some(home) = home
        && !home.is_absolute()
    {
        return Err("HOME must be an absolute path".into());
    }
    let data_base = match xdg_data_home {
        Some(p) if p.is_absolute() => p.to_path_buf(),
        Some(_) => return Err("XDG_DATA_HOME must be an absolute path".into()),
        None => home
            .filter(|p| p.is_absolute())
            .ok_or_else(|| "HOME must be set to an absolute path (or set XDG_DATA_HOME)".to_owned())?
            .join(".local/share"),
    };
    let bin_base = match xdg_bin_home {
        Some(p) if p.is_absolute() => p.to_path_buf(),
        Some(_) => return Err("XDG_BIN_HOME must be an absolute path".into()),
        None => home
            .filter(|p| p.is_absolute())
            .ok_or_else(|| "HOME must be set to an absolute path (or set XDG_BIN_HOME)".to_owned())?
            .join(".local/bin"),
    };
    Ok(InstallPaths {
        data_dir: data_base.join("th10-rs"),
        bin_path: bin_base.join("th10"),
        icon_path: data_base.join("icons/hicolor/scalable/apps/th10-rs.svg"),
        desktop_path: data_base.join("applications/th10-rs.desktop"),
    })
}

pub fn user_install_paths() -> Result<InstallPaths, String> {
    for key in ["XDG_DATA_HOME", "XDG_BIN_HOME"] {
        if let Some(path) = std::env::var_os(key).filter(|v| !v.is_empty()) {
            if PathBuf::from(path).is_relative() {
                return Err(format!("{key} must be an absolute path"));
            }
        }
    }
    let home = absolute_env_path("HOME");
    let xdg_data = absolute_env_path("XDG_DATA_HOME");
    let xdg_bin = absolute_env_path("XDG_BIN_HOME");
    install_paths_from(home.as_deref(), xdg_data.as_deref(), xdg_bin.as_deref())
}

pub fn installed_data_dir() -> Option<PathBuf> {
    let base = directories::BaseDirs::new()?;
    let dir = base.data_dir().join("th10-rs");
    crate::startup::is_game_dir(&dir).then_some(dir)
}

fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    if let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) {
        return ma.dev() == mb.dev() && ma.ino() == mb.ino();
    }
    false
}

pub fn print_verify_report(report: &VerifyReport) {
    println!(
        "Source: {} ({})",
        report.source.display(),
        if report.from_zip { "ZIP" } else { "directory" }
    );
    for file in &report.files {
        println!(
            "[OK] {} — {} bytes — SHA-256 {}",
            file.name, file.size, file.sha256
        );
    }
    for warning in &report.warnings {
        println!("[WARN] {warning}");
    }
    println!("[INFO] No official hash baseline is enforced; SHA-256 values are informational.");
}

pub fn print_install_report(report: &InstallReport) {
    println!("Binary: {}", report.paths.bin_path.display());
    println!("Assets: {}", report.paths.data_dir.display());
    println!("Icon: {}", report.paths.icon_path.display());
    println!("Desktop: {}", report.paths.desktop_path.display());
    println!("Checksums:");
    println!(
        "  [OK] th10 — {} bytes — SHA-256 {}",
        report.binary.size, report.binary.sha256
    );
    for file in &report.files {
        println!(
            "  [OK] {} — {} bytes — SHA-256 {}",
            file.name, file.size, file.sha256
        );
    }
    for warning in &report.warnings {
        println!("[WARN] {warning}");
    }
}

pub fn verify_source(source: &Path) -> Result<VerifyReport, String> {
    read_source(source, None).map(|(report, _, _)| report)
}

#[derive(Clone, Debug)]
enum SourceKind {
    Directory,
    Zip,
}

#[derive(Debug)]
struct Candidate {
    name: String,
    source: CandidateSource,
    size: u64,
}

#[derive(Debug)]
enum CandidateSource {
    Path(PathBuf),
    ZipIndex(usize),
}

fn validate_zip_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("ZIP contains an entry with an empty name".into());
    }
    if name.starts_with('/') || name.starts_with('\\') || name.contains(':') {
        return Err(format!("ZIP entry has an absolute path: {name:?}"));
    }
    if name.split(['/', '\\']).any(|part| part == "..") {
        return Err(format!("ZIP entry escapes the archive root: {name:?}"));
    }
    Ok(())
}

fn classify_source(source: &Path) -> Result<SourceKind, String> {
    let meta = fs::metadata(source)
        .map_err(|e| format!("cannot access source {}: {e}", source.display()))?;
    if meta.is_dir() {
        return Ok(SourceKind::Directory);
    }
    if meta.is_file()
        && source
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        return Ok(SourceKind::Zip);
    }
    Err(format!(
        "source {} is not a directory or .zip archive",
        source.display()
    ))
}

fn sort_candidates(candidates: &mut [Candidate]) {
    candidates.sort_by_key(|c| {
        ASSET_NAMES
            .iter()
            .position(|n| *n == c.name)
            .unwrap_or(usize::MAX)
    });
}

fn directory_candidates(root: &Path) -> Result<Vec<Candidate>, String> {
    let mut best: [Option<(usize, Candidate)>; ASSET_NAMES.len()] = std::array::from_fn(|_| None);
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((root.to_path_buf(), 0usize));
    while let Some((dir, depth)) = queue.pop_front() {
        let entries = fs::read_dir(&dir)
            .map_err(|e| format!("cannot read directory {}: {e}", dir.display()))?;
        for entry in entries.flatten() {
            let Ok(ftype) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if ftype.is_dir() {
                if depth < MAX_DIR_DEPTH {
                    queue.push_back((path, depth + 1));
                }
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(slot_idx) = ASSET_NAMES
                .iter()
                .position(|n| file_name.eq_ignore_ascii_case(n))
            else {
                continue;
            };
            let candidate = Candidate {
                name: ASSET_NAMES[slot_idx].to_string(),
                source: CandidateSource::Path(path),
                size: meta.len(),
            };
            match &best[slot_idx] {
                Some((best_depth, _)) if *best_depth < depth => {}
                Some((best_depth, _)) if *best_depth == depth => {
                    return Err(format!(
                        "{}: multiple files match {} at depth {depth}",
                        root.display(),
                        ASSET_NAMES[slot_idx]
                    ));
                }
                _ => best[slot_idx] = Some((depth, candidate)),
            }
        }
    }
    let mut candidates: Vec<Candidate> = best.into_iter().flatten().map(|(_, c)| c).collect();
    sort_candidates(&mut candidates);
    Ok(candidates)
}

fn zip_candidates(archive: &mut zip::ZipArchive<File>) -> Result<Vec<Candidate>, String> {
    if archive.metadata().has_duplicate_names() {
        return Err("ZIP contains duplicate entry names".into());
    }
    let mut candidates = Vec::new();
    let mut seen = Vec::new();
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("cannot read ZIP entry {i}: {e}"))?;
        let name = entry
            .name()
            .map_err(|e| format!("ZIP entry {i} has an invalid name: {e}"))?
            .into_owned();
        validate_zip_name(&name)?;
        if entry.is_symlink() {
            return Err(format!("ZIP contains a symlink entry: {name:?}"));
        }
        if let Some(mode) = entry.unix_mode() {
            let kind = mode & 0o170_000;
            if !entry.is_dir() && kind != 0 && kind != 0o100_000 {
                return Err(format!("ZIP contains a non-regular entry: {name:?}"));
            }
        }
        if entry.is_dir() || name.ends_with('/') || name.ends_with('\\') {
            continue;
        }
        let base = name.rsplit(['/', '\\']).next().unwrap_or(&name);
        let Some(canonical) = ASSET_NAMES.iter().find(|n| base.eq_ignore_ascii_case(n)) else {
            continue;
        };
        if entry.encrypted() {
            return Err(format!("ZIP contains an encrypted entry: {name:?}"));
        }
        if seen.iter().any(|n: &String| n == canonical) {
            return Err(format!("ZIP contains duplicate entries for {canonical:?}"));
        }
        let size = entry.size();
        if size > MAX_FILE_BYTES {
            return Err(format!(
                "ZIP entry {canonical:?} is too large ({size} bytes; limit {MAX_FILE_BYTES})"
            ));
        }
        total = total
            .checked_add(size)
            .ok_or_else(|| "ZIP uncompressed size overflows".to_owned())?;
        if total > MAX_TOTAL_BYTES {
            return Err(format!(
                "ZIP expands to too much data (limit {MAX_TOTAL_BYTES} bytes)"
            ));
        }
        seen.push((*canonical).to_string());
        candidates.push(Candidate {
            name: (*canonical).to_string(),
            source: CandidateSource::ZipIndex(i),
            size,
        });
    }
    sort_candidates(&mut candidates);
    Ok(candidates)
}

struct DigestWriter<W: Write> {
    inner: W,
    hasher: Sha256,
    written: u64,
    limit: u64,
}

impl<W: Write> Write for DigestWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let next = self.written.saturating_add(buf.len() as u64);
        if next > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "source file exceeds the size limit",
            ));
        }
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn digest_reader<R: Read, W: Write>(
    mut reader: R,
    writer: W,
    limit: u64,
    label: &str,
) -> Result<(u64, String), String> {
    let mut sink = DigestWriter {
        inner: writer,
        hasher: Sha256::new(),
        written: 0,
        limit,
    };
    io::copy(&mut reader, &mut sink).map_err(|e| format!("cannot read {label}: {e}"))?;
    sink.inner
        .flush()
        .map_err(|e| format!("cannot write {label}: {e}"))?;
    let digest = sink.hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    Ok((sink.written, hex))
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_path(parent: &Path, label: &str) -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".{label}.{}.{n}.tmp", std::process::id()))
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_temp_dir() -> Result<TempDir, String> {
    for _ in 0..32 {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("th10-install-{}-{n}", std::process::id()));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(TempDir(dir)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "cannot create temporary staging directory {}: {e}",
                    dir.display()
                ));
            }
        }
    }
    Err("cannot create a unique temporary staging directory".into())
}

enum OpenSource {
    Directory,
    Zip(zip::ZipArchive<File>),
}

fn read_candidate(
    open_source: &mut OpenSource,
    candidate: &Candidate,
    stage: Option<&Path>,
    total: &mut u64,
) -> Result<(Option<PathBuf>, FileInfo), String> {
    if candidate.size > MAX_FILE_BYTES {
        return Err(format!(
            "{} is too large ({} bytes; limit {MAX_FILE_BYTES})",
            candidate.name, candidate.size
        ));
    }
    *total = total
        .checked_add(candidate.size)
        .ok_or_else(|| "source size overflows".to_owned())?;
    if *total > MAX_TOTAL_BYTES {
        return Err(format!(
            "source contains too much data (limit {MAX_TOTAL_BYTES} bytes)"
        ));
    }
    let staged_path = stage.map(|d| d.join(&candidate.name));
    let mut staged_file = match &staged_path {
        Some(path) => Some(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|e| format!("cannot create staging file {}: {e}", path.display()))?,
        ),
        None => None,
    };
    let (written, sha256) = match (open_source, &candidate.source) {
        (OpenSource::Directory, CandidateSource::Path(path)) => {
            let file = File::open(path)
                .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
            let writer: Box<dyn Write> = match staged_file.take() {
                Some(f) => Box::new(f),
                None => Box::new(io::sink()),
            };
            digest_reader(file, writer, MAX_FILE_BYTES, &candidate.name)?
        }
        (OpenSource::Zip(archive), CandidateSource::ZipIndex(index)) => {
            let entry = archive
                .by_index(*index)
                .map_err(|e| format!("cannot read ZIP entry {}: {e}", candidate.name))?;
            let writer: Box<dyn Write> = match staged_file.take() {
                Some(f) => Box::new(f),
                None => Box::new(io::sink()),
            };
            digest_reader(entry, writer, MAX_FILE_BYTES, &candidate.name)?
        }
        _ => return Err("internal source mismatch".into()),
    };
    if written != candidate.size {
        return Err(format!(
            "{}: expected {} bytes but read {written}",
            candidate.name, candidate.size
        ));
    }
    Ok((
        staged_path,
        FileInfo {
            name: candidate.name.clone(),
            size: written,
            sha256,
        },
    ))
}

fn warnings_for(names: &[String]) -> Vec<String> {
    let mut warnings = Vec::new();
    if !names.iter().any(|n| BGM_NAMES.contains(&n.as_str())) {
        warnings.push(
            "no background-music archive (thbgm.dat); the game will run without BGM".into(),
        );
    }
    warnings
}

fn read_source(
    source: &Path,
    stage: Option<&Path>,
) -> Result<(VerifyReport, Vec<Option<PathBuf>>, bool), String> {
    let kind = classify_source(source)?;
    let from_zip = matches!(kind, SourceKind::Zip);
    let (mut open_source, mut candidates) = match kind {
        SourceKind::Directory => (OpenSource::Directory, directory_candidates(source)?),
        SourceKind::Zip => {
            let file = File::open(source)
                .map_err(|e| format!("cannot open {}: {e}", source.display()))?;
            let mut archive = zip::ZipArchive::new(file)
                .map_err(|e| format!("invalid ZIP {}: {e}", source.display()))?;
            let candidates = zip_candidates(&mut archive)?;
            (OpenSource::Zip(archive), candidates)
        }
    };
    sort_candidates(&mut candidates);
    let names: Vec<String> = candidates.iter().map(|c| c.name.clone()).collect();
    if !names.iter().any(|n| CONTENT_NAMES.contains(&n.as_str())) {
        return Err(format!(
            "{}: no main content archive (th10.dat) found",
            source.display()
        ));
    }
    let mut total = 0u64;
    let mut files = Vec::with_capacity(candidates.len());
    let mut staged = Vec::with_capacity(candidates.len());
    for candidate in &candidates {
        let (path, info) = read_candidate(&mut open_source, candidate, stage, &mut total)?;
        staged.push(path);
        files.push(info);
    }
    Ok((
        VerifyReport {
            source: source.to_path_buf(),
            from_zip,
            files,
            warnings: warnings_for(&names),
        },
        staged,
        from_zip,
    ))
}

fn desktop_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
}

fn exec_quote(value: &str) -> String {
    let safe = !value.is_empty()
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | ':' | '@' | '+')
        });
    if safe {
        return value.to_owned();
    }
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' | '\\' | '`' | '$' => {
                out.push('\\');
                out.push(c);
            }
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn desktop_entry(paths: &InstallPaths) -> String {
    let exec = exec_quote(&paths.bin_path.to_string_lossy());
    format!(
        "[Desktop Entry]\nType=Application\nName=東方風神録　～ Mountain of Faith.\nComment=Pure-Rust Wayland/Vulkan/OpenGL port of 東方風神録　～ Mountain of Faith.\nExec={exec}\nPath={}\nIcon=th10-rs\nStartupWMClass=th10\nTerminal=false\nCategories=Game;ArcadeGame;\n",
        desktop_escape(&paths.data_dir.to_string_lossy())
    )
}

fn ensure_parent(dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create directory {}: {e}", parent.display()))?;
    }
    Ok(())
}

fn set_mode(file: &File, dest: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(mode))
        .map_err(|e| format!("cannot set permissions on {}: {e}", dest.display()))?;
    Ok(())
}

fn atomic_write<R: Read>(dest: &Path, mut data: R, mode: u32, label: &str) -> Result<(), String> {
    ensure_parent(dest)?;
    let tmp = temp_path(dest.parent().unwrap_or_else(|| Path::new(".")), label);
    let result = (|| -> Result<(), String> {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
        io::copy(&mut data, &mut out)
            .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
        out.sync_all()
            .map_err(|e| format!("cannot sync {}: {e}", dest.display()))?;
        set_mode(&out, dest, mode)?;
        drop(out);
        if let Ok(meta) = fs::metadata(dest)
            && meta.is_dir()
        {
            return Err(format!("{} is a directory", dest.display()));
        }
        fs::rename(&tmp, dest).map_err(|e| format!("cannot install {}: {e}", dest.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub fn install_from_source(source: &Path, paths: &InstallPaths) -> Result<InstallReport, String> {
    let binary = std::env::current_exe()
        .map_err(|e| format!("cannot locate the running binary: {e}"))?;
    install_from_source_at(source, paths, &binary)
}

pub fn install_from_source_at(
    source: &Path,
    paths: &InstallPaths,
    binary: &Path,
) -> Result<InstallReport, String> {
    let staging = make_temp_dir()?;
    let (report, staged, from_zip) = read_source(source, Some(&staging.0))?;

    let meta = fs::metadata(binary)
        .map_err(|e| format!("cannot access running binary {}: {e}", binary.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", binary.display()));
    }
    let binary_staged = staging.0.join("th10");
    let file = File::open(binary)
        .map_err(|e| format!("cannot open running binary {}: {e}", binary.display()))?;
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&binary_staged)
        .map_err(|e| format!("cannot create staged binary: {e}"))?;
    let (size, sha256) = digest_reader(file, &mut out, u64::MAX, "th10")?;
    out.sync_all()
        .map_err(|e| format!("cannot sync staged binary: {e}"))?;
    drop(out);
    let binary_info = FileInfo {
        name: "th10".into(),
        size,
        sha256,
    };

    fs::create_dir_all(&paths.data_dir)
        .map_err(|e| format!("cannot create {}: {e}", paths.data_dir.display()))?;
    fs::create_dir_all(paths.data_dir.join("replay"))
        .map_err(|e| format!("cannot create {}: {e}", paths.data_dir.join("replay").display()))?;
    for (file, staged_path) in report.files.iter().zip(staged.iter()) {
        let dest = paths.data_dir.join(&file.name);
        if SAVE_NAMES.contains(&file.name.as_str()) && dest.exists() {
            continue;
        }
        let Some(staged_path) = staged_path else {
            continue;
        };
        let f = File::open(staged_path)
            .map_err(|e| format!("cannot open staged {}: {e}", staged_path.display()))?;
        atomic_write(&dest, f, 0o644, "asset")?;
    }
    if !same_file(binary, &paths.bin_path) {
        let f = File::open(&binary_staged)
            .map_err(|e| format!("cannot open staged binary: {e}"))?;
        atomic_write(&paths.bin_path, f, 0o755, "binary")?;
    }
    atomic_write(&paths.icon_path, ICON_SVG.as_bytes(), 0o644, "icon")?;
    atomic_write(
        &paths.desktop_path,
        desktop_entry(paths).as_bytes(),
        0o644,
        "desktop",
    )?;

    Ok(InstallReport {
        source: report.source,
        from_zip,
        binary: binary_info,
        files: report.files,
        warnings: report.warnings,
        paths: paths.clone(),
    })
}

/// Returns the one-line version banner printed by `th10 --version`.
#[must_use]
pub fn version_line() -> String {
    crate::version::label()
}

/// Prints the version banner for `th10 --version` / `-V` / `version`.
pub fn print_cli_version() {
    println!("{}", version_line());
}

pub fn print_cli_help() {
    println!(
        "th10-rs (TH10 v1.00a) — Pure-Rust Wayland/Vulkan/OpenGL port of 東方風神録　～ Mountain of Faith.\n\
         \n\
         USAGE:\n\
           th10 [--assets <DIR>]              Launch the game\n\
           th10 install <DIR_OR_ZIP>          Verify & install assets + .desktop to ~/.local\n\
           th10 verify <DIR_OR_ZIP>           Verify assets without writing anything\n\
           th10 --version                     Show version and build commit\n\
           th10 --help                        Show this help message"
    );
}

pub fn print_missing_assets_help() {
    let data_hint = crate::installer::install_paths_from(
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .as_deref(),
        std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .as_deref(),
        std::env::var_os("XDG_BIN_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .as_deref(),
    )
    .map_or_else(
        |_| "~/.local/share/th10-rs".to_owned(),
        |p| p.data_dir.display().to_string(),
    );
    eprintln!(
        "TH10 v1.00a assets for 東方風神録　～ Mountain of Faith. were not found.\n\
         \n\
         This repository contains NO game data. Provide your own legal Japanese copy\n\
         (a folder containing th10.dat, plus optional thbgm.dat).\n\
         \n\
         How to install or run:\n\
         1. Install assets + desktop shortcut to ~/.local (no sudo required):\n\
              th10 install /path/to/touhou10_folder_or_archive.zip\n\
            (installs data and saves to {data_hint})\n\
         \n\
         2. Verify a folder or .zip without installing:\n\
              th10 verify /path/to/touhou10_folder_or_archive.zip\n\
         \n\
         3. Or run directly from an extracted folder without installing:\n\
              th10 --assets /path/to/touhou10_folder\n\
              TH10_ASSETS_DIR=/path/to/touhou10_folder th10"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_follow_home_and_xdg() {
        let home = Path::new("/home/tester");
        let p = install_paths_from(Some(home), None, None).expect("unexpected unwrap");
        assert_eq!(p.bin_path, Path::new("/home/tester/.local/bin/th10"));
        assert_eq!(p.data_dir, Path::new("/home/tester/.local/share/th10-rs"));
        assert_eq!(
            p.icon_path,
            Path::new("/home/tester/.local/share/icons/hicolor/scalable/apps/th10-rs.svg")
        );
        assert_eq!(
            p.desktop_path,
            Path::new("/home/tester/.local/share/applications/th10-rs.desktop")
        );
        assert!(install_paths_from(Some(Path::new("relative")), None, None).is_err());
    }

    #[test]
    fn verify_and_install_directory() {
        let root = std::env::temp_dir().join(format!("th10-inst-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let src = root.join("src");
        fs::create_dir_all(&src).expect("unexpected unwrap");
        fs::write(src.join("th10.dat"), b"main").expect("unexpected unwrap");
        fs::write(src.join("readme.txt"), b"ignored").expect("unexpected unwrap");
        let report = verify_source(&src).expect("unexpected unwrap");
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.warnings.len(), 1);
        let bin = root.join("binary");
        fs::write(&bin, b"bin").expect("unexpected unwrap");
        let paths = install_paths_from(Some(&root.join("home")), None, None).expect("unexpected unwrap");
        let installed = install_from_source_at(&src, &paths, &bin).expect("unexpected unwrap");
        assert_eq!(installed.files[0].name, "th10.dat");
        assert_eq!(fs::read(paths.data_dir.join("th10.dat")).expect("unexpected unwrap"), b"main");
        assert!(paths.bin_path.is_file());
        assert!(paths.desktop_path.is_file());
        assert!(fs::read_to_string(&paths.desktop_path).expect("unexpected unwrap").contains("Name=東方風神録　～ Mountain of Faith.\n"));
        let _ = fs::remove_dir_all(&root);
    }
}
