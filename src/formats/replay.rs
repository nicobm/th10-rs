//! TH10 replay format (v1.00a wire version 5, magic `t10r` / 0x72303174).
//!
//! A 0x24-byte header is followed by an LZSS-compressed, twice-encrypted
//! payload: a 0x64-byte `ReplayDataHeader` then up to eight
//! `ReplayStageDataHeader` (0x1c4 bytes) blocks with 6-byte input records and
//! one FPS byte per 30 frames. Optional `USER` blocks follow the compressed
//! payload.

use crate::formats::crypt::{cipher, decrypt, encrypt};
use crate::formats::lzss;
use crate::formats::reader::{Reader, put_u16, put_u32};

pub const HEADER_SIZE: usize = 0x24;
pub const DATA_HEADER_SIZE: usize = 0x64;
pub const STAGE_HEADER_SIZE: usize = 0x1c4;
pub const RECORD_SIZE: usize = 6;
pub const STAGE_COUNT: usize = 8;
pub const MAGIC: u32 = 0x7230_3174; // "t10r"
pub const VERSION: u16 = 5;
pub const GAME_VERSION: u32 = 0x100;
pub const USER_MAGIC: u32 = 0x5245_5355; // "USER"

const ENC1: (u8, u8, usize) = (0x3d, 0x7a, 0x80);
const ENC2: (u8, u8, usize) = (0xaa, 0xe1, 0x400);

#[derive(Debug, thiserror::Error)]
pub enum ReplayError {
    #[error("not a TH10 replay")]
    NotReplay,
    #[error("unsupported replay version {0}")]
    Version(u16),
    #[error("replay header out of bounds")]
    Header,
    #[error("replay payload truncated")]
    Truncated,
    #[error("replay compression: {0}")]
    Lzss(#[from] lzss::LzssError),
    #[error("replay cipher: {0}")]
    Crypt(#[from] crate::formats::crypt::CryptError),
}

pub type Result<T> = std::result::Result<T, ReplayError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileHeader {
    pub magic: u32,
    pub version: u16,
    pub unknown_006: [u8; 6],
    pub user_data_offset: u32,
    pub game_version: u32,
    pub unknown_014: [u8; 8],
    pub compressed_payload_size: u32,
    pub decompressed_payload_size: u32,
}

impl Default for FileHeader {
    fn default() -> Self {
        Self {
            magic: MAGIC,
            version: VERSION,
            unknown_006: [0; 6],
            user_data_offset: 0,
            game_version: GAME_VERSION,
            unknown_014: [0; 8],
            compressed_payload_size: 0,
            decompressed_payload_size: 0,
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
            version: r.u16().ok()?,
            unknown_006: r.array::<6>().ok()?,
            user_data_offset: r.u32().ok()?,
            game_version: r.u32().ok()?,
            unknown_014: r.array::<8>().ok()?,
            compressed_payload_size: r.u32().ok()?,
            decompressed_payload_size: r.u32().ok()?,
        })
    }

    pub fn to_bytes(&self) -> [u8; HEADER_SIZE] {
        let mut b = [0u8; HEADER_SIZE];
        put_u32(&mut b, 0x00, self.magic);
        put_u16(&mut b, 0x04, self.version);
        b[0x06..0x0c].copy_from_slice(&self.unknown_006);
        put_u32(&mut b, 0x0c, self.user_data_offset);
        put_u32(&mut b, 0x10, self.game_version);
        b[0x14..0x1c].copy_from_slice(&self.unknown_014);
        put_u32(&mut b, 0x1c, self.compressed_payload_size);
        put_u32(&mut b, 0x20, self.decompressed_payload_size);
        b
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DataHeader {
    pub replay_name: [u8; 9],
    pub unknown_009: [u8; 3],
    pub timestamp: i32,
    pub score: i32,
    pub runtime_snapshot: [u8; 0x34],
    pub slow_rate: f32,
    pub stage_count: i32,
    pub character: i32,
    pub shot_type: i32,
    pub difficulty: i32,
    pub completion_state: i32,
    pub unknown_060: u32,
}

impl Default for DataHeader {
    fn default() -> Self {
        Self {
            replay_name: [0; 9],
            unknown_009: [0; 3],
            timestamp: 0,
            score: 0,
            runtime_snapshot: [0; 0x34],
            slow_rate: 0.0,
            stage_count: 0,
            character: 0,
            shot_type: 0,
            difficulty: 0,
            completion_state: 0,
            unknown_060: 0,
        }
    }
}

impl DataHeader {
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < DATA_HEADER_SIZE {
            return None;
        }
        let mut r = Reader::new(b);
        Some(Self {
            replay_name: r.array::<9>().ok()?,
            unknown_009: r.array::<3>().ok()?,
            timestamp: r.i32().ok()?,
            score: r.i32().ok()?,
            runtime_snapshot: r.array::<0x34>().ok()?,
            slow_rate: r.f32().ok()?,
            stage_count: r.i32().ok()?,
            character: r.i32().ok()?,
            shot_type: r.i32().ok()?,
            difficulty: r.i32().ok()?,
            completion_state: r.i32().ok()?,
            unknown_060: r.u32().ok()?,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(DATA_HEADER_SIZE);
        b.extend_from_slice(&self.replay_name);
        b.extend_from_slice(&self.unknown_009);
        b.extend_from_slice(&self.timestamp.to_le_bytes());
        b.extend_from_slice(&self.score.to_le_bytes());
        b.extend_from_slice(&self.runtime_snapshot);
        b.extend_from_slice(&self.slow_rate.to_le_bytes());
        b.extend_from_slice(&self.stage_count.to_le_bytes());
        b.extend_from_slice(&self.character.to_le_bytes());
        b.extend_from_slice(&self.shot_type.to_le_bytes());
        b.extend_from_slice(&self.difficulty.to_le_bytes());
        b.extend_from_slice(&self.completion_state.to_le_bytes());
        b.extend_from_slice(&self.unknown_060.to_le_bytes());
        debug_assert_eq!(b.len(), DATA_HEADER_SIZE);
        b
    }

    pub fn name_string(&self) -> String {
        let len = self
            .replay_name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.replay_name.len());
        crate::formats::sjis::decode(&self.replay_name[..len])
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimePair {
    pub first: u32,
    pub second: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageHeader {
    pub stage_index: i16,
    pub seed: u16,
    pub record_count: i32,
    pub payload_size: i32,
    pub score: u32,
    pub power: u16,
    pub unknown_012: u16,
    pub faith: u32,
    pub timer: u32,
    pub unknown_01c: u32,
    pub rank: u32,
    pub unknown_024: u32,
    pub unknown_028: u32,
    pub runtime_snapshot: [u8; 0x108],
    pub runtime_pairs: [[RuntimePair; 4]; 4],
    pub unknown_1b4: u32,
    pub unknown_1b8: u32,
    pub unknown_1bc: u32,
    pub flags_1c0: u32,
}

impl Default for StageHeader {
    fn default() -> Self {
        Self {
            stage_index: 0,
            seed: 0,
            record_count: 0,
            payload_size: 0,
            score: 0,
            power: 0,
            unknown_012: 0,
            faith: 0,
            timer: 0,
            unknown_01c: 0,
            rank: 0,
            unknown_024: 0,
            unknown_028: 0,
            runtime_snapshot: [0; 0x108],
            runtime_pairs: [[RuntimePair::default(); 4]; 4],
            unknown_1b4: 0,
            unknown_1b8: 0,
            unknown_1bc: 0,
            flags_1c0: 0,
        }
    }
}

impl StageHeader {
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < STAGE_HEADER_SIZE {
            return None;
        }
        let mut r = Reader::new(b);
        let stage_index = r.i16().ok()?;
        let seed = r.u16().ok()?;
        let record_count = r.i32().ok()?;
        let payload_size = r.i32().ok()?;
        let score = r.u32().ok()?;
        let power = r.u16().ok()?;
        let unknown_012 = r.u16().ok()?;
        let faith = r.u32().ok()?;
        let timer = r.u32().ok()?;
        let unknown_01c = r.u32().ok()?;
        let rank = r.u32().ok()?;
        let unknown_024 = r.u32().ok()?;
        let unknown_028 = r.u32().ok()?;
        let runtime_snapshot = r.array::<0x108>().ok()?;
        let mut runtime_pairs = [[RuntimePair::default(); 4]; 4];
        for group in &mut runtime_pairs {
            for pair in group.iter_mut() {
                pair.first = r.u32().ok()?;
                pair.second = r.u32().ok()?;
            }
        }
        let unknown_1b4 = r.u32().ok()?;
        let unknown_1b8 = r.u32().ok()?;
        let unknown_1bc = r.u32().ok()?;
        let flags_1c0 = r.u32().ok()?;
        Some(Self {
            stage_index,
            seed,
            record_count,
            payload_size,
            score,
            power,
            unknown_012,
            faith,
            timer,
            unknown_01c,
            rank,
            unknown_024,
            unknown_028,
            runtime_snapshot,
            runtime_pairs,
            unknown_1b4,
            unknown_1b8,
            unknown_1bc,
            flags_1c0,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(STAGE_HEADER_SIZE);
        b.extend_from_slice(&self.stage_index.to_le_bytes());
        b.extend_from_slice(&self.seed.to_le_bytes());
        b.extend_from_slice(&self.record_count.to_le_bytes());
        b.extend_from_slice(&self.payload_size.to_le_bytes());
        b.extend_from_slice(&self.score.to_le_bytes());
        b.extend_from_slice(&self.power.to_le_bytes());
        b.extend_from_slice(&self.unknown_012.to_le_bytes());
        b.extend_from_slice(&self.faith.to_le_bytes());
        b.extend_from_slice(&self.timer.to_le_bytes());
        b.extend_from_slice(&self.unknown_01c.to_le_bytes());
        b.extend_from_slice(&self.rank.to_le_bytes());
        b.extend_from_slice(&self.unknown_024.to_le_bytes());
        b.extend_from_slice(&self.unknown_028.to_le_bytes());
        b.extend_from_slice(&self.runtime_snapshot);
        for group in &self.runtime_pairs {
            for pair in group {
                b.extend_from_slice(&pair.first.to_le_bytes());
                b.extend_from_slice(&pair.second.to_le_bytes());
            }
        }
        b.extend_from_slice(&self.unknown_1b4.to_le_bytes());
        b.extend_from_slice(&self.unknown_1b8.to_le_bytes());
        b.extend_from_slice(&self.unknown_1bc.to_le_bytes());
        b.extend_from_slice(&self.flags_1c0.to_le_bytes());
        debug_assert_eq!(b.len(), STAGE_HEADER_SIZE);
        b
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub input: u16,
    pub auxiliary_input: u16,
    pub input_flags: u16,
}

impl Record {
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < RECORD_SIZE {
            return None;
        }
        Some(Self {
            input: u16::from_le_bytes([b[0], b[1]]),
            auxiliary_input: u16::from_le_bytes([b[2], b[3]]),
            input_flags: u16::from_le_bytes([b[4], b[5]]),
        })
    }

    pub fn to_bytes(self) -> [u8; RECORD_SIZE] {
        let mut b = [0u8; RECORD_SIZE];
        b[0..2].copy_from_slice(&self.input.to_le_bytes());
        b[2..4].copy_from_slice(&self.auxiliary_input.to_le_bytes());
        b[4..6].copy_from_slice(&self.input_flags.to_le_bytes());
        b
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stage {
    pub header: StageHeader,
    pub records: Vec<Record>,
    pub fps: Vec<u8>,
}

impl Stage {
    pub fn to_payload(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.records.len() * RECORD_SIZE + self.fps.len());
        for r in &self.records {
            out.extend_from_slice(&r.to_bytes());
        }
        out.extend_from_slice(&self.fps);
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Replay {
    pub header: FileHeader,
    pub data: DataHeader,
    pub stages: Vec<Stage>,
    pub user_blocks: Vec<Vec<u8>>,
}

impl Replay {
    /// Parses a `.rpy` file (`ReplayManager::LoadReplay` 0x42A650 plus the
    /// original stage-header walker).
    pub fn parse(raw: &[u8]) -> Result<Self> {
        let header = FileHeader::from_bytes(raw).ok_or(ReplayError::Header)?;
        if header.magic != MAGIC {
            return Err(ReplayError::NotReplay);
        }
        if header.version != VERSION {
            return Err(ReplayError::Version(header.version));
        }
        let compressed_size = header.compressed_payload_size as usize;
        let mut compressed = raw
            .get(HEADER_SIZE..HEADER_SIZE + compressed_size)
            .ok_or(ReplayError::Truncated)?
            .to_vec();
        // Save encrypts ENC1 then ENC2; load decrypts ENC2 then ENC1.
        decrypt(
            &mut compressed,
            cipher(ENC2.0, ENC2.1, ENC2.2, compressed_size),
        )?;
        decrypt(
            &mut compressed,
            cipher(ENC1.0, ENC1.1, ENC1.2, compressed_size),
        )?;
        let decompressed_size = header.decompressed_payload_size as usize;
        let payload = lzss::decompress(&compressed, decompressed_size)?;
        let data = DataHeader::from_bytes(&payload).ok_or(ReplayError::Truncated)?;
        let count = if data.stage_count >= 8 {
            6
        } else {
            data.stage_count.max(0)
        };
        let mut cursor = DATA_HEADER_SIZE;
        let mut stages = Vec::new();
        for _ in 0..count {
            let header = StageHeader::from_bytes(
                payload.get(cursor..).ok_or(ReplayError::Truncated)?,
            )
            .ok_or(ReplayError::Truncated)?;
            cursor += STAGE_HEADER_SIZE;
            let payload_size = header.payload_size.max(0) as usize;
            let stage_payload = payload
                .get(cursor..cursor + payload_size)
                .ok_or(ReplayError::Truncated)?;
            let record_count = header.record_count.max(0) as usize;
            let record_bytes = record_count
                .checked_mul(RECORD_SIZE)
                .ok_or(ReplayError::Truncated)?;
            if record_bytes > stage_payload.len() {
                return Err(ReplayError::Truncated);
            }
            let records = stage_payload[..record_bytes]
                .as_chunks::<RECORD_SIZE>()
                .0
                .iter()
                .filter_map(|b| Record::from_bytes(b))
                .collect();
            let fps = stage_payload[record_bytes..].to_vec();
            stages.push(Stage {
                header,
                records,
                fps,
            });
            cursor += payload_size;
        }
        let mut user_blocks = Vec::new();
        if header.user_data_offset as usize >= HEADER_SIZE
            && (header.user_data_offset as usize) <= raw.len()
        {
            let mut u = header.user_data_offset as usize;
            while u + 0x0c <= raw.len() {
                let magic = u32::from_le_bytes([raw[u], raw[u + 1], raw[u + 2], raw[u + 3]]);
                let size = i32::from_le_bytes([
                    raw[u + 4],
                    raw[u + 5],
                    raw[u + 6],
                    raw[u + 7],
                ]);
                if magic != USER_MAGIC || size < 0x0c {
                    break;
                }
                let size = size as usize;
                if u + size > raw.len() {
                    break;
                }
                user_blocks.push(raw[u + 0x0c..u + size].to_vec());
                u += size;
            }
        }
        Ok(Self {
            header,
            data,
            stages,
            user_blocks,
        })
    }

    /// Serializes the replay exactly like `ReplayManager::SaveReplay`
    /// (`unknown_014`, name padding and scores preserved in the headers).
    pub fn save(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::new();
        let mut data = self.data.clone();
        data.stage_count = self.stages.len() as i32;
        payload.extend_from_slice(&data.to_bytes());
        for stage in &self.stages {
            let stage_payload = stage.to_payload();
            let mut sh = stage.header.clone();
            sh.record_count = stage.records.len() as i32;
            sh.payload_size = stage_payload.len() as i32;
            payload.extend_from_slice(&sh.to_bytes());
            payload.extend_from_slice(&stage_payload);
        }
        let mut compressed = lzss::compress(&payload);
        let compressed_len = compressed.len();
        encrypt(
            &mut compressed,
            cipher(ENC1.0, ENC1.1, ENC1.2, compressed_len),
        )?;
        encrypt(
            &mut compressed,
            cipher(ENC2.0, ENC2.1, ENC2.2, compressed_len),
        )?;
        let mut header = self.header;
        header.magic = MAGIC;
        header.version = VERSION;
        header.compressed_payload_size = compressed.len() as u32;
        header.decompressed_payload_size = payload.len() as u32;
        header.user_data_offset = (HEADER_SIZE + compressed.len()) as u32;
        let mut out = Vec::with_capacity(HEADER_SIZE + compressed.len());
        out.extend_from_slice(&header.to_bytes());
        out.extend_from_slice(&compressed);
        Ok(out)
    }
}

pub fn new_record_replay(name: &str, character: i32, shot_type: i32, difficulty: i32) -> Replay {
    let mut data = DataHeader::default();
    let bytes = crate::formats::sjis::encode(name);
    let n = bytes.len().min(8);
    data.replay_name[..n].copy_from_slice(&bytes[..n]);
    for b in &mut data.replay_name[n..8] {
        *b = b' ';
    }
    data.character = character;
    data.shot_type = shot_type;
    data.difficulty = difficulty;
    Replay {
        header: FileHeader::default(),
        data,
        stages: Vec::new(),
        user_blocks: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_header_size_and_roundtrip() {
        let header = StageHeader {
            stage_index: 3,
            seed: 0xbeef,
            record_count: 120,
            payload_size: 725,
            score: 123456,
            power: 42,
            faith: 70000,
            timer: 99,
            ..StageHeader::default()
        };
        let bytes = header.to_bytes();
        assert_eq!(bytes.len(), STAGE_HEADER_SIZE);
        assert_eq!(StageHeader::from_bytes(&bytes), Some(header));
    }

    #[test]
    fn replay_save_parse_roundtrip() {
        let mut replay = new_record_replay("TEST", 0, 1, 2);
        let mut stage = StageHeader {
            stage_index: 0,
            seed: 0x1234,
            score: 1000,
            ..StageHeader::default()
        };
        let records = vec![
            Record {
                input: 0x0001,
                auxiliary_input: 0,
                input_flags: 0,
            },
            Record {
                input: 0x0000,
                auxiliary_input: 0x10,
                input_flags: 0x20,
            },
        ];
        let fps = vec![60u8, 59, 58];
        stage.record_count = records.len() as i32;
        stage.payload_size = (records.len() * 6 + fps.len()) as i32;
        replay.stages.push(Stage {
            header: stage,
            records,
            fps,
        });
        let bytes = replay.save().expect("unexpected unwrap");
        let parsed = Replay::parse(&bytes).expect("unexpected unwrap");
        assert_eq!(parsed.data.name_string(), "TEST    ");
        assert_eq!(parsed.stages.len(), 1);
        assert_eq!(parsed.stages[0].records.len(), 2);
        assert_eq!(parsed.stages[0].records[1].auxiliary_input, 0x10);
        assert_eq!(parsed.stages[0].fps, vec![60, 59, 58]);
        assert_eq!(parsed.stages[0].header.seed, 0x1234);
    }

    #[test]
    fn rejects_non_replay() {
        assert!(matches!(Replay::parse(&[0; 64]), Err(ReplayError::NotReplay)));
    }
}
