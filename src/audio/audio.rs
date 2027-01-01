//! Audio mixer backed by the native PulseAudio/PipeWire protocol through
//! pure-Rust `oxisound-core` + `oxisound-pulse` (no ALSA, no libpulse, no C).
//!
//! Sound effects are the 37 `se_*.wav` members of `th10.dat`; background
//! music streams from `thbgm.dat` using the `thbgm.fmt` table (`WAVEFORMATEX`
//! 44.1 kHz stereo 16-bit PCM, raw stereo frames).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::core::sound::{
    SoundCommand, SoundCommandQueue, SOUND_COMMAND_FADE_BGM, SOUND_COMMAND_LOAD_BGM,
    SOUND_COMMAND_PAUSE_BGM, SOUND_COMMAND_PRELOAD_BGM, SOUND_COMMAND_RELEASE_BGM,
    SOUND_COMMAND_SET_BGM_VOLUME, SOUND_COMMAND_STOP_BGM, SOUND_COMMAND_UNPAUSE_BGM,
};
use crate::formats::thbgm::{Track, parse_fmt};

/// The 37 sound-effect filenames in load order (`g_SoundFileNames`).
pub const SOUND_FILE_NAMES: [&str; 37] = [
    "se_plst00.wav",
    "se_enep00.wav",
    "se_pldead00.wav",
    "se_power0.wav",
    "se_power1.wav",
    "se_tan00.wav",
    "se_tan01.wav",
    "se_tan02.wav",
    "se_ok00.wav",
    "se_cancel00.wav",
    "se_select00.wav",
    "se_gun00.wav",
    "se_cat00.wav",
    "se_lazer00.wav",
    "se_lazer01.wav",
    "se_enep01.wav",
    "se_damage00.wav",
    "se_item00.wav",
    "se_kira00.wav",
    "se_kira01.wav",
    "se_kira02.wav",
    "se_timeout.wav",
    "se_graze.wav",
    "se_powerup.wav",
    "se_pause.wav",
    "se_cardget.wav",
    "se_option.wav",
    "se_damage01.wav",
    "se_timeout2.wav",
    "se_invalid.wav",
    "se_slash.wav",
    "se_ch00.wav",
    "se_ch01.wav",
    "se_hint00.wav",
    "se_extend.wav",
    "se_bonus3.wav",
    "se_water.wav",
];

const BGM_RATE: f64 = 44100.0;
const OUT_RATE: u32 = 44100;
const CHANNELS: usize = 2;
const CHUNK_FRAMES: usize = 512;

const AUDIO_DEBUG_HISTORY_LIMIT: usize = 96;
static AUDIO_DEBUG_HISTORY: Mutex<Vec<String>> = Mutex::new(Vec::new());
static AUDIO_STATUS: Mutex<Option<Result<String, String>>> = Mutex::new(None);

fn push_audio_history(history: &mut Vec<String>, line: String) {
    if history.len() >= AUDIO_DEBUG_HISTORY_LIMIT {
        history.remove(0);
    }
    history.push(line);
}

/// Records an audio diagnostic line for the startup failure report and, when
/// `TH10_AUDIO_DEBUG` is set, also prints it to `stderr`.
pub(crate) fn audio_debug(args: std::fmt::Arguments<'_>) {
    let line = args.to_string();
    push_audio_history(&mut lock(&AUDIO_DEBUG_HISTORY), line.clone());
    if std::env::var_os("TH10_AUDIO_DEBUG").is_some() {
        eprintln!("[audio] {line}");
    }
}

/// Returns the recent audio diagnostic history (oldest first, bounded).
pub(crate) fn recent_audio_debug() -> Vec<String> {
    lock(&AUDIO_DEBUG_HISTORY).clone()
}

fn set_audio_status(status: Result<String, String>) {
    *lock(&AUDIO_STATUS) = Some(status);
}

/// Result of opening the real-time audio stream, for startup diagnostics.
pub fn audio_status() -> Result<String, String> {
    lock(&AUDIO_STATUS)
        .clone()
        .unwrap_or_else(|| Err("audio backend not initialized".to_owned()))
}

#[derive(Clone)]
struct Wave {
    samples: Vec<[f32; 2]>,
    rate: f64,
}

#[derive(Default, Clone)]
struct Voice {
    wave: Option<Arc<Wave>>,
    pos: f64,
    gain: [f32; 2],
    playing: bool,
}

struct Music {
    samples: Arc<Vec<[i16; 2]>>,
    loop_start: usize,
    cursor: f64,
}

impl Music {

    fn next_resampled(&mut self, step: f64) -> (f32, f32) {
        if self.samples.is_empty() {
            return (0.0, 0.0);
        }
        let len = self.samples.len();
        let idx = self.cursor as usize;
        let frac = (self.cursor - idx as f64) as f32;
        let a = self.samples[idx % len];
        let b = self.samples[(idx + 1) % len];
        let s0 = (f32::from(a[0]) + (f32::from(b[0]) - f32::from(a[0])) * frac) / 32768.0;
        let s1 = (f32::from(a[1]) + (f32::from(b[1]) - f32::from(a[1])) * frac) / 32768.0;
        self.cursor += step;
        if self.cursor >= len as f64 {
            let ls = self.loop_start.min(len.saturating_sub(1)) as f64;
            self.cursor = ls + (self.cursor - len as f64) % (len as f64 - ls).max(1.0);
        }
        (s0, s1)
    }
}

struct BgmFade {
    progress: i32,
    total: i32,
    gain: f32,
}

struct Mixer {
    voices: Vec<Voice>,
    music: Option<Music>,
    out_rate: f64,
    bgm_volume: f32,
    sfx_volume: f32,
    stopped: bool,
    bgm_fade: Option<BgmFade>,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            voices: Vec::new(),
            music: None,
            out_rate: BGM_RATE,
            bgm_volume: 1.0,
            sfx_volume: 1.0,
            stopped: false,
            bgm_fade: None,
        }
    }
}

impl Mixer {
    /// `SoundPlayerView::ServiceBgmFades` (0x421E00) type-1 fade:
    /// decrement progress; at zero stop the BGM, otherwise set the volume in
    /// 1/100 dB from `progress * 5000 / total - 5000`.
    fn service_bgm_fades(&mut self) {
        let finished = {
            let Some(fade) = self.bgm_fade.as_mut() else {
                return;
            };
            fade.progress -= 1;
            if fade.progress <= 0 {
                true
            } else {
                if fade.total > 0 {
                    let db = fade.progress * 5000 / fade.total - 5000;
                    fade.gain = db_gain(db);
                }
                false
            }
        };
        if finished {
            self.bgm_fade = None;
            self.stopped = true;
        }
    }
}

impl Mixer {
    fn render(&mut self, out: &mut [f32], channels: usize) {
        let step = BGM_RATE / self.out_rate;
        for fr in out.chunks_mut(channels) {
            let (mut l, mut r) = match &mut self.music {
                Some(m) if !self.stopped => m.next_resampled(step),
                _ => (0.0, 0.0),
            };
            let fade = self.bgm_fade.as_ref().map_or(1.0, |fade| fade.gain);
            l *= self.bgm_volume * fade;
            r *= self.bgm_volume * fade;
            for v in self.voices.iter_mut().filter(|v| v.playing) {
                let Some(w) = &v.wave else {
                    continue;
                };
                let i = v.pos as usize;
                if i >= w.samples.len() {
                    v.playing = false;
                    continue;
                }
                let a = w.samples[i];
                let b = w.samples[(i + 1).min(w.samples.len() - 1)];
                let t = (v.pos - i as f64) as f32;
                let sl = (a[0] + (b[0] - a[0]) * t) * v.gain[0] * self.sfx_volume;
                let sr = (a[1] + (b[1] - a[1]) * t) * v.gain[1] * self.sfx_volume;
                l += sl;
                r += sr;
                v.pos += w.rate / self.out_rate;
            }
            if channels > 1 {
                fr[0] = l.clamp(-1.0, 1.0);
                fr[1] = r.clamp(-1.0, 1.0);
            } else {
                fr[0] = ((l + r) * 0.5).clamp(-1.0, 1.0);
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn se_log_enabled() -> bool {
    std::env::var_os("TH10_SE_LOG").is_some()
}

fn db_gain(db: i32) -> f32 {
    if db <= -10000 {
        0.0
    } else {
        10f32.powf(db as f32 / 2000.0)
    }
}

fn parse_wav(data: &[u8]) -> anyhow::Result<Wave> {
    use hound::WavReader;
    let r = WavReader::new(std::io::Cursor::new(data))?;
    let spec = r.spec();
    anyhow::ensure!(
        spec.sample_format == hound::SampleFormat::Int
            && (1..=2).contains(&spec.channels)
            && (spec.bits_per_sample == 8 || spec.bits_per_sample == 16),
        "unsupported wav format"
    );
    let scale = if spec.bits_per_sample == 8 { 128.0 } else { 32768.0 };
    let samples: Vec<f32> = r
        .into_samples::<i16>()
        .map(|v| v.map(|x| f32::from(x) / scale))
        .collect::<Result<_, _>>()?;
    let ch = usize::from(spec.channels);
    let frames = samples
        .chunks_exact(ch)
        .map(|f| [f[0], f[ch - 1]])
        .collect();
    Ok(Wave {
        samples: frames,
        rate: f64::from(spec.sample_rate),
    })
}

trait OutputStream {}

struct PulseStream {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl OutputStream for PulseStream {}

impl Drop for PulseStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn open_stream(mixer: Arc<Mutex<Mixer>>, lost: Arc<AtomicBool>) -> anyhow::Result<Box<dyn OutputStream>> {
    use oxisound_core::{OutputStream as _, OxiSoundError, StreamConfig};
    use oxisound_pulse::{PulseDevice, PulseDeviceRole};
    let config = StreamConfig::builder()
        .sample_rate(OUT_RATE)
        .channels(CHANNELS as u16)
        .buffer_size(CHUNK_FRAMES as u32)
        .buffer_capacity_secs(0.08)
        .build();
    let device = PulseDevice::open_default(PulseDeviceRole::Sink, crate::app::WINDOW_TITLE)
        .map_err(|e| anyhow::anyhow!("oxisound-pulse open: {e}"))?;
    let mut stream = device
        .open_output_concrete(config)
        .map_err(|e| anyhow::anyhow!("oxisound-pulse open: {e}"))?;
    lock(&mixer).out_rate = f64::from(OUT_RATE);
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let handle = std::thread::Builder::new()
        .name("th10-audio".to_owned())
        .spawn(move || {
            let mut buf = vec![0.0f32; CHUNK_FRAMES * CHANNELS];
            'audio: loop {
                if thread_stop.load(Ordering::Acquire) {
                    break;
                }
                {
                    let mut m = lock(&mixer);
                    m.render(&mut buf, CHANNELS);
                }
                loop {
                    if thread_stop.load(Ordering::Acquire) {
                        break 'audio;
                    }
                    match stream.write(&buf) {
                        Ok(()) => break,
                        Err(OxiSoundError::Overrun(_)) => {
                            std::thread::sleep(std::time::Duration::from_millis(4));
                        }
                        Err(e) => {
                            audio_debug(format_args!(
                                "audio stream write failed; thread exiting: {e}"
                            ));
                            log::warn!("audio error: {e}");
                            lost.store(true, Ordering::Relaxed);
                            break 'audio;
                        }
                    }
                }
            }
            // Orderly stream teardown: discard queued samples while the
            // connection is still alive, then drop the stream (queues
            // DELETE_PLAYBACK_STREAM) and round-trip on the idle connection so
            // the reactor writes the delete before shutdown.
            if !lost.load(Ordering::Relaxed) {
                if let Err(e) = stream.discard_buffered() {
                    log::debug!("audio shutdown discard: {e}");
                }
            }
            drop(stream);
            if !lost.load(Ordering::Relaxed) {
                let _ = device.server_info();
            }
            // oxisound-pulse 0.2.1 shuts its socket down in
            // PulseConnection::drop, which the pulseaudio reactor reports as
            // `Reactor error: Client disconnected`. Keep the idle connection
            // alive until process exit instead of emitting that spurious error
            // during graceful shutdown.
            std::mem::forget(device);
        })?;
    audio_debug(format_args!("Pulse/PipeWire output stream opened"));
    log::info!("audio: oxisound-pulse {OUT_RATE} Hz × {CHANNELS}");
    Ok(Box::new(PulseStream {
        stop,
        handle: Some(handle),
    }))
}

pub struct Audio {
    source: crate::sources::Source,
    mixer: Arc<Mutex<Mixer>>,
    stream: Option<Box<dyn OutputStream>>,
    lost: Arc<AtomicBool>,
    no_audio: bool,
    started: bool,
    tracks: Vec<Track>,
    bgm_data: Option<Arc<Vec<u8>>>,
    loaded_se: bool,
    se_cache: HashMap<String, Option<Arc<Wave>>>,
    sound_commands: SoundCommandQueue,
    preloaded_bgm: [Option<String>; 16],
    preload_bgm_mode: bool,
    bgm_pause_enabled: bool,
}

impl Audio {
    pub fn new(source: crate::sources::Source, no_audio: bool) -> Self {
        Self {
            source,
            mixer: Arc::new(Mutex::new(Mixer::default())),
            stream: None,
            lost: Arc::new(AtomicBool::new(false)),
            no_audio,
            started: false,
            tracks: Vec::new(),
            bgm_data: None,
            loaded_se: false,
            se_cache: HashMap::new(),
            sound_commands: SoundCommandQueue::new(),
            preloaded_bgm: std::array::from_fn(|_| None),
            preload_bgm_mode: false,
            bgm_pause_enabled: true,
        }
    }

    pub fn ensure_started(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        if self.no_audio {
            set_audio_status(Err("disabled by TH10_NO_AUDIO".to_owned()));
            audio_debug(format_args!("audio disabled by TH10_NO_AUDIO"));
            self.load_bgm_table();
            return;
        }
        let runtime_dir =
            std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "<unset>".to_owned());
        audio_debug(format_args!(
            "opening default Pulse/PipeWire sink (XDG_RUNTIME_DIR={runtime_dir})"
        ));
        match open_stream(self.mixer.clone(), self.lost.clone()) {
            Ok(s) => {
                self.stream = Some(s);
                set_audio_status(Ok(
                    "PipeWire/PulseAudio via oxisound-pulse (44.1 kHz stereo)".to_owned(),
                ));
                audio_debug(format_args!("audio thread started"));
            }
            Err(e) => {
                let message = format!("Pulse/PipeWire open failed: {e:#}");
                set_audio_status(Err(message.clone()));
                audio_debug(format_args!("{message}"));
                log::warn!("audio disabled: {e:#}");
            }
        }
        self.load_se();
        self.load_bgm_table();
    }

    fn load_se(&mut self) {
        if self.loaded_se {
            return;
        }
        self.loaded_se = true;
        let mut voices = Vec::with_capacity(SOUND_FILE_NAMES.len());
        for &name in &SOUND_FILE_NAMES {
            let wave = if let Some(cached) = self.se_cache.get(name) {
                cached.clone()
            } else {
                let w = self
                    .source
                    .read(name)
                    .ok_or_else(|| anyhow::anyhow!("missing {name}"))
                    .and_then(|b| parse_wav(&b))
                    .map(Arc::new);
                let w = match w {
                    Ok(w) => {
                        audio_debug(format_args!(
                            "sfx decoded {name}: frames={} rate={}",
                            w.samples.len(),
                            w.rate
                        ));
                        Some(w)
                    }
                    Err(e) => {
                        audio_debug(format_args!("sfx decode failed {name}: {e:#}"));
                        log::warn!("{name}: {e:#}");
                        None
                    }
                };
                self.se_cache.insert(name.to_owned(), w.clone());
                w
            };
            voices.push(Voice {
                wave,
                ..Voice::default()
            });
        }
        audio_debug(format_args!(
            "load_se: decoded {} of {} SFX files",
            voices.iter().filter(|v| v.wave.is_some()).count(),
            SOUND_FILE_NAMES.len()
        ));
        lock(&self.mixer).voices = voices;
    }

    fn load_bgm_table(&mut self) {
        if !self.tracks.is_empty() {
            return;
        }
        let fmt = self
            .source
            .read("thbgm.fmt")
            .or_else(|| self.source.read("bgm/thbgm.fmt"))
            .or_else(|| self.source.read_disk("bgm/thbgm.fmt"))
            .or_else(|| self.source.read_disk("thbgm.fmt"));
        if let Some(fmt) = fmt {
            self.tracks = parse_fmt(&fmt);
            audio_debug(format_args!(
                "load_bgm_table: thbgm.fmt loaded {} tracks",
                self.tracks.len()
            ));
        } else {
            audio_debug(format_args!("load_bgm_table: thbgm.fmt not found"));
        }
        if let Some(data) = self.source.read_disk("thbgm.dat") {
            audio_debug(format_args!(
                "load_bgm_table: thbgm.dat loaded {} bytes",
                data.len()
            ));
            self.bgm_data = Some(Arc::new(data));
        }
    }

    /// Plays the BGM whose `thbgm.fmt` filename matches `path` (basename
    /// comparison, case-sensitive as `GetFmtIndexByName`).
    pub fn play_bgm_name(&mut self, path: &str) {
        self.ensure_started();
        let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let Some(track) = self.tracks.iter().find(|t| t.name == base).cloned() else {
            audio_debug(format_args!("play_bgm: {base} not in thbgm.fmt"));
            return;
        };
        self.play_track(&track);
    }

    pub fn play_track(&mut self, track: &Track) {
        audio_debug(format_args!(
            "play_bgm: {} offset={} length={}",
            track.name, track.start_offset, track.total_length
        ));
        if self.no_audio {
            return;
        }
        let Some(data) = &self.bgm_data else {
            audio_debug(format_args!("play_bgm: thbgm.dat not loaded"));
            return;
        };
        let start = track.start_offset as usize;
        let len = track.total_length as usize;
        let Some(slice) = data.get(start..start + len) else {
            audio_debug(format_args!(
                "play_bgm: {} range {start}..{} outside thbgm.dat",
                track.name,
                start.saturating_add(len)
            ));
            return;
        };
        let mut samples = Vec::with_capacity(len / 4);
        for c in slice.as_chunks::<4>().0 {
            samples.push([
                i16::from_le_bytes([c[0], c[1]]),
                i16::from_le_bytes([c[2], c[3]]),
            ]);
        }
        let loop_start = (track.intro_length as usize / 4).min(samples.len());
        let sample_count = samples.len();
        let mut m = lock(&self.mixer);
        m.music = Some(Music {
            samples: Arc::new(samples),
            loop_start,
            cursor: 0.0,
        });
        m.stopped = false;
        m.bgm_fade = None;
        drop(m);
        if se_log_enabled() {
            log::info!(
                "audio: BGM {} samples={} loop_start={}",
                track.name,
                sample_count,
                loop_start
            );
        }
    }

    pub fn stop_bgm(&mut self) {
        audio_debug(format_args!("stop_bgm"));
        lock(&self.mixer).stopped = true;
    }

    pub fn pause_bgm(&mut self, paused: bool) {
        audio_debug(format_args!("pause_bgm paused={paused}"));
        lock(&self.mixer).stopped = paused;
    }

    /// `CSound::FadeOut` / `SOUND_COMMAND_FADE_BGM`: start a 60 Hz linear
    /// fade-out over `seconds` seconds; `ServiceBgmFades` advances it.
    pub fn fade_bgm(&mut self, seconds: f32) {
        audio_debug(format_args!("fade_bgm {seconds}s"));
        let frames = (seconds * 60.0) as i32;
        let mut m = lock(&self.mixer);
        if m.music.is_some() {
            m.bgm_fade = Some(BgmFade {
                progress: frames,
                total: frames,
                gain: 1.0,
            });
        }
    }

    /// `SoundPlayerView::ServiceBgmFades` (0x421E00): called once per update
    /// frame by the main supervisor (`OnUpdate`).
    pub fn service_bgm_fades(&mut self) {
        lock(&self.mixer).service_bgm_fades();
    }

    pub fn release_bgm(&mut self) {
        audio_debug(format_args!("release_bgm"));
        let mut m = lock(&self.mixer);
        m.music = None;
        m.bgm_fade = None;
    }

    /// Mirrors `configuration.options & 0x10` (preload mode), where
    /// `PreloadBgm` stops the current stream before preloading and `LoadBgm`
    /// builds the streaming sound from preloaded data.
    pub fn set_preload_bgm_mode(&mut self, enabled: bool) {
        self.preload_bgm_mode = enabled;
    }

    /// Mirrors `configuration.unknown01B == 1` for SOUND_COMMAND_PAUSE_BGM
    /// and SOUND_COMMAND_UNPAUSE_BGM.
    pub fn set_bgm_pause_enabled(&mut self, enabled: bool) {
        self.bgm_pause_enabled = enabled;
    }

    /// `SoundPlayerView::QueueCommand` (0x43E460) / `FrontEndQueueSoundCommand`.
    pub fn queue_sound_command(&mut self, path: &str, opcode: i32, argument: i32) {
        self.sound_commands.queue(path, opcode, argument);
    }

    pub fn queue_preload_bgm(&mut self, path: &str, slot: i32) {
        self.queue_sound_command(path, SOUND_COMMAND_PRELOAD_BGM, slot);
    }

    /// `FrontEndPlayMusic` command sequence (optional release, then load slot).
    pub fn queue_front_end_play_music(&mut self, supervisor_flags: u32, slot: i32) {
        crate::core::sound::queue_front_end_play_music(
            &mut self.sound_commands,
            supervisor_flags,
            slot,
        );
    }

    /// `SoundPlayerView::ProcessQueues` (0x43D7D0): drains the FIFO command
    /// queue after the per-frame update chain.
    pub fn process_sound_commands(&mut self) {
        for command in self.sound_commands.take_commands() {
            self.execute_sound_command(command);
        }
    }

    fn execute_sound_command(&mut self, command: SoundCommand) {
        match command.opcode {
            SOUND_COMMAND_SET_BGM_VOLUME => {
                // Current BGM volume is already held in the mixer by
                // `set_bgm_volume`; this command re-applies the same value.
            }
            SOUND_COMMAND_PRELOAD_BGM => {
                if self.preload_bgm_mode {
                    self.stop_bgm();
                }
                self.ensure_started();
                if let Some(slot) = usize::try_from(command.argument)
                    .ok()
                    .and_then(|index| self.preloaded_bgm.get_mut(index))
                {
                    *slot = Some(command.path);
                }
            }
            SOUND_COMMAND_LOAD_BGM => {
                let path = if command.argument >= 0 {
                    usize::try_from(command.argument)
                        .ok()
                        .and_then(|index| self.preloaded_bgm.get(index))
                        .and_then(|slot| slot.clone())
                } else if command.path.is_empty() {
                    None
                } else {
                    Some(command.path)
                };
                if let Some(path) = path
                    && !path.is_empty()
                    && path != "dummy"
                {
                    self.play_bgm_name(&path);
                }
            }
            SOUND_COMMAND_STOP_BGM => self.stop_bgm(),
            SOUND_COMMAND_RELEASE_BGM => self.release_bgm(),
            SOUND_COMMAND_FADE_BGM => self.fade_bgm(command.argument as f32),
            SOUND_COMMAND_PAUSE_BGM => {
                if self.bgm_pause_enabled {
                    let mut m = lock(&self.mixer);
                    if m.music.is_some() {
                        m.stopped = true;
                    }
                }
            }
            SOUND_COMMAND_UNPAUSE_BGM => {
                if self.bgm_pause_enabled {
                    let mut m = lock(&self.mixer);
                    if m.music.is_some() {
                        m.stopped = false;
                    }
                }
            }
            _ => {}
        }
    }

    /// SE play: `id` indexes the 37 `se_*.wav` buffers; pan/volume in 1/100 dB.
    pub fn play_se(&mut self, id: usize, pan: i32, volume: i32) {
        self.ensure_started();
        if self.no_audio {
            return;
        }
        let mut m = lock(&self.mixer);
        let Some(v) = m.voices.get_mut(id) else {
            return;
        };
        let g = db_gain(volume);
        let pan = pan.clamp(-10000, 10000);
        v.gain = [g * db_gain(-pan.max(0)), g * db_gain(pan.min(0))];
        v.pos = 0.0;
        v.playing = v.wave.is_some();
        let started = v.playing;
        drop(m);
        if started && se_log_enabled() {
            log::info!("audio: SE {id} pan={pan} volume={volume}");
        }
    }

    pub fn set_bgm_volume(&mut self, percent: i32) {
        let p = percent.clamp(0, 100) as f32 / 100.0;
        lock(&self.mixer).bgm_volume = p;
    }

    pub fn set_sfx_volume(&mut self, percent: i32) {
        let p = percent.clamp(0, 100) as f32 / 100.0;
        lock(&self.mixer).sfx_volume = p;
    }

    pub fn track_names(&self) -> Vec<String> {
        self.tracks.iter().map(|t| t.name.clone()).collect()
    }

    pub fn bgm_track_count(&self) -> usize {
        self.tracks.len()
    }

    pub fn sfx_clip_count(&self) -> usize {
        lock(&self.mixer)
            .voices
            .iter()
            .filter(|voice| voice.wave.is_some())
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_history_is_bounded() {
        let mut history = Vec::new();
        for i in 0..(AUDIO_DEBUG_HISTORY_LIMIT + 12) {
            push_audio_history(&mut history, format!("line {i}"));
        }
        assert_eq!(history.len(), AUDIO_DEBUG_HISTORY_LIMIT);
        assert_eq!(history[0], "line 12");
        assert_eq!(
            history[AUDIO_DEBUG_HISTORY_LIMIT - 1],
            format!("line {}", AUDIO_DEBUG_HISTORY_LIMIT + 11)
        );
    }

    #[test]
    fn wav_parse_and_mix() {
        let mut bytes = Vec::new();
        {
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: 44100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut w = hound::WavWriter::new(std::io::Cursor::new(&mut bytes), spec).expect("unexpected unwrap");
            for _ in 0..100 {
                w.write_sample(16384i16).expect("unexpected unwrap");
                w.write_sample(-16384i16).expect("unexpected unwrap");
            }
            w.finalize().expect("unexpected unwrap");
        }
        let wave = parse_wav(&bytes).expect("unexpected unwrap");
        assert_eq!(wave.samples.len(), 100);
        assert!((wave.samples[0][0] - 0.5).abs() < 1e-4);
        assert!((wave.samples[0][1] + 0.5).abs() < 1e-4);
    }

    #[test]
    fn db_gain_silence() {
        assert_eq!(db_gain(-10000), 0.0);
        assert!((db_gain(0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn bgm_fade_progresses_and_stops_at_zero() {
        let mut mixer = Mixer::default();
        mixer.music = Some(Music {
            samples: Arc::new(vec![[1000, -1000]; 10]),
            loop_start: 0,
            cursor: 0.0,
        });
        mixer.bgm_fade = Some(BgmFade {
            progress: 2,
            total: 2,
            gain: 1.0,
        });
        // Type-1 fade at progress 2/total 2 is 0 dB, then -25 dB at 1/2.
        mixer.service_bgm_fades();
        let fade = mixer.bgm_fade.as_ref().expect("unexpected unwrap");
        assert_eq!(fade.progress, 1);
        assert!((fade.gain - db_gain(-2500)).abs() < 1e-6);
        mixer.service_bgm_fades();
        assert!(mixer.bgm_fade.is_none());
        assert!(mixer.stopped);
    }

    fn test_audio_with_track() -> Audio {
        let mut audio = Audio::new(
            crate::sources::Source {
                dir: std::path::PathBuf::from("/nonexistent-th10-audio-test"),
                archive: None,
            },
            false,
        );
        // Skip PulseAudio stream creation; exercise only the mixer/command state.
        audio.started = true;
        audio.tracks = vec![Track {
            name: "th10_01.wav".to_owned(),
            start_offset: 0,
            preload_alloc_size: 4,
            intro_length: 0,
            total_length: 4,
            format: Default::default(),
            format_word: 0,
        }];
        audio.bgm_data = Some(Arc::new(vec![0u8; 4]));
        audio
    }

    #[test]
    fn sound_commands_preload_load_fade_pause_and_release() {
        let mut audio = test_audio_with_track();
        audio.queue_sound_command("bgm/th10_01.wav", SOUND_COMMAND_PRELOAD_BGM, 0);
        audio.queue_sound_command("dummy", SOUND_COMMAND_LOAD_BGM, 0);
        audio.process_sound_commands();
        assert_eq!(audio.preloaded_bgm[0].as_deref(), Some("bgm/th10_01.wav"));
        assert!(lock(&audio.mixer).music.is_some());
        assert!(!lock(&audio.mixer).stopped);

        // 2-second fade starts at 120 frames (60 Hz), advances through the
        // service call, and stops the BGM when it reaches zero.
        audio.queue_sound_command("", SOUND_COMMAND_FADE_BGM, 2);
        audio.process_sound_commands();
        assert_eq!(lock(&audio.mixer).bgm_fade.as_ref().expect("unexpected unwrap").progress, 120);
        audio.service_bgm_fades();
        assert_eq!(lock(&audio.mixer).bgm_fade.as_ref().expect("unexpected unwrap").progress, 119);
        lock(&audio.mixer).bgm_fade.as_mut().expect("unexpected unwrap").progress = 1;
        audio.service_bgm_fades();
        assert!(lock(&audio.mixer).bgm_fade.is_none());
        assert!(lock(&audio.mixer).stopped);
        assert!(lock(&audio.mixer).music.is_some());

        audio.queue_sound_command("dummy", SOUND_COMMAND_UNPAUSE_BGM, 0);
        audio.process_sound_commands();
        assert!(!lock(&audio.mixer).stopped);
        audio.queue_sound_command("dummy", SOUND_COMMAND_PAUSE_BGM, 0);
        audio.process_sound_commands();
        assert!(lock(&audio.mixer).stopped);

        audio.queue_sound_command("dummy", SOUND_COMMAND_RELEASE_BGM, 0);
        audio.process_sound_commands();
        assert!(lock(&audio.mixer).music.is_none());
    }

    #[test]
    fn preload_command_releases_current_track_in_preload_mode() {
        let mut audio = test_audio_with_track();
        audio.set_preload_bgm_mode(true);
        audio.queue_sound_command("bgm/th10_01.wav", SOUND_COMMAND_PRELOAD_BGM, 0);
        audio.queue_sound_command("dummy", SOUND_COMMAND_LOAD_BGM, 0);
        audio.process_sound_commands();
        assert!(lock(&audio.mixer).music.is_some());
        // A second preload in preload mode stops the current stream before
        // replacing slot 1; the playing track is stopped but still loaded.
        audio.queue_sound_command("bgm/th10_02.wav", SOUND_COMMAND_PRELOAD_BGM, 1);
        audio.process_sound_commands();
        assert!(lock(&audio.mixer).stopped);
        assert_eq!(audio.preloaded_bgm[1].as_deref(), Some("bgm/th10_02.wav"));
    }
}
