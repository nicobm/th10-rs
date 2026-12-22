//! ZUN LZSS codec used by TH10 archives, `scoreth10.dat` and replays.
//!
//! Wire format: one flag bit per token. A set flag is followed by 8 literal
//! bits; a clear flag is followed by a 13-bit dictionary offset and a 4-bit
//! length (`stored + 3` bytes written). Offset 0 terminates the stream.
//! The 0x2000-byte ring starts at cursor 1, exactly as `DecompressData`.

const OFFSET_BITS: u32 = 13;
const LENGTH_BITS: u32 = 4;
const DICT_SIZE: usize = 1 << OFFSET_BITS;
const DICT_MASK: usize = DICT_SIZE - 1;
const BREAKEVEN: usize = 3;
const LOOKAHEAD_MAX: usize = (1 << LENGTH_BITS) + BREAKEVEN - 1;

#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
pub enum LzssError {
    #[error("compressed stream produced more than the declared {0} bytes")]
    OutputLimit(usize),
    #[error("corrupt compressed stream")]
    Corrupt,
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    mask: u8,
    current: u8,
}

impl<'a> BitReader<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            mask: 0x80,
            current: 0,
        }
    }

    fn fetch(&mut self) {
        if self.mask == 0x80 {
            self.current = self.data.get(self.pos).copied().unwrap_or(0);
            if self.pos < self.data.len() {
                self.pos += 1;
            }
        }
    }

    fn next_mask(&mut self) {
        self.mask >>= 1;
        if self.mask == 0 {
            self.mask = 0x80;
        }
    }

    fn bit(&mut self) -> u32 {
        self.fetch();
        let b = u32::from(self.current & self.mask != 0);
        self.next_mask();
        b
    }

    fn bits(&mut self, count: u32) -> u32 {
        let mut out = 0u32;
        for _ in 0..count {
            out = (out << 1) | self.bit();
        }
        out
    }
}

/// `DecompressData` (TH10 0x44B0C0): expands an LZSS stream.
///
/// `max_output` mirrors the `outputSize` allocation hint; zero means no limit.
pub fn decompress(input: &[u8], max_output: usize) -> Result<Vec<u8>, LzssError> {
    let mut ring = [0u8; DICT_SIZE];
    let mut head = 1usize;
    let mut out = Vec::new();
    let limit = if max_output == 0 { usize::MAX } else { max_output };
    let mut bits = BitReader::new(input);

    loop {
        if bits.bit() != 0 {
            let byte = bits.bits(8) as u8;
            out.push(byte);
            ring[head] = byte;
            head = (head + 1) & DICT_MASK;
            if out.len() > limit {
                return Err(LzssError::OutputLimit(limit));
            }
        } else {
            let offset = bits.bits(OFFSET_BITS) as usize;
            if offset == 0 {
                break;
            }
            let stored = bits.bits(LENGTH_BITS) as usize;
            let match_len = stored + 2;
            for i in 0..=match_len {
                let byte = ring[(offset + i) & DICT_MASK];
                out.push(byte);
                ring[head] = byte;
                head = (head + 1) & DICT_MASK;
                if out.len() > limit {
                    return Err(LzssError::OutputLimit(limit));
                }
            }
        }
    }
    while bits.mask != 0x80 {
        let _ = bits.bit();
    }
    Ok(out)
}

#[derive(Clone, Copy, Default)]
struct TreeNode {
    parent: i32,
    left: i32,
    right: i32,
}

struct Encoder {
    ring: [u8; DICT_SIZE],
    tree: Vec<TreeNode>,
    output: Vec<u8>,
    output_bits: u32,
    output_mask: u8,
}

impl Encoder {
    fn new() -> Self {
        Self {
            ring: [0; DICT_SIZE],
            tree: vec![TreeNode::default(); DICT_SIZE + 1],
            output: Vec::new(),
            output_bits: 0,
            output_mask: 0x80,
        }
    }

    fn advance(&mut self) {
        self.output_mask >>= 1;
        if self.output_mask == 0 {
            self.output.push(self.output_bits as u8);
            self.output_bits = 0;
            self.output_mask = 0x80;
        }
    }

    fn pack_bit(&mut self, bit: bool) {
        if bit {
            self.output_bits |= u32::from(self.output_mask);
        }
        self.advance();
    }

    fn pack_bits(&mut self, count: u32, value: u32) {
        let mut mask = 1u32 << (count - 1);
        while mask != 0 {
            if value & mask != 0 {
                self.output_bits |= u32::from(self.output_mask);
            }
            self.advance();
            mask >>= 1;
        }
    }

    fn init_tree(&mut self, root: usize) {
        self.tree[DICT_SIZE].right = root as i32;
        self.tree[root].parent = DICT_SIZE as i32;
        self.tree[root].right = 0;
        self.tree[root].left = 0;
    }

    fn add_string(&mut self, new_node: usize, match_position: &mut usize) -> usize {
        if new_node == 0 {
            return 0;
        }
        let mut test_node = self.tree[DICT_SIZE].right as usize;
        let mut match_length = 0usize;
        loop {
            let mut i = 0usize;
            let mut delta = 0i32;
            while i < LOOKAHEAD_MAX {
                delta = i32::from(self.ring[(new_node + i) & DICT_MASK])
                    - i32::from(self.ring[(test_node + i) & DICT_MASK]);
                if delta != 0 {
                    break;
                }
                i += 1;
            }
            if i >= match_length {
                match_length = i;
                *match_position = test_node;
                if match_length >= LOOKAHEAD_MAX {
                    self.replace_node(test_node, new_node);
                    return match_length;
                }
            }
            let child_idx = if delta >= 0 {
                self.tree[test_node].right
            } else {
                self.tree[test_node].left
            };
            if child_idx == 0 {
                if delta >= 0 {
                    self.tree[test_node].right = new_node as i32;
                } else {
                    self.tree[test_node].left = new_node as i32;
                }
                self.tree[new_node].parent = test_node as i32;
                self.tree[new_node].right = 0;
                self.tree[new_node].left = 0;
                return match_length;
            }
            test_node = child_idx as usize;
        }
    }

    fn delete_string(&mut self, node: usize) {
        if self.tree[node].parent == 0 {
            return;
        }
        if self.tree[node].right == 0 {
            self.contract_node(node, self.tree[node].left as usize);
        } else if self.tree[node].left == 0 {
            self.contract_node(node, self.tree[node].right as usize);
        } else {
            let replacement = self.find_next_node(node);
            self.delete_string(replacement);
            self.replace_node(node, replacement);
        }
    }

    fn contract_node(&mut self, old_node: usize, new_node: usize) {
        let parent = self.tree[old_node].parent as usize;
        self.tree[new_node].parent = self.tree[old_node].parent;
        if self.tree[parent].right as usize == old_node {
            self.tree[parent].right = new_node as i32;
        } else {
            self.tree[parent].left = new_node as i32;
        }
        self.tree[old_node].parent = 0;
    }

    fn replace_node(&mut self, old_node: usize, new_node: usize) {
        let parent = self.tree[old_node].parent as usize;
        if self.tree[parent].left as usize == old_node {
            self.tree[parent].left = new_node as i32;
        } else {
            self.tree[parent].right = new_node as i32;
        }
        self.tree[new_node] = self.tree[old_node];
        let left = self.tree[new_node].left as usize;
        let right = self.tree[new_node].right as usize;
        self.tree[left].parent = new_node as i32;
        self.tree[right].parent = new_node as i32;
        self.tree[old_node].parent = 0;
    }

    fn find_next_node(&self, node: usize) -> usize {
        let mut next = self.tree[node].left as usize;
        while self.tree[next].right != 0 {
            next = self.tree[next].right as usize;
        }
        next
    }
}

/// `CompressData` (TH10 0x44B650): LZSS-compresses `input`.
pub fn compress(input: &[u8]) -> Vec<u8> {
    let mut enc = Encoder::new();
    let mut input_pos = 0usize;
    let mut head = 1usize;

    let mut i = 0usize;
    while i < LOOKAHEAD_MAX {
        if input_pos >= input.len() {
            break;
        }
        enc.ring[head + i] = input[input_pos];
        input_pos += 1;
        i += 1;
    }
    let mut max_match_length = i;
    enc.init_tree(head);

    let mut match_length = 0usize;
    let mut match_offset = 0usize;

    while max_match_length > 0 {
        if match_length > max_match_length {
            match_length = max_match_length;
        }
        let bytes_to_copy;
        if match_length <= 2 {
            bytes_to_copy = 1;
            enc.pack_bit(true);
            enc.pack_bits(8, u32::from(enc.ring[head]));
        } else {
            enc.pack_bit(false);
            enc.pack_bits(OFFSET_BITS, match_offset as u32);
            enc.pack_bits(LENGTH_BITS, (match_length - BREAKEVEN) as u32);
            bytes_to_copy = match_length;
        }

        for _ in 0..bytes_to_copy {
            enc.delete_string((head + LOOKAHEAD_MAX) & DICT_MASK);
            let next = input.get(input_pos).copied();
            if let Some(byte) = next {
                input_pos += 1;
                enc.ring[(head + LOOKAHEAD_MAX) & DICT_MASK] = byte;
            } else {
                max_match_length -= 1;
            }
            head = (head + 1) & DICT_MASK;
            if max_match_length != 0 {
                match_length = enc.add_string(head, &mut match_offset);
            }
        }
    }

    enc.pack_bit(false);
    enc.pack_bits(OFFSET_BITS, 0);
    enc.output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_roundtrip() {
        let c = compress(&[]);
        assert_eq!(decompress(&c, 0).expect("unexpected unwrap"), Vec::<u8>::new());
    }

    #[test]
    fn roundtrip_patterns() {
        let mut samples: Vec<Vec<u8>> = vec![
            b"hello world".to_vec(),
            vec![0u8; 4096],
            (0..255u16).map(|i| i as u8).collect(),
        ];
        let mut repetitive = Vec::new();
        for i in 0..5000 {
            repetitive.extend_from_slice(b"ABCDABCDABCD");
            repetitive.push((i % 7) as u8);
        }
        samples.push(repetitive);
        for s in samples {
            let c = compress(&s);
            let d = decompress(&c, s.len()).expect("unexpected unwrap");
            assert_eq!(d, s, "input len {}", s.len());
        }
        let zeros = vec![0u8; 4096];
        assert!(compress(&zeros).len() < zeros.len() / 4);
    }

    #[test]
    fn decompress_stops_on_zero_offset() {
        // 0 flag + 13 zero bits + 3 padding bits = two zero bytes.
        let out = decompress(&[0, 0], 0).expect("unexpected unwrap");
        assert!(out.is_empty());
    }
}
