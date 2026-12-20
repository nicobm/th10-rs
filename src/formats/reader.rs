//! Safe little-endian byte reader shared by all TH10 format parsers.

#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
#[error("truncated input: need {need} bytes at offset {at:#x}")]
pub struct Truncated {
    pub at: usize,
    pub need: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub const fn at(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    pub const fn pos(&self) -> usize {
        self.pos
    }

    pub const fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn seek(&mut self, pos: usize) -> &mut Self {
        self.pos = pos;
        self
    }

    pub fn skip(&mut self, n: usize) -> Result<(), Truncated> {
        let next = self.pos.checked_add(n).ok_or(Truncated {
            at: self.pos,
            need: n,
        })?;
        if next > self.data.len() {
            return Err(Truncated {
                at: self.pos,
                need: n,
            });
        }
        self.pos = next;
        Ok(())
    }

    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8], Truncated> {
        let end = self.pos.checked_add(n).ok_or(Truncated {
            at: self.pos,
            need: n,
        })?;
        let out = self.data.get(self.pos..end).ok_or(Truncated {
            at: self.pos,
            need: n,
        })?;
        self.pos = end;
        Ok(out)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], Truncated> {
        let b = self.bytes(N)?;
        Ok(b.try_into().map_err(|_| Truncated {
            at: self.pos - N,
            need: N,
        })?)
    }

    pub fn u8(&mut self) -> Result<u8, Truncated> {
        Ok(self.bytes(1)?[0])
    }

    pub fn i8(&mut self) -> Result<i8, Truncated> {
        Ok(self.u8()? as i8)
    }

    pub fn u16(&mut self) -> Result<u16, Truncated> {
        Ok(u16::from_le_bytes(self.array::<2>()?))
    }

    pub fn i16(&mut self) -> Result<i16, Truncated> {
        Ok(i16::from_le_bytes(self.array::<2>()?))
    }

    pub fn u32(&mut self) -> Result<u32, Truncated> {
        Ok(u32::from_le_bytes(self.array::<4>()?))
    }

    pub fn i32(&mut self) -> Result<i32, Truncated> {
        Ok(i32::from_le_bytes(self.array::<4>()?))
    }

    pub fn f32(&mut self) -> Result<f32, Truncated> {
        Ok(f32::from_bits(self.u32()?))
    }

    pub fn cstr(&mut self, max: usize) -> Result<&'a [u8], Truncated> {
        let slice = self
            .data
            .get(self.pos..self.pos.saturating_add(max))
            .or_else(|| self.data.get(self.pos..))
            .ok_or(Truncated {
                at: self.pos,
                need: 1,
            })?;
        let len = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        self.pos += len;
        if self.pos < self.data.len() && self.data[self.pos] == 0 {
            self.pos += 1;
        }
        Ok(&slice[..len])
    }
}

pub fn u16_at(data: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(off..off + 2)?.try_into().ok()?))
}

pub fn u32_at(data: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(off..off + 4)?.try_into().ok()?))
}

pub fn i32_at(data: &[u8], off: usize) -> Option<i32> {
    Some(i32::from_le_bytes(data.get(off..off + 4)?.try_into().ok()?))
}

pub fn f32_at(data: &[u8], off: usize) -> Option<f32> {
    u32_at(data, off).map(f32::from_bits)
}

pub fn put_u16(dst: &mut [u8], off: usize, v: u16) {
    dst[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

pub fn put_u32(dst: &mut [u8], off: usize, v: u32) {
    dst[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn put_i32(dst: &mut [u8], off: usize, v: i32) {
    dst[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn put_f32(dst: &mut [u8], off: usize, v: f32) {
    put_u32(dst, off, v.to_bits());
}
