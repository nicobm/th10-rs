//! Shift-JIS (cp932) game text kept as bytes.

use std::fmt;
use std::ops::Deref;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SjisStr<'a>(pub &'a [u8]);

#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub struct SjisString(pub Vec<u8>);

pub fn decode(bytes: &[u8]) -> String {
    encoding_rs::SHIFT_JIS.decode(bytes).0.into_owned()
}

pub fn encode(s: &str) -> SjisString {
    let (b, _, _) = encoding_rs::SHIFT_JIS.encode(s);
    SjisString(b.into_owned())
}

impl<'a> SjisStr<'a> {
    pub const fn as_bytes(&self) -> &'a [u8] {
        self.0
    }

    pub fn decode(&self) -> String {
        decode(self.0)
    }

    pub fn to_owned(&self) -> SjisString {
        SjisString(self.0.to_vec())
    }
}

impl SjisString {
    pub fn push_str(&mut self, s: &str) {
        self.0.extend_from_slice(&encode(s).0);
    }

    pub fn decode(&self) -> String {
        decode(&self.0)
    }
}

impl Deref for SjisString {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Debug for SjisStr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SjisStr({:?})", self.decode())
    }
}

impl fmt::Display for SjisStr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.decode())
    }
}

impl fmt::Debug for SjisString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SjisString({:?})", self.decode())
    }
}

impl fmt::Display for SjisString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.decode())
    }
}

impl From<&str> for SjisString {
    fn from(value: &str) -> Self {
        encode(value)
    }
}
