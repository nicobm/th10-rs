# Translation status

Reference: `N0zoM1z0/th10` C++ reconstruction (TH10 v1.00a). This is the initial
milestone; each row names the C++ files translated so far and the remaining
subsystems.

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
| `formats/sht.rs` | `Player.cpp` (`PlayerLoadOptionData`) | Header, entry table, 0x34 descriptors |
| `formats/thbgm.rs` | `SoundFormat.hpp`, `Sound.cpp` | 0x34 track records, ZWAV probe |
| `core/rng.rs` | `RandomMath.cpp`, `RandomAdvance.cpp` | Exact 16/32/f32/signed/skip-pair formulas |
| `core/fmath.rs` | `AnmManager.cpp` helpers | `AddNormalizeAngle`, `CalculateAnmInterpolation`, pinned libm |
| `core/input.rs` | `InputPolling.cpp`, `InputState.cpp` | VK/DIK words, `MergeJoystickInput`, `PollInputFrame` 26/8 repeat, debug repeat |
| `core/chain.rs` | `Chain.cpp` | Priority lists, enabled flags, return-value dispatcher |
| `core/anm.rs` | `AnmManager.cpp` | VM script executor (opcodes -1..92), variables, interpolation objects, children (retained across `AddVmVariant0`), draw layers, 2D draw paths, texture loading, VM id/child/flag helpers |
| `core/ecl.rs` | `EclVm.cpp` | Tagged stack, frames, CALL/RETURN, jumps, math, comparisons, trig, FORMAT hooks, host trait |
| `core/stage.rs` | `StageScript.cpp`, `StageLifecycle.cpp`, `StageCameraDefaults.cpp` | Stage script opcodes 0..14, camera/fog interpolation, object VMs, instance drawing, early/late draws |
| `core/game_state.rs` | `GameScoreState.hpp`, `GuiScoreDisplay.cpp`, `ItemManager.cpp`, `SupervisorModes.cpp` | Score/faith/power/lives/rank/timer state and methods; aliases `g_ReplayCharacter`/`g_ReplayShotType`/`g_ReplayDifficulty` |
| `core/frontend.rs` | `FrontEnd.cpp`, `FrontEndLaunch.cpp`, `FrontEnd.hpp`, `FrontEndLifecycle.cpp` | Cursor (`0xd8` layout), main menu/title flow, options/volume display, key config swap/commit, difficulty/character/shot type/stage selection, mode requests, host trait for ANM/audio |
| `app.rs` (`RuntimeHost`) | `Main.cpp` front-end wiring | Loads `title.anm` (slot 25) / `title_v.anm` (slot 26), runs front-end update before ANM update, draws all 20 layers, persists config/score |
| `platform/*`, `joystick.rs`, `pacer.rs`, `crashlog.rs` | platform equivalents | Wayland-only keyboard/CSD font, Linux js reader, 60 Hz pacer |
| `installer.rs`, `startup.rs`, `sources.rs`, `settings.rs` | `Main.cpp` startup/config paths | `verify`/`install`, XDG paths, `th10.dat` resolution |
| `render/gfx.rs`, `render/text.rs` | D3D9 renderer replacement | wgpu 30 Vulkan, 640×480 frame, textures, quads, text, capture |
| `audio/audio.rs` | `Sound.cpp`, `ZWave.cpp`, `Midi.cpp` | oxisound-pulse mixer, 37 SE WAVs, `thbgm.dat` loop streaming |

## Next translation phases

Priority order for continuing the port:

1. **World/game supervisor** (`GameManager.cpp`, `Main.cpp`, `Startup.cpp`,
   `GameManagerLifecycle.cpp`, `GameStartupRuntime.cpp`): mode switching,
   startup worker, chain registration, `GameManagerUpdate`, stage loading.
2. **FrontEnd remaining screens** (`FrontEnd.cpp`): the title/main menu,
   options, key config and difficulty → character → shot type (→ stage) flow
   are translated and wired to real `title.anm` assets. Still pending from
   `FrontEnd.cpp`: Replay, Practice, Music Room, Score Entry, Replay Save,
   AsciiManager stage score drawing, idle demo playback, controller-button
   capture for key config, and the full supervisor mode counter paths.
3. **Player** (`Player.cpp`, `Player.hpp`, `PlayerCollision.cpp`,
   `PlayerShotTracking.cpp`, `PlayerHudStartSpell.cpp`): movement, shot data,
   option rebuild, shot pool, hit detection, death/bomb.
4. **Enemy + ECL dispatcher** (`Enemy.cpp`, `EnemyEclDispatcher.cpp`,
   `EnemyMotion.cpp`, `EnemyCallback.cpp`, `EnemyLaser*.cpp`): ~6k lines of
   enemy-specific ECL opcodes (0x100..0x1B4), bullet patterns, lasers, drops.
5. **Bullet + item managers** (`BulletManager.cpp`, `Bullet*.cpp`,
   `ItemManager*.cpp`): pools, transforms, cancellation, items, score state.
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
