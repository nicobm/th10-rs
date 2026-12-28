# Architecture

The crate separates deterministic logic from platform services, matching the
layout of `th06-rs`, `th07-rs` and `th08-rs`.

```text
bin/th10 ──► installer / startup / sources ──► formats (pure byte parsers)
   │
   └─► app (winit Wayland loop, pacing, TH10_INPUT/TH10_SHOT)
          ├─► platform (keymap, padmap, CSD font) + joystick
          ├─► render/gfx (wgpu pure Vulkan or pure OpenGL/EGL) ◄── out/drawlist::Recorder
          ├─► audio/audio (oxisound-pulse)
          └─► core (no I/O, no GPU, no audio device)
                 frontend  game_manager  game_state  player  enemy  bullet  item
                 anm  ecl  stage  input  rng  fmath  timer  chain  config
```

## Pure core rules

- `src/core` and `src/formats` never use `unsafe`, filesystem I/O, windows, GPU
  or audio devices.
- `src/formats` consumes or produces byte slices only.
- `src/core/anm.rs` records draw calls into `out::drawlist::Recorder`; it never
  touches wgpu.
- `src/audio/audio.rs` owns all PulseAudio/PipeWire socket work and mixing.
- `src/app.rs` owns the window, event loop, input snapshot and frame pacing;
  the window starts borderless fullscreen and restores a 1024×768 logical size
  when toggled to windowed mode;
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
   stage load: the selected `stageNN.std` and embedded background ANM are
   loaded into slot 4, the `stageNN.ecl` package database and its animation
   resources (`enemy.anm`, `stgenmNN.anm`) are loaded into slots 9.., the
   player ANM/`.sht` is loaded into slot 8, the stage BGM starts, and
   `GameManager` drives the stage timer/object VMs. Each gameplay frame runs
   `GameManager` → stage update → player update → player event dispatch →
   bomb update → enemy runtime/ECL update (receiving the bomb for auxiliary
   damage) → enemy firing/cancel/drop/laser event dispatch into the
   bullet/laser/item pools → laser update (with the synchronized ECL laser-id
   allocator) → bullet update → item update → ANM primary/secondary updates.
   Mode 3 exits cleanly;
   a failed stage load falls back to the mode-7 placeholder.
3. The frame is emitted into a `Recorder` (`Clear`, `Quad`, `Text`) — the front
   end draws ANM layers 0..19 from `title.anm`/`title_v.anm`; in a stage the
   app calls `Stage::draw_early`, layer 0 effects, `Stage::draw_late`, enemy/
   effect layers 1..8, the player main VM, layers 9..10, item VMs, layers
   11..12, laser beam/tip VMs, the six bullet draw buckets, layers 13..14,
   and layer 15/16/19
   (shots/options/screen effects) over the active stage camera and renders
   ANM modes 4–8 as camera-facing/projected/3D quads; modes 6 and 7 apply
   the exact published-stage-fog photo blend (`g_AnmPhotoBlend` aliases the
   published camera's `StageFogView`, and the stage publishes its camera
   position/fog into the ANM background camera globals whenever the camera is
   updated or installed); render mode 8 (`Draw3D`) emits per-vertex D3D9
   linear vertex-fog factors from eye-space depth and the renderer mixes RGB
   toward the fog colour after texture modulation while preserving alpha; the
   stage drawing sets a
   `Scissor(PLAYFIELD)` draw command so the renderer clips projected
   stage quads to the 384×448 playfield. Draw-chain callbacks mirror
   `AnmDrawCallbacks.cpp`: layer 14 clears screen shake and layers 15/16/19
   switch to the full-screen 640×480 UI camera with the scissor cleared, so
   the `front.anm` frame/sidebar and HUD VMs are not clipped to the playfield.
   Without title assets the app falls back to a diagnostic text frame — and
   `Gfx::render` renders it into a 640×480 `Rgba8Unorm` frame texture, then
   aspect-fits that texture onto the swapchain with linear-clamped
   presentation scaling (`Linear` + `ClampToEdge`) and a whole-pixel rounded,
   centered 4:3 viewport, matching th08-rs and the original D3D9 fullscreen
   look without stair-step aliasing at non-integer window scales. ANM sprites
   use the exact source UV rectangle from `AnmLoadedView::LoadSprite` and
   linear filtering by default (point filtering when the VM enables it);
   tiled/scrolling stage quads whose UVs extend outside [0,1] use repeat
   addressing to match D3D9's wrap state, while sprites whose UVs stay inside
   [0,1] use clamp-to-edge samplers so filtering cannot bleed the opposite
   texture border into an edge (the stray pixel bar above dialogue portraits).
4. `TH10_SHOT=<frame>` reads back the frame texture to `/tmp/th10_shot.png`
   (optionally resized to `TH10_SHOT_SIZE=WxH`) and exits.

## Automated verification mode (headless / fast-forward)

Only `tools/verify_gameplay.rs` sets these hooks; the normal binary path is
unchanged (visible fullscreen Wayland window and normal input):

- `TH10_HEADLESS=1` creates the window with `.with_visible(false)` and skips
  fullscreen requests and re-assertion, so no toplevel is mapped over the
  desktop (no `set_minimized(true)` flash workaround).
- `TH10_FAST_FRAMES=1` switches the `Pacer` to synthetic 60 Hz ticks (no
  wall-clock wait), and `Gfx::render` increments a logical frame counter,
  skips swapchain acquire/present on ordinary frames, and at
  `TH10_DUMP_AT_FRAME` renders the blit to an offscreen
  `RENDER_ATTACHMENT | COPY_SRC` texture and writes `TH10_DUMP_FRAME` as PNG
  (RGBA, converting BGRA surface formats on readback).
- `TH10_EXIT_AFTER_FRAMES` stops after that many rendered logical frames;
  `TH10_SCRIPT_KEYS` supplies frame-range key inputs (`start-end:key`, keys join
  with `+`; see `core::input::parse_key_ranges`). `TH10_FAST_BOOT` is accepted
  as a harness compatibility flag.
- `TH10_INPUT` remains the existing sequential `frames:mask` developer script;
  `TH10_SCRIPT_KEYS` overrides it when both are present for a frame.
- `tools/verify_gameplay.rs` runs every automated case in a temporary sandbox
  with hardlinks/symlinks to the user's real `th10.dat`/`thbgm.dat`, so config,
  score, log and replay writes stay out of the assets directory. It decodes the
  resulting PNGs and asserts non-black coverage, luma, color count, inter-frame
  visual differences and saved-state validity before reporting pass/fail.
- Long-run and diagnostic harness flags: `TH10_INVULN=1` keeps the player hit
  timer active for the scripted Stage 1 boss dialogue/spell-card case, and
  `TH10_SE_LOG=1` logs live BGM sample loads and SE voice triggers on the
  opened `oxisound-pulse` stream, and `TH10_VERIFY_ENDING=1` enters the real
  ending script/animation runtime directly for the ending capture case.
  `verify_gameplay` also writes a valid saved `.rpy` to exercise replay
  playback, uses replay playback to load stages 2-6, and uses an unlocked-score
  sandbox fixture to start the live Extra stage 7.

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
- `OP_RENDER_STATE` decodes one payload dword as two native u16 fields
  (`stateA = low word`, `stateB = high word`), matching
  `AnmRawInstructionView::renderStateWords`; this drives left/center/right and
  top/middle/bottom anchoring for both menus and HUD sprites.
- `AnmManager::add_vm` preserves `layer_next`/`layer_prev` because
  `InitializeVm` executes scripts and attaches child VMs before
  `AddVmVariant0`; clearing those links there would break interrupt propagation
  to title and menu children (covered by a regression test).
- Enemy ECL scripts run through the same deterministic `EclVmContext` with a
  per-enemy `EclHost` (operand selectors, variable slots, thread spawning,
  0x100–0x1B4 dispatcher). Effects owned by not-yet-translated pools are queued
  as ordered `EnemyEvent`s so RNG state and script order stay reproducible.
- `BulletManager` shares the global RNG with ANM/enemy scripts for random aim
  modes and stores its ANM VMs inline, executing/drawing them outside the
  manager VM lists just like the original. Transform timers and culling restore
  the exact D3D9 playfield bounds (`-192..192`, `-64..448`).
- `ItemManager` keeps the original 150 normal + 2048 delayed ring layout and
  emits ordered HUD/sound events for popups, power display and pickups while
  the GUI layer is still being translated. `PopupManager` consumes the
  `ValuePopup` events, maintains the 723-record/720-wrap pool and renders
  drifting digit sprites from `ascii.anm` after the gameplay layers.
- `Hud` owns the embedded `front.anm` score/high-score/life/power/spell VMs
  outside the ANM slot lists, executes them explicitly like `GuiView`, and is
  reset by the stage-reset host hook. `GameManagerHost::update_gui` passes the
  live score state for rolling score/extends, while item/player power events
  update the power display sprites. After the item update, the spell-panel
  slice ticks `EnemyGlobals.spell_timer`, decays the bonus, updates count/capture
  digits, advances spell-countdown HUD state from enemy callback seconds and
  updates the boss gauge/marker from `EnemyManager::boss_state` and ECL gauge
  markers (gauge segments and bar are manager VMs/draw rectangles on layer 15).
  Hud reset also creates the GuiView reset/caption VMs (front scripts 0/1 and
  stage logo slot-28 scripts 0/1 plus stage-title caption scripts).
  Spell starts also create the ascii panel frames, bullet panel/effect VMs,
  child duration values and stage-specific animation VMs; spell-panel effects
  smooth toward the boss position and stop on SpellEnd.
- `AnmManager::set_vm_sprite_with_anm_by_id` implements `SetSpriteWithAnm`:
  sprite lookup uses an explicit loaded ANM while leaving the VM's own
  `anm_file`/script identity intact (used by dialogue portrait sprite commands).
- ANM render mode 10 implements the original pulsing radial trail
  (`InitializePulsingRadialTrail`/`UpdatePulsingRadialTrail`/
  `DrawPulsingRadialTrail`): 33-vertex fan, 65 global-RNG initialization draws,
  UV scroll using the X velocity on both axes, per-rim radial drift clamped to
  ±1/15, rim alpha 0 with centre primary colour, duplicated closing vertex and
  the original accumulating rim-Z quirk.
- ANM render mode 9 generated strips follow the native `intVar0` count loop:
  `rotation.z` is the start angle, both vertices of a pair share that angle
  with radii `scaleX*0.5+scaleY` and `scaleY-scaleX*0.5`, positions are
  translated by `position + positionOffset` without an extra vertical offset,
  and the final pair copies pair 0 with the accumulated final V coordinate.
- The HUD and player draw faith gauge bars with the original geometry and
  colors: bottom-left HUD bar from `game_state.timer.current` with alpha from
  the first faith-digit VM, and the at-player auxiliary bar whose span the app
  enables when configuration option bit 0x80 is set and no
  boss/dialogue/result is active, matching `PlayerDrawCallbackBody`.
- `GameUiVmTransitionGlobals` implements the supervisor-overlay transition VMs
  (`GameUiVmInterrupts.cpp`): three layer-15 VMs from scripts 0/1/2, secondary
  viewport/capture defaults, and interrupt 1/2 fan-out with id clearing.
- `Supervisor` models `MainSupervisorView::UpdateGameMode`: numeric modes and
  owner actions are emitted as a `SupervisorStep` so the shell can apply
  create/delete/select-stage/release operations in order; mode 12 rewrites to
  mode 7 with initialization mode 1 and mode 15's unknown-previous path keeps
  the native goto-finish behavior.
- `ReplayRuntime` wraps the wire-format `Replay` with the original stage
  lifecycle: record mode snapshots the 0x34-byte GameManager configuration into
  `ReplayDataHeader.runtimeSnapshot`, allocates stage frame buffers and
  snapshots score/RNG/timer/rank/lives/rank-reset header values plus player
  position, position history, option mode and option replay pairs; playback
  mode raw-restores that configuration into `GameManager::configuration`,
  restores those state values and the player snapshot (rebuilding options and
  applying the shot-5 pair3 alias), and streams input records until exhaustion. The app owns one runtime across a
  run: mode 7 creates a recording, stage starts begin stage snapshots, gameplay
  appends masked input/auxiliary/flags records and FPS samples, Result/ReplaySave
  stamp completion/timestamp/name and write `replay/th10_XX.rpy`, and mode 12
  starts a playback stage with recorded inputs fed through the input binding.
  Playback also mirrors `ReplayProcessFrame` frame counting and 30-frame FPS
  cursor stepping; the app draws the current FPS at (383,450) with the
  original red/pink/white thresholds.
- `Dialogue` opcode 20 raises a stage-clear request consumed by the app: it
  updates stage clear profile counters/practice availability, applies the
  stage-6/Extra bonuses, advances stages 1–5, starts the stage-6 ending
  countdown (then constructs `EndingRuntime` with `eNN.msg`, seen/alternate
  flags and events) or opens the Extra completion result. The app owns the
  ending loop separately from gameplay, loading animation banks into slots
  29..32, running transitions, updating/persisting flags and returning to the
  title when finished. Game-over events open the result menu.
- `FrontEndController` also runs the practice and music-room screens. Practice
  builds its spell-history page through `RANK_KIND` and draws each row into
  text VMs created from `text.anm`; a host hook exists for the hidden
  keyboard-sequence unlock. The music room parses `musiccmt.txt` into path,
  title and 8 comment lines per track, animates row VMs with position
  interpolation, draws comment VMs (warning text for unseen tracks with the
  double-confirm gate), and persists track-seen bytes.
- `FrontEndController::update_idle_demo` runs before screen dispatch: after
  900 idle frames on either menu it loads the next `demo/demo*.rpy` preview,
  picks the first recorded stage, fills score-state character/shot/difficulty
  and asks the host to start demo playback, which sets mode 12.
- `FrontEndController` now runs the replay menu and replay-save screens:
  `ReplayPreview` carries the parsed replay header plus per-stage
  `score`/`unknown1b4` summaries so stage availability, next-stage scores and
  save-slot rows render without reloading files. Host callbacks abstract replay
  directory IO, stamping/saving the active replay and mode-12 launch, wired
  through the app's live `ReplayRuntime` playback path. Front-end text VM
  draws (`DrawTextLeft`/`DrawTextCentered`) rasterize through the startup
  `TextHelper` into the VM's shared ANM texture rectangle via
  `RecorderTextureUpload`, setting the visible bit like `DrawText*`.
- `ResultMenu` owns the calc-priority-9 pause/result controller and is wired
  into the live game loop through `ResultAppHost`: it updates before gameplay,
  freezes world updates while state != 0, creates pause/result VMs on the
  front/capture banks, draws its row overlay and returns to the title screen on
  quit choices. State 0
  watches pause input (and config pause flag) while game manager timer/chain
  gates pass; states 1..5 implement the pause and confirmation menus; states
  6..13/21 implement result opening, score registration (`unknown00`/GUI
  display sync, profile high-score insertion), ranking keyboard name entry,
  replay slot previews/naming, close transitions, and Return-from-game/ending
  frontend initialization modes 2 (replay list) / 3 (score entry). VM/audio/replay/transition
  effects go through `ResultHost`; profile score-table and last-name mutations
  are applied directly to `Statistics`. `draw_rows` emits the shadowed ASCII
  rows for app rendering.
- `HintOwner` parses `hint/hint_auto.txt` (kept for export) and
  `hint/hint_user.txt` (transient), consumes stage entries at ECL section
  changes (`EnemyGlobals.chapter` updates), spawns text VMs on the effect
  resource, and computes the proximity alpha fade around the player. Automatic
  and caution entries record into the export lists; hint mode 2 writes the
  regenerated auto file at exit.
- `EndingRuntime` executes `ending/end*.txt` streams: five text-row VMs on
  layer 15 receive decoded Shift-JIS rows, waits/skips follow the original
  frame gates, opcodes 7/8/15..17 preload ANM banks and spawn animation VMs,
  and music/transition/sound/script-switch requests are emitted as events for
  the app layer; seen/alternate unlock bits are tracked per ending index.
- `Dialogue` owns the stage message VM: `.msg` text payloads decode through
  the original XOR stream, portraits/name/text-box VMs live on layer 15 and
  text lines are emitted as renderer text overlays. ECL ECL_STAGE_CLEAR_BONUS
  events open the indexed message; ECL `StartDialog` also sets
  `EnemyGlobals.dialogue_waiting` synchronously so a following wait opcode in
  the same ECL update blocks until the stream ends (the boss is not spawned
  before the pre-battle dialogue closes).
- `AsciiManager` mirrors the ANM string queues (cleared each calc frame at
  priority 4) and draws regular/GUI strings with `ascii.anm` glyph sprites at
  the high/low draw priority points.
- `TransitionManager` owns the calc-priority-14 transition effect list and
  draws priority-sorted fade/dim/pulse rectangles (stage playfield fades
  below HUD/popups, screen fades above HUD); its shake offsets are published
  to `AnmManager::screen_shake_x/y` each frame. ECL screen-effect events spawn
  linear shake effects and the stage draw path spawns the 30-frame playfield
  fade.
- `SoundQueue` mirrors the global `SoundPlayerView` 12-slot queue: enemy,
  bullet, laser, item, player and HUD sound events are queued in event order
  with DirectSound-style pan samples, flushed at the end of the gameplay step
  through the recovered 47-entry cue table and played on the Pulse mixer.
- `FpsCounter` mirrors the shared `FpsCounterView`/`ReplayTimingSource`:
  `draw_fps_counter` runs once per rendered frame (sampling every 0.5 s,
  accumulating 60/currentFps lag unless the result-menu gate is active,
  drawing the `%2.1ffps` small-font readout at (590,470)); its `currentFps`
  supplies recorded replay FPS bytes and its lag ratio supplies replay
  `slowRate` and result/score-entry `slowdownRate`.
- Replay playback uses `ReplayRuntime::playback_frame_control`: holding skip
  (0x100) when the replay frame counter is not a multiple of four restarts
  the per-frame step, mirroring the native chain return 6.
- The snapshot input edge (`0x800`, Home/P) writes the first unused
  `snapshot/th000.bmp`..`th999.bmp` from the rendered frame using a 24-bit
  bottom-up BGR BMP encoder, matching `MainTakeScreenshot`/`MainScreenshotWorker`.
- `AnmManager::service_capture_to_texture` runs after each rendered frame
  when `RequestCaptureRectangle` is pending: it reads the 640x480 frame and
  copies the playfield source rectangle into the destination crop of the
  capture ANM render-target texture, so the pause/result secondary VM displays
  the captured playfield on the following frame. `MainServiceAnmScreenshots`
  services texture requests first and then surface requests
  (`capture_anm_index`, including UI-transition surface index 8): the
  transition viewport rectangle is captured into a fresh primary surface of
  the manager's 32-slot surface table (`surfaces`, `secondary_surfaces`,
  `surface_info`) and mirrored into its offscreen backup; `preload_surface`,
  `load_surface`, `release_surface`, `capture_to_surface` and both
  `copy_surface_to_backbuffer` routes follow the target lifecycle, including
  lazy primary restoration from the backup and ending teardown releasing
  surface 0.
- `GUI_MSG_COMPLETE_STAGE` runs practice unlocks unless Extra difficulty 4;
  stage 6/7 award faith/power bonuses even in replay playback but only
  non-playback clears spawn the ending/result transition and increment the
  full-clear counter. Stages 1-5 advance selectedStage for both normal and
  replay playback (`nextStage` stays the run start).
- Result/pause transition requests map to supervisor modes: 4 returns to the
  title frontend, 10 performs `SelectNextStage` (selected = nextStage, which
  stays at the run's starting stage), and 13 retries the current stage; both
  reset the score state through `begin_new_game_session` and start a fresh
  replay recording. New-game frontend launches (mode 7) and replay launches
  (mode 12) also run the same reset before the first stage (mode 12 skips the
  session_starts increment and then restores replay header state).
- Player update mirrors the `Player.cpp` global gates: `g_PlayerDrawGate10`
  aliases the EnemyManager (`value10` = specialEnemySlots[0], `value60` =
  activeEnemyCount), `g_PlayerDrawGate9EB8` aliases `GuiView.message`, and
  `g_PlayerRuntimeGateValue` aliases `g_PlayerLivesDisplayCount`. Active
  enemies gate focus/option follow speed, rank gain, firing cadence and
  at-player gauge drawing and as the bomb auxiliary damage gate
  (`GetDamageAtPosition`'s boss-present `value10`); the draw gate reads the
  restored `GameManager::configuration.options` bit 0x80, so replay playback
  uses the recorded configuration snapshot rather than the current cfg; dialogue suppresses direct
  hits, firing, type-3 shots and bomb/power-transition input
  (`g_PlayerDrawGate9EB8->value9EB8 == 0` in the state-1 bomb block); replay
  playback suppresses death cautions. Focused mode owns a
  layer-9 bullet.anm script 0x160 VM positioned through `SetVmPosition` and
  interrupted or marked for deletion when focus ends.
- `Hud::show_stage_clear_caption` replaces `specialVmId9E14` with front.anm
  script 0x4c on layer 15 when stages 1-5 clear (the same slot as spell
  score/miss notices).
- `Hud::show_special_notice` owns `GuiView::specialVmId9E18`: power
  overflow (AddPower overshoot) and life extend create layer-15 scripts 0x49
  / 0x4b, deleting the previous notice; `Hud::cleanup` releases all
  manager-owned HUD VMs when a stage session is replaced.
- HUD stage-element updates run with the same dialogue gate as `Gui.cpp`:
  an active dialogue hides the spell countdown and interrupts/clears the boss
  gauge VM/values while the boss-position marker phase still updates.
- `SoundCommandQueue` mirrors `SoundPlayerView::commandQueue`: front-end,
  gameplay, result and ending music requests enqueue FIFO commands
  (preload/load/stop/release/fade/pause/unpause) with 16 preload slots; the
  app calls `Audio::service_bgm_fades` once per update frame and
  `Audio::process_sound_commands` after the update chain, matching the main
  supervisor and render chain order.
- Player death/respawn, bomb input and shot/field-effect interactions publish
  ordered `PlayerEvent`s (item bursts, bullet/laser cancellation requests,
  spell-bonus invalidation, sound cues, power display updates, game-over); the
  app forwards them to the item/bullet/laser/enemy managers before the enemy
  update of the same frame. `BombController` mirrors the original 0x48-byte
  owner and is also passed read-only into enemy damage resolution for the
  auxiliary `GetDamageAtPosition` contribution.
- `LaserManager` mirrors the original single linked pool and embedded beam/tip
  VMs; enemy ECL allocates laser ids from a snapshot synchronized immediately
  before the enemy update so beam creation can write its id back to the script
  synchronously while the app-owned pool remains the single storage owner.
  Pattern cancellation/reflection emits child straight-laser requests in the
  original order and publishes item/sound events through `LaserEvent`.
