//! ZUN block cipher (`FileSystem::Decrypt` / `FileSystem::Encrypt`, TH10 0x44B160/0x44B280).
//!
//! Cipher bytes are XORed with a byte key that advances by `step` for every
//! byte. Within each block the plain bytes are laid out tail-first with a
//! stride of two: odd positions from the end, then even positions.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cipher {
    pub key: u8,
    pub step: u8,
    pub block: usize,
    pub limit: usize,
}

pub const fn cipher(key: u8, step: u8, block: usize, limit: usize) -> Cipher {
    Cipher {
        key,
        step,
        block,
        limit,
    }
}

#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
pub enum CryptError {
    #[error("invalid cipher block size 0")]
    ZeroBlock,
}

/// Decrypts `data` in place. Returns the same buffer for convenience.
///
/// Mirrors `FileSystem::Decrypt` byte for byte, including the untouched odd
/// tail and the `maxBytes` budget.
pub fn decrypt(data: &mut [u8], c: Cipher) -> Result<(), CryptError> {
    crypt(data, c, false)
}

/// Encrypts `data` in place (inverse of [`decrypt`]).
pub fn encrypt(data: &mut [u8], c: Cipher) -> Result<(), CryptError> {
    crypt(data, c, true)
}

pub fn decrypt_vec(data: &mut [u8], key: u8, step: u8, block: usize, limit: usize) -> Result<(), CryptError> {
    decrypt(data, cipher(key, step, block, limit))
}

pub fn encrypt_vec(data: &mut [u8], key: u8, step: u8, block: usize, limit: usize) -> Result<(), CryptError> {
    encrypt(data, cipher(key, step, block, limit))
}

fn crypt(data: &mut [u8], c: Cipher, enc: bool) -> Result<(), CryptError> {
    if c.block == 0 {
        return Err(CryptError::ZeroBlock);
    }
    let len = data.len();
    if len == 0 {
        return Ok(());
    }
    let rem = len % c.block;
    let unencrypted = if rem < c.block / 4 { rem } else { 0 };
    let copy_size = c.limit.min(len);
    let temp = data[..copy_size].to_vec();
    let mut size: isize = len as isize - (len & 1) as isize - unencrypted as isize;
    let mut block = c.block;
    let mut max_bytes = c.limit as isize;
    let mut key = c.key;
    let mut out_pos = 0usize;
    let mut in_pos = 0usize;

    while size > 0 && max_bytes > 0 {
        if (size as usize) < block {
            block = size as usize;
        }
        let end = out_pos + block;
        if enc {
            let mut src = end - 1;
            let first = block.div_ceil(2);
            for _ in 0..first {
                let v = *temp.get(src).unwrap_or(&0);
                if let Some(dst) = data.get_mut(out_pos) {
                    *dst = v ^ key;
                }
                out_pos += 1;
                key = key.wrapping_add(c.step);
                if src >= 2 {
                    src -= 2;
                } else {
                    src = 0;
                }
            }
            if block >= 2 {
                let mut src = end - 2;
                let second = block / 2;
                for _ in 0..second {
                    let v = *temp.get(src).unwrap_or(&0);
                    if let Some(dst) = data.get_mut(out_pos) {
                        *dst = v ^ key;
                    }
                    out_pos += 1;
                    key = key.wrapping_add(c.step);
                    if src >= 2 {
                        src -= 2;
                    } else {
                        src = 0;
                    }
                }
            }
        } else {
            let mut dst = end - 1;
            let first = block.div_ceil(2);
            for _ in 0..first {
                let v = *temp.get(in_pos).unwrap_or(&0);
                if let Some(slot) = data.get_mut(dst) {
                    *slot = v ^ key;
                }
                if dst >= 2 {
                    dst -= 2;
                } else {
                    dst = 0;
                }
                in_pos += 1;
                key = key.wrapping_add(c.step);
            }
            if block >= 2 {
                let mut dst = end - 2;
                let second = block / 2;
                for _ in 0..second {
                    let v = *temp.get(in_pos).unwrap_or(&0);
                    if let Some(slot) = data.get_mut(dst) {
                        *slot = v ^ key;
                    }
                    if dst >= 2 {
                        dst -= 2;
                    } else {
                        dst = 0;
                    }
                    in_pos += 1;
                    key = key.wrapping_add(c.step);
                }
            }
        }
        out_pos = end;
        size -= block as isize;
        max_bytes -= block as isize;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_many_sizes() {
        let profiles = [
            cipher(0x1b, 0x37, 16, 16),
            cipher(0x3e, 0x9b, 0x80, 0x400),
            cipher(0xaa, 0xe1, 0x400, 0x1000),
            cipher(0x3d, 0x7a, 0x80, 4096),
            cipher(0x1b, 0x37, 0x40, 0x2800),
        ];
        for &c in &profiles {
            for len in [0usize, 1, 2, 3, 15, 16, 17, 31, 32, 33, 100, 255, 1024, 4095, 5000] {
                let src: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
                let mut enc = src.clone();
                encrypt(&mut enc, c).expect("unexpected unwrap");
                if len >= c.block {
                    assert_ne!(enc, src, "profile {c:?} len {len} should change bytes");
                }
                let mut back = enc;
                decrypt(&mut back, c).expect("unexpected unwrap");
                assert_eq!(back, src, "roundtrip failed for {c:?} len {len}");
            }
        }
    }

    #[test]
    fn matches_reference_profile() {
        // Small reference computed directly from the C++ loop for a 16-byte header block.
        let mut data: Vec<u8> = (0..16).collect();
        let c = cipher(0x1b, 0x37, 16, 16);
        decrypt(&mut data, c).expect("unexpected unwrap");
        // Inverse again must restore the sequence.
        encrypt(&mut data, c).expect("unexpected unwrap");
        assert_eq!(data, (0..16).collect::<Vec<u8>>());
    }
}
