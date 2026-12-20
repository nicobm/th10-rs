//! Game data sources: the `th10.dat` archive plus loose files in the game folder.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::formats::archive::Archive;

/// Case-insensitive file lookup in `dir`: exact name first, else scan.
pub fn find_file(dir: &Path, name: &str) -> PathBuf {
    let exact = dir.join(name);
    if exact.exists() {
        return exact;
    }
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map_or(exact, |e| e.path())
}

#[derive(Clone)]
pub struct Source {
    pub dir: PathBuf,
    pub archive: Option<Arc<Archive>>,
}

impl Source {
    pub fn open(dir: PathBuf) -> Self {
        let archive_path = find_file(&dir, "th10.dat");
        let archive = std::fs::read(&archive_path)
            .ok()
            .and_then(|bytes| match Archive::parse(bytes) {
                Ok(a) => Some(Arc::new(a)),
                Err(e) => {
                    log::error!("th10.dat: {e}");
                    None
                }
            });
        Self { dir, archive }
    }

    pub fn from_parts(dir: PathBuf, archive: Option<Archive>) -> Self {
        Self {
            dir,
            archive: archive.map(Arc::new),
        }
    }

    pub fn has_archive(&self) -> bool {
        self.archive.is_some()
    }

    /// Reads a resource through `th10.dat` (case-insensitive) first; if it
    /// is absent there, falls back to a loose file in the game directory.
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        if let Some(archive) = &self.archive
            && archive.contains(name)
        {
            match archive.read(name) {
                Ok(v) => return Some(v),
                Err(e) => log::warn!("{name}: {e}"),
            }
        }
        self.read_disk(name)
    }

    /// Reads only a loose file on disk (`FileSystem::OpenFile` mode 1).
    pub fn read_disk(&self, name: &str) -> Option<Vec<u8>> {
        let path = find_file(&self.dir, name);
        std::fs::read(&path).ok()
    }

    pub fn read_range(&self, name: &str, offset: u64, len: usize) -> Option<Vec<u8>> {
        let path = find_file(&self.dir, name);
        let mut f = std::fs::File::open(&path).ok()?;
        f.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = vec![0u8; len];
        f.read_exact(&mut buf).ok()?;
        Some(buf)
    }

    pub fn file_size(&self, name: &str) -> Option<u64> {
        let path = find_file(&self.dir, name);
        std::fs::metadata(path).ok().map(|m| m.len())
    }

    pub fn path(&self, name: &str) -> PathBuf {
        find_file(&self.dir, name)
    }

    pub fn save(&self, name: &str, bytes: &[u8]) -> bool {
        std::fs::write(self.dir.join(name), bytes).is_ok()
    }
}
