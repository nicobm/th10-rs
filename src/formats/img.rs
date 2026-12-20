//! Standalone `.jpg` / `.png` image size from the file header; pixels are
//! decoded with the pure-Rust `image` crate in the renderer.

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ImgError {
    #[error("not a png or jpeg image")]
    Format,
    #[error("image header truncated")]
    Truncated,
}

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];

fn be16(b: &[u8], at: usize) -> Result<u16, ImgError> {
    b.get(at..at + 2)
        .map(|s| u16::from_be_bytes([s[0], s[1]]))
        .ok_or(ImgError::Truncated)
}

fn be32(b: &[u8], at: usize) -> Result<u32, ImgError> {
    b.get(at..at + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or(ImgError::Truncated)
}

fn png_dims(b: &[u8]) -> Result<(u32, u32), ImgError> {
    if b.get(12..16) != Some(b"IHDR") {
        return Err(ImgError::Truncated);
    }
    Ok((be32(b, 16)?, be32(b, 20)?))
}

fn jpeg_dims(b: &[u8]) -> Result<(u32, u32), ImgError> {
    let mut at = 2usize;
    loop {
        if *b.get(at).ok_or(ImgError::Truncated)? != 0xFF {
            return Err(ImgError::Format);
        }
        let marker = *b.get(at + 1).ok_or(ImgError::Truncated)?;
        match marker {
            0xFF => at += 1,
            0x01 | 0xD0..=0xD7 => at += 2,
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                let h = be16(b, at + 5)?;
                let w = be16(b, at + 7)?;
                return Ok((u32::from(w), u32::from(h)));
            }
            0xD9 | 0xDA => return Err(ImgError::Format),
            _ => at += 2 + usize::from(be16(b, at + 2)?),
        }
    }
}

pub fn dims(bytes: &[u8]) -> Result<(u32, u32), ImgError> {
    if bytes.starts_with(&PNG_MAGIC) {
        png_dims(bytes)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        jpeg_dims(bytes)
    } else {
        Err(ImgError::Format)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_dims() {
        let mut b = PNG_MAGIC.to_vec();
        b.extend_from_slice(&13u32.to_be_bytes());
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&640u32.to_be_bytes());
        b.extend_from_slice(&480u32.to_be_bytes());
        assert_eq!(dims(&b), Ok((640, 480)));
        assert_eq!(dims(b"GIF89a"), Err(ImgError::Format));
    }
}
