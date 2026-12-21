# th10-rs _(th10)_

Pure-Rust Wayland/Vulkan translation (TH10 v1.00a) of 東方風神録　～ Mountain of Faith.

**Direct Wayland port — Linux-only, Wayland-only, pure safe Rust.**

A **pure-Rust** reimplementation of **東方風神録　～ Mountain of Faith.** (TH10 v1.00a),
translated from the C++ reconstruction [N0zoM1z0/th10](https://github.com/N0zoM1z0/th10)
and built with the same architecture as [nicobm/th06-rs](https://github.com/nicobm/th06-rs),
[nicobm/th07-rs](https://github.com/nicobm/th07-rs) and
[nicobm/th08-rs](https://github.com/nicobm/th08-rs).

> **Visible title convention:** `東方風神録　～ Mountain of Faith.` — kanji title,
> full-width space `U+3000` before `～` (`U+FF5E`), one ASCII space after it, and a
> trailing period. The same string is used for the window title, desktop entry and
> PipeWire/PulseAudio client name.

The repository targets a **native 64-bit Linux Wayland application** with Vulkan
(`wgpu`), pure-Rust audio (`oxisound-core` + `oxisound-pulse`, speaking the native
PulseAudio/PipeWire IPC protocol directly), a pure-Rust Linux joystick reader
(`/dev/input/js*`), direct startup with no launcher UI and rootless `~/.local`
installation. There is **no `unsafe`** anywhere in the crate
(`#![forbid(unsafe_code)]`), no X11, no SDL, no C/C++ game code and no C audio or
input development libraries.

> **Important:** This repository contains **no game data or copyrighted assets**.
> You must legally own a copy of *東方風神録　～ Mountain of Faith.* (original Japanese
> v1.00a edition) and supply your own `th10.dat` and `thbgm.dat`.

The repository is named `th10-rs` while the Cargo package and binary are named `th10`.

## Table of Contents

- [Background](#background)
- [Install](#install)
- [Usage](#usage)
- [Game Assets (Japanese v1.00a)](#game-assets-japanese-v100a)
- [Project Layout](#project-layout)
- [Technologies](#technologies)
- [Testing](#testing)
- [Maintainers](#maintainers)
- [Thanks](#thanks)
- [Contributing](#contributing)
- [License](#license)

## Background

### Current Status

The deterministic core and all on-disk formats are translated and covered by unit
tests; the window, renderer, audio and installer work end-to-end. With real
v1.00a assets the binary now boots directly into the **translated front end**:
`title.anm` / `title_v.anm` render the original title and main menu, and the
menu → difficulty → character → shot type flow, options, key configuration,
config persistence and 60 Hz pacing run through `core::frontend`. Reaching
"Game Start" requests supervisor mode 7, loads the selected `stageNN.std` and
its embedded background ANM, plays the stage BGM, and runs the translated
`GameManager` stage timer/ANM 3D render modes 4–8 to present the scrolling
stage backdrop. The player runtime is now active on top of the stage: Reimu/
Marisa `.sht` speed tables, movement/focus clamping, option placement math,
shot emission from the `.sht` descriptor rows, shot motion/update and the
player/option/shot VM sprites all run in the playfield. The enemy runtime is
also live: `stageNN.ecl` packages load `enemy.anm`/`stgenmNN.anm`, the enemy
ECL dispatcher (spawns, animation selection, motion/interpolation, life,
callback thresholds, shooters, drops and boss/spell state) runs, enemy ANM VMs
render on their gameplay layers, and player shots damage/kill enemies with
faith/score/drop handling. Enemy firing events now feed the translated
2000-slot bullet manager: pattern spawning, aim modes, all transform-program
opcodes, wrap/bounce/homing/cull updates, player collision, cancellation and
bullet ANM rendering all run in the playfield. The item manager now consumes
enemy and bullet drop events: point/power/faith/life items, delayed kind-8
items, gravity/attraction, focused/unfocused collection boxes, pickup rewards
and item VM rendering are active. The player combat state machine now covers
hit/death transitions, respawn rise/state 0, invulnerability timers, field
effect rows, shot tracking/option-origin callbacks and death item bursts.
The bomb/power-transition controller is now wired as well: bomb input consumes
power (ignored while stage dialogue is active), updates the power display and
faith, spawns the bomb VM (including the special spell scripts), drifts/cancels
enemy bullets and lasers around the expanding radius and contributes auxiliary
bomb damage to enemies. The enemy
laser manager is live too: ECL line/timed laser creation and control opcodes,
the 18-command straight-laser program, timed wait/grow/hold/shrink phases,
player contact/graze checks, pattern cancellation with beam splitting, item
drops and embedded beam/tip ANM rendering are all translated. Item pickup value popups
are also live: the 723-record popup pool wraps insertions at 720, drifts and
expires records, selects ascii.anm digit sprites across the flash phases, and
fades/renders them by distance to the player. The core HUD is live on
`front.anm`: rolling score/high-score digits, score extends, life icons and
power/percent sprites use the original embedded script ranges. Spell-card
state is also active: spell bonus decay after 300 frames, capture/attempt
statistics updates, embedded spell score/count digits, countdown digits with
warning interrupts, and bonus/miss score-notice VMs. Gameplay sound events
now flow through the 12-slot original sound queue (47 cue definitions with
sample/volume/lifetime mapping and world-X pan quantization) and are mixed on
the Pulse output. BGM changes use the original 31-slot FIFO sound-command
queue: preload slots, conditional release/load for stage, boss, results and
ending music, 60 Hz supervised fade-out service, and pause/unpause around
the pause menu. Transition effects are active too: screen/playfield fades,
dim/pulse overlays, linear/envelope screen shake driven by the shared RNG,
stage fade-out spawning and ECL screen-effect shake events. Power-max overflow and life extend create the original `specialVmId9E18`
layer-15 notice VMs (scripts 0x49/0x4b), replacing the previous notice.
Dialogue visibility gates the spell countdown and HUD boss gauge the same way as the
original (the gauge VM/values clear and the boss marker keeps updating), and
also suppresses player hits, firing, rank gain, type-3 shots and bomb input as
in the original Player gates; ECL dialog-start waits synchronously so the boss
spawns only after the pre-battle conversation closes. The `front.anm` frame,
sidebar and HUD draw through the full-screen UI viewport (layers 15/16/19)
without the playfield scissor, and the menu/HUD anchor decoding for ANM
`OP_RENDER_STATE` uses both u16 words of its payload. Active enemies gate focus movement/options, and replay
playback suppresses death caution hints. The boss gauge
and boss-position marker are live as well: target/displayed life bar
smoothing, gauge marker colors from ECL, segment VMs, player-position hide
phases and the warning marker VM driven by boss life thresholds. The
bottom-left faith counter alt display (five digit sprites plus interrupt
phases) is also wired, and the AsciiManager's 256-entry regular / 64-entry GUI
text-string queues plus ascii.anm glyph rendering are available for HUD and
menu text. Spell panel graphics are wired as well: ascii panel frames, bullet
panel/effect VMs, duration propagation to child VMs, stage-specific panel and
stage VMs, and managed effect position smoothing accompany the numeric
score/count panel. Stage logo/UI captions are loaded into ANM slot 28 and
their reset/caption VMs are created with the HUD reset. Stage dialogue is
active: `.msg` files load per character, ECL stage-clear dialog events open
the message VM, encrypted text payloads decode and render, text boxes and
portrait/name VMs are created, wait/skip/cooldown/side/alternating-line
opcodes run, and ECL dialogue-wait checks block until the message closes.
Stage hints are active too: `hint/hint_auto.txt` and `hint/hint_user.txt`
parse with the original line/comment/quoting rules, consumed entries spawn
text VMs with scale-in interpolation, proximity alpha fading tracks the player,
death cautions and automatic entries are recorded, and hint mode 2 exports the
regenerated auto hint file on exit.

Game completion flow is wired: stage-clear bonus messages mark clear counters
and practice availability, stages 1–5 advance to the next stage with score
state preserved, stage 6 applies the ending score bonus and transitions into
the ending script viewer, and Extra (stage 7) enters the completion result
flow; game-over requests open the result menu. Endings load `e00..e11.msg` by
character/shot/continue/difficulty, execute their events (music, transitions,
animation bank preloads, script switches, sounds), persist seen/alternate
flags and return to the title. Spell cards now draw their right-aligned name
on the text.anm panel VM.

All front-end screens are now translated: the score-entry screen registers
the completed run at stage 8, tracks the 30-row cursor and alphabet keyboard
grid, edits/erases names with profile last-name persistence, draws the
ranking/name/keyboard rows, and hands off to replay-save.

Front-end practice and music-room screens are translated as well: practice
mode tracks difficulty/page/shot cursors, paginates the 110 spell-history
records per difficulty, builds the 10 text-row VMs, draws score-table/session
summary rows and unlocks practice records through the hidden key sequence hook;
the music room parses `musiccmt.txt`, creates animated track rows and 8 comment
VMs per track, shows locked-track warnings, handles confirmation double-press
before playing, and restores title music on close. ANM VMs can now carry
left/centered/right text overlays rasterized by the renderer.

Key-config controller binding capture is wired to Linux joystick newly-pressed
buttons (edge-detected each poll), so controller assignments can be recorded
and swapped through the same binding table used by input polling.

Dialogue presentation is more complete: enemy portraits choose the stage-6 /
Extra / player-resource script sets correctly, portrait sprite commands set the
per-stage child sprites for player/enemy portraits, event18 creates the stage
UI caption VM and switches to the boss BGM, event21 is reported as a sound
command hook, portrait sprite commands resolve sprites from the explicit
player/enemy ANM resource (`SetSpriteWithAnm`) without changing VM script
identity, and hide commands only mark pending interrupts as in the original.

Front-end replay and replay-save screens are translated: replay slot loading
(25 slots plus `replay/th10_ud????.rpy` extras), file selection with header
metadata rows, stage selection with availability masking and per-stage score
display, mode-12 replay launch state, replay slot previews, name-grid entry,
replay saving/renaming and export of rounded row layouts.

The pause menu is wired into gameplay: pressing pause (or the configured pause
mask) opens the result/pause controller over frozen game updates, draws its
VM layers and shadowed text rows, resumes gameplay on resume, and returns to the
front-end title on quit/title choices. Result transition states 10/13 reset a
new game session for next/retry runs (high score/faith/lives/power/rank,
session start count and recorded replay reset) while state 4 returns to the
title; new-game launches from the front-end use the same session reset. The pause/result controller is
translated: in-game pause menu
(resume/return/quit and confirmation dialog), game-over/complete transitions,
high-score insertion into the shot profile table, ranking name entry,
replay-slot preview lists, replay naming/saving and the full score/name display
row layout.

The ending script VM is also translated: `ending/end*.txt` streams run through
their instruction interpreter, text rows decode/color/wait/skip, animation
banks and difficulty-specific commands load VMs, and music/transition/sound/
script-switch events are emitted. The 900-frame idle attract loop is also wired: the main menu cycles through
`demo/demo1..3.rpy`/`demo/demo0.rpy`, loads the preview to find the first
recorded stage, sets character/shot/difficulty, starts playback mode 12 and
resets the idle timer on any start input.

During replay playback the recorded FPS samples are stepped with the
original 30-frame cursor rule and drawn at the bottom-right position with the
FPS thresholds/colors from `ReplayManager::DrawFps`.

Replay playback restores the recorded player position, 33-frame position
history, option mode and four option replay pairs from the stage header
(including the MarisaC pair3 alias), and recording captures the same data at
stage start.

Replay playback/recording is wired into the game loop as well: normal runs
record per-frame input/FPS records and stage headers, the Replay and
Replay-Save screens load/save `.rpy` files in `replay/`, and mode 12 replays a
chosen stage with recorded input fed back into the input binding. Remaining
translation work centers on full supervisor-mode character/shot selection
paths, GUI message portrait sprites and remaining side effects, and polishing
demo/idle playback. Without title ANMs the app keeps a diagnostic
fallback screen. See [`docs/STATUS.md`](docs/STATUS.md) for the file-by-file
mapping against the C++ source.

Translated so far:

- **Formats (`src/formats`)** — `th10.dat` THA1 archive + 8 cipher profiles,
  exact LZSS codec, `th10.cfg` (0x34 bytes), `scoreth10.dat` (7 CR records + ST
  tail, 110 spells), `.rpy` wire v5 replays, ANM v4/THTX, SCPT/ECL v1,
  `.std` stage data, `.sht` player option data, `thbgm.fmt` tracks.
- **Core (`src/core`)** — at-the-player auxiliary faith gauge and
  bottom-left HUD faith gauge bars (alpha/color/geometry from `PlayerDraw` and
  `GuiDraw`), `GameUiVmTransitionGlobals` transition VM creation /
  positioning / interrupt helpers and `RequestCaptureRectangle` capture state
  (the rendered playfield rectangle is copied into the capture ANM texture
  after Present for pause/result backgrounds),
  exact ANM `SetVmPosition`/`SetVmWorldPosition`
  positionOffset and root-child propagation semantics (direct shot/music-row
  position writes kept separate), TH10 supervisor mode graph (`Supervisor`/
  `UpdateGameMode` transitions for startup, front-end, game, replay launch,
  next/continue/restart stage, ending/ending return and quit with exact owner
  actions), TH10 RNG, pinned x87-style fmath/interpolation,
  input binding sets and `PollInputFrame` repeat/edge rules, configuration,
  priority chain scheduler, ANM VM + render manager (all opcodes, 2D draw paths,
  interpolation objects, child VMs, draw layers), ECL VM (tagged stack, frames,
  calls, jumps, math/comparisons/trig), stage script/camera/fog runtime,
  `GameScoreState` (faith/power/lives/rank/timer), `GameManager` (stage
  descriptor table, stage timer/flags, reset and mode transition hooks),
  `Player` (movement/focus, option history, `.sht` shot emission/update,
  callbacks, field-effect rows, hit/death/respawn states and target
  damage/collision queries), `EnemyManager`/enemy ECL host (spawns,
  motion/interpolation, callbacks, patterns/drops/boss-spell dispatcher),
  `BulletManager` (pool, spawn patterns, transform program, collisions,
  cancellation and draw buckets), `ItemManager` (150 normal + 2048 delayed
  pool, attraction/pickup rewards, item VMs), `BombController`
  (power-transition input, bomb VM lifecycle, auxiliary bullet/laser
  cancellation and damage), `LaserManager` (type-0 command-program and
  type-1 timed lasers, player contact/graze, cancellation/splitting,
  embedded beam/tip VMs), `PopupManager` (723-record value-popup pool,
  drift/expiry, digit sprite/alpha drawing), `Hud` (score/high-score digit VMs,
  rolling score/extends, life icons, power display, spell panel digits,
  countdown, bonus/miss notices, spell-timer bonus decay, boss gauge/marker
  states, bottom-left faith counter), `AsciiManager` (regular/GUI string
  queues, small-font glyph banks, shadow/newline/scale drawing),
  `Dialogue` (`.msg` index table/instruction stream, encrypted text
  decoding, all 24 opcode side effects, wait/skip and text overlay),
  `ReplayRuntime` (record/playback stage frame buffers, stage-header state
  snapshots, input record streaming and live app recording/playback/demo
  wiring, ReplayManager frame-map edges, FPS byte samples, skip-held
  four-frame chain restart playback), `EndingRuntime` (ending script interpreter, text rows, wait/skip
  gates, animation/bank commands, music/transition events and ending unlock
  flags), `HintOwner` (hint script parser/exporter, consumed entry VMs,
  proximity alpha fade, automatic/caution recording), `ResultMenu`
  (pause/confirm states, score registration, ranking/keyboard name entry,
  replay slot/naming and row layout), `FpsCounter` (half-second sampling,
  frame-skip counting, lag numerator/denominator, slowdown rate),
  `SoundQueue` / `SoundCommandQueue`
  (12-slot pan batching, cue definitions and volume scaling; 31-slot BGM
  command FIFO, preload slots, scaled fade arguments), `TransitionManager` (fade/pulse/dim/shake
  effect kinds, priority draw ordering, shake RNG and app screen-shake
  publication), and `FrontEndController` (cursor, main menu/attract demo,
  options, key config with controller capture, difficulty/character/shot
  type/stage selection, replay/replay-save/practice/music-room/score-entry
  screens, score profile helpers; frontend recreation preserves the C++ global score/demo/replay-cursor/transition state and routes post-ending returns into high-score name entry and replay returns into the replay list).
- **Platform** — Wayland-only `winit` window/input (starts borderless
  fullscreen; windowed mode restores 1024×768), `wgpu` 30 Vulkan 640×480
  renderer, `oxisound-pulse` stereo mixer with 37 SE buffers, `thbgm.dat`
  streaming/looping, BGM command processing and fade service, Linux joystick
  hot-plug, headless `verify`/`install` CLI.

## Install

### Dependencies

- **OS:** 64-bit Linux (`x86_64`) with a Wayland desktop session (X11 is not supported).
- **Graphics:** A Vulkan-capable GPU driver.
- **Audio:** PipeWire or PulseAudio.
- **Build:** A Rust toolchain with Edition 2024 support and Cargo, plus the standard system linker. No C/C++ development libraries (`alsa-lib`, `libpulse`, `libudev`, SDL, or X11 headers) are required.

### Build and Install

```bash
cargo build --release --bin th10
```

Verify your game assets and install the binary, desktop entry and icon into
`~/.local` (no `sudo` required):

```bash
cargo run --release -- verify "/path/to/touhou10_folder_or_archive.zip"
cargo run --release -- install "/path/to/touhou10_folder_or_archive.zip"
th10
```

Or run directly from an extracted folder without installing:

```bash
th10 --assets /path/to/th10_folder
TH10_ASSETS_DIR=/path/to/th10_folder th10
```

## Usage

Direct launch reads `th10.dat` from `--assets`, `TH10_ASSETS_DIR`, the installed
`$XDG_DATA_HOME/th10-rs`, or the current directory. Saves (`th10.cfg`,
`scoreth10.dat`, `replay/`) live beside the data, exactly like the original.

| Action | Keyboard | Gamepad |
| --- | --- | --- |
| Move | Arrows / WASD (or Numpad) | Left stick / D-pad |
| Shot / Confirm | Z or J | A |
| Bomb / Cancel | X or K | B |
| Focus | Shift or L | RB |
| Pause / Menu | Esc | Start |
| Skip | Ctrl or I | X |
| Fullscreen | F11 (or Alt+Enter) | — |

Developer switches use `TH10_*` environment variables: `TH10_NO_AUDIO`,
`TH10_NO_GAMEPAD`, `TH10_TURBO`, `TH10_INPUT` (scripted input words),
`TH10_SHOT` + `TH10_SHOT_SIZE` (capture PNG to `/tmp/th10_shot.png` and exit),
in-game Home/P snapshot key writing `snapshot/th000.bmp`..`th999.bmp` (24-bit BMP),
`TH10_FONT`, `TH10_SEED`, `TH10_DIR`.

## Game Assets (Japanese v1.00a)

| File | Required? | Role | Original v1.00a size / SHA-256 |
| :--- | :--- | :--- | :--- |
| `th10.dat` | **Yes** | Main THA1 archive: ANM, ECL, STD, SHT, `thbgm.fmt`, sprites, scripts and SE WAVs | `27,696,219` bytes — `1fb1d0ffe34115f563f5feb43755c0feee2315b0ac2b32e2f9e84c81e9433bea` |
| `thbgm.dat` | **Yes** | Stereo PCM soundtrack streamed by `thbgm.fmt` — no BGM, no fun | `403,789,620` bytes — `f4924d62a0d5e7d7c876064cbee1d3e43fbd29a724c7c34f9e0d17516c2c22a4` |
| `th10.cfg` | Optional (auto-created) | Saved settings, 0x34-byte `GameConfigurationView` | — |
| `scoreth10.dat` | Optional (auto-created) | High scores, spell history and stats | — |

`th10.dat` and `thbgm.dat` are the **two required game assets**: the archive
holds the game content and `thbgm.dat` provides the soundtrack. Playing without
BGM is technically possible if `thbgm.dat` is missing, but it is not the
intended experience — bring your music! `thbgm.fmt` is read from `th10.dat` (or
as a loose file if present), so it does not need to be supplied separately.
`th10.exe` is never required or executed, and the Chinese-patched `th10c.dat`
is not supported in place of the original Japanese `th10.dat`.

`th10 verify <DIR_OR_ZIP>` scans folders or `.zip` archives safely and prints
the actual size and SHA-256 of the files found. No hash baseline is enforced
(hash values are informational), matching the sibling ports; patched or
community-translated assets will have different hashes.

## Project Layout

```text
th10-rs/
├── Cargo.toml / Cargo.lock
├── assets/th10-rs.svg          # application icon (embedded by installer)
├── docs/
│   ├── ARCHITECTURE.md         # module dependency graph & frame pipeline
│   ├── FORMATS.md              # exact on-disk format notes
│   └── STATUS.md               # C++ → Rust translation status
├── src/
│   ├── lib.rs                  # crate root, #![forbid(unsafe_code)]
│   ├── bin/th10.rs             # CLI: launch / verify / install / --version
│   ├── app.rs                  # winit event loop, pacing, debug input/screenshot
│   ├── core/                   # deterministic game core (no IO/GPU/audio device)
│   │   ├── anm.rs              # ANM VM + render manager
│   │   ├── ascii.rs            # AsciiManager text-string queues/glyphs
│   │   ├── ecl.rs              # ECL interpreter + host trait
│   │   ├── stage.rs            # .std stage runtime, camera/fog, script
│   │   ├── frontend.rs         # FrontEnd cursor/screens/menu/options/select
│   │   ├── game_manager.rs     # GameManager state, stage descriptors
│   │   ├── game_state.rs       # GameScoreState (score/faith/power/rank)
│   │   ├── player.rs           # Player movement/options/shots/damage
│   │   ├── bomb.rs             # Bomb / power-transition controller
│   │   ├── enemy.rs            # Enemy manager/runtime + ECL host
│   │   ├── bullet.rs           # Enemy bullet pool/transforms/cancellation
│   │   ├── item.rs             # Item pool/attraction/pickup/rewards
│   │   ├── laser.rs            # Enemy laser manager/commands/cancellation
│   │   ├── popup.rs            # Item value popup records + sprite digits
│   │   ├── message.rs          # Stage dialogue .msg VM/interpreter
│   │   ├── replay_runtime.rs   # Replay record/playback stage runtime
│   │   ├── ending.rs           # Ending script VM / text / unlocks
│   │   ├── supervisor.rs       # Main supervisor mode transition graph
│   │   ├── ui_interrupts.rs    # Game UI transition VMs and interrupts
│   │   ├── hint.rs             # Hint overlay parser/runtime/exporter
│   │   ├── result.rs           # Pause/result menu state machine
│   │   ├── hud.rs              # Score/lives/power HUD embedded VMs
│   │   ├── sound.rs            # Sound cue definitions + 12-slot SE queue
│   │   ├── transition.rs       # Screen/stage fade/dim/pulse/shake effects
│   │   ├── input.rs            # PollInputFrame / InputBindingSet / repeat
│   │   ├── rng.rs, fmath.rs, timer.rs, types.rs, chain.rs, config.rs
│   ├── formats/                # pure parsers/writers, byte slices only
│   ├── out/                    # draw command list + texture table
│   ├── render/                 # wgpu renderer + ab_glyph text rasterizer
│   ├── audio/                  # oxisound-pulse mixer + thbgm streaming
│   ├── platform/               # keymap, padmap, CSD font, keyboard state
│   ├── installer.rs            # headless verify + atomic rootless install
│   ├── sources.rs              # archive/disk data source
│   ├── settings.rs, startup.rs, pacer.rs, crashlog.rs, joystick.rs
└── tools/
    ├── bin/datdump.rs          # list/extract th10.dat entries
    ├── bin/anmview.rs          # inspect/disassemble .anm files
    ├── bin/eclview.rs          # inspect .ecl/SCPT scripts
    ├── bin/th10-replay.rs      # inspect .rpy replays
    └── cli.rs                  # end-to-end CLI/installer tests
```

## Technologies

- **Language:** Rust (Edition 2024), `#![forbid(unsafe_code)]`.
- **Windowing & input:** `winit` 0.30, Wayland-only (`wayland`,
  `wayland-dlopen`, `wayland-csd-adwaita`), no X11. A tiny `ab_glyph`/fontconfig
  helper selects a CJK+Latin font for GNOME/Adwaita CSD titles.
- **Graphics:** `wgpu` 30, Vulkan only, executing `out::drawlist::Recorder`
  command lists into an offscreen 640×480 frame and aspect-fitted blit.
- **Audio:** pure-Rust `oxisound-core` + `oxisound-pulse`; SE WAVs from
  `th10.dat`, BGM from `thbgm.dat` via `thbgm.fmt`; no ALSA/libpulse/cpal.
- **Gamepad:** pure-Rust `/dev/input/js*` non-blocking reader; no `libudev`.
- **Data/text:** `encoding_rs` (Shift-JIS/CP932), `image` (PNG/JPEG), `hound`,
  `zip` (installer), `sha2`, `thiserror`, `bitflags`, `bytemuck`, `libm`.

## Testing

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```

Unit tests cover cipher round-trips and archive building, LZSS round-trips, ANM
container/THTX parsing, ANM VM execution and draw emission, ECL call/frame and
host variable semantics, enemy spawn/ECL dispatch/motion/callback/scatter,
bullet patterns/transforms/cancellation and shot-damage integration, score save/load, replay save/parse, stage parsing,
SHT parsing, RNG sequence, input repeat/mapping, installer staging, and CLI
integration (`verify`/`install`/help).

## Maintainers

- [nicobm](https://github.com/nicobm)

## Thanks

- **[N0zoM1z0/th10](https://github.com/N0zoM1z0/th10)** for the C++ reconstruction of TH10 v1.00a used as the translation reference.
- **[nicobm/th06-rs](https://github.com/nicobm/th06-rs)**, **[nicobm/th07-rs](https://github.com/nicobm/th07-rs)**, and **[nicobm/th08-rs](https://github.com/nicobm/th08-rs)** for the shared Linux-only, Wayland-only, pure safe Rust architecture.
- **Team Shanghai Alice (ZUN)** for *東方風神録　～ Mountain of Faith.*

## Contributing

Questions and bug reports are welcome in [GitHub Issues](https://github.com/nicobm/th10-rs/issues). Pull requests are accepted; avoid adding copyrighted game data, keep the crate pure safe Rust, and make sure `cargo test` and `cargo clippy --all-targets -- -D warnings` pass before opening one.

## License

MIT. Copyright © 2026 Nicolás. This is an independent clean-room translation; Touhou Project and all game assets are © Team Shanghai Alice (ZUN). See [`LICENSE`](LICENSE). The C++ reconstruction reference is © N0zoM1z0 under the MIT license.
