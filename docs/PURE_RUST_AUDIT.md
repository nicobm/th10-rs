# Pure-Rust dependency audit

This document records the non-100%-Rust dependency surface of `th10-rs` and
what was removed. Repository code, build scripts, tools, tests and generators
remain Rust-only with `#![forbid(unsafe_code)]`; no crates are vendored and no
local `[patch]` entries exist.

## Scope and definitions

- **Build-time**: crates in the build graph, C/C++ compilation (`cc`, `cmake`,
  `bindgen`) or native linking (`pkg-config`) during `cargo build`, plus
  `build.rs` helpers and subprocesses.
- **Runtime dynamic loading**: shared libraries loaded with `dlopen` through
  `libloading` / `dlib` / crate FFI wrappers. These do not appear in `ldd`.
- **External processes**: programs spawned with `std::process::Command` by
  production code or dependencies during normal play.
- **Rust FFI wrappers**: crates that are themselves Rust but only expose
  system C/Mesa/Vulkan/Wayland/XKB/Pulse APIs.

## Build-time audit

| Component | Before | After | Effort / reason |
| :--- | :--- | :--- | :--- |
| Repository `build.rs` | Spawned `git` (`rev-parse`, `status`) and `ldconfig -p` via `Command::new` | Pure Rust: `gix` (build dependency, features `status` + `sha1`) for commit and dirty state; `std::fs` + `/etc/ld.so.conf` parsing for Vulkan loader probing | Low/medium; no subprocesses, no C build, no vendored code |
| `gix` and transitive build crates | absent | Added as build-only dependencies (pure Rust, including `zlib-rs`; no `cc`/`pkg-config`/`bindgen`) | Low; replaces the `git` subprocess, only `open`/`head_id`/`is_dirty` are called |
| `wayland-backend` build script (`cc`) | `cc` compiled as a build-dependency; `build.rs` only calls `cc::Build` for `log_shim.c` when feature `log` is enabled. `log` is **not** enabled here | Unchanged | High to remove entirely; inert today (`client_system` + `dlopen`, no `log`) |
| `wayland-sys` build script (`pkg-config`) | `pkg-config` crate compiled as a build-dependency; `build.rs` returns before probing because feature `dlopen` is active (`winit/wayland-dlopen`) | Unchanged | High to remove; inert today, no native link flags emitted |
| `khronos-egl` build script (`pkg-config`) | Present only with the opt-in `gl` feature; probes `egl` only under feature `static`, which is not used (`dynamic` + `libloading`) | Unchanged | Medium/high only if `gl` is removed; inert today |
| `wayland-csd-adwaita` (`winit` feature) | Pulled `sctk-adwaita` + `tiny-skia` graph and ran `dbus-send`, `gsettings`, `fc-match` at runtime | **Removed** from `Cargo.toml`; no CSD title-bar renderer | Low; eliminates optional feature and external commands |
| `fc-list` / `FONTCONFIG_FILE` re-exec | `src/platform/csd_font.rs` ran `fc-list`; `src/bin/th10.rs` re-executed itself with `FONTCONFIG_FILE` | **Removed** with the CSD feature; module and re-exec helper deleted | Low; not needed without `sctk-adwaita` |

No crate in the active default or `gl` build graph whose `build.rs` runs
compiles C/C++ or invokes `cmake`, `bindgen` or `pkg-config` for linking.

## Runtime audit

### ELF dependencies (`ldd target/release/th10`)

Before and after the change, the binary links only the standard Linux runtime:

- `linux-vdso.so.1`
- `libgcc_s.so.1`
- `libm.so.6`
- `libc.so.6`
- `/lib64/ld-linux-x86-64.so.2`

No `libwayland-client`, `libxkbcommon`, `libvulkan`, `libEGL`, `libGLESv2`,
`libpulse`, `libasound` or SDL appears in the ELF dynamic table.

### Dynamic loads (`dlopen` / `libloading` / `dlib`)

| Library | Loaded by (crate chain) | Used when | Removable now? |
| :--- | :--- | :--- | :--- |
| `libwayland-client.so.0` / `.so` | `winit` → `wayland-backend` (`client_system` + `dlopen`) → `wayland-sys` via `dlib`/`libloading` | Wayland window creation, events, surface commit | No, medium/high rewrite: replace `winit`/system backend with `wayland-backend` pure-Rust `rs` backend + `wayland-client`/SCTK or `wl_shm`; see `docs/RUNTIME_REDUCTION_PLAN.md` |
| `libxkbcommon.so.0` (compose module) | `winit` → `xkbcommon-dl` via `dlib` | Keyboard keymap translation in the Wayland event loop | No, medium/high rewrite: raw Wayland/evdev keycodes mapped directly in `platform/keymap.rs` or replacement event loop; see plan |
| `libvulkan.so.1` + selected Vulkan ICD/GPU driver | `wgpu` → `wgpu-hal` (Vulkan) → `ash` (`loaded`, `libloading`) | Default `vulkan` feature rendering/presentation | No, high effort: replace GPU renderer with CPU RGBA framebuffer and `wl_shm`; see plan |
| `libEGL.so.1`, `libwayland-egl.so.1`, EGL-selected GLES/GL driver | `wgpu-hal` (GLES) → `khronos-egl` (`dynamic`, `libloading`) + `wayland-sys/egl` | Only when built with `--no-default-features --features gl` | No, high effort; omitted from the default build; covered by the same CPU/Wayland plan |
| PulseAudio server | Not a library: `oxisound-pulse` / `pulseaudio` pure-Rust protocol over a Unix socket | Optional audio when a PulseAudio/PipeWire server is available | Already pure Rust; no `libpulse`/`libasound` |

### External processes

| Before | After |
| :--- | :--- |
| `build.rs`: `git`, `ldconfig` | None |
| `bin/th10`: self re-exec for `FONTCONFIG_FILE` | None |
| `platform/csd_font.rs`: `fc-list` | Module removed |
| `sctk-adwaita` (dependency, via `wayland-csd-adwaita`): `dbus-send`, `gsettings`, `fc-match` | Crate removed from active graph |
| Tests/tools: `tools/cli.rs` and `tools/verify_gameplay.rs` spawn the Rust `th10` binary under test | Unchanged (test harness only, not the game runtime) |

The `gix` build dependency contains code paths that can run external helpers
for commit signing, filters or network transports, but `build.rs` calls only
`gix::discover`, `head_id`, `is_dirty` and `common_dir`; no helper process is
spawned.

### Rust crates wrapping system FFI

- `winit`, `wayland-client`, `wayland-backend` (`client_system`), `wayland-sys`,
  `smithay-client-toolkit`, `calloop-wayland-source`: Wayland windowing/input
  over `libwayland-client`.
- `xkbcommon-dl`: `libxkbcommon` dynamic FFI.
- `wgpu`, `wgpu-core`, `wgpu-hal`, `ash`, `gpu-allocator`: Vulkan dynamic FFI.
- `khronos-egl`, `glow`: EGL/GLES dynamic FFI, only with the `gl` feature.
- `dlib`, `libloading`: generic `dlopen` wrappers used by the above.
- Pure-Rust crates with no C library: `oxisound-core`, `oxisound-pulse`,
  `pulseaudio` (Unix-socket protocol), `ab_glyph`, `image`, `hound`, `zip`,
  `encoding_rs`, `libm`, `chrono`, `directories`, `env_logger`, `sha2`, `gix`.

## Removed from the active tree

- Cargo feature `winit/wayland-csd-adwaita` (and therefore `sctk-adwaita`).
- Crates no longer in the active graph: `sctk-adwaita`, `tiny-skia`,
  `tiny-skia-path`, `arrayref` and `strict-num`. `wayland-csd-frame` remains
  transitively through `winit`'s `smithay-client-toolkit` dependency, but it is
  no longer used by the removed `sctk-adwaita` decorations.
- Repository module `src/platform/csd_font.rs` and the `FONTCONFIG_FILE`
  re-exec path in `src/bin/th10.rs`.
- `std::process::Command::new("git")` and `std::process::Command::new("ldconfig")`
  in `build.rs`; `Command::new("fc-list")` in `src/platform/csd_font.rs`.

## Residual limitation

This repository is 100% Rust source, 100% safe Rust in the repository itself
and has no C/C++ build steps that actually execute. It is **not** yet a
zero-system-library runtime: the default build dynamically loads
`libwayland-client`, `libxkbcommon` and `libvulkan` (+ GPU ICD), and the `gl`
build loads `libEGL`/`libwayland-egl` and a GLES/GL driver. Those are tracked
in `docs/RUNTIME_REDUCTION_PLAN.md` as separate high-effort work.
