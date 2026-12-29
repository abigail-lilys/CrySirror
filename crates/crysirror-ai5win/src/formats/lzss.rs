//! The two dictionary codes of these engines.

const RING: usize = 0x1000;

/// Byte oriented code of AI5WIN. Each control byte is read from its lowest
/// bit. A set bit is a literal, a clear one a pair of place and length in a
/// ring that starts at 0xfee. Stops at `limit` bytes or at the end of `data`.
pub fn unpack(data: &[u8], limit: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::with_capacity(limit.min(data.len().saturating_mul(4)));
    let mut ring = [0u8; RING];
    let mut head = 0xfee;
    let mut put = |out: &mut Vec<u8>, ring: &mut [u8; RING], b: u8| {
        out.push(b);
        ring[head] = b;
        head = (head + 1) % RING;
    };
    let mut at = 0;
    while at < data.len() && out.len() < limit {
        let control = data[at];
        at += 1;
        for bit in 0..8 {
            if out.len() >= limit {
                break;
            }
            if control >> bit & 1 != 0 {
                let Some(&b) = data.get(at) else {
                    return (out, at);
                };
                at += 1;
                put(&mut out, &mut ring, b);
            } else {
                let Some(&[lo, hi]) = data.get(at..at + 2).and_then(|p| p.first_chunk()) else {
                    return (out, data.len());
                };
                at += 2;
                let from = usize::from(hi & 0xf0) << 4 | usize::from(lo);
                for i in 0..usize::from(hi & 0xf) + 3 {
                    if out.len() >= limit {
                        break;
                    }
                    let b = ring[(from + i) % RING];
                    put(&mut out, &mut ring, b);
                }
            }
        }
    }
    (out, at)
}

/// Bit oriented code of AIWIN. Bits come from the top of each byte. The ring
/// starts at 1, and place 0 ends the stream.
pub fn unpack_bits(data: &[u8], limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut ring = [0u8; RING];
    let mut head = 1;
    let mut bits = Bits::new(data);
    while out.len() < limit {
        let Some(literal) = bits.bit() else { break };
        if literal {
            let Some(b) = bits.number(8) else { break };
            ring[head] = b as u8;
            head = (head + 1) % RING;
            out.push(b as u8);
            continue;
        }
        let Some(from) = bits.number(12).filter(|&n| n != 0) else {
            break;
        };
        let Some(count) = bits.number(4) else { break };
        for i in 0..count as usize + 2 {
            let b = ring[(from as usize + i) % RING];
            ring[head] = b;
            head = (head + 1) % RING;
            out.push(b);
        }
    }
    out.truncate(limit);
    out
}

/// Bits of a byte string, from the top or from the bottom of each byte.
pub struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    flip: usize,
}

impl<'a> Bits<'a> {
    /// The highest bit of each byte comes first.
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            at: 0,
            flip: 7,
        }
    }
    /// The lowest bit of each byte comes first.
    pub fn low_first(data: &'a [u8]) -> Self {
        Self {
            data,
            at: 0,
            flip: 0,
        }
    }
    pub fn bit(&mut self) -> Option<bool> {
        let b = *self.data.get(self.at / 8)?;
        let on = b >> (self.at % 8 ^ self.flip) & 1 != 0;
        self.at += 1;
        Some(on)
    }
    pub fn number(&mut self, count: u32) -> Option<u32> {
        (0..count).try_fold(0, |n, _| Some(n << 1 | u32::from(self.bit()?)))
    }
    /// How many bits equal to `value` come before the other one, up to `most`.
    /// The other bit is taken too.
    pub fn run(&mut self, value: bool, most: u32) -> Option<u32> {
        for n in 0..most {
            if self.bit()? != value {
                return Some(n);
            }
        }
        Some(most)
    }
}
