//! Native ABMP key records. Field names/strides are checked against
//! TABMPLayer10.LoadFromStream/ExportStringList; interpolation uses the engine
//! ScalarTween. Native records are never rendered to a private framebuffer.
use super::*;
mod compact;
mod legacy;
use compact::compact_key;
#[derive(Clone)]
pub(super) struct Animation {
    pub size: [u32; 2],
    pub depth: u32,
    pub motions: Vec<Motion>,
    pub capture_both: bool,
    /// `*value[n]` defaults in the same raw units the script writes through
    /// `exv`; the third field is the display scale applied by the value bank.
    pub external: [f32; 32],
    pub external_scale: [f32; 32],
    /// `*rep[0..31]=alias,value` symbolic aliases applied before numeric `exv`
    /// and `*value[n]` conversion (native TABMP header memo).
    pub external_aliases: Vec<(String, String)>,
    /// Header memo (TABMPData+3C), assigned to a list by `mem`.
    pub memo: String,
}
#[derive(Clone)]
pub(super) struct Motion {
    pub name: String,
    pub duration_ms: u64,
    pub layers: Vec<Track>,
}
#[derive(Clone)]
pub(super) struct Track {
    pub name: String,
    /// Native track+45 initializes its renderer enable slot (59DEC0) and
    /// independently gates its sound events (59EE58).
    pub enabled: bool,
    pub channel: u8,
    pub frames: Vec<[i32; 115]>,
}
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    wide: bool,
}
impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let end = self.at.checked_add(n).context("ABMP cursor overflow")?;
        ensure!(end <= self.b.len(), "truncated ABMP animation");
        let b = &self.b[self.at..end];
        self.at = end;
        Ok(b)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }
    fn int(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn text(&mut self) -> Result<String> {
        self.text_with_wide(self.wide)
    }
    fn text_with_wide(&mut self, wide: bool) -> Result<String> {
        let n = self.word()? as usize;
        ensure!(n <= 32768, "ABMP string size");
        if !wide {
            let bytes = self.take(n)?;
            if let Some(text) = encoding_rs::SHIFT_JIS
                .decode_without_bom_handling_and_without_replacement(bytes)
            {
                return Ok(text.into_owned());
            }
            return encoding_rs::GB18030
                .decode_without_bom_handling_and_without_replacement(bytes)
                .map(|s| s.into_owned())
                .context("ABMP string encoding");
        }
        let b = self.take(n * 2)?;
        String::from_utf16(
            &b.chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )
        .context("ABMP string encoding")
    }
    fn tag(&mut self) -> Result<String> {
        Ok(std::str::from_utf8(self.take(16)?)?
            .trim_end_matches('\0')
            .into())
    }
}
/// Native metadata uses Delphi number text. `*value` defaults and `exv` strings
/// may be written as hexadecimal integer literals (`$FFFFFF`); the native value
/// bank clamps to 0xFFFFFF, so keep the literal's numeric value instead of rejecting it.
fn parse_value(text: &str) -> Option<f32> {
    let text = text.trim();
    if let Ok(value) = text.parse::<f32>() {
        return Some(value);
    }
    let (negative, digits) = text
        .strip_prefix('-')
        .map_or((false, text), |rest| (true, rest));
    let Some(digits) = digits.strip_prefix('$') else {
        return crate::expression::parse_integer(text).map(|n| n as f32);
    };
    let value = i64::from_str_radix(digits, 16).ok()?;
    Some(if negative { -(value as f32) } else { value as f32 })
}

fn strip_ascii_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// Parses `*rep[0..31]=alias,replacement` declarations from the ABMP header memo
/// in slot order, matching the native 32-slot TABMP replacement table.
fn parse_external_aliases(metadata: &str) -> Vec<(String, String)> {
    let mut slots: [Option<(String, String)>; 32] = std::array::from_fn(|_| None);
    for line in metadata.lines().map(str::trim) {
        let Some(rest) = strip_ascii_prefix(line, "*rep[") else {
            continue;
        };
        let Some((index, rest)) = rest.split_once(']') else {
            continue;
        };
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let Ok(index) = index.trim().parse::<usize>() else {
            continue;
        };
        if index >= slots.len() {
            continue;
        }
        let Some((alias, replacement)) = rest.split_once(',') else {
            continue;
        };
        let alias = alias.trim();
        if alias.is_empty() {
            continue;
        }
        slots[index] = Some((alias.to_owned(), replacement.trim().to_owned()));
    }
    slots.into_iter().flatten().collect()
}

/// Resolves a TABMP external value string against `*rep` aliases (checking the
/// current bundle first, then the owning root bundle for nested ABMPs) and
/// parses decimal or `$` hex literals with Delphi `StrToFloatDef`/`StrToIntDef`
/// fallback to `default` for empty, non-numeric, or non-finite inputs.
pub(super) fn resolve_external(
    text: &str,
    aliases: &[(String, String)],
    fallback_aliases: &[(String, String)],
    default: f32,
) -> f32 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return default;
    }
    let mapped = aliases
        .iter()
        .chain(fallback_aliases.iter())
        .find(|(alias, _)| alias.eq_ignore_ascii_case(trimmed))
        .map(|(_, replacement)| replacement.as_str())
        .filter(|replacement| !replacement.is_empty())
        .unwrap_or(trimmed);
    parse_value(mapped)
        .filter(|value| value.is_finite())
        .unwrap_or(default)
}

impl Animation {
    pub fn parse(bytes: &[u8], wide: bool, section: &str) -> Result<Self> {
        let mut r = Reader {
            b: bytes,
            at: 0,
            wide,
        };
        r.text()?;
        // Native TABMPData.LoadFromStream header layouts:
        //   abdata10: name, width, height, count
        //   abdata11: name, width, height, total_time, memo, count
        //   abdata12: name, width, height, total_time, loop_begin, memo, count
        //   abdata13: name, version, width, height, total_time, loop_begin,
        //             [if version >= 1: cycle_time], memo, count
        //   abdata14: name, version, width, height, loop_begin, total_time,
        //             cycle_time, memo, count
        //   abdata15: name, version (<= 2), width, height,
        //             [if version >= 2: depth], memo, count
        // Only abdata15 version >= 2 serializes viewport depth (`sizedepth`);
        // earlier formats serialize motion timing fields in that slot instead.
        let positive_ms = |raw: u32| {
            let signed = raw as i32;
            (signed > 0).then_some(u64::from(raw))
        };
        let (size, depth, header_duration, metadata) = match section {
            "abdata10" => {
                let size = [r.int()?, r.int()?];
                (size, 0, None, String::new())
            }
            "abdata11" => {
                let size = [r.int()?, r.int()?];
                let total_time = r.int()?;
                (size, 0, positive_ms(total_time), r.text()?)
            }
            "abdata12" => {
                let size = [r.int()?, r.int()?];
                let total_time = r.int()?;
                let _loop_begin = r.int()?;
                (size, 0, positive_ms(total_time), r.text()?)
            }
            "abdata13" => {
                let version = r.int()? as i32;
                let size = [r.int()?, r.int()?];
                let total_time = r.int()?;
                let _loop_begin = r.int()?;
                if version >= 1 {
                    let _cycle_time = r.int()?;
                }
                (size, 0, positive_ms(total_time), r.text()?)
            }
            "abdata14" => {
                let _version = r.int()?;
                let size = [r.int()?, r.int()?];
                let _loop_begin = r.int()?;
                let total_time = r.int()?;
                let _cycle_time = r.int()?;
                (size, 0, positive_ms(total_time), r.text()?)
            }
            "abdata15" => {
                let version = r.int()? as i32;
                ensure!(
                    (0..=2).contains(&version),
                    "unsupported ABMP data version {version}"
                );
                let size = [r.int()?, r.int()?];
                let depth = if version >= 2 { r.int()? } else { 0 };
                (size, depth, None, r.text()?)
            }
            _ => bail!("unsupported ABMP data section {section}"),
        };
        ensure!(size.iter().all(|n| *n <= 8192), "ABMP viewport size");
        // Native TABMPData stores depth as an uncapped 3D Z-axis reference
        // length (only used as a float divisor for nested scale_z, never for
        // surface allocation). Shipped nested ABMPs author values like 10000;
        // keep a generous finite sanity bound well within exact f32 integers.
        ensure!(depth <= 1_000_000, "ABMP viewport depth");
        let capture_both = metadata
            .lines()
            .any(|line| line.trim().eq_ignore_ascii_case("*CaptureFadein=1"));
        let external_aliases = parse_external_aliases(&metadata);
        // `*value[n]=default[,unused][,scale]` declares the initial raw value
        // written through `exv` and the scale the animation applies to it.
        let mut external = [0.; 32];
        let mut external_scale = [1.; 32];
        for line in metadata.lines().map(str::trim) {
            let Some(rest) = strip_ascii_prefix(line, "*value[") else {
                continue;
            };
            let Some((index, rest)) = rest.split_once(']') else {
                continue;
            };
            let Some(rest) = rest.strip_prefix('=') else {
                continue;
            };
            let Ok(index) = index.trim().parse::<usize>() else {
                continue;
            };
            if index >= external.len() {
                continue;
            }
            let fields = rest.split(',').map(str::trim).collect::<Vec<_>>();
            let default = resolve_external(fields[0], &external_aliases, &[], 0.);
            let scale = fields
                .get(2)
                .filter(|value| !value.is_empty())
                .map_or(1., |value| resolve_external(value, &external_aliases, &[], 1.));
            external[index] = default;
            external_scale[index] = scale;
        }
        let count = r.byte()?;
        let mut motions = Vec::new();
        let mut total = 0;
        for _ in 0..count {
            let tag = r.tag()?;
            ensure!(
                tag == "abmotion10" || tag == "abmotion11" || tag == "abmotion12",
                "unsupported ABMP motion {tag}"
            );
            if tag != "abmotion10" {
                ensure!(r.int()? == 1, "ABMP motion revision");
            }
            let name = r.text_with_wide(tag != "abmotion10")?;
            let mut duration_ms = None;
            if tag != "abmotion10" {
                r.int()?;
                duration_ms = Some(u64::from(r.int()?));
            }
            if tag == "abmotion12" {
                r.int()?;
            }
            let n = r.byte()?;
            let mut layers = Vec::new();
            for _ in 0..n {
                let tag = r.tag()?;
                let layer_wide = matches!(
                    tag.as_str(),
                    "ablayer22" | "ablayer23" | "ablayer24" | "ablayer25"
                );
                let name = r.text_with_wide(layer_wide)?;
                // The oldest layer records have no enabled flag: the two
                // bytes after the name are the key count and channel. Their
                // key records are shorter prefixes of the 162-byte compact
                // record (56/57/92 bytes).
                let (enabled, count, channel, stride) = if matches!(
                    tag.as_str(),
                    "ablayer10" | "ablayer12" | "ablayer13" | "ablayer14"
                ) {
                    let count = r.byte()? as usize;
                    let channel = r.byte()?;
                    let stride = match tag.as_str() {
                        "ablayer10" => 56,
                        "ablayer12" | "ablayer13" => 57,
                        "ablayer14" => 92,
                        _ => unreachable!(),
                    };
                    (true, count, channel, stride)
                } else {
                    let enabled = r.byte()? != 0;
                    let count = if matches!(
                        tag.as_str(),
                        "ablayer15"
                            | "ablayer16"
                            | "ablayer17"
                            | "ablayer18"
                            | "ablayer20"
                            | "ablayer21"
                            | "ablayer22"
                            | "ablayer23"
                            | "ablayer24"
                    ) {
                        r.byte()? as usize
                    } else {
                        r.int()? as usize
                    };
                    let channel = r.byte()?;
                    let stride = match tag.as_str() {
                        "ablayer15" => 92,
                        "ablayer16" => 145,
                        "ablayer17" | "ablayer18" => 162,
                        "ablayer20" | "ablayer21" | "ablayer22" | "ablayer23" | "ablayer24" => 440,
                        "ablayer25" => r.int()? as usize,
                        _ => bail!("unsupported ABMP layer layout {tag}"),
                    };
                    (enabled, count, channel, stride)
                };
                ensure!(
                    matches!(stride, 56 | 57 | 92 | 162 | 440 | 460)
                        || matches!(
                            (tag.as_str(), stride),
                            ("ablayer15", 92) | ("ablayer16", 145)
                        ),
                    "ABMP key stride {stride}"
                );
                ensure!(count <= 65536 && channel <= 3, "ABMP key/channel bounds");
                total += count;
                ensure!(total <= 65536, "ABMP animation key budget");
                let mut frames = Vec::with_capacity(count);
                for _ in 0..count {
                    let raw = r.take(stride)?;
                    let mut values = match tag.as_str() {
                        // Oldest records are the leading bytes of the compact
                        // 162-byte record; the untouched tail keeps its zero
                        // defaults so compact_key can promote them.
                        "ablayer10" | "ablayer12" | "ablayer13" => {
                            let mut packed = [0_u8; 162];
                            packed[..stride].copy_from_slice(raw);
                            compact_key(&packed)?
                        }
                        "ablayer14" | "ablayer15" | "ablayer16" | "ablayer17" => {
                            let legacy_tag = if tag == "ablayer14" {
                                "ablayer15"
                            } else {
                                tag.as_str()
                            };
                            legacy::upgrade(legacy_tag, raw)?
                        }
                        _ if stride == 162 => compact_key(raw)?,
                        _ => {
                            let mut values = [0; 115];
                            for (i, word) in raw.chunks_exact(4).enumerate() {
                                values[i] = i32::from_le_bytes(word.try_into()?);
                            }
                            values
                        }
                    };
                    if stride < 460
                        && !matches!(
                            tag.as_str(),
                            "ablayer15" | "ablayer16" | "ablayer17" | "ablayer24"
                        )
                    {
                        // Native 5B43E0 / 5B441C upgrades. V20 predates the
                        // flags field; V23 has already remapped it.
                        if tag == "ablayer20" {
                            values[94] = 6;
                            values[95] = 62;
                            values[96] = 3;
                        }
                        if tag != "ablayer23" && matches!(values[1] as u8, 3 | 4 | 7 | 13 | 18 | 19)
                        {
                            values[97] = values[10];
                            values[10] = 0;
                        }
                        if tag != "ablayer23" {
                            let old = values[94];
                            values[94] = if old & 1 != 0 { 3 } else { 0 }
                                | if old & 2 != 0 { 4 } else { 0 }
                                | if old & 4 != 0 { 8 } else { 0 };
                        }
                        if matches!(values[1] as u8, 20 | 21) {
                            values[103] = 50;
                        }
                    }
                    ensure!(values[0] >= 0, "ABMP negative key time");
                    ensure!(
                        frames.last().is_none_or(|p: &[i32; 115]| p[0] <= values[0]),
                        "ABMP unsorted key times"
                    );
                    frames.push(values);
                }
                if stride < 460 {
                    let finish_tag = if tag == "ablayer14" {
                        "ablayer15"
                    } else {
                        tag.as_str()
                    };
                    legacy::finish(finish_tag, channel, &mut frames);
                }
                layers.push(Track {
                    name,
                    enabled,
                    channel,
                    frames,
                });
            }
            let duration_ms = duration_ms.or(header_duration).unwrap_or_else(|| {
                layers
                    .iter()
                    .filter_map(|t| t.frames.last())
                    .map(|k| k[0] as u64)
                    .max()
                    .unwrap_or(0)
            });
            ensure!(duration_ms <= 86_400_000, "QLIE motion duration limit");
            motions.push(Motion {
                name,
                layers,
                duration_ms,
            });
        }
        ensure!(r.at == bytes.len(), "ABMP animation trailing data");
        Ok(Self {
            size,
            depth,
            motions,
            capture_both,
            external,
            external_scale,
            external_aliases,
            memo: metadata,
        })
    }
}
pub(super) fn easing(mode: i32) -> Result<crysirror_scene::layer::Easing> {
    easing_with_strength(mode, 100)
}
/// Native 5CFB7C dispatch; strength is scaled by 0.01 before the curve.
/// Names in old script constant tables differ between player versions, so
/// dispatch follows the serialized numeric mode rather than those names.
pub(super) fn easing_with_strength(
    mode: i32,
    strength: i32,
) -> Result<crysirror_scene::layer::Easing> {
    use crysirror_image::progress_curve::{ProgressDirection as D, ProgressShape as S};
    use crysirror_scene::layer::Easing as E;
    let strength = f64::from(strength) * 0.01;
    let exponent = 1. + 1.4 * strength;
    let odd = ((strength * 100. + 0.5).trunc() as i64 | 1).max(2);
    let shape = match mode {
        0 => S::Steps { segments: 1 },
        1 => return Ok(E::Linear),
        2 => S::BSpline { strength },
        6 => bail!("QLIE noisy interpolation requires a retained procedural motion producer"),
        3 => S::Power {
            exponent,
            direction: D::Out,
        },
        4 => S::Power {
            exponent,
            direction: D::In,
        },
        7 => S::Power {
            exponent,
            direction: D::OutIn,
        },
        8 => S::Power {
            exponent,
            direction: D::InOut,
        },
        12 => S::Square {
            segments: ((strength * 100. + 0.5).trunc() as i64 & 0x0ffffffe)
                .max(2)
                .try_into()?,
        },
        13 => S::Triangle {
            segments: odd.try_into()?,
        },
        14 => S::Cosine {
            radians: 3.14159265 * odd as f64,
        },
        15..=20 => S::DampedCosine {
            exponent,
            radians: 3.14159265 * if matches!(mode, 17 | 18) { 1. } else { 4. },
            absolute: matches!(mode, 19 | 20),
            reverse: matches!(mode, 16 | 18 | 20),
        },
        21 => S::Steps {
            segments: ((strength * 100.).floor() as i64)
                .max(1)
                .checked_add(1)
                .context("QLIE step curve count")?
                .try_into()?,
        },
        // Script5CFB7C has no handlers for2-neighbour-free5/9/10/11;
        //its explicit native fallback immediately selects the destination.
        _ => S::End,
    };
    shape.validate()?;
    Ok(E::Progress { shape })
}
/// Native loop values below -1 preserve the previous loop policy. All other
/// negatives mean an unbounded restart, positives count additional passes.
pub(super) fn repeat(object: &Object, lane: &str, requested: i32) -> i32 {
    if requested >= -1 {
        requested
    } else {
        object
            .properties
            .get(lane)
            .and_then(|v| v.first())
            .and_then(|v| v.integer().ok())
            .unwrap_or(0)
    }
}
#[derive(Clone)]
pub(super) struct Sample {
    pub kind: u8,
    pub image: i32,
    pub nested_motion: usize,
    pub model_object: i32,
    pub model_morph_object: i32,
    pub model_morph_weight: f32,
    pub native_blend: u8,
    pub native_sampling: u8,
    pub absolute_dimensions: bool,
    pub snap_anchor: bool,
    pub native_depth: u8,
    pub mask: i32,
    pub mask_progress: f32,
    pub mask_power: f32,
    pub primary_rect: [f32; 4],
    pub secondary_rect: [f32; 4],
    pub particle_legacy: [f32; 8],
    pub particle_extra: [f32; 8],
    pub seek_end: u64,
    pub z: f32,
    pub scale_z: f32,
    pub anchor_z: f32,
    pub rotation_xy: [f32; 2],
    pub add: [f32; 3],
    pub seek: u64,
    pub position: [f32; 2],
    pub scale: [f32; 2],
    pub anchor: [f32; 2],
    pub tint: [f32; 4],
    pub rotation: f32,
    pub order: f32,
    pub blend: crysirror_scene::layer::Blend,
}
/// Native value banks (59D50C). Decode references before interpolation;
/// treating their tag as a coordinate produces a 268-million-pixel rectangle.
pub(super) struct Values {
    pub external: [f32; 32],
    pub elapsed: u64,
    pub size: [u32; 2],
    pub canvas: [u32; 2],
}
impl Values {
    pub(super) fn number(&self, n: i32, time: u64, key: u64, next: u64) -> Result<f32> {
        let values = self;
        let mut internal = [0.; 32];
        internal[0] = values.elapsed.min(0xffffff) as f32;
        internal[1] = values.elapsed.min(0xffffff) as f32;
        internal[2] = time.min(0xffffff) as f32;
        internal[3] = time.saturating_sub(key).min(0xffffff) as f32;
        internal[4] = if next > key {
            (time.saturating_sub(key) as f32 / (next - key) as f32).clamp(0., 1.) * 255.
        } else {
            0.
        };
        internal[7] = values.size[0] as f32;
        internal[8] = values.size[1] as f32;
        internal[9] = values.canvas[0] as f32;
        internal[10] = values.canvas[1] as f32;
        internal[11] = internal[7] * 0.5;
        internal[12] = internal[8] * 0.5;
        internal[13] = internal[9] * 0.5;
        internal[14] = internal[10] * 0.5;
        Ok(match n {
            0x10000000..=0x1000001f => values.external[(n - 0x10000000) as usize],
            // Native reset (59DDBC) uses unit scale AND unit offset in
            // this internal bank. The external bank starts at scale1/offset0.
            0x10000100..=0x1000011f => internal[(n - 0x10000100) as usize] + 1.,
            0x10000200..=0x1000021f => {
                bail!("QLIE animation generator value bank is not installed: {n:#x}")
            }
            // Native 59D50C / 59EC34 initialize the result to `n` and only
            // substitute the three bank ranges above; any other integer
            // `>= 0x10000000` falls through directly to the +-0xFFFFFF clamp
            // without erroring.
            n => n as f32,
        }
        .clamp(-16777215., 16777215.))
    }
}
pub(super) fn sample(
    track: &Track,
    time: u64,
    values: &Values,
    random: &mut animation_clock::RandomTable,
) -> Result<Option<Sample>> {
    use crysirror_scene::animation::ScalarTween;
    let index = track.frames.partition_point(|f| f[0] as u64 <= time);
    if index == 0 {
        return Ok(None);
    }
    let a = &track.frames[index - 1];
    let b = track.frames.get(index).unwrap_or(a);
    let number = |n: i32| values.number(n, time, a[0] as u64, b[0] as u64);
    let random = std::cell::RefCell::new(random);
    let interpolate = |points: [f32; 4], mode: i32, strength: i32| -> Result<f32> {
        use crysirror_image::progress_curve::{
            sample_four_point, sample_scalar_jitter, FourPointCurve as F, ProgressDirection,
            ProgressShape,
        };
        if mode == 0
            || mode == 11
            || !(0..=21).contains(&mode)
            || a[0] == b[0]
            || points.windows(2).all(|pair| pair[0] == pair[1])
        {
            //5AA568 suppresses interpolation (including RNG consumption)
            //when all four scalar controls are identical.
            return Ok(points[1]);
        }
        let raw = (time.saturating_sub(a[0] as u64) as f64 / (b[0] - a[0]) as f64).clamp(0., 1.);
        let strength = f64::from(strength) * 0.01;
        if let Some(curve) = match mode {
            2 => Some(F::BSpline),
            5 => Some(F::Hermite),
            9 => Some(F::TangentBezier),
            10 => Some(F::AlternatingBezier {
                odd: (index - 1) & 1 != 0,
            }),
            _ => None,
        } {
            return Ok(sample_four_point(curve, points.map(f64::from), raw, strength)? as f32);
        }
        if mode == 6 {
            let noise = random.borrow_mut().sample(0xffffff) as f64 / 16777215.;
            return Ok(sample_scalar_jitter(
                ProgressShape::Power {
                    exponent: 1. + 1.4 * strength,
                    direction: ProgressDirection::Out,
                },
                f64::from(points[1]),
                f64::from(points[2]),
                raw,
                20. * strength,
                noise,
            )? as f32);
        }
        Ok(ScalarTween::new(
            points[1],
            points[2],
            a[0] as u64,
            (b[0] - a[0]) as u64,
            easing_with_strength(mode, (strength * 100.).round() as i32)?,
        )?
        .sample(time))
    };
    let scalar = |field: usize, mode: usize| -> Result<f32> {
        let previous = track.frames.get(index.saturating_sub(2)).unwrap_or(a);
        let following = track.frames.get(index + 1).unwrap_or(b);
        interpolate(
            [
                number(previous[field])?,
                number(a[field])?,
                number(b[field])?,
                number(following[field])?,
            ],
            a[mode],
            number(a[mode + 1])?.round() as i32,
        )
    };
    let rgb = |color: i32| {
        [
            ((color >> 16) & 255) as f32,
            ((color >> 8) & 255) as f32,
            (color & 255) as f32,
        ]
    };
    let sample_rgb = |field: usize| -> Result<[f32; 3]> {
        let mut color = rgb(number(a[field])?.round() as i32);
        if a[45] != 0 && a[0] != b[0] {
            let previous = track.frames.get(index.saturating_sub(2)).unwrap_or(a);
            let following = track.frames.get(index + 1).unwrap_or(b);
            for (i, v) in color.iter_mut().enumerate() {
                *v = interpolate(
                    [
                        rgb(number(previous[field])?.round() as i32)[i],
                        *v,
                        rgb(number(b[field])?.round() as i32)[i],
                        rgb(number(following[field])?.round() as i32)[i],
                    ],
                    a[45],
                    number(a[46])?.round() as i32,
                )?;
            }
        }
        Ok(color)
    };
    let color = sample_rgb(48)?;
    let alpha = scalar(49, 45)?;
    let blend = blend(a[2]as u8);
    let tint = [color[0], color[1], color[2], alpha];
    let source_rect = [
        scalar(20, 18)?,
        scalar(21, 18)?,
        scalar(22, 18)?,
        scalar(23, 18)?,
        scalar(24, 18)?,
        scalar(25, 18)?,
        scalar(26, 18)?,
        scalar(27, 18)?,
    ];
    let selected_value=scalar(97,7)?;
    //5AC9B4 uses TRUNC then subtracts1 for every negative value.
    let selected=f64::from(selected_value.trunc())-if selected_value<0.{1.}else{0.};
    ensure!(selected.is_finite()&&selected>=i32::MIN as f64&&selected<=i32::MAX as f64,"QLIE object selector overflow");
    let selected_object=selected as i32;
    Ok(Some(Sample {
        kind: a[1] as u8,
        image: number(a[9])?.round() as i32,
        nested_motion: usize::try_from(selected_object).unwrap_or(usize::MAX),
        model_object: selected_object,
        model_morph_object: number(b[97])?.floor().clamp(0.,255.)as i32,
        model_morph_weight: if b[0]>a[0] {((time.saturating_sub(a[0]as u64)as f32)/(b[0]-a[0])as f32).clamp(0.,1.)}else{0.},
        native_blend: a[2] as u8,
        native_sampling: a[3] as u8,
        absolute_dimensions: a[102]as u8==1,
        snap_anchor: a[30]as u8==1,
        native_depth: a[4]as u8,
        mask: number(a[10])?.round() as i32,
        mask_progress: scalar(50, 45)?,
        mask_power: number(a[51])?,
        particle_legacy: source_rect,
        particle_extra: [
            scalar(107, 104)?,
            scalar(108, 104)?,
            scalar(109, 104)?,
            scalar(110, 104)?,
            scalar(111, 104)?,
            scalar(112, 104)?,
            scalar(113, 104)?,
            scalar(114, 104)?,
        ],
        seek_end: scalar(14, 11)?.max(0.) as u64,
        z: scalar(35, 31)?,
        scale_z: scalar(38, 31)?,
        anchor_z: number(a[103])?,
        rotation_xy: [scalar(39, 31)?, scalar(40, 31)?],
        primary_rect: source_rect[..4].try_into().unwrap(),
        secondary_rect: source_rect[4..].try_into().unwrap(),
        add: sample_rgb(47)?.map(|v| v / 255.),
        seek: scalar(13, 11)?.max(0.) as u64,
        position: [scalar(33, 31)?, scalar(34, 31)?],
        scale: [scalar(36, 31)?, scalar(37, 31)?],
        anchor: [number(a[28])?, number(a[29])?],
        tint,
        rotation: scalar(41, 31)?,
        order: number(a[42])?,
        blend,
    }))
}
///59D470 ->55E8EC ->538138. All ordinary native blend selectors
///produce odd raster IDs>=3: source alpha is retained and output alpha is
///overwritten with255 (5430A0's two packed OR masks). Unknown byte selectors
///take the original explicit Normal fallback after masking their high bit.
pub(super) fn blend(native:u8)->crysirror_scene::layer::Blend {
    use crysirror_image::rgb_lut::ConstantByteBlend as B;
    let mode=match native&0x7f {
        2=>B::Screen,3=>B::Multiply,4=>B::Difference,5=>B::Lighten,6=>B::Darken,
        7=>B::Add,8=>B::Subtract,9=>B::LinearBurn,10=>B::Exclusion,
        11=>B::Overlay,12=>B::HardLight,13=>B::LinearLight,14=>B::PinLight,
        _=>B::Normal,
    };
    crysirror_scene::layer::Blend::StoredByte{mode,force_source_opaque:false,force_output_opaque:true}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(out: &mut Vec<u8>, value: &str) {
        let units = value.encode_utf16().collect::<Vec<_>>();
        out.extend((units.len() as u16).to_le_bytes());
        for unit in units {
            out.extend(unit.to_le_bytes());
        }
    }

    #[test]
    fn external_value_metadata_defaults_and_scales() {
        let mut bytes = Vec::new();
        text(&mut bytes, "dump");
        bytes.extend(1280u32.to_le_bytes());
        bytes.extend(720u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(2u32.to_le_bytes());
        text(
            &mut bytes,
            "*value[0]=6400,0,0.1\r\n*value[1]=3100,0,0.1\r\n*value[2]=1\r\n\
             *value[3]=$FFFFFF\r\n*value[8]=$FFFFFF\r\n*value[9]=-1.5,0,$10\r\n",
        );
        bytes.push(0);
        let animation = Animation::parse(&bytes, true, "abdata12").expect("metadata");
        assert_eq!(animation.external[0], 6400.);
        assert_eq!(animation.external_scale[0], 0.1);
        assert_eq!(animation.external[1], 3100.);
        assert_eq!(animation.external[2], 1.);
        assert_eq!(animation.external_scale[2], 1.);
        // Native metadata accepts Delphi hexadecimal integer literals.
        assert_eq!(animation.external[3], 16_777_215.);
        assert_eq!(animation.external_scale[3], 1.);
        assert_eq!(animation.external[8], 16_777_215.);
        assert_eq!(animation.external_scale[8], 1.);
        assert_eq!(animation.external[9], -1.5);
        assert_eq!(animation.external_scale[9], 16.);
        assert!(animation.motions.is_empty());
    }

    #[test]
    fn metadata_rep_aliases_and_fallback_resolve_external_values() {
        let mut bytes = Vec::new();
        text(&mut bytes, "dump");
        bytes.extend(640u32.to_le_bytes());
        bytes.extend(480u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(2u32.to_le_bytes());
        text(
            &mut bytes,
            "*rep[0]=def,0\r\n*rep[1]=alpha,2\r\n*rep[2]=hexval,$10\r\n*value[0]=alpha,0,0.5\r\n*value[1]=unknown\r\n",
        );
        bytes.push(0);
        let anim = Animation::parse(&bytes, true, "abdata12").expect("rep metadata");
        assert_eq!(anim.external[0], 2.);
        assert_eq!(anim.external_scale[0], 0.5);
        assert_eq!(anim.external[1], 0.);
        assert_eq!(resolve_external("DEF", &anim.external_aliases, &[], 9.), 0.);
        assert_eq!(resolve_external("alpha", &anim.external_aliases, &[], 0.), 2.);
        assert_eq!(resolve_external("hexval", &[], &anim.external_aliases, 0.), 16.);
        assert_eq!(resolve_external("", &anim.external_aliases, &[], 0.), 0.);
        assert_eq!(resolve_external("unmapped", &anim.external_aliases, &[], 0.), 0.);
        assert_eq!(resolve_external("NaN", &anim.external_aliases, &[], 0.), 0.);
        assert_eq!(resolve_external("inf", &anim.external_aliases, &[], 0.), 0.);
        assert_eq!(resolve_external("-$20", &anim.external_aliases, &[], 0.), -32.);
    }

    /// `abdata12` stores width, height, total_time and loop_begin directly
    /// before the memo string, regardless of whether loop_begin equals 1.
    #[test]
    fn abdata12_header_starts_with_viewport_size() {
        for (width, loop_begin) in [(0u32, 0u32), (30, 0), (34, 1), (250, 0), (800, 1)] {
            let mut bytes = Vec::new();
            text(&mut bytes, "dump");
            bytes.extend(width.to_le_bytes());
            bytes.extend(600u32.to_le_bytes());
            bytes.extend(0u32.to_le_bytes());
            bytes.extend(loop_begin.to_le_bytes());
            text(&mut bytes, "");
            bytes.push(0);
            let animation = Animation::parse(&bytes, true, "abdata12")
                .unwrap_or_else(|error| panic!("width {width}: {error:#}"));
            assert_eq!(animation.size, [width, 600]);
            assert_eq!(animation.depth, 0);
            assert!(animation.motions.is_empty());
        }
    }

    /// `abdata10` has only viewport width/height before the motion count;
    /// `abdata11` adds total_time and a memo string before the motion count.
    #[test]
    fn older_abdata_headers_match_native_layout() {
        let mut bytes = Vec::new();
        text(&mut bytes, "dump");
        bytes.extend(800u32.to_le_bytes());
        bytes.extend(600u32.to_le_bytes());
        bytes.push(0);
        let animation = Animation::parse(&bytes, true, "abdata10").expect("abdata10");
        assert_eq!(animation.size, [800, 600]);
        assert_eq!(animation.depth, 0);
        assert!(animation.motions.is_empty());

        let mut bytes = Vec::new();
        text(&mut bytes, "dump");
        bytes.extend(800u32.to_le_bytes());
        bytes.extend(600u32.to_le_bytes());
        bytes.extend(500u32.to_le_bytes());
        text(&mut bytes, "*value[0]=3\r\n");
        bytes.push(0);
        let animation = Animation::parse(&bytes, true, "abdata11").expect("abdata11");
        assert_eq!(animation.size, [800, 600]);
        assert_eq!(animation.depth, 0);
        assert_eq!(animation.external[0], 3.);
        assert!(animation.motions.is_empty());
    }

    /// `abdata13`/`abdata14`/`abdata15` all start with a version word before
    /// width/height, but their trailing header fields differ:
    /// - `abdata13`: total_time, loop_begin, [if version >= 1: cycle_time], memo
    /// - `abdata14`: loop_begin, total_time, cycle_time (always 3), memo
    /// - `abdata15`: [if version >= 2: depth], memo (no depth or extra ints for v1)
    #[test]
    fn versioned_abdata_headers_match_native_layout() {
        let mut bytes = Vec::new();
        text(&mut bytes, "dump");
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(800u32.to_le_bytes());
        bytes.extend(600u32.to_le_bytes());
        bytes.extend(2000u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        text(&mut bytes, "");
        bytes.push(0);
        let animation = Animation::parse(&bytes, true, "abdata13").expect("abdata13 v0");
        assert_eq!(animation.size, [800, 600]);
        assert_eq!(animation.depth, 0);
        assert!(animation.motions.is_empty());

        let mut bytes = Vec::new();
        text(&mut bytes, "dump");
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(1280u32.to_le_bytes());
        bytes.extend(720u32.to_le_bytes());
        bytes.extend(3000u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        text(&mut bytes, "");
        bytes.push(0);
        let animation = Animation::parse(&bytes, true, "abdata13").expect("abdata13 v1");
        assert_eq!(animation.size, [1280, 720]);
        assert_eq!(animation.depth, 0);
        assert!(animation.motions.is_empty());

        let mut bytes = Vec::new();
        text(&mut bytes, "dump");
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(800u32.to_le_bytes());
        bytes.extend(600u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(1500u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        text(&mut bytes, "");
        bytes.push(0);
        let animation = Animation::parse(&bytes, true, "abdata14").expect("abdata14 v0");
        assert_eq!(animation.size, [800, 600]);
        assert_eq!(animation.depth, 0);
        assert!(animation.motions.is_empty());

        // abdata15 v1 has no depth field before the memo string and motion list.
        let mut bytes = Vec::new();
        text(&mut bytes, "NoName");
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(1280u32.to_le_bytes());
        bytes.extend(720u32.to_le_bytes());
        text(&mut bytes, "*value[0]=1\r\n");
        bytes.push(1);
        let mut mtag = [0u8; 16];
        mtag[..10].copy_from_slice(b"abmotion12");
        bytes.extend(mtag);
        bytes.extend(1u32.to_le_bytes());
        text(&mut bytes, "NoName");
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(5000u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.push(0);
        let animation = Animation::parse(&bytes, true, "abdata15").expect("abdata15 v1");
        assert_eq!(animation.size, [1280, 720]);
        assert_eq!(animation.depth, 0);
        assert_eq!(animation.external[0], 1.);
        assert_eq!(animation.motions.len(), 1);
        assert_eq!(animation.motions[0].name, "NoName");
        assert_eq!(animation.motions[0].duration_ms, 5000);

        // abdata15 v2 adds the viewport depth word between height and memo.
        let mut bytes = Vec::new();
        text(&mut bytes, "NoName");
        bytes.extend(2u32.to_le_bytes());
        bytes.extend(1280u32.to_le_bytes());
        bytes.extend(720u32.to_le_bytes());
        bytes.extend(500u32.to_le_bytes());
        text(&mut bytes, "");
        bytes.push(0);
        let animation = Animation::parse(&bytes, true, "abdata15").expect("abdata15 v2");
        assert_eq!(animation.size, [1280, 720]);
        assert_eq!(animation.depth, 500);
        assert!(animation.motions.is_empty());
    }

    #[test]
    fn abmp_viewport_depth_accepts_large_reference_z_and_rejects_corrupt_values() {
        let build = |depth: u32| {
            let mut bytes = Vec::new();
            text(&mut bytes, "NoName");
            bytes.extend(2u32.to_le_bytes());
            bytes.extend(1000u32.to_le_bytes());
            bytes.extend(500u32.to_le_bytes());
            bytes.extend(depth.to_le_bytes());
            text(&mut bytes, "");
            bytes.push(0);
            bytes
        };
        let animation =
            Animation::parse(&build(10_000), true, "abdata15").expect("depth 10000");
        assert_eq!(animation.size, [1000, 500]);
        assert_eq!(animation.depth, 10_000);

        let err = Animation::parse(&build(u32::MAX), true, "abdata15")
            .err()
            .expect("corrupt depth rejected");
        assert!(err.to_string().contains("ABMP viewport depth"), "{err:#}");
    }

    #[test]
    fn abdata_header_duration_and_per_tag_string_encoding_match_native() {
        let ansi = |out: &mut Vec<u8>, value: &str| {
            out.extend((value.len() as u16).to_le_bytes());
            out.extend_from_slice(value.as_bytes());
        };
        let tag = |out: &mut Vec<u8>, value: &str| {
            let mut raw = [0u8; 16];
            raw[..value.len()].copy_from_slice(value.as_bytes());
            out.extend(raw);
        };

        // abdata13 supplies header total_time for abmotion10 even when keys
        // extend past it, and abmotion10/ablayer21 use ANSI strings.
        let mut bytes = Vec::new();
        ansi(&mut bytes, "NoName");
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(1280u32.to_le_bytes());
        bytes.extend(720u32.to_le_bytes());
        bytes.extend(3000u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        ansi(&mut bytes, "");
        bytes.push(1);
        tag(&mut bytes, "abmotion10");
        ansi(&mut bytes, "NoName");
        bytes.push(1);
        tag(&mut bytes, "ablayer21");
        ansi(&mut bytes, "Capture");
        bytes.push(1); // enabled
        bytes.push(1); // count
        bytes.push(0); // channel
        let mut key = [0i32; 110];
        key[0] = 3500;
        for word in key {
            bytes.extend(word.to_le_bytes());
        }
        let anim = Animation::parse(&bytes, false, "abdata13").expect("abdata13 motion");
        assert_eq!(anim.motions.len(), 1);
        assert_eq!(anim.motions[0].name, "NoName");
        assert_eq!(anim.motions[0].duration_ms, 3000);
        assert_eq!(anim.motions[0].layers[0].name, "Capture");

        // abdata15 v1 with abmotion12 (UTF-16) hosting an ANSI ablayer21 alongside
        // a UTF-16 ablayer23 decodes each tag with its own native string encoding.
        let mut bytes = Vec::new();
        text(&mut bytes, "NoName");
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(1280u32.to_le_bytes());
        bytes.extend(720u32.to_le_bytes());
        text(&mut bytes, "");
        bytes.push(1);
        tag(&mut bytes, "abmotion12");
        bytes.extend(1u32.to_le_bytes());
        text(&mut bytes, "*Main");
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.push(2);
        tag(&mut bytes, "ablayer21");
        ansi(&mut bytes, "LegacyTrack");
        bytes.extend([1u8, 0, 0]);
        tag(&mut bytes, "ablayer23");
        text(&mut bytes, "WideTrack");
        bytes.extend([1u8, 0, 0]);
        let anim = Animation::parse(&bytes, true, "abdata15").expect("abdata15 mixed layers");
        assert_eq!(anim.motions[0].name, "*Main");
        assert_eq!(anim.motions[0].layers[0].name, "LegacyTrack");
        assert_eq!(anim.motions[0].layers[1].name, "WideTrack");
    }

    #[test]
    fn unrecognized_high_value_selectors_fall_through_to_native_clamp() {
        let mut external = [0.; 32];
        external[3] = 42.5;
        let values = Values {
            external,
            elapsed: 100,
            size: [1920, 1080],
            canvas: [1920, 1080],
        };
        assert_eq!(values.number(0x10000003, 0, 0, 0).unwrap(), 42.5);
        assert_eq!(values.number(0x10000107, 0, 0, 0).unwrap(), 1921.0);
        assert_eq!(values.number(0x10000108, 0, 0, 0).unwrap(), 1081.0);
        assert!(values.number(0x10000200, 0, 0, 0).is_err());
        // Native 59D50C / 59EC34 leave unrecognized selectors >= 0x10000000 as
        // their numeric value and clamp them to +-0xFFFFFF without erroring.
        assert_eq!(values.number(0x15000107, 0, 0, 0).unwrap(), 16_777_215.0);
        assert_eq!(values.number(0x15000108, 0, 0, 0).unwrap(), 16_777_215.0);
        assert_eq!(values.number(i32::MAX, 0, 0, 0).unwrap(), 16_777_215.0);
        assert_eq!(values.number(-20_000_000, 0, 0, 0).unwrap(), -16_777_215.0);
    }
}
