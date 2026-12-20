//! Window and frame loop on winit (Wayland-only), wgpu Vulkan and
//! oxisound-pulse audio.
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
use crate::core::anm::{AnmManager, F_DRAW_ENABLED, LoadedId};
use crate::core::config::Config;
use crate::core::frontend::{
    FRONT_END_RENDER_LAYER, FrontEndController, FrontEndHost,
};
use crate::core::input::{PAUSE, poll_input_frame};
use crate::core::rng::Rng;
use crate::formats::score::Statistics;
use crate::joystick::Joystick;
use crate::out::drawlist::{Recorder, Renderer};
use crate::pacer::{Pacer, Tick};
use crate::platform::Keyboard;
use crate::render::gfx::Gfx;
use crate::settings::Settings;
use crate::sources::Source;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

/// Original Japanese window title.
pub const WINDOW_TITLE: &str = "東方風神録　～ Mountain of Faith.";

struct Running {
    gfx: Gfx,
    source: Source,
    settings: Settings,
    cfg: Config,
    stats: Statistics,
    input: crate::core::input::InputBinding,
    keyboard: Keyboard,
    joystick: Joystick,
    audio: Audio,
    anm: AnmManager,
    recorder: Recorder,
    frame: u64,
    input_script: Option<(Vec<u16>, usize)>,
    quit: bool,
    save_dir: Option<std::path::PathBuf>,
    pacer: Pacer,
    pending_frames: u32,
    title_loaded: Option<LoadedId>,
    title_v_loaded: Option<LoadedId>,
    ascii_loaded: Option<LoadedId>,
    frontend: FrontEndController,
    game_requested: Option<i32>,
}

/// Adapter wiring the deterministic front-end controller to the live ANM
/// manager and audio mixer.
struct RuntimeHost<'a> {
    anm: &'a mut AnmManager,
    audio: &'a mut Audio,
    title_loaded: Option<LoadedId>,
    title_v_loaded: Option<LoadedId>,
    ascii_loaded: Option<LoadedId>,
}

impl FrontEndHost for RuntimeHost<'_> {
    fn play_se(&mut self, sound_id: i32) {
        if let Ok(id) = usize::try_from(sound_id) {
            self.audio.play_se(id, 0, 0);
        }
    }

    fn start_title_music(&mut self) {
        self.audio.play_bgm_name("th10_02.wav");
    }

    fn queue_sound_command(&mut self, _command: &str, _opcode: i32, _argument: i32) {}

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
        None
    }

    fn selection_transition_started(&mut self) {}

    fn unlock_practice_records(&mut self) {}
}

impl Running {
    fn new(gfx: Gfx, source: Source, settings: Settings) -> anyhow::Result<Self> {
        let settings_turbo = settings.turbo;
        let save_dir = settings.save_dir.clone().or_else(|| Some(source.dir.clone()));
        let cfg_data = save_dir
            .as_deref()
            .and_then(|d| std::fs::read(crate::sources::find_file(d, "th10.cfg")).ok());
        let cfg = Config::load(cfg_data.as_deref());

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
        let mut recorder = Recorder::new();
        let mut title_loaded = None;
        let mut title_v_loaded = None;
        let mut ascii_loaded = None;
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
                            2 => ascii_loaded = Some(id),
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

        Ok(Self {
            gfx,
            source,
            settings,
            cfg,
            stats,
            input,
            keyboard: Keyboard::new(),
            joystick: Joystick::new(),
            audio,
            anm,
            recorder,
            frame: 0,
            input_script,
            quit: false,
            save_dir,
            pacer: Pacer::new(settings_turbo),
            pending_frames: 0,
            title_loaded,
            title_v_loaded,
            ascii_loaded,
            frontend: FrontEndController::new(),
            game_requested: None,
        })
    }

    fn poll_input(&mut self) {
        let (mut pad, _start_held) = self.joystick.poll();
        pad.x_threshold = i32::from(self.cfg.stick_threshold_x);
        pad.y_threshold = i32::from(self.cfg.stick_threshold_y);
        let mut word = self.keyboard.word();
        if let Some((script, index)) = &mut self.input_script {
            word = script.get(*index).copied().unwrap_or(0);
            *index += 1;
        }
        let _ = poll_input_frame(&mut self.input, word, &pad);
        if (self.title_loaded.is_none() || self.game_requested.is_some())
            && self.input.pressed & PAUSE != 0
        {
            // Diagnostic fallback and the pending-gameplay placeholder keep
            // Esc as quit; the translated front-end uses Esc as menu cancel.
            self.quit = true;
        }
    }

    fn step(&mut self) {
        self.poll_input();
        if self.title_loaded.is_some() {
            if self.game_requested.is_none() {
                let Running {
                    frontend,
                    anm,
                    audio,
                    input,
                    stats,
                    cfg,
                    title_loaded,
                    title_v_loaded,
                    ascii_loaded,
                    game_requested,
                    quit,
                    ..
                } = self;
                let mut host = RuntimeHost {
                    anm,
                    audio,
                    title_loaded: *title_loaded,
                    title_v_loaded: *title_v_loaded,
                    ascii_loaded: *ascii_loaded,
                };
                frontend.update(input, stats, cfg, &mut host);
                if let Some(mode) = frontend.take_mode_request() {
                    log::info!("frontend requested game mode {mode}");
                    if mode == 3 {
                        *quit = true;
                    } else {
                        *game_requested = Some(mode);
                    }
                }
            }
            self.anm.update_primary();
            self.anm.update_secondary();
        }
        self.frame += 1;
    }

    fn draw(&mut self) {
        self.recorder.begin_frame();
        self.recorder.clear_color = [0, 0, 0, 255];
        if self.title_loaded.is_some() {
            self.recorder.clear(crate::out::drawlist::Rect::FULL, [0, 0, 0, 255]);
            for layer in 0..20 {
                self.anm.draw_layer(layer, &mut self.recorder);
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
            let title = "東方風神録 ～ Mountain of Faith.";
            self.recorder.draw_text(140.0, 150.0, title, [255, 255, 255, 255], 1.5);
            self.recorder.draw_text(
                210.0,
                205.0,
                "Pure-Rust Wayland/Vulkan port (v1.00a)",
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
        if let Err(e) = self.gfx.render(&self.recorder) {
            log::error!("render failed: {e:#}");
        }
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

enum Shell {
    Loading,
    Running(Box<Running>),
}

enum UserEvent {
    Ready(Box<Running>),
    Failed { msg: String },
}

struct App {
    shell: Shell,
    window: Option<Arc<Window>>,
    step: Option<std::pin::Pin<Box<dyn std::future::Future<Output = UserEvent>>>>,
    setup: Settings,
    source: Source,
    display: Display,
}

#[derive(Clone, Copy)]
struct Display {
    alt: bool,
    fullscreen: bool,
}

impl App {
    fn new(source: Source, s: Settings) -> Self {
        Self {
            shell: Shell::Loading,
            window: None,
            step: None,
            display: Display {
                alt: false,
                fullscreen: true,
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
        self.display.fullscreen = on;
        self.window()
            .set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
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

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let window = Arc::new(el.create_window(window_attrs(self.display.fullscreen)).expect("window"));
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
                r.pacer.start(Instant::now());
                r.pending_frames = 1;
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
                        r.step();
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
                        r.quit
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

async fn failed(e: anyhow::Error) -> UserEvent {
    log::error!("startup failed: {e:#}");
    UserEvent::Failed {
        msg: format!("{e:#}"),
    }
}

fn is_fullscreen_key(alt: bool, key: KeyCode) -> bool {
    match key {
        KeyCode::F11 => true,
        KeyCode::Enter | KeyCode::NumpadEnter => alt,
        _ => false,
    }
}

fn window_attrs(fullscreen: bool) -> winit::window::WindowAttributes {
    let attrs = Window::default_attributes().with_title(WINDOW_TITLE);
    let attrs = crate::icon::attrs(attrs);
    attrs
        .with_inner_size(LogicalSize::new(1024.0, 768.0))
        .with_resizable(false)
        .with_fullscreen(fullscreen.then_some(Fullscreen::Borderless(None)))
}

/// Runs the game window with the given data source and settings.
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
