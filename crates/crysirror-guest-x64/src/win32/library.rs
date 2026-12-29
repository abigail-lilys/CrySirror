// SPDX-License-Identifier: MPL-2.0
//! Win64 imports and Baselib must resolve the same guest module and function.
//! No OS dynamic loader or host addresses are exposed to the guest.
use super::*;

const KERNEL: u64 = 0x7ffe_0000_0000;
const NTDLL: u64 = 0x7ffc_0000_0000;
const BCRYPT: u64 = 0x7ffd_0000_0000;
const USER32: u64 = 0x7ffb_0000_0000;
const INVALID: u64 = (-100i64) as u64;

pub(super) fn module(m: &mut Machine, path: &str, load: bool) -> Option<u64> {
    let lower = path.to_ascii_lowercase().replace('/', "\\");
    let name = lower
        .strip_prefix("c:\\windows\\system32\\")
        .unwrap_or(&lower);
    match name {
        "user32" | "user32.dll" if !m.user32.is_empty() => Some(USER32),
        "ntdll" | "ntdll.dll" => Some(NTDLL),
        "kernel32" | "kernel32.dll" => Some(KERNEL),
        "gameassembly" | "gameassembly.dll" | "c:\\game\\gameassembly.dll" if m.image.0 != 0 => {
            Some(m.image.0)
        }
        "bcrypt" | "bcrypt.dll" => {
            if load {
                m.bcrypt_refs = m.bcrypt_refs.checked_add(1)?;
            }
            (m.bcrypt_refs != 0).then_some(BCRYPT)
        }
        _ => None,
    }
}

pub(super) fn close(m: &mut Machine, handle: u64) -> bool {
    match handle {
        BCRYPT if m.bcrypt_refs > 0 => {
            m.bcrypt_refs -= 1;
            true
        }
        USER32 if !m.user32.is_empty() => true,
        KERNEL | NTDLL => true, // process lifetime
        h => h != 0 && h == m.image.0,
    }
}

pub(super) fn resolve(m: &mut Machine, handle: u64, name: &str) -> Option<u64> {
    if handle != 0 && handle == m.image.0 {
        return m.exports.get(name).copied();
    }
    let known = match handle {
        USER32 => return m.user32.get(name).copied(),
        NTDLL => matches!(name, "NtQueryDirectoryFile" | "NtCreateFile" | "RtlNtStatusToDosError"),
        KERNEL => matches!(
            name,
            "FlsAlloc"
                | "FlsFree"
                | "FlsGetValue"
                | "FlsSetValue"
                | "InitializeCriticalSectionEx"
                | "TryEnterCriticalSection"
                | "TryAcquireSRWLockExclusive"
                | "TryAcquireSRWLockShared"
                | "InitOnceExecuteOnce"
                | "InitOnceBeginInitialize"
                | "InitOnceComplete"
                | "WaitOnAddress"
                | "WakeByAddressSingle"
                | "WakeByAddressAll"
                | "LCMapStringEx"
                | "CompareStringEx"
                | "CompareStringOrdinal"
                | "GetLocaleInfoEx"
                | "GetUserDefaultLocaleName"
                | "GetSystemDefaultLocaleName"
                | "IsValidLocaleName"
                | "ResolveLocaleName"
                | "LCIDToLocaleName"
                | "LocaleNameToLCID"
                | "GetSystemTimePreciseAsFileTime"
                | "GetSystemTimeAsFileTime"
                | "GetTickCount64"
                | "SetThreadDescription"
        ),
        BCRYPT if m.bcrypt_refs > 0 => name == "BCryptGenRandom",
        _ => false,
    };
    known.then(|| m.stub(name))
}

// Baselib Win64 2021.3: the first error wins. +24 is nativeErrorCode,
// +40 is code, +44 is nativeErrorCodeType. Open returns -100 on failure.
fn fail(m: &mut Machine, at: u64, code: u32, os: u32) -> Res<()> {
    if m.r32(at + 40)? == 0 {
        let mut bytes = [0u8; 48];
        bytes[24..28].copy_from_slice(&os.to_le_bytes());
        bytes[40..44].copy_from_slice(&code.to_le_bytes());
        bytes[44] = u8::from(os != 0);
        m.write(at, &bytes)?;
    }
    Ok(())
}

pub(super) fn open(m: &mut Machine, ptr: u64, error: u64, wide: bool) -> Res<Out> {
    if m.r32(error + 40)? != 0 {
        return Ok(Out::Ret(INVALID));
    }
    if ptr == 0 {
        fail(m, error, 0x1000003, 0)?;
    } else {
        let path = if wide { m.wstr(ptr)? } else { m.cstr(ptr)? };
        if let Some(handle) = module(m, &path, true) {
            return Ok(Out::Ret(handle));
        }
        fail(m, error, 0x6000000, 126)?;
    }
    Ok(Out::Ret(INVALID))
}

pub(super) fn get(m: &mut Machine, handle: u64, ptr: u64, error: u64) -> Res<Out> {
    if m.r32(error + 40)? != 0 {
        return Ok(Out::Ret(0));
    }
    if ptr == 0 || handle == INVALID {
        fail(m, error, 0x1000003, 0)?;
    } else {
        let name = m.cstr(ptr)?;
        if let Some(address) = resolve(m, handle, &name) {
            return Ok(Out::Ret(address));
        }
        fail(m, error, 0x6000001, 127)?;
    }
    Ok(Out::Ret(0))
}

// ErrorState_Explain includes a terminating NUL in the required size even
// when the caller only queries the size. Diagnostics use the virtual Win32
// environment, not localized messages from the host.
pub(super) fn explain(m: &mut Machine, at: u64, output: u64, len: u32, verbosity: u32) -> Res<Out> {
    let code = m.r32(at + 40)?;
    let message = match code {
        0 => "Success",
        0x1000003 => "Invalid argument",
        0x6000000 => "Failed to open the requested dynamic library",
        0x6000001 => "The requested function was not found",
        _ => {
            return bad(format!(
                "Baselib_ErrorState_Explain: unknown error code {code:#x}"
            ));
        }
    };
    let mut text = format!("{message} (0x{code:08x})");
    if m.read(at + 44, 1)?[0] == 1 {
        let winerr = m.r32(at + 24)?;
        if verbosity == 1 {
            match winerr {
                126 => text.push_str(" - The specified module could not be found.\r\n"),
                127 => text.push_str(" - The specified procedure could not be found.\r\n"),
                _ => {}
            }
        }
        text.push_str(&format!(" (WinError:{winerr:08x})"));
    }
    if output != 0 && len > 0 {
        let mut copied = 0;
        let mut chunk = [0; 1024];
        while copied < len as usize {
            let n = chunk.len().min(len as usize - copied);
            chunk[..n].fill(0);
            let available = text
                .len()
                .min(len as usize - 1)
                .saturating_sub(copied)
                .min(n);
            if available > 0 {
                chunk[..available].copy_from_slice(&text.as_bytes()[copied..copied + available]);
            }
            let Some(dst) = output.checked_add(copied as u64) else {
                return bad("Baselib error buffer overflow");
            };
            m.write(dst, &chunk[..n])?;
            copied += n;
        }
    }
    Ok(Out::Ret(text.len() as u64 + 1))
}
