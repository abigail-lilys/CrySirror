//! Adaptive Huffman / LZ streams used by NANPA2 for both GP4 and ANI.
//! The native reader (0x4075f0) takes the low bit first. Match distances
//! have a variable prefix followed by six more low-endian bits.
use super::picture::{Picture, Pixels};
use super::u16_at;

const SYMBOLS: usize = 321;
const NODES: usize = 2 * SYMBOLS - 1;
const ROOT: usize = NODES - 1;

struct Tree {
    freq: [u16; NODES],
    child: [usize; NODES],
    parent: [usize; NODES + SYMBOLS],
}
impl Tree {
    fn new() -> Self {
        let mut t = Self {
            freq: [1; NODES],
            child: [0; NODES],
            parent: [0; NODES + SYMBOLS],
        };
        for i in 0..NODES {
            if i < SYMBOLS {
                t.link(i, NODES + i);
            } else {
                let c = 2 * (i - SYMBOLS);
                t.freq[i] = t.freq[c] + t.freq[c + 1];
                t.link(i, c);
            }
        }
        t
    }
    fn link(&mut self, i: usize, c: usize) {
        self.child[i] = c;
        self.parent[c] = i;
        if c < NODES {
            self.parent[c + 1] = i;
        }
    }
    fn bump(&mut self, s: usize) {
        let mut i = self.parent[NODES + s];
        loop {
            let f = self.freq[i];
            self.freq[i] += 1;
            let mut j = i;
            while j < ROOT && self.freq[j + 1] == f {
                j += 1;
            }
            if j != i {
                self.freq.swap(i, j);
                let c = self.child[i];
                self.link(i, self.child[j]);
                self.link(j, c);
                i = j;
            }
            if i == ROOT {
                break;
            }
            i = self.parent[i];
        }
    }
    fn update(&mut self, s: usize) {
        // 0x40767c rounds the odd leaves up *in tree order* before halving.
        if self.freq[ROOT] == 0x8000 {
            for k in 0..SYMBOLS {
                if self.freq[self.parent[NODES + k]] & 1 != 0 {
                    self.bump(k);
                }
            }
            for f in &mut self.freq {
                *f /= 2;
            }
        }
        self.bump(s);
    }
}

struct Reader<'a> {
    data: &'a [u8],
    bit: usize,
}
impl Reader<'_> {
    fn bits(&mut self, n: usize) -> Option<usize> {
        let p = self.bit / 8;
        let a = usize::from(*self.data.get(p)?)
            | (usize::from(self.data.get(p + 1).copied().unwrap_or(0)) << 8);
        let r = (a >> (self.bit % 8)) & ((1 << n) - 1);
        self.bit += n;
        (self.bit <= self.data.len() * 8).then_some(r)
    }
    fn distance(&mut self) -> Option<usize> {
        let b = self.bits(8)?;
        let (n, hi) = match b & 15 {
            7 | 15 => (3, 0),
            3 => (4, 3),
            11 => (4, 2),
            13 => (4, 1),
            1 | 5 | 9 | 14 => (5, 11 - 4 * ((b >> 4) & 1) - ((b & 15) >> 2)),
            2 | 6 | 10 => (6, 23 - 3 * ((b >> 4) & 3) - ((b & 15) >> 2)),
            4 | 8 | 12 => (7, 48 - 3 * ((b >> 4) & 7) - ((b & 15) >> 2)),
            _ => (8, 63 - (b >> 4)),
        };
        self.bit -= 8 - n;
        Some((hi << 6) | self.bits(6)?)
    }
}
pub(crate) fn unpack(data: &[u8]) -> Option<Vec<u8>> {
    let mut r = Reader { data, bit: 0 };
    let mut tree = Tree::new();
    let mut out = Vec::new();
    loop {
        let mut c = tree.child[ROOT];
        while c < NODES {
            c = tree.child[c + r.bits(1)?];
        }
        let s = c - NODES;
        tree.update(s);
        if s < 256 {
            out.push(s as u8);
        } else {
            let d = r.distance()?;
            if d == 4095 {
                return Some(out);
            }
            let start = out.len().checked_sub(d + 1)?;
            for i in 0..s - 253 {
                out.push(out[start + i]);
            }
        }
        if out.len() > 0x50000 {
            return None;
        }
    }
}

pub(crate) fn rgb(i: usize, c: u16) -> [u8; 3] {
    if i < 16 {
        [c >> 4, c >> 8, c].map(|v| ((v & 15) << 4) as u8)
    } else {
        [c >> 10, c >> 5, c].map(|v| ((v & 31) << 3) as u8)
    }
}

pub(crate) fn picture(data: &[u8]) -> Option<Picture> {
    let w = usize::from(u16_at(data, 4)?);
    let h = usize::from(u16_at(data, 6)?);
    if w == 0 || h == 0 || w % 8 != 0 || w > 4096 || h > 4096 {
        return None;
    }
    let pixels = data.get(520..520 + w * h)?;
    let mut palette = Box::new([[0; 3]; 256]);
    for (i, rgb) in palette.iter_mut().enumerate() {
        let c = u16_at(data, 8 + i * 2)?;
        *rgb = self::rgb(i, c);
    }
    Some(Picture {
        x: i32::from(u16_at(data, 0)?),
        y: i32::from(u16_at(data, 2)?),
        w,
        h,
        pixels: Pixels::Indexed(pixels.to_vec(), palette),
        alpha: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn indexed_rows_start_after_all_256_palette_words() {
        let mut raw = vec![0; 528];
        raw[..8].copy_from_slice(&[8, 0, 3, 0, 8, 0, 1, 0]);
        raw[10..12].copy_from_slice(&0x0f35u16.to_le_bytes());
        raw[518..520].copy_from_slice(&0x7c00u16.to_le_bytes());
        raw[520..].copy_from_slice(&[1, 255, 2, 3, 4, 5, 6, 7]);
        let p = picture(&raw).unwrap();
        assert_eq!((p.x, p.y, p.w, p.h), (8, 3, 8, 1));
        let Pixels::Indexed(pixels, palette) = p.pixels else {
            panic!()
        };
        assert_eq!(pixels, raw[520..]);
        assert_eq!(palette[1], [48, 240, 80]);
        assert_eq!(palette[255], [248, 0, 0]);
        assert!(picture(&raw[..527]).is_none());
    }
    #[test]
    fn generated_literal_and_overlapping_match() {
        let mut t = Tree::new();
        let mut bits = Vec::new();
        for (i, symbol) in [65, 256, 256].into_iter().enumerate() {
            let mut n = t.parent[NODES + symbol];
            let start = bits.len();
            while n != ROOT {
                bits.push((n & 1) as u8);
                n = t.parent[n];
            }
            bits[start..].reverse();
            t.update(symbol);
            if i == 1 {
                bits.extend([1, 1, 1, 0, 0, 0, 0, 0, 0])
            }
            if i == 2 {
                bits.extend([0; 8]);
                bits.extend([1; 6]);
            }
        }
        let b: Vec<u8> = bits
            .chunks(8)
            .map(|c| c.iter().rev().fold(0, |v, k| v * 2 + k))
            .collect();
        assert_eq!(unpack(&b).unwrap(), b"AAAA");
        for end in 0..b.len() {
            assert!(unpack(&b[..end]).is_none())
        }
    }
}
