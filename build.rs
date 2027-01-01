//! Embeds the git build identity used by `th10 --version` and checks the
//! build host for the Vulkan runtime required by the default feature set.
//!
//! Everything here uses pure Rust: `gix` for repository state and direct
//! filesystem probing for the Vulkan loader/ICDs (never `git` or `ldconfig`).

use std::fs;
use std::path::{Path, PathBuf};

fn parse_ld_so_conf(path: &Path, dirs: &mut Vec<PathBuf>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(pattern) = line.strip_prefix("include") {
            let pattern = pattern.trim();
            if pattern.is_empty() {
                continue;
            }
            if let Some((dir, file_pattern)) = pattern.rsplit_once('/') {
                let dir = Path::new(dir);
                if let Some(prefix) = file_pattern.strip_suffix('*') {
                    let mut matches: Vec<PathBuf> = fs::read_dir(dir)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter(|entry| {
                            entry
                                .file_name()
                                .to_string_lossy()
                                .starts_with(prefix)
                        })
                        .map(|entry| entry.path())
                        .collect();
                    matches.sort();
                    for included in matches {
                        parse_ld_so_conf(&included, dirs, depth + 1);
                    }
                } else {
                    parse_ld_so_conf(&dir.join(file_pattern), dirs, depth + 1);
                }
            }
            continue;
        }
        for token in line.split_whitespace() {
            dirs.push(PathBuf::from(token));
        }
    }
}

fn library_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec![
        "/usr/lib".into(),
        "/usr/lib64".into(),
        "/lib".into(),
        "/lib64".into(),
        "/usr/local/lib".into(),
        "/usr/local/lib64".into(),
    ];
    if let Ok(arch) = std::env::var("CARGO_CFG_TARGET_ARCH") {
        dirs.push(format!("/usr/lib/{arch}-linux-gnu").into());
        dirs.push(format!("/usr/lib64/{arch}-linux-gnu").into());
    }
    if let Ok(ld_path) = std::env::var("LD_LIBRARY_PATH") {
        dirs.extend(std::env::split_paths(&ld_path));
    }
    parse_ld_so_conf(Path::new("/etc/ld.so.conf"), &mut dirs, 0);
    dirs.sort();
    dirs.dedup();
    dirs
}

fn has_vulkan_loader() -> bool {
    library_dirs().iter().any(|dir| {
        dir.join("libvulkan.so.1").exists() || dir.join("libvulkan.so").exists()
    })
}

fn has_vulkan_icd() -> bool {
    for key in ["VK_ICD_FILENAMES", "VK_DRIVER_FILES"] {
        if let Ok(value) = std::env::var(key)
            && value
                .split(':')
                .filter(|entry| !entry.is_empty())
                .any(|entry| Path::new(entry).is_file())
        {
            return true;
        }
    }
    let mut dirs: Vec<PathBuf> = vec![
        "/usr/share/vulkan/icd.d".into(),
        "/usr/local/share/vulkan/icd.d".into(),
        "/etc/vulkan/icd.d".into(),
    ];
    if let Ok(xdg_data) = std::env::var("XDG_DATA_DIRS") {
        dirs.extend(
            xdg_data
                .split(':')
                .filter(|entry| !entry.is_empty())
                .map(|entry| Path::new(entry).join("vulkan/icd.d")),
        );
    }
    dirs.iter().any(|dir| {
        fs::read_dir(dir).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext == "json")
            })
        })
    })
}

fn check_vulkan_feature() {
    let vulkan_feature = std::env::var_os("CARGO_FEATURE_VULKAN").is_some();
    let gl_feature = std::env::var_os("CARGO_FEATURE_GL").is_some();
    if !vulkan_feature || gl_feature {
        return;
    }
    let has_loader = has_vulkan_loader();
    let has_icd = has_vulkan_icd();
    if !has_loader || !has_icd {
        let missing = match (has_loader, has_icd) {
            (false, false) => "libvulkan and Vulkan ICD JSON",
            (false, true) => "libvulkan.so.1",
            (true, false) => "Vulkan ICD JSON",
            (true, true) => "Vulkan runtime",
        };
        println!(
            "cargo:warning=Vulkan runtime not detected on this build host ({missing} missing); \
             the default build compiles Vulkan only. Use \
             `cargo build --release --no-default-features --features gl` for the pure \
             OpenGL/EGL fallback."
        );
    }
}

fn git_identity() -> (String, bool) {
    let manifest_dir = match std::env::var_os("CARGO_MANIFEST_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from("."),
    };
    let repo = match gix::discover(&manifest_dir) {
        Ok(repo) => repo,
        Err(_) => return ("unknown".to_owned(), false),
    };
    let git_dir = repo.path().to_path_buf();
    for entry in ["HEAD", "index", "packed-refs", "refs"] {
        println!("cargo:rerun-if-changed={}", git_dir.join(entry).display());
    }
    let common_dir = repo.common_dir().to_path_buf();
    if common_dir != git_dir {
        for entry in ["HEAD", "packed-refs", "refs"] {
            println!(
                "cargo:rerun-if-changed={}",
                common_dir.join(entry).display()
            );
        }
    }
    let Ok(head) = repo.head_id() else {
        return ("unknown".to_owned(), false);
    };
    let commit = head.shorten_or_id().to_string();
    let dirty = repo.is_dirty().unwrap_or(false);
    (commit, dirty)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-env-changed=LD_LIBRARY_PATH");
    println!("cargo:rerun-if-env-changed=VK_ICD_FILENAMES");
    println!("cargo:rerun-if-env-changed=VK_DRIVER_FILES");
    println!("cargo:rerun-if-env-changed=XDG_DATA_DIRS");
    check_vulkan_feature();
    let (mut commit, dirty) = git_identity();
    if dirty && commit != "unknown" {
        commit.push_str("-dirty");
    }
    println!("cargo:rustc-env=TH10_GIT_COMMIT={commit}");
}
