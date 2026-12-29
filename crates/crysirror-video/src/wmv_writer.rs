// SPDX-License-Identifier: MPL-2.0
//! Video-only ASF writer. WMV2 and WMV3 intra pictures use the same VLC tables, scan
//! order, DC predictors and quantizer scales as the shared decoder. WMV3 also supports single-vector P pictures.
//! No system codec, file or device access.
mod motion;
use anyhow::{Result, ensure};
use wmv_decoder::{
    asf::{
        GUID_ASF_DATA, GUID_ASF_HEADER, GUID_FILE_PROPERTIES, GUID_STREAM_PROPERTIES,
        GUID_STREAM_TYPE_VIDEO,
    },
    decoder::{Wmv2DcPredBuffer, vc1_dc_scale, wmv2_dc_scale},
    na_rl_tables::{FF_RL_BASES, FF_WMV1_SCANTABLE},
    na_wmv2_tables::{FF_MSMP4_DC_TABLES, FF_MSMP4_MB_I_TABLE},
};

const PACKET: usize = 4096;
const PAYLOAD: usize = PACKET - 28;
const HEADER: usize = 30 + 104 + 133;
const DATA_HEADER: usize = 50;
const LIMIT: usize = 256 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Codec {
    Wmv2,
    Wmv3,
}

impl Codec {
    fn extra(self, fps: u32, bitrate: u32) -> [u8; 4] {
        match self {
            // One slice, no loop filtering, adaptive transforms or per-MB VLC.
            Self::Wmv2 => {
                ((fps.clamp(1, 31) << 27) | ((bitrate / 1024).min(2047) << 16) | (1 << 7))
                    .to_be_bytes()
            }
            // SMPTE 421M Simple/Main sequence syntax. Main, unspecified
            // postprocessing rate hints, FASTTX and FASTUVMC, no overlap,
            // no B pictures, uniform quantizer, RTM bit set.
            Self::Wmv3 => [0x4f, 0xf1, 0x80, 0x0d],
        }
    }
}

/// Elementary pictures shared by ASF and AVI. No container state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct IntraEncoder {
    size: [u32; 2],
    codec: Codec,
    q: i32,
}

impl IntraEncoder {
    pub(crate) fn wmv3(size: [u32; 2], quality: u32) -> Result<Self> {
        Self::new(Codec::Wmv3, size, quality)
    }
    fn new(codec: Codec, size: [u32; 2], quality: u32) -> Result<Self> {
        let [w, h] = size;
        ensure!(
            w > 0 && h > 0 && w % 2 == 0 && h % 2 == 0 && w <= 4096 && h <= 4096,
            "WMV requires even dimensions up to 4096"
        );
        ensure!(quality <= 100, "WMV quality");
        // Keep WMV3 PQINDEX >= 3. DC differences then fit in the ordinary
        // eight-bit escape and do not need low-quantizer extension bits.
        let min_q = if codec == Codec::Wmv3 { 3 } else { 2 };
        Ok(Self {
            codec,
            size,
            q: min_q + ((100 - quality) as i32 * (21 - min_q) / 100),
        })
    }
    pub(crate) fn extra(self, fps: u32, bitrate: u32) -> [u8; 4] {
        self.codec.extra(fps, bitrate)
    }
    pub(crate) fn encode(self, rgba: &[u8], frame: u64) -> Result<Vec<u8>> {
        let [w, h] = self.size;
        ensure!(rgba.len() == w as usize * h as usize * 4, "WMV sample size");
        picture(
            rgba, w as usize, h as usize, self.q, self.codec, frame, None,
        )
    }
}

/// References are input samples, not reconstructed pixels. Only identical
/// macroblocks are copied, so no residual is computed against a lossy source.
#[derive(Clone, Debug, Default)]
pub(crate) struct Prediction {
    previous: Vec<u8>,
    last_key: u64,
    interval: u64,
}
impl Prediction {
    pub(crate) fn set_interval(&mut self, frames: u64) {
        self.interval = frames.max(1);
    }
    pub(crate) fn encode(
        &self,
        encoder: IntraEncoder,
        rgba: &[u8],
        frame: u64,
    ) -> Result<(Vec<u8>, bool)> {
        let [w, h] = encoder.size.map(|v| v as usize);
        ensure!(rgba.len() == w * h * 4, "WMV sample size");
        if encoder.codec != Codec::Wmv3
            || self.previous.is_empty()
            || frame - self.last_key >= self.interval
        {
            return Ok((encoder.encode(rgba, frame)?, true));
        }
        let vectors = motion::search(&self.previous, rgba, w, h);
        if vectors.iter().all(Option::is_none) {
            return Ok((encoder.encode(rgba, frame)?, true));
        }
        Ok((
            picture(rgba, w, h, encoder.q, encoder.codec, frame, Some(&vectors))?,
            false,
        ))
    }
    pub(crate) fn accept(&mut self, rgba: &[u8], frame: u64, key: bool) {
        if key {
            self.last_key = frame;
        }
        if self.interval > 1 {
            self.previous.clear();
            self.previous.extend_from_slice(rgba);
        } else {
            self.previous.clear();
        }
    }
}

/// One bounded recording. The time base is scale/rate seconds per sample.
pub struct WmvWriter {
    encoder: IntraEncoder,
    rate: u32,
    scale: u32,
    frames: u64,
    prediction: Prediction,
    target_bits: u64,
    initial_q: i32,
    packets: Vec<u8>,
}
impl WmvWriter {
    /// WMV2, retained for callers of the original writer.
    pub fn new(size: [u32; 2], rate: u32, scale: u32, quality: u32) -> Result<Self> {
        Self::create(Codec::Wmv2, size, rate, scale, quality)
    }
    /// WMV3 (VC-1 Main Profile) with independently seekable intra pictures.
    pub fn new_wmv3(size: [u32; 2], rate: u32, scale: u32, quality: u32) -> Result<Self> {
        Self::create(Codec::Wmv3, size, rate, scale, quality)
    }
    fn create(codec: Codec, size: [u32; 2], rate: u32, scale: u32, quality: u32) -> Result<Self> {
        ensure!(
            rate > 0
                && scale > 0
                && rate <= scale.saturating_mul(1000)
                && scale <= rate.saturating_mul(60),
            "WMV time base"
        );
        Ok(Self {
            encoder: IntraEncoder::new(codec, size, quality)?,
            rate,
            scale,
            frames: 0,
            prediction: Prediction::default(),
            target_bits: 0,
            initial_q: IntraEncoder::new(codec, size, quality)?.q,
            packets: Vec::new(),
        })
    }
    /// Maximum keyframe distance in seconds, and soft video payload budget
    /// in bits/sec. Zero seconds forces intra pictures, zero bitrate fixes Q.
    pub fn set_compression(&mut self, seconds: u32, bits_per_second: u64) -> Result<()> {
        ensure!(
            self.frames == 0 && self.encoder.codec == Codec::Wmv3,
            "configure WMV3 before the first frame"
        );
        self.prediction
            .set_interval(u64::from(seconds) * u64::from(self.rate) / u64::from(self.scale));
        self.target_bits = if bits_per_second == 0 {
            0
        } else {
            (bits_per_second.saturating_mul(u64::from(self.scale)) / u64::from(self.rate)).max(1)
        };
        Ok(())
    }
    pub fn size(&self) -> [u32; 2] {
        self.encoder.size
    }
    fn time(&self, frame: u64) -> u64 {
        ((u128::from(frame) * 10_000_000 * u128::from(self.scale)) / u128::from(self.rate)) as u64
    }
    /// Encode straight RGBA, top row first. Alpha is discarded.
    pub fn push(&mut self, rgba: &[u8]) -> Result<()> {
        let pts = self.time(self.frames) / 10000;
        let end = self.time(self.frames + 1) / 10000;
        ensure!(end <= u64::from(u32::MAX), "ASF duration");
        let (bytes, key) = self.prediction.encode(self.encoder, rgba, self.frames)?;
        ensure!(
            HEADER + DATA_HEADER + self.packets.len() + bytes.len().div_ceil(PAYLOAD) * PACKET
                <= LIMIT,
            "WMV recording budget"
        );
        for (i, part) in bytes.chunks(PAYLOAD).enumerate() {
            let p = &mut self.packets;
            // No sequence field, 16-bit padding, single payload, 1-byte
            // media object number, 4-byte offset, 8 bytes of replicated data.
            p.extend([0x82, 0, 0, 0x10, 0x5d]);
            let padding = PAYLOAD - part.len();
            p.extend((padding as u16).to_le_bytes());
            p.extend((pts as u32).to_le_bytes());
            p.extend(((end - pts) as u16).to_le_bytes());
            p.extend([if key { 0x81 } else { 1 }, self.frames as u8]);
            p.extend(((i * PAYLOAD) as u32).to_le_bytes());
            p.push(8);
            p.extend((bytes.len() as u32).to_le_bytes());
            p.extend((pts as u32).to_le_bytes());
            p.extend(part);
            p.resize(p.len() + padding, 0);
        }
        self.prediction.accept(rgba, self.frames, key);
        if self.target_bits > 0 {
            let actual = bytes.len() as u64 * 8;
            if actual > self.target_bits.saturating_add(self.target_bits / 4) {
                self.encoder.q = (self.encoder.q + 1).min(21);
            } else if actual < self.target_bits - self.target_bits / 4 {
                self.encoder.q = (self.encoder.q - 1).max(self.initial_q);
            }
        }
        self.frames += 1;
        Ok(())
    }
    /// Finalize file and stream properties after the last packet.
    pub fn finish(&self) -> Vec<u8> {
        let [w, h] = self.size();
        let duration = self.time(self.frames);
        let packets = (self.packets.len() / PACKET) as u64;
        let len = HEADER + DATA_HEADER + self.packets.len();
        let bitrate =
            (self.packets.len() as u64 * 80_000_000 / duration.max(1)).min(u32::MAX as u64) as u32;
        let mut v = Vec::with_capacity(len);
        let (file_id, fourcc) = match self.encoder.codec {
            Codec::Wmv2 => (*b"CrySirrorWMV2ASF", b"WMV2"),
            Codec::Wmv3 => (*b"CrySirrorWMV3ASF", b"WMV3"),
        };
        v.extend(GUID_ASF_HEADER.0);
        v.extend((HEADER as u64).to_le_bytes());
        v.extend([2, 0, 0, 0, 1, 2]);
        v.extend(GUID_FILE_PROPERTIES.0);
        v.extend(104u64.to_le_bytes());
        v.extend(file_id);
        for n in [len as u64, 0, packets, duration, duration, 0] {
            v.extend(n.to_le_bytes());
        }
        for n in [2u32, PACKET as u32, PACKET as u32, bitrate] {
            v.extend(n.to_le_bytes());
        }
        v.extend(GUID_STREAM_PROPERTIES.0);
        v.extend(133u64.to_le_bytes());
        v.extend(GUID_STREAM_TYPE_VIDEO.0);
        // ASF No Error Correction.
        v.extend([
            0x00, 0x57, 0xfb, 0x20, 0x55, 0x5b, 0xcf, 0x11, 0xa8, 0xfd, 0, 0x80, 0x5f, 0x5c, 0x44,
            0x2b,
        ]);
        v.extend([0; 8]);
        v.extend(55u32.to_le_bytes());
        v.extend([0, 0, 0, 0, 1, 0, 0, 0, 0, 0]);
        v.extend(w.to_le_bytes());
        v.extend(h.to_le_bytes());
        v.extend([2, 44, 0]);
        v.extend(44u32.to_le_bytes());
        v.extend(w.to_le_bytes());
        v.extend(h.to_le_bytes());
        v.extend([1, 0, 24, 0]);
        v.extend(fourcc);
        v.extend((w * h * 3).to_le_bytes());
        v.extend([0; 16]);
        v.extend(self.encoder.extra(self.rate / self.scale, bitrate));
        debug_assert_eq!(v.len(), HEADER);
        v.extend(GUID_ASF_DATA.0);
        v.extend(((len - HEADER) as u64).to_le_bytes());
        v.extend(file_id);
        v.extend(packets.to_le_bytes());
        v.extend([1, 1]);
        v.extend_from_slice(&self.packets);
        v
    }
}

#[derive(Default)]
struct Bits {
    data: Vec<u8>,
    bit: u8,
    escape: bool,
}
impl Bits {
    fn put(&mut self, v: u32, n: u8) {
        for shift in (0..n).rev() {
            if self.bit == 0 {
                self.data.push(0);
            }
            *self.data.last_mut().unwrap() |= (((v >> shift) & 1) as u8) << (7 - self.bit);
            self.bit = (self.bit + 1) % 8;
        }
    }
    fn code(&mut self, (v, n): (u32, u8)) {
        self.put(v, n)
    }
    fn coeff(&mut self, codec: Codec, chroma: bool, run: u32, value: i32, last: bool, q: i32) {
        // WMV3 TRANSACFRM and TRANSACFRM2 select high-motion sets 1 and 0.
        let table = usize::from(codec == Codec::Wmv3) + if chroma { 3 } else { 0 };
        let t = &FF_RL_BASES[table];
        let range = if last { t.last..t.n } else { 0..t.last };
        let level = value.unsigned_abs();
        if let Some(i) = range
            .into_iter()
            .find(|&i| u32::from(t.run[i]) == run && u32::from(t.level[i]) == level)
        {
            self.code(t.vlc[i]);
            self.put((value < 0) as u32, 1);
        } else {
            // Escape 3 explicitly codes a run, sign and magnitude. Widths
            // appear only once per picture and cover every subsequent escape.
            self.code(t.vlc[t.n]);
            self.put(0, 2);
            self.put(last as u32, 1);
            if !self.escape {
                let width = match (codec, q < 8) {
                    (Codec::Wmv2, true) => 4,
                    (Codec::Wmv3, true) => 5, // 000 + 00 for eight magnitude bits
                    (_, false) => 6,          // saturated unary
                };
                self.put(0, width);
                self.put(3, 2);
                self.escape = true;
            }
            self.put(run, 6);
            self.put((value < 0) as u32, 1);
            self.put(level.min(255), 8);
        }
    }
}
fn dct(block: &mut [i32; 64], q: i32, scale: i32) {
    static BASIS: std::sync::LazyLock<[[f32; 8]; 8]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|k| {
            std::array::from_fn(|x| {
                if k == 0 {
                    std::f32::consts::FRAC_1_SQRT_2 / 2.
                } else {
                    (std::f32::consts::PI * (2 * x + 1) as f32 * k as f32 / 16.).cos() / 2.
                }
            })
        })
    });
    if block.iter().all(|x| *x == block[0]) {
        block[0] = (block[0] * 8 + scale / 2) / scale;
        block[1..].fill(0);
        return;
    }
    let mut tmp = [[0f32; 8]; 8];
    for y in 0..8 {
        for u in 0..8 {
            tmp[y][u] = (0..8).map(|x| block[y * 8 + x] as f32 * BASIS[u][x]).sum();
        }
    }
    for v in 0..8 {
        for u in 0..8 {
            let f: f32 = (0..8).map(|y| tmp[y][u] * BASIS[v][y]).sum();
            let i = v * 8 + u;
            block[i] = if i == 0 {
                (f / scale as f32).round() as i32
            } else {
                let a = ((f.abs() - ((q - 1) | 1) as f32) / (2 * q) as f32)
                    .round()
                    .clamp(0., 255.) as i32;
                if f < 0. { -a } else { a }
            };
        }
    }
}
// Rows of the separable VC-1 integer transform, in frequency order.
// The inverse in wmv_decoder::decoder::idct8x8 shifts by 3 then 7.
// Project onto each orthogonal row and divide by its squared norm to
// invert both passes. Use natural coefficient order here. The decoder
// transposes the scan for its column-first inverse.
fn vc1_transform(block: &mut [i32; 64], q: i32, scale: i32) {
    const T: [[i32; 8]; 8] = [
        [12, 12, 12, 12, 12, 12, 12, 12],
        [16, 15, 9, 4, -4, -9, -15, -16],
        [16, 6, -6, -16, -16, -6, 6, 16],
        [15, -4, -16, -9, 9, 16, 4, -15],
        [12, -12, -12, 12, 12, -12, -12, 12],
        [9, -16, 4, 15, -15, -4, 16, -9],
        [6, -16, 16, -6, -6, 16, -16, 6],
        [4, -9, 15, -16, 16, -15, 9, -4],
    ];
    const NORM: [i64; 8] = [1152, 1156, 1168, 1156, 1152, 1156, 1168, 1156];
    if block.iter().all(|&v| v == block[0]) {
        // For DC only, IDCT output is round(9 * coefficient / 64).
        block[0] = block[0].signum() * ((block[0].abs() * 64 + (9 * scale) / 2) / (9 * scale));
        block[1..].fill(0);
        return;
    }
    let mut tmp = [[0i32; 8]; 8];
    for (row, out) in block.chunks_exact(8).zip(&mut tmp) {
        for (u, basis) in T.iter().enumerate() {
            out[u] = row.iter().zip(basis).map(|(x, b)| x * b).sum();
        }
    }
    for v in 0..8 {
        for u in 0..8 {
            let dot: i32 = tmp.iter().zip(&T[v]).map(|(row, b)| row[u] * b).sum();
            let step = if u + v == 0 { scale } else { 2 * q };
            let denominator = NORM[u] * NORM[v] * i64::from(step);
            let level = (i64::from(dot.abs()) * 1024 + denominator / 2) / denominator;
            block[v * 8 + u] = dot.signum() * level.min(255) as i32;
        }
    }
}

// Each plane has an unavailable border. Inter DC prediction uses only
// previously intra-coded neighbours, in quantized units.
fn predict_inter(plane: &mut [Option<i32>], stride: usize, x: usize, y: usize, value: i32) -> i32 {
    let i = (y + 1) * stride + x + 1;
    let top = plane[i - stride];
    let left = plane[i - 1];
    let diag = plane[i - stride - 1].unwrap_or(0);
    plane[i] = Some(value);
    match (top, left) {
        (Some(a), Some(c)) if (a - diag).abs() <= (diag - c).abs() => c,
        (Some(a), _) => a,
        (_, Some(c)) => c,
        _ => 0,
    }
}

fn picture(
    rgba: &[u8],
    w: usize,
    h: usize,
    q: i32,
    codec: Codec,
    frame: u64,
    vectors: Option<&[Option<motion::Vector>]>,
) -> Result<Vec<u8>> {
    let (mw, mh) = (w.div_ceil(16), h.div_ceil(16));
    let mut dc = Wmv2DcPredBuffer::new(mw, mh);
    let stride = mw * 2 + 1;
    let mut coded = vec![false; stride * (mh * 2 + 1)];
    let mut bits = Bits::default();
    let mut planes = vectors.map(|_| {
        [
            vec![None; stride * (2 * mh + 1)],
            vec![None; (mw + 1) * (mh + 1)],
            vec![None; (mw + 1) * (mh + 1)],
        ]
    });
    match codec {
        Codec::Wmv2 => {
            bits.put(0, 8);
            bits.put(q as u32, 5);
            bits.put(0, 3);
        }
        Codec::Wmv3 => {
            bits.put((frame & 3) as u32, 2); // FRMCNT
            if vectors.is_some() {
                bits.put(1, 1);
            } else {
                bits.put(0, 8);
            } // PTYPE, BF for I
            bits.put(q as u32, 5);
            if q < 9 {
                bits.put(0, 1); // HALFQP
            }
            if vectors.is_some() {
                bits.put(1, 1); // MVMODE: one MV
                bits.put(0, 5); // SKIPMB: not inverted, raw
                bits.put(0, 4); // MVTAB, CBPTAB
                bits.put(0b100, 3); // TRANSACFRM, DCTAB
            } else {
                bits.put(0b10_10_0, 5); // TRANSACFRM, TRANSACFRM2, DCTAB
            }
        }
    }
    for my in 0..mh {
        for mx in 0..mw {
            if let Some(mvs) = vectors
                && motion::write(&mut bits, mvs, mw, mx, my, q)
            {
                continue;
            }
            let mut blocks = [[0i32; 64]; 6];
            for y in 0..16 {
                for x in 0..16 {
                    let i = ((my * 16 + y).min(h - 1) * w + (mx * 16 + x).min(w - 1)) * 4;
                    let (r, g, b) = (
                        i32::from(rgba[i]),
                        i32::from(rgba[i + 1]),
                        i32::from(rgba[i + 2]),
                    );
                    blocks[y / 8 * 2 + x / 8][y % 8 * 8 + x % 8] =
                        16 + ((66 * r + 129 * g + 25 * b + 128) >> 8);
                    let c = y / 2 * 8 + x / 2;
                    blocks[4][c] += -38 * r - 74 * g + 112 * b;
                    blocks[5][c] += 112 * r - 94 * g - 18 * b;
                }
            }
            let mut pattern = 0;
            let mut ends = [0; 6];
            let scan = &FF_WMV1_SCANTABLE[usize::from(vectors.is_none())];
            for (j, b) in blocks.iter_mut().enumerate() {
                if j >= 4 {
                    for x in b.iter_mut() {
                        *x = 128 + ((*x + 512) >> 10);
                    }
                }
                let scale = match codec {
                    Codec::Wmv2 => {
                        let step = wmv2_dc_scale(q, j < 4);
                        dct(b, q, step);
                        step
                    }
                    Codec::Wmv3 => {
                        let step = vc1_dc_scale(q);
                        if vectors.is_some() {
                            for sample in b.iter_mut() {
                                *sample -= 128;
                            }
                        }
                        vc1_transform(b, q, step);
                        step
                    }
                };
                // Without overlap both syntaxes use the same gradient
                // predictor with a scaled outer boundary of 1024.
                let pred = if let Some(planes) = &mut planes {
                    if j < 4 {
                        predict_inter(&mut planes[0], stride, 2 * mx + j % 2, 2 * my + j / 2, b[0])
                    } else {
                        predict_inter(&mut planes[j - 3], mw + 1, mx, my, b[0])
                    }
                } else {
                    let pred = dc.predict(my, mx, j, scale).0;
                    dc.store(my, mx, j, b[0] * scale);
                    pred
                };
                b[0] -= pred;
                ends[j] = scan.iter().rposition(|&i| b[i] != 0).unwrap_or(0);
                let mut flag = ends[j] != 0;
                if j < 4 && vectors.is_none() {
                    let p = (my * 2 + j / 2 + 1) * stride + mx * 2 + j % 2 + 1;
                    coded[p] = flag;
                    flag ^= if coded[p - stride - 1] == coded[p - stride] {
                        coded[p - 1]
                    } else {
                        coded[p - stride]
                    };
                }
                pattern = pattern * 2 + usize::from(flag);
            }
            if vectors.is_some() {
                bits.code(wmv_decoder::vc1_tables::intra_mv_code(pattern != 0));
                bits.put(0, 1); // ACPRED
                if pattern != 0 {
                    bits.code(wmv_decoder::vc1_tables::intra_cbp_code(pattern).unwrap());
                }
            } else {
                bits.code(FF_MSMP4_MB_I_TABLE[pattern]);
                bits.put(0, 1);
            }
            for (j, b) in blocks.iter().enumerate() {
                let n = b[0].unsigned_abs();
                bits.code(FF_MSMP4_DC_TABLES[0][usize::from(j >= 4)][n.min(119) as usize]);
                if n >= 119 {
                    bits.put(n, 8);
                }
                if n != 0 {
                    bits.put(u32::from(b[0] < 0), 1);
                }
                let mut run = 0;
                for k in 1..=ends[j] {
                    let v = b[scan[k]];
                    if v == 0 {
                        run += 1;
                    } else {
                        bits.coeff(codec, j >= 4, run, v, k == ends[j], q);
                        run = 0;
                    }
                }
            }
            ensure!(bits.data.len() <= 32 << 20, "WMV picture size limit");
        }
    }
    Ok(bits.data)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wmv2_roundtrip_timing_gradients_and_fragmented_frames() {
        let mut writer = WmvWriter::new([128, 96], 30000, 1001, 95).unwrap();
        for n in 0..3 {
            let mut rgba = Vec::new();
            for y in 0..96 {
                for x in 0..128 {
                    let v = if n == 2 {
                        ((x * 937 + y * 1337 + x * y * 59) % 256) as u8
                    } else {
                        (x * 2) as u8
                    };
                    rgba.extend([v, v, v, 255]);
                }
            }
            writer.push(&rgba).unwrap();
        }
        let out = writer.finish();
        let mut times = Vec::new();
        crate::asf::decode_video(
            std::io::Cursor::new(out),
            || false,
            |f| {
                assert_eq!([f.width, f.height], [128, 96]);
                if times.len() < 2 {
                    for x in 0..128 {
                        assert!(
                            (i32::from(f.rgba[x * 4]) - 2 * x as i32).abs() <= 6,
                            "x={x} got {}",
                            f.rgba[x * 4]
                        );
                    }
                }
                times.push(f.pts_ms);
                Ok(true)
            },
        )
        .unwrap();
        assert_eq!(times, [0, 33, 66]);
    }

    #[test]
    fn wmv3_skips_unchanged_blocks_and_refreshes_on_schedule() -> Result<()> {
        let mut writer = WmvWriter::new_wmv3([32, 16], 3, 1, 85)?;
        writer.set_compression(1, 0)?;
        let mut pixels = [230, 10, 10, 255].repeat(32 * 16);
        let mut markers = Vec::new();
        for i in 0..4 {
            if i == 1 {
                for row in pixels.chunks_exact_mut(32 * 4) {
                    row[64..].copy_from_slice(&[0, 10, 240, 255].repeat(16));
                }
            }
            let offset = writer.packets.len();
            writer.push(&pixels)?;
            markers.push(writer.packets[offset + 13]);
        }
        assert_eq!(markers, [0x81, 1, 1, 0x81]);
        let mut n = 0;
        crate::asf::decode_video(
            std::io::Cursor::new(writer.finish()),
            || false,
            |f| {
                assert!(f.rgba[0] > 190);
                assert!(f.rgba[24 * 4 + if n == 0 { 0 } else { 2 }] > 190);
                n += 1;
                Ok(true)
            },
        )?;
        assert_eq!(n, 4);
        Ok(())
    }

    #[test]
    fn wmv3_copies_moving_regions_in_both_vector_precisions() -> Result<()> {
        for quality in [10, 90] {
            let mut writer = WmvWriter::new_wmv3([64, 32], 30, 1, quality)?;
            writer.set_compression(1, 0)?;
            let make = |order: [u8; 8]| {
                let mut pixels = Vec::new();
                for y in 0..32 {
                    for x in 0..64 {
                        let level = order[y / 16 * 4 + x / 16];
                        pixels.extend_from_slice(&[level, level, level, 255]);
                    }
                }
                pixels
            };
            let a = [16, 48, 80, 112, 144, 176, 208, 240];
            let b = [48, 16, 112, 80, 176, 144, 240, 208];
            let frames = [a, b, b, a];
            for (i, order) in frames.into_iter().enumerate() {
                let start = writer.packets.len();
                writer.push(&make(order))?;
                assert_eq!(writer.packets[start + 13], if i == 0 { 0x81 } else { 1 });
            }
            let mut n = 0;
            crate::asf::decode_video(
                std::io::Cursor::new(writer.finish()),
                || false,
                |frame| {
                    for (i, level) in frames[n].iter().enumerate() {
                        let x = i % 4 * 16 + 8;
                        let y = i / 4 * 16 + 8;
                        assert!(frame.rgba[(y * 64 + x) * 4].abs_diff(*level) < 20);
                    }
                    n += 1;
                    Ok(true)
                },
            )?;
            assert_eq!(n, 4);
        }
        Ok(())
    }

    #[test]
    fn wmv3_main_intra_header_pixels_and_fractional_timestamps() -> Result<()> {
        use std::io::Cursor;
        for quality in [0, 50, 75, 100] {
            let mut writer = WmvWriter::new_wmv3([128, 96], 30000, 1001, quality)?;
            let mut pixels = Vec::new();
            for y in 0..96 {
                for x in 0..128 {
                    let v = (x + y) as u8;
                    pixels.extend([v, v, v, 255]);
                }
            }
            writer.push(&pixels)?;
            // Exercise run/level escapes, chroma coefficients and ASF fragmentation.
            for (i, p) in pixels.chunks_exact_mut(4).enumerate() {
                p[0] = (i * 97 + i / 128 * 23) as u8;
                p[1] = (i * 61) as u8;
                p[2] = (i * 19) as u8;
            }
            writer.push(&pixels)?;
            writer.push(&[255, 0, 0, 255].repeat(128 * 96))?;
            let data = writer.finish();
            let asf = wmv_decoder::asf::AsfFile::open(&mut Cursor::new(&data))?;
            let track = &asf.video_streams[0];
            assert_eq!(track.codec_four_cc, *b"WMV3");
            let seq = wmv_decoder::vc1::SequenceHeader::parse(&track.extra_data)?;
            assert_eq!(seq.profile, wmv_decoder::vc1::Profile::Main);
            assert_eq!(seq.max_b_frames, 0);
            if quality == 100 {
                assert!(asf.packet_count > 3);
            }
            let mut pts = Vec::new();
            crate::asf::decode_video(
                Cursor::new(data),
                || false,
                |f| {
                    match pts.len() {
                        0 => {
                            for (x, y) in [(0, 0), (55, 19), (119, 83)] {
                                let v = i32::from(f.rgba[(y * 128 + x) * 4]);
                                assert!(
                                    (v - (x + y) as i32).abs() < 14,
                                    "quality={quality} x={x} y={y} v={v}"
                                );
                            }
                        }
                        2 => assert!(f.rgba[0] > 240 && f.rgba[1] < 15 && f.rgba[2] < 15),
                        _ => {}
                    }
                    pts.push(f.pts_ms);
                    Ok(true)
                },
            )?;
            assert_eq!(pts, [0, 33, 66]);
        }
        Ok(())
    }
}
