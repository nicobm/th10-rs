# Translation status

Reference: `N0zoM1z0/th10` C++ reconstruction (TH10 v1.00a). Each row names
the C++ files translated so far and the remaining subsystems.

## Translated and tested

| Rust module | C++ source | Notes |
| --- | --- | --- |
| `formats/archive.rs` | `PbgArchive.cpp`, `PbgFile.cpp`, `ResFile.cpp` | THA1 header/table/entries, 8 cipher profiles, external-memory abstraction replaced by slice I/O |
| `formats/crypt.rs` | `FileSystem.cpp` (`Decrypt`, `Encrypt`) | Exact block permutation/key schedule, round-trip tests |
| `formats/lzss.rs` | `Decompress.cpp`, `Lzss.cpp` | Exact decoder and tree encoder, round-trip tests |
| `formats/cfg.rs` | `GameConfiguration.hpp`, `GameManagerLifecycle.cpp`, `MainConfiguration.cpp` | 0x34 defaults/validation/serialization |
| `formats/score.rs` | `GameStatistics*.cpp` | Header/CR records/ST tail, checksums, compression/encryption, defaults, flat front-end profile byte/int helpers (`0x1d882` endings/unlocks/practice availability) |
| `formats/replay.rs` | `ReplayManager.cpp` | Wire v5 header/payload, stage records/fps, USER blocks, save/parse |
| `formats/anm.rs` | `AnmManager.cpp` (`ReadAnmEntries`, `LoadTextureData`) | Entry v4, sprites, scripts, THTX decode |
| `formats/ecl.rs` | `EclVm.cpp` (`AddScriptData`, `FindSubroutine`), `Enemy.cpp` (`LoadPackage`) | SCPT v1 database, include ANIM/ECLI, instruction accessors |
| `formats/std.rs` | `StageLifecycle.cpp`, `StageScript.cpp`, `StageDraw.cpp` | Stage header, objects/primitives, instances, script instructions |
| `formats/sht.rs` | `Player.cpp` (`PlayerLoadOptionData`) | Header, 10+10 option position records at +0x20/+0x98, entry table, 0x34 descriptors |
| `formats/thbgm.rs` | `SoundFormat.hpp`, `Sound.cpp` | 0x34 track records, ZWAV probe |
| `core/rng.rs` | `RandomMath.cpp`, `RandomAdvance.cpp` | Exact 16/32/f32/signed/skip-pair formulas |
| `core/fmath.rs` | `AnmManager.cpp` helpers | `AddNormalizeAngle`, `CalculateAnmInterpolation`, pinned libm |
| `core/input.rs` | `InputPolling.cpp`, `InputState.cpp` | VK/DIK words, `MergeJoystickInput`, `PollInputFrame` 26/8 repeat, debug repeat |
| `core/chain.rs` | `Chain.cpp` | Priority lists, enabled flags, return-value dispatcher |
| `core/anm.rs` | `AnmManager.cpp` | VM script executor (including per-VM left/centered/right text overlays with color/alpha modulation), (opcodes -1..92), variables, interpolation objects, children (retained across `AddVmVariant0`), draw layers, 2D draw paths, camera-facing/projected/3D render modes 4–8, texture loading, VM id/child/flag helpers |
| `core/ecl.rs` | `EclVm.cpp` | Tagged stack, frames, CALL/RETURN, jumps, math, comparisons, trig, FORMAT hooks, host trait |
| `core/stage.rs` | `StageScript.cpp`, `StageLifecycle.cpp`, `StageCameraDefaults.cpp` | Stage script opcodes 0..14, camera/fog interpolation, object VMs, instance drawing, early/late draws |
| `core/game_state.rs` | `GameScoreState.hpp`, `GuiScoreDisplay.cpp`, `ItemManager.cpp`, `SupervisorModes.cpp` | Score/faith/power/lives/rank/timer state and methods; aliases `g_ReplayCharacter`/`g_ReplayShotType`/`g_ReplayDifficulty` |
| `core/frontend.rs` | `FrontEnd.cpp`, `FrontEndLaunch.cpp`, `FrontEnd.hpp`, `FrontEndLifecycle.cpp` | Cursor (`0xd8` layout), main menu/title flow, options/volume display, key config swap/commit, difficulty/character/shot type/stage selection, replay file/stage screens (25 slots + `replay/th10_ud????.rpy` extras, stage availability masking, mode-12 launch fields, `DrawReplay` rows), replay-save screen (slot list, keyboard name entry, save/rename profile last-name, closing cleanup, `DrawReplaySave` rows), practice screen (difficulty/page/shot cursors, RANK_KIND page counts, 10 text-row VMs, `RefreshPracticeRecords`, score table/session summary `DrawPractice` rows, secret unlock hook), music room (`musiccmt.txt` `@`/line parser, 8 comment VMs, animated track rows, locked-track warning flow, seen-byte persistence, title-music restore), score-entry screen (`InsertCompletedRunScore` at stage 8, 30-row cursor, name/keyboard editing, profile last-name, `DrawScoreEntry` rows, ReplaySave handoff), mode requests, host trait for ANM/audio/replay previews/text VMs |
| `core/game_manager.rs` | `GameManager.cpp`, `GameManager.hpp`, `GameStageDescriptor.hpp`, `SupervisorModes.cpp` route table | Mode flags, stage timer, reset/menu-transition/fail paths, frame counters, faith-decay gate, stage descriptor table (`stage01`–`stage07`, music/ECL paths) via host trait |
| `core/player.rs` | `Player.cpp`, `Player.hpp`, `PlayerShotTracking.cpp`, `PlayerCollision.cpp` | `PlayerInitialize` state, `.sht` speed table math, 8-way movement/focus mode/clamping, option history + offsets + focus interpolation, Reimu/Marisa option rebuild (primary/secondary VMs), `PlayerEmitShotRows`/`SpawnShot`/`PlayerUpdateShots`, shot motion snapping, input shot cadence, draw VM and option/shot VM placement, shot spawn/update callbacks (acquire target, track enemy, set option origin), `CalculateDamageToTarget` shot + bomb-auxiliary + field-effect-row damage/scoring, `CheckPlayerCollision`/`CheckLaserContact`/`PlayerHandleCollisionHit`, state 4 death timer → state 2 power loss/items → state 0 respawn rise → state 1 recovery, respawn/recovery bullet & laser cancel events and game-over request |
| `core/bomb.rs` | `ScriptViewerBombCreate.cpp`, `ScriptViewerBombEmit.cpp`, `Player.cpp` (`StartPowerTransition`, `GetDamageAtPosition`) | 0x48-byte bomb owner layout, power-transition start (script 400/407/441, sound cue 38, power display, spell-bonus invalidation, rank penalty, damage mode), mode-1 VM follow/drift and bullet/laser pattern cancellation, special spell-ID handling, auxiliary damage calculation inside/outside the radius |
| `core/hud.rs` | `Gui.cpp` (`GameResetGui`, `UpdateStageElements`/`DrawStageElements` HUD slices), `GuiDraw.cpp`, `GuiScoreDisplay.cpp`, `ItemManager.cpp` (`UpdatePowerDisplay`), `SpellPanel.cpp`, `SpellPanelDraw.cpp`, `GuiSpellNotice.cpp`, `PlayerHudStartSpell.cpp` | Embedded HUD VM ownership for score/high-score digits (scripts 10..29), life icons (30..38), power display (47..50), spell score/count digits (58..70), spell countdown digits (80..81), boss position marker (ascii script 0), boss gauge/segment manager VMs (front 0x5b..0x64/0x85..0x8d) and manager-owned score-notice VMs (0x47/0x48 + 0x27..0x2e); rolling score/extends, spell bonus decay after 300 frames with flag-8 skip, spell panel hide/show interrupts by player Y, capture/attempt count sprites, countdown warning interrupts, bonus/miss notices, boss gauge target/display smoothing, ECL marker sync, player-position hide/show phases, boss marker threshold interrupts/alpha and bar drawing, bottom-left faith counter alt display (scripts 51..57, five digit sprites, interrupt 2/3 phases), reset/caption VMs (front scripts 0/1, stage logo ANM slot 28 captions scripts 0/1, stage title scripts 0x66+stage/0x6b+stage), spell panel frame/effect VMs (ascii 1/2, bullet 417/415/416/427, stage-selected stage VMs scripts, managed effect position smoothing, stage VMs execution/draw), embedded VM execution/drawing and frame timer advance; spell-name text VM pending text renderer |
| `core/sound.rs` | `EnemySoundQueue.hpp`, `Sound.cpp` (`QueueSoundSample`, `QueueSoundCue`, flush loop), `EnemyEclDispatcher.cpp` (queue methods) | 47 exact sound definitions (source sample/volume/lifetime), 12-slot effect queue with duplicate pan accumulation (128-sample cap), world-X pan quantization (`*5.2083335`), flush pan averaging and sfx-volume cubic attenuation scaling to voice requests |
| `core/transition.rs` | `TransitionEffect.cpp`, `TransitionEffect.hpp` | Nine callback kinds (0..8): screen/playfield fade-out/fade-in, linear shake with custom RNG draws, envelope shake with three phases and result-manager pause flags, multi-pulse overlay, dim screen/playfield with release fade; priority-sorted colored rectangle draws and shake offset publication |
| `core/result.rs` | `FrontEnd.cpp` (`ResultMenuUpdate`, `ResultMenuUpdateResult`, `ResultMenuUpdatePause`, `ResultMenuOpenPause`, `ResultMenuOpenGameOver`, `GameCompleteStageTransition`, `ResultMenuResume`, `ResultMenuClose`, `ResultMenuPrepareScore`, `ResultMenuDrawRows`, `ResultMenuDrawNameEntry`, `FrontEndInsertScore`), `ResultMenu.hpp`, `ResultMenuLifecycle.cpp`, `ResultMenuCleanup.cpp` | Pause menu states 0..5 (open/choosing/close/confirm/substates, resume/return/quit, shortcuts), result states 6..13/21 (opening, score finalize/register, save-choice menu, replay slot list, replay/score name grids, close transitions), context gating, high-score insertion/shift/profile layout, replay filename/preview/save, cursor/keyboard movement, row/name overlay draw layout and cleanup |
| `core/hint.rs` | `Hint.cpp`, `HintLoad.cpp` (`HintOwnerView`, `LoadHintFile`, `ExportAutomaticHints`, `ConsumeEntries`, `Update`, `AddAutomaticEntry`, `AddCaution`) | Line-oriented CP932 hint script parser (LF-first line reads, comment/whitespace trimming, colon splitting, quote extraction, numeric/float parsing, base/alignment lookup, scale clamp, color/alpha merging, 255-entry stage cap, version clear), auto-export writer with original header/comments/timestamp/negative-remaining quirk, ten-slot display VM pool with script slot+2/slot+12 selection, glyph-size/scale-interpolation setup, player-proximity alpha fade, automatic/caution entry recording/decrement, text overlay draw |
| `core/ending.rs` | `Ending.cpp` (`EndingView::Initialize`/`Update`/`LoadScript`, `EndingTextVmView::Run`/`Tick`/`LoadAnimation`) | Ending index from character/shot/continue/difficulty, seen/alternate unlock flags, script start offset + `[u16 time][u8 opcode][u8 len]` stream, five text-row VMs (glyph 16×16, script 0x42+i, layer 15, text flag 2), opcode 3 text rows/clear, opcodes 5/6 wait frames with press/advance-hold 6-frame skip and sound cue, opcode 7 async ANM bank preload + resources, opcodes 8/15..17 animation VM creation and difficulty selection, color/music/transition/sound-command/script-switch opcodes, view skip-frame gate, text overlay drawing and cleanup |
| `core/replay_runtime.rs` | `ReplayManager.cpp` (`Initialize`, `BeginStage`, `ProcessFrame`/frame records, `LoadReplay`/`SaveReplay` lifecycle) | Record/playback mode state over the `.rpy` format: stage frame buffer creation, score/RNG/power/faith/timer/rank header snapshots, frame record append + FPS samples, playback session/config restore and input-record streaming/exhaustion, save through the exact wire writer |
| `core/message.rs` | `GuiMessage.cpp` (`GuiMessageVmView` ctor), `Gui.cpp` (`GuiMessageVmView::Run`), `GuiMessageLeaves.cpp` (`Fn00417010`), `EnemyEclDispatcher.cpp` (`EnemyReadDialog`) | `.msg` 8-byte index table offsets and variable instruction stream, XOR-key text decode, dialogue lifetime/instruction/wait timers, input cooldown/skippable flag, opcodes 0..23 (text lines/alternating, side switching, wait/skip, text box/portrait/name VMs, hide/exit interrupts, complete-stage/event hooks), Shift-JIS text rendering overlay and VM cleanup |
| `core/ascii.rs` | `AnmManager.cpp` (`AsciiManagerView` lifecycle, string queues, `AsciiManagerDrawStrings`, `AsciiManagerDrawGuiStrings`) | 256 regular + 64 GUI string queues with color/scale/viewport/small-font/shadow state, wrapping frame counter reset, ascii.anm glyph bank selection (`smallFont*0x62 + ch-' '`), space/newline layout, shadow offset and no-rotation glyph drawing |
| `core/popup.rs` | `ScriptViewerPopupCreate.cpp`, `ScriptViewerOwners.hpp` | 723 popup records (720-entry insertion wrap), decimal/negative digit encoding, timer/color/position state, half-speed upward drift with 60-tick expiry, distance-based alpha fade and ascii.anm digit sprite selection across normal/flash phases, rendered as no-rotation sprites |
| `core/laser.rs` | `EnemyLaser.cpp`, `EnemyLaserManager.cpp`, `EnemyLaserUpdateList.cpp`, `LaserInitialize.cpp`, `LaserScript.cpp`, `LaserLine.cpp`, `LaserLinePoint.cpp`, `LaserType1.cpp`, `LaserClear.cpp`, `LaserType1Clear.cpp`, `EnemyLaserPatternCancel.cpp` | 256-entry ordered laser pool with synchronized ECL id allocation, type-0 straight lasers (18-command behavior program, vector acceleration, turn/deceleration, reflection, terminal/field culling, hold delay), type-1 timed lasers (wait/grow/hold/shrink, angular velocity, boss follow), embedded beam/tip ANM VMs and drawing, player contact/graze/death handling, oriented point tests, pattern-cancel splitting for box/circle sweeps, whole-beam clear with item conversion, ECL set-position/vector/scalar commands |
| `core/enemy.rs` | `Enemy.cpp`, `EnemyEclDispatcher.cpp`, `EnemyMotion.cpp`, `EnemyCallback.cpp` | `EnemyManager` spawn/update/destruction/clear, enemy runtime motion + position/scalar interpolations, visibility culling/bounds/facing animation, damage/callback threshold resolution, death finalize + item scatter RNG/events, full 0x100–0x1B4 ECL dispatcher (create/animation/motion/shooters/drops/life/boss-spell/rank/difficulty/laser events), managed VM creation and drawing setup |
| `core/bullet.rs` | `BulletManager.cpp`, `BulletRuntime.cpp`, `BulletTransform.cpp`, `BulletLifecycle.cpp`, `BulletCancelArea.cpp`, `BulletDraw.cpp` | 2000-bullet rotating pool + sentinel, `SpawnBulletPattern`/`SpawnSingleBullet` aim modes and RNG, 18-record transform program (decelerate/accelerate/direction changes/bounce/wrap/wait/homing/child patterns/despawn/jump), player collision, cull/wrap updates, cancel-record/area/pattern with palettes and item events, bucket drawing |
| `core/item.rs` | `ItemManager.cpp`, `ItemManagerUpdate.cpp`, `ItemManager.hpp` | 150 normal items + 2048 delayed kind-8 ring, clamped spawning and VM scripts, gravity/attraction/collection-box states, focused/unfocused pickup bounds, all pickup kinds (power/point/faith/life), power-item conversion, pickup/power/sound events and item sprite drawing |
| `app.rs` (`RuntimeHost`, `GameRuntimeHost`, `ResultAppHost`) | `Main.cpp` front-end/game wiring | Loads `title.anm` (slot 25) / `title_v.anm` (slot 26), runs front-end update before ANM update, handles mode 7 by loading `stageNN.std` + background ANM into slot 4, `pl00/01.anm` + `.sht` into slot 8, enemy ECL/package ANMs into slots 9.. and stage logo ANM into slot 28, runs stage/player/bomb/enemy/laser/bullet/item updates and ANM primary/secondary updates, routes player/enemy firing/cancel/drop/laser events into the bomb/laser/bullet/item pools and item value-popup/power-display events into the popup/HUD state, routes enemy/bullet/player/item/laser sound events through the shared sound queue and flushes voices to the Pulse mixer, updates the ResultMenu pause/result controller each gameplay frame through ResultAppHost (front/capture VM creation, interrupts, score/name/replay callbacks), freezes gameplay updates while a pause/result state is active, draws result text rows, handles return-to-title cleanup/reset, loads stage hint files by config mode and updates/draws hint slots with player proximity and death cautions, exports auto hints on exit in mode 2, loads per-character `.msg` files, consumes ECL dialog-start events, updates/draws the dialogue VM while holding enemy `dialogue_waiting`, updates/draws the AsciiManager string queues, handles spell start/end events handles spell start/end events (statistics attempts/captures, panel VMs, notices, cue sounds), runs transition updates/shake publication and stage fade spawning, runs HUD score/spell/boss-gauge/stage-element updates in callback order, draws stage early/late + gameplay ANM layers + transitions + player/laser/item/bullet/shot/popup/HUD layers with playfield scissor, persists config/score |
| `platform/*`, `joystick.rs`, `pacer.rs`, `crashlog.rs` | platform equivalents | Wayland-only keyboard/CSD font, Linux js reader, 60 Hz pacer |
| `installer.rs`, `startup.rs`, `sources.rs`, `settings.rs` | `Main.cpp` startup/config paths | `verify`/`install`, XDG paths, `th10.dat` resolution |
| `render/gfx.rs`, `render/text.rs` | D3D9 renderer replacement | wgpu 30 Vulkan, 640×480 frame, textures, quads, text, capture |
| `audio/audio.rs` | `Sound.cpp`, `ZWave.cpp`, `Midi.cpp` | oxisound-pulse mixer, 37 SE WAVs, `thbgm.dat` loop streaming |

## Next translation phases

Priority order for continuing the port:

1. **World/game supervisor** (`GameManager.cpp`, `Main.cpp`, `Startup.cpp`,
   `GameManagerLifecycle.cpp`, `GameStartupRuntime.cpp`): the core
   `GameManager` state machine, stage descriptor table, stage timer, stage
   loading/drawing and enemy ECL spawning are translated. Remaining: full
   `SupervisorModes` mode graph, `GameManagerInitialize`/cleanup pool ownership,
   Gui/Result/Ending transitions.
2. **FrontEnd remaining screens** (`FrontEnd.cpp`): the title/main menu,
   options, key config and difficulty → character → shot type (→ stage) flow
   are translated and wired to real `title.anm` assets. Still pending from
   `FrontEnd.cpp`: Replay, Practice, Music Room, Score Entry, Replay Save,
   AsciiManager stage score drawing, idle demo playback, controller-button
   capture for key config, and the full supervisor mode counter paths.
3. **Player remaining** (`Player.cpp`, `PlayerCollision.cpp`,
   `PlayerShotTracking.cpp`, `PlayerHudStartSpell.cpp`,
   `ScriptViewerBomb*.cpp`): movement, focus, option placement, `.sht` shot
   emission/update, shot callbacks, field-effect rows, hit/death/respawn
   states, target-damage/collision queries and the bomb/power-transition
   controller are translated. Still pending: auxiliary draw/update gates tied
   to GUI state, HUD power/option animations and spell declarations.
4. **Enemy + ECL dispatcher** (`Enemy.cpp`, `EnemyEclDispatcher.cpp`,
   `EnemyMotion.cpp`, `EnemyCallback.cpp`, `EnemyLaser*.cpp`): the manager,
   runtime, operands and 0x100..0x1B4 dispatcher are translated; bullet
   patterns, lasers, items and drops are consumed by `core/bullet.rs`,
   `core/laser.rs` and `core/item.rs`. Still pending: dialogue/GUI side
   effects referenced by the typed events.
5. **Item manager remaining** (`ItemManager*.cpp`, `ItemPowerDisplay.hpp`):
   the item pool, delayed kind-8 ring, attraction/pickup logic, reward
   updates and item VM rendering are translated; HUD value popups, power
   display sprites and the FPS/update gates remain to be wired to Gui.
6. **GUI/HUD/text** (`Gui.cpp` 2.4k lines, `AsciiManager` in `AnmManager.cpp`,
   `TextRenderer.cpp`, `SpellPanel.cpp`, `Hint.cpp`, `GameUiVmInterrupts.cpp`).
7. **Replay runtime** (`ReplayManager.cpp` full record/playback integration,
   `ReplayStage*.cpp`), **Result/Ending** (`ResultMenu*.cpp`, `Ending.cpp`),
   **Transition effects** (`TransitionEffect.cpp`).
8. **Remaining ANM render modes** (4..8 3D/camera-facing/photo blend paths,
   texture capture regions) against `AnmDrawCallbacks.cpp`/`StageDraw.cpp`.

The reference decomposition's `DecomphelpLeafAccessors.cpp` (~7k lines of
generated x86 register-ABI leaf functions) has no direct semantic equivalent in
safe Rust; its observable effects belong to the owning structs/methods above.
