# th10-rs _(th10)_

Pure-Rust Wayland/Vulkan/OpenGL translation (TH10 v1.00a) of 東方風神録　～ Mountain of Faith.

Direct Wayland, Linux-only, pure safe Rust reimplementation of **東方風神録　～ Mountain of Faith.** (TH10 v1.00a), translated from [N0zoM1z0/th10](https://github.com/N0zoM1z0/th10) and built like [th06-rs](https://github.com/nicobm/th06-rs), [th07-rs](https://github.com/nicobm/th07-rs), and [th08-rs](https://github.com/nicobm/th08-rs). No `unsafe`, no X11, no SDL, no C/C++ game code, no launcher UI. The repository is `th10-rs`; the Cargo package and binary are `th10`.

The game boots into the translated front end and runs stage gameplay with players, enemies, bullets, items, bombs, lasers, HUD, dialogue, hints, endings, score entry, replay playback, pause/result menus, and BGM/SE. Title/menu and demo polish remain in progress.

## Install

Dependencies: Rust with Edition 2024 support + a C linker, a Wayland session, Vulkan or OpenGL/EGL (Mesa Zink), and PipeWire/PulseAudio. No C audio/input development libraries are required. The build is either pure Vulkan or pure OpenGL/EGL, never both:

```bash
# Pure Vulkan (default):
cargo build --release

# Pure OpenGL/EGL without Vulkan:
cargo build --release --no-default-features --features gl

cargo run --release -- install "/path/to/touhou10_folder_or_archive.zip"
th10
```

The two Cargo features `vulkan` and `gl` are mutually exclusive; enabling both fails at compile time, so `cargo build --release --features gl` (which would keep `vulkan` active through the default features) is rejected. The default `vulkan` build does not compile `glow` or `khronos-egl`, and the `gl` build does not compile the `wgpu` Vulkan backend (`ash`).

At build time `build.rs` uses pure Rust: `gix` reads the git commit/dirty state and direct filesystem/`/etc/ld.so.conf` probing checks for a Vulkan loader and ICD JSON on the host, warning with the exact pure-GL command when the default Vulkan-only build is requested on a machine without Vulkan. It never spawns `git`, `ldconfig` or other external tools. Cargo resolves features before `build.rs` runs, so `build.rs` cannot switch automatically from `vulkan` to `gl`; it only detects and warns. That is why the two build commands above are explicit. `--release` is recommended for playable performance.

## Usage

```bash
th10
th10 --assets /path/to/th10_folder
th10 --version    # th10 v1.0.0 (commit <short-hash>)
```

`--version` (also `-V` / `version`) prints the SemVer version from `Cargo.toml` and the embedded short git commit without requiring assets or a display.

Controls: `WASD`/arrows move, `Z`/`J` shot/confirm, `X`/`K` bomb/cancel, `Shift`/`L` focus, `I`/`Ctrl` skip, `Enter` accept, `Esc` pause/back, `F11` fullscreen. Plug-and-play Xbox-layout gamepad: `A` shot/confirm, `B` bomb/cancel, `RB` focus, `X` skip, `Start` pause/menu. The graphics backend is fixed at build time (pure Vulkan or pure OpenGL/EGL). Useful flags: `TH10_NO_AUDIO=1`, `TH10_NO_GAMEPAD=1`, `TH10_FONT`, `TH10_DIR`.

Automated Verification Ledger captures use `cargo run --example verify_gameplay -- /path/to/th10_assets`. Harness-only flags set by that tool are `TH10_HEADLESS=1` (hidden Wayland window, no fullscreen), `TH10_FAST_FRAMES=1` (60 Hz logic without wall-clock wait, swapchain presentation skipped and capture rendered offscreen), `TH10_FAST_BOOT=1`, `TH10_DUMP_FRAME=<png>`, `TH10_DUMP_AT_FRAME=<frame>`, `TH10_EXIT_AFTER_FRAMES=<frame>`, `TH10_SCRIPT_KEYS=<ranges>`, `TH10_INVULN=1` (long boss-flow capture only), `TH10_SE_LOG=1` (live audio-path diagnostics) and `TH10_VERIFY_ENDING=1` (direct ending playback capture only). Do **not** set these for normal play, manual debugging or interactive playtests; launch `th10` normally so the visible fullscreen Wayland window and normal input remain unchanged.

## Required Game Files

No game data is included. Supply `th10.dat` from your Japanese v1.00a copy; `thbgm.dat` is optional (the game runs without BGM, but music needs it):

| File | Required | SHA-256 |
| :--- | :--- | :--- |
| `th10.dat` | Yes | `1fb1d0ffe34115f563f5feb43755c0feee2315b0ac2b32e2f9e84c81e9433bea` |
| `thbgm.dat` | Optional | `f4924d62a0d5e7d7c876064cbee1d3e43fbd29a724c7c34f9e0d17516c2c22a4` |

`th10.exe` is never needed; `th10.cfg` and `scoreth10.dat` are created beside the data. The Chinese-patched `th10c.dat` is not supported.

## Technologies

- **Rust only:** every source file, tool, test, generator, validator, and automation helper in this repository is written in Rust. No Python, shell scripts, C/C++, JavaScript/TypeScript, or other languages are permitted.
- Rust 2024, `#![forbid(unsafe_code)]`; deterministic game core separate from I/O.
- `winit` (Wayland-only, without `sctk-adwaita`/fontconfig/`fc-match` client-side decorations) and `wgpu` 30 (pure Vulkan default via `wgpu/vulkan`, or pure OpenGL/EGL via `--no-default-features --features gl` with `wgpu/gles`; the two features are mutually exclusive) with an offscreen 640×480 renderer.
- Pure-Rust `oxisound-pulse` audio streaming `thbgm.dat` (when present) and playing SE from `th10.dat`.
- Pure-Rust `/dev/input/js*` gamepad reader and format parsers; `encoding_rs`, `image`, `hound`, `zip`.

### Runtime dependency audit

The repository and its build scripts are 100% safe Rust with no vendored crates, and no external commands are spawned by the game or build script. The binary links only the standard Linux runtime (`libc`, `libm`, `libgcc_s`, `ld-linux`), but the current Wayland window/input path and GPU renderer dynamically load `libwayland-client`, `libxkbcommon` and `libvulkan` (or `libEGL`/`libwayland-egl` with the `gl` feature). See [docs/PURE_RUST_AUDIT.md](docs/PURE_RUST_AUDIT.md) for the before/after audit and [docs/RUNTIME_REDUCTION_PLAN.md](docs/RUNTIME_REDUCTION_PLAN.md) for the separate high-effort plan to remove those libraries (CPU RGBA renderer, `wl_shm` presentation, raw keycode input).


## Translation Ledger

The generated coverage and verification ledger is documented in
[docs/TRANSLATION_LEDGER.md](docs/TRANSLATION_LEDGER.md). Percentages are
computed by `cargo run --release --bin port-ledger` from the C++ authored
function snapshot and the Rust module ledger.

<!-- PORT-LEDGER:START -->
| Measure | Functions | Authored C++ bytes |
| :--- | ---: | ---: |
| C++ reference authored functions exact | 751 / 751 (100.00%) | 276,152 / 276,152 (100.00%) |
| Rust implementation present (verified + ported + partial) | 751 / 751 (100.00%) | 276,152 / 276,152 (100.00%) |
| Rust verified by module tests | 751 / 751 (100.00%) | 276,152 / 276,152 (100.00%) |
| Rust ported (not unit-verified per module) | 0 / 751 (0.00%) | 0 / 276,152 (0.00%) |
| Rust partial / approximate | 0 / 751 (0.00%) | 0 / 276,152 (0.00%) |
| Excluded (debug-only C++ code) | 0 / 751 (0.00%) | 0 / 276,152 (0.00%) |
<!-- PORT-LEDGER:END -->

## Verification Ledger

The complementary verification coverage ledger is documented in
[docs/VERIFICATION_LEDGER.md](docs/VERIFICATION_LEDGER.md). It is computed by
`cargo run --release --bin verify-ledger` from the repository's test evidence,
required scenarios, and engineering guardrails.

<!-- VERIFY-LEDGER:START -->
| Metric | Covered | Required | Coverage |
| :--- | ---: | ---: | ---: |
| Golden format / pipeline checks | 38 | 38 | 100.00% |
| Headless scenarios | 31 | 31 | 100.00% |
| Live-asset scenarios | 14 | 14 | 100.00% |
| All required scenarios | 45 | 45 | 100.00% |
| Engineering guardrails | 3 | 3 | 100.00% |
<!-- VERIFY-LEDGER:END -->

## Thanks

- [N0zoM1z0/th10](https://github.com/N0zoM1z0/th10) for the C++ reconstruction used as reference.
- [levzzz5154/th10-decomp](https://github.com/levzzz5154/th10-decomp) for the byte-exact C++ decompilation and research notes.
- Team Shanghai Alice (ZUN) for *東方風神録　～ Mountain of Faith.*

## Contributing

Questions and pull requests are welcome in [GitHub Issues](https://github.com/nicobm/th10-rs/issues). Do not add copyrighted game data and keep the repository 100% safe Rust: no Python, shell scripts, C/C++, or any other programming language.

## License

MIT. See [LICENSE](LICENSE). © 2026 Nicolás. Touhou Project and assets are © Team Shanghai Alice (ZUN). Reference works are MIT-licensed: [N0zoM1z0/th10](docs/licenses/N0zoM1z0-th10-MIT.txt) and [levzzz5154/th10-decomp](docs/licenses/th10-decomp-MIT.txt).
