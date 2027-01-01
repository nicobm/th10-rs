//! Window and frame loop on winit (Wayland-only), wgpu (pure Vulkan by default
//! or pure OpenGL/EGL with the `gl` feature) and oxisound-pulse audio.
//!
//! Direct startup resolves the game folder, loads `th10.cfg`,
//! `scoreth10.dat`, the `th10.dat` archive and the ANM resources (`title.anm`,
//! `title_v.anm`, `front.anm`, `ascii.anm`, `text.anm`, `capture.anm`,
//! `bullet.anm`), polls the TH10 input binding (keyboard + joystick + scripted
//! `TH10_INPUT`), and drives the translated `core::frontend` state machine on
//! the original title/main-menu/options/selection ANMs. Without title assets
//! it falls back to a diagnostic title frame. Gameplay state machines and the
//! remaining front-end screens are the next translation milestone.

use std::sync::Arc;
use std::time::Instant;

use crate::audio::audio::Audio;
use crate::core::anm::{AnmManager, F_DRAW_ENABLED, F_VISIBLE, LoadedId};
use crate::core::ascii::AsciiManager;
use crate::core::bomb::BombController;
use crate::core::bullet::{BulletEvent, BulletManager};
use crate::core::item::{ItemEvent, ItemManager};
use crate::core::hint::{HintDate, HintOwner};
use crate::core::message::Dialogue;
use crate::core::result::{
    ReplayPreview, ResultContext, ResultHost, ResultMenu, ResultVmResource,
};
use crate::core::laser::{
    LaserEvent, LaserManager, StraightLaserRequest, TimedLaserRequest,
};
use crate::core::config::Config;
use crate::core::hud::Hud;
use crate::core::frontend::{
    FRONT_END_FLAG_DEMO_TRANSITION, FRONT_END_RENDER_LAYER, FrontEndController, FrontEndHost,
    FrontEndScreen, MUSIC_SEEN_OFFSET,
};
use crate::core::game_manager::{
    GameManager, GameManagerHost, STAGES, stage_descriptor,
};
use crate::core::ending::{EndingEvent, EndingRuntime};
use crate::core::timing::FpsCounter;
use crate::core::enemy::{EnemyEvent, EnemyManager, EnemyWorld, load_ecl_database};
use crate::core::input::{PAUSE, poll_input_frame, replay_record_input};
use crate::core::player::{Player, PlayerEvent};
use crate::core::replay_runtime::{ReplayMode, ReplayRuntime};
use crate::core::popup::PopupManager;
use crate::core::rng::Rng;
use crate::core::sound::{
    SOUND_COMMAND_FADE_BGM, SOUND_COMMAND_RELEASE_BGM, SOUND_COMMAND_STOP_BGM, SoundQueue,
    scaled_sound_fade_argument,
};
use crate::core::stage::Stage;
use crate::core::transition::TransitionManager;
use crate::formats::ecl::EclFile;
use crate::formats::score::Statistics;
use crate::formats::sht::{PlayerOptionData, SHOT_DATA_FILENAMES};
use crate::formats::std::StageData;
use crate::joystick::Joystick;
use crate::out::drawlist::{Recorder, Renderer};
use crate::pacer::{Pacer, Tick};
#[cfg(feature = "platform")]
use crate::platform::Keyboard;
#[cfg(feature = "platform")]
use crate::render::gfx::Gfx;
use crate::render::text::{RecorderTextureUpload, TextHelper, TextRect};
use crate::settings::Settings;
use crate::sources::Source;
#[cfg(feature = "platform")]
use winit::application::ApplicationHandler;
#[cfg(feature = "platform")]
use winit::dpi::LogicalSize;
#[cfg(feature = "platform")]
use winit::event::{ElementState, WindowEvent};
#[cfg(feature = "platform")]
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
#[cfg(feature = "platform")]
use winit::keyboard::{KeyCode, PhysicalKey};
#[cfg(feature = "platform")]
use winit::window::{Fullscreen, Window, WindowId};

/// Original Japanese window title.
pub const WINDOW_TITLE: &str = "東方風神録　～ Mountain of Faith.";
/// Default windowed-mode size. The game starts fullscreen; leaving fullscreen
/// (F11 / Alt+Enter) restores this logical window size.
pub const DEFAULT_WINDOW_WIDTH: f64 = 1024.0;
pub const DEFAULT_WINDOW_HEIGHT: f64 = 768.0;

#[cfg(feature = "platform")]
struct EndingSession {
    runtime: EndingRuntime,
    transitions: TransitionManager,
}

#[cfg(feature = "platform")]
struct Running {
    gfx: Gfx,
    source: Source,
    settings: Settings,
    cfg: Config,
    config_from_file: bool,
    stats: Statistics,
    input: crate::core::input::InputBinding,
    keyboard: Keyboard,
    joystick: Joystick,
    audio: Audio,
    anm: AnmManager,
    recorder: Recorder,
    text_helper: TextHelper,
    frame: u64,
    input_script: Option<(Vec<u16>, usize)>,
    script_keys: Vec<(u32, u32, u16)>,
    invuln: bool,
    quit: bool,
    save_dir: Option<std::path::PathBuf>,
    pacer: Pacer,
    fps_counter: FpsCounter,
    polled_input: u16,
    snapshot_requested: bool,
    pending_frames: u32,
    pad_buttons: u32,
    new_pad_buttons: u32,
    title_loaded: Option<LoadedId>,
    title_v_loaded: Option<LoadedId>,
    ascii_loaded: Option<LoadedId>,
    front_loaded: Option<LoadedId>,
    capture_loaded: Option<LoadedId>,
    text_loaded: Option<LoadedId>,
    bullet_loaded: Option<LoadedId>,
    popups: PopupManager,
    sound_queue: SoundQueue,
    ascii_manager: AsciiManager,
    hint: HintOwner,
    ending: Option<EndingSession>,
    replay: Option<ReplayRuntime>,
    frontend: FrontEndController,
    game_requested: Option<i32>,
    game: Option<GameSession>,
}

struct GameSession {
    stage_index: i32,
    manager: GameManager,
    stage: Stage,
    player: Player,
    enemy: EnemyManager,
    bullets: BulletManager,
    items: ItemManager,
    bomb: BombController,
    lasers: LaserManager,
    hud: Hud,
    message_file: Option<Arc<Vec<u8>>>,
    dialogue: Option<Dialogue>,
    result: ResultMenu,
    result_ctx: ResultContext,
    pending_mode: Option<i32>,
    transitions: TransitionManager,
    ending_countdown: Option<i32>,
    stage_clear_done: bool,
}

struct GameRuntimeHost<'a> {
    stage: &'a mut Stage,
    player: &'a mut Player,
    enemy: &'a mut EnemyManager,
    bullets: &'a mut BulletManager,
    items: &'a mut ItemManager,
    bomb: &'a mut BombController,
    lasers: &'a mut LaserManager,
    hud: &'a mut Hud,
    dialogue: &'a mut Option<Dialogue>,
    anm: &'a mut AnmManager,
    audio: &'a mut Audio,
    stats: &'a mut Statistics,
    record_index: usize,
    character: i32,
    shot_type: i32,
    power: i16,
    pending_mode: &'a mut Option<i32>,
    transitions: &'a mut TransitionManager,
    supervisor_flags: u32,
}

fn route_laser_events(
    lasers: &mut LaserManager,
    items: &mut ItemManager,
    anm: &mut AnmManager,
    power: i16,
    sound_queue: &mut SoundQueue,
) {
    let events = std::mem::take(&mut lasers.events);
    for event in events {
        match event {
            LaserEvent::ItemSpawn { position } => items.spawn(
                anm,
                power,
                position,
                8,
                u32::MAX,
                -crate::core::fmath::PI * 0.5,
                0.6,
            ),
            LaserEvent::SoundSample(id) => sound_queue.queue_effect(id, 0),
            LaserEvent::SoundCue { cue, position_x } => {
                sound_queue.queue_cue(cue, position_x)
            }
        }
    }
}

impl GameManagerHost for GameRuntimeHost<'_> {
    fn prepare_animation_slots(&mut self) {
        self.stage.prepare_animation_slots(self.anm);
    }

    fn reset_stage(&mut self, game_state: &mut crate::core::game_state::GameScoreState) {
        if let Some(mut dialogue) = self.dialogue.take() {
            dialogue.close(self.anm);
        }
        self.bullets.reset_pool(self.anm);
        self.player
            .reset_for_stage(self.anm, self.power, self.character, self.shot_type);
        self.items.reset();
        self.bomb.reset(self.anm);
        self.lasers.clear();
        self.lasers.events.clear();
        self.enemy
            .sync_laser_allocator(self.lasers.lasers.len(), self.lasers.next_id);
        self.hud.reset(self.anm, game_state);
        let camera = self.stage.camera;
        let mut world = EnemyWorld {
            anm: self.anm,
            player: self.player,
            score: game_state,
            camera: Some(camera),
            bomb: Some(&*self.bomb),
        };
        self.enemy.reset_stage(&mut world);
    }

    fn play_music(&mut self, music_index: i32) {
        // `FrontEndPlayMusic(0, musicIndex)`: load slot 0 and mark the track
        // as seen in the profile regardless of command queue occupancy.
        self.audio
            .queue_front_end_play_music(self.supervisor_flags, 0);
        let offset = MUSIC_SEEN_OFFSET + music_index.max(0) as usize;
        self.stats.set_profile_byte(offset, 1);
    }

    fn update_gui(
        &mut self,
        game_state: &mut crate::core::game_state::GameScoreState,
    ) {
        self.hud.update_score(self.anm, game_state);
    }

    fn clear_effect_interrupts(&mut self) {}

    fn increment_active_frames(&mut self) {
        if let Some(record) = self.stats.records.get_mut(self.record_index)
            && record.active_frames < 215_999_999
        {
            record.active_frames += 1;
        }
    }

    fn can_decay_faith(&self) -> bool {
        !self.enemy.has_boss()
    }

    fn request_transition_state(&mut self, state: i32) {
        log::info!("game mode transition state {state}");
    }

    fn request_mode(&mut self, mode: i32) {
        *self.pending_mode = Some(mode);
    }

    fn trigger_transition_effect(
        &mut self,
        priority: i32,
        kind: i32,
        frames: i32,
        first: u32,
        second: u32,
        third: u32,
    ) {
        self.transitions
            .spawn(priority, kind, frames, first, second, third);
    }

    fn stop_worker(&mut self) {}

    fn queue_dummy_music(&mut self, variant: i32) {
        self.audio.queue_sound_command("dummy", variant, 0);
    }
}

/// Adapter wiring the deterministic front-end controller to the live ANM
/// manager and audio mixer.
struct RuntimeHost<'a> {
    anm: &'a mut AnmManager,
    recorder: &'a mut Recorder,
    text_helper: &'a mut TextHelper,
    audio: &'a mut Audio,
    source: &'a Source,
    replay: &'a mut Option<ReplayRuntime>,
    title_loaded: Option<LoadedId>,
    title_v_loaded: Option<LoadedId>,
    ascii_loaded: Option<LoadedId>,
    text_loaded: Option<LoadedId>,
    new_pad_buttons: u32,
    supervisor_flags: u32,
    score_entry_startup_suffix: i8,
    score_entry_slowdown_rate: f32,
}

/// `AnmRenderManagerView::DrawTextLeft/Right/Centered` + `DrawTextInner`:
/// rasterize one text VM line through `TextHelperView::RenderTextToTexture`
/// into the VM sprite's shared ANM texture rectangle, then keep the VM visible
/// (the normal VM draw path emits the updated textured sprite).
fn render_vm_text_texture(
    anm: &mut AnmManager,
    recorder: &mut Recorder,
    helper: &mut TextHelper,
    vm_id: u32,
    color: u32,
    text: &str,
    align: u8,
) -> bool {
    let Some(slot) = anm.find_vm_slot(vm_id) else {
        return false;
    };
    let Some(sprite) = anm.vms[slot].vm.loaded_sprite else {
        return false;
    };
    let glyph_width_raw = i32::from(anm.vms[slot].vm.glyph_width);
    let alternate = (anm.vms[slot].vm.text_flags >> 1) & 1 != 0;
    let glyph_width = if glyph_width_raw <= 0 {
        17
    } else {
        glyph_width_raw
    };
    let skip_render = glyph_width_raw > 0 && glyph_width_raw <= 8;
    if !skip_render {
        let rectangle = TextRect::new(
            sprite.source_x as i32,
            sprite.source_y as i32,
            sprite.source_right as i32,
            sprite.source_bottom as i32,
        );
        let bytes_len = crate::formats::sjis::encode(text).len() as i32;
        let sprite_width = sprite.width as i32;
        let x = match align {
            1 => 0,
            2 => sprite_width - bytes_len * (glyph_width - 1) / 2,
            _ => sprite_width / 2 - bytes_len * (glyph_width - 1) / 4,
        };
        let mut target = RecorderTextureUpload {
            recorder,
            texture: sprite.texture,
        };
        let rendered = if alternate {
            helper.render_text_to_texture_alternate(
                rectangle,
                x,
                glyph_width,
                color,
                text,
                &mut target,
            )
        } else {
            helper.render_text_to_texture(
                rectangle,
                x,
                glyph_width,
                color,
                text,
                &mut target,
            )
        };
        if !rendered {
            return anm.set_vm_text_by_id(vm_id, color, text, align);
        }
    }
    if let Some(slot) = anm.find_vm_slot(vm_id) {
        let vm = &mut anm.vms[slot].vm;
        vm.drawn_text = None;
        vm.flags |= F_VISIBLE;
    }
    true
}

impl FrontEndHost for RuntimeHost<'_> {
    fn play_se(&mut self, sound_id: i32) {
        if let Ok(id) = usize::try_from(sound_id) {
            self.audio.play_se(id, 0, 0);
        }
    }

    fn queue_sound_command(&mut self, command: &str, opcode: i32, argument: i32) {
        self.audio.queue_sound_command(command, opcode, argument);
    }

    fn apply_volumes(&mut self, bgm: i32, sfx: i32) {
        self.audio.set_bgm_volume(bgm);
        self.audio.set_sfx_volume(sfx);
    }

    fn create_vm(&mut self, script_index: i32) -> u32 {
        self.title_loaded.map_or(0, |loaded| {
            self.anm
                .create_vm_variant0(loaded, script_index, FRONT_END_RENDER_LAYER)
        })
    }

    fn create_title_aux_vm(&mut self) -> u32 {
        self.title_v_loaded.map_or(0, |loaded| {
            self.anm
                .create_vm_variant0(loaded, 0, FRONT_END_RENDER_LAYER)
        })
    }

    fn create_ascii_vm(&mut self, script_index: i32, render_layer: u32) -> u32 {
        self.ascii_loaded.map_or(0, |loaded| {
            self.anm
                .create_vm_variant0(loaded, script_index, render_layer)
        })
    }

    fn delete_vm(&mut self, vm_id: u32) {
        if vm_id != 0 {
            self.anm.set_pending_interrupt(vm_id, 1);
        }
    }

    fn mark_interrupt(&mut self, vm_id: u32, interrupt: i16) {
        if vm_id != 0 {
            self.anm.set_pending_interrupt(vm_id, interrupt);
        }
    }

    fn interrupt_now(&mut self, vm_id: u32, interrupt: i16) {
        if vm_id != 0 {
            self.anm.set_pending_interrupt_and_execute(vm_id, interrupt);
        }
    }

    fn vm_exists(&self, vm_id: u32) -> bool {
        self.anm.vm_exists(vm_id)
    }

    fn find_child_vm(&mut self, parent_vm_id: u32, script_index: i32) -> u32 {
        self.anm.find_child_vm_id(parent_vm_id, script_index)
    }

    fn set_sprite(&mut self, vm_id: u32, sprite_index: i32) {
        self.anm.set_vm_sprite_by_id(vm_id, sprite_index);
    }

    fn set_draw_enabled(&mut self, vm_id: u32, enabled: bool) {
        self.anm.set_vm_flag_by_id(vm_id, F_DRAW_ENABLED, enabled);
    }

    fn clear_flag2(&mut self, vm_id: u32) {
        self.anm.clear_vm_flag2(vm_id);
    }

    fn pressed_controller_button(&mut self) -> Option<i32> {
        if self.new_pad_buttons == 0 {
            None
        } else {
            Some(self.new_pad_buttons.trailing_zeros() as i32)
        }
    }

    fn selection_transition_started(&mut self) {}

    fn unlock_practice_records(&mut self) {}

    fn load_replay_preview(
        &mut self,
        filename: &str,
    ) -> Option<crate::core::result::ReplayPreview> {
        let path = format!("replay/{filename}");
        let raw = self
            .source
            .read_disk(&path)
            .or_else(|| self.source.read(filename))?;
        crate::core::result::ReplayPreview::from_archive(filename, &raw)
    }

    fn list_extra_replays(&mut self) -> Vec<String> {
        let dir = self.source.dir.join("replay");
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.len() == 15 && name.starts_with("th10_ud") && name.ends_with(".rpy") {
                    Some(name)
                } else {
                    None
                }
            })
            .collect();
        names.sort();
        names
    }

    fn ensure_selection_vm(&mut self) {}

    fn trigger_stage_transition(&mut self, kind: i32, frames: i32) {
        log::info!("front-end transition kind {kind} frames {frames}");
    }

    fn start_replay_playback(
        &mut self,
        filename: &str,
        header: &crate::formats::replay::DataHeader,
        stage: i32,
    ) {
        let path = format!("replay/{filename}");
        let raw = self
            .source
            .read_disk(&path)
            .or_else(|| self.source.read(filename));
        let Some(raw) = raw else {
            log::warn!("replay file missing: {filename}");
            return;
        };
        match ReplayRuntime::new_playback(&raw) {
            Ok(runtime) => {
                log::info!(
                    "replay selected: {filename} stage {stage} char {} shot {} diff {}",
                    header.character,
                    header.shot_type,
                    header.difficulty
                );
                *self.replay = Some(runtime);
            }
            Err(e) => log::warn!("replay parse {filename}: {e}"),
        }
    }

    fn stamp_active_replay(&mut self, timestamp: i32, completion_state: i32) {
        if let Some(replay) = self.replay.as_mut() {
            replay.replay.data.timestamp = timestamp;
            replay.replay.data.completion_state = completion_state;
        }
    }

    fn save_active_replay(
        &mut self,
        filename: &str,
        name: &str,
        header: &crate::formats::replay::DataHeader,
    ) -> Option<ReplayPreview> {
        let replay = self.replay.as_mut()?;
        let bytes = crate::formats::sjis::encode(name);
        let n = bytes.len().min(8);
        replay.replay.data.replay_name = [0; 9];
        replay.replay.data.replay_name[..n].copy_from_slice(&bytes[..n]);
        for byte in replay.replay.data.replay_name.iter_mut().take(8).skip(n) {
            *byte = b' ';
        }
        replay.replay.data.timestamp = header.timestamp;
        replay.replay.data.completion_state = header.completion_state;
        let saved = replay.save().ok()?;
        let dir = self.source.dir.join("replay");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log::warn!("replay dir: {e}");
            return None;
        }
        if let Err(e) = std::fs::write(dir.join(filename), &saved) {
            log::warn!("replay save {filename}: {e}");
            return None;
        }
        ReplayPreview::from_archive(filename, &saved)
    }

    fn create_text_vm(&mut self, script_index: i32, layer: u32) -> u32 {
        self.text_loaded.map_or(0, |loaded| {
            self.anm.create_vm_variant0(loaded, script_index, layer)
        })
    }

    fn create_front_resource_vm(&mut self, script_index: i32) -> u32 {
        self.create_vm(script_index)
    }

    fn draw_text_left(&mut self, vm_id: u32, color: u32, text: &str) {
        render_vm_text_texture(
            self.anm,
            self.recorder,
            self.text_helper,
            vm_id,
            color,
            text,
            1,
        );
    }

    fn draw_text_centered(&mut self, vm_id: u32, color: u32, text: &str) {
        render_vm_text_texture(
            self.anm,
            self.recorder,
            self.text_helper,
            vm_id,
            color,
            text,
            0,
        );
    }

    fn set_vm_draw_flag2(&mut self, vm_id: u32, enabled: bool) {
        if enabled {
            self.anm.set_vm_flag2(vm_id);
        } else {
            self.anm.clear_vm_flag2(vm_id);
        }
    }

    fn start_position_interpolation(
        &mut self,
        vm_id: u32,
        duration: i32,
        initial: crate::core::types::Float3,
        final_position: crate::core::types::Float3,
        mode: i32,
    ) {
        if let Some(slot) = self.anm.find_vm_slot(vm_id) {
            let vm = &mut self.anm.vms[slot].vm;
            vm.position_interpolation.duration = duration;
            vm.position_interpolation.initial_tangent = crate::core::types::Float3::ZERO;
            vm.position_interpolation.final_tangent = crate::core::types::Float3::ZERO;
            vm.position_interpolation.mode = mode;
            vm.position_interpolation.initial = initial;
            vm.position_interpolation.final_value = final_position;
            vm.position_interpolation.timer.set_current(0);
        }
    }

    fn get_vm_position(&self, vm_id: u32) -> crate::core::types::Float3 {
        self.anm
            .find_vm_slot(vm_id)
            .map_or(crate::core::types::Float3::ZERO, |slot| self.anm.vms[slot].vm.position)
    }

    fn set_vm_position(&mut self, vm_id: u32, position: crate::core::types::Float3) {
        self.anm.set_vm_position_direct(vm_id, position);
    }

    fn music_file(&mut self) -> Option<Vec<u8>> {
        self.source
            .read("musiccmt.txt")
            .or_else(|| self.source.read_disk("musiccmt.txt"))
    }

    fn queue_music_load(&mut self, path: &str, slot: i32) {
        let name = crate::core::sound::wav_music_path(path);
        self.audio.queue_preload_bgm(&name, slot);
    }

    fn queue_music_play(&mut self, slot: i32, _track: i32) {
        self.audio
            .queue_front_end_play_music(self.supervisor_flags, slot);
    }

    fn score_entry_startup_suffix(&mut self) -> i8 {
        self.score_entry_startup_suffix
    }

    fn score_entry_slowdown_rate(&mut self) -> f32 {
        self.score_entry_slowdown_rate
    }

    fn start_demo_replay(&mut self, path: &str) -> bool {
        let raw = self
            .source
            .read_disk(path)
            .or_else(|| self.source.read(path));
        let Some(raw) = raw else {
            log::warn!("demo replay missing: {path}");
            return false;
        };
        match ReplayRuntime::new_playback(&raw) {
            Ok(runtime) => {
                *self.replay = Some(runtime);
                true
            }
            Err(e) => {
                log::warn!("demo replay parse {path}: {e}");
                false
            }
        }
    }
}


/// Encodes a 24-bit bottom-up BMP of an RGBA frame (`MainTakeScreenshot`):
/// 54-byte header (BITMAPINFOHEADER 40 bytes, BI_RGB), rows written from the
/// bottom up with BGR byte order.
pub fn encode_bmp_24_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let pixel_bytes = (width as usize) * (height as usize) * 3;
    let mut out = Vec::with_capacity(54 + pixel_bytes);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + pixel_bytes) as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    let stride = width as usize * 4;
    for row in (0..height as usize).rev() {
        let base = row * stride;
        for x in 0..width as usize {
            let p = base + x * 4;
            let Some(px) = rgba.get(p..p + 4) else {
                break;
            };
            out.push(px[2]);
            out.push(px[1]);
            out.push(px[0]);
        }
    }
    out
}

fn add_gui_score(state: &mut crate::core::game_state::GameScoreState, amount: i32) {
    state.score = state.score.wrapping_add(amount / 10);
    if state.score >= 1_000_000_000 {
        state.score = 999_999_999;
    }
}

struct ResultAppHost<'a> {
    anm: &'a mut AnmManager,
    audio: &'a mut Audio,
    source: &'a Source,
    replay: &'a mut Option<ReplayRuntime>,
    front_loaded: Option<LoadedId>,
    capture_loaded: Option<LoadedId>,
    pending_mode: &'a mut Option<i32>,
}

fn unix_timestamp_now() -> i32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i32)
}

impl ResultHost for ResultAppHost<'_> {
    fn sound(&mut self, id: i32) {
        if let Ok(sound) = usize::try_from(id) {
            self.audio.play_se(sound, 0, 0);
        }
    }

    fn music_command(&mut self, command: &str, opcode: i32, arg: i32) {
        self.audio.queue_sound_command(command, opcode, arg);
    }

    fn result_music(&mut self) {
        // `FrontEndLoadMusic(0, "bgm/th10_17.wav")`; the following
        // Release/Load commands are issued by `ResultMenu`.
        self.audio.queue_preload_bgm("bgm/th10_17.wav", 0);
    }

    fn create_vm(
        &mut self,
        resource: ResultVmResource,
        script: i32,
        variant: u32,
        layer: u32,
    ) -> u32 {
        let loaded = match resource {
            ResultVmResource::Capture => self.capture_loaded,
            ResultVmResource::Front => self.front_loaded,
        };
        loaded.map_or(0, |loaded| {
            if variant == 1 {
                self.anm.create_vm_variant1(loaded, script, layer)
            } else {
                self.anm.create_vm_variant0(loaded, script, layer)
            }
        })
    }

    fn interrupt(&mut self, vm_id: u32, interrupt: i16) {
        if vm_id != 0 {
            self.anm.set_pending_interrupt(vm_id, interrupt);
        }
    }

    fn pending_three(&mut self, vm_id: u32) {
        if vm_id != 0 {
            self.anm.set_pending_interrupt(vm_id, 3);
        }
    }

    fn pending_six(&mut self, vm_id: u32) {
        if vm_id != 0 {
            self.anm.set_pending_interrupt(vm_id, 6);
        }
    }

    fn interrupt_child(&mut self, parent_vm_id: u32, script: i32, interrupt: i16) {
        let child = self.anm.find_child_vm_id(parent_vm_id, script);
        if child != 0 {
            self.anm.set_pending_interrupt(child, interrupt);
        }
    }

    fn delete_child(&mut self, parent_vm_id: u32, script: i32) {
        let child = self.anm.find_child_vm_id(parent_vm_id, script);
        if child != 0 {
            self.anm.mark_for_deletion(child);
        }
    }

    fn set_vm_enabled(&mut self, vm_id: u32, enabled: bool) {
        if vm_id == 0 {
            return;
        }
        if enabled {
            self.anm.set_vm_flag2(vm_id);
        } else {
            self.anm.clear_vm_flag2(vm_id);
        }
    }

    fn mark_for_deletion(&mut self, vm_id: u32) {
        if vm_id != 0 {
            self.anm.mark_for_deletion(vm_id);
        }
    }

    fn request_capture(&mut self, vm_id: u32, x: i32, y: i32, width: i32, height: i32) {
        let _ = self
            .anm
            .request_capture_rectangle(vm_id, x, y, width, height);
    }

    fn load_replay(&mut self, filename: &str) -> Option<ReplayPreview> {
        let path = format!("replay/{filename}");
        let raw = self
            .source
            .read_disk(&path)
            .or_else(|| self.source.read(filename))?;
        ReplayPreview::from_archive(filename, &raw)
    }

    fn save_replay(&mut self, filename: &str, name: &str) -> Option<ReplayPreview> {
        let replay = self.replay.as_mut()?;
        let bytes = crate::formats::sjis::encode(name);
        let n = bytes.len().min(8);
        replay.replay.data.replay_name = [0; 9];
        replay.replay.data.replay_name[..n].copy_from_slice(&bytes[..n]);
        for byte in replay.replay.data.replay_name.iter_mut().take(8).skip(n) {
            *byte = b' ';
        }
        let saved = replay.save().ok()?;
        let dir = self.source.dir.join("replay");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log::warn!("replay dir: {e}");
            return None;
        }
        if let Err(e) = std::fs::write(dir.join(filename), &saved) {
            log::warn!("replay save {filename}: {e}");
            return None;
        }
        ReplayPreview::from_archive(filename, &saved)
    }

    fn delete_replay(&mut self, _preview: &ReplayPreview) {}

    fn set_score_display(&mut self, _score: i32) {}

    fn set_controller_pause(&mut self, _active: bool) {}

    fn select_screen(&mut self, screen: i32) {
        if screen == 4 {
            *self.pending_mode = Some(4);
        }
    }

    fn set_next_game_mode(&mut self, mode: i32) {
        *self.pending_mode = Some(mode);
    }

    fn set_game_transition_state(&mut self, state: i32) {
        log::info!("result requested game transition state {state}");
        *self.pending_mode = Some(state);
    }

    fn timestamp_now(&mut self) -> i32 {
        unix_timestamp_now()
    }

    fn stamp_active_replay(&mut self, completion_state: i32, timestamp: i32) {
        if let Some(replay) = self.replay.as_mut() {
            replay.replay.data.timestamp = timestamp;
            replay.replay.data.completion_state = completion_state;
        }
    }
}

fn current_hint_date() -> HintDate {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    HintDate {
        year: year as i32,
        month: m as i32,
        day: d as i32,
        hour: (rem / 3600) as i32,
        minute: ((rem % 3600) / 60) as i32,
    }
}

#[cfg(feature = "platform")]
impl Running {
    fn new(gfx: Gfx, source: Source, settings: Settings) -> anyhow::Result<Self> {
        let settings_turbo = settings.turbo;
        let save_dir = settings.save_dir.clone().or_else(|| Some(source.dir.clone()));
        let cfg_data = save_dir
            .as_deref()
            .and_then(|d| std::fs::read(crate::sources::find_file(d, "th10.cfg")).ok());
        let parsed_cfg = cfg_data.as_deref().and_then(Config::from_bytes);
        let config_from_file = parsed_cfg.is_some();
        let cfg = parsed_cfg.unwrap_or_default();

        let seed = settings.seed.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis()) as u16
        });
        let mut rng = Rng::seeded(seed);
        let mut alternate_rng = Rng::seeded(seed);
        alternate_rng.save_seed();
        let score_data = save_dir
            .as_deref()
            .and_then(|d| std::fs::read(crate::sources::find_file(d, "scoreth10.dat")).ok());
        let stats = Statistics::load_from(&mut rng, score_data.as_deref());

        let mut anm = AnmManager::new();
        anm.rng = rng;
        anm.alternate_rng = alternate_rng;
        let text_helper = TextHelper::create_text_buffer(&mut Rng::seeded(seed));
        let mut recorder = Recorder::new();
        let mut title_loaded = None;
        let mut title_v_loaded = None;
        let mut ascii_loaded = None;
        let mut front_loaded = None;
        let mut capture_loaded = None;
        let mut text_loaded = None;
        let mut bullet_loaded = None;
        for (slot, name) in [
            (6usize, "front.anm"),
            (2, "ascii.anm"),
            (0, "text.anm"),
            (3, "capture.anm"),
            (7, "bullet.anm"),
            (25, "title.anm"),
            (26, "title_v.anm"),
        ] {
            if let Some(raw) = source.read(name) {
                match anm.load_anm(&mut recorder, slot, name, raw, |ext| {
                    source.read_disk(ext).or_else(|| source.read(ext))
                }) {
                    Ok(id) => {
                        match slot {
                            0 => text_loaded = Some(id),
                            2 => ascii_loaded = Some(id),
                            3 => capture_loaded = Some(id),
                            6 => front_loaded = Some(id),
                            7 => bullet_loaded = Some(id),
                            25 => title_loaded = Some(id),
                            26 => title_v_loaded = Some(id),
                            _ => {}
                        }
                        log::info!("loaded ANM slot {slot}: {name}");
                    }
                    Err(e) => log::warn!("{name}: {e}"),
                }
            }
        }

        let mut audio = Audio::new(source.clone(), settings.no_audio);
        audio.ensure_started();
        audio.set_bgm_volume(i32::from(cfg.bgm_volume));
        audio.set_sfx_volume(i32::from(cfg.sfx_volume));
        audio.set_bgm_pause_enabled(cfg.unknown_01b == 1);
        audio.set_preload_bgm_mode(cfg.options & 0x10 != 0);
        if title_loaded.is_none() {
            audio.play_bgm_name("th10_02.wav");
        }

        let input = crate::core::input::InputBinding {
            controller_mappings: cfg.key_bindings,
            ..crate::core::input::InputBinding::default()
        };

        let input_script = settings
            .input
            .as_deref()
            .and_then(crate::core::input::parse_script)
            .map(|v| (v, 0usize));
        let script_keys = match settings.script_keys.as_deref() {
            Some(spec) => match crate::core::input::parse_key_ranges(spec) {
                Some(keys) => keys,
                None => {
                    log::warn!("TH10_SCRIPT_KEYS={spec}: invalid script; ignored");
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        let mut pacer = Pacer::new(settings_turbo);
        pacer.set_fast_frames(settings.fast_frames || settings.exit_after_frames.is_some());
        let invuln = settings.invuln;
        let popups = PopupManager::new(ascii_loaded);
        let sound_queue = SoundQueue::new();
        let ascii_manager = AsciiManager::new(ascii_loaded);
        let mut hint = HintOwner::new();
        if cfg.hint_mode != 0 {
            if let Some(raw) = source.read_disk("hint/hint_auto.txt") {
                hint.load_hint_bytes(&raw, 0);
            }
            if let Some(raw) = source.read_disk("hint/hint_user.txt") {
                hint.load_hint_bytes(&raw, 1);
            }
        }

        let mut frontend = FrontEndController::new();
        frontend.supervisor_flags = cfg.options;
        let mut running = Self {
            gfx,
            source,
            settings,
            cfg,
            config_from_file,
            stats,
            input,
            keyboard: Keyboard::new(),
            joystick: Joystick::new(),
            audio,
            anm,
            recorder,
            text_helper,
            frame: 0,
            input_script,
            script_keys,
            invuln,
            quit: false,
            save_dir,
            pacer,
            fps_counter: FpsCounter::new(),
            polled_input: 0,
            snapshot_requested: false,
            pending_frames: 0,
            pad_buttons: 0,
            new_pad_buttons: 0,
            title_loaded,
            title_v_loaded,
            ascii_loaded,
            front_loaded,
            capture_loaded,
            text_loaded,
            bullet_loaded,
            popups,
            sound_queue,
            ascii_manager,
            hint,
            ending: None,
            replay: None,
            frontend,
            game_requested: None,
            game: None,
        };
        if crate::settings::env_bool("TH10_VERIFY_ENDING") {
            running.start_ending();
        }
        Ok(running)
    }

    fn poll_input(&mut self) {
        let (mut pad, _start_held) = self.joystick.poll();
        pad.x_threshold = i32::from(self.cfg.stick_threshold_x);
        pad.y_threshold = i32::from(self.cfg.stick_threshold_y);
        self.new_pad_buttons = pad.buttons & !self.pad_buttons;
        self.pad_buttons = pad.buttons;
        let mut word = self.keyboard.word();
        if let Some((script, index)) = &mut self.input_script {
            word = script.get(*index).copied().unwrap_or(0);
            *index += 1;
        }
        if !self.script_keys.is_empty() {
            word = crate::core::input::script_keys_mask(&self.script_keys, self.frame);
        }
        let _ = poll_input_frame(&mut self.input, word, &pad);
        self.polled_input = self.input.current;
        if self.input.pressed & 0x0800 != 0 {
            self.snapshot_requested = true;
        }
        let placeholder_active = self.title_loaded.is_none()
            || (self.game.is_none() && self.game_requested.is_some());
        if placeholder_active && self.input.pressed & PAUSE != 0 {
            // Only the asset-less diagnostic frame / pending-gameplay
            // placeholder keep Esc as quit. A real gameplay session routes
            // PAUSE through ResultMenu to open the pause menu, and the title
            // front-end uses the same bit as menu cancel.
            self.quit = true;
        }
    }

    fn start_stage(&mut self, stage_index: i32) -> anyhow::Result<()> {
        let descriptor = stage_descriptor(stage_index)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("unknown stage index {stage_index}"))?;
        let raw = self
            .source
            .read(descriptor.std_path)
            .ok_or_else(|| anyhow::anyhow!("missing {}", descriptor.std_path))?;
        let data = StageData::parse(raw)?;
        let anm_path = data.header.anm_path.clone();
        let raw_anm = self
            .source
            .read(&anm_path)
            .ok_or_else(|| anyhow::anyhow!("missing stage ANM {anm_path}"))?;

        // Retire the front-end VMs before loading the stage ANM into slot 4.
        if let Some(loaded) = self.title_loaded {
            self.anm.mark_loaded_vms_for_deletion(loaded);
        }
        if let Some(loaded) = self.title_v_loaded {
            self.anm.mark_loaded_vms_for_deletion(loaded);
        }
        self.anm.update_primary();
        self.anm.update_secondary();

        let loaded_anm = self.anm.load_anm(
            &mut self.recorder,
            4,
            &anm_path,
            raw_anm,
            |ext| self.source.read_disk(ext).or_else(|| self.source.read(ext)),
        )
        .map_err(anyhow::Error::msg)?;
        let mut stage = Stage::from_data(data);
        stage.anm = Some(loaded_anm);
        let mut replay_playback = false;
        if let Some(replay) = self.replay.as_mut()
            && replay.mode == ReplayMode::Playback
        {
            replay_playback = true;
            if !replay.begin_playback_stage(
                stage_index,
                &mut self.frontend.game_state,
                &mut self.anm.rng,
            ) {
                log::warn!("replay has no stage {stage_index}");
            }
        }
        let character = self.frontend.game_state.character.clamp(0, 1);
        let shot_type = self.frontend.game_state.shot_type.clamp(0, 2);
        if self.frontend.game_state.lives == 0 {
            self.frontend.game_state.lives = if self.frontend.game_state.difficulty == 4 {
                9
            } else {
                2
            };
        }
        let shot_index = (character * 3 + shot_type) as usize;
        let sht_name = SHOT_DATA_FILENAMES
            .get(shot_index)
            .copied()
            .unwrap_or(SHOT_DATA_FILENAMES[0]);
        let raw_sht = self
            .source
            .read(sht_name)
            .ok_or_else(|| anyhow::anyhow!("missing {sht_name}"))?;
        let option_data = PlayerOptionData::parse(raw_sht)?;
        let player_anm = if character == 0 { "pl00.anm" } else { "pl01.anm" };
        let raw_player_anm = self
            .source
            .read(player_anm)
            .ok_or_else(|| anyhow::anyhow!("missing {player_anm}"))?;
        let loaded_player = self
            .anm
            .load_anm(
                &mut self.recorder,
                8,
                player_anm,
                raw_player_anm,
                |ext| self.source.read_disk(ext).or_else(|| self.source.read(ext)),
            )
            .map_err(anyhow::Error::msg)?;
        let power = self.frontend.game_state.power;
        let mut player = Player::new(option_data, character, shot_type, power);
        player.attach_resource(&mut self.anm, loaded_player, power);
        if replay_playback {
            if let Some(header) = self
                .replay
                .as_ref()
                .and_then(|replay| replay.active_stage_header())
                .cloned()
            {
                let _ = header;
                if let Some(replay) = self.replay.as_ref() {
                    replay.restore_player_from_active_stage(
                        &mut player,
                        &mut self.anm,
                        power,
                        shot_index,
                    );
                }
            }
        }

        let raw_ecl = self
            .source
            .read(descriptor.ecl_path)
            .ok_or_else(|| anyhow::anyhow!("missing {}", descriptor.ecl_path))?;
        let ecl_file = EclFile::parse(raw_ecl).map_err(anyhow::Error::msg)?;
        let (db, animations) = load_ecl_database(ecl_file, |name| self.source.read(name))
            .map_err(anyhow::Error::msg)?;
        let mut resources = vec![self.bullet_loaded];
        for (index, anim_name) in animations.iter().enumerate() {
            let slot = 9 + index;
            let existing = self.anm.loaded_slots.get(slot).and_then(|v| *v);
            let reusable = existing.filter(|&id| {
                self.anm
                    .loaded(id)
                    .is_some_and(|loaded| loaded.path == *anim_name)
            });
            let id = if let Some(id) = reusable {
                Some(id)
            } else {
                if existing.is_some() {
                    self.anm.release_anm(slot);
                }
                let raw = self.source.read(anim_name).ok_or_else(|| {
                    anyhow::anyhow!("missing enemy ANM {anim_name}")
                })?;
                Some(
                    self.anm
                        .load_anm(
                            &mut self.recorder,
                            slot,
                            anim_name,
                            raw,
                            |ext| self.source.read_disk(ext).or_else(|| self.source.read(ext)),
                        )
                        .map_err(anyhow::Error::msg)?,
                )
            };
            resources.push(id);
        }
        let enemy = EnemyManager::new(db, resources);
        let bullets = BulletManager::new(self.bullet_loaded);
        let items = ItemManager::new(self.bullet_loaded);
        let bomb = BombController::new(self.bullet_loaded);
        let lasers = LaserManager::new(self.bullet_loaded);
        let mut hud = Hud::new(self.front_loaded, self.ascii_loaded);
        hud.text_anm = self.text_loaded;
        hud.stage = stage_index;

        if let Some(existing) = self.anm.loaded_slots.get(28).and_then(|slot| *slot) {
            self.anm.release_anm(28);
            let _ = existing;
        }
        let mut stage_ui_loaded = None;
        if let Some(raw_logo) = self.source.read(descriptor.logo_anm_path) {
            match self.anm.load_anm(
                &mut self.recorder,
                28,
                descriptor.logo_anm_path,
                raw_logo,
                |ext| self.source.read_disk(ext).or_else(|| self.source.read(ext)),
            ) {
                Ok(id) => stage_ui_loaded = Some(id),
                Err(e) => log::warn!("{}: {e}", descriptor.logo_anm_path),
            }
        }
        hud.stage_ui_anm = stage_ui_loaded;
        let msg_path = descriptor.msg_paths[character.clamp(0, 1) as usize];
        let message_file = self.source.read(msg_path).map(Arc::new);
        // GameManagerCreate: GamePrepareDummyMusic + FrontEndLoadMusic for
        // the stage theme (slot 0) and boss theme (slot 1).
        let dummy_opcode = if self.cfg.options & 0x10 != 0 {
            SOUND_COMMAND_RELEASE_BGM
        } else {
            SOUND_COMMAND_STOP_BGM
        };
        self.audio.queue_sound_command("dummy", dummy_opcode, 0);
        self.audio
            .queue_preload_bgm(descriptor.music_paths[0], 0);
        self.audio
            .queue_preload_bgm(descriptor.music_paths[1], 1);
        let mut manager = GameManager::new(i32::from(replay_playback), stage_index);
        manager.configuration = self.cfg.clone();
        if replay_playback {
            if let Some(replay) = self.replay.as_ref() {
                manager.configuration = replay.restore_configuration();
            }
        }
        manager.finish_initialize(true);
        if let Some(replay) = self.replay.as_mut()
            && replay.mode == ReplayMode::Record
        {
            let new_session = replay.replay.stages.is_empty();
            replay.begin_record_stage(
                &self.frontend.game_state,
                self.anm.rng.seed,
                stage_index,
                new_session,
            );
            replay.capture_record_player(&player);
        }
        if let Some(previous) = self.game.as_mut() {
            previous.hud.cleanup(&mut self.anm);
        }
        log::info!(
            "started stage {stage_index}: {} ({} ANM, {} / {}, {} enemy animations)",
            descriptor.std_path,
            anm_path,
            player_anm,
            sht_name,
            animations.len()
        );
        self.game = Some(GameSession {
            stage_index,
            manager,
            stage,
            player,
            enemy,
            bullets,
            items,
            bomb,
            lasers,
            hud,
            message_file,
            dialogue: None,
            result: ResultMenu::new(),
            result_ctx: ResultContext::default(),
            pending_mode: None,
            transitions: TransitionManager::new(),
            ending_countdown: None,
            stage_clear_done: false,
        });
        self.game_requested = None;
        Ok(())
    }

    fn unload_game_vms(&mut self) {
        for slot in [
            4usize, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 27, 29, 30,
        ] {
            if let Some(loaded) = self.anm.loaded_slots.get_mut(slot).and_then(|s| s.take()) {
                self.anm.mark_loaded_vms_for_deletion(loaded);
            }
        }
        self.anm.update_primary();
        self.anm.update_secondary();
    }

    fn reset_frontend_to_title(&mut self) {
        self.reset_frontend_with_mode(None);
    }

    /// `FrontEndControllerView` recreation. The C++ globals (game score state,
    /// demo transition state, replay cursor, transition counter and BGM/SFX
    /// attenuation) survive frontend destruction; `forced_mode` overrides the
    /// preserved counter when the supervisor sets it (mode 15 forces 3 for
    /// post-ending score entry).
    fn reset_frontend_with_mode(&mut self, forced_mode: Option<i32>) {
        let old = std::mem::take(&mut self.frontend);
        for slot in [0usize, 2, 3, 6, 7, 25, 26] {
            if let Some(loaded) = self.anm.loaded_slots.get(slot).copied().flatten() {
                self.anm.mark_loaded_vms_for_deletion(loaded);
            }
        }
        let mut frontend = FrontEndController::new();
        frontend.supervisor_flags = self.cfg.options;
        frontend.transition_mode = forced_mode.unwrap_or(old.transition_mode);
        frontend.game_state = old.game_state;
        frontend.saved_difficulty = old.saved_difficulty;
        frontend.replay_cursor = old.replay_cursor;
        frontend.next_demo = old.next_demo;
        frontend.bgm_attenuation = old.bgm_attenuation;
        frontend.sfx_attenuation = old.sfx_attenuation;
        frontend.front_end_flags = old.front_end_flags & FRONT_END_FLAG_DEMO_TRANSITION;
        frontend.set_screen(FrontEndScreen::Initialize);
        self.frontend = frontend;
        self.game_requested = None;
    }

    fn start_ending(&mut self) {
        let character = self.frontend.game_state.character.clamp(0, 1);
        let shot_type = self.frontend.game_state.shot_type.clamp(0, 2);
        let difficulty = self.frontend.game_state.difficulty;
        let mut ending_index = character * 3 + shot_type;
        let continue_state = i32::from_le_bytes([
            self.frontend.game_state.unknown44[12],
            self.frontend.game_state.unknown44[13],
            self.frontend.game_state.unknown44[14],
            self.frontend.game_state.unknown44[15],
        ]);
        if continue_state == 0 && difficulty >= 1 {
            ending_index += 6;
        }
        let ending_index = ending_index.clamp(0, 11);
        let mut seen = [false; 12];
        for (i, slot) in seen.iter_mut().enumerate() {
            *slot = self.stats.profile_byte(0x1d882 + i) != 0;
        }
        let alternate_seen = self.stats.profile_byte(0x1d88e) != 0;
        let path = format!("e{ending_index:02}.msg");
        let Some(raw) = self.source.read(&path) else {
            log::warn!("ending script missing: {path}");
            self.reset_frontend_to_title();
            return;
        };
        if let Some(mut session) = self.game.take() {
            let mut pending_mode = None;
            let mut host = ResultAppHost {
                anm: &mut self.anm,
                audio: &mut self.audio,
                source: &self.source,
                replay: &mut self.replay,
                front_loaded: self.front_loaded,
                capture_loaded: self.capture_loaded,
                pending_mode: &mut pending_mode,
            };
            session.result.cleanup(&mut host);
        }
        self.unload_game_vms();
        let runtime = EndingRuntime::new(
            Arc::new(raw),
            &mut self.anm,
            self.text_loaded,
            difficulty,
            ending_index,
            seen,
            alternate_seen,
        );
        self.stats.set_profile_byte(0x1d882 + ending_index as usize, 1);
        if ending_index >= 6 {
            self.stats.set_profile_byte(0x1d88e, 1);
        }
        self.ending = Some(EndingSession {
            runtime,
            transitions: TransitionManager::new(),
        });
        self.game_requested = None;
    }

    fn step_ending(&mut self) {
        let mut events = Vec::new();
        let input_current = self.input.current;
        let input_pressed = self.input.pressed;
        let mut finished = false;
        if let Some(ending) = self.ending.as_mut() {
            finished = ending
                .runtime
                .update(&mut self.anm, input_current, input_pressed, &mut events);
            let _ = ending.runtime.ending_view_skip_frame(input_current);
        }
        let pending_slot = self
            .ending
            .as_ref()
            .and_then(|ending| ending.runtime.pending_resource_slot);
        let source = self.source.clone();
        let supervisor_flags = self.frontend.supervisor_flags;
        for event in events {
            match event {
                EndingEvent::SoundSample(sample) => {
                    self.sound_queue.queue_effect(sample, 0);
                }
                EndingEvent::SoundCommand(magnitude) => {
                    let argument = scaled_sound_fade_argument(
                        magnitude,
                        crate::core::timer::anm_game_speed(),
                    );
                    self.audio.queue_sound_command("", SOUND_COMMAND_FADE_BGM, argument);
                }
                EndingEvent::Music { path, track } => {
                    self.audio.queue_preload_bgm(&path, 0);
                    self.audio.queue_front_end_play_music(supervisor_flags, 0);
                    let offset = MUSIC_SEEN_OFFSET + track.max(0) as usize;
                    self.stats.set_profile_byte(offset, 1);
                }
                EndingEvent::Transition { kind, frames } => {
                    if let Some(ending) = self.ending.as_mut() {
                        ending.transitions.spawn(0x31, kind, frames, 0, 0, 0);
                    }
                }
                EndingEvent::LoadAnimation { path } => {
                    let slot = pending_slot.unwrap_or(0).saturating_add(29);
                    let loaded = source.read(&path).and_then(|raw| {
                        if let Some(old) = self.anm.loaded_slots.get_mut(slot).and_then(|s| s.take()) {
                            self.anm.mark_loaded_vms_for_deletion(old);
                        }
                        self.anm
                            .load_anm(
                                &mut self.recorder,
                                slot,
                                &path,
                                raw,
                                |ext| source.read_disk(ext).or_else(|| source.read(ext)),
                            )
                            .ok()
                    });
                    if let Some(ending) = self.ending.as_mut() {
                        ending.runtime.complete_animation_load(loaded);
                    }
                }
                EndingEvent::LoadScript { path } => {
                    if let Some(raw) = source.read(&path) {
                        if let Some(ending) = self.ending.as_mut() {
                            ending.runtime.replace_script(Arc::new(raw), &mut self.anm);
                        }
                    } else {
                        finished = true;
                    }
                }
            }
        }
        if let Some(ending) = self.ending.as_mut() {
            ending.transitions.update(&mut self.anm.rng, 0, None);
            self.anm.screen_shake_x = ending.transitions.shake_x;
            self.anm.screen_shake_y = ending.transitions.shake_y;
        }
        self.anm.update_primary();
        self.anm.update_secondary();
        for played in self.sound_queue.flush(100) {
            self.audio.play_se(played.source, played.pan, played.volume);
        }
        if finished && self.ending.is_some() {
            if let Some(ending) = self.ending.take() {
                for id in ending.runtime.text_ids {
                    if id != 0 {
                        self.anm.mark_for_deletion(id);
                    }
                }
                for id in ending.runtime.animation_ids {
                    if id != 0 {
                        self.anm.mark_for_deletion(id);
                    }
                }
                for slot in 29..=32usize {
                    if let Some(loaded) = self.anm.loaded_slots.get_mut(slot).and_then(|s| s.take()) {
                        self.anm.mark_loaded_vms_for_deletion(loaded);
                    }
                }
                self.anm.release_surface(0);
                self.anm.update_primary();
                self.anm.update_secondary();
            }
            self.reset_frontend_with_mode(Some(3));
        }
    }

    /// `ReplayPlaybackFrameControlCallback` / `ControlPlaybackFrames` gate for
    /// one calc-chain pass: return 6 restarts the chain on skip held unless
    /// the replay frame counter is a multiple of four.
    fn replay_chain_restart_pending(&self) -> bool {
        if self
            .game
            .as_ref()
            .is_none_or(|session| session.result.state != 0)
        {
            return false;
        }
        let Some(replay) = self.replay.as_ref() else {
            return false;
        };
        replay.playback_frame_control(self.polled_input, true, 0) == 6
    }

    fn step_frame(&mut self) {
        self.step();
        let mut restarts = 0;
        while restarts < 4 && self.replay_chain_restart_pending() {
            self.step();
            restarts += 1;
        }
    }

    fn step(&mut self) {
        self.poll_input();
        self.audio.service_bgm_fades();
        self.ascii_manager.update();
        if self.ending.is_some() {
            self.step_ending();
            self.audio.process_sound_commands();
            self.frame += 1;
            return;
        }
        let mut start_stage_request = None;
        let mut return_to_title = false;
        let mut start_ending_request = false;
        if self.game.is_some() {
            let Running {
                game,
                frontend,
                anm,
                audio,
                input,
                stats,
                quit,
                popups,
                sound_queue,
                front_loaded,
                capture_loaded,
                text_loaded,
                ascii_loaded,
                hint,
                source,
                cfg,
                replay,
                fps_counter,
                invuln,
                ..
            } = self;
            let session = game.as_mut().expect("game session");
            let descriptor = stage_descriptor(session.stage_index)
                .copied()
                .unwrap_or(STAGES[1]);
            let character = frontend.game_state.character.clamp(0, 1);
            let shot_type = frontend.game_state.shot_type.clamp(0, 2);
            let record_index = (character * 3 + shot_type) as usize;
            let power = frontend.game_state.power;
            let GameSession {
                manager,
                stage,
                player,
                enemy,
                bullets,
                items,
                bomb,
                lasers,
                hud,
                message_file,
                dialogue,
                result,
                result_ctx,
                pending_mode,
                transitions,
                ending_countdown,
                stage_clear_done,
                ..
            } = session;
            if *invuln {
                player.highlight_timer.set_current(0x118);
            }
            if result.state == 0
                && let Some(replay) = replay.as_mut()
                && replay.mode == ReplayMode::Playback
            {
                let pad = crate::core::input::PadState::default();
                if let Some(record) = replay.next_playback_record() {
                    crate::core::input::poll_input_frame(input, record.input, &pad);
                    input.frame_mask_032 = record.auxiliary_input;
                    input.frame_mask_034 = record.input_flags;
                } else {
                    crate::core::input::poll_input_frame(input, 0, &pad);
                }
            }
            result_ctx.selected_stage = if frontend.selected_stage > 0 {
                frontend.selected_stage
            } else {
                session.stage_index
            };
            result_ctx.selected_stage_mirror = result_ctx.selected_stage;
            result_ctx.runtime_flags = manager.runtime_flags;
            result_ctx.config_flags = 0;
            result_ctx.supervisor_flags = frontend.supervisor_flags;
            result_ctx.manager_init_mode = manager.initialization_mode;
            result_ctx.manager_timer = manager.stage_timer.current;
            result_ctx.manager_update_active = true;
            result_ctx.manager_chain_active = true;
            result_ctx.replay_mode = 0;
            result_ctx.startup_score_suffix = stats
                .records
                .get(record_index)
                .map_or(0, |record| {
                    record.stage_startup_value(session.stage_index.max(0) as usize)
                });
            result_ctx.slowdown_rate = fps_counter.slowdown_rate();
            {
                let mut result_host = ResultAppHost {
                    anm,
                    audio,
                    source,
                    replay,
                    front_loaded: *front_loaded,
                    capture_loaded: *capture_loaded,
                    pending_mode,
                };
                let _ = result.update(
                    input,
                    &mut result_host,
                    stats,
                    &mut frontend.game_state,
                    result_ctx,
                );
            }
            if result.state == 0 {
            if let Some(replay) = replay.as_mut()
                && replay.mode == ReplayMode::Record
            {
                // `ReplayManager::ProcessFrame` record branch: mask the raw
                // input, update previousRaw/previousHeld and derive the
                // frameMask032/034 edges (debug repeat counters included).
                replay_record_input(input, input.current, 0);
                replay.append_record(
                    input.previous_raw,
                    input.frame_mask_032,
                    input.frame_mask_034,
                );
                replay.replay.data.slow_rate = fps_counter.slowdown_rate();
                if manager.frame_counter0 % 30 == 0 {
                    replay.append_fps_sample(fps_counter.replay_fps_sample());
                }
                replay.replay.data.score = frontend.game_state.score;
            }
            let mut host = GameRuntimeHost {
                stage,
                player,
                enemy,
                bullets,
                items,
                bomb,
                lasers,
                hud,
                dialogue,
                anm,
                audio,
                stats,
                record_index,
                character,
                shot_type,
                power,
                pending_mode,
                transitions,
                supervisor_flags: frontend.supervisor_flags,
            };
            let _ = manager.update(
                &mut host,
                &mut frontend.game_state,
                input.current,
                false,
            );
            for cue in std::mem::take(&mut hud.pending_sounds) {
                sound_queue.queue_effect(cue, 0);
            }
            stage.update(anm);
            transitions.update(&mut anm.rng, 0, Some(manager.flags));
            anm.screen_shake_x = transitions.shake_x;
            anm.screen_shake_y = transitions.shake_y;
            popups.update();
            player.replay_mode = replay.as_ref().map_or(0, |runtime| match runtime.mode {
                ReplayMode::Record => 0,
                ReplayMode::Playback => 1,
                ReplayMode::LoadOnly => 2,
            });
            player.dialogue_active = dialogue.is_some();
            player.bullet_anm = bullets.bullet_anm;
            player.update_with_bomb(
                anm,
                Some(&*enemy),
                Some(bomb),
                Some(&enemy.globals),
                input.current,
                &mut frontend.game_state,
                character,
                shot_type,
            );
            let player_events = std::mem::take(&mut player.events);
            for event in player_events {
                match event {
                    PlayerEvent::ItemSpawn {
                        position,
                        kind,
                        color,
                        angle,
                        magnitude,
                    } => {
                        items.spawn(
                            anm,
                            frontend.game_state.power,
                            position,
                            kind,
                            color,
                            angle,
                            magnitude,
                        );
                    }
                    PlayerEvent::CancelBulletPattern {
                        position,
                        radius,
                        mode,
                        flags,
                    } => {
                        bullets.cancel_bullet_pattern(
                            anm, player, position, radius, mode, flags,
                        );
                    }
                    PlayerEvent::CancelAllBullets { mode } => {
                        bullets.cancel_all_bullets_for_respawn(anm, player);
                        lasers.cancel_all(anm, mode);
                    }
                    PlayerEvent::CancelLaserPattern {
                        position,
                        radius,
                        mode,
                    } => {
                        lasers.apply_pattern_cancel(anm, position, radius, mode);
                    }
                    PlayerEvent::InvalidateSpellBonus => enemy.invalidate_spell_bonus(),
                    PlayerEvent::GameOver => {
                        let mut result_host = ResultAppHost {
                            anm,
                            audio,
                            source,
                            replay,
                            front_loaded: *front_loaded,
                            capture_loaded: *capture_loaded,
                            pending_mode,
                        };
                        result.open_game_over(&mut result_host, stats, result_ctx);
                    }
                    PlayerEvent::PowerDisplay { value, percent } => {
                        hud.update_power_display(anm, value, percent);
                    }
                    PlayerEvent::SoundSample(id) => sound_queue.queue_effect(id, 0),
                    PlayerEvent::SoundCue { cue, position_x } => {
                        sound_queue.queue_cue(cue, position_x);
                    }
                    PlayerEvent::Caution { position } => {
                        let section = enemy.globals.chapter;
                        let counter = if section != 0 {
                            manager.frame_counter1
                        } else {
                            manager.frame_counter0
                        };
                        hint.add_caution(
                            "Caution!",
                            position,
                            hud.stage.max(0) as usize,
                            section,
                            counter,
                        );
                    }
                }
            }
            route_laser_events(
                lasers,
                items,
                anm,
                frontend.game_state.power,
                sound_queue,
            );
            bomb.update(
                anm,
                bullets,
                Some(lasers),
                player,
                &frontend.game_state,
                &enemy.globals,
            );
            route_laser_events(
                lasers,
                items,
                anm,
                frontend.game_state.power,
                sound_queue,
            );
            enemy.sync_laser_allocator(lasers.lasers.len(), lasers.next_id);
            let camera = stage.camera;
            {
                let mut enemy_world = EnemyWorld {
                    anm,
                    player,
                    score: &mut frontend.game_state,
                    camera: Some(camera),
                    bomb: Some(&*bomb),
                };
                enemy.update(&mut enemy_world);
            }
            let events = std::mem::take(&mut enemy.events);
            let mut spell_captured = false;
            for event in events {
                match event {
                    EnemyEvent::FireBulletPattern { mut pattern, position } => {
                        pattern.position = position;
                        bullets.spawn_pattern(anm, player, &pattern);
                    }
                    EnemyEvent::ClearBullets { to_items } => {
                        bullets.cancel_bullets_in_area(anm, i32::from(to_items));
                        lasers.cancel_all(anm, i32::from(to_items));
                    }
                    EnemyEvent::ClearRadius {
                        position,
                        radius,
                        to_items,
                    } => {
                        bullets.cancel_bullet_pattern(
                            anm,
                            player,
                            position,
                            radius,
                            i32::from(to_items),
                            0,
                        );
                        lasers.apply_pattern_cancel(
                            anm,
                            position,
                            radius,
                            i32::from(to_items),
                        );
                    }
                    EnemyEvent::LaserLine {
                        id,
                        position,
                        kind,
                        color,
                        f0c,
                        f20,
                        f14,
                        f10,
                        f18,
                        f1c,
                        flags,
                        transforms,
                    } => {
                        lasers.spawn_line(
                            id,
                            StraightLaserRequest {
                                position,
                                angle: f0c,
                                maximum_length: f10,
                                initial_length: f14,
                                terminal_distance: f18,
                                width: f1c,
                                speed: f20,
                                sprite_type: kind as i16,
                                color: color as i16,
                                flags,
                                commands: transforms,
                            },
                            anm,
                        );
                    }
                    EnemyEvent::LaserBeam {
                        id,
                        position,
                        bullet_type,
                        color,
                        f18,
                        f24,
                        f20,
                        f30,
                        f34,
                        f38,
                        f3c,
                        f28,
                        flags,
                        transforms,
                    } => {
                        lasers.spawn_timed(
                            id,
                            TimedLaserRequest {
                                position,
                                velocity: crate::core::types::Float3::ZERO,
                                angle: f18,
                                angular_velocity: 0.0,
                                maximum_length: f20,
                                initial_length: f24,
                                width: f28,
                                grow_speed: 8.0,
                                wait_frames: f30,
                                grow_frames: f34,
                                hold_frames: f38,
                                shrink_frames: f3c,
                                sprite_type: bullet_type as i16,
                                color: color as i16,
                                flags,
                                commands: transforms,
                            },
                            anm,
                        );
                    }
                    EnemyEvent::LaserSetPosition { id, x, y } => {
                        lasers.set_position(id, x, y);
                    }
                    EnemyEvent::LaserSetVector { id, x, y } => {
                        lasers.set_vector(id, x, y);
                    }
                    EnemyEvent::LaserSetScalar { id, field, value } => {
                        lasers.set_scalar(id, field, value);
                    }
                    EnemyEvent::SpellStart { id, name, duration } => {
                        stats.note_spell_attempt(record_index, id, &name);
                        let boss_position = enemy.boss_position().unwrap_or(
                            crate::core::types::Float3::ZERO,
                        );
                        hud.begin_spell(
                            anm,
                            enemy.resources.get(2).copied().flatten(),
                            enemy.primary_resource(),
                            boss_position,
                            duration,
                            id,
                            enemy.globals.chapter,
                            &crate::formats::sjis::decode(&name),
                        );
                        sound_queue.queue_effect(14, 0);
                    }
                    EnemyEvent::SpellBonus { score } => {
                        stats.note_spell_capture(record_index, enemy.globals.spell_id);
                        hud.show_spell_notice(anm, Some(score));
                        sound_queue.queue_effect(45, 0);
                        spell_captured = true;
                    }
                    EnemyEvent::SpellEnd => {
                        if !spell_captured {
                            hud.show_spell_notice(anm, None);
                        }
                        spell_captured = false;
                        hud.end_spell(anm);
                    }
                    EnemyEvent::ItemSpawn {
                        position,
                        kind,
                        color,
                        angle,
                        magnitude,
                    } => {
                        items.spawn(
                            anm,
                            frontend.game_state.power,
                            position,
                            kind,
                            color,
                            angle,
                            magnitude,
                        );
                    }
                    EnemyEvent::Sound { cue, position_x } => {
                        sound_queue.queue_cue(cue, position_x);
                    }
                    EnemyEvent::StartDialog { index } => {
                        if let Some(file) = message_file.as_ref() {
                            if let Some(old) = dialogue.as_mut() {
                                old.close(anm);
                            }
                            *dialogue = Some(Dialogue::open(
                                file.clone(),
                                index,
                                anm,
                                *text_loaded,
                                *front_loaded,
                                player.resource,
                                enemy.resources.get(2).copied().flatten(),
                                hud.stage_ui_anm,
                                hud.stage,
                                character,
                            ));
                        }
                    }
                    EnemyEvent::TransitionEffect {
                        param0,
                        param1,
                        param2,
                    } => {
                        transitions.spawn(
                            0x31,
                            1,
                            param0,
                            param1 as u32,
                            param2 as u32,
                            0,
                        );
                    }
                    _ => {}
                }
            }
            route_laser_events(
                lasers,
                items,
                anm,
                frontend.game_state.power,
                sound_queue,
            );
            let boss_position = enemy.boss_position();
            let enemy_primary = enemy.primary_resource();
            lasers.update(
                anm,
                player,
                boss_position,
                enemy_primary,
                dialogue.is_some(),
            );
            route_laser_events(
                lasers,
                items,
                anm,
                frontend.game_state.power,
                sound_queue,
            );
            bullets.update(anm, player);
            let bullet_events = std::mem::take(&mut bullets.events);
            for event in bullet_events {
                match event {
                    BulletEvent::ItemSpawn {
                        position,
                        kind,
                        color,
                        angle,
                        magnitude,
                    } => items.spawn(
                        anm,
                        frontend.game_state.power,
                        position,
                        kind,
                        color,
                        angle,
                        magnitude,
                    ),
                    BulletEvent::SoundSample(id) => sound_queue.queue_effect(id, 0),
                    BulletEvent::SoundCue { cue, position_x } => {
                        sound_queue.queue_cue(cue, position_x);
                    }
                }
            }
            let difficulty = frontend.game_state.difficulty;
            items.update(
                anm,
                player,
                &mut frontend.game_state,
                input.current,
                difficulty,
                false,
            );
            let item_events = std::mem::take(&mut items.events);
            for event in item_events {
                match event {
                    ItemEvent::ValuePopup {
                        position,
                        value,
                        color,
                    } => popups.emit_value_popup(position, value, color),
                    ItemEvent::PowerDisplay { value, percent } => {
                        hud.update_power_display(anm, value, percent);
                    }
                    ItemEvent::SoundCue { cue, position_x } => {
                        sound_queue.queue_cue(cue, position_x);
                    }
                    ItemEvent::SoundSample(id) => sound_queue.queue_effect(id, 0),
                    ItemEvent::SpecialNotice(script) => {
                        hud.show_special_notice(anm, script)
                    }
                }
            }
            let mut complete_stage_requested = false;
            if let Some(active_dialogue) = dialogue.as_mut() {
                let mut dialogue_sounds = Vec::new();
                let finished = active_dialogue.update(
                    anm,
                    *front_loaded,
                    player.resource,
                    enemy.resources.get(2).copied().flatten(),
                    hud.stage_ui_anm,
                    hud.stage,
                    character,
                    input.current,
                    input.pressed,
                    &mut dialogue_sounds,
                );
                for sound in dialogue_sounds {
                    sound_queue.queue_effect(sound, 0);
                }
                complete_stage_requested = active_dialogue.complete_stage_requested;
                active_dialogue.complete_stage_requested = false;
                if active_dialogue.event18_requested {
                    active_dialogue.event18_requested = false;
                    // FrontEndPlayMusic(1, g_GameStageUpdate->value28).
                    audio.queue_front_end_play_music(frontend.supervisor_flags, 1);
                    let offset = MUSIC_SEEN_OFFSET + descriptor.value28.max(0) as usize;
                    stats.set_profile_byte(offset, 1);
                }
                if active_dialogue.event21_requested {
                    active_dialogue.event21_requested = false;
                    let magnitude = if hud.stage != 6 { 2.0 } else { 8.0 };
                    let argument = scaled_sound_fade_argument(
                        magnitude,
                        crate::core::timer::anm_game_speed(),
                    );
                    audio.queue_sound_command("", SOUND_COMMAND_FADE_BGM, argument);
                }
                if finished {
                    active_dialogue.close(anm);
                    *dialogue = None;
                }
            }
            enemy.globals.dialogue_waiting = dialogue.is_some();
            hint.update(
                anm,
                *ascii_loaded,
                hud.stage.max(0) as usize,
                enemy.globals.chapter,
                player.draw_position.x,
                player.draw_position.y,
            );
            let spell_id = enemy.globals.spell_id;
            let (captures, attempts) = if let Some(record) = stats.records.get(record_index) {
                record
                    .spell_history
                    .get(spell_id.max(0) as usize)
                    .map_or((0, 0), |entry| (entry.captures, entry.attempts))
            } else {
                (0, 0)
            };
            let boss_position = enemy.boss_position();
            hud.update_spell_panel(
                anm,
                player.draw_position,
                boss_position,
                &mut enemy.globals,
                captures,
                attempts,
            );
            let boss_state = enemy.boss_state();
            let message_active = dialogue.is_some();
            hud.update_boss_gauge(
                anm,
                player.draw_position,
                &enemy.globals,
                boss_state,
                message_active,
            );
            let boss_present = boss_state.is_some();
            hud.update_stage_elements(
                anm,
                &frontend.game_state,
                &enemy.globals,
                boss_present,
                message_active,
                player.draw_position,
            );
            for cue in std::mem::take(&mut hud.pending_sounds) {
                sound_queue.queue_effect(cue, 0);
            }
            let replay_playback = replay
                .as_ref()
                .is_some_and(|runtime| runtime.mode == ReplayMode::Playback);
            if complete_stage_requested && !*stage_clear_done {
                *stage_clear_done = true;
                let stage_number = manager.stage_index;
                let shot_slot = (character * 3 + shot_type) as usize;
                let difficulty = frontend.game_state.difficulty.clamp(0, 4);
                let stage0 = stage_number.saturating_sub(1) as usize;
                // GUI_MSG_COMPLETE_STAGE: unlock practice stage bytes unless
                // Extra difficulty 4.
                if difficulty != 4 && stage0 < 6 {
                    let base = shot_slot * crate::formats::score::RECORD_SIZE
                        + crate::formats::score::PROFILE_PRACTICE_STAGES
                        + (difficulty as usize * 6 + stage0) * 8;
                    stats.set_profile_byte(base + 4, 1);
                    stats.set_profile_byte(base + 5, 1);
                }
                if stage_number == 6 {
                    // Bonuses are awarded even in replay playback before the
                    // replay branch jumps to the stage-result return.
                    let faith = frontend.game_state.faith;
                    let power = i32::from(frontend.game_state.power);
                    let power_level = power / 20;
                    let bonus = faith.wrapping_mul(1000)
                        + match difficulty {
                            0 => power_level.wrapping_mul(20_000_000)
                                + power.wrapping_mul(100_000),
                            1 => power_level.wrapping_mul(25_000_000)
                                + power.wrapping_mul(100_000),
                            2 => power_level.wrapping_mul(35_000_000)
                                + power.wrapping_mul(200_000),
                            3 => power_level.wrapping_mul(40_000_000)
                                + power.wrapping_mul(300_000),
                            _ => power_level.wrapping_mul(40_000_000)
                                + power.wrapping_mul(400_000),
                        };
                    add_gui_score(&mut frontend.game_state, bonus);
                    hud.gui_flags |= 0x20;
                    if replay_playback {
                        return_to_title = true;
                    } else {
                        transitions.spawn(0x31, 5, 120, 0, 0, 0);
                        *ending_countdown = Some(120);
                        let clear_offset = shot_slot * crate::formats::score::RECORD_SIZE
                            + 0x4d0
                            + difficulty as usize * 4;
                        let clears = stats.profile_i32(clear_offset);
                        if clears < 99999 {
                            stats.set_profile_i32(clear_offset, clears + 1);
                        }
                    }
                } else if stage_number == 7 {
                    let faith = frontend.game_state.faith;
                    let power = i32::from(frontend.game_state.power);
                    let bonus = faith.wrapping_mul(1000)
                        + power.wrapping_mul(400_000)
                        + (power / 20).wrapping_mul(40_000_000);
                    add_gui_score(&mut frontend.game_state, bonus);
                    hud.gui_flags |= 0x20;
                    if replay_playback {
                        return_to_title = true;
                    } else {
                        let mut result_host = ResultAppHost {
                            anm,
                            audio,
                            source,
                            replay,
                            front_loaded: *front_loaded,
                            capture_loaded: *capture_loaded,
                            pending_mode,
                        };
                        result.complete_stage_transition(&mut result_host, stats, result_ctx);
                        let clear_offset = shot_slot * crate::formats::score::RECORD_SIZE
                            + 0x4d0
                            + difficulty as usize * 4;
                        let clears = stats.profile_i32(clear_offset);
                        if clears < 99999 {
                            stats.set_profile_i32(clear_offset, clears + 1);
                        }
                    }
                } else if stage_number < 6 {
                    hud.show_stage_clear_caption(anm);
                    let next = stage_number + 1;
                    frontend.selected_stage = next;
                    frontend.selected_stage_mirror = next;
                    frontend.game_state.selected_stage = next;
                    // `nextStage` keeps the run's starting stage (GameProgression
                    // advance_stage only moves selectedStage); mode 10 uses it.
                    // Replay playback advances stages just like normal play.
                    start_stage_request = Some(next);
                }
            }
            if let Some(count) = ending_countdown.as_mut() {
                *count -= 1;
                if *count <= 0 {
                    *ending_countdown = None;
                    start_ending_request = true;
                }
            }
            }
            anm.update_primary();
            anm.update_secondary();
            for played in sound_queue.flush(100) {
                audio.play_se(played.source, played.pan, played.volume);
            }
            if let Some(mode) = session.pending_mode.take() {
                log::info!("stage requested mode {mode}");
                match mode {
                    4 => return_to_title = true,
                    3 => *quit = true,
                    10 => {
                        // Supervisor mode 10: SelectNextStage, new game session.
                        frontend.game_state.select_next_stage();
                        if frontend.game_state.selected_stage <= 0 {
                            frontend.game_state.selected_stage = session.stage_index.max(1);
                        }
                        let stage = frontend.game_state.selected_stage.max(1);
                        frontend.selected_stage = stage;
                        frontend.selected_stage_mirror = stage;
                        frontend.game_state.begin_new_game_session(stats, 0);
                        if replay.as_ref().is_some_and(|r| r.mode == ReplayMode::Record) {
                            let mut runtime = ReplayRuntime::new_record(
                                "",
                                frontend.game_state.character,
                                frontend.game_state.shot_type,
                                frontend.game_state.difficulty,
                            );
                            runtime.record_configuration(cfg);
                            *replay = Some(runtime);
                        }
                        start_stage_request = Some(stage);
                    }
                    13 => {
                        // Supervisor mode 13: retry the current stage with a
                        // new game session and continue/rank penalty when the
                        // run has advanced past its starting stage.
                        let stage = session.stage_index.max(1);
                        frontend.selected_stage = stage;
                        frontend.selected_stage_mirror = stage;
                        frontend.game_state.selected_stage = stage;
                        if frontend.game_state.next_stage != frontend.game_state.selected_stage {
                            frontend.game_state.runtime_flags |= 8;
                            frontend.game_state.increment_unknown50();
                        }
                        frontend.game_state.begin_new_game_session(stats, 0);
                        if replay.as_ref().is_some_and(|r| r.mode == ReplayMode::Record) {
                            let mut runtime = ReplayRuntime::new_record(
                                "",
                                frontend.game_state.character,
                                frontend.game_state.shot_type,
                                frontend.game_state.difficulty,
                            );
                            runtime.record_configuration(cfg);
                            *replay = Some(runtime);
                        }
                        start_stage_request = Some(stage);
                    }
                    _ => {}
                }
            }
        } else if self.title_loaded.is_some() {
            if self.game_requested.is_none() {
                let Running {
                    frontend,
                    anm,
                    audio,
                    source,
                    input,
                    stats,
                    cfg,
                    title_loaded,
                    title_v_loaded,
                    ascii_loaded,
                    text_loaded,
                    replay,
                    recorder,
                    text_helper,
                    new_pad_buttons,
                    game_requested,
                    quit,
                    fps_counter,
                    ..
                } = self;
                let supervisor_flags = frontend.supervisor_flags;
                let score_shot = (frontend.game_state.character.clamp(0, 1) * 3
                    + frontend.game_state.shot_type.clamp(0, 2)) as usize;
                let score_stage = if frontend.game_state.selected_stage > 0 {
                    frontend.game_state.selected_stage
                } else {
                    frontend.selected_stage
                }
                .max(0) as usize;
                let score_entry_startup_suffix = stats
                    .records
                    .get(score_shot)
                    .map_or(0, |record| record.stage_startup_value(score_stage));
                let score_entry_slowdown_rate = fps_counter.slowdown_rate();
                let mut host = RuntimeHost {
                    anm,
                    recorder,
                    text_helper,
                    audio,
                    source,
                    replay,
                    title_loaded: *title_loaded,
                    title_v_loaded: *title_v_loaded,
                    ascii_loaded: *ascii_loaded,
                    text_loaded: *text_loaded,
                    new_pad_buttons: *new_pad_buttons,
                    supervisor_flags,
                    score_entry_startup_suffix,
                    score_entry_slowdown_rate,
                };
                frontend.update(input, stats, cfg, &mut host);
                if let Some(mode) = frontend.take_mode_request() {
                    log::info!("frontend requested game mode {mode}");
                    if mode == 3 {
                        *quit = true;
                    } else if mode == 7 {
                        let mut runtime = ReplayRuntime::new_record(
                            "",
                            frontend.game_state.character,
                            frontend.game_state.shot_type,
                            frontend.game_state.difficulty,
                        );
                        runtime.record_configuration(cfg);
                        *replay = Some(runtime);
                        frontend.game_state.begin_new_game_session(stats, 0);
                        let selected = frontend.selected_stage.max(1);
                        start_stage_request = Some(selected);
                    } else if mode == 12 {
                        frontend.game_state.begin_new_game_session(stats, 1);
                        start_stage_request = Some(frontend.selected_stage.max(1));
                    } else {
                        *game_requested = Some(mode);
                    }
                }
            }
            self.anm.update_primary();
            self.anm.update_secondary();
        }
        if return_to_title {
            if let Some(mut session) = self.game.take() {
                let mut pending_mode = None;
                let mut host = ResultAppHost {
                    anm: &mut self.anm,
                    audio: &mut self.audio,
                    source: &self.source,
                    replay: &mut self.replay,
                    front_loaded: self.front_loaded,
                    capture_loaded: self.capture_loaded,
                    pending_mode: &mut pending_mode,
                };
                session.result.cleanup(&mut host);
            }
            self.unload_game_vms();
            self.reset_frontend_to_title();
        }
        if start_ending_request {
            self.start_ending();
        }
        if start_stage_request.is_some() && self.game.is_some() {
            self.unload_game_vms();
        }
        if let Some(stage_index) = start_stage_request
            && let Err(e) = self.start_stage(stage_index)
        {
            log::error!("stage start failed: {e:#}");
            self.game_requested = Some(7);
        }
        self.audio.process_sound_commands();
        self.frame += 1;
    }

    /// `FpsCounterView::DrawFpsCounter`: called once per rendered frame at
    /// draw-chain priority 47; updates the half-second FPS sampler and draws
    /// the small `%2.1ffps` readout at (590, 470) with 30/40 FPS colors.
    /// `MainServiceAnmScreenshots` after Present: service pending
    /// `RequestCaptureRectangle` requests from the just-rendered frame. Texture
    /// requests copy the playfield rectangle into the capture ANM's
    /// render-target texture first; surface requests then capture the
    /// transition viewport rectangle into the requested manager surface slot,
    /// matching `MainServiceAnmScreenshots` order and unconditional
    /// request-index consumption.
    fn service_anm_screenshots(&mut self) {
        if self.anm.capture_surface_index < 0 && self.anm.capture_anm_index < 0 {
            return;
        }
        match self.gfx.read_frame() {
            Ok(img) => {
                if self.anm.capture_surface_index >= 0 {
                    self.anm.service_capture_to_texture(
                        &mut self.recorder,
                        img.width(),
                        img.height(),
                        img.as_raw(),
                    );
                }
                if self.anm.capture_anm_index >= 0 {
                    let surface_index = self.anm.capture_anm_index as usize;
                    self.anm.capture_to_surface(
                        surface_index,
                        self.anm.transition_viewport_unknown_2c,
                        self.anm.transition_viewport_unknown_30,
                        self.anm.transition_viewport_width,
                        self.anm.transition_viewport_height,
                        self.anm.transition_viewport_unknown_3c,
                        self.anm.transition_viewport_unknown_40,
                        self.anm.transition_viewport_width2,
                        self.anm.transition_viewport_height2,
                        img.width(),
                        img.height(),
                        img.as_raw(),
                    );
                    self.anm.capture_anm_index = -1;
                }
            }
            Err(e) => {
                log::warn!("capture frame: {e:#}");
                self.anm.capture_surface_index = -1;
                self.anm.capture_anm_index = -1;
            }
        }
    }

    /// `MainTakeScreenshot`: the snapshot key edge (Home/P, 0x800) writes the
    /// next free `snapshot/thNNN.bmp` (24-bit bottom-up BMP, max 1000 files).
    fn take_snapshot_if_requested(&mut self) {
        if !self.snapshot_requested {
            return;
        }
        self.snapshot_requested = false;
        let dir = self.source.dir.join("snapshot");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log::warn!("snapshot dir: {e}");
            return;
        }
        let mut chosen = None;
        for index in 0..1000u32 {
            let path = dir.join(format!("th{index:03}.bmp"));
            if !path.exists() {
                chosen = Some(path);
                break;
            }
        }
        let Some(path) = chosen else {
            return;
        };
        match self.gfx.read_frame() {
            Ok(img) => {
                let bytes = encode_bmp_24_rgba(img.width(), img.height(), img.as_raw());
                if let Err(e) = std::fs::write(&path, bytes) {
                    log::warn!("snapshot {}: {e}", path.display());
                }
            }
            Err(e) => log::warn!("snapshot frame: {e:#}"),
        }
    }

    fn draw_fps_counter(&mut self) {
        let now = self.pacer.elapsed_secs(Instant::now());
        let sample_gate_blocked = self
            .game
            .as_ref()
            .is_some_and(|session| session.result.state != 0);
        let _clock_reset =
            self.fps_counter
                .draw_frame(now, u32::from(self.cfg.frameskip), sample_gate_blocked);
        let fps = self.fps_counter.current_fps;
        let color = self.fps_counter.display_color(fps);
        self.ascii_manager.draw_immediate_small_string(
            &mut self.anm,
            &mut self.recorder,
            crate::core::types::Float3::new(590.0, 470.0, 0.0),
            &format!("{fps:2.1}fps"),
            color,
        );
    }

    fn draw(&mut self) {
        self.recorder.begin_frame();
        self.recorder.clear_color = [0, 0, 0, 255];
        let capture_needed = self.settings.shot_frame.is_some()
            || self.snapshot_requested
            || self.anm.capture_surface_index >= 0
            || self.anm.capture_anm_index >= 0;
        self.gfx.set_capture_needed(capture_needed);
        if self.ending.is_some() {
            self.recorder.clear(crate::out::drawlist::Rect::FULL, [0, 0, 0, 255]);
            if let Some(ending) = self.ending.as_ref() {
                for layer in 0..20 {
                    self.anm.draw_layer(layer, &mut self.recorder);
                }
                ending.transitions.draw(&mut self.recorder);
            }
            if let Some(ending) = self.ending.as_ref() {
                ending.runtime.draw(&mut self.anm, &mut self.recorder);
            }
            self.draw_fps_counter();
            if let Err(e) = self.gfx.render(&self.recorder) {
                log::error!("render failed: {e:#}");
            }
            self.service_anm_screenshots();
            self.take_snapshot_if_requested();
            return;
        }
        if let Some(session) = self.game.as_mut() {
            self.recorder.clear(crate::out::drawlist::Rect::FULL, [0, 0, 0, 255]);
            session.stage.draw_early(&mut self.anm, &mut self.recorder);
            let pending =
                std::mem::take(&mut session.stage.pending_transitions);
            for request in pending {
                session.transitions.spawn(
                    request.priority,
                    request.kind,
                    request.frames,
                    request.value0,
                    request.value1,
                    request.value2,
                );
            }
            self.anm.draw_layer(0, &mut self.recorder);
            session.stage.draw_late(&mut self.anm, &mut self.recorder);
            // Draw chain priority 14 (EnemyGameState AnmPairOwnerDrawCallback)
            // sits between layers 2 (priority 13) and 3 (priority 15): the
            // full-playfield spell-card background must stay behind enemies,
            // the player, bullets and HUD.
            for layer in 1..=2 {
                self.anm.draw_layer(layer, &mut self.recorder);
            }
            session
                .hud
                .draw_spell_background(&mut self.anm, &mut self.recorder);
            for layer in 3..=8 {
                self.anm.draw_layer(layer, &mut self.recorder);
            }
            // PlayerDrawCallbackBody gate: g_PlayerDrawGate54 aliases the
            // GameManager configuration options low byte (bit 0x80), then
            // checks no boss, no dialogue and results state 0.
            let auxiliary_span = if session.manager.configuration.options & 0x80 != 0
                && session.enemy.active_enemy_count != 0
                && !session.enemy.has_boss()
                && session.dialogue.is_none()
                && session.result.state == 0
                && self.frontend.game_state.timer.current != 0
            {
                self.frontend.game_state.timer.current
            } else {
                0
            };
            session.player.auxiliary_gauge_span = auxiliary_span;
            session.player.draw(&mut self.anm, &mut self.recorder);
            for layer in 9..=10 {
                self.anm.draw_layer(layer, &mut self.recorder);
            }
            session.items.draw(&mut self.anm, &mut self.recorder);
            for layer in 11..=12 {
                self.anm.draw_layer(layer, &mut self.recorder);
            }
            session.lasers.draw(&mut self.anm, &mut self.recorder);
            session
                .bullets
                .draw(&mut self.anm, &mut self.recorder);
            for layer in 13..=14 {
                self.anm.draw_layer(layer, &mut self.recorder);
            }
            // Draw chain priority 37 (EnemySpellPanelDrawCallback) draws the
            // spell bonus and counter digits before layer 15 (priority 41).
            session
                .hud
                .draw_spell_panel(&mut self.anm, &mut self.recorder);
            // Draw chain priorities 41/42/45 (layers 15/16/19) switch the
            // active viewport to the full-screen 640x480 UI camera; the
            // stage's playfield scissor must not clip the frame/HUD.
            self.recorder.set_scissor(None);
            self.anm.draw_layer(15, &mut self.recorder);
            self.anm.draw_layer(16, &mut self.recorder);
            self.anm.draw_layer(19, &mut self.recorder);
            session.transitions.draw_below(&mut self.recorder, 40);
            let player_position = session.player.draw_position;
            self.popups
                .draw(&mut self.anm, &mut self.recorder, player_position);
            session.hud.draw(&mut self.anm, &mut self.recorder);
            session.transitions.draw_at_least(&mut self.recorder, 40);
            self.ascii_manager
                .draw_gui_strings_queue(&mut self.anm, &mut self.recorder);
            self.ascii_manager
                .draw_strings_queue(&mut self.anm, &mut self.recorder);
            if let Some(active_dialogue) = session.dialogue.as_ref() {
                active_dialogue.draw(&mut self.anm, &mut self.recorder);
            }
            self.hint.draw(&self.anm, &mut self.recorder);
            if let Some(replay) = self.replay.as_ref()
                && replay.mode == ReplayMode::Playback
            {
                let fps = replay.replay_fps();
                let color = if fps < 30 {
                    0xff50_50ff
                } else if fps < 50 {
                    0xffa0_a0ff
                } else {
                    0xffff_ffff
                };
                self.ascii_manager.color = color;
                self.ascii_manager.draw_shadow = false;
                self.ascii_manager
                    .add_string(crate::core::types::Float3::new(383.0, 450.0, 0.0), format!("{fps:3}"));
                self.ascii_manager
                    .draw_strings_queue(&mut self.anm, &mut self.recorder);
                self.ascii_manager.color = 0xffff_ffff;
            }
            if session.result.state != 0 {
                let rows = session.result.draw_rows(
                    &session.result_ctx,
                    &self.stats,
                    &self.frontend.game_state,
                );
                for row in rows {
                    self.ascii_manager.color = row.color;
                    self.ascii_manager.draw_shadow = true;
                    self.ascii_manager.add_string(row.position, row.text);
                }
                self.ascii_manager
                    .draw_strings_queue(&mut self.anm, &mut self.recorder);
                self.ascii_manager.draw_shadow = false;
                self.ascii_manager.color = 0xffff_ffff;
            }
        } else if self.title_loaded.is_some() {
            self.recorder.clear(crate::out::drawlist::Rect::FULL, [0, 0, 0, 255]);
            for layer in 0..20 {
                self.anm.draw_layer(layer, &mut self.recorder);
            }
            if matches!(
                self.frontend.screen,
                crate::core::frontend::FrontEndScreen::Replay
                    | crate::core::frontend::FrontEndScreen::ReplaySave
                    | crate::core::frontend::FrontEndScreen::Practice
                    | crate::core::frontend::FrontEndScreen::ScoreEntry
            ) {
                let rows = match self.frontend.screen {
                    crate::core::frontend::FrontEndScreen::Replay => {
                        self.frontend.draw_replay_rows()
                    }
                    crate::core::frontend::FrontEndScreen::ReplaySave => {
                        self.frontend.draw_replay_save_rows()
                    }
                    crate::core::frontend::FrontEndScreen::ScoreEntry => {
                        self.frontend.draw_score_entry_rows(&self.stats)
                    }
                    _ => self.frontend.draw_practice_rows(&self.stats),
                };
                for row in rows {
                    self.ascii_manager.color = row.color;
                    self.ascii_manager.draw_shadow = row.shadow;
                    self.ascii_manager.add_string(row.position, row.text);
                }
                self.ascii_manager.draw_strings_queue(&mut self.anm, &mut self.recorder);
                self.ascii_manager.draw_shadow = false;
                self.ascii_manager.color = 0xffff_ffff;
            }
            if let Some(mode) = self.game_requested {
                self.recorder.draw_text(
                    128.0,
                    220.0,
                    format!("GameManager mode {mode} requested"),
                    [255, 255, 255, 255],
                    1.0,
                );
                self.recorder.draw_text(
                    150.0,
                    250.0,
                    "Gameplay translation milestone pending (Esc to quit)",
                    [200, 200, 200, 255],
                    0.8,
                );
            }
        } else {
            self.recorder.clear(crate::out::drawlist::Rect::FULL, [16, 12, 28, 255]);
            let title = WINDOW_TITLE;
            self.recorder.draw_text(140.0, 150.0, title, [255, 255, 255, 255], 1.5);
            self.recorder.draw_text(
                210.0,
                205.0,
                "Pure-Rust Wayland/Vulkan/OpenGL port (v1.00a)",
                [180, 220, 255, 255],
                1.0,
            );
            self.recorder.draw_text(
                210.0,
                250.0,
                format!(
                    "th10.dat entries: {}",
                    self.source.archive.as_ref().map_or(0, |a| a.entries().len())
                ),
                [200, 200, 200, 255],
                0.9,
            );
            self.recorder.draw_text(
                210.0,
                275.0,
                format!("ANM resources loaded: {}", self.anm.loadeds.len()),
                [200, 200, 200, 255],
                0.9,
            );
            self.recorder.draw_text(
                210.0,
                300.0,
                format!(
                    "input {:#06x}  pressed {:#06x}  frame {}",
                    self.input.current, self.input.pressed, self.frame
                ),
                [200, 200, 200, 255],
                0.9,
            );
            self.recorder.draw_text(
                210.0,
                340.0,
                "Enter: confirm SE   Esc: quit",
                [160, 160, 160, 255],
                0.8,
            );
        }
        self.draw_fps_counter();
        if let Err(e) = self.gfx.render(&self.recorder) {
            log::error!("render failed: {e:#}");
        }
        self.service_anm_screenshots();
        self.take_snapshot_if_requested();
    }

    fn save_on_exit(&mut self) {
        if self.settings.is_tool_run() {
            return;
        }
        let Some(dir) = &self.save_dir else {
            return;
        };
        if let Err(e) = std::fs::create_dir_all(dir) {
            log::warn!("save dir {}: {e}", dir.display());
            return;
        }
        if let Err(e) = std::fs::write(dir.join("th10.cfg"), self.cfg.to_bytes()) {
            log::warn!("th10.cfg: {e}");
        }
        if self.cfg.hint_mode == 2 {
            let hint_dir = dir.join("hint");
            if let Err(e) = std::fs::create_dir_all(&hint_dir) {
                log::warn!("hint dir: {e}");
            } else {
                let exported = self
                    .hint
                    .export_automatic_hints(current_hint_date());
                if let Err(e) = std::fs::write(hint_dir.join("hint_auto.txt"), exported) {
                    log::warn!("hint_auto.txt: {e}");
                }
            }
        }
        match self.stats.save() {
            Ok(bytes) => {
                if let Err(e) = std::fs::write(dir.join("scoreth10.dat"), bytes) {
                    log::warn!("scoreth10.dat: {e}");
                }
            }
            Err(e) => log::warn!("scoreth10.dat save: {e}"),
        }
    }
}

// ---------------------------------------------------------------------------
// winit application shell

/// File written once when the startup report contains a `[FAIL]` line.
pub const STARTUP_FAILURE_LOG_FILE: &str = "startup-failure.log";
const STARTUP_FAILURE_LOG_MAX_BYTES: usize = 8 * 1024;
const STARTUP_FAILURE_LOG_TRUNCATED: &str = "\n... (truncated)\n";
const STARTUP_AUDIO_LOG_LINES: usize = 32;

fn format_startup_env_pair(name: &str, value: Option<&str>) -> String {
    match value {
        Some("") => format!("{name}=<empty>"),
        Some(value) => format!("{name}={value}"),
        None => format!("{name}=<unset>"),
    }
}

fn startup_env_value(name: &str) -> String {
    let value = std::env::var(name).ok();
    format_startup_env_pair(name, value.as_deref())
}

fn truncate_startup_log(mut text: String, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text;
    }
    let limit = max_bytes.saturating_sub(STARTUP_FAILURE_LOG_TRUNCATED.len());
    let mut cut = limit.min(text.len());
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text.push_str(STARTUP_FAILURE_LOG_TRUNCATED);
    text
}

fn unix_timestamp_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn absolute_path(path: std::path::PathBuf) -> std::path::PathBuf {
    if path.is_absolute() {
        return path;
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(path),
        Err(_) => path,
    }
}

#[cfg(feature = "platform")]
struct StartupDiagnostics {
    report_lines: Vec<String>,
    failures: Vec<String>,
    video_adapter: Option<&'static str>,
    video_error: Option<&'static str>,
    audio_status: Result<String, String>,
    bgm_tracks: usize,
    sfx_clips: usize,
    archive_ok: bool,
    bgm_dat_ok: bool,
    gamepads: Option<usize>,
    config_from_file: bool,
    config_path: String,
    bgm_volume: i8,
    sfx_volume: i8,
}

#[cfg(feature = "platform")]
fn format_startup_failure_log(diag: &StartupDiagnostics) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let _ = writeln!(out, "th10 startup failure diagnostics");
    let _ = writeln!(out, "version: {}", crate::version::label());
    let _ = writeln!(out, "title: {WINDOW_TITLE}");
    let _ = writeln!(
        out,
        "target: {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let _ = writeln!(out, "timestamp_unix: {}", unix_timestamp_secs());
    let cwd = match std::env::current_dir() {
        Ok(dir) => dir.display().to_string(),
        Err(_) => "<unknown>".to_owned(),
    };
    let _ = writeln!(out, "working_directory: {cwd}");
    let _ = writeln!(out);

    let _ = writeln!(out, "startup report:");
    for line in &diag.report_lines {
        let _ = writeln!(out, "  {line}");
    }
    let failed = if diag.failures.is_empty() {
        "none".to_owned()
    } else {
        diag.failures.join(", ")
    };
    let _ = writeln!(out, "failed_checks: {failed}");
    let _ = writeln!(out);

    let _ = writeln!(out, "video:");
    let _ = writeln!(
        out,
        "  backend: {}",
        crate::render::gfx::VIDEO_BACKEND_NAME
    );
    let _ = writeln!(
        out,
        "  adapter: {}",
        diag.video_adapter.unwrap_or("<none>")
    );
    let _ = writeln!(
        out,
        "  init_error: {}",
        diag.video_error.unwrap_or("<none>")
    );
    let _ = writeln!(out, "audio:");
    match &diag.audio_status {
        Ok(description) => {
            let _ = writeln!(out, "  status: OK");
            let _ = writeln!(out, "  backend: {description}");
        }
        Err(error) if error.contains("TH10_NO_AUDIO") => {
            let _ = writeln!(out, "  status: SKIP");
            let _ = writeln!(out, "  reason: {error}");
        }
        Err(error) => {
            let _ = writeln!(out, "  status: FAIL");
            let _ = writeln!(out, "  error: {error}");
        }
    }
    let _ = writeln!(out, "  bgm_tracks_available: {}", diag.bgm_tracks);
    let _ = writeln!(out, "  sfx_clips_loaded: {}", diag.sfx_clips);
    let _ = writeln!(out, "assets:");
    let _ = writeln!(
        out,
        "  th10.dat: {}",
        if diag.archive_ok { "OK" } else { "MISSING/FAILED" }
    );
    let _ = writeln!(
        out,
        "  thbgm.dat: {}",
        if diag.bgm_dat_ok { "OK" } else { "MISSING" }
    );
    let _ = writeln!(out, "input:");
    match diag.gamepads {
        Some(count) => {
            let _ = writeln!(out, "  gamepads_detected: {count}");
        }
        None => {
            let _ = writeln!(out, "  gamepads: disabled by TH10_NO_GAMEPAD");
        }
    }
    let _ = writeln!(out, "config:");
    let _ = writeln!(
        out,
        "  source: {}",
        if diag.config_from_file {
            "th10.cfg"
        } else {
            "defaults"
        }
    );
    let _ = writeln!(out, "  resolved_path: {}", diag.config_path);
    let _ = writeln!(out, "  music_mode: WAV (1)");
    let _ = writeln!(out, "  bgm_volume: {}", diag.bgm_volume);
    let _ = writeln!(out, "  sfx_volume: {}", diag.sfx_volume);
    let _ = writeln!(out, "environment:");
    for name in [
        "XDG_RUNTIME_DIR",
        "WAYLAND_DISPLAY",
        "PULSE_SERVER",
        "XDG_DATA_HOME",
        "TH10_ASSETS_DIR",
        "TH10_DIR",
        "TH10_HEADLESS",
        "TH10_FAST_FRAMES",
        "TH10_NO_AUDIO",
        "TH10_AUDIO_DEBUG",
        "TH10_NO_GAMEPAD",
        "TH10_INPUT",
        "TH10_SCRIPT_KEYS",
        "RUST_LOG",
    ] {
        let _ = writeln!(out, "  {}", startup_env_value(name));
    }

    let mut audio_lines: Vec<String> = crate::audio::audio::recent_audio_debug()
        .into_iter()
        .filter(|line| !line.starts_with("sfx decoded "))
        .collect();
    if audio_lines.len() > STARTUP_AUDIO_LOG_LINES {
        audio_lines = audio_lines.split_off(audio_lines.len() - STARTUP_AUDIO_LOG_LINES);
    }
    let _ = writeln!(out, "recent audio log:");
    if audio_lines.is_empty() {
        let _ = writeln!(out, "  <none>");
    } else {
        for line in audio_lines {
            let _ = writeln!(out, "  {line}");
        }
    }
    truncate_startup_log(out, STARTUP_FAILURE_LOG_MAX_BYTES)
}

#[cfg(feature = "platform")]
fn write_startup_failure_log(
    game_dir: &std::path::Path,
    contents: &str,
) -> Result<std::path::PathBuf, String> {
    let path = absolute_path(game_dir.to_path_buf()).join(STARTUP_FAILURE_LOG_FILE);
    std::fs::write(&path, contents)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

/// Prints the seven-line startup subsystem summary before the title screen.
/// When any subsystem reports `[FAIL]`, writes one compact diagnostics file and
/// prints its location below the summary.
#[cfg(feature = "platform")]
fn print_startup_status(r: &mut Running) {
    use std::io::Write as _;

    let cfg = &r.cfg;
    let tracks = r.audio.bgm_track_count();
    let sfx = r.audio.sfx_clip_count();
    let archive_ok = r.source.has_archive();
    let bgm_dat_ok = crate::sources::find_file(&r.source.dir, "thbgm.dat").is_file();
    let config_from_file = r.config_from_file;
    let config_base = r
        .save_dir
        .clone()
        .unwrap_or_else(|| r.source.dir.clone());
    let config_path = absolute_path(config_base.join("th10.cfg"))
        .display()
        .to_string();
    let gamepads = if std::env::var_os("TH10_NO_GAMEPAD").is_some() {
        None
    } else {
        Some(r.joystick.connected_count())
    };
    let audio = crate::audio::audio::audio_status();
    let video_adapter = crate::render::gfx::video_adapter_info();
    let video_error = crate::render::gfx::video_init_error();
    let mut failures = Vec::new();
    let mut report_lines = Vec::with_capacity(7);

    report_lines.push(format!(
        "{} — {} (v1.00a)",
        crate::version::label(),
        WINDOW_TITLE
    ));
    if let Some(adapter) = video_adapter {
        report_lines.push(format!(
            "[ OK ] Video: {} — {adapter}",
            crate::render::gfx::VIDEO_BACKEND_NAME
        ));
    } else {
        let reason = video_error.unwrap_or("backend not initialized");
        report_lines.push(format!(
            "[FAIL] Video: {} — {reason}",
            crate::render::gfx::VIDEO_BACKEND_NAME
        ));
        failures.push("Video".to_owned());
    }
    match &audio {
        Ok(description) if tracks > 0 && sfx > 0 => {
            report_lines.push(format!("[ OK ] Audio: {description}"));
        }
        Ok(description) => {
            report_lines.push(format!(
                "[FAIL] Audio: {description} — {tracks} BGM tracks, {sfx} SFX loaded"
            ));
            failures.push("Audio".to_owned());
        }
        Err(err) if err.contains("TH10_NO_AUDIO") => {
            report_lines.push(format!("[SKIP] Audio: {err}"));
        }
        Err(err) => {
            report_lines.push(format!("[FAIL] Audio: {err}"));
            failures.push("Audio".to_owned());
        }
    }
    if let Some(count) = gamepads {
        report_lines.push(format!(
            "[ OK ] Input: Wayland keyboard/mouse + gamepad hotplug — {count} gamepad(s) detected"
        ));
    } else {
        report_lines.push(
            "[ OK ] Input: Wayland keyboard/mouse — gamepad disabled by TH10_NO_GAMEPAD"
                .to_owned(),
        );
    }
    let assets_tag = if archive_ok && bgm_dat_ok {
        "[ OK ]"
    } else if archive_ok {
        "[WARN]"
    } else {
        "[FAIL]"
    };
    if !archive_ok {
        failures.push("Assets".to_owned());
    }
    report_lines.push(format!(
        "{assets_tag} Assets: th10.dat {}, thbgm.dat {} — {tracks} BGM tracks, {sfx} SFX loaded",
        if archive_ok { "OK" } else { "MISSING" },
        if bgm_dat_ok { "OK" } else { "MISSING" },
    ));
    let config_ok = cfg.bgm_volume != 0 || cfg.sfx_volume != 0;
    report_lines.push(format!(
        "{} Config: {} — music=WAV, BGM volume={}, SFX volume={}",
        if config_ok { "[ OK ]" } else { "[WARN]" },
        if config_from_file {
            "th10.cfg"
        } else {
            "defaults"
        },
        cfg.bgm_volume,
        cfg.sfx_volume,
    ));
    report_lines.push("[ OK ] Startup complete — opening title screen".to_owned());

    for line in &report_lines {
        println!("{line}");
    }
    if !failures.is_empty() {
        let diag = StartupDiagnostics {
            report_lines: report_lines.clone(),
            failures,
            video_adapter,
            video_error,
            audio_status: audio,
            bgm_tracks: tracks,
            sfx_clips: sfx,
            archive_ok,
            bgm_dat_ok,
            gamepads,
            config_from_file,
            config_path,
            bgm_volume: cfg.bgm_volume,
            sfx_volume: cfg.sfx_volume,
        };
        let contents = format_startup_failure_log(&diag);
        match write_startup_failure_log(&config_base, &contents) {
            Ok(path) => println!("[INFO] Startup diagnostics saved to: {}", path.display()),
            Err(error) => println!("[WARN] Could not save startup diagnostics: {error}"),
        }
    }
    let _ = std::io::stdout().flush();
}

#[cfg(feature = "platform")]
enum Shell {
    Loading,
    Running(Box<Running>),
}

#[cfg(feature = "platform")]
enum UserEvent {
    Ready(Box<Running>),
    Failed { msg: String },
}

#[cfg(feature = "platform")]
struct App {
    shell: Shell,
    window: Option<Arc<Window>>,
    step: Option<std::pin::Pin<Box<dyn std::future::Future<Output = UserEvent>>>>,
    setup: Settings,
    source: Source,
    display: Display,
}

#[cfg(feature = "platform")]
#[derive(Clone, Copy)]
struct Display {
    alt: bool,
    fullscreen: bool,
    headless: bool,
}

#[cfg(feature = "platform")]
impl App {
    fn new(source: Source, s: Settings) -> Self {
        let headless = s.headless;
        Self {
            shell: Shell::Loading,
            window: None,
            step: None,
            display: Display {
                alt: false,
                fullscreen: !headless,
                headless,
            },
            setup: s,
            source,
        }
    }

    fn window(&self) -> &Arc<Window> {
        // Only called after `resumed` created the window.
        self.window.as_ref().expect("window")
    }

    fn spawn(
        &mut self,
        el: &ActiveEventLoop,
        fut: impl std::future::Future<Output = UserEvent> + 'static,
    ) {
        self.step = Some(Box::pin(fut));
        self.poll_step(el);
    }

    fn poll_step(&mut self, el: &ActiveEventLoop) {
        let Some(mut fut) = self.step.take() else {
            return;
        };
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match fut.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(ev) => {
                el.set_control_flow(ControlFlow::Wait);
                self.user_event(el, ev);
            }
            std::task::Poll::Pending => {
                self.step = Some(fut);
                el.set_control_flow(ControlFlow::Poll);
            }
        }
    }

    fn set_fullscreen(&mut self, on: bool) {
        if self.display.headless {
            return;
        }
        self.display.fullscreen = on;
        let window = self.window();
        if on {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        } else {
            window.set_fullscreen(None);
            let _ = window.request_inner_size(LogicalSize::new(
                DEFAULT_WINDOW_WIDTH,
                DEFAULT_WINDOW_HEIGHT,
            ));
        }
    }

    fn report_failure(&mut self, el: &ActiveEventLoop, msg: &str) {
        crate::crashlog::report("start-up failure", msg, None);
        eprintln!("th10: The game could not start:\n{msg}");
        el.exit();
    }

    fn close(&mut self, el: &ActiveEventLoop) {
        if let Shell::Running(r) = &mut self.shell {
            r.save_on_exit();
        }
        el.exit();
    }


}

#[cfg(feature = "platform")]
impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let window = Arc::new(
            el.create_window(window_attrs(
                self.display.fullscreen,
                self.display.headless,
            ))
            .expect("window"),
        );
        if self.display.fullscreen && !self.display.headless {
            // Re-assert borderless fullscreen once the window exists; some
            // Wayland compositors only honor it after the initial map.
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        } else if !self.display.headless {
            let _ = window.request_inner_size(LogicalSize::new(
                DEFAULT_WINDOW_WIDTH,
                DEFAULT_WINDOW_HEIGHT,
            ));
        }
        self.window = Some(window.clone());
        let display = el.owned_display_handle();
        let s = self.setup.clone();
        let source = self.source.clone();
        self.spawn(el, async move {
            let gfx = match Gfx::new(window.clone(), display).await {
                Ok(g) => g,
                Err(e) => return failed(e).await,
            };
            match Running::new(gfx, source, s) {
                Ok(r) => UserEvent::Ready(Box::new(r)),
                Err(e) => failed(e).await,
            }
        });
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: UserEvent) {
        match ev {
            UserEvent::Ready(mut r) => {
                if !r.settings.is_tool_run() {
                    print_startup_status(&mut r);
                }
                r.pacer.start(Instant::now());
                r.pending_frames = 1;
                if r.pacer.is_fast() {
                    el.set_control_flow(ControlFlow::Poll);
                }
                self.shell = Shell::Running(r);
                self.window().request_redraw();
            }
            UserEvent::Failed { msg } => self.report_failure(el, &msg),
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.step.is_some() {
            return self.poll_step(el);
        }
        if let Shell::Running(r) = &mut self.shell {
            if r.quit {
                self.close(el);
                return;
            }
            let now = Instant::now();
            match r.pacer.poll(now) {
                Tick::Run(frames) => {
                    r.pending_frames = frames;
                    if r.pacer.is_fast() {
                        el.set_control_flow(ControlFlow::Poll);
                    }
                    self.window().request_redraw();
                }
                Tick::Wait(_) => {
                    el.set_control_flow(ControlFlow::WaitUntil(r.pacer.next_deadline()));
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, ev: WindowEvent) {
        match ev {
            WindowEvent::CloseRequested => self.close(el),
            WindowEvent::ModifiersChanged(m) => {
                self.display.alt = m.state().alt_key();
            }
            WindowEvent::Resized(size) => {
                if let Shell::Running(r) = &mut self.shell {
                    r.gfx.resize(size.width, size.height);
                }
                self.window().request_redraw();
            }
            WindowEvent::Focused(f) => {
                if let Shell::Running(r) = &mut self.shell {
                    r.keyboard.set_focus(f);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(k) = event.physical_key {
                    if event.state == ElementState::Pressed && is_fullscreen_key(self.display.alt, k) {
                        self.set_fullscreen(!self.display.fullscreen);
                        return;
                    }
                    if let Shell::Running(r) = &mut self.shell {
                        r.keyboard.key(k, event.state == ElementState::Pressed);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let quit = if let Shell::Running(r) = &mut self.shell {
                    let steps = r.pending_frames.max(1);
                    r.pending_frames = 0;
                    for _ in 0..steps {
                        r.step_frame();
                    }
                    r.draw();
                    if let Some(shot_frame) = r.settings.shot_frame
                        && r.frame >= shot_frame
                    {
                        let path = "/tmp/th10_shot.png";
                        match r.gfx.read_frame() {
                            Ok(img) => {
                                if let Some((w, h)) = r.settings.shot_size {
                                    let scaled = image::imageops::resize(
                                        &img,
                                        w,
                                        h,
                                        image::imageops::FilterType::Nearest,
                                    );
                                    if let Err(e) = scaled.save(path) {
                                        log::error!("screenshot {path}: {e}");
                                    }
                                } else if let Err(e) = img.save(path) {
                                    log::error!("screenshot {path}: {e}");
                                }
                            }
                            Err(e) => log::error!("capture: {e:#}"),
                        }
                        true
                    } else {
                        r.quit || r.gfx.exit_requested()
                    }
                } else {
                    false
                };
                if quit {
                    self.close(el);
                }
            }
            _ => {}
        }
    }
}

#[cfg(feature = "platform")]
async fn failed(e: anyhow::Error) -> UserEvent {
    log::error!("startup failed: {e:#}");
    UserEvent::Failed {
        msg: format!("{e:#}"),
    }
}

#[cfg(feature = "platform")]
fn is_fullscreen_key(alt: bool, key: KeyCode) -> bool {
    match key {
        KeyCode::F11 => true,
        KeyCode::Enter | KeyCode::NumpadEnter => alt,
        _ => false,
    }
}

#[cfg(feature = "platform")]
fn window_attrs(fullscreen: bool, headless: bool) -> winit::window::WindowAttributes {
    let attrs = Window::default_attributes()
        .with_title(WINDOW_TITLE)
        .with_visible(!headless);
    let attrs = crate::icon::attrs(attrs);
    attrs
        .with_inner_size(LogicalSize::new(
            DEFAULT_WINDOW_WIDTH,
            DEFAULT_WINDOW_HEIGHT,
        ))
        .with_resizable(false)
        .with_fullscreen(
            (fullscreen && !headless).then_some(Fullscreen::Borderless(None)),
        )
}

/// Runs the game window with the given data source and settings.
#[cfg(feature = "platform")]
pub fn run(source: Source, s: Settings) {
    let el = EventLoop::<UserEvent>::with_user_event()
        .build()
        .expect("event loop");
    let mut app = App::new(source, s);
    if let Err(e) = el.run_app(&mut app) {
        log::error!("event loop: {e}");
    }
}

/// Original Japanese window title.
pub fn title() -> &'static str {
    WINDOW_TITLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_title_uses_exact_visible_convention() {
        assert_eq!(
            WINDOW_TITLE,
            "東方風神録\u{3000}\u{FF5E} Mountain of Faith."
        );
        let chars: Vec<char> = WINDOW_TITLE.chars().collect();
        assert_eq!(chars[5], '\u{3000}');
        assert_eq!(chars[6], '\u{FF5E}');
        assert_eq!(chars[7], ' ');
        assert!(WINDOW_TITLE.ends_with("Faith."));
        assert_eq!(title(), WINDOW_TITLE);
    }

    #[test]
    fn gui_score_add_divides_by_ten_and_clamps() {
        let mut state = crate::core::game_state::GameScoreState::default();
        add_gui_score(&mut state, 12345);
        assert_eq!(state.score, 1234);
        state.score = 999_999_990;
        add_gui_score(&mut state, 1_000_000_000);
        assert_eq!(state.score, 999_999_999);
    }

    #[cfg(feature = "platform")]
    #[test]
    fn window_defaults_are_fullscreen_with_1024x768_windowed_size() {
        assert_eq!(DEFAULT_WINDOW_WIDTH, 1024.0);
        assert_eq!(DEFAULT_WINDOW_HEIGHT, 768.0);
        let app = App::new(
            Source::from_parts(std::path::PathBuf::new(), None),
            Settings::default(),
        );
        assert!(app.display.fullscreen);
        assert!(!app.display.headless);

        let mut headless_settings = Settings::default();
        headless_settings.headless = true;
        let headless = App::new(
            Source::from_parts(std::path::PathBuf::new(), None),
            headless_settings,
        );
        assert!(headless.display.headless);
        assert!(!headless.display.fullscreen);
    }

    #[test]
    fn bmp_encoder_writes_bottom_up_bgr_frame() {
        // 2x2 RGBA frame: top row red, green; bottom row blue, white.
        let rgba = [
            255, 0, 0, 255, 0, 255, 0, 255,
            0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let bmp = encode_bmp_24_rgba(2, 2, &rgba);
        assert_eq!(bmp.len(), 54 + 2 * 2 * 3);
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().expect("unexpected unwrap")), bmp.len() as u32);
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().expect("unexpected unwrap")), 54);
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().expect("unexpected unwrap")), 2);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().expect("unexpected unwrap")), 2);
        assert_eq!(u16::from_le_bytes(bmp[28..30].try_into().expect("unexpected unwrap")), 24);
        // Bottom row first, in BGR order: blue (0,0,255), white (255,255,255).
        assert_eq!(&bmp[54..60], &[255, 0, 0, 255, 255, 255]);
        // Top row second: red (255,0,0), green (0,255,0).
        assert_eq!(&bmp[60..66], &[0, 0, 255, 0, 255, 0]);
    }

    #[test]
    fn startup_log_formatting_helpers() {
        assert_eq!(format_startup_env_pair("A", None), "A=<unset>");
        assert_eq!(format_startup_env_pair("A", Some("")), "A=<empty>");
        assert_eq!(format_startup_env_pair("A", Some("1")), "A=1");
        assert_eq!(truncate_startup_log("abc".to_owned(), 16), "abc");
        let long = truncate_startup_log("é".repeat(40), 32);
        assert!(long.len() <= 32);
        assert!(long.ends_with("... (truncated)\n"));
    }
}
