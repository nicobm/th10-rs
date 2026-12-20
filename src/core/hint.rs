//! TH10 hint overlay subsystem (`Hint.cpp`, `HintLoad.cpp`,
//! `HintOwnerView`, `LoadHintFile`, `ExportAutomaticHints`).
//!
//! Hint scripts are line-oriented CP932 text files with stage blocks and
//! `Tips` entries. Entries keep a base section and countdown; when consumed
//! they spawn text VMs on the effect resource with scale-in interpolation,
//! proximity alpha fading toward the player, and automatic recording/caution
//! entries for the auto-export file.


use crate::core::anm::{AnmManager, Float2Interpolation, LoadedId};
use crate::core::types::{Color, Float2, Float3};
use crate::out::drawlist::Recorder;

pub const HINT_STAGE_COUNT: usize = 8;
pub const HINT_SLOT_COUNT: usize = 10;
pub const HINT_ALIGNMENT_FLAG_LEFT: u32 = 0x0004_0000;
pub const HINT_ALIGNMENT_FLAG_RIGHT: u32 = 0x0008_0000;

pub const HINT_ALIGNMENT_NAMES: [(&str, i32); 3] = [("center", 0), ("left", 1), ("right", 2)];

pub const HINT_BASE_NAMES: [(&str, i32); 61] = [
    ("start", 0),
    ("converse_1", 1),
    ("converse_2", 2),
    ("converse_3", 3),
    ("converse_4", 4),
    ("converse_5", 5),
    ("mboss_1", 6),
    ("mboss_2", 7),
    ("mboss_3", 8),
    ("mboss_4", 9),
    ("mboss_5", 10),
    ("mboss_6", 11),
    ("mboss_7", 12),
    ("mboss_8", 13),
    ("mboss_9", 14),
    ("mboss_card_1", 15),
    ("mboss_card_2", 16),
    ("mboss_card_3", 17),
    ("mboss_card_4", 18),
    ("mboss_card_5", 19),
    ("mboss_card_6", 20),
    ("mboss_card_7", 21),
    ("mboss_card_8", 22),
    ("mboss_card_9", 23),
    ("boss_1", 24),
    ("boss_2", 25),
    ("boss_3", 26),
    ("boss_4", 27),
    ("boss_5", 28),
    ("boss_6", 29),
    ("boss_7", 30),
    ("boss_8", 31),
    ("boss_9", 32),
    ("boss_10", 33),
    ("boss_11", 34),
    ("boss_12", 35),
    ("boss_13", 36),
    ("boss_14", 37),
    ("boss_15", 38),
    ("boss_16", 39),
    ("boss_17", 40),
    ("boss_18", 41),
    ("boss_19", 42),
    ("boss_card_1", 43),
    ("boss_card_2", 44),
    ("boss_card_3", 45),
    ("boss_card_4", 46),
    ("boss_card_5", 47),
    ("boss_card_6", 48),
    ("boss_card_7", 49),
    ("boss_card_8", 50),
    ("boss_card_9", 51),
    ("boss_card_10", 52),
    ("boss_card_12", 53),
    ("boss_card_13", 54),
    ("boss_card_14", 55),
    ("boss_card_15", 56),
    ("boss_card_16", 57),
    ("boss_card_17", 58),
    ("boss_card_18", 59),
    ("boss_card_19", 60),
];

#[derive(Clone, Debug, PartialEq)]
pub struct HintEntry {
    pub position: Float3,
    pub text: String,
    pub text_bytes_len: usize,
    pub count: i32,
    pub alignment: i32,
    pub base: i32,
    pub time: i32,
    pub remaining: i32,
    pub scale: f32,
    pub text_width: f32,
    /// Packed `0xAARRGGBB` matching the original BGRA union bytes.
    pub color: u32,
}

impl Default for HintEntry {
    fn default() -> Self {
        Self {
            position: Float3::ZERO,
            text: String::new(),
            text_bytes_len: 0,
            count: 0,
            alignment: 0,
            base: 0,
            time: 300,
            remaining: -1,
            scale: 1.0,
            text_width: 0.0,
            color: 0xffff_ffff,
        }
    }
}

impl HintEntry {
    pub fn red(&self) -> u8 {
        ((self.color >> 16) & 0xff) as u8
    }

    pub fn green(&self) -> u8 {
        ((self.color >> 8) & 0xff) as u8
    }

    pub fn blue(&self) -> u8 {
        (self.color & 0xff) as u8
    }

    pub fn alpha(&self) -> u8 {
        ((self.color >> 24) & 0xff) as u8
    }

    pub fn add_automatic(text: &str, position: Float3, stage_section: i32, count: i32) -> Self {
        let mut entry = Self {
            position,
            count,
            base: stage_section,
            alignment: 0,
            remaining: 30,
            ..Self::default()
        };
        let encoded = crate::formats::sjis::encode(text);
        let truncated = &encoded[..encoded.len().min(64)];
        entry.text = crate::formats::sjis::decode(truncated);
        entry.text_bytes_len = truncated.len();
        entry
    }

    pub fn add_caution(text: &str, position: Float3, stage_section: i32, count: i32) -> Self {
        let mut entry = Self::add_automatic(text, position, stage_section, count - 60);
        if entry.count <= 0 {
            entry.count = 1;
        }
        entry.time = 90;
        entry.color = 0xffff_8080;
        entry.remaining = 30;
        entry
    }
}

fn is_ws(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

fn trim_bytes(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|b| !is_ws(*b)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_ws(*b))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

/// `HintReadLine` from `HintLoad.cpp`: prefers LF before CR in the remaining
/// stream, strips `#` comments and whitespace from terminated lines, and
/// copies a final unterminated tail without comment/whitespace cleanup.
fn read_hint_line(
    raw: &[u8],
    cursor: &mut usize,
    remaining: &mut usize,
    out: &mut Vec<u8>,
) {
    out.clear();
    while out.is_empty() && *remaining > 0 && *cursor < raw.len() {
        let available = (*remaining).min(raw.len() - *cursor);
        let slice = &raw[*cursor..*cursor + available];
        let lf = slice.iter().position(|b| *b == b'\n');
        let terminator = lf.or_else(|| slice.iter().position(|b| *b == b'\r'));
        let Some(rel) = terminator else {
            let copy = available.min(4095);
            out.extend_from_slice(&slice[..copy]);
            *remaining = 0;
            // Native `remaining -= 0` and no trim/comment strip on this path.
            return;
        };
        let copy = rel.min(4095);
        out.extend_from_slice(&slice[..copy]);
        *remaining -= rel;
        *cursor += rel;
        while *cursor < raw.len() && matches!(raw[*cursor], b'\n' | b'\r') {
            *cursor += 1;
            *remaining = remaining.saturating_sub(1);
        }
        if let Some(comment) = out.iter().position(|b| *b == b'#') {
            out.truncate(comment);
        }
        let trimmed = trim_bytes(out).to_vec();
        *out = trimmed;
    }
}

/// `HintSplitLine`: copies the line into the key, then splits at the first
/// colon, trimming key and value. A colonless line leaves `value` untouched.
fn split_hint_line(line: &[u8], key: &mut Vec<u8>, value: &mut Vec<u8>) {
    if let Some(colon) = line.iter().position(|b| *b == b':') {
        *key = trim_bytes(&line[..colon]).to_vec();
        *value = trim_bytes(&line[colon + 1..]).to_vec();
    } else {
        *key = trim_bytes(line).to_vec();
    }
}

fn lookup_name(name: &[u8], table: &[(&str, i32)]) -> i32 {
    let name = trim_bytes(name);
    for (candidate, value) in table {
        if candidate.as_bytes() == name {
            return *value;
        }
    }
    0
}

fn lookup_value<'a>(value: i32, table: &[(&'a str, i32)]) -> Option<&'a str> {
    table
        .iter()
        .find(|(_, v)| *v == value)
        .map(|(name, _)| *name)
}

fn parse_atol(bytes: &[u8]) -> i64 {
    let text = std::str::from_utf8(trim_bytes(bytes)).unwrap_or("");
    let mut chars = text.char_indices().peekable();
    let mut start = 0usize;
    if let Some((_, c)) = chars.peek().copied() {
        if c == '-' || c == '+' {
            start = c.len_utf8();
        }
    }
    let rest = &text[start..];
    let end = rest
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit())
        .map(|(i, c)| i + c.len_utf8())
        .last()
        .unwrap_or(0);
    if end == 0 {
        return 0;
    }
    text[..start + end].parse().unwrap_or(0)
}

fn parse_atof(bytes: &[u8]) -> f32 {
    let text = std::str::from_utf8(trim_bytes(bytes)).unwrap_or("");
    let bytes = text.as_bytes();
    let mut end = 0usize;
    if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
        end += 1;
    }
    let mut digits = false;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
        digits = true;
    }
    if end < bytes.len() && bytes[end] == b'.' {
        end += 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
            digits = true;
        }
    }
    if digits && end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
        let exp_start = end;
        end += 1;
        if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
            end += 1;
        }
        let digits_start = end;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if digits_start == end {
            end = exp_start;
        }
    }
    if end == 0 {
        return 0.0;
    }
    text[..end].parse().unwrap_or(0.0)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HintDate {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
}

#[derive(Clone, Debug)]
struct HintDisplaySlot {
    active: bool,
    vm_id: u32,
    text: String,
    rgb: u32,
    alpha: i32,
    target_alpha: i32,
    width: f32,
    scale: f32,
    glyph_height: f32,
}

impl Default for HintDisplaySlot {
    fn default() -> Self {
        Self {
            active: false,
            vm_id: 0,
            text: String::new(),
            rgb: 0x00ff_ffff,
            alpha: 0,
            target_alpha: 255,
            width: 0.0,
            scale: 1.0,
            glyph_height: 15.0,
        }
    }
}

pub struct HintOwner {
    pub flags: u32,
    pub counter10: i32,
    pub counter14: i32,
    pub loaded_lists: [Vec<HintEntry>; HINT_STAGE_COUNT],
    pub export_lists: [Vec<HintEntry>; HINT_STAGE_COUNT],
    pub current_base: i32,
    pub vm_ids: [u32; HINT_SLOT_COUNT],
    pub cached_positions: [[f32; 3]; HINT_SLOT_COUNT],
    pub cached_widths: [f32; HINT_SLOT_COUNT],
    pub next_vm_slot: usize,
    slots: [HintDisplaySlot; HINT_SLOT_COUNT],
}

impl Default for HintOwner {
    fn default() -> Self {
        Self::new()
    }
}

impl HintOwner {
    pub fn new() -> Self {
        Self {
            flags: 2,
            counter10: 0,
            counter14: 0,
            loaded_lists: std::array::from_fn(|_| Vec::new()),
            export_lists: std::array::from_fn(|_| Vec::new()),
            current_base: 0,
            vm_ids: [0; HINT_SLOT_COUNT],
            cached_positions: [[0.0; 3]; HINT_SLOT_COUNT],
            cached_widths: [0.0; HINT_SLOT_COUNT],
            next_vm_slot: 0,
            slots: std::array::from_fn(|_| HintDisplaySlot::default()),
        }
    }

    pub fn clear(&mut self) {
        for stage in 0..HINT_STAGE_COUNT {
            self.loaded_lists[stage].clear();
            self.export_lists[stage].clear();
        }
    }

    pub fn cleanup(&mut self, anm: &mut AnmManager, hint_mode: i8) -> Vec<u8> {
        for id in self.vm_ids {
            if id != 0 {
                anm.mark_for_deletion(id);
            }
        }
        self.vm_ids = [0; HINT_SLOT_COUNT];
        for slot in &mut self.slots {
            slot.active = false;
        }
        if hint_mode == 2 {
            self.export_automatic_hints(HintDate {
                year: 0,
                month: 0,
                day: 0,
                hour: 0,
                minute: 0,
            })
        } else {
            Vec::new()
        }
    }

    /// `LoadHintFile(owner, path, mode)`: mode 0 keeps a copy for auto export,
    /// any other mode only populates the transient loaded lists.
    pub fn load_hint_bytes(&mut self, raw: &[u8], mode: i32) -> i32 {
        let mut cursor = 0usize;
        let mut remaining = raw.len();
        let mut line = Vec::new();
        let mut key = Vec::new();
        let mut value = Vec::new();
        let mut stage = -1i32;
        let mut entries = 0i32;

        while remaining > 0 {
            read_hint_line(raw, &mut cursor, &mut remaining, &mut line);
            split_hint_line(&line, &mut key, &mut value);
            split_hint_line(&line, &mut key, &mut value);
            match key.as_slice() {
                b"Version" => {
                    if value != b"0.0" {
                        self.clear();
                        break;
                    }
                }
                b"Stage" => {
                    stage = parse_atol(&value) as i32;
                    entries = 0;
                    if !(1..HINT_STAGE_COUNT as i32).contains(&stage) {
                        stage = -1;
                    }
                }
                b"StageEnd" => stage = -1,
                b"Tips" if stage > 0 => {
                    if entries >= 255 {
                        stage = -1;
                        continue;
                    }
                    let mut entry = HintEntry::default();
                    entries += 1;
                    let stage_index = stage as usize;
                    if remaining > 0 {
                        loop {
                            read_hint_line(raw, &mut cursor, &mut remaining, &mut line);
                            split_hint_line(&line, &mut key, &mut value);
                            match key.as_slice() {
                                b"Pos" => {
                                    if let Some(comma) = value.iter().position(|b| *b == b',') {
                                        let x = trim_bytes(&value[..comma]);
                                        let y = trim_bytes(&value[comma + 1..]);
                                        entry.position.x = parse_atol(x) as f32;
                                        entry.position.y = parse_atol(y) as f32;
                                    }
                                }
                                b"Text" => {
                                    if let Some(quote) = value.iter().position(|b| *b == b'"') {
                                        let rest = &value[quote + 1..];
                                        if let Some(last) =
                                            rest.iter().rposition(|b| *b == b'"')
                                        {
                                            let text_bytes = &rest[..last];
                                            let truncated =
                                                &text_bytes[..text_bytes.len().min(65)];
                                            entry.text = crate::formats::sjis::decode(truncated);
                                            entry.text_bytes_len = truncated.len();
                                        } else {
                                            break;
                                        }
                                    }
                                }
                                b"Count" => entry.count = parse_atol(&value) as i32,
                                b"Time" => entry.time = parse_atol(&value) as i32,
                                b"Base" => entry.base = lookup_name(&value, &HINT_BASE_NAMES),
                                b"Align" => {
                                    entry.alignment = lookup_name(&value, &HINT_ALIGNMENT_NAMES);
                                }
                                b"Remain" => entry.remaining = parse_atol(&value) as i32,
                                b"Scale" => {
                                    let scale = parse_atof(&value).clamp(-4.0, 4.0);
                                    entry.scale = scale;
                                }
                                b"Color" => {
                                    if let Some(first) = value.iter().position(|b| *b == b',') {
                                        let red = parse_atol(&value[..first]) as u8;
                                        entry.color = (entry.color & !0x00ff_0000)
                                            | (u32::from(red) << 16);
                                        let rest = &value[first + 1..];
                                        if let Some(second) =
                                            rest.iter().position(|b| *b == b',')
                                        {
                                            let green = parse_atol(&rest[..second]) as u8;
                                            let blue = parse_atol(&rest[second + 1..]) as u8;
                                            entry.color = (entry.color & !0x0000_ff00)
                                                | (u32::from(green) << 8);
                                            entry.color =
                                                (entry.color & !0x0000_00ff) | u32::from(blue);
                                        }
                                    }
                                }
                                b"Alpha" => {
                                    entry.color = (entry.color & 0x00ff_ffff)
                                        | (u32::from(parse_atol(&value) as u8) << 24);
                                }
                                b"End" => break,
                                _ => {}
                            }
                            if remaining == 0 {
                                break;
                            }
                        }
                    }
                    entry.text_width =
                        (entry.text_bytes_len as f32) * entry.scale * 7.5;
                    self.loaded_lists[stage_index].push(entry.clone());
                    if mode == 0 {
                        self.export_lists[stage_index].push(entry);
                    }
                }
                _ => {}
            }
        }
        0
    }

    pub fn export_automatic_hints(&self, date: HintDate) -> Vec<u8> {
        macro_rules! push_fmt {
            ($out:expr, $($arg:tt)*) => {
                $out.extend_from_slice(format!($($arg)*).as_bytes())
            };
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"# ========================================================= \r\n");
        out.extend_from_slice(
            b"# \x93\x8c\x95\xfb\x95\x97\x90\x5f\x98\x5e\x81\x40\x8d\x55\x97\xaa\x83\x71\x83\x93\x83\x67\x83\x74\x83\x40\x83\x43\x83\x8b \r\n",
        );
        out.extend_from_slice(b"#\r\n");
        out.extend_from_slice(
            b"# \x82\xb1\x82\xcc\x83\x74\x83\x40\x83\x43\x83\x8b\x82\xcd\x81\x41\x8e\xa9\x93\xae\x93\x49\x82\xc9\x90\xb6\x90\xac\x81\x41\x8f\xe3\x8f\x91\x82\xb3\x82\xea\x82\xdc\x82\xb7 \r\n",
        );
        out.extend_from_slice(
            b"# \x8e\xa9\x95\xaa\x82\xc5\x8d\x55\x97\xaa\x83\x71\x83\x93\x83\x67\x82\xf0\x8d\x5c\x90\xac\x82\xb5\x82\xbd\x82\xa2\x8f\xea\x8d\x87\x82\xcd\x81\x41\x95\xca\x82\xcc\x83\x74\x83\x40\x83\x43\x83\x8b\x82\xf0\x8e\x67\x97\x70\x82\xb5\x82\xc4\x82\xad\x82\xbe\x82\xb3\x82\xa2 \r\n",
        );
        out.extend_from_slice(b"#\r\n");
        let stamp = format!(
            "#                                Time-stamp: <{:04}/{:02}/{:02} {:02}:{:02}>\r\n",
            date.year, date.month, date.day, date.hour, date.minute
        );
        out.extend_from_slice(stamp.as_bytes());
        out.extend_from_slice(b"\r\n\r\n");
        out.extend_from_slice(b"Version = 0.0\r\n\r\n");
        for (stage, entries) in self.export_lists.iter().enumerate() {
            let mut emitted = 0;
            for entry in entries {
                if entry.remaining == 0 {
                    continue;
                }
                if emitted == 0 {
                    out.extend_from_slice(b"# ================================== \r\n");
                    push_fmt!(out, "Stage : {stage}\r\n\r\n");
                }
                out.extend_from_slice(b"Tips\r\n");
                if entry.remaining > 0 {
                    push_fmt!(out, "\tRemain\t: {}\r\n", entry.remaining);
                } else {
                    // Native negative-remaining path rewrites the prior "Tips".
                    out.extend_from_slice(b"Tips\r\n");
                }
                out.extend_from_slice(b"\tText\t: \"");
                out.extend_from_slice(&crate::formats::sjis::encode(&entry.text));
                out.extend_from_slice(b"\"\r\n");
                push_fmt!(out, "\tPos\t\t: {}, {}\r\n",
                    entry.position.x as i32, entry.position.y as i32
                );
                push_fmt!(out, "\tCount\t: {}\r\n", entry.count);
                let base = lookup_value(entry.base, &HINT_BASE_NAMES).unwrap_or("(null)");
                push_fmt!(out, "\tBase\t: {base}\r\n");
                let align = lookup_value(entry.alignment, &HINT_ALIGNMENT_NAMES).unwrap_or("(null)");
                push_fmt!(out, "\tAlign\t: {align}\r\n");
                push_fmt!(out, "\tTime\t: {}\r\n", entry.time);
                push_fmt!(out, "\tAlpha\t: {}\r\n", entry.alpha());
                push_fmt!(out, "\tColor\t: {}, {}, {}\r\n",
                    entry.red(),
                    entry.green(),
                    entry.blue()
                );
                push_fmt!(out, "\tScale\t: {}\r\n", format_scale_tenth(entry.scale));
                out.extend_from_slice(b"End\r\n\r\n");
                emitted += 1;
                if emitted >= 255 {
                    break;
                }
            }
            if emitted != 0 {
                out.extend_from_slice(b"StageEnd\r\n");
            }
        }
        out
    }

    pub fn add_automatic_entry(
        &mut self,
        text: &str,
        position: Float3,
        stage: usize,
        section: i32,
        frame_counter: i32,
    ) -> &mut HintEntry {
        let stage = stage.min(HINT_STAGE_COUNT - 1);
        let entry = HintEntry::add_automatic(text, position, section, frame_counter);
        self.export_lists[stage].push(entry);
        self.export_lists[stage].last_mut().expect("just pushed")
    }

    pub fn add_caution(
        &mut self,
        text: &str,
        position: Float3,
        stage: usize,
        section: i32,
        frame_counter: i32,
    ) -> &mut HintEntry {
        let stage = stage.min(HINT_STAGE_COUNT - 1);
        for entry in &mut self.export_lists[stage] {
            if entry.remaining > 0 {
                entry.remaining -= 1;
            }
        }
        let caution = HintEntry::add_caution(text, position, section, frame_counter);
        self.export_lists[stage].push(caution);
        self.export_lists[stage].last_mut().expect("just pushed")
    }

    #[allow(clippy::too_many_arguments)]
    fn display_entries(
        &mut self,
        list: &mut Vec<HintEntry>,
        release: bool,
        anm: &mut AnmManager,
        resource: Option<LoadedId>,
        section: i32,
    ) {
        let mut retained = Vec::with_capacity(list.len());
        for mut entry in list.drain(..) {
            if entry.base == 0 || entry.base == section {
                entry.count -= 1;
            }
            if entry.count <= 0 {
                let slot = self.next_vm_slot;
                let old_id = self.vm_ids[slot];
                if old_id != 0 && anm.vm_exists(old_id) {
                    anm.mark_for_deletion(old_id);
                }
                self.vm_ids[slot] = 0;
                entry.position.y += entry.scale * 8.0;
                let small = entry.scale <= 1.0;
                let mut scale_interp = Float2Interpolation::default();
                let glyph_size;
                if small {
                    glyph_size = 15u8;
                    scale_interp.initial = Float2::new(entry.scale * 1.5, 0.0);
                    scale_interp.final_value = Float2::new(entry.scale, entry.scale);
                } else if entry.scale <= 2.0 {
                    glyph_size = (entry.scale * 15.0) as u8;
                    scale_interp.initial = Float2::new(entry.scale * 0.75, 0.0);
                    scale_interp.final_value = Float2::new(entry.scale * 0.5, entry.scale * 0.5);
                } else {
                    glyph_size = 30;
                    scale_interp.initial = Float2::new(entry.scale * 0.75, 0.0);
                    scale_interp.final_value = Float2::new(entry.scale * 0.5, entry.scale * 0.5);
                }
                let script = if small {
                    slot as i32 + 2
                } else {
                    slot as i32 + 12
                };
                let mut created_id = 0u32;
                if let Some(loaded) = resource {
                    let id = anm.create_vm_at_world(loaded, script, entry.position, 0);
                    created_id = id;
                    if let Some(vm_slot) = anm.find_vm_slot(id) {
                        let vm = &mut anm.vms[vm_slot].vm;
                        vm.glyph_width = glyph_size;
                        vm.glyph_height = glyph_size;
                        scale_interp.duration = 8;
                        // Mode 4 is the original decelerate-2 curve.
                        scale_interp.mode = 4;
                        vm.scale_interpolation = scale_interp;
                        match entry.alignment {
                            2 => {
                                self.cached_positions[slot] =
                                    [vm.position_offset.x, vm.position_offset.y, 0.0];
                                self.cached_positions[slot][0] -= entry.text_width * 0.5;
                                self.cached_widths[slot] = entry.text_width;
                                vm.flags = (vm.flags & !HINT_ALIGNMENT_FLAG_LEFT)
                                    | HINT_ALIGNMENT_FLAG_RIGHT;
                            }
                            1 => {
                                self.cached_positions[slot] =
                                    [vm.position_offset.x, vm.position_offset.y, 0.0];
                                self.cached_positions[slot][0] += entry.text_width * 0.5;
                                self.cached_widths[slot] = entry.text_width;
                                vm.flags = (vm.flags & !HINT_ALIGNMENT_FLAG_RIGHT)
                                    | HINT_ALIGNMENT_FLAG_LEFT;
                            }
                            _ => {
                                self.cached_positions[slot] =
                                    [vm.position_offset.x, vm.position_offset.y, 0.0];
                                self.cached_widths[slot] = entry.text_width;
                            }
                        }
                        vm.primary_color = Color::from_argb(entry.color);
                        vm.primary_color.a = 0;
                        vm.int_var[0] = entry.time;
                        vm.int_var[1] = i32::from(entry.alpha());
                    }
                } else {
                    let world_x = entry.position.x + 224.0;
                    let world_y = entry.position.y + 16.0;
                    self.cached_positions[slot] = [world_x, world_y, 0.0];
                    match entry.alignment {
                        2 => self.cached_positions[slot][0] -= entry.text_width * 0.5,
                        1 => self.cached_positions[slot][0] += entry.text_width * 0.5,
                        _ => {}
                    }
                    self.cached_widths[slot] = entry.text_width;
                }
                self.vm_ids[slot] = created_id;
                self.slots[slot] = HintDisplaySlot {
                    active: true,
                    vm_id: created_id,
                    text: entry.text.clone(),
                    rgb: entry.color & 0x00ff_ffff,
                    alpha: 0,
                    target_alpha: i32::from(entry.alpha()),
                    width: self.cached_widths[slot],
                    scale: entry.scale,
                    glyph_height: f32::from(glyph_size),
                };
                self.next_vm_slot = (slot + 1) % HINT_SLOT_COUNT;
                if !release {
                    retained.push(entry);
                }
            } else {
                retained.push(entry);
            }
        }
        *list = retained;
    }

    fn slot_geometry(&self, slot: usize, anm: &AnmManager) -> (f32, f32) {
        let display = &self.slots[slot];
        let id = display.vm_id;
        if id != 0
            && let Some(vm_slot) = anm.find_vm_slot(id)
        {
            let vm = &anm.vms[vm_slot].vm;
            let height = if vm.sprite_height > 0.0 {
                vm.sprite_height
            } else {
                f32::from(vm.glyph_height)
            };
            return (height, vm.scale_y);
        }
        (display.glyph_height, display.scale)
    }

    /// `HintOwnerView::Update`: consumes stage entries, fades active hint
    /// slots by proximity to the player, and advances frame counters.
    pub fn update(
        &mut self,
        anm: &mut AnmManager,
        resource: Option<LoadedId>,
        stage: usize,
        section: i32,
        player_draw_x: f32,
        player_draw_y: f32,
    ) -> i32 {
        if self.current_base != section {
            self.counter14 = 0;
        }
        let stage = stage.min(HINT_STAGE_COUNT - 1);
        let mut list = std::mem::take(&mut self.loaded_lists[stage]);
        self.display_entries(&mut list, true, anm, resource, section);
        self.loaded_lists[stage] = list;
        let player_x = player_draw_x + 224.0;
        let player_y = player_draw_y + 16.0;
        for slot in 0..HINT_SLOT_COUNT {
            if !self.slots[slot].active {
                continue;
            }
            let id = self.slots[slot].vm_id;
            if id != 0 {
                if !anm.vm_exists(id) {
                    self.vm_ids[slot] = 0;
                    self.slots[slot].active = false;
                    continue;
                }
                if let Some(vm_slot) = anm.find_vm_slot(id)
                    && anm.vms[vm_slot].vm.primary_alpha_interpolation.duration != 0
                {
                    continue;
                }
            }
            let dx = (player_x - self.cached_positions[slot][0]).abs();
            let dy = (player_y - self.cached_positions[slot][1]).abs();
            let half = self.cached_widths[slot] * 0.5;
            let (height_raw, scale_y) = self.slot_geometry(slot, anm);
            let height = height_raw * scale_y * 0.5;
            let alpha = self.slots[slot].target_alpha & 0xff;
            let result: u8;
            if dx < half && height > dy {
                result = (alpha as u8) >> 2;
            } else {
                let outer = half + 32.0;
                if dx < outer && height > dy {
                    let q = (3 * alpha) / 4;
                    let value = (f32::from(alpha as u8)
                        - (outer - dx) * (q as f32) * 0.03125) as i32;
                    result = value as u8;
                } else if dx < half && dy < height + 32.0 {
                    let q = (3 * alpha) / 4;
                    let value = (f32::from(alpha as u8)
                        - ((height + 32.0) - dy) * (q as f32) * 0.03125) as i32;
                    result = value as u8;
                } else {
                    result = alpha as u8;
                }
            }
            self.slots[slot].alpha = i32::from(result);
            if id != 0
                && let Some(vm_slot) = anm.find_vm_slot(id)
            {
                anm.vms[vm_slot].vm.primary_color.a = result;
            }
        }
        self.counter10 = self.counter10.wrapping_add(1);
        self.counter14 = self.counter14.wrapping_add(1);
        1
    }

    pub fn draw(&self, anm: &AnmManager, rec: &mut Recorder) {
        for slot in 0..HINT_SLOT_COUNT {
            let display = &self.slots[slot];
            if !display.active || display.text.is_empty() {
                continue;
            }
            let (_, scale_y) = self.slot_geometry(slot, anm);
            let scale = scale_y.max(0.01);
            let width = display.width;
            let x = self.cached_positions[slot][0] - width * 0.5;
            let height = display.glyph_height * scale;
            let y = self.cached_positions[slot][1] - height * 0.5;
            let color = Color::from_argb(
                (display.alpha.clamp(0, 255) as u32) << 24 | display.rgb,
            );
            rec.draw_text(x, y, display.text.clone(), color.to_bgra_bytes(), scale);
        }
    }
}

fn format_scale_tenth(scale: f32) -> String {
    let value = f64::from(scale);
    let negative = value < 0.0;
    let magnitude = if negative { -value } else { value };
    let tenths = (magnitude * 10.0 + 0.5) as u64;
    format!(
        "{}{}.{}",
        if negative { "-" } else { "" },
        tenths / 10,
        tenths % 10
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stage_entries_fields_and_comments() {
        let raw = b"Version : 0.0\r\n\
Stage : 2\r\n\
# comment\r\n\
Tips\r\n\
\tRemain : 5\r\n\
\tText : \"\x82\xb1\x82\xf1\x82\xc9\x82\xbf\x82\xcd\" # tail\r\n\
\tPos : 12, -34\r\n\
\tCount : 77\r\n\
\tBase : mblind_1\r\n\
\tBase : boss_card_19\r\n\
\tAlign : right\r\n\
\tTime : 123\r\n\
\tColor : 10, 20, 30\r\n\
\tAlpha : 200\r\n\
\tScale : 2.5\r\n\
End\r\n\
StageEnd\r\n";
        let mut owner = HintOwner::new();
        assert_eq!(owner.load_hint_bytes(raw, 0), 0);
        assert_eq!(owner.loaded_lists[2].len(), 1);
        assert_eq!(owner.export_lists[2].len(), 1);
        let entry = &owner.loaded_lists[2][0];
        assert_eq!(entry.text, "こんにちは");
        assert_eq!(entry.position.x, 12.0);
        assert_eq!(entry.position.y, -34.0);
        assert_eq!(entry.count, 77);
        assert_eq!(entry.base, 60);
        assert_eq!(entry.alignment, 2);
        assert_eq!(entry.time, 123);
        assert_eq!(entry.red(), 10);
        assert_eq!(entry.green(), 20);
        assert_eq!(entry.blue(), 30);
        assert_eq!(entry.alpha(), 200);
        assert!((entry.scale - 2.5).abs() < f32::EPSILON);
        let byte_len = crate::formats::sjis::encode("こんにちは").len();
        assert!((entry.text_width - byte_len as f32 * 2.5 * 7.5).abs() < 0.01);
    }

    #[test]
    fn version_mismatch_clears_and_transient_mode_skips_export() {
        let raw = b"Version : 0.0\nStage : 1\nTips\nText : \"A\"\nRemain : -1\nEnd\n";
        let mut transient = HintOwner::new();
        transient.load_hint_bytes(raw, 1);
        assert_eq!(transient.loaded_lists[1].len(), 1);
        assert!(transient.export_lists[1].is_empty());
        let mut owner = HintOwner::new();
        owner.load_hint_bytes(raw, 0);
        assert_eq!(owner.export_lists[1].len(), 1);
        let exported = owner.export_automatic_hints(HintDate::default());
        let mut reloaded = HintOwner::new();
        reloaded.load_hint_bytes(&exported, 0);
        assert_eq!(reloaded.loaded_lists[1].len(), 1);
        assert_eq!(reloaded.export_lists[1].len(), 1);
        reloaded.load_hint_bytes(b"Version : 1.0\nStage : 1\nTips\nText : \"B\"\nEnd\n", 0);
        assert!(reloaded.loaded_lists[1].is_empty());
        assert!(reloaded.export_lists[1].is_empty());
    }

    #[test]
    fn auto_entry_and_caution_update_counts_and_export() {
        let mut owner = HintOwner::new();
        owner.add_automatic_entry("First", Float3::new(1.0, 2.0, 0.0), 1, 0, 100);
        let first = owner.export_lists[1][0].clone();
        assert_eq!(first.remaining, 30);
        assert_eq!(first.count, 100);
        assert_eq!(first.time, 300);
        assert_eq!(first.alignment, 0);
        let caution = owner
            .add_caution("Caution!", Float3::new(3.0, 4.0, 0.0), 1, 0, 40)
            .clone();
        assert_eq!(owner.export_lists[1][0].remaining, 29);
        assert_eq!(caution.count, 1);
        assert_eq!(caution.time, 90);
        assert_eq!(caution.color, 0xffff_8080);
        assert_eq!(caution.remaining, 30);
        assert_eq!(caution.text, "Caution!");
        let exported = owner.export_automatic_hints(HintDate {
            year: 2026,
            month: 12,
            day: 20,
            hour: 3,
            minute: 4,
        });
        let text = String::from_utf8_lossy(&exported);
        assert!(text.contains("Time-stamp: <2026/12/20 03:04>"));
        assert!(text.contains("Version = 0.0"));
        assert!(text.contains("Stage : 1"));
        assert!(text.contains("\tRemain\t: 29\r\n"));
        assert!(text.contains("\tText\t: \"First\"\r\n"));
        assert!(text.contains("\tText\t: \"Caution!\"\r\n"));
        assert!(text.contains("\tColor\t: 255, 128, 128\r\n"));
        assert!(text.contains("\tTime\t: 90\r\n"));
        assert!(text.contains("\tScale\t: 1.0\r\n"));
        assert!(text.contains("StageEnd\r\n"));
    }

    #[test]
    fn negative_remaining_export_rewrites_previous_tips_line() {
        let mut owner = HintOwner::new();
        owner.add_automatic_entry("Persist", Float3::ZERO, 0, 0, 1);
        owner.export_lists[0][0].remaining = -1;
        let exported = owner.export_automatic_hints(HintDate::default());
        let text = String::from_utf8_lossy(&exported);
        assert!(text.contains("Tips\r\nTips\r\n\tText\t: \"Persist\"\r\n"));
        assert!(!text.contains("\tRemain\t:"));
    }
}
