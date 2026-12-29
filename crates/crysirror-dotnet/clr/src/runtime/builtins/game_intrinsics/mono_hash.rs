// SPDX-License-Identifier: MPL-2.0
//! Mono shipped different ordinal string hashes in the legacy and later players.
use super::*;

type HashString = fn(&[u16]) -> i32;

fn length_31(text: &[u16]) -> i32 {
    text.iter().fold(0i32, |acc, unit| {
        acc.wrapping_mul(31).wrapping_add(i32::from(*unit))
    })
}

fn nul_terminated_33(text: &[u16]) -> i32 {
    let mut pair = [5381i32; 2];
    for (i, &unit) in text.iter().take_while(|&&unit| unit != 0).enumerate() {
        let acc = &mut pair[i & 1];
        *acc = acc.wrapping_mul(33) ^ i32::from(unit);
    }
    pair[0].wrapping_add(pair[1].wrapping_mul(1_566_083_941))
}

fn unknown() -> Error {
    Error::Unsupported(
        "unrecognized installed mscorlib System.String.GetHashCode implementation".into(),
    )
}

fn select(core: &Assembly) -> Result<HashString> {
    let owner = core
        .types
        .iter()
        .find(|ty| ty.namespace == "System" && ty.name == "String")
        .ok_or_else(unknown)?;
    let method = owner
        .methods
        .iter()
        .filter_map(|&token| core.method(token).ok())
        .find(|method| {
            method.name == "GetHashCode" && method.signature == signature(true, vec![], TypeSig::I4)
        })
        .and_then(|method| method.body.as_ref())
        .ok_or_else(unknown)?;
    if !method.exception_clauses.is_empty() {
        return Err(unknown());
    }
    if let [0x02, 0x28, t0, t1, t2, t3, 0x2a] = method.code[..] {
        return select_forwarded(core, owner.token, u32::from_le_bytes([t0, t1, t2, t3]));
    }
    let (pointer, call, length) = match method.code.len() {
        85 => (3, 10, None),    // alternating 33*x XOR char, ending at the first zero
        89 => (5, 7, Some(18)), // 31*x + char, includes embedded zeros
        _ => return Err(unknown()),
    };
    let mut il = method.code.clone();
    let token_at =
        |il: &[u8], i| u32::from_le_bytes(il[i..i + 4].try_into().expect("validated method size"));
    let callee = core.method(token_at(&il, call))?;
    if callee.name != "get_OffsetToStringData"
        || core.type_name(callee.owner)? != "System.Runtime.CompilerServices.RuntimeHelpers"
        || callee.signature != signature(false, vec![], TypeSig::I4)
    {
        return Err(unknown());
    }
    il[call..call + 4].fill(0);
    if let Some(offset) = length {
        let field = core.field(token_at(&il, offset))?;
        if field.owner != owner.token || field.name != "length" || field.ty != TypeSig::I4 {
            return Err(unknown());
        }
        il[offset..offset + 4].fill(0);
    }
    // Only compiler token relocation and signed/unsigned pointer conversion vary.
    // Match the entire remaining loop, including its conditions and constants.
    if !matches!(il[pointer], 0xd3 | 0xe0) {
        return Err(unknown());
    }
    il[pointer] = 0xd3;
    match strong_name_sha1(&[&il])? {
        [
            0x76,
            0xa2,
            0x30,
            0x22,
            0x33,
            0x2e,
            0x20,
            0x4d,
            0xa5,
            0x05,
            0x60,
            0x98,
            0x26,
            0x98,
            0x53,
            0x96,
            0xaf,
            0x32,
            0x01,
            0x37,
        ] => Ok(nul_terminated_33),
        [
            0x8c,
            0xaa,
            0x08,
            0x76,
            0xc3,
            0x2a,
            0xc9,
            0xb4,
            0x5d,
            0xc6,
            0xae,
            0x1b,
            0x04,
            0x76,
            0x8d,
            0xa2,
            0xfa,
            0xaf,
            0xd3,
            0xeb,
        ] => Ok(length_31),
        _ => Err(unknown()),
    }
}

/// `GetLegacyNonRandomizedHashCode` with `_firstChar`'s token cleared.
const FORWARDED_SHA1: [u8; 20] = [
    0x12, 0x4b, 0x07, 0x48, 0xc8, 0x4f, 0xd2, 0x63, 0xce, 0xb1,
    0xef, 0xd8, 0x56, 0x05, 0xeb, 0x18, 0xdb, 0x17, 0xb4, 0x83,
];

/// Class libraries from .NET Standard 2.1 on forward `GetHashCode` to the
/// same alternating hash under its own name.
fn select_forwarded(core: &Assembly, string: u32, token: u32) -> Result<HashString> {
    let callee = core.method(token)?;
    if callee.owner != string
        || callee.name != "GetLegacyNonRandomizedHashCode"
        || callee.signature != signature(true, vec![], TypeSig::I4)
    {
        return Err(unknown());
    }
    let body = callee.body.as_ref().ok_or_else(unknown)?;
    if !body.exception_clauses.is_empty() || body.code.len() != 72 {
        return Err(unknown());
    }
    let mut il = body.code.clone();
    let field = core.field(u32::from_le_bytes([il[2], il[3], il[4], il[5]]))?;
    if field.owner != string || field.name != "_firstChar" || field.ty != TypeSig::Char {
        return Err(unknown());
    }
    il[2..6].fill(0);
    if !matches!(il[8], 0xd3 | 0xe0) {
        return Err(unknown());
    }
    il[8] = 0xd3;
    if strong_name_sha1(&[&il])? != FORWARDED_SHA1 {
        return Err(unknown());
    }
    Ok(nul_terminated_33)
}

pub(super) fn hash(vm: &mut Runtime, text: &[u16]) -> Result<i32> {
    installed_string_hash(vm, text)?.ok_or_else(unknown)
}

pub(in crate::runtime) fn installed_string_hash(
    vm: &mut Runtime,
    text: &[u16],
) -> Result<Option<i32>> {
    if let Some((count, id, hash)) = vm.app_context_host.mono_string_hash {
        if count == vm.assemblies.len() && vm.assembly(id).is_ok() {
            return Ok(Some(hash(text)));
        }
    }
    let mut cores = vm
        .assemblies()
        .filter(|(_, a)| a.name.eq_ignore_ascii_case("mscorlib"));
    let Some((id, core)) = cores.next() else {
        return Ok(None);
    };
    if cores.next().is_some() {
        return Err(unknown());
    }
    drop(cores);
    let algorithm = select(core)?;
    vm.app_context_host.mono_string_hash = Some((vm.assemblies.len(), id, algorithm));
    Ok(Some(algorithm(text)))
}
