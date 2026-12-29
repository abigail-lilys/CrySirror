// SPDX-License-Identifier: MPL-2.0
//! SortingLayer, Hash128, Mathf colour temperature and Time capture step,
//! following the 2019.4 Windows player.
//!
//! - Sorting layers are the TagManager's `m_SortingLayers` (name, unique
//!   id). A layer value is its index minus the index of the id-0
//!   ("Default") layer; id 0 is always valid and named "Default", unknown
//!   ids are invalid, value 0 and named "<unknown layer>"; unknown names
//!   map to id 0.
//! - `Hash128.Compute(string)` is SpookyHash V2 (128-bit, seeds 0) of the
//!   UTF-8 string; `ToString` prints the 16 bytes in memory order as
//!   lowercase hex, and `Parse` reads up to 16 hex byte pairs (invalid
//!   digits count as 0).
//! - `Mathf.CorrelatedColorTemperatureToRGB` clamps to [1000, 40000] K and
//!   evaluates the player's rational fits in kelvin / 1000.
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::bind::extras::{get_field, put_fields};
use crate::native::math::{boolean, f32_arg};
use crate::native::{Engine, R, Shared, host, text};
use crysirror_dotnet::clr::{Runtime, Value};

// ---------------------------------------------------------------- layers

fn default_index(e: &Engine) -> i32 {
    e.sorting_layers.iter().position(|(_, id)| *id == 0).map_or(0, |i| i as i32)
}

pub(crate) fn layer_value_from_id(e: &Engine, id: i32) -> i32 {
    if id == 0 {
        return 0;
    }
    e.sorting_layers.iter().position(|(_, u)| *u as i32 == id).map_or(0, |i| i as i32 - default_index(e))
}

pub(crate) fn name_to_id(e: &Engine, name: &str) -> i32 {
    if name.is_empty() {
        return 0;
    }
    e.sorting_layers.iter().find(|(n, _)| n == name).map_or(0, |(_, id)| *id as i32)
}

pub(crate) fn id_to_name(e: &Engine, id: i32) -> &str {
    if id == 0 {
        return "Default";
    }
    e.sorting_layers.iter().find(|(_, u)| *u as i32 == id).map_or("<unknown layer>", |(n, _)| n.as_str())
}

// Drawing and GraphicRaycaster must order by TagManager position, never by
// the (arbitrary, possibly high-bit-set) serialized layer identifier.
pub(crate) fn sorting_key(e: &Engine, fields: &Fields) -> (i32, i32) {
    let id = fields.int("m_SortingLayerID").unwrap_or(0) as i32;
    let order = fields.int("m_SortingOrder").unwrap_or(0) as i32;
    (layer_value_from_id(e, id), order)
}

pub(super) fn bind_sorting(vm: &mut Runtime, e: &Shared, ty: &'static str) {
    props::table(vm, e, ty, &[("sortingLayerID", "m_SortingLayerID", props::P::Int(0))]);
    if ty != super::sorting::SG || !e.since(2022, 3) {
        props::table(vm, e, ty, &[("sortingOrder", "m_SortingOrder", props::P::Int(0))]);
    }
    on(vm, e, ty, &["get_sortingLayerName"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let layer = props::with_fields(e, id, |f, _| f.int("m_SortingLayerID").unwrap_or(0) as i32)?;
        e.string(vm, id_to_name(e, layer))
    });
    on(vm, e, ty, &["set_sortingLayerName"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let layer = if a[1].is_null() { 0 } else { name_to_id(e, &text(vm, &a[1])?) };
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_SortingLayerID", managed::Value::Int(i64::from(layer)))
        })?;
        Ok(None)
    });
}

// ------------------------------------------------------------ SpookyHash

const SC_CONST: u64 = 0xdead_beef_dead_beef;

fn short_mix(h: &mut [u64; 4]) {
    let [mut h0, mut h1, mut h2, mut h3] = *h;
    h2 = h2.rotate_left(50); h2 = h2.wrapping_add(h3); h0 ^= h2;
    h3 = h3.rotate_left(52); h3 = h3.wrapping_add(h0); h1 ^= h3;
    h0 = h0.rotate_left(30); h0 = h0.wrapping_add(h1); h2 ^= h0;
    h1 = h1.rotate_left(41); h1 = h1.wrapping_add(h2); h3 ^= h1;
    h2 = h2.rotate_left(54); h2 = h2.wrapping_add(h3); h0 ^= h2;
    h3 = h3.rotate_left(48); h3 = h3.wrapping_add(h0); h1 ^= h3;
    h0 = h0.rotate_left(38); h0 = h0.wrapping_add(h1); h2 ^= h0;
    h1 = h1.rotate_left(37); h1 = h1.wrapping_add(h2); h3 ^= h1;
    h2 = h2.rotate_left(62); h2 = h2.wrapping_add(h3); h0 ^= h2;
    h3 = h3.rotate_left(34); h3 = h3.wrapping_add(h0); h1 ^= h3;
    h0 = h0.rotate_left(5); h0 = h0.wrapping_add(h1); h2 ^= h0;
    h1 = h1.rotate_left(36); h1 = h1.wrapping_add(h2); h3 ^= h1;
    *h = [h0, h1, h2, h3];
}

fn short_end(h: &mut [u64; 4]) {
    let [mut h0, mut h1, mut h2, mut h3] = *h;
    h3 ^= h2; h2 = h2.rotate_left(15); h3 = h3.wrapping_add(h2);
    h0 ^= h3; h3 = h3.rotate_left(52); h0 = h0.wrapping_add(h3);
    h1 ^= h0; h0 = h0.rotate_left(26); h1 = h1.wrapping_add(h0);
    h2 ^= h1; h1 = h1.rotate_left(51); h2 = h2.wrapping_add(h1);
    h3 ^= h2; h2 = h2.rotate_left(28); h3 = h3.wrapping_add(h2);
    h0 ^= h3; h3 = h3.rotate_left(9); h0 = h0.wrapping_add(h3);
    h1 ^= h0; h0 = h0.rotate_left(47); h1 = h1.wrapping_add(h0);
    h2 ^= h1; h1 = h1.rotate_left(54); h2 = h2.wrapping_add(h1);
    h3 ^= h2; h2 = h2.rotate_left(32); h3 = h3.wrapping_add(h2);
    h0 ^= h3; h3 = h3.rotate_left(25); h0 = h0.wrapping_add(h3);
    h1 ^= h0; h0 = h0.rotate_left(63); h1 = h1.wrapping_add(h0);
    *h = [h0, h1, h2, h3];
}

fn word(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().expect("8 bytes"))
}

fn spooky_short(data: &[u8], seed1: u64, seed2: u64) -> (u64, u64) {
    let len = data.len();
    let mut h = [seed1, seed2, SC_CONST, SC_CONST];
    let mut rest = data;
    if len > 15 {
        while rest.len() >= 32 {
            h[2] = h[2].wrapping_add(word(rest, 0));
            h[3] = h[3].wrapping_add(word(rest, 1));
            short_mix(&mut h);
            h[0] = h[0].wrapping_add(word(rest, 2));
            h[1] = h[1].wrapping_add(word(rest, 3));
            rest = &rest[32..];
        }
        if rest.len() >= 16 {
            h[2] = h[2].wrapping_add(word(rest, 0));
            h[3] = h[3].wrapping_add(word(rest, 1));
            short_mix(&mut h);
            rest = &rest[16..];
        }
    }
    h[3] = h[3].wrapping_add((len as u64) << 56);
    let byte = |i: usize, shift: u32| u64::from(rest[i]) << shift;
    let mut pad = [0u8; 16];
    pad[..rest.len()].copy_from_slice(rest);
    match rest.len() {
        0 => {
            h[2] = h[2].wrapping_add(SC_CONST);
            h[3] = h[3].wrapping_add(SC_CONST);
        }
        n @ 1..=7 => {
            let mut v = 0u64;
            for i in 0..n {
                v = v.wrapping_add(byte(i, 8 * i as u32));
            }
            h[2] = h[2].wrapping_add(v);
        }
        n => {
            h[2] = h[2].wrapping_add(word(&pad, 0));
            let mut v = 0u64;
            for i in 8..n {
                v = v.wrapping_add(byte(i, 8 * (i as u32 - 8)));
            }
            h[3] = h[3].wrapping_add(v);
        }
    }
    short_end(&mut h);
    (h[0], h[1])
}

fn mix(data: &[u64], s: &mut [u64; 12]) {
    const R: [u32; 12] = [11, 32, 43, 31, 17, 28, 39, 57, 55, 54, 22, 46];
    for i in 0..12 {
        s[i] = s[i].wrapping_add(data[i]);
        s[(i + 2) % 12] ^= s[(i + 10) % 12];
        s[(i + 11) % 12] ^= s[i];
        s[i] = s[i].rotate_left(R[i]);
        s[(i + 11) % 12] = s[(i + 11) % 12].wrapping_add(s[(i + 1) % 12]);
    }
}

fn end_partial(h: &mut [u64; 12]) {
    const R: [u32; 12] = [44, 15, 34, 21, 38, 33, 10, 13, 38, 53, 42, 54];
    for i in 0..12 {
        h[(i + 11) % 12] = h[(i + 11) % 12].wrapping_add(h[(i + 1) % 12]);
        h[(i + 2) % 12] ^= h[(i + 11) % 12];
        h[(i + 1) % 12] = h[(i + 1) % 12].rotate_left(R[i]);
    }
}

/// SpookyHash V2 (Bob Jenkins, public domain), 128-bit.
pub(crate) fn spooky128(data: &[u8], seed1: u64, seed2: u64) -> (u64, u64) {
    if data.len() < 192 {
        return spooky_short(data, seed1, seed2);
    }
    let mut s = [seed1, seed2, SC_CONST, seed1, seed2, SC_CONST, seed1, seed2, SC_CONST, seed1, seed2, SC_CONST];
    let blocks = data.len() / 96;
    let mut words = [0u64; 12];
    for b in 0..blocks {
        for (i, w) in words.iter_mut().enumerate() {
            *w = word(&data[b * 96..], i);
        }
        mix(&words, &mut s);
    }
    let rest = &data[blocks * 96..];
    let mut buf = [0u8; 96];
    buf[..rest.len()].copy_from_slice(rest);
    buf[95] = rest.len() as u8;
    for (i, w) in words.iter_mut().enumerate() {
        *w = word(&buf, i);
    }
    for i in 0..12 {
        s[i] = s[i].wrapping_add(words[i]);
    }
    end_partial(&mut s);
    end_partial(&mut s);
    end_partial(&mut s);
    (s[0], s[1])
}

pub(super) fn hash_bytes(vm: &Runtime, v: &Value) -> R<[u8; 16]> {
    let mut out = [0u8; 16];
    // Two 64-bit halves since 2020.1, four words before.
    if let Ok(low) = get_field(vm, v, "u64_0") {
        out[..8].copy_from_slice(&low.as_i64()?.to_le_bytes());
        out[8..].copy_from_slice(&get_field(vm, v, "u64_1")?.as_i64()?.to_le_bytes());
        return Ok(out);
    }
    for i in 0..4 {
        let w = get_field(vm, v, &format!("m_u32_{i}"))?.as_i32()? as u32;
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    Ok(out)
}

pub(super) fn put_hash(vm: &mut Runtime, out: &Value, b: [u8; 16]) -> R<()> {
    if get_field(vm, out, "u64_0").is_ok() {
        let half = |i: usize| Value::I64(i64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().expect("8 bytes")));
        return put_fields(vm, out, &[("u64_0", half(0)), ("u64_1", half(1))]);
    }
    let w = |i: usize| Value::I32(u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().expect("4 bytes")) as i32);
    put_fields(vm, out, &[("m_u32_0", w(0)), ("m_u32_1", w(1)), ("m_u32_2", w(2)), ("m_u32_3", w(3))])
}

fn hex(b: &[u8; 16]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn parse_hash(s: &str) -> [u8; 16] {
    let bytes = s.as_bytes();
    let pairs = if bytes.len() <= 32 { bytes.len() / 2 } else { 16 };
    let digit = |c: u8| match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        b'A'..=b'F' => c - b'A' + 10,
        _ => 0,
    };
    let mut out = [0u8; 16];
    for i in 0..pairs {
        out[i] = (digit(bytes[2 * i]) << 4) | digit(bytes[2 * i + 1]);
    }
    out
}

// ------------------------------------------------------ colour temperature

pub(crate) fn cct_to_rgb(kelvin: f32) -> [f32; 4] {
    let k = if kelvin >= 1000.0 { kelvin.min(40000.0) } else { 1000.0 } / 1000.0;
    let k2 = k * k;
    let clamp = |v: f32| if v >= 0.0 { v.min(1.0) } else { 0.0 };
    let r = if k >= 6.57 { clamp((k * 0.216422 + 1.35651 + k2 * 0.000633715) / (k * 0.918711 - 3.24223)) } else { 1.0 };
    let g = if k >= 6.57 {
        clamp((k * 734.616 + 1370.38 + k2 * 0.689955) / (k * 1699.87 - 4625.69))
    } else {
        clamp((k * 414.271 - 399.809 + k2 * 111.543) / (k * 164.143 + 2779.24 + k2 * 84.7356))
    };
    let b = if k <= 6.57 { clamp((348.963 - k * 523.53 + k2 * 183.62) / (2848.82 - k * 214.52 + k2 * 78.8614)) } else { 1.0 };
    [r, g, b, 1.0]
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const SL: &str = "UnityEngine.SortingLayer";
    on(vm, e, SL, &["GetSortingLayerIDsInternal"], 0, true, |e, vm, _| {
        let ids = e.sorting_layers.iter().map(|(_, id)| Value::I32(*id as i32)).collect();
        let ty = vm.builtin("System.Int32");
        Ok(Some(Value::Object(vm.new_array(ty, ids)?)))
    });
    on(vm, e, SL, &["GetLayerValueFromID"], 1, true, |e, _, a| Ok(Some(Value::I32(layer_value_from_id(e, a[0].as_i32()?)))));
    on(vm, e, SL, &["GetLayerValueFromName"], 1, true, |e, vm, a| {
        let name = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        let found = e.sorting_layers.iter().position(|(n, _)| *n == name);
        Ok(Some(Value::I32(found.map_or(0, |i| i as i32 - default_index(e)))))
    });
    on(vm, e, SL, &["NameToID"], 1, true, |e, vm, a| {
        let name = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        Ok(Some(Value::I32(name_to_id(e, &name))))
    });
    on(vm, e, SL, &["IDToName"], 1, true, |e, vm, a| { let id = a[0].as_i32()?; e.string(vm, id_to_name(e, id)) });
    on(vm, e, SL, &["IsValid"], 1, true, |e, _, a| {
        let id = a[0].as_i32()?;
        Ok(boolean(id == 0 || e.sorting_layers.iter().any(|(_, u)| *u as i32 == id)))
    });

    const H: &str = "UnityEngine.Hash128";
    on(vm, e, H, &["Compute_Injected"], 2, true, |_, vm, a| {
        let s = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        let (h1, h2) = spooky128(s.as_bytes(), 0, 0);
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&h1.to_le_bytes());
        b[8..].copy_from_slice(&h2.to_le_bytes());
        put_hash(vm, &a[1], b)?;
        Ok(None)
    });
    // Since 2020.1 a hash accumulates: its current value seeds the next one.
    fn append(vm: &mut Runtime, hash: &Value, data: &[u8]) -> R<Option<Value>> {
        let seed = hash_bytes(vm, hash)?;
        let half = |i: usize| u64::from_le_bytes(seed[i..i + 8].try_into().expect("8 bytes"));
        let (h1, h2) = spooky128(data, half(0), half(8));
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&h1.to_le_bytes());
        b[8..].copy_from_slice(&h2.to_le_bytes());
        put_hash(vm, hash, b)?;
        Ok(None)
    }
    fn span(start: &Value, count: &Value, size: &Value) -> R<(usize, usize)> {
        let word = |v: &Value| -> R<usize> { usize::try_from(v.as_i32()?).map_err(|_| host("negative hash range")) };
        let (start, count, size) = (word(start)?, word(count)?, word(size)?);
        Ok((start * size, count * size))
    }
    on(vm, e, H, &["ComputeFromString"], 2, true, |_, vm, a| {
        let s = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        append(vm, &a[1], s.as_bytes())
    });
    on(vm, e, H, &["ComputeFromPtr"], 5, true, |_, vm, a| {
        let (start, len) = span(&a[1], &a[2], &a[3])?;
        let data = if len == 0 { Vec::new() } else { vm.read_native(a[0].as_native_int()? as usize + start, len)? };
        append(vm, &a[4], &data)
    });
    on(vm, e, H, &["ComputeFromSpan"], 5, true, |_, vm, a| {
        let (start, len) = span(&a[1], &a[2], &a[3])?;
        let bytes = vm.span_image(&a[0])?;
        let data = bytes.get(start..start + len).ok_or_else(|| host("hash range outside its span"))?;
        append(vm, &a[4], data)
    });
    on(vm, e, H, &["ComputeFromArray"], 5, true, |_, vm, a| {
        let (start, len) = span(&a[1], &a[2], &a[3])?;
        let bytes = super::material::volume::array_bytes(vm, &a[0])?;
        let data = bytes.get(start..start + len).ok_or_else(|| host("hash range outside its array"))?;
        append(vm, &a[4], data)
    });
    on(vm, e, H, &["Parse_Injected", "INTERNAL_CALL_Parse"], 2, true, |_, vm, a| {
        let s = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        put_hash(vm, &a[1], parse_hash(&s))?;
        Ok(None)
    });
    on(vm, e, H, &["Internal_Hash128ToString_Injected", "Hash128ToStringImpl_Injected"], 1, true, |e, vm, a| { let b = hash_bytes(vm, &a[0])?; e.string(vm, &hex(&b)) });
    on(vm, e, H, &["Internal_Hash128ToString"], 4, true, |e, vm, a| {
        let mut b = [0u8; 16];
        for i in 0..4 {
            b[i * 4..i * 4 + 4].copy_from_slice(&(a[i].as_i32()? as u32).to_le_bytes());
        }
        e.string(vm, &hex(&b))
    });

    const M: &str = "UnityEngine.Mathf";
    on(vm, e, M, &["CorrelatedColorTemperatureToRGB_Injected", "INTERNAL_CALL_CorrelatedColorTemperatureToRGB"], 2, true, |e, vm, a| {
        let c = cct_to_rgb(f32_arg(&a[0])?);
        e.layouts.put_color(vm, &a[1], c)?;
        Ok(None)
    });

    // No log file is written and the player never runs in batch or
    // automated-test mode.
    const APP: &str = "UnityEngine.Application";
    on(vm, e, APP, &["get_consoleLogPath"], 0, true, |e, vm, _| e.string(vm, ""));
    on(vm, e, APP, &["get_isHumanControllingUs"], 0, true, |_, _, _| Ok(boolean(true)));

    const T: &str = "UnityEngine.Time";
    on(vm, e, T, &["get_captureDeltaTime"], 0, true, |e, _, _| Ok(Some(Value::F32(e.clock()?.capture_delta))));
    on(vm, e, T, &["set_captureDeltaTime"], 1, true, |e, _, a| {
        let v = f32_arg(&a[0])?.max(0.0);
        let mut c = e.clock.lock().map_err(|_| host("clock"))?;
        c.capture_delta = v;
        c.capture_rate = if v > 0.0 { (1.0 / v).round() as i32 } else { 0 };
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_hex_round_trips() {
        let b = parse_hash("0123456789abcdefFEDCBA9876543210");
        assert_eq!(hex(&b), "0123456789abcdeffedcba9876543210");
        assert_eq!(parse_hash("zz12")[..2], [0x00, 0x12]);
    }

    #[test]
    fn spooky_matches_the_reference_table() {
        // SpookyV2 TestResults: Hash32(buf[0..i], seed 0), buf[j] = j + 128.
        let buf: Vec<u8> = (0..8u32).map(|j| (j + 128) as u8).collect();
        let h32 = |n: usize| spooky128(&buf[..n], 0, 0).0 as u32;
        assert_eq!(h32(0), 0x6bf5_0919);
        assert_eq!(h32(1), 0x70de_1d26);
    }

    #[test]
    fn spooky_paths_are_consistent() {
        // Short and long paths differ; both are deterministic and seeded.
        let short = spooky128(b"hello", 0, 0);
        assert_eq!(short, spooky128(b"hello", 0, 0));
        assert_ne!(short, spooky128(b"hellp", 0, 0));
        let long: Vec<u8> = (0..300u32).map(|i| i as u8).collect();
        assert_ne!(spooky128(&long, 0, 0), spooky128(&long[..299], 0, 0));
    }

    #[test]
    fn colour_temperature_matches_the_fits() {
        // Below 6570 K red saturates; above it blue does.
        assert_eq!(cct_to_rgb(6500.0)[0], 1.0);
        let warm = cct_to_rgb(500.0);
        assert_eq!(warm, cct_to_rgb(1000.0));
        assert!(warm[2] < 0.01 && warm[3] == 1.0);
        let cold = cct_to_rgb(90000.0);
        assert_eq!(cold, cct_to_rgb(40000.0));
        assert!(cold[2] == 1.0 && cold[0] < 1.0);
    }
}
