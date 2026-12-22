//! `scoreth10.dat` (`GameStatisticsOwner`, TH10 0x42AF20/0x42B030/0x42B1E0).
//!
//! Layout: 0x18-byte file header (`TH10`, version 3), followed by an
//! LZSS-compressed and block-encrypted payload made of up to seven 0x437c-byte
//! `CR` records and a 0x448-byte `ST` tail record.

use crate::core::rng::Rng;
use crate::formats::crypt::{cipher, decrypt, encrypt};
use crate::formats::lzss;
use crate::formats::reader::{Reader, put_i32, put_u16, put_u32};

pub const HEADER_SIZE: usize = 0x18;
pub const RECORD_SIZE: usize = 0x437c;
pub const RECORD_CHECKSUM_BYTES: usize = 0x4374;
pub const RECORD_COUNT: usize = 7;
pub const SPELL_COUNT: usize = 110;
pub const RANK_SCORE_SLOTS: usize = 5;
pub const RANKS_PER_GROUP: usize = 10;
pub const RANK_SCORE_SIZE: usize = 0x18;
pub const SPELL_ENTRY_SIZE: usize = 0x90;
pub const TAIL_SIZE: usize = 0x448;
pub const TAIL_PAYLOAD_SIZE: usize = 0x440;

pub const MAGIC_TH10: u32 = 0x3031_4854;
pub const MAGIC_RECORD: u16 = 0x5243; // "CR"
pub const MAGIC_TAIL: u16 = 0x5453; // "ST"
pub const FORMAT_VERSION: u16 = 3;
pub const DEFAULT_UNKNOWN_0C: u32 = 0x100;

const DATA_CIPHER: (u8, u8, usize) = (0xac, 0x35, 0x10);

/// `g_GameStatisticsRankKind[110]`: difficulty kind for each spell-history row.
pub const RANK_KIND: [u8; SPELL_COUNT] = [
    2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3,
    0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2,
    3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0,
    1, 2, 3, 0, 1, 2, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4,
];

#[derive(Debug, thiserror::Error)]
pub enum ScoreError {
    #[error("score file cipher: {0}")]
    Crypt(#[from] crate::formats::crypt::CryptError),
    #[error("score file compression: {0}")]
    Lzss(#[from] lzss::LzssError),
    #[error("score file truncated")]
    Truncated,
}

pub type Result<T> = std::result::Result<T, ScoreError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileHeader {
    pub magic: u32,
    pub file_size: u32,
    pub format_version: u16,
    pub unknown_00a: u16,
    pub unknown_00c: u32,
    pub compressed_size: i32,
    pub uncompressed_size: i32,
}

impl Default for FileHeader {
    fn default() -> Self {
        Self {
            magic: MAGIC_TH10,
            file_size: 0,
            format_version: FORMAT_VERSION,
            unknown_00a: 0,
            unknown_00c: DEFAULT_UNKNOWN_0C,
            compressed_size: 0,
            uncompressed_size: 0,
        }
    }
}

impl FileHeader {
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < HEADER_SIZE {
            return None;
        }
        let mut r = Reader::new(b);
        Some(Self {
            magic: r.u32().ok()?,
            file_size: r.u32().ok()?,
            format_version: r.u16().ok()?,
            unknown_00a: r.u16().ok()?,
            unknown_00c: r.u32().ok()?,
            compressed_size: r.i32().ok()?,
            uncompressed_size: r.i32().ok()?,
        })
    }

    pub fn to_bytes(&self) -> [u8; HEADER_SIZE] {
        let mut b = [0u8; HEADER_SIZE];
        put_u32(&mut b, 0x00, self.magic);
        put_u32(&mut b, 0x04, self.file_size);
        put_u16(&mut b, 0x08, self.format_version);
        put_u16(&mut b, 0x0a, self.unknown_00a);
        put_u32(&mut b, 0x0c, self.unknown_00c);
        put_i32(&mut b, 0x10, self.compressed_size);
        put_i32(&mut b, 0x14, self.uncompressed_size);
        b
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankScoreSlot {
    pub score: i32,
    pub active: u8,
    pub status: u8,
    pub player_name: [u8; 9],
    pub reserved_0f: u8,
    pub extra: u32,
    pub padding: u32,
}

impl Default for RankScoreSlot {
    fn default() -> Self {
        Self {
            score: 0,
            active: 0,
            status: 0,
            player_name: [0; 9],
            reserved_0f: 0,
            extra: 0,
            padding: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellHistoryEntry {
    pub name: [u8; 0x80],
    pub captures: i32,
    pub attempts: i32,
    pub spell_index: i32,
    pub difficulty: i32,
}

impl Default for SpellHistoryEntry {
    fn default() -> Self {
        Self {
            name: [0; 0x80],
            captures: 0,
            attempts: 0,
            spell_index: 0,
            difficulty: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub magic: u16,
    pub unknown_02: u16,
    pub checksum: u32,
    pub unknown_08: u32,
    pub record_index: u32,
    pub rank_scores: [[RankScoreSlot; RANKS_PER_GROUP]; RANK_SCORE_SLOTS],
    pub session_starts: i32,
    pub active_frames: i32,
    pub unknown_4c8: [u8; 0x59c - 0x4c8],
    pub spell_history: Vec<SpellHistoryEntry>,
}

impl Record {
    pub fn default_for(record_index: u32) -> Self {
        let mut rank_scores = std::array::from_fn(|_| std::array::from_fn(|_| RankScoreSlot::default()));
        for (group, slots) in rank_scores.iter_mut().enumerate() {
            let _ = group;
            for (rank, slot) in slots.iter_mut().enumerate() {
                slot.score = 1_000_000 - (rank as i32) * 100_000;
                slot.active = 1;
                slot.player_name[..8].copy_from_slice(b"--------");
                slot.player_name[8] = 0;
                slot.extra = 0;
                slot.status = 0;
            }
        }
        let spell_history = (0..SPELL_COUNT)
            .map(|index| SpellHistoryEntry {
                name: [0; 0x80],
                captures: 0,
                attempts: 0,
                spell_index: index as i32,
                difficulty: i32::from(RANK_KIND[index]),
            })
            .collect();
        Self {
            magic: MAGIC_RECORD,
            unknown_02: 0,
            checksum: 0,
            unknown_08: RECORD_SIZE as u32,
            record_index,
            rank_scores,
            session_starts: 0,
            active_frames: 0,
            unknown_4c8: [0; 0x59c - 0x4c8],
            spell_history,
        }
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < RECORD_SIZE {
            return None;
        }
        let mut r = Reader::new(b);
        let magic = r.u16().ok()?;
        let unknown_02 = r.u16().ok()?;
        let checksum = r.u32().ok()?;
        let unknown_08 = r.u32().ok()?;
        let record_index = r.u32().ok()?;
        let mut rank_scores = std::array::from_fn(|_| std::array::from_fn(|_| RankScoreSlot::default()));
        for group in &mut rank_scores {
            for slot in group.iter_mut() {
                slot.score = r.i32().ok()?;
                slot.active = r.u8().ok()?;
                slot.status = r.u8().ok()?;
                slot.player_name = r.array::<9>().ok()?;
                slot.reserved_0f = r.u8().ok()?;
                slot.extra = r.u32().ok()?;
                slot.padding = r.u32().ok()?;
            }
        }
        let session_starts = r.i32().ok()?;
        let active_frames = r.i32().ok()?;
        let unknown_4c8: [u8; 0x59c - 0x4c8] = r.array().ok()?;
        let mut spell_history = Vec::with_capacity(SPELL_COUNT);
        for _ in 0..SPELL_COUNT {
            spell_history.push(SpellHistoryEntry {
                name: r.array::<0x80>().ok()?,
                captures: r.i32().ok()?,
                attempts: r.i32().ok()?,
                spell_index: r.i32().ok()?,
                difficulty: r.i32().ok()?,
            });
        }
        Some(Self {
            magic,
            unknown_02,
            checksum,
            unknown_08,
            record_index,
            rank_scores,
            session_starts,
            active_frames,
            unknown_4c8,
            spell_history,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(RECORD_SIZE);
        b.extend_from_slice(&self.magic.to_le_bytes());
        b.extend_from_slice(&self.unknown_02.to_le_bytes());
        b.extend_from_slice(&self.checksum.to_le_bytes());
        b.extend_from_slice(&self.unknown_08.to_le_bytes());
        b.extend_from_slice(&self.record_index.to_le_bytes());
        for group in &self.rank_scores {
            for slot in group {
                b.extend_from_slice(&slot.score.to_le_bytes());
                b.push(slot.active);
                b.push(slot.status);
                b.extend_from_slice(&slot.player_name);
                b.push(slot.reserved_0f);
                b.extend_from_slice(&slot.extra.to_le_bytes());
                b.extend_from_slice(&slot.padding.to_le_bytes());
            }
        }
        b.extend_from_slice(&self.session_starts.to_le_bytes());
        b.extend_from_slice(&self.active_frames.to_le_bytes());
        b.extend_from_slice(&self.unknown_4c8);
        for entry in &self.spell_history {
            b.extend_from_slice(&entry.name);
            b.extend_from_slice(&entry.captures.to_le_bytes());
            b.extend_from_slice(&entry.attempts.to_le_bytes());
            b.extend_from_slice(&entry.spell_index.to_le_bytes());
            b.extend_from_slice(&entry.difficulty.to_le_bytes());
        }
        debug_assert_eq!(b.len(), RECORD_SIZE);
        b
    }

    pub fn compute_checksum(&self) -> u32 {
        let bytes = self.to_bytes();
        bytes[8..8 + RECORD_CHECKSUM_BYTES]
            .iter()
            .fold(0u32, |a, &b| a.wrapping_add(u32::from(b)))
    }

    pub fn stage_initial_score(&self, stage: usize) -> i32 {
        // Existing owner+i*437C+stage*F0+18 reads, record-relative +10.
        let base = 0x10 + stage * 0xf0;
        self.to_bytes()
            .get(base..base + 4)
            .and_then(|s| s.try_into().ok())
            .map_or(0, i32::from_le_bytes)
    }

    pub fn stage_startup_value(&self, stage: usize) -> i8 {
        let base = 0x15 + stage * 0xf0;
        self.to_bytes().get(base).map_or(0, |&v| v as i8)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tail {
    pub magic: u16,
    pub unknown_002: u16,
    pub checksum: u32,
    pub payload: [u8; TAIL_PAYLOAD_SIZE],
}

/// Owner-relative offsets of the profile area aliased by
/// `g_FrontEndProfileData` / `g_GuiPersistentData` (0x47783C, same object as
/// `g_GameStatisticsRows`).
pub const PROFILE_OWNER_TAIL: usize = 8 + RECORD_SIZE * RECORD_COUNT; // 0x1d86c
pub const PROFILE_TAIL_PAYLOAD: usize = PROFILE_OWNER_TAIL + 8; // 0x1d874
pub const PROFILE_PRACTICE_STAGES: usize = 0x4e4;
pub const PROFILE_EXTRA_SHOT_CLEARS: usize = 0x1d888;
pub const PROFILE_SEEN_ENDINGS: usize = 0x1d882;
pub const PROFILE_LAST_NAME: usize = 0x1d878;
pub const PROFILE_MUSIC_SEEN: usize = 0x1d892;

impl Tail {
    /// Reads a byte addressed relative to the enclosing `GameStatisticsOwner`
    /// when it falls in the 0x440-byte tail payload.
    pub fn owner_byte(&self, owner_offset: usize) -> Option<u8> {
        let idx = owner_offset.checked_sub(PROFILE_TAIL_PAYLOAD)?;
        self.payload.get(idx).copied()
    }

    pub fn set_owner_byte(&mut self, owner_offset: usize, value: u8) -> bool {
        let Some(idx) = owner_offset.checked_sub(PROFILE_TAIL_PAYLOAD) else {
            return false;
        };
        let Some(slot) = self.payload.get_mut(idx) else {
            return false;
        };
        *slot = value;
        true
    }
}

impl Tail {
    pub fn initialize(rng: &mut Rng) -> Self {
        let mut payload = [0u8; TAIL_PAYLOAD_SIZE];
        payload[0..4].copy_from_slice(&(TAIL_SIZE as u32).to_le_bytes());
        let text = b"        ";
        payload[4..4 + text.len()].copy_from_slice(text);
        payload[4 + text.len()] = 0;
        for i in 0..512 {
            let w = rng.next_u16();
            let off = 0x3e + i * 2;
            payload[off..off + 2].copy_from_slice(&w.to_le_bytes());
        }
        Self {
            magic: MAGIC_TAIL,
            unknown_002: 0,
            checksum: 0,
            payload,
        }
    }

    pub fn initial_text(&self) -> &[u8] {
        let raw = &self.payload[4..4 + 0x3a];
        let len = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        &raw[..len]
    }

    pub fn random_words(&self) -> Vec<u16> {
        (0..512)
            .map(|i| {
                let off = 0x3e + i * 2;
                u16::from_le_bytes([self.payload[off], self.payload[off + 1]])
            })
            .collect()
    }

    pub fn compute_checksum(&self) -> u32 {
        self.payload
            .iter()
            .fold(0u32, |a, &b| a.wrapping_add(u32::from(b)))
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < TAIL_SIZE {
            return None;
        }
        let mut r = Reader::new(b);
        Some(Self {
            magic: r.u16().ok()?,
            unknown_002: r.u16().ok()?,
            checksum: r.u32().ok()?,
            payload: r.array::<TAIL_PAYLOAD_SIZE>().ok()?,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(TAIL_SIZE);
        b.extend_from_slice(&self.magic.to_le_bytes());
        b.extend_from_slice(&self.unknown_002.to_le_bytes());
        b.extend_from_slice(&self.checksum.to_le_bytes());
        b.extend_from_slice(&self.payload);
        debug_assert_eq!(b.len(), TAIL_SIZE);
        b
    }
}

#[derive(Clone, Debug)]
pub struct Statistics {
    pub header: FileHeader,
    pub records: Vec<Record>,
    pub tail: Tail,
}

impl Statistics {
    /// Constructs the owner with default records and tail (`GameStatisticsOwner` ctor).
    pub fn new(rng: &mut Rng) -> Self {
        let records = (0..RECORD_COUNT)
            .map(|i| Record::default_for(i as u32))
            .collect();
        Self {
            header: FileHeader::default(),
            records,
            tail: Tail::initialize(rng),
        }
    }

    /// Creates defaults and loads an optional `scoreth10.dat` image.
    pub fn load_from(rng: &mut Rng, data: Option<&[u8]>) -> Self {
        let mut stats = Self::new(rng);
        if let Some(data) = data {
            stats.load(data);
        }
        stats
    }

    /// `PlayerHudStartSpell.cpp` StartSpell statistics update: copy the
    /// decoded spell name and increment attempts for the selected group and
    /// the combined spell-history row.
    pub fn note_spell_attempt(
        &mut self,
        record_index: usize,
        spell_id: i32,
        name: &[u8],
    ) {
        if spell_id < 0 || spell_id as usize >= SPELL_COUNT {
            return;
        }
        let spell_index = spell_id as usize;
        for index in [record_index, 6usize] {
            let Some(record) = self.records.get_mut(index) else {
                continue;
            };
            let Some(entry) = record.spell_history.get_mut(spell_index) else {
                continue;
            };
            let copy_len = entry.name.len().saturating_sub(1);
            for byte in entry.name.iter_mut() {
                *byte = 0;
            }
            let count = name.len().min(copy_len);
            entry.name[..count].copy_from_slice(&name[..count]);
            if entry.attempts < 99_999 {
                entry.attempts += 1;
            }
        }
    }

    /// `GuiSpellNotice.cpp` EnemyEndSpell captured-bonus statistics update
    /// (selected group and combined row).
    pub fn note_spell_capture(&mut self, record_index: usize, spell_id: i32) {
        if spell_id < 0 || spell_id as usize >= SPELL_COUNT {
            return;
        }
        let spell_index = spell_id as usize;
        for index in [record_index, 6usize] {
            let Some(record) = self.records.get_mut(index) else {
                continue;
            };
            let Some(entry) = record.spell_history.get_mut(spell_index) else {
                continue;
            };
            if entry.captures < 99_999 {
                entry.captures += 1;
            }
        }
    }

    /// `GameStatisticsOwner::Load42B030`. Errors fall back to a fresh header
    /// while keeping whatever records/tail were loaded.
    pub fn load(&mut self, data: &[u8]) {
        let Some(header) = FileHeader::from_bytes(data) else {
            self.fallback_header();
            return;
        };
        self.header = header;
        if header.magic != MAGIC_TH10 || header.format_version != FORMAT_VERSION {
            self.fallback_header();
            return;
        }
        let compressed_size = header.compressed_size;
        if compressed_size < 0 {
            self.fallback_header();
            return;
        }
        let compressed_size = compressed_size as usize;
        let Some(enc) = data.get(HEADER_SIZE..HEADER_SIZE + compressed_size) else {
            self.fallback_header();
            return;
        };
        let mut payload = enc.to_vec();
        if decrypt(
            &mut payload,
            cipher(
                DATA_CIPHER.0,
                DATA_CIPHER.1,
                DATA_CIPHER.2,
                compressed_size,
            ),
        )
        .is_err()
        {
            self.fallback_header();
            return;
        }
        let uncompressed_size = header.uncompressed_size.max(0) as usize;
        let expanded = match lzss::decompress(&payload, uncompressed_size.saturating_mul(4)) {
            Ok(v) => v,
            Err(_) => {
                self.fallback_header();
                return;
            }
        };
        let mut remaining = uncompressed_size as i64;
        let mut cursor = 0usize;
        while remaining > 0 {
            if cursor + 12 > expanded.len() {
                self.fallback_header();
                return;
            }
            let magic = u16::from_le_bytes([expanded[cursor], expanded[cursor + 1]]);
            let unknown_02 = u16::from_le_bytes([expanded[cursor + 2], expanded[cursor + 3]]);
            let checksum = u32::from_le_bytes([
                expanded[cursor + 4],
                expanded[cursor + 5],
                expanded[cursor + 6],
                expanded[cursor + 7],
            ]);
            let size = u32::from_le_bytes([
                expanded[cursor + 8],
                expanded[cursor + 9],
                expanded[cursor + 10],
                expanded[cursor + 11],
            ]);
            if magic == MAGIC_RECORD {
                if unknown_02 == 0 {
                    let payload_start = cursor + 8;
                    let payload_end = payload_start + RECORD_CHECKSUM_BYTES;
                    if payload_end > expanded.len() {
                        self.fallback_header();
                        return;
                    }
                    let sum = expanded[payload_start..payload_end]
                        .iter()
                        .fold(0u32, |a, &b| a.wrapping_add(u32::from(b)));
                    if sum == checksum && size == RECORD_SIZE as u32 {
                        if let Some(record) = Record::from_bytes(&expanded[cursor..]) {
                            let index = record.record_index as usize;
                            if let Some(slot) = self.records.get_mut(index) {
                                *slot = record;
                            }
                        }
                    }
                }
            } else if magic == MAGIC_TAIL {
                if unknown_02 == 0 {
                    let payload_start = cursor + 8;
                    let payload_end = payload_start + TAIL_PAYLOAD_SIZE;
                    if payload_end > expanded.len() {
                        self.fallback_header();
                        return;
                    }
                    let sum = expanded[payload_start..payload_end]
                        .iter()
                        .fold(0u32, |a, &b| a.wrapping_add(u32::from(b)));
                    if sum == checksum && size == TAIL_SIZE as u32 {
                        if let Some(tail) = Tail::from_bytes(&expanded[cursor..]) {
                            self.tail = tail;
                        }
                    }
                }
            } else {
                self.fallback_header();
                return;
            }
            remaining -= i64::from(size);
            if remaining < 0 {
                self.fallback_header();
                return;
            }
            let next = cursor.saturating_add(size as usize);
            if next > expanded.len() && remaining > 0 {
                self.fallback_header();
                return;
            }
            cursor = next;
        }
    }

    fn fallback_header(&mut self) {
        self.header = FileHeader::default();
    }

    /// Reads a byte from the flat profile view addressed relative to the
    /// `GameStatisticsOwner` base. Only the record `unknown_4c8` span and the
    /// tail payload are exposed through this view.
    pub fn profile_byte(&self, owner_offset: usize) -> u8 {
        if owner_offset >= PROFILE_TAIL_PAYLOAD {
            return self.tail.owner_byte(owner_offset).unwrap_or(0);
        }
        let Some(rel) = owner_offset.checked_sub(8) else {
            return 0;
        };
        if rel >= RECORD_SIZE * RECORD_COUNT {
            return 0;
        }
        let record = rel / RECORD_SIZE;
        let within = rel % RECORD_SIZE;
        let Some(entry) = self.records.get(record) else {
            return 0;
        };
        if (0x4c8..0x59c).contains(&within) {
            entry.unknown_4c8[within - 0x4c8]
        } else {
            0
        }
    }

    pub fn set_profile_byte(&mut self, owner_offset: usize, value: u8) -> bool {
        if owner_offset >= PROFILE_TAIL_PAYLOAD {
            return self.tail.set_owner_byte(owner_offset, value);
        }
        let Some(rel) = owner_offset.checked_sub(8) else {
            return false;
        };
        if rel >= RECORD_SIZE * RECORD_COUNT {
            return false;
        }
        let record = rel / RECORD_SIZE;
        let within = rel % RECORD_SIZE;
        let Some(entry) = self.records.get_mut(record) else {
            return false;
        };
        if (0x4c8..0x59c).contains(&within) {
            entry.unknown_4c8[within - 0x4c8] = value;
            true
        } else {
            false
        }
    }

    /// Reads a little-endian signed 32-bit word from the flat profile view.
    pub fn profile_i32(&self, owner_offset: usize) -> i32 {
        let mut bytes = [0u8; 4];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = self.profile_byte(owner_offset + i);
        }
        i32::from_le_bytes(bytes)
    }

    pub fn set_profile_i32(&mut self, owner_offset: usize, value: i32) -> bool {
        for (i, b) in value.to_le_bytes().into_iter().enumerate() {
            if !self.set_profile_byte(owner_offset + i, b) {
                return false;
            }
        }
        true
    }

    /// `FrontEndHasAnyClear` (0x42C850): six per-shot Extra clear bytes.
    pub fn frontend_has_any_clear(&self) -> bool {
        (0..6).any(|i| self.profile_byte(PROFILE_EXTRA_SHOT_CLEARS + i) != 0)
    }

    /// Per-shot Extra unlock byte (`profile[0x1d888 + shot]`).
    pub fn frontend_extra_shot_cleared(&self, shot: usize) -> bool {
        shot < 6 && self.profile_byte(PROFILE_EXTRA_SHOT_CLEARS + shot) != 0
    }

    /// `FrontEndPracticeShotView::stages[difficulty][stage].available`.
    pub fn frontend_practice_stage_available(
        &self,
        character: usize,
        shot_type: usize,
        difficulty: usize,
        stage: usize,
    ) -> bool {
        if character >= 2 || shot_type >= 3 || difficulty >= 5 || stage >= 6 {
            return false;
        }
        let shot = character * 3 + shot_type;
        let offset = shot * RECORD_SIZE
            + PROFILE_PRACTICE_STAGES
            + (difficulty * 6 + stage) * 8
            + 5;
        self.profile_byte(offset) != 0
    }

    /// `FrontEndUnlockPracticeRecords` (0x42C8C0): marks all ending-used
    /// flags and every practice stage record as available.
    pub fn frontend_unlock_practice_records(&mut self) {
        for entry in 0..16 {
            self.set_profile_byte(PROFILE_SEEN_ENDINGS + entry, 1);
        }
        for group in 0..6 {
            for difficulty in 0..4 {
                for stage in 0..6 {
                    let offset = PROFILE_PRACTICE_STAGES
                        + group * RECORD_SIZE
                        + (difficulty * 6 + stage) * 8
                        + 5;
                    self.set_profile_byte(offset, 1);
                }
            }
        }
    }

    /// `GameFinalizeStatistics42B1E0`: serializes the current state to a
    /// complete `scoreth10.dat` image.
    pub fn save(&mut self) -> Result<Vec<u8>> {
        let mut payload = Vec::new();
        for (index, record) in self.records.iter_mut().enumerate() {
            if record.magic != MAGIC_RECORD {
                continue;
            }
            record.record_index = index as u32;
            record.checksum = record.compute_checksum();
            payload.extend_from_slice(&record.to_bytes());
        }
        self.tail.checksum = self.tail.compute_checksum();
        payload.extend_from_slice(&self.tail.to_bytes());
        self.header.uncompressed_size = payload.len() as i32;
        let mut compressed = lzss::compress(&payload);
        let compressed_len = compressed.len();
        encrypt(
            &mut compressed,
            cipher(
                DATA_CIPHER.0,
                DATA_CIPHER.1,
                DATA_CIPHER.2,
                compressed_len,
            ),
        )?;
        self.header.compressed_size = compressed.len() as i32;
        self.header.file_size = (compressed.len() + HEADER_SIZE) as u32;
        self.header.magic = MAGIC_TH10;
        self.header.format_version = FORMAT_VERSION;
        let mut out = Vec::with_capacity(HEADER_SIZE + compressed.len());
        out.extend_from_slice(&self.header.to_bytes());
        out.extend_from_slice(&compressed);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_target_layout() {
        let mut rng = Rng::default();
        let stats = Statistics::new(&mut rng);
        assert_eq!(stats.records.len(), 7);
        assert_eq!(stats.records[0].magic, MAGIC_RECORD);
        assert_eq!(stats.records[0].unknown_08, RECORD_SIZE as u32);
        assert_eq!(stats.records[0].rank_scores[0][0].score, 1_000_000);
        assert_eq!(stats.records[0].rank_scores[0][9].score, 100_000);
        assert_eq!(&stats.records[0].rank_scores[3][4].player_name[..8], b"--------");
        assert_eq!(stats.records[0].spell_history.len(), 110);
        assert_eq!(stats.records[0].spell_history[0].difficulty, 2);
        assert_eq!(stats.records[0].spell_history[97].difficulty, 4);
        assert_eq!(stats.tail.magic, MAGIC_TAIL);
        assert_eq!(stats.tail.initial_text(), b"        ");
    }

    #[test]
    fn save_and_load_roundtrip() {
        let mut rng = Rng::default();
        let mut stats = Statistics::new(&mut rng);
        stats.records[3].session_starts = 42;
        stats.records[3].active_frames = 9001;
        stats.records[3].spell_history[5].captures = 7;
        stats.records[3].spell_history[5].attempts = 9;
        let bytes = stats.save().expect("unexpected unwrap");
        let mut rng2 = Rng::default();
        let loaded = Statistics::load_from(&mut rng2, Some(&bytes));
        assert_eq!(loaded.header.magic, MAGIC_TH10);
        assert_eq!(loaded.header.format_version, FORMAT_VERSION);
        assert_eq!(loaded.records[3].session_starts, 42);
        assert_eq!(loaded.records[3].active_frames, 9001);
        assert_eq!(loaded.records[3].spell_history[5].captures, 7);
        assert_eq!(loaded.records[3].spell_history[5].attempts, 9);
        assert_eq!(loaded.tail, stats.tail);
    }

    #[test]
    fn frontend_profile_helpers_roundtrip() {
        let mut rng = Rng::default();
        let mut stats = Statistics::new(&mut rng);
        assert!(!stats.frontend_has_any_clear());
        assert!(!stats.frontend_practice_stage_available(0, 0, 0, 0));
        stats.frontend_unlock_practice_records();
        assert!(stats.frontend_has_any_clear());
        assert!(stats.frontend_extra_shot_cleared(5));
        for group in 0..6 {
            for difficulty in 0..4 {
                for stage in 0..6 {
                    let c = group / 3;
                    let s = group % 3;
                    assert!(stats.frontend_practice_stage_available(c, s, difficulty, stage));
                }
            }
        }
        let bytes = stats.save().expect("unexpected unwrap");
        let mut rng2 = Rng::default();
        let loaded = Statistics::load_from(&mut rng2, Some(&bytes));
        assert!(loaded.frontend_has_any_clear());
        assert!(loaded.frontend_practice_stage_available(1, 2, 2, 3));
    }

    #[test]
    fn bad_file_falls_back_to_default_header() {
        let mut rng = Rng::default();
        let mut stats = Statistics::load_from(&mut rng, Some(b"not a score file"));
        assert_eq!(stats.header.magic, MAGIC_TH10);
        assert_eq!(stats.header.format_version, FORMAT_VERSION);
        assert_eq!(stats.header.unknown_00c, DEFAULT_UNKNOWN_0C);
        assert!(stats.save().is_ok());
    }
    #[test]
    fn spell_history_attempt_and_capture_updates_selected_and_combined() {
        let mut rng = Rng::default();
        let mut stats = Statistics::new(&mut rng);
        stats.note_spell_attempt(2, 5, b"Test Spell");
        assert_eq!(stats.records[2].spell_history[5].attempts, 1);
        assert_eq!(stats.records[6].spell_history[5].attempts, 1);
        assert_eq!(
            &stats.records[2].spell_history[5].name[..10],
            b"Test Spell"
        );
        stats.note_spell_capture(2, 5);
        assert_eq!(stats.records[2].spell_history[5].captures, 1);
        assert_eq!(stats.records[6].spell_history[5].captures, 1);
        // Out-of-range ids are ignored.
        stats.note_spell_capture(2, 200);
    }

}
