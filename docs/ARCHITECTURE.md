# Architecture

The crate separates deterministic logic from platform services, matching the
layout of `th06-rs`, `th07-rs` and `th08-rs`.

```text
bin/th10 ──► installer / startup / sources ──► formats (pure byte parsers)
   │
   └─► app (winit Wayland loop, pacing, TH10_INPUT/TH10_SHOT)
          ├─► platform (keymap, padmap, CSD font) + joystick
          ├─► render/gfx (wgpu Vulkan) ◄── out/drawlist::Recorder
          ├─► audio/audio (oxisound-pulse)
          └─► core (no I/O, no GPU, no audio device)
                 frontend  game_state  anm  ecl  stage
                 input  rng  fmath  timer  chain  config
```

## Pure core rules

- `src/core` and `src/formats` never use `unsafe`, filesystem I/O, windows, GPU
  or audio devices.
- `src/formats` consumes or produces byte slices only.
- `src/core/anm.rs` records draw calls into `out::drawlist::Recorder`; it never
  touches wgpu.
- `src/audio/audio.rs` owns all PulseAudio/PipeWire socket work and mixing.
- `src/app.rs` owns the window, event loop, input snapshot and frame pacing;
  the FrontEnd state machine lives in `core::frontend` and consumes per-frame
  snapshots through a small `FrontEndHost` adapter (the future Game state
  machines will follow the same split).

## Frame pipeline (current milestone)

1. `about_to_wait` polls the 60 Hz `Pacer`; `Tick::Run(n)` schedules a redraw
   with `n` logic frames (`TH10_TURBO` supported), `Tick::Wait` arms
   `ControlFlow::WaitUntil(next_deadline)`.
2. `RedrawRequested` runs `n` logic steps: joystick + Wayland keyboard snapshot
   (or `TH10_INPUT` script word) → `PollInputFrame` repeat/edge update →
   `FrontEndController::update` (through `RuntimeHost` over `AnmManager` +
   `Audio`) → `AnmManager::update_primary` / `update_secondary`.
   `TH10_INPUT` scripts use `frames:mask` runs (mask is the TH10 input bit word).
   When the front-end requests supervisor mode 7 the app holds the frame with a
   "GameManager mode 7 requested" placeholder until the gameplay translation
   lands; mode 3 exits cleanly.
3. The frame is emitted into a `Recorder` (`Clear`, `Quad`, `Text`) — the front
   end draws ANM layers 0..19 from `title.anm`/`title_v.anm`; without title
   assets the app falls back to a diagnostic text frame — and `Gfx::render`
   renders it into a 640×480 `Rgba8Unorm` frame texture, then aspect-fits that
   texture onto the Vulkan swapchain.
4. `TH10_SHOT=<frame>` reads back the frame texture to `/tmp/th10_shot.png`
   (optionally resized to `TH10_SHOT_SIZE=WxH`) and exits.

## Textures and resources

`AnmManager::load_anm` parses an ANM v4 file, decodes embedded THTX blocks or
loads external images through the caller's resolver, and registers RGBA8
textures in `Recorder::textures`. `Gfx::sync_textures` uploads new/changed
texture table entries and caches linear and point-filter bind groups.

## Determinism notes

- RNG, fmath, timers, ANM/ECL/stage scripts and config/score serialization are
  pure functions of their inputs.
- Floating-point operations use pinned `libm` wrappers where the original used
  x87/MSVC helpers; integer VM arithmetic uses explicit wrapping operations.
- `Timer` reads the global `g_AnmGameSpeed` atomic to preserve the original's
  pointer-to-global semantics (including ANM `UNIT_SPEED` temporary override).
- `AnmManager::add_vm` preserves `layer_next`/`layer_prev` because
  `InitializeVm` executes scripts and attaches child VMs before
  `AddVmVariant0`; clearing those links there would break interrupt propagation
  to title and menu children (covered by a regression test).
