//! Pure-Rust parsers and writers for the TH10 on-disk formats.
//!
//! No filesystem I/O or `unsafe` lives here; every module works on byte
//! slices and returns typed errors.

pub mod anm;
pub mod archive;
pub mod cfg;
pub mod crypt;
pub mod ecl;
pub mod img;
pub mod lzss;
pub mod reader;
pub mod replay;
pub mod score;
pub mod sht;
pub mod sjis;
pub mod std;
pub mod thbgm;
