# High-effort runtime reduction plan (not implemented)

Goal: a single pure-Rust safe binary whose only ELF dependencies are the
standard Linux/Rust runtime (`libc`, `libm`, `libgcc_s`, `ld-linux`) and whose
runtime uses no `libwayland-client`, `libxkbcommon`, `libvulkan`, `libEGL` or
GPU driver. This is deliberately **not** part of the low/medium cleanup change:
it replaces the windowing, input and rendering architecture.

## 1. CPU renderer to RGBA framebuffer

- Keep `out::drawlist::Recorder` and its command stream unchanged; add a
  pure-Rust software backend implementing `Renderer` into a `640×480` RGBA8
  buffer (`Vec<u8>` / `Vec<[u8; 4]>`).
- Implement the primitives already required by the game: alpha and additive
  blending, per-corner color, D3D9 linear vertex fog, clamp/repeat UV sampling,
  point/linear filtering, scissor rectangles, texture upload/copy/readback,
  ANM render modes 4–10, and text bitmap upload (`RecorderTextureUpload`).
- Preserve the existing 640×480 framebuffer + aspect-fit letterboxed blit
  logically; scaling can be done when copying into the present buffer or in
  software at window scale. Keep `TH10_SHOT` / `TH10_DUMP_FRAME` reading the
  same RGBA buffer.
- Remove `wgpu`, `wgpu-core`, `wgpu-hal`, `wgpu-types`, `naga`, `ash`,
  `gpu-allocator`, `khronos-egl`, `glow` and the `vulkan`/`gl` Cargo features
  and everything they pull in.
- Risk/effort: high. Needs pixel-parity tests for blend/fog/filtering and a
  performance check for 60 Hz at 640×480 (the game's draw lists are modest).

## 2. Wayland presentation with `wl_shm`

- Replace `winit` with `wayland-client` + `wayland-backend` using the pure-Rust
  `rs` backend (no `client_system`, no `dlopen`, no `wayland-sys`), plus
  `smithay-client-toolkit` (with `default-features = false`, no `xkbcommon`
  feature) or raw protocol bindings for `wl_compositor`, `wl_shm`,
  `xdg_wm_base`, `xdg_surface`, `xdg_toplevel` and frame callbacks.
- Allocate two `memfd_create`-backed `wl_shm` pools (`ARGB8888`/`XRGB8888`
  buffers), copy the CPU RGBA/letterboxed frame into the mapped buffer using
  safe Rust slice I/O, attach/damage/commit, wait for `wl_frame` callbacks for
  pacing, and handle `xdg_toplevel.configure`/scale/resize/fullscreen and
  close events.
- Drop `winit`, `wayland-sys` system backend, `dlib`/`libloading` dependencies
  where no longer needed, and `cc`/`pkg-config` build-dependencies.
- No client-side decorations are provided (the game starts borderless
  fullscreen; windowed mode can remain undecorated or use compositor SSD).
- Risk/effort: high. Needs input focus handling, output scale handling, and
  a headless Wayland test path.

## 3. Input by raw keycodes

- Map Wayland `wl_keyboard::Key` raw evdev keycodes directly in
  `platform/keymap.rs` (the game only needs physical key positions; it does
  not need translated text or compose sequences). This removes
  `libxkbcommon` while retaining compositor focus/keymap semantics.
- Alternative requested baseline: read `/dev/input/event*` directly using pure
  Rust `std::fs::File` and parse `struct input_event` records from safe byte
  slices; enumerate devices through `/sys/class/input` and capability bits,
  handle keyboard grab/seat permissions and focus-loss release. This has no C
  dependency but needs device-permission and focus edge-case handling.
- Keep the existing pure-Rust `/dev/input/js*` gamepad path.
- Risk/effort: medium/high depending on whether raw `wl_keyboard` keycodes or
  direct evdev is chosen.

## 4. Dependency removal order

1. Add the CPU `Renderer` behind a temporary feature and validate frame output
   against the existing `wgpu` captures.
2. Switch presentation to the `wayland-backend` `rs` + `wl_shm` path behind a
   temporary feature; remove `winit` and `xkbcommon-dl` after parity.
3. Delete `vulkan`/`gl` features, `wgpu`/`ash`/`khronos-egl`/`glow` and the
   `libloading`/`dlib` graph; remove `cc`/`pkg-config` build dependencies once
   `wayland-backend` no longer selects the system backend.
4. Confirm `cargo tree -e all -i cc` and `-i pkg-config` are empty and
   `ldd target/release/th10` lists only the standard runtime.

## 5. Visual and headless verification strategy

- Keep `TH10_HEADLESS=1` / `TH10_FAST_FRAMES=1` and `TH10_DUMP_FRAME`.
- Add a no-display CPU path (`TH10_SOFTWARE_HEADLESS=1` or test-only backend)
  that runs the deterministic game loop and writes the RGBA framebuffer
  directly, so rendering can be tested without a compositor or GPU.
- Capture baseline PNGs from the current `wgpu` renderer for the existing
  `tools/verify_gameplay.rs` scenarios; compare CPU renders with a tolerance
  for blending/filter rounding while keeping exact tests for pure draw-list
  primitives (fills, quads, fog, scissor, text upload).
- Keep the real Wayland headless run (hidden `wl_shm` toplevel on the live
  compositor) to verify protocol configure/commit/frame behavior and the
  existing live-audio case.
- Re-run `tools/verify_gameplay.rs` with the real `th10.dat`/`thbgm.dat` assets
  and keep the generated `docs/VERIFICATION_LEDGER.md` evidence honest.

## Current status

Not started. The current build still uses `winit` + `wgpu`; see
`docs/PURE_RUST_AUDIT.md` for the remaining dynamically loaded libraries.
