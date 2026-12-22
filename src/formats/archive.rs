//! TH10 `th10.dat` archive (`PbgArchive`, magic `THA1` / 0x31414854).
//!
//! The archive is a single file with an encrypted 16-byte header, an encrypted
//! and LZSS-compressed file table at the end, and per-entry data blocks.
//! Every entry is decrypted with one of eight profiles selected by the sum of
//! the entry filename bytes modulo eight, then LZSS-decompressed unless the
//! stored and decompressed sizes match.

use crate::formats::crypt::{Cipher, cipher, decrypt};
use crate::formats::lzss;
use crate::formats::reader::u32_at;

pub const MAGIC: u32 = 0x3141_4854; // "THA1" little endian
pub const HEADER_SIZE: usize = 0x10;
pub const TABLE_DECOMPRESSED_BIAS: u32 = 123_456_789;
pub const TABLE_COMPRESSED_BIAS: u32 = 987_654_321;
pub const ENTRY_COUNT_BIAS: u32 = 135_792_468;

const HEADER_CIPHER: Cipher = cipher(0x1b, 0x37, 0x10, 0x10);

/// `g_PbgDecryptProfiles` (TH10 .rdata): xor key, xor increment, chunk
/// size, byte limit. Indexed by filename byte sum mod 8.
pub const DECRYPT_PROFILES: [Cipher; 8] = [
    cipher(0x1b, 0x37, 0x40, 0x2800),
    cipher(0x51, 0xe9, 0x40, 0x3000),
    cipher(0xc1, 0x51, 0x80, 0x3200),
    cipher(0x03, 0x19, 0x400, 0x7800),
    cipher(0xab, 0xcd, 0x200, 0x2800),
    cipher(0x12, 0x34, 0x80, 0x3200),
    cipher(0x35, 0x97, 0x80, 0x2800),
    cipher(0x99, 0x37, 0x400, 0x2000),
];

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("not a TH10 THA1 archive")]
    BadMagic,
    #[error("archive header out of bounds")]
    Header,
    #[error("bad archive file table")]
    BadTable,
    #[error("archive entry {0:?} not found")]
    NotFound(String),
    #[error("archive entry {0:?} out of bounds")]
    OutOfBounds(String),
    #[error("archive compression: {0}")]
    Lzss(#[from] lzss::LzssError),
    #[error("archive cipher: {0}")]
    Crypt(#[from] crate::formats::crypt::CryptError),
}

pub type Result<T> = std::result::Result<T, ArchiveError>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub data_offset: u32,
    pub decompressed_size: u32,
    pub metadata: u32,
}

#[derive(Clone, Debug)]
pub struct Archive {
    raw: Vec<u8>,
    entries: Vec<Entry>,
    table_offset: u32,
}

impl Archive {
    /// Parses an archive already loaded into memory.
    pub fn parse(raw: Vec<u8>) -> Result<Self> {
        if raw.len() < HEADER_SIZE {
            return Err(ArchiveError::Header);
        }
        let mut header = [0u8; HEADER_SIZE];
        header.copy_from_slice(&raw[..HEADER_SIZE]);
        decrypt(&mut header, HEADER_CIPHER)?;
        let magic = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        if magic != MAGIC {
            return Err(ArchiveError::BadMagic);
        }
        let table_decompressed = u32::from_le_bytes([header[4], header[5], header[6], header[7]])
            .wrapping_sub(TABLE_DECOMPRESSED_BIAS);
        let table_compressed = u32::from_le_bytes([header[8], header[9], header[10], header[11]])
            .wrapping_sub(TABLE_COMPRESSED_BIAS);
        let entry_count = u32::from_le_bytes([header[12], header[13], header[14], header[15]])
            .wrapping_sub(ENTRY_COUNT_BIAS);

        let archive_size = raw.len() as u32;
        let table_offset = archive_size.wrapping_sub(table_compressed);
        if table_offset as usize >= raw.len() {
            return Err(ArchiveError::BadTable);
        }
        let table_end = table_offset as usize + table_compressed as usize;
        if table_end > raw.len() {
            return Err(ArchiveError::BadTable);
        }
        let mut table = raw[table_offset as usize..table_end].to_vec();
        let table_len = table.len();
        decrypt(&mut table, cipher(0x3e, 0x9b, 0x80, table_len))?;
        let expanded = lzss::decompress(&table, table_decompressed as usize)?;
        if (entry_count as usize) > 1_000_000 {
            return Err(ArchiveError::BadTable);
        }
        let mut entries = Vec::with_capacity(entry_count as usize + 1);
        let mut cursor = 0usize;
        for _ in 0..entry_count {
            let nul = expanded
                .get(cursor..)
                .and_then(|s| s.iter().position(|&b| b == 0))
                .ok_or(ArchiveError::BadTable)?;
            let name_bytes = &expanded[cursor..cursor + nul];
            let name = super::sjis::decode(name_bytes);
            let raw_len = nul + 1;
            let padded = (raw_len + 3) & !3;
            cursor = cursor
                .checked_add(padded)
                .ok_or(ArchiveError::BadTable)?;
            let data_offset = u32_at(&expanded, cursor).ok_or(ArchiveError::BadTable)?;
            let decompressed_size =
                u32_at(&expanded, cursor + 4).ok_or(ArchiveError::BadTable)?;
            let metadata = u32_at(&expanded, cursor + 8).ok_or(ArchiveError::BadTable)?;
            cursor = cursor.checked_add(12).ok_or(ArchiveError::BadTable)?;
            entries.push(Entry {
                name,
                data_offset,
                decompressed_size,
                metadata,
            });
        }
        entries.push(Entry {
            name: String::new(),
            data_offset: table_offset,
            decompressed_size: 0,
            metadata: 0,
        });
        Ok(Self {
            raw,
            entries,
            table_offset,
        })
    }

    pub fn table_offset(&self) -> u32 {
        self.table_offset
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries[..self.entries.len().saturating_sub(1)]
    }

    pub fn find(&self, filename: &str) -> Option<&Entry> {
        self.entries()
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(filename))
    }

    pub fn contains(&self, filename: &str) -> bool {
        self.find(filename).is_some()
    }

    pub fn entry_size(&self, filename: &str) -> u32 {
        self.find(filename).map_or(0, |e| e.decompressed_size)
    }

    /// Reads, decrypts and decompresses one entry.
    pub fn read(&self, filename: &str) -> Result<Vec<u8>> {
        let index = self
            .entries()
            .iter()
            .position(|e| e.name.eq_ignore_ascii_case(filename))
            .ok_or_else(|| ArchiveError::NotFound(filename.to_owned()))?;
        let entry = &self.entries[index];
        let next_offset = self.entries[index + 1].data_offset;
        let compressed_size = next_offset.wrapping_sub(entry.data_offset);
        let start = entry.data_offset as usize;
        let end = start
            .checked_add(compressed_size as usize)
            .ok_or_else(|| ArchiveError::OutOfBounds(entry.name.clone()))?;
        let mut data = self
            .raw
            .get(start..end)
            .ok_or_else(|| ArchiveError::OutOfBounds(entry.name.clone()))?
            .to_vec();
        let mut checksum = 0u8;
        for &b in entry.name.as_bytes() {
            checksum = checksum.wrapping_add(b);
        }
        let profile = DECRYPT_PROFILES[(checksum % 8) as usize];
        decrypt(
            &mut data,
            cipher(profile.key, profile.step, profile.block, profile.limit),
        )?;
        if compressed_size != entry.decompressed_size {
            Ok(lzss::decompress(&data, entry.decompressed_size as usize)?)
        } else {
            Ok(data)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::crypt::encrypt;

    fn build_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let offsets: Vec<u32> = Vec::new();
        // Pre-compute data offsets after we know the table size; two-pass build.
        let mut compressed_entries: Vec<Vec<u8>> = Vec::new();
        let mut meta_sizes: Vec<(u32, u32, u32)> = Vec::new();
        for &(name, data) in files {
            let packed = crate::formats::lzss::compress(data);
            let mut stored = if packed.len() < data.len() {
                packed.clone()
            } else {
                data.to_vec()
            };
            let mut checksum = 0u8;
            for &b in name.as_bytes() {
                checksum = checksum.wrapping_add(b);
            }
            let p = DECRYPT_PROFILES[(checksum % 8) as usize];
            encrypt(&mut stored, p).expect("unexpected unwrap");
            meta_sizes.push((data.len() as u32, 1, 0));
            compressed_entries.push(stored);
        }
        // Build table to determine compressed size.
        let mut body = Vec::new();
        for (i, &(name, _)) in files.iter().enumerate() {
            let _ = i;
            let entry = &mut body;
            entry.extend_from_slice(name.as_bytes());
            entry.push(0);
            while entry.len() % 4 != 0 {
                entry.push(0);
            }
            entry.extend_from_slice(&0u32.to_le_bytes()); // placeholder offset
            entry.extend_from_slice(&meta_sizes[i].0.to_le_bytes());
            entry.extend_from_slice(&meta_sizes[i].1.to_le_bytes());
        }
        // Data area starts after header and grows to table_offset.
        let mut raw = vec![0u8; HEADER_SIZE];
        let mut data_offsets = Vec::new();
        for stored in &compressed_entries {
            data_offsets.push(raw.len() as u32);
            raw.extend_from_slice(stored);
        }
        let table_offset = raw.len() as u32;
        // Fix offsets in the table body.
        let mut cursor = 0usize;
        for &offset in &data_offsets {
            let nul = body[cursor..].iter().position(|&b| b == 0).expect("unexpected unwrap");
            cursor += (nul + 1 + 3) & !3;
            body[cursor..cursor + 4].copy_from_slice(&offset.to_le_bytes());
            cursor += 12;
        }
        let mut table = crate::formats::lzss::compress(&body);
        let table_len = table.len();
        encrypt(&mut table, cipher(0x3e, 0x9b, 0x80, table_len)).expect("unexpected unwrap");
        raw.extend_from_slice(&table);
        let mut header = [0u8; HEADER_SIZE];
        header[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        header[4..8].copy_from_slice(&((body.len() as u32).wrapping_add(TABLE_DECOMPRESSED_BIAS)).to_le_bytes());
        header[8..12].copy_from_slice(&((table.len() as u32).wrapping_add(TABLE_COMPRESSED_BIAS)).to_le_bytes());
        header[12..16].copy_from_slice(&((files.len() as u32).wrapping_add(ENTRY_COUNT_BIAS)).to_le_bytes());
        encrypt(&mut header, HEADER_CIPHER).expect("unexpected unwrap");
        raw[..HEADER_SIZE].copy_from_slice(&header);
        let _ = offsets;
        let _ = table_offset;
        raw
    }

    #[test]
    fn parse_and_read_entries() {
        let data_a = b"hello th10 archive!".repeat(20);
        let data_b = b"short".to_vec();
        let raw = build_archive(&[("dir/test.txt", &data_a), ("foo.bin", &data_b)]);
        let archive = Archive::parse(raw).expect("unexpected unwrap");
        assert_eq!(archive.entries().len(), 2);
        assert!(archive.contains("DIR/TEST.TXT"));
        assert_eq!(archive.read("dir/test.txt").expect("unexpected unwrap"), data_a);
        assert_eq!(archive.read("foo.bin").expect("unexpected unwrap"), data_b);
        assert!(matches!(archive.read("missing"), Err(ArchiveError::NotFound(_))));
    }

    #[test]
    fn rejects_bad_magic() {
        assert!(matches!(Archive::parse(vec![0; 32]), Err(ArchiveError::BadMagic)));
        assert!(matches!(Archive::parse(vec![0; 4]), Err(ArchiveError::Header)));
    }
}
