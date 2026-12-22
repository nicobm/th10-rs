//! Pure-Rust TH10 DirectSound streaming model (`ZWave.cpp`, `SoundFormat.hpp`).
//!
//! Translates the authored `ZWave.cpp` wave-file/read/reopen paths, sound
//! buffer constructor/fill/restore/play/volume/stop/pause/unpause/reset
//! behavior, streaming notification handling and `CSoundManager` factories.
//! Windows COM/DirectSound storage is represented by safe Rust device/buffer
//! structs; the live PulseAudio mixer remains in [`super::audio`].

use std::fs;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

pub type HResult = i32;

pub const S_OK: HResult = 0;
pub const S_FALSE: HResult = 1;
pub const E_FAIL: HResult = -2147467259;
pub const E_INVALIDARG: HResult = -2147024809;
pub const E_NOTIMPL: HResult = -2147467263;
pub const E_UNEXPECTED: HResult = -2147418113;
pub const E_OUTOFMEMORY: HResult = -2147024882;
pub const CO_E_NOTINITIALIZED: HResult = -2147221248;
pub const DSBVOLUME_MIN: i32 = -10000;
pub const DSBSTATUS_PLAYING: u32 = 1;
pub const DSBSTATUS_BUFFERLOST: u32 = 2;
pub const WAVE_FORMAT_PCM: u16 = 1;

pub const WAVEFILE_READ: u32 = 1;
pub const WAVEFILE_WRITE: u32 = 2;

pub const DSBCAPS_PRIMARYBUFFER: u32 = 0x0001;
pub const DSBCAPS_GLOBALFOCUS: u32 = 0x8000;
pub const DSBCAPS_CTRLVOLUME: u32 = 0x0200;
pub const DSBCAPS_CTRLPOSITIONNOTIFY: u32 = 0x0100;
pub const DSBCAPS_GETCURRENTPOSITION2: u32 = 0x10000;
pub const DSBCAPS_LOCSOFTWARE: u32 = 0x0008;

static FRONT_END_SOUND_BGM_VOLUME: AtomicI32 = AtomicI32::new(100);
static MSVCRT_RAND_STATE: AtomicU32 = AtomicU32::new(1);

pub fn set_front_end_sound_bgm_volume(value: i32) {
    FRONT_END_SOUND_BGM_VOLUME.store(value, Ordering::Relaxed);
}

pub fn front_end_sound_bgm_volume() -> i32 {
    FRONT_END_SOUND_BGM_VOLUME.load(Ordering::Relaxed)
}

fn failed(hr: HResult) -> bool {
    hr < 0
}

fn msvcrt_rand() -> i32 {
    let state = MSVCRT_RAND_STATE
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
            Some(value.wrapping_mul(214_013).wrapping_add(2_531_011))
        })
        .unwrap_or(1);
    let next = state.wrapping_mul(214_013).wrapping_add(2_531_011);
    ((next >> 16) & 0x7fff) as i32
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BgmFormat {
    pub start_offset: i32,
    pub preload_alloc_size: u32,
    pub intro_length: i32,
    pub total_length: i32,
    pub format: crate::formats::thbgm::WavFormat,
}

impl Default for BgmFormat {
    fn default() -> Self {
        Self {
            start_offset: 0,
            preload_alloc_size: 0,
            intro_length: 0,
            total_length: 0,
            format: crate::formats::thbgm::WavFormat::default(),
        }
    }
}

/// `CWaveFile` with the TH10 memory/file read cursors and format binding.
#[derive(Clone, Debug, Default)]
pub struct CWaveFile {
    pub ck_size: u32,
    pub riff_size: u32,
    pub size: u32,
    pub flags: u32,
    pub reading_memory: bool,
    pub data: Vec<u8>,
    pub data_cursor: usize,
    pub data_size: u32,
    pub file_open: bool,
    pub base_file_offset: usize,
    pub format: Option<BgmFormat>,
}

impl CWaveFile {
    pub fn new() -> Self {
        Self::default()
    }

    /// `CWaveFile::OpenFromMemory` (inline source path): always points the
    /// cursor at the start of the supplied memory and rejects non-read flags.
    pub fn open_from_memory(
        &mut self,
        data: Vec<u8>,
        data_size: u32,
        format: BgmFormat,
        flags: u32,
    ) -> HResult {
        self.format = Some(format);
        self.data_size = data_size;
        self.data = data;
        self.data_cursor = 0;
        self.reading_memory = true;
        if flags != 0 {
            return E_NOTIMPL;
        }
        S_OK
    }

    /// `CWaveFile::Open` (0x44DBF0): only `flags == WAVEFILE_READ` opens the
    /// file; non-read flags succeed without touching the file fields.
    pub fn open(
        &mut self,
        filename: Option<&str>,
        format: Option<BgmFormat>,
        flags: u32,
    ) -> HResult {
        self.flags = flags;
        self.reading_memory = false;
        if flags == WAVEFILE_READ {
            let Some(filename) = filename else {
                return E_INVALIDARG;
            };
            let Ok(data) = fs::read(filename) else {
                return E_FAIL;
            };
            self.data = data;
            self.file_open = true;
            self.format = format;
            let _ = self.reset_file(false);
            self.size = self.ck_size;
        }
        S_OK
    }

    pub fn close(&mut self) -> HResult {
        if self.flags == WAVEFILE_READ {
            self.file_open = false;
        }
        S_OK
    }

    /// `CWaveFile::Reopen` (0x44DCA0).
    pub fn reopen(&mut self, format: BgmFormat) -> HResult {
        if self.reading_memory || !self.file_open {
            return E_FAIL;
        }
        self.format = Some(format);
        let _ = self.reset_file(false);
        self.size = self.ck_size;
        S_OK
    }

    /// `CWaveFile::ResetFile` (0x44?): resets the memory cursor or seeks the
    /// file cursor to `base + startOffset` (plus `introLength` for loop).
    pub fn reset_file(&mut self, loop_: bool) -> HResult {
        if self.reading_memory {
            self.data_cursor = 0;
            if let Some(format) = &self.format
                && format.total_length > 0
            {
                self.data_size = format.total_length as u32;
            }
            if loop_
                && let Some(format) = &self.format
                && format.intro_length > 0
            {
                self.data_cursor = self.data_cursor.wrapping_add(format.intro_length as usize);
            }
            return S_OK;
        }
        if !self.file_open {
            return CO_E_NOTINITIALIZED;
        }
        let Some(format) = self.format.clone() else {
            return CO_E_NOTINITIALIZED;
        };
        if loop_ && format.intro_length > 0 {
            self.data_cursor = self
                .base_file_offset
                .wrapping_add(format.start_offset as usize)
                .wrapping_add(format.intro_length as usize);
            self.ck_size = (format.total_length - format.intro_length) as u32;
        } else {
            self.data_cursor = self
                .base_file_offset
                .wrapping_add(format.start_offset as usize);
            self.ck_size = format.total_length as u32;
        }
        S_OK
    }

    /// `CWaveFile::Read` (0x44DE10).
    pub fn read(
        &mut self,
        buffer: &mut [u8],
        bytes_to_read: u32,
        mut bytes_read: Option<&mut u32>,
    ) -> HResult {
        if self.reading_memory {
            if self.data.is_empty() {
                return CO_E_NOTINITIALIZED;
            }
            if let Some(read) = bytes_read.as_mut() {
                **read = 0;
            }
            let remaining = usize::try_from(self.data_size)
                .unwrap_or(usize::MAX)
                .saturating_sub(self.data_cursor);
            let mut count = (bytes_to_read as usize).min(remaining);
            count = count.min(buffer.len());
            let available = self.data.len().saturating_sub(self.data_cursor);
            count = count.min(available);
            if let Some(source) = self
                .data
                .get(self.data_cursor..self.data_cursor.saturating_add(count))
            {
                buffer[..count].copy_from_slice(source);
            }
            self.data_cursor = self.data_cursor.wrapping_add(bytes_to_read as usize);
            if let Some(read) = bytes_read.as_mut() {
                **read = count as u32;
            }
            return S_OK;
        }
        if !self.file_open {
            return CO_E_NOTINITIALIZED;
        }
        let mut bytes_in = bytes_to_read;
        if bytes_in > self.ck_size {
            bytes_in = self.ck_size;
        }
        self.ck_size -= bytes_in;
        let count = (bytes_in as usize)
            .min(buffer.len())
            .min(self.data.len().saturating_sub(self.data_cursor));
        if let Some(source) = self
            .data
            .get(self.data_cursor..self.data_cursor.saturating_add(count))
        {
            buffer[..count].copy_from_slice(source);
        }
        self.data_cursor = self.data_cursor.wrapping_add(bytes_in as usize);
        if let Some(read) = bytes_read.as_mut() {
            **read = count as u32;
        }
        S_OK
    }

    pub fn bits_per_sample(&self) -> Option<u16> {
        self.format
            .as_ref()
            .map(|format| format.format.bits_per_sample)
    }

    pub fn format_wave(&self) -> Option<crate::formats::thbgm::WavFormat> {
        self.format.as_ref().map(|format| format.format)
    }
}

/// Safe model of a DirectSound buffer's observable state and PCM storage.
#[derive(Clone, Debug)]
pub struct SoundBuffer {
    pub data: Vec<u8>,
    pub format: Option<crate::formats::thbgm::WavFormat>,
    pub flags: u32,
    pub status: u32,
    pub current_position: u32,
    pub write_position: u32,
    pub volume: i32,
    pub notifications: Vec<(u32, u64)>,
}

impl SoundBuffer {
    pub fn new(buffer_bytes: u32, format: Option<crate::formats::thbgm::WavFormat>, flags: u32) -> Self {
        Self {
            data: vec![0; buffer_bytes as usize],
            format,
            flags,
            status: 0,
            current_position: 0,
            write_position: 0,
            volume: 0,
            notifications: Vec::new(),
        }
    }

    pub fn get_status(&self) -> u32 {
        self.status
    }

    pub fn restore(&mut self) -> HResult {
        self.status &= !DSBSTATUS_BUFFERLOST;
        S_OK
    }

    pub fn play(&mut self, _reserved: u32, priority: u32, _flags: u32) -> HResult {
        let _ = priority;
        self.status |= DSBSTATUS_PLAYING;
        S_OK
    }

    pub fn stop(&mut self) -> HResult {
        self.status &= !DSBSTATUS_PLAYING;
        S_OK
    }

    pub fn set_current_position(&mut self, position: u32) -> HResult {
        self.current_position = position;
        self.write_position = position;
        S_OK
    }

    pub fn get_current_position(&self) -> (u32, u32) {
        (self.current_position, self.write_position)
    }

    pub fn set_volume(&mut self, volume: i32) -> HResult {
        self.volume = volume;
        S_OK
    }

    pub fn set_format(&mut self, format: crate::formats::thbgm::WavFormat) -> HResult {
        self.format = Some(format);
        S_OK
    }
}

#[derive(Clone, Debug, Default)]
pub struct DirectSoundDevice {
    pub primary_format: Option<crate::formats::thbgm::WavFormat>,
    pub created_buffers: u32,
    pub fail_create: bool,
}

/// `CSound` base owner (`sizeof == 0x5c` in the target view).
#[derive(Default)]
pub struct CSound {
    pub buffers: Vec<Option<SoundBuffer>>,
    pub buffer_size: u32,
    pub wave_file: Option<Box<CWaveFile>>,
    pub num_buffers: u32,
    pub fade_progress: i32,
    pub total_fade: i32,
    pub fade_type: i32,
    pub priority: u32,
    pub flags: u32,
    pub unknown_28: u32,
    pub unknown_2c: u32,
    pub is_playing: bool,
    pub manager_present: bool,
}

impl CSound {
    /// `CSound::CSound` (0x44CE80).
    pub fn new(
        mut buffers: Vec<Option<SoundBuffer>>,
        buffer_size: u32,
        buffer_count: u32,
        wave_file: Option<Box<CWaveFile>>,
    ) -> Self {
        buffers.resize_with(buffer_count as usize, || None);
        let mut sound = Self {
            buffers,
            buffer_size,
            wave_file,
            num_buffers: buffer_count,
            ..Self::default()
        };
        let _ = sound.fill_buffer_with_sound(0, false);
        for index in 0..sound.buffers.len() {
            if let Some(buffer) = sound.buffers[index].as_mut() {
                let _ = buffer.set_current_position(0);
            }
        }
        sound.is_playing = false;
        sound
    }

    fn restore_sound_buffer(
        buffer: &mut SoundBuffer,
        was_restored: Option<&mut bool>,
    ) -> HResult {
        if let Some(flag) = was_restored.as_ref() {
            let _ = flag;
        }
        let status = buffer.get_status();
        let mut restored = false;
        if status & DSBSTATUS_BUFFERLOST != 0 {
            // Target retries Restore in a loop and sleeps 10 ms on
            // DSERR_BUFFERLOST. The pure model has no lost-device backend.
            loop {
                let hr = buffer.restore();
                if hr == E_FAIL {
                    return hr;
                }
                if hr == 0 {
                    break;
                }
            }
            restored = true;
        }
        if let Some(flag) = was_restored {
            *flag = restored;
        }
        if restored { S_OK } else { S_FALSE }
    }

    /// `CSound::RestoreBuffer` (0x44D300).
    pub fn restore_buffer(
        &mut self,
        index: usize,
        was_restored: Option<&mut bool>,
    ) -> HResult {
        let Some(buffer) = self.buffers.get_mut(index).and_then(Option::as_mut) else {
            return CO_E_NOTINITIALIZED;
        };
        Self::restore_sound_buffer(buffer, was_restored)
    }

    fn fill_byte(&self) -> u8 {
        if self
            .wave_file
            .as_deref()
            .and_then(CWaveFile::bits_per_sample)
            == Some(8)
        {
            128
        } else {
            0
        }
    }

    /// `CSound::FillBufferWithSound` (0x44D110).
    pub fn fill_buffer_with_sound(&mut self, index: usize, repeat_if_larger: bool) -> HResult {
        let fill = self.fill_byte();
        let CSound {
            buffers,
            wave_file,
            ..
        } = self;
        let Some(buffer) = buffers.get_mut(index).and_then(Option::as_mut) else {
            return CO_E_NOTINITIALIZED;
        };
        let Some(wave) = wave_file.as_deref_mut() else {
            return CO_E_NOTINITIALIZED;
        };
        let hr = Self::restore_sound_buffer(buffer, None);
        if failed(hr) {
            return hr;
        }
        let locked_size = buffer.data.len();
        wave.reset_file(false);
        let mut bytes_read = 0u32;
        let hr = wave.read(
            &mut buffer.data[..locked_size],
            locked_size as u32,
            Some(&mut bytes_read),
        );
        if failed(hr) {
            return hr;
        }
        if bytes_read == 0 {
            buffer.data[..locked_size].fill(fill);
        } else if (bytes_read as usize) < locked_size {
            if repeat_if_larger {
                let mut read_so_far = bytes_read as usize;
                while read_so_far < locked_size {
                    let hr = wave.reset_file(false);
                    if failed(hr) {
                        return hr;
                    }
                    let mut chunk = 0u32;
                    let hr = wave.read(
                        &mut buffer.data[read_so_far..locked_size],
                        (locked_size - read_so_far) as u32,
                        Some(&mut chunk),
                    );
                    if failed(hr) {
                        return hr;
                    }
                    if chunk == 0 {
                        break;
                    }
                    read_so_far += chunk as usize;
                }
            } else {
                buffer.data[bytes_read as usize..locked_size].fill(fill);
            }
        }
        S_OK
    }

    /// `CSound::GetFreeBuffer` (0x44D370): first nonplaying buffer, otherwise
    /// a CRT `rand() % numBuffers` fallback.
    pub fn get_free_buffer(&self) -> Option<usize> {
        if self.buffers.is_empty() {
            return None;
        }
        for (index, slot) in self.buffers.iter().enumerate() {
            if let Some(buffer) = slot
                && buffer.get_status() & DSBSTATUS_PLAYING == 0
            {
                return Some(index);
            }
        }
        let count = self.buffers.len() as i32;
        if count <= 0 {
            None
        } else {
            Some((msvcrt_rand() % count) as usize)
        }
    }

    /// `CSound::GetBuffer` helper used by callers/tests.
    pub fn get_buffer(&self, index: u32) -> Option<&SoundBuffer> {
        if index >= self.num_buffers {
            return None;
        }
        self.buffers.get(index as usize).and_then(Option::as_ref)
    }

    /// `CSound::Play` (0x44D440).
    pub fn play(&mut self, priority: u32, flags: u32) -> HResult {
        if self.buffers.is_empty() {
            return CO_E_NOTINITIALIZED;
        }
        let Some(index) = self.get_free_buffer() else {
            return E_FAIL;
        };
        let mut restored = false;
        let hr = self.restore_buffer(index, Some(&mut restored));
        if failed(hr) {
            return hr;
        }
        if restored {
            let hr = self.fill_buffer_with_sound(index, false);
            if failed(hr) {
                return hr;
            }
            let _ = self.reset();
        }
        self.fade_type = 0;
        self.fade_progress = 0;
        self.total_fade = 0;
        let _ = self.set_volume(0);
        self.is_playing = true;
        self.priority = priority;
        self.flags = flags;
        self.unknown_2c = 0;
        let Some(buffer) = self.buffers[index].as_mut() else {
            return E_FAIL;
        };
        buffer.play(0, priority, flags)
    }

    /// `CSound::SetVolume` (0x44D4E0): shared front-end BGM attenuation
    /// curve applied to buffer zero.
    pub fn set_volume(&mut self, volume: i32) -> HResult {
        let global = front_end_sound_bgm_volume();
        let scale = (global as f32) / 100.0f32;
        let adjusted = if global != 0 {
            let scale = 1.0f32 - scale;
            let scale = scale * scale;
            let scale = 1.0f32 - scale;
            ((volume + 5000) as f32 * scale) as i32 - 5000
        } else {
            DSBVOLUME_MIN
        };
        let Some(buffer) = self.buffers.first_mut().and_then(Option::as_mut) else {
            return CO_E_NOTINITIALIZED;
        };
        buffer.set_volume(adjusted)
    }

    /// `CSound::Reset` (0x44D600).
    pub fn reset(&mut self) -> HResult {
        if self.buffers.is_empty() {
            return CO_E_NOTINITIALIZED;
        }
        let mut hr = 0;
        for index in 0..self.buffers.len() {
            if let Some(buffer) = self.buffers[index].as_mut() {
                hr |= buffer.set_current_position(0);
            }
        }
        hr
    }

    /// `CSound::Stop` (0x44D550).
    pub fn stop(&mut self) -> HResult {
        if self.buffers.is_empty() {
            return CO_E_NOTINITIALIZED;
        }
        let mut hr = 0;
        self.is_playing = false;
        for index in 0..self.buffers.len() {
            if let Some(buffer) = self.buffers[index].as_mut() {
                hr |= buffer.stop();
                hr |= buffer.set_current_position(0);
            }
        }
        self.fade_type = 0;
        hr
    }

    /// `CSound::Pause` (0x44D5B0).
    pub fn pause(&mut self) -> HResult {
        if self.buffers.is_empty() {
            return CO_E_NOTINITIALIZED;
        }
        let mut hr = 0;
        self.is_playing = false;
        if let Some(buffer) = self.buffers[0].as_mut() {
            hr |= buffer.stop();
        }
        hr
    }

    /// `CSound::Unpause` (0x44D5D0).
    pub fn unpause(&mut self) -> HResult {
        if self.buffers.is_empty() {
            return CO_E_NOTINITIALIZED;
        }
        self.is_playing = true;
        let priority = self.priority;
        let flags = self.flags;
        let Some(buffer) = self.buffers[0].as_mut() else {
            return CO_E_NOTINITIALIZED;
        };
        buffer.play(0, priority, flags)
    }
}

impl Drop for CSound {
    fn drop(&mut self) {
        self.buffers.fill(None);
        self.buffers.clear();
        self.wave_file = None;
    }
}

/// `CStreamingSound` (`sizeof == 0x78` target view).
pub struct CStreamingSound {
    pub sound: CSound,
    pub last_play_pos: u32,
    pub play_progress: u32,
    pub next_write_offset: u32,
    pub fill_next_notification_with_silence: bool,
    pub notify_size: u32,
    pub notify_event: u64,
    pub is_locked: bool,
}

impl CStreamingSound {
    /// `CStreamingSound::CStreamingSound` (0x44D6A0): base sound with one
    /// buffer, then streaming cursors/notification size initialization.
    pub fn new(
        buffer: SoundBuffer,
        buffer_size: u32,
        wave_file: CWaveFile,
        notify_size: u32,
    ) -> Self {
        let sound = CSound::new(
            vec![Some(buffer)],
            buffer_size,
            1,
            Some(Box::new(wave_file)),
        );
        Self {
            sound,
            last_play_pos: 0,
            play_progress: 0,
            next_write_offset: 0,
            fill_next_notification_with_silence: false,
            notify_size,
            notify_event: 0,
            is_locked: false,
        }
    }

    /// `CStreamingSound::InitSoundBuffers` (0x44CF20): release old buffers,
    /// recreate one buffer per `num_buffers`, and install 16 notification
    /// positions at `notifySize * (i + 1) - 1`.
    pub fn init_sound_buffers(&mut self) -> HResult {
        self.sound.is_playing = false;
        self.sound.buffers.fill(None);
        self.sound.buffers.clear();
        if !self.sound.manager_present {
            return CO_E_NOTINITIALIZED;
        }
        let format = self
            .sound
            .wave_file
            .as_deref()
            .and_then(CWaveFile::format_wave);
        let count = self.sound.num_buffers as usize;
        let mut buffers = Vec::with_capacity(count);
        for _ in 0..count {
            let mut buffer = SoundBuffer::new(self.sound.buffer_size, format, 0);
            for notify_index in 0..16u32 {
                let offset = self
                    .notify_size
                    .wrapping_mul(notify_index + 1)
                    .wrapping_sub(1);
                buffer.notifications.push((offset, self.notify_event));
            }
            buffers.push(Some(buffer));
        }
        self.sound.buffers = buffers;
        S_OK
    }

    /// `CStreamingSound::Reset` (0x44DAD0).
    pub fn reset(&mut self) -> HResult {
        let Some(_) = self.sound.buffers.first().and_then(Option::as_ref) else {
            return CO_E_NOTINITIALIZED;
        };
        if self.sound.wave_file.is_none() {
            return CO_E_NOTINITIALIZED;
        }
        self.last_play_pos = 0;
        self.play_progress = 0;
        self.next_write_offset = 0;
        self.fill_next_notification_with_silence = false;
        let mut restored = false;
        let hr = self.sound.restore_buffer(0, Some(&mut restored));
        if failed(hr) {
            return hr;
        }
        if restored {
            let hr = self.sound.fill_buffer_with_sound(0, false);
            if failed(hr) {
                return hr;
            }
        }
        if let Some(wave) = self.sound.wave_file.as_deref_mut() {
            let _ = wave.reset_file(false);
        }
        let Some(buffer) = self.sound.buffers[0].as_mut() else {
            return CO_E_NOTINITIALIZED;
        };
        buffer.set_current_position(0)
    }

    /// `CStreamingSound::HandleWaveStreamNotification` (0x44D850).
    pub fn handle_wave_stream_notification(&mut self, looped_play: bool) -> HResult {
        let Self {
            sound,
            last_play_pos,
            play_progress,
            next_write_offset,
            fill_next_notification_with_silence,
            notify_size,
            ..
        } = self;
        let Some(_) = sound.buffers.first().and_then(Option::as_ref) else {
            return CO_E_NOTINITIALIZED;
        };
        if sound.wave_file.is_none() {
            return CO_E_NOTINITIALIZED;
        }
        let (_, write_position) = sound
            .buffers
            .first()
            .and_then(Option::as_ref)
            .map(SoundBuffer::get_current_position)
            .unwrap_or((0, 0));
        let next = *next_write_offset;
        if next >= write_position.wrapping_sub(*notify_size) && next < write_position {
            return CO_E_NOTINITIALIZED;
        }
        let mut restored = false;
        let hr = sound.restore_buffer(0, Some(&mut restored));
        if failed(hr) {
            return hr;
        }
        if restored {
            let hr = sound.fill_buffer_with_sound(0, false);
            if failed(hr) {
                return hr;
            }
            return S_OK;
        }
        let CSound {
            buffers,
            wave_file,
            buffer_size,
            ..
        } = sound;
        let Some(buffer) = buffers.get_mut(0).and_then(Option::as_mut) else {
            return CO_E_NOTINITIALIZED;
        };
        let Some(wave) = wave_file.as_deref_mut() else {
            return CO_E_NOTINITIALIZED;
        };
        let locked_size = *notify_size as usize;
        let start = next as usize;
        if start.saturating_add(locked_size) > buffer.data.len() {
            return E_UNEXPECTED;
        }
        let fill = if wave.bits_per_sample() == Some(8) {
            128
        } else {
            0
        };
        let mut bytes_read = 0u32;
        if !*fill_next_notification_with_silence {
            let hr = wave.read(
                &mut buffer.data[start..start + locked_size],
                locked_size as u32,
                Some(&mut bytes_read),
            );
            if failed(hr) {
                return hr;
            }
        } else {
            buffer.data[start..start + locked_size].fill(fill);
            bytes_read = locked_size as u32;
        }
        if (bytes_read as usize) < locked_size {
            if !looped_play {
                buffer.data[start + bytes_read as usize..start + locked_size].fill(fill);
                *fill_next_notification_with_silence = true;
            } else {
                let mut read_so_far = bytes_read as usize;
                while read_so_far < locked_size {
                    let hr = wave.reset_file(true);
                    if failed(hr) {
                        return hr;
                    }
                    let mut chunk = 0u32;
                    let hr = wave.read(
                        &mut buffer.data[start + read_so_far..start + locked_size],
                        (locked_size - read_so_far) as u32,
                        Some(&mut chunk),
                    );
                    if failed(hr) {
                        return hr;
                    }
                    read_so_far += chunk as usize;
                    if chunk == 0 {
                        break;
                    }
                }
            }
        }
        let (current_play_position, _) = buffer.get_current_position();
        let play_delta = if current_play_position < *last_play_pos {
            buffer_size
                .wrapping_sub(*last_play_pos)
                .wrapping_add(current_play_position)
        } else {
            current_play_position - *last_play_pos
        };
        *play_progress = play_progress.wrapping_add(play_delta);
        *last_play_pos = current_play_position;
        if *fill_next_notification_with_silence && *play_progress >= wave.size {
            let _ = buffer.stop();
        }
        *next_write_offset = next_write_offset.wrapping_add(locked_size as u32);
        if *buffer_size != 0 {
            *next_write_offset %= *buffer_size;
        }
        S_OK
    }
}

impl Drop for CStreamingSound {
    fn drop(&mut self) {
        self.sound.buffers.clear();
        self.sound.wave_file = None;
    }
}

/// `CSoundManager` factory with DirectSound device state.
#[derive(Clone, Debug, Default)]
pub struct CSoundManager {
    pub direct_sound: Option<DirectSoundDevice>,
}

impl CSoundManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(&mut self) -> HResult {
        self.direct_sound = Some(DirectSoundDevice::default());
        S_OK
    }

    /// `CSoundManager::SetPrimaryBufferFormat` (0x44C7E0).
    pub fn set_primary_buffer_format(
        &mut self,
        channels: u32,
        samples_per_second: u32,
        bits_per_sample: u32,
    ) -> HResult {
        let Some(device) = self.direct_sound.as_mut() else {
            return CO_E_NOTINITIALIZED;
        };
        if device.fail_create {
            return E_FAIL;
        }
        device.created_buffers = device.created_buffers.wrapping_add(1);
        let format = crate::formats::thbgm::WavFormat {
            format_tag: WAVE_FORMAT_PCM,
            channels: channels as u16,
            samples_per_sec: samples_per_second,
            avg_bytes_per_sec: samples_per_second
                .wrapping_mul((bits_per_sample / 8).wrapping_mul(channels)),
            block_align: ((bits_per_sample / 8) * channels) as u16,
            bits_per_sample: bits_per_sample as u16,
            cb_size: 0,
        };
        device.primary_format = Some(format);
        S_OK
    }

    fn create_sound_buffer(
        &mut self,
        buffer_bytes: u32,
        format: Option<crate::formats::thbgm::WavFormat>,
        flags: u32,
    ) -> std::result::Result<SoundBuffer, HResult> {
        let Some(device) = self.direct_sound.as_mut() else {
            return Err(CO_E_NOTINITIALIZED);
        };
        if device.fail_create {
            return Err(E_FAIL);
        }
        device.created_buffers = device.created_buffers.wrapping_add(1);
        Ok(SoundBuffer::new(buffer_bytes, format, flags))
    }

    /// `CSoundManager::CreateStreaming` (0x44C8F0).
    #[allow(clippy::too_many_arguments)]
    pub fn create_streaming(
        &mut self,
        sound: &mut Option<Box<CStreamingSound>>,
        filename: Option<&str>,
        creation_flags: u32,
        _algorithm: u32,
        buffer_count: u32,
        notify_size: u32,
        notify_event: u64,
        format: BgmFormat,
    ) -> HResult {
        if self.direct_sound.is_none() {
            return CO_E_NOTINITIALIZED;
        }
        let mut wave_file = Box::new(CWaveFile::new());
        if wave_file.open(filename, Some(format.clone()), WAVEFILE_READ) != S_OK {
            return E_FAIL;
        }
        let buffer_size = notify_size.wrapping_mul(buffer_count);
        let flags = creation_flags
            | DSBCAPS_CTRLPOSITIONNOTIFY
            | DSBCAPS_GLOBALFOCUS
            | DSBCAPS_GETCURRENTPOSITION2
            | DSBCAPS_CTRLVOLUME
            | DSBCAPS_LOCSOFTWARE;
        let wave_format = wave_file.format_wave();
        let sound_buffer = match self.create_sound_buffer(buffer_size, wave_format, flags) {
            Ok(buffer) => buffer,
            Err(_) => return E_FAIL,
        };
        let mut sound_buffer = sound_buffer;
        for index in 0..buffer_count {
            let offset = notify_size
                .wrapping_mul(index)
                .wrapping_add(notify_size)
                .wrapping_sub(1);
            sound_buffer.notifications.push((offset, notify_event));
        }
        let mut streaming = Box::new(CStreamingSound::new(
            sound_buffer,
            buffer_size,
            *wave_file,
            notify_size,
        ));
        streaming.sound.manager_present = true;
        streaming.notify_event = notify_event;
        streaming.is_locked = false;
        *sound = Some(streaming);
        S_OK
    }

    /// `CSoundManager::CreateStreamingFromMemory` (0x?).
    #[allow(clippy::too_many_arguments)]
    pub fn create_streaming_from_memory(
        &mut self,
        sound: &mut Option<Box<CStreamingSound>>,
        data: Vec<u8>,
        data_size: u32,
        format: BgmFormat,
        creation_flags: u32,
        _algorithm: u32,
        buffer_count: u32,
        notify_size: u32,
        notify_event: u64,
    ) -> HResult {
        if self.direct_sound.is_none() {
            return CO_E_NOTINITIALIZED;
        }
        let mut wave_file = CWaveFile::new();
        let _ = wave_file.open_from_memory(data, data_size, format.clone(), 0);
        let buffer_size = notify_size.wrapping_mul(buffer_count);
        let flags = creation_flags
            | DSBCAPS_CTRLPOSITIONNOTIFY
            | DSBCAPS_GLOBALFOCUS
            | DSBCAPS_GETCURRENTPOSITION2
            | DSBCAPS_CTRLVOLUME
            | DSBCAPS_LOCSOFTWARE;
        let mut sound_buffer = match self.create_sound_buffer(
            buffer_size,
            Some(format.format),
            flags,
        ) {
            Ok(buffer) => buffer,
            Err(_) => return E_FAIL,
        };
        for index in 0..buffer_count {
            let offset = notify_size
                .wrapping_mul(index)
                .wrapping_add(notify_size)
                .wrapping_sub(1);
            sound_buffer.notifications.push((offset, notify_event));
        }
        let mut streaming = CStreamingSound::new(
            sound_buffer,
            buffer_size,
            wave_file,
            notify_size,
        );
        streaming.sound.manager_present = true;
        streaming.notify_event = notify_event;
        streaming.is_locked = false;
        *sound = Some(Box::new(streaming));
        S_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::thbgm::WavFormat;

    fn test_format(total: i32, intro: i32, bits: u16) -> BgmFormat {
        BgmFormat {
            start_offset: 0,
            preload_alloc_size: 0,
            intro_length: intro,
            total_length: total,
            format: WavFormat {
                format_tag: WAVE_FORMAT_PCM,
                channels: 1,
                samples_per_sec: 44_100,
                avg_bytes_per_sec: 88_200,
                block_align: 2,
                bits_per_sample: bits,
                cb_size: 0,
            },
        }
    }

    #[test]
    fn wave_file_memory_read_reset_reopen_and_file_mode() {
        let mut wave = CWaveFile::new();
        let data: Vec<u8> = (1u8..=16).collect();
        assert_eq!(
            wave.open_from_memory(data.clone(), 16, test_format(8, 4, 16), 0),
            S_OK
        );
        let mut out = [0u8; 8];
        let mut read = 0u32;
        assert_eq!(wave.read(&mut out, 8, Some(&mut read)), S_OK);
        assert_eq!(read, 8);
        assert_eq!(&out, &data[..8]);
        assert_eq!(wave.reopen(test_format(8, 4, 16)), E_FAIL);
        assert_eq!(wave.reset_file(true), S_OK);
        assert_eq!(wave.data_cursor, 4);
        assert_eq!(wave.data_size, 8);
        assert_eq!(wave.read(&mut out, 8, Some(&mut read)), S_OK);
        assert_eq!(read, 4);
        assert_eq!(&out[..4], &data[4..8]);
        let mut rejected = CWaveFile::new();
        assert_eq!(
            rejected.open_from_memory(data.clone(), 16, test_format(8, 0, 16), 1),
            E_NOTIMPL
        );

        let mut empty = CWaveFile::new();
        assert_eq!(empty.open(None, None, 0), S_OK);
        assert_eq!(empty.open(None, None, WAVEFILE_READ), E_INVALIDARG);
        assert_eq!(
            empty.open(Some("/nonexistent-th10-wave"), None, WAVEFILE_READ),
            E_FAIL
        );
        let path = std::env::temp_dir().join(format!("th10-zwave-{}", std::process::id()));
        assert!(fs::write(&path, &data).is_ok());
        let Some(path_str) = path.to_str() else {
            return;
        };
        assert_eq!(
            empty.open(Some(path_str), Some(test_format(16, 4, 16)), WAVEFILE_READ),
            S_OK
        );
        assert_eq!(empty.size, 16);
        assert_eq!(empty.reopen(test_format(12, 4, 16)), S_OK);
        assert_eq!(empty.size, 12);
        assert_eq!(empty.reset_file(true), S_OK);
        assert_eq!(empty.ck_size, 8);
        assert_eq!(empty.read(&mut out, 4, Some(&mut read)), S_OK);
        assert_eq!(read, 4);
        assert_eq!(&out[..4], &data[4..8]);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn sound_constructor_fills_buffers_and_finds_free_slots() {
        let mut wave = CWaveFile::new();
        let data = vec![9u8; 6];
        assert_eq!(
            wave.open_from_memory(data, 6, test_format(6, 0, 16), 0),
            S_OK
        );
        let mut sound = CSound::new(
            vec![Some(SoundBuffer::new(8, None, 0)), Some(SoundBuffer::new(4, None, 0))],
            8,
            2,
            Some(Box::new(wave)),
        );
        let first = sound.get_buffer(0).expect("buffer 0");
        assert_eq!(&first.data, &[9, 9, 9, 9, 9, 9, 0, 0]);
        assert_eq!(sound.get_buffer(1).expect("buffer 1").current_position, 0);
        assert_eq!(sound.get_free_buffer(), Some(0));
        if let Some(slot) = sound.buffers[0].as_mut() {
            slot.status |= DSBSTATUS_PLAYING;
        }
        assert_eq!(sound.get_free_buffer(), Some(1));
        if let Some(slot) = sound.buffers[1].as_mut() {
            slot.status |= DSBSTATUS_PLAYING;
        }
        assert!(sound.get_free_buffer().is_some_and(|index| index < 2));
        assert!(sound.get_buffer(2).is_none());
        assert_eq!(sound.play(1, 0), S_OK);
        assert!(sound.is_playing);
        assert_eq!(sound.priority, 1);
        assert_eq!(sound.fade_type, 0);
    }

    #[test]
    fn restore_play_volume_stop_pause_unpause_and_reset_cover_state() {
        let mut wave = CWaveFile::new();
        assert_eq!(
            wave.open_from_memory(vec![3u8; 4], 4, test_format(4, 0, 16), 0),
            S_OK
        );
        let mut sound = CSound::new(
            vec![Some(SoundBuffer::new(4, None, 0))],
            4,
            1,
            Some(Box::new(wave)),
        );
        if let Some(buffer) = sound.buffers[0].as_mut() {
            buffer.status |= DSBSTATUS_BUFFERLOST;
        }
        let mut restored = false;
        assert_eq!(sound.restore_buffer(0, Some(&mut restored)), S_OK);
        assert!(restored);
        assert_eq!(sound.buffers[0].as_ref().expect("buffer").status & DSBSTATUS_BUFFERLOST, 0);
        let mut restored = true;
        assert_eq!(sound.restore_buffer(0, Some(&mut restored)), S_FALSE);
        assert!(!restored);

        set_front_end_sound_bgm_volume(100);
        assert_eq!(sound.set_volume(0), S_OK);
        assert_eq!(sound.buffers[0].as_ref().expect("buffer").volume, 0);
        set_front_end_sound_bgm_volume(50);
        assert_eq!(sound.set_volume(0), S_OK);
        assert_eq!(sound.buffers[0].as_ref().expect("buffer").volume, -1250);
        set_front_end_sound_bgm_volume(0);
        assert_eq!(sound.set_volume(0), S_OK);
        assert_eq!(sound.buffers[0].as_ref().expect("buffer").volume, DSBVOLUME_MIN);
        set_front_end_sound_bgm_volume(100);

        assert_eq!(sound.play(7, 0x100), S_OK);
        assert!(sound.is_playing);
        assert_eq!(sound.priority, 7);
        assert_eq!(sound.buffers[0].as_ref().expect("buffer").status & DSBSTATUS_PLAYING, DSBSTATUS_PLAYING);
        assert_eq!(sound.pause(), S_OK);
        assert!(!sound.is_playing);
        assert_eq!(sound.buffers[0].as_ref().expect("buffer").status & DSBSTATUS_PLAYING, 0);
        assert_eq!(sound.unpause(), S_OK);
        assert!(sound.is_playing);
        if let Some(buffer) = sound.buffers[0].as_mut() {
            let _ = buffer.set_current_position(3);
        }
        assert_eq!(sound.stop(), S_OK);
        assert!(!sound.is_playing);
        assert_eq!(sound.buffers[0].as_ref().expect("buffer").current_position, 0);
        if let Some(buffer) = sound.buffers[0].as_mut() {
            let _ = buffer.set_current_position(2);
        }
        assert_eq!(sound.reset(), S_OK);
        assert_eq!(sound.buffers[0].as_ref().expect("buffer").current_position, 0);

        let mut empty = CSound::default();
        assert_eq!(empty.play(0, 0), CO_E_NOTINITIALIZED);
        assert_eq!(empty.stop(), CO_E_NOTINITIALIZED);
        assert_eq!(empty.pause(), CO_E_NOTINITIALIZED);
        assert_eq!(empty.unpause(), CO_E_NOTINITIALIZED);
        assert_eq!(empty.reset(), CO_E_NOTINITIALIZED);
        assert_eq!(empty.set_volume(0), CO_E_NOTINITIALIZED);
    }

    #[test]
    fn sound_manager_primary_format_and_uninitialized_factory_failures() {
        let mut manager = CSoundManager::new();
        assert_eq!(
            manager.set_primary_buffer_format(2, 44_100, 16),
            CO_E_NOTINITIALIZED
        );
        let mut sound = None;
        assert_eq!(
            manager.create_streaming_from_memory(
                &mut sound,
                vec![0; 32],
                32,
                test_format(32, 0, 16),
                0,
                0,
                2,
                16,
                99,
            ),
            CO_E_NOTINITIALIZED
        );
        assert_eq!(manager.initialize(), S_OK);
        assert_eq!(
            manager.set_primary_buffer_format(2, 44_100, 16),
            S_OK
        );
        let device = manager.direct_sound.as_ref().expect("device");
        let format = device.primary_format.as_ref().expect("format");
        assert_eq!(format.format_tag, WAVE_FORMAT_PCM);
        assert_eq!(format.channels, 2);
        assert_eq!(format.block_align, 4);
        assert_eq!(format.avg_bytes_per_sec, 176_400);
        assert_eq!(format.bits_per_sample, 16);
    }

    #[test]
    fn streaming_factory_sets_notifications_and_handles_playback() {
        let mut manager = CSoundManager::new();
        assert_eq!(manager.initialize(), S_OK);
        let data = vec![7u8; 256];
        let mut sound: Option<Box<CStreamingSound>> = None;
        let hr = manager.create_streaming_from_memory(
            &mut sound,
            data,
            256,
            test_format(256, 0, 16),
            0,
            0,
            16,
            16,
            0x1234,
        );
        assert_eq!(hr, S_OK);
        let some = sound.expect("streaming sound");
        assert!(some.sound.manager_present);
        assert_eq!(some.sound.buffers.len(), 1);
        let buffer = some.sound.buffers[0].as_ref().expect("buffer");
        assert_eq!(buffer.notifications.len(), 16);
        assert_eq!(buffer.notifications[0], (15, 0x1234));
        assert_eq!(buffer.notifications[15], (255, 0x1234));

        let mut wave = CWaveFile::new();
        assert_eq!(
            wave.open_from_memory(vec![5u8; 32], 32, test_format(32, 0, 16), 0),
            S_OK
        );
        let mut streaming = CStreamingSound::new(
            SoundBuffer::new(32, None, 0),
            32,
            wave,
            16,
        );
        streaming.sound.manager_present = false;
        assert_eq!(streaming.init_sound_buffers(), CO_E_NOTINITIALIZED);
        streaming.sound.manager_present = true;
        streaming.notify_event = 0xabcd;
        assert_eq!(streaming.init_sound_buffers(), S_OK);
        let notifications = &streaming.sound.buffers[0]
            .as_ref()
            .expect("buffer")
            .notifications;
        assert_eq!(notifications.len(), 16);
        assert_eq!(notifications[0], (15, 0xabcd));
        assert_eq!(notifications[15], (255, 0xabcd));

        let mut wave = CWaveFile::new();
        assert_eq!(
            wave.open_from_memory(vec![1u8; 10], 10, test_format(10, 0, 16), 0),
            S_OK
        );
        let mut streaming = CStreamingSound::new(
            SoundBuffer::new(16, None, 0),
            16,
            wave,
            16,
        );
        // The constructor's initial fill leaves the wave cursor at the end;
        // Reset rewinds the wave and the buffer position before playback.
        assert_eq!(streaming.reset(), S_OK);
        if let Some(buffer) = streaming.sound.buffers[0].as_mut() {
            buffer.write_position = 8;
        }
        assert_eq!(streaming.handle_wave_stream_notification(false), S_OK);
        let buffer = streaming.sound.buffers[0].as_ref().expect("buffer");
        assert_eq!(&buffer.data[..10], &[1u8; 10]);
        assert_eq!(&buffer.data[10..], &[0u8; 6]);
        assert!(streaming.fill_next_notification_with_silence);
        assert_eq!(streaming.next_write_offset, 0);
        // Non-looping short reads become silence on the next notification.
        if let Some(buffer) = streaming.sound.buffers[0].as_mut() {
            buffer.write_position = 1;
        }
        assert_eq!(streaming.handle_wave_stream_notification(false), S_OK);
        assert!(streaming.sound.buffers[0]
            .as_ref()
            .expect("buffer")
            .data
            .iter()
            .all(|&byte| byte == 0));
    }

    #[test]
    fn streaming_file_factory_and_reset_paths() {
        let path = std::env::temp_dir().join(format!("th10-zwave-file-{}", std::process::id()));
        let data = vec![4u8; 64];
        assert!(fs::write(&path, data).is_ok());
        let Some(path_str) = path.to_str() else {
            return;
        };
        let mut manager = CSoundManager::new();
        assert_eq!(manager.initialize(), S_OK);
        let mut sound = None;
        assert_eq!(
            manager.create_streaming(
                &mut sound,
                Some(path_str),
                0,
                0,
                2,
                16,
                55,
                test_format(64, 0, 16),
            ),
            S_OK
        );
        let some = sound.expect("streaming");
        let buffer = some.sound.buffers[0].as_ref().expect("buffer");
        assert_eq!(buffer.data.len(), 32);
        assert_eq!(buffer.notifications, vec![(15, 55), (31, 55)]);

        let mut wave = CWaveFile::new();
        assert_eq!(
            wave.open(Some(path_str), Some(test_format(32, 0, 16)), WAVEFILE_READ),
            S_OK
        );
        let mut streaming = CStreamingSound::new(
            SoundBuffer::new(32, None, 0),
            32,
            wave,
            16,
        );
        streaming.sound.buffers[0]
            .as_mut()
            .expect("buffer")
            .status |= DSBSTATUS_PLAYING;
        streaming.last_play_pos = 9;
        streaming.play_progress = 7;
        streaming.next_write_offset = 8;
        streaming.fill_next_notification_with_silence = true;
        assert_eq!(streaming.reset(), S_OK);
        let buffer = streaming.sound.buffers[0].as_ref().expect("buffer");
        assert_eq!(streaming.last_play_pos, 0);
        assert_eq!(streaming.play_progress, 0);
        assert_eq!(streaming.next_write_offset, 0);
        assert!(!streaming.fill_next_notification_with_silence);
        assert_eq!(buffer.current_position, 0);
        let _ = fs::remove_file(path);
    }
}
