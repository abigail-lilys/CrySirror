//! AliceSoft AFA of version 3, the archive of the newest System 4 games. Its
//! table is a stream of bits: a scrambled dictionary of bytes, then the packed
//! list of files whose names are written through that dictionary.
use super::*;

const WORDS: usize = 521;

/// The generator that tells how many bits to leave out.
struct Noise {
    state: [u32; WORDS],
    at: usize,
}
impl Noise {
    fn new(mut seed: u32) -> Self {
        let mut state = [0u32; WORDS];
        let mut value = 0;
        for word in &mut state[..17] {
            for _ in 0..32 {
                seed = seed.wrapping_mul(1_566_083_941).wrapping_add(1);
                value = (seed & 0x8000_0000) | (value >> 1);
            }
            *word = value;
        }
        state[16] = state[15] ^ (state[0] >> 9) ^ (state[16] << 23);
        for i in 17..WORDS {
            state[i] = state[i - 1] ^ (state[i - 16] >> 9) ^ (state[i - 17] << 23);
        }
        let mut noise = Self { state, at: 0 };
        for _ in 0..4 {
            noise.shuffle();
        }
        noise
    }
    fn shuffle(&mut self) {
        for i in 0..WORDS {
            self.state[i] ^= self.state[if i < 32 { i + 489 } else { i - 32 }];
        }
    }
    fn next(&mut self) -> u32 {
        if self.at == WORDS {
            self.shuffle();
            self.at = 0;
        }
        self.at += 1;
        self.state[self.at - 1]
    }
}

/// Reads groups of bits, the highest first.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl Bits<'_> {
    fn take(&mut self, count: usize) -> Result<u32> {
        ensure!(
            self.at + count <= self.bytes.len() * 8,
            "AFA 3 table is truncated"
        );
        let bits =
            (self.at..self.at + count).map(|i| u32::from(self.bytes[i / 8] >> (7 - i % 8) & 1));
        self.at += count;
        Ok(bits.fold(0, |all, bit| all << 1 | bit))
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(8)? as u8)
    }
    fn word(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes([
            self.byte()?,
            self.byte()?,
            self.byte()?,
            self.byte()?,
        ]))
    }
    /// A count of items that take at least `bits` each.
    fn count(&mut self, bits: usize) -> Result<usize> {
        let count = self.word()? as usize;
        ensure!(
            count <= (self.bytes.len() * 8 - self.at) / bits,
            "AFA 3 table count"
        );
        Ok(count)
    }
    /// Items between which a changing number of bits is left out.
    fn scrambled<T>(
        &mut self,
        bits: usize,
        mut item: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let count = self.count(bits)?;
        let mut noise = Noise::new(count as u32);
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            self.take((noise.next() & 3) as usize + 1)?;
            noise.next();
            items.push(item(self)?);
        }
        Ok(items)
    }
}

pub(super) fn rows(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let head = bytes(s, 0, 12, 12)?;
    let data_start = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]])) + 8;
    let table = index(
        s,
        cx,
        12,
        data_start.checked_sub(12).context("AFA 3 table size")?,
    )?;
    let mut bits = Bits {
        bytes: &table,
        at: 1,
    };
    let dictionary = bits.scrambled(9, Bits::byte)?;
    let packed = bits.count(8)?;
    let size = u64::from(bits.word()?);
    ensure!(size <= cx.limits.max_index_size, "AFA 3 table size");
    let packed = (0..packed)
        .map(|_| bits.byte())
        .collect::<Result<Vec<_>>>()?;
    let list = inflate_index(&packed, size)?;
    let mut bits = Bits {
        bytes: &list,
        at: 1,
    };
    let count = bits.count(2 + 32 * 5)?;
    limits(cx, count)?;
    let mut rows = Vec::with_capacity(count);
    for _ in 0..count {
        bits.take(2)?;
        let name = bits.scrambled(17, |bits| {
            let place = usize::from(u16::from_le_bytes([bits.byte()?, bits.byte()?]));
            Ok(dictionary
                .get(place)
                .context("AFA 3 name lies outside of the dictionary")?
                ^ 0xa4)
        })?;
        // Two values of unknown meaning, in version 2 the time of the file.
        bits.word()?;
        bits.word()?;
        let offset = u64::from(bits.word()?) + data_start;
        rows.push(Row::raw(
            sjis_or_gbk(&name)?,
            offset,
            u64::from(bits.word()?),
        ));
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Writer {
        bits: Vec<u8>,
    }
    impl Writer {
        fn put(&mut self, value: u32, count: u32) {
            self.bits
                .extend((0..count).rev().map(|i| (value >> i & 1) as u8));
        }
        fn word(&mut self, value: u32) {
            value
                .to_le_bytes()
                .into_iter()
                .for_each(|b| self.put(b.into(), 8));
        }
        fn scrambled(&mut self, items: &[Vec<u8>]) {
            self.word(items.len() as u32);
            let mut noise = Noise::new(items.len() as u32);
            for item in items {
                self.put(0, (noise.next() & 3) + 1);
                noise.next();
                item.iter().for_each(|b| self.put((*b).into(), 8));
            }
        }
        fn bytes(self) -> Vec<u8> {
            self.bits
                .chunks(8)
                .map(|c| {
                    c.iter()
                        .enumerate()
                        .fold(0, |all, (i, b)| all | b << (7 - i))
                })
                .collect()
        }
    }
    #[test]
    fn a_table_of_version_3_is_read() {
        let (first, second) = (b"a.txt".to_vec(), "絵\\b.qnt".to_string());
        let second = encoding_rs::SHIFT_JIS.encode(&second).0.into_owned();
        let mut list = Writer::default();
        list.put(1, 1);
        list.word(2);
        for (name, offset, size) in [(&first, 0, 3), (&second, 3, 4)] {
            list.put(2, 2);
            let places = name.iter().map(|b| vec![255 - *b, 0]).collect::<Vec<_>>();
            list.scrambled(&places);
            [7, 8, offset, size].into_iter().for_each(|n| list.word(n));
        }
        let list = list.bytes();
        let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut packed, &list).unwrap();
        let packed = packed.finish().unwrap();
        let mut table = Writer::default();
        table.put(1, 1);
        table.scrambled(
            &(0..=255u8)
                .map(|i| vec![(255 - i) ^ 0xa4])
                .collect::<Vec<_>>(),
        );
        table.word(packed.len() as u32);
        table.word(list.len() as u32);
        packed.iter().for_each(|b| table.put((*b).into(), 8));
        let table = table.bytes();
        let mut file = b"AFAH".to_vec();
        file.extend((table.len() as u32 + 4).to_le_bytes());
        file.extend(3u32.to_le_bytes());
        file.extend(table);
        file.extend(b"onetwo!");
        let source: std::sync::Arc<dyn AssetReader> =
            std::sync::Arc::new(crysirror_core::service::MemoryAssetReader(file.into()));
        let rows = rows(source.as_ref(), &super::super::a::probe_context()).unwrap();
        let mut found = Vec::new();
        for row in rows {
            found.push((
                row.path,
                bytes(source.as_ref(), row.offset, row.size, 16).unwrap(),
            ));
        }
        assert_eq!(
            found,
            [
                ("a.txt".into(), b"one".to_vec()),
                ("絵\\b.qnt".into(), b"two!".to_vec())
            ]
        );
    }
}
