//! Pure-Rust TH10 MIDI file/player state (`Midi.cpp`, `Midi.hpp`).
//!
//! The original loads SMF track chunks and emits MIDI short/long messages to
//! a Windows MM MIDI output handle on a timer callback. This translation
//! preserves the parser, running status, channel/fade/loop state and event
//! timing arithmetic, replacing only the platform output with [`MidiSink`].
//! The game's BGM playback uses the WAV `thbgm.dat` path in [`super::audio`].

pub const MIDI_FILE_SLOTS: usize = 32;
pub const MIDI_PENDING_LONG_HEADERS: usize = 32;
pub const MIDI_CHANNELS: usize = 16;

/// Platform MIDI output sink replacing `midiOutShortMsg` / `midiOutLongMsg`.
pub trait MidiSink {
    /// Returns `true` when the long message was refused/failed (the target's
    /// `MidiLongMessageRefused` result), so the caller releases the header.
    fn send_long(&mut self, data: &[u8]) -> bool;
    fn unprepare_long(&mut self, _data: &[u8]) {}
    fn send_short(&mut self, _status: u8, _data1: u8, _data2: u8) {}
    fn reset(&mut self) {}
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MidiTrack {
    pub active: i32,
    pub next_event_tick: i32,
    pub data_size: u32,
    pub running_status: u8,
    pub data: Vec<u8>,
    pub cursor: usize,
    pub loop_cursor: usize,
    pub loop_event_tick: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MidiChannel {
    pub held_notes: [u8; 16],
    pub program: u8,
    pub bank: u8,
    pub pan: u8,
    pub reverb: u8,
    pub chorus: u8,
    pub volume: u8,
    pub scaled_volume: u8,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct MidiTimer {
    timer_id: u32,
    timer_period: u32,
    timer_opaque_0c: u32,
}

impl MidiTimer {
    /// `MidiTimerView::StopTimer`.
    fn stop_timer(&mut self) {
        // timeKillEvent/timeEndPeriod are platform calls; clearing timerId is
        // the only observable state retained by the view.
        self.timer_id = 0;
    }

    /// `MidiTimerView::Tick` (the one-byte default timer callback).
    fn tick(&mut self) {}
}

pub struct MidiOutput {
    timer: MidiTimer,
    pub active_file_index: i32,
    pub pending_long_headers: [Option<Vec<u8>>; MIDI_PENDING_LONG_HEADERS],
    pub pending_long_header_index: usize,
    pub file_data: [Option<Vec<u8>>; MIDI_FILE_SLOTS],
    pub track_count: i32,
    pub unknown_11c: i32,
    pub ticks_per_quarter_note: i32,
    pub tempo_microseconds: i32,
    pub elapsed_timer_ticks: u64,
    pub event_tick_base: u64,
    pub tracks: Option<Vec<MidiTrack>>,
    pub output_handle: bool,
    pub output: Option<Box<dyn MidiSink>>,
    pub channels: [MidiChannel; MIDI_CHANNELS],
    pub transpose: i8,
    pub fade_volume: f32,
    pub fade_step: i32,
    pub unknown_2d0: i32,
    pub suppress_volume_updates: i32,
    pub unknown_2d8: i32,
    pub reset_state_2dc: i32,
    pub fade_active: i32,
    pub fade_duration: i32,
    pub fade_position: i32,
    pub loop_tempo_microseconds: i32,
    pub loop_elapsed_timer_ticks: u64,
    pub loop_event_tick_base: u64,
}

impl Default for MidiOutput {
    fn default() -> Self {
        Self::new()
    }
}

impl MidiOutput {
    pub fn new() -> Self {
        Self {
            timer: MidiTimer::default(),
            active_file_index: -1,
            pending_long_headers: std::array::from_fn(|_| None),
            pending_long_header_index: 0,
            file_data: std::array::from_fn(|_| None),
            track_count: 0,
            unknown_11c: 0,
            ticks_per_quarter_note: 0,
            tempo_microseconds: 0,
            elapsed_timer_ticks: 0,
            event_tick_base: 0,
            tracks: None,
            output_handle: false,
            output: None,
            channels: std::array::from_fn(|_| MidiChannel::default()),
            transpose: 0,
            fade_volume: 0.0,
            fade_step: 0,
            unknown_2d0: 0,
            suppress_volume_updates: 0,
            unknown_2d8: 0,
            reset_state_2dc: 0,
            fade_active: 0,
            fade_duration: 0,
            fade_position: 0,
            loop_tempo_microseconds: 0,
            loop_elapsed_timer_ticks: 0,
            loop_event_tick_base: 0,
        }
    }

    pub fn with_sink(sink: Box<dyn MidiSink>) -> Self {
        let mut output = Self::new();
        output.output = Some(sink);
        output.output_handle = true;
        output
    }

    pub fn set_file_data(&mut self, slot: usize, data: Option<Vec<u8>>) {
        if let Some(entry) = self.file_data.get_mut(slot) {
            *entry = data;
        }
    }

    fn send_short(&mut self, status: u8, data1: u8, data2: u8) {
        if self.output_handle
            && let Some(sink) = self.output.as_mut()
        {
            sink.send_short(status, data1, data2);
        }
    }

    /// `MidiTimerView::Tick`.
    pub fn timer_tick(&mut self) {
        self.timer.tick();
    }

    /// `MidiOutputView::ReleaseTracks` (0x43AA60).
    pub fn release_tracks(&mut self) {
        self.tracks = None;
        self.track_count = 0;
    }

    /// `MidiOutputView::LoadTrackFile` (0x43AAD0): parse the SMF header and
    /// all track chunks from the selected 32-slot file buffer.
    pub fn load_track_file(&mut self, file_index: usize) -> i32 {
        self.release_tracks();
        let Some(bytes) = self.file_data.get(file_index).and_then(Option::as_ref) else {
            return -1;
        };
        if bytes.len() < 14 {
            return -1;
        }
        let mut cursor = 0usize;
        // Chunk tag at +0 and big-endian length at +4.
        let size = u32::from_be_bytes([
            bytes[4], bytes[5], bytes[6], bytes[7],
        ]) as usize;
        cursor += 8;
        if cursor + size > bytes.len() || size < 6 {
            return -1;
        }
        let header = cursor;
        let format = u16::from_be_bytes([bytes[header], bytes[header + 1]]);
        let track_count = u16::from_be_bytes([bytes[header + 2], bytes[header + 3]]);
        let division = u16::from_be_bytes([bytes[header + 4], bytes[header + 5]]);
        cursor += size;
        self.unknown_11c = i32::from(format);
        self.ticks_per_quarter_note = i32::from(division);
        self.track_count = i32::from(track_count);
        let count = usize::from(track_count);
        let mut tracks = Vec::with_capacity(count);
        for _ in 0..count {
            if cursor + 8 > bytes.len() {
                self.tracks = Some(tracks);
                return -1;
            }
            let native_length = [bytes[cursor + 4], bytes[cursor + 5], bytes[cursor + 6], bytes[cursor + 7]];
            let track_size = u32::from_be_bytes(native_length) as usize;
            cursor += 8;
            if cursor + track_size > bytes.len() {
                self.tracks = Some(tracks);
                return -1;
            }
            let data = bytes[cursor..cursor + track_size].to_vec();
            cursor += track_size;
            tracks.push(MidiTrack {
                active: 1,
                next_event_tick: 0,
                data_size: track_size as u32,
                running_status: 0,
                data,
                cursor: 0,
                loop_cursor: 0,
                loop_event_tick: 0,
            });
        }
        self.tracks = Some(tracks);
        self.active_file_index = file_index as i32;
        self.tempo_microseconds = 1_000_000;
        0
    }

    /// `MidiOutputView::UnprepareHeader` (0x?): clear and release the pending
    /// long header whose payload matches `header`.
    pub fn unprepare_header(&mut self, header: &[u8]) -> i32 {
        for slot in 0..MIDI_PENDING_LONG_HEADERS {
            if self.pending_long_headers[slot].as_deref() == Some(header) {
                if let Some(data) = self.pending_long_headers[slot].take()
                    && let Some(sink) = self.output.as_mut()
                {
                    sink.unprepare_long(&data);
                }
                return 0;
            }
        }
        -1
    }

    fn dispose_pending_long(&mut self, data: &[u8]) -> i32 {
        for slot in 0..MIDI_PENDING_LONG_HEADERS {
            if self.pending_long_headers[slot].as_deref() == Some(data) {
                self.pending_long_headers[slot] = None;
                if self.output_handle
                    && let Some(sink) = self.output.as_mut()
                {
                    sink.unprepare_long(data);
                }
                return 0;
            }
        }
        -1
    }

    /// `MidiOutputView::StopPlayback` (0x43?).
    pub fn stop_playback(&mut self) -> i32 {
        if self.tracks.is_none() {
            return -1;
        }
        for slot in 0..MIDI_PENDING_LONG_HEADERS {
            if let Some(header) = self.pending_long_headers[slot].clone() {
                let _ = self.dispose_pending_long(&header);
            }
        }
        if self.timer.timer_id != 0 {
            self.timer.stop_timer();
        }
        self.timer.timer_id = 0;
        if self.output_handle {
            if let Some(sink) = self.output.as_mut() {
                sink.reset();
            }
            self.output_handle = false;
        }
        self.active_file_index = -1;
        0
    }

    /// `MidiOutputView::ResetTracks` (0x43ACE0).
    pub fn reset_tracks(&mut self) {
        self.fade_volume = 1.0;
        self.reset_state_2dc = 0;
        self.fade_active = 0;
        self.elapsed_timer_ticks = 0;
        self.event_tick_base = 0;
        if let Some(tracks) = self.tracks.as_mut() {
            for track in tracks {
                track.cursor = 0;
                track.loop_cursor = 0;
                track.active = 1;
                track.next_event_tick =
                    midi_read_variable_length(&track.data, &mut track.cursor) as i32;
            }
        }
    }

    /// `MidiOutputView::ApplyChannelVolumes` (0x43B7A0).
    pub fn apply_channel_volumes(&mut self, adjustment: i32) {
        if self.suppress_volume_updates != 0 {
            return;
        }
        for channel in 0..MIDI_CHANNELS {
            let status = (channel as u8).wrapping_add(0xb0);
            let product = f32::from(self.channels[channel].volume) * self.fade_volume;
            let mut value = product as i32;
            value = value.wrapping_add(adjustment) as i32;
            value = value.clamp(0, 127);
            self.send_short(status, 7, value as u8);
        }
    }

    fn event_elapsed(&self) -> u64 {
        let ticks = self.ticks_per_quarter_note as i64 as u64;
        let elapsed = ticks
            .wrapping_mul(self.elapsed_timer_ticks)
            .wrapping_mul(1000);
        let tempo = self.tempo_microseconds as i64 as u64;
        elapsed.checked_div(tempo).unwrap_or(0)
    }

    fn current_event_time(&self) -> u64 {
        self.event_tick_base.wrapping_add(self.event_elapsed())
    }

    /// `MidiOutputView::Tick` (0x43AF30): 60 Hz timer tick, fade envelope,
    /// due-event processing and track loop reset.
    pub fn tick(&mut self) {
        let mut any_active = 0;
        let mut event_time = self.current_event_time();
        if self.fade_active != 0 {
            if self.fade_position < self.fade_duration {
                let level = 1.0f32
                    - self.fade_position as f32 / self.fade_duration as f32;
                self.fade_volume = level;
                let step = (level * 128.0f32) as i32;
                if step != self.fade_step {
                    self.apply_channel_volumes(0);
                }
                self.fade_step = (self.fade_volume * 128.0f32) as i32;
                self.fade_position += 1;
            } else {
                self.fade_volume = 0.0;
                return;
            }
        }
        let track_count = self.tracks.as_ref().map_or(0, Vec::len);
        for index in 0..track_count {
            let active = self
                .tracks
                .as_ref()
                .and_then(|tracks| tracks.get(index))
                .is_some_and(|track| track.active != 0);
            if active {
                any_active = 1;
                loop {
                    let still_active = self
                        .tracks
                        .as_ref()
                        .and_then(|tracks| tracks.get(index))
                        .is_some_and(|track| track.active != 0);
                    if !still_active {
                        break;
                    }
                    let next_event = self
                        .tracks
                        .as_ref()
                        .and_then(|tracks| tracks.get(index))
                        .map_or(0, |track| track.next_event_tick);
                    if (next_event as i64) as u64 <= event_time {
                        self.process_event(index);
                        event_time = self.current_event_time();
                        continue;
                    }
                    break;
                }
            }
        }
        self.elapsed_timer_ticks = self.elapsed_timer_ticks.wrapping_add(1);
        if any_active == 0 {
            self.reset_tracks();
        }
    }

    /// `MidiOutputView::ProcessEvent` (0x43B110): process one track event at
    /// its cursor, update channels/loop state and advance the delta time.
    pub fn process_event(&mut self, track_index: usize) {
        let MidiOutput {
            pending_long_headers,
            pending_long_header_index,
            channels,
            transpose,
            fade_volume,
            output,
            output_handle,
            tracks,
            event_tick_base,
            elapsed_timer_ticks,
            tempo_microseconds,
            loop_tempo_microseconds,
            loop_elapsed_timer_ticks,
            loop_event_tick_base,
            ..
        } = self;
        let Some(tracks_vec) = tracks.as_mut() else {
            return;
        };
        if track_index >= tracks_vec.len() {
            return;
        }
        let mut data1 = 0u8;
        let mut data2 = 0u8;
        let first = {
            let track = &tracks_vec[track_index];
            track.data.get(track.cursor).copied().unwrap_or(0)
        };
        let mut status = first;
        if status < 0x80 {
            status = tracks_vec[track_index].running_status;
        } else {
            tracks_vec[track_index].cursor += 1;
        }
        let channel = (status & 0x0f) as usize;
        let type_bits = status & 0xf0;
        match type_bits {
            0xf0 => {
                if status == 0xf0 {
                    let slot = *pending_long_header_index;
                    if let Some(old) = pending_long_headers[slot].take()
                        && let Some(sink) = output.as_mut()
                    {
                        sink.unprepare_long(&old);
                    }
                    let length = {
                        let track = &mut tracks_vec[track_index];
                        midi_read_variable_length(&track.data, &mut track.cursor) as usize
                    };
                    let mut buffer = Vec::with_capacity(length + 1);
                    buffer.push(0xf0);
                    for _ in 0..length {
                        let track = &mut tracks_vec[track_index];
                        buffer.push(track.data.get(track.cursor).copied().unwrap_or(0));
                        track.cursor += 1;
                    }
                    let refused = send_long_refused_through(*output_handle, output, &buffer);
                    pending_long_headers[slot] = if refused { None } else { Some(buffer) };
                    *pending_long_header_index = (slot + 1) % MIDI_PENDING_LONG_HEADERS;
                } else if status == 0xff {
                    let meta = {
                        let track = &mut tracks_vec[track_index];
                        let meta = track.data.get(track.cursor).copied().unwrap_or(0);
                        track.cursor += 1;
                        meta
                    };
                    let length = {
                        let track = &mut tracks_vec[track_index];
                        midi_read_variable_length(&track.data, &mut track.cursor) as usize
                    };
                    if meta == 0x2f {
                        tracks_vec[track_index].active = 0;
                        return;
                    }
                    if meta == 0x51 {
                        let span = event_span(
                            *tempo_microseconds,
                            *elapsed_timer_ticks,
                            *tempo_microseconds,
                        );
                        *event_tick_base = event_tick_base.wrapping_add(span);
                        *elapsed_timer_ticks = 0;
                        *tempo_microseconds = 0;
                        for _ in 0..length {
                            let track = &mut tracks_vec[track_index];
                            let byte = track.data.get(track.cursor).copied().unwrap_or(0);
                            *tempo_microseconds = ((*tempo_microseconds as u32)
                                .wrapping_mul(0x101)
                                .wrapping_add(u32::from(byte)))
                                as i32;
                            track.cursor += 1;
                        }
                    } else {
                        tracks_vec[track_index].cursor =
                            tracks_vec[track_index].cursor.saturating_add(length);
                    }
                }
            }
            0x80 | 0x90 | 0xa0 | 0xb0 | 0xe0 => {
                let track = &mut tracks_vec[track_index];
                data1 = track.data.get(track.cursor).copied().unwrap_or(0);
                track.cursor += 1;
                data2 = track.data.get(track.cursor).copied().unwrap_or(0);
                track.cursor += 1;
            }
            0xc0 | 0xd0 => {
                let track = &mut tracks_vec[track_index];
                data1 = track.data.get(track.cursor).copied().unwrap_or(0);
                track.cursor += 1;
                data2 = 0;
            }
            _ => {}
        }
        match type_bits {
            0x90 if data2 != 0 => {
                data1 = (i32::from(data1) + i32::from(*transpose)) as u8;
                let index = usize::from(data1 >> 3);
                channels[channel].held_notes[index] |= 1 << (data1 & 7);
            }
            0x90 | 0x80 => {
                data1 = (i32::from(data1) + i32::from(*transpose)) as u8;
                let index = usize::from(data1 >> 3);
                channels[channel].held_notes[index] &= !(1 << (data1 & 7));
            }
            0xc0 => {
                channels[channel].program = data1;
            }
            0xb0 => match data1 {
                0 => {
                    channels[channel].bank = data2;
                }
                7 => {
                    channels[channel].volume = data2;
                    let mut volume = (f32::from(data2) * *fade_volume) as i32;
                    volume = volume.clamp(0, 127);
                    channels[channel].scaled_volume = volume as u8;
                    data2 = volume as u8;
                }
                91 => {
                    channels[channel].reverb = data2;
                }
                93 => {
                    channels[channel].chorus = data2;
                }
                10 => {
                    channels[channel].pan = data2;
                }
                2 => {
                    for saved in tracks_vec.iter_mut() {
                        saved.loop_cursor = saved.cursor;
                        saved.loop_event_tick = saved.next_event_tick;
                    }
                    *loop_tempo_microseconds = *tempo_microseconds;
                    *loop_elapsed_timer_ticks = *elapsed_timer_ticks;
                    *loop_event_tick_base = *event_tick_base;
                }
                4 => {
                    for saved in tracks_vec.iter_mut() {
                        saved.cursor = saved.loop_cursor;
                        saved.next_event_tick = saved.loop_event_tick;
                    }
                    *tempo_microseconds = *loop_tempo_microseconds;
                    *elapsed_timer_ticks = *loop_elapsed_timer_ticks;
                    *event_tick_base = *loop_event_tick_base;
                }
                _ => {}
            },
            _ => {}
        }
        if status < 0xf0 {
            send_short_through(*output_handle, output, status, data1, data2);
        }
        let delta = {
            let track = &mut tracks_vec[track_index];
            track.running_status = status;
            midi_read_variable_length(&track.data, &mut track.cursor)
        };
        let track = &mut tracks_vec[track_index];
        track.next_event_tick = (track.next_event_tick as u32).wrapping_add(delta) as i32;
    }
}

fn send_short_through(
    output_handle: bool,
    output: &mut Option<Box<dyn MidiSink>>,
    status: u8,
    data1: u8,
    data2: u8,
) {
    if output_handle
        && let Some(sink) = output.as_mut()
    {
        sink.send_short(status, data1, data2);
    }
}

fn send_long_refused_through(
    output_handle: bool,
    output: &mut Option<Box<dyn MidiSink>>,
    data: &[u8],
) -> bool {
    if !output_handle {
        return false;
    }
    output
        .as_mut()
        .map(|sink| sink.send_long(data))
        .unwrap_or(false)
}

fn event_span(ticks: i32, elapsed: u64, tempo: i32) -> u64 {
    let ticks = ticks as i64 as u64;
    let tempo = tempo as i64 as u64;
    if tempo == 0 {
        return 0;
    }
    ticks.wrapping_mul(elapsed).wrapping_mul(1000) / tempo
}

impl Drop for MidiOutput {
    fn drop(&mut self) {
        let _ = self.stop_playback();
        self.release_tracks();
        for slot in 0..MIDI_PENDING_LONG_HEADERS {
            if let Some(data) = self.pending_long_headers[slot].clone() {
                let _ = self.dispose_pending_long(&data);
            }
        }
        self.file_data.fill(None);
        if self.output_handle {
            if let Some(sink) = self.output.as_mut() {
                sink.reset();
            }
            self.output_handle = false;
        }
    }
}

/// `MidiReadVariableLength` (0x43A730): big-endian 7-bit variable length
/// with the target's 32-bit unsigned accumulation wrapping.
pub fn midi_read_variable_length(data: &[u8], cursor: &mut usize) -> u32 {
    let mut value = 0u32;
    loop {
        let byte = data.get(*cursor).copied().unwrap_or(0);
        *cursor = cursor.wrapping_add(1);
        value = value
            .wrapping_shl(7)
            .wrapping_add(u32::from(byte & 0x7f));
        if byte & 0x80 == 0 {
            break;
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct SinkLog {
        short: Vec<(u8, u8, u8)>,
        long: Vec<Vec<u8>>,
        refuse_long: bool,
        resets: usize,
    }

    struct RecordingSink(Rc<RefCell<SinkLog>>);

    impl MidiSink for RecordingSink {
        fn send_long(&mut self, data: &[u8]) -> bool {
            let mut log = self.0.borrow_mut();
            log.long.push(data.to_vec());
            log.refuse_long
        }

        fn send_short(&mut self, status: u8, data1: u8, data2: u8) {
            self.0.borrow_mut().short.push((status, data1, data2));
        }

        fn reset(&mut self) {
            self.0.borrow_mut().resets += 1;
        }
    }

    fn write_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
        out.extend_from_slice(tag);
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(payload);
    }

    fn midi_file(track_payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut header = Vec::new();
        header.extend_from_slice(&0u16.to_be_bytes()); // format
        header.extend_from_slice(&1u16.to_be_bytes()); // one track
        header.extend_from_slice(&480u16.to_be_bytes()); // division
        write_chunk(&mut out, b"MThd", &header);
        write_chunk(&mut out, b"MTrk", track_payload);
        out
    }

    #[test]
    fn variable_length_decodes_wrapping_values() {
        let mut cursor = 0;
        assert_eq!(midi_read_variable_length(&[0x00], &mut cursor), 0);
        assert_eq!(cursor, 1);
        cursor = 0;
        assert_eq!(midi_read_variable_length(&[0x7f], &mut cursor), 127);
        cursor = 0;
        assert_eq!(
            midi_read_variable_length(&[0x81, 0x00], &mut cursor),
            128
        );
        cursor = 0;
        assert_eq!(
            midi_read_variable_length(&[0xff, 0xff, 0xff, 0x7f], &mut cursor),
            0x0fff_ffff
        );
    }

    #[test]
    fn load_parse_tick_emits_note_and_terminates_track() {
        let log = Rc::new(RefCell::new(SinkLog::default()));
        let mut midi = MidiOutput::with_sink(Box::new(RecordingSink(log.clone())));
        let track = [
            0x00, 0x90, 0x3c, 0x64, // delta 0, note on ch0 C4 vel 100
            0x00, 0xff, 0x2f, 0x00, // delta 0, end of track
        ];
        midi.set_file_data(0, Some(midi_file(&track)));
        assert_eq!(midi.load_track_file(0), 0);
        assert_eq!(midi.active_file_index, 0);
        assert_eq!(midi.unknown_11c, 0);
        assert_eq!(midi.ticks_per_quarter_note, 480);
        assert_eq!(midi.tempo_microseconds, 1_000_000);
        assert_eq!(midi.track_count, 1);
        assert_eq!(midi.tracks.as_ref().expect("unexpected unwrap")[0].data_size, track.len() as u32);
        midi.reset_tracks();
        assert_eq!(midi.tracks.as_ref().expect("unexpected unwrap")[0].cursor, 1);
        assert_eq!(midi.tracks.as_ref().expect("unexpected unwrap")[0].next_event_tick, 0);
        midi.tick();
        let log = log.borrow();
        assert_eq!(log.short, vec![(0x90, 0x3c, 0x64)]);
        let track = &midi.tracks.as_ref().expect("unexpected unwrap")[0];
        assert_eq!(track.active, 0);
        assert_eq!(midi.elapsed_timer_ticks, 1);
    }

    #[test]
    fn reset_tracks_rewinds_all_tracks_and_missing_file_fails() {
        let mut midi = MidiOutput::new();
        assert_eq!(midi.load_track_file(3), -1);
        let track = [0x00, 0xff, 0x2f, 0x00];
        midi.set_file_data(3, Some(midi_file(&track)));
        assert_eq!(midi.load_track_file(3), 0);
        midi.tracks.as_mut().expect("unexpected unwrap")[0].cursor = 3;
        midi.tracks.as_mut().expect("unexpected unwrap")[0].active = 0;
        midi.reset_tracks();
        assert_eq!(midi.tracks.as_ref().expect("unexpected unwrap")[0].cursor, 1);
        assert_eq!(midi.tracks.as_ref().expect("unexpected unwrap")[0].active, 1);
        assert_eq!(midi.fade_volume, 1.0);
        assert_eq!(midi.fade_active, 0);
        midi.release_tracks();
        assert!(midi.tracks.is_none());
        assert_eq!(midi.track_count, 0);
        assert_eq!(midi.stop_playback(), -1);
    }

    #[test]
    fn channel_messages_update_state_and_transposed_notes() {
        let log = Rc::new(RefCell::new(SinkLog::default()));
        let mut midi = MidiOutput::with_sink(Box::new(RecordingSink(log.clone())));
        midi.transpose = 2;
        let track = [
            0x00, 0xc0, 0x05, // program 5
            0x00, 0xb0, 0x00, 0x07, // bank 7
            0x00, 0xb0, 0x07, 0x40, // channel volume 64 -> scaled 32
            0x00, 0xb0, 0x0a, 0x11, // pan 17
            0x00, 0xb0, 0x5b, 0x22, // reverb 34
            0x00, 0xb0, 0x5d, 0x33, // chorus 51
            0x00, 0x90, 0x3c, 0x64, // note on C4 transposed to 62
            0x00, 0x90, 0x3c, 0x00, // note on vel0 -> note off 62
            0x00, 0xff, 0x2f, 0x00,
        ];
        midi.set_file_data(0, Some(midi_file(&track)));
        assert_eq!(midi.load_track_file(0), 0);
        midi.reset_tracks();
        midi.fade_volume = 0.5;
        midi.tick();
        let channel = &midi.channels[0];
        assert_eq!(channel.program, 5);
        assert_eq!(channel.bank, 7);
        assert_eq!(channel.volume, 64);
        assert_eq!(channel.scaled_volume, 32);
        assert_eq!(channel.pan, 0x11);
        assert_eq!(channel.reverb, 0x22);
        assert_eq!(channel.chorus, 0x33);
        let held: u128 = channel
            .held_notes
            .iter()
            .enumerate()
            .map(|(i, &b)| u128::from(b) << (i * 8))
            .sum();
        assert_eq!(held, 0);
        let short = &log.borrow().short;
        assert_eq!(short[0], (0xc0, 0x05, 0));
        assert_eq!(short[2], (0xb0, 7, 32));
        assert_eq!(short[6], (0x90, 0x3e, 0x64));
        assert_eq!(short[7], (0x90, 0x3e, 0));
    }

    #[test]
    fn loop_cc_remember_restores_cursor_and_clock() {
        let log = Rc::new(RefCell::new(SinkLog::default()));
        let mut midi = MidiOutput::with_sink(Box::new(RecordingSink(log)));
        let track = [
            0x00, 0xb0, 0x02, 0x00, // remember loop here
            0x00, 0xb0, 0x04, 0x00, // restore loop
            0x00, 0xff, 0x2f, 0x00,
        ];
        midi.set_file_data(0, Some(midi_file(&track)));
        assert_eq!(midi.load_track_file(0), 0);
        midi.reset_tracks();
        midi.tempo_microseconds = 500_000;
        midi.elapsed_timer_ticks = 7;
        midi.event_tick_base = 99;
        // Process only the remember event first.
        midi.process_event(0);
        let saved = &midi.tracks.as_ref().expect("unexpected unwrap")[0];
        assert_eq!(saved.loop_cursor, 4);
        assert_eq!(saved.cursor, 5);
        assert_eq!(midi.loop_tempo_microseconds, 500_000);
        assert_eq!(midi.loop_elapsed_timer_ticks, 7);
        assert_eq!(midi.loop_event_tick_base, 99);
        // Change live clock, then process restore.
        midi.tempo_microseconds = 250_000;
        midi.elapsed_timer_ticks = 3;
        midi.event_tick_base = 1234;
        midi.process_event(0);
        assert_eq!(midi.tempo_microseconds, 500_000);
        assert_eq!(midi.elapsed_timer_ticks, 7);
        assert_eq!(midi.event_tick_base, 99);
    }

    #[test]
    fn apply_volumes_clamps_and_respects_suppress_flag() {
        let log = Rc::new(RefCell::new(SinkLog::default()));
        let mut midi = MidiOutput::with_sink(Box::new(RecordingSink(log.clone())));
        midi.channels[0].volume = 100;
        midi.fade_volume = 0.5;
        midi.apply_channel_volumes(5);
        {
            let log = log.borrow();
            assert_eq!(log.short.len(), 16);
            assert_eq!(log.short[0], (0xb0, 7, 55));
            assert_eq!(log.short[15], (0xbf, 7, 5));
        }
        log.borrow_mut().short.clear();
        midi.suppress_volume_updates = 1;
        midi.apply_channel_volumes(0);
        assert!(log.borrow().short.is_empty());
        midi.suppress_volume_updates = 0;
        midi.fade_volume = 2.0;
        midi.apply_channel_volumes(100);
        assert_eq!(log.borrow().short[0], (0xb0, 7, 127));
        midi.fade_volume = 0.0;
        midi.apply_channel_volumes(-100);
        assert_eq!(log.borrow().short[16], (0xb0, 7, 0));
    }

    #[test]
    fn fade_tick_updates_volume_steps_and_stops_at_end() {
        let log = Rc::new(RefCell::new(SinkLog::default()));
        let mut midi = MidiOutput::with_sink(Box::new(RecordingSink(log.clone())));
        let track = [0x81, 0x00, 0xff, 0x2f, 0x00]; // delta 128 then EOT
        midi.set_file_data(0, Some(midi_file(&track)));
        assert_eq!(midi.load_track_file(0), 0);
        midi.channels[0].volume = 100;
        midi.fade_active = 1;
        midi.fade_duration = 4;
        midi.fade_position = 0;
        midi.fade_volume = 0.0;
        midi.reset_tracks();
        midi.fade_active = 1;
        midi.fade_duration = 4;
        midi.fade_position = 0;
        midi.fade_volume = 0.0;
        midi.fade_step = 0;
        midi.tick();
        assert_eq!(midi.fade_position, 1);
        assert!((midi.fade_volume - 1.0).abs() < 1e-6);
        assert_eq!(midi.fade_step, 128);
        assert!(!log.borrow().short.is_empty());
        log.borrow_mut().short.clear();
        midi.fade_position = 4;
        midi.elapsed_timer_ticks = 5;
        midi.tick();
        assert_eq!(midi.fade_volume, 0.0);
        assert_eq!(midi.elapsed_timer_ticks, 5);
        assert!(log.borrow().short.is_empty());
    }

    #[test]
    fn sysex_pending_header_refusal_and_unprepare() {
        let log = Rc::new(RefCell::new(SinkLog::default()));
        let mut midi = MidiOutput::with_sink(Box::new(RecordingSink(log.clone())));
        let track = [
            0x00, 0xf0, 0x02, 0x01, 0x02, // sysex length 2
            0x00, 0xff, 0x2f, 0x00,
        ];
        midi.set_file_data(0, Some(midi_file(&track)));
        assert_eq!(midi.load_track_file(0), 0);
        midi.reset_tracks();
        midi.process_event(0);
        assert_eq!(
            midi.pending_long_headers[0],
            Some(vec![0xf0, 0x01, 0x02])
        );
        assert_eq!(log.borrow().long, vec![vec![0xf0, 0x01, 0x02]]);
        assert_eq!(midi.unprepare_header(&[0xf0, 0x01, 0x02]), 0);
        assert!(midi.pending_long_headers[0].is_none());
        assert_eq!(midi.unprepare_header(&[0xf0, 0x01, 0x02]), -1);

        log.borrow_mut().refuse_long = true;
        midi.tracks.as_mut().expect("unexpected unwrap")[0].cursor = 0;
        midi.process_event(0);
        assert!(midi.pending_long_headers[0].is_none());
    }

    #[test]
    fn stop_playback_clears_pending_and_handle_but_keeps_destructor_safe() {
        let log = Rc::new(RefCell::new(SinkLog::default()));
        let mut midi = MidiOutput::with_sink(Box::new(RecordingSink(log.clone())));
        let track = [0x00, 0xff, 0x2f, 0x00];
        midi.set_file_data(0, Some(midi_file(&track)));
        assert_eq!(midi.load_track_file(0), 0);
        midi.pending_long_headers[3] = Some(vec![0xf0, 0x7f]);
        midi.timer.timer_id = 9;
        assert_eq!(midi.stop_playback(), 0);
        assert!(!midi.output_handle);
        assert_eq!(midi.active_file_index, -1);
        assert!(midi.pending_long_headers[3].is_none());
        assert_eq!(midi.timer.timer_id, 0);
        assert_eq!(log.borrow().resets, 1);
        assert_eq!(midi.stop_playback(), 0); // tracks still allocated
    }
}
