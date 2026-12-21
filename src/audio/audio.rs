//! Audio mixer backed by the native PulseAudio/PipeWire protocol through
//! pure-Rust `oxisound-core` + `oxisound-pulse` (no ALSA, no libpulse, no C).
//!
//! Sound effects are the 37 `se_*.wav` members of `th10.dat`; background
//! music streams from `thbgm.dat` using the `thbgm.fmt` table (`WAVEFORMATEX`
//! 44.1 kHz stereo 16-bit PCM, raw stereo frames).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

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

struct Mixer {
    voices: Vec<Voice>,
    music: Option<Music>,
    out_rate: f64,
    bgm_volume: f32,
    sfx_volume: f32,
    stopped: bool,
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
            l *= self.bgm_volume;
            r *= self.bgm_volume;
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
            while !thread_stop.load(Ordering::Acquire) {
                {
                    let mut m = lock(&mixer);
                    m.render(&mut buf, CHANNELS);
                }
                loop {
                    if thread_stop.load(Ordering::Acquire) {
                        return;
                    }
                    match stream.write(&buf) {
                        Ok(()) => break,
                        Err(OxiSoundError::Overrun(_)) => {
                            std::thread::sleep(std::time::Duration::from_millis(4));
                        }
                        Err(e) => {
                            log::warn!("audio error: {e}");
                            lost.store(true, Ordering::Relaxed);
                            return;
                        }
                    }
                }
            }
        })?;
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
        }
    }

    pub fn ensure_started(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        if self.no_audio {
            return;
        }
        match open_stream(self.mixer.clone(), self.lost.clone()) {
            Ok(s) => self.stream = Some(s),
            Err(e) => log::warn!("audio disabled: {e:#}"),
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
                    Ok(w) => Some(w),
                    Err(e) => {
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
        }
        if let Some(data) = self.source.read_disk("thbgm.dat") {
            self.bgm_data = Some(Arc::new(data));
        }
    }

    /// Plays the BGM whose `thbgm.fmt` filename matches `path` (basename
    /// comparison, case-sensitive as `GetFmtIndexByName`).
    pub fn play_bgm_name(&mut self, path: &str) {
        self.ensure_started();
        let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let Some(track) = self.tracks.iter().find(|t| t.name == base).cloned() else {
            return;
        };
        self.play_track(&track);
    }

    pub fn play_track(&mut self, track: &Track) {
        if self.no_audio {
            return;
        }
        let Some(data) = &self.bgm_data else {
            return;
        };
        let start = track.start_offset as usize;
        let len = track.total_length as usize;
        let Some(slice) = data.get(start..start + len) else {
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
        let mut m = lock(&self.mixer);
        m.music = Some(Music {
            samples: Arc::new(samples),
            loop_start,
            cursor: 0.0,
        });
        m.stopped = false;
    }

    pub fn stop_bgm(&mut self) {
        lock(&self.mixer).stopped = true;
    }

    pub fn pause_bgm(&mut self, paused: bool) {
        lock(&self.mixer).stopped = paused;
    }

    pub fn release_bgm(&mut self) {
        lock(&self.mixer).music = None;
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let mut w = hound::WavWriter::new(std::io::Cursor::new(&mut bytes), spec).unwrap();
            for _ in 0..100 {
                w.write_sample(16384i16).unwrap();
                w.write_sample(-16384i16).unwrap();
            }
            w.finalize().unwrap();
        }
        let wave = parse_wav(&bytes).unwrap();
        assert_eq!(wave.samples.len(), 100);
        assert!((wave.samples[0][0] - 0.5).abs() < 1e-4);
        assert!((wave.samples[0][1] + 0.5).abs() < 1e-4);
    }

    #[test]
    fn db_gain_silence() {
        assert_eq!(db_gain(-10000), 0.0);
        assert!((db_gain(0) - 1.0).abs() < 1e-6);
    }
}
