//! Embeds the git build identity used by `th10 --version` and checks the
//! build host for the Vulkan runtime required by the default feature set.

fn git(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn has_vulkan_loader() -> bool {
    let mut dirs: Vec<std::path::PathBuf> = vec![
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
    if dirs.iter().any(|dir| {
        dir.join("libvulkan.so.1").exists() || dir.join("libvulkan.so").exists()
    }) {
        return true;
    }
    std::process::Command::new("ldconfig")
        .arg("-p")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .is_some_and(|output| {
            String::from_utf8_lossy(&output.stdout).contains("libvulkan.so.1")
                || String::from_utf8_lossy(&output.stdout).contains("libvulkan.so ")
        })
}

fn has_vulkan_icd() -> bool {
    for key in ["VK_ICD_FILENAMES", "VK_DRIVER_FILES"] {
        if let Ok(value) = std::env::var(key)
            && value
                .split(':')
                .filter(|entry| !entry.is_empty())
                .any(|entry| std::path::Path::new(entry).is_file())
        {
            return true;
        }
    }
    let mut dirs: Vec<std::path::PathBuf> = vec![
        "/usr/share/vulkan/icd.d".into(),
        "/usr/local/share/vulkan/icd.d".into(),
        "/etc/vulkan/icd.d".into(),
    ];
    if let Ok(xdg_data) = std::env::var("XDG_DATA_DIRS") {
        dirs.extend(
            xdg_data
                .split(':')
                .filter(|entry| !entry.is_empty())
                .map(|entry| std::path::Path::new(entry).join("vulkan/icd.d")),
        );
    }
    dirs.iter().any(|dir| {
        std::fs::read_dir(dir).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                entry.path().extension().is_some_and(|ext| ext == "json")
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

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-env-changed=LD_LIBRARY_PATH");
    println!("cargo:rerun-if-env-changed=VK_ICD_FILENAMES");
    println!("cargo:rerun-if-env-changed=VK_DRIVER_FILES");
    println!("cargo:rerun-if-env-changed=XDG_DATA_DIRS");
    check_vulkan_feature();
    if let Some(git_dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={git_dir}/HEAD");
        println!("cargo:rerun-if-changed={git_dir}/index");
        println!("cargo:rerun-if-changed={git_dir}/packed-refs");
        if let Some(head) = git(&["symbolic-ref", "-q", "HEAD"]) {
            println!("cargo:rerun-if-changed={git_dir}/{head}");
        }
    }
    let mut commit =
        git(&["rev-parse", "--short=7", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());
    if commit != "unknown"
        && git(&["status", "--porcelain", "--untracked-files=no"])
            .is_some_and(|status| !status.is_empty())
    {
        commit.push_str("-dirty");
    }
    println!("cargo:rustc-env=TH10_GIT_COMMIT={commit}");
}
