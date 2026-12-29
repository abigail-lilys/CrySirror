// SPDX-License-Identifier: MPL-2.0
//! The Win32 functions a GameAssembly.dll imports.
use crate::machine::*;
use crate::unwind;

/// A guest path relative to `C:\\game`, or `None` outside of it.
fn local(p: &str) -> Option<String> {
    let p = p.trim_start_matches("\\\\?\\").replace('\\', "/");
    let rel = match p.get(..7) {
        Some(head) if head.eq_ignore_ascii_case("c:/game")
            && (p.len() == 7 || p.as_bytes()[7] == b'/') => &p[7..],
        _ if p.contains(':') || p.starts_with('/') => return None,
        _ => &p,
    };
    let mut out: Vec<&str> = vec![];
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            _ if part.contains(':') => return None,
            _ => out.push(part),
        }
    }
    Some(out.join("/"))
}
fn err(m: &mut Machine, code: u32, v: u64) -> Res<Out> {
    let c = m.current;
    m.threads[c].error = code;
    Ok(Out::Ret(v))
}
mod adapters;
mod clock;
mod library;
mod find;
mod nt_directory;
mod files;
pub(crate) use clock::filetime;

fn copy_wide(m: &mut Machine, s: &str, at: u64, cap: u64) -> Res<Out> {
    let w: Vec<u16> = s.encode_utf16().chain([0]).collect();
    if cap < w.len() as u64 {
        return err(m, 122, w.len() as u64);
    }
    let b: Vec<u8> = w.iter().flat_map(|c| c.to_le_bytes()).collect();
    m.write(at, &b)?;
    Ok(Out::Ret(w.len() as u64 - 1))
}
fn wait(m: &mut Machine, w: Wait, ms: u64) -> Res<Out> {
    let c = m.current;
    m.threads[c].result = if ms & 0xffff_ffff == 0xffff_ffff {
        u64::MAX
    } else {
        ms & 0xffff_ffff
    };
    Ok(Out::Wait(w))
}
fn signalled(m: &Machine, id: usize, h: u64) -> bool {
    match m.objects.get(&h) {
        Some(Object::Event { set, .. }) => *set,
        Some(Object::Mutex { owner, .. }) => owner.is_none_or(|o| o == id),
        Some(Object::Semaphore { count, .. }) => *count > 0,
        Some(Object::Thread(t)) => m.threads[*t].done.is_some(),
        _ => false,
    }
}
fn acquire(m: &mut Machine, id: usize, h: u64) {
    match m.objects.get_mut(&h) {
        Some(Object::Event { manual: false, set }) => *set = false,
        Some(Object::Mutex { owner, count }) => {
            *owner = Some(id);
            *count += 1
        }
        Some(Object::Semaphore { count, .. }) => *count -= 1,
        _ => {}
    }
}
pub fn ready(m: &mut Machine, id: usize, w: &Wait) -> Res<Option<u64>> {
    Ok(match w {
        Wait::Yield => Some(0),
        Wait::Handles { handles, all: true } => {
            if handles.iter().all(|h| signalled(m, id, *h)) {
                for h in handles {
                    acquire(m, id, *h)
                }
                Some(0)
            } else {
                None
            }
        }
        Wait::Handles { handles, .. } => {
            handles.iter().position(|h| signalled(m, id, *h)).map(|i| {
                acquire(m, id, handles[i]);
                i as u64
            })
        }
        // Baselib returns a Boolean, unlike WaitForSingleObject's WAIT_OBJECT_0.
        Wait::Semaphore(h) => signalled(m, id, *h).then(|| {
            acquire(m, id, *h);
            1
        }),
        Wait::Critical(cs) => {
            if m.locks.contains_key(cs) {
                None
            } else {
                m.locks.insert(*cs, (id, 1));
                Some(0)
            }
        }
        Wait::Srw(at, shared) => {
            let v = m.srw.entry(*at).or_default();
            if *shared && *v >= 0 {
                *v += 1;
                Some(0)
            } else if !shared && *v == 0 {
                *v = -1;
                Some(0)
            } else {
                None
            }
        }
        Wait::Condition { var, cs } => {
            if m.signals.get(var).copied().unwrap_or(0) > 0 && !m.locks.contains_key(cs) {
                *m.signals.get_mut(var).unwrap() -= 1;
                m.locks.insert(*cs, (id, 1));
                Some(1)
            } else {
                None
            }
        }
        Wait::Address {
            addr,
            size,
            undesired,
        } => {
            let current = m.read(*addr, *size)?;
            if current != *undesired {
                Some(1)
            } else if m.address_wakes.get(addr).copied().unwrap_or(0) > 0 {
                *m.address_wakes.get_mut(addr).unwrap() -= 1;
                Some(1)
            } else {
                None
            }
        }
    })
}
fn locale(k: u32) -> Option<&'static str> {
    const DAYS: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    Some(match k {
        0x1004 => "1252",
        0xb => "437",
        0x59 => "en",
        0x5a => "US",
        0x5c => "en-US",
        0x1001 | 2 => "English",
        0x1002 | 6 => "United States",
        0xe | 0x16 => ".",
        0xf | 0x17 => ",",
        0x10 | 0x18 => "3;0",
        0x14 => "$",
        0x15 => "USD",
        0x19 | 0x1a => "2",
        0x50 => "",
        0x51 => "-",
        0x52 => "3",
        0x53 => "0",
        0x54 | 0x56 => "1",
        0x55 | 0x57 => "0",
        0x1f => "M/d/yyyy",
        0x20 => "dddd, MMMM d, yyyy",
        0x1003 => "h:mm:ss tt",
        0x28 => "AM",
        0x29 => "PM",
        0x1009 => "1",
        0x2a..=0x30 => DAYS[k as usize - 0x2a],
        0x31..=0x37 => &DAYS[k as usize - 0x31][..3],
        0x38..=0x43 => MONTHS[k as usize - 0x38],
        0x44..=0x4f => &MONTHS[k as usize - 0x44][..3],
        _ => return None,
    })
}
pub fn call(m: &mut Machine, name: &str) -> Res<Out> {
    let (a, b, c, d) = (m.arg(0)?, m.arg(1)?, m.arg(2)?, m.arg(3)?);
    let me = m.current;
    macro_rules! ret {
        ($v:expr) => {
            Ok(Out::Ret($v as u64))
        };
    }
    match name {
        "NtQueryDirectoryFile" => nt_directory::query(m, a, b, c, d),
        "NtCreateFile" => nt_directory::open(m, a, b as u32, c, d),
        "RtlNtStatusToDosError" => ret!(nt_directory::dos(a as u32)),
        "GetIfEntry" => adapters::entry(m, a),
        "GetNetworkParams" => adapters::parameters(m, a, b),
        "GetAdaptersAddresses" => adapters::enumerate(m, a as u32, b as u32, c, d),
        // CRT and process state.
        "GetSystemTimeAsFileTime" | "GetSystemTimePreciseAsFileTime" => {
            m.w64(a, filetime())?;
            ret!(0)
        }
        "GetThreadErrorMode" => ret!(m.threads[me].error_mode),
        "SetThreadErrorMode" => {
            let mode = a as u32;
            if mode & !0x8003 != 0 { return err(m,87,0); }
            if b != 0 { m.w32(b, m.threads[me].error_mode)?; }
            m.threads[me].error_mode = mode;
            ret!(1)
        }
        "GetCurrentThreadId" => ret!(0x1000 + 4 * me),
        "GetCurrentProcessId" => ret!(0x800),
        "GetCurrentProcess" => ret!(u64::MAX),
        "GetCurrentThread" => ret!(u64::MAX - 1),
        "?Baselib_Thread_GetCurrentThreadId@il2cpp_baselib@@YA_JXZ" => ret!(0x1000 + 4 * me),
        "QueryPerformanceCounter" => {
            m.w64(a, (m.boot_time.elapsed().as_nanos() / 100) as u64)?;
            ret!(1)
        }
        "QueryPerformanceFrequency" => {
            m.w64(a, 10_000_000)?;
            ret!(1)
        }
        "GetTickCount64" => ret!(m.boot_time.elapsed().as_millis() as u64),
        "GetTickCount" => ret!(m.boot_time.elapsed().as_millis() as u32),
        "GetSystemTime" | "GetLocalTime" => {
            let Some(stamp) = clock::to_system_time(filetime()) else {
                return err(m, 87, 0);
            };
            m.write(a, &stamp)?;
            ret!(0)
        }
        "SystemTimeToFileTime" => {
            let Some(value) = clock::from_system_time(&m.read(a, 16)?) else {
                return err(m, 87, 0);
            };
            m.w64(b, value)?;
            ret!(1)
        }
        "FileTimeToSystemTime" => {
            let Some(stamp) = clock::to_system_time(m.r64(a)?) else {
                return err(m, 87, 0);
            };
            m.write(b, &stamp)?;
            ret!(1)
        }
        "FileTimeToLocalFileTime" | "LocalFileTimeToFileTime" => {
            let v = m.r64(a)?;
            m.w64(b, v)?;
            ret!(1)
        }
        "OutputDebugStringA" | "OutputDebugStringW" => ret!(0),
        "SetThreadDescription" => ret!(0),
        "GetProcessAffinityMask" => {
            let mask = m.primary_group_mask();
            if b != 0 {
                m.w64(b, mask)?;
            }
            if c != 0 {
                m.w64(c, mask)?;
            }
            ret!(1)
        }
        // The scheduler delivers imports on the owner (group 0, CPU 0).
        "GetCurrentProcessorNumber" => ret!(0),
        "GetActiveProcessorGroupCount" | "GetMaximumProcessorGroupCount" => {
            ret!(u64::from(m.cpu_count().div_ceil(64)))
        }
        "GetActiveProcessorCount" | "GetMaximumProcessorCount" => {
            let group = a as u16;
            let cpus = m.cpu_count();
            if group == u16::MAX { return ret!(cpus); }
            let rest = cpus.saturating_sub(u32::from(group) * 64);
            if rest == 0 { return err(m, 87, 0); }
            ret!(u64::from(rest.min(64)))
        }
        "GetLogicalProcessorInformation" | "GetLogicalProcessorInformationEx" => err(m, 122, 0),
        "GetSystemTimes" => {
            // Windows includes idle time across all processors in
            // kernel time. The host's unrelated work is outside this clock.
            let wall = m.boot_time.elapsed().as_nanos() * u128::from(m.cpu_count());
            let idle = wall.saturating_sub(m.cpu_time.busy());
            for (p, ns) in [(a, idle), (b, idle + m.cpu_time.kernel), (c, m.cpu_time.user)] {
                if p != 0 { m.w64(p, (ns / 100) as u64)?; }
            }
            ret!(1)
        }
        "GetProcessTimes" | "GetThreadTimes" => {
            let (created, exited, cpu) = if name == "GetThreadTimes" {
                let thread = if a == u64::MAX - 1 {
                    &m.threads[me]
                } else if let Some(t) = m.threads.iter().find(|t| a != 0 && t.handle == a) {
                    t
                } else {
                    return err(m, 6, 0);
                };
                (thread.created, thread.exited, thread.cpu_time)
            } else if a == u64::MAX {
                (m.created, 0, m.cpu_time)
            } else {
                return err(m, 6, 0);
            };
            let user = m.arg(4)?;
            for (p, ticks) in [(b, created), (c, exited), (d, (cpu.kernel / 100) as u64), (user, (cpu.user / 100) as u64)] {
                if p != 0 { m.w64(p, ticks)?; }
            }
            ret!(1)
        }
        "GetModuleFileNameA" => {
            let s = if a == 0 {
                "C:\\game\\game.exe"
            } else {
                "C:\\game\\GameAssembly.dll"
            };
            copy_ansi(m, s, b, c)
        }
        "GetCurrentDirectoryA" => copy_ansi(m, "C:\\game", b, a),
        "GetTempPathA" => copy_ansi(m, "C:\\game\\Temp\\", b, a),
        "GetEnvironmentVariableA" => err(m, 203, 0),
        "GetFullPathNameA" => {
            let p = m.cstr(a)?;
            let p = if p.contains(':') {
                p
            } else {
                format!("C:\\game\\{p}")
            };
            copy_ansi(m, &p, c, b)
        }
        "IsProcessorFeaturePresent" => ret!(matches!(a, 6 | 10)),
        "IsDebuggerPresent" => ret!(0),
        "GetLastError" => ret!(m.threads[me].error),
        "SetLastError" => {
            m.threads[me].error = a as u32;
            ret!(0)
        }
        "EncodePointer" | "DecodePointer" => ret!(a),
        "SetUnhandledExceptionFilter" => ret!(0),
        "InitializeSListHead" => {
            m.w64(a, 0)?;
            m.w64(a + 8, 0)?;
            ret!(0)
        }
        "InterlockedFlushSList" => {
            let v = m.r64(a + 8)? & !15;
            m.w64(a, 0)?;
            m.w64(a + 8, 0)?;
            ret!(v)
        }
        "GetStartupInfoW" => {
            m.write(a, &[0; 104])?;
            m.w32(a, 104)?;
            ret!(0)
        }
        "GetStdHandle" => {
            let n = a as u32;
            ret!(m.handle(Object::Std(n)))
        }
        "SetStdHandle" => ret!(1),
        "GetFileType" => ret!(if matches!(m.objects.get(&a), Some(Object::File { .. } | Object::Directory { .. })) {
            1
        } else {
            2
        }),
        "GetConsoleMode" => err(m, 6, 0),
        "GetConsoleOutputCP" => ret!(65001),
        "GetCommandLineA" => ret!(m.new_cstr("C:\\game\\game.exe")?),
        "GetCommandLineW" => ret!(m.new_wstr("C:\\game\\game.exe")?),
        "GetEnvironmentStringsW" => ret!(m.alloc(8)?),
        "FreeEnvironmentStringsW" => ret!(1),
        "GetEnvironmentVariableW" => err(m, 203, 0),
        "SetEnvironmentVariableW" => ret!(1),
        "GetACP" | "GetOEMCP" => ret!(1252),
        "IsValidCodePage" => ret!(1),
        "GetCPInfo" => {
            m.write(b, &[0; 20])?;
            m.w32(b, if a as u32 == 65001 { 4 } else { 1 })?;
            m.write(b + 4, b"?")?;
            ret!(1)
        }
        "GetModuleFileNameW" => {
            let s = if a == 0 {
                "C:\\game\\game.exe"
            } else {
                "C:\\game\\GameAssembly.dll"
            };
            copy_wide(m, s, b, c)
        }
        "GetModuleHandleW" | "LoadLibraryExW" | "LoadLibraryW" => {
            let n = if a == 0 {
                String::new()
            } else {
                m.wstr(a)?.to_lowercase()
            };
            if a == 0 {
                ret!(0x1_4000_0000u64)
            } else if let Some(h) = library::module(m, &n, name != "GetModuleHandleW") {
                ret!(h)
            } else {
                err(m, 126, 0)
            }
        }
        "GetModuleHandleExW" => {
            let v = m.image.0;
            m.w64(c, if a & 4 != 0 { v } else { 0 })?;
            ret!(a & 4 != 0)
        }
        "FreeLibrary" => {
            if library::close(m,a) { ret!(1) } else { err(m,6,0) }
        }
        "GetProcAddress" => {
            if b <= 0xffff { return err(m,127,0); }
            let n = m.cstr(b)?;
            if let Some(address) = library::resolve(m,a,&n) {
                ret!(address)
            } else {
                err(m, 127, 0)
            }
        }
        "?Baselib_ErrorState_Explain@il2cpp_baselib@@YAIPEBUBaselib_ErrorState@1@QEADIW4Baselib_ErrorState_ExplainVerbosity@1@@Z" => library::explain(m,a,b,c as u32,d as u32),
        "?Baselib_DynamicLibrary_OpenUtf16@il2cpp_baselib@@YA?AUBaselib_DynamicLibrary_Handle@1@PEBGPEAUBaselib_ErrorState@1@@Z" => library::open(m,a,b,true),
        "?Baselib_DynamicLibrary_OpenUtf8@il2cpp_baselib@@YA?AUBaselib_DynamicLibrary_Handle@1@PEBDPEAUBaselib_ErrorState@1@@Z" => library::open(m,a,b,false),
        "?Baselib_DynamicLibrary_GetFunction@il2cpp_baselib@@YAPEAXUBaselib_DynamicLibrary_Handle@1@PEBDPEAUBaselib_ErrorState@1@@Z" => library::get(m,a,b,c),
        "?Baselib_DynamicLibrary_Close@il2cpp_baselib@@YAXUBaselib_DynamicLibrary_Handle@1@@Z" => {
            library::close(m,a);
            ret!(0)
        }
        "GetVersionExW" => {
            m.w32(a + 4, 10)?;
            m.w32(a + 8, 0)?;
            m.w32(a + 12, 19045)?;
            m.w32(a + 16, 2)?;
            m.write(a + 20, &[0; 256])?;
            ret!(1)
        }
        "GetSystemInfo" | "GetNativeSystemInfo" => {
            m.write(a, &[0; 48])?;
            m.w32(a, 9)?;
            m.w32(a + 4, 4096)?;
            m.w64(a + 8, 0x10000)?;
            m.w64(a + 16, 0x7ffe_ffff_ffff)?;
            m.w64(a + 24, m.primary_group_mask())?;
            m.w32(a + 32, m.cpu_count().min(64))?;
            m.w32(a + 36, 8664)?;
            m.w32(a + 40, 0x10000)?;
            ret!(0)
        }
        "GetComputerNameW" | "GetUserNameW" => {
            let n = m.r32(b)? as u64;
            let r = copy_wide(m, "player", a, n)?;
            m.w32(b, 7)?;
            let _ = r;
            ret!(1)
        }
        "GetCurrentDirectoryW" => copy_wide(m, "C:\\game", b, a),
        "GetTempPathW" => copy_wide(m, "C:\\game\\Temp\\", b, a),
        "GetProcessHeap" => ret!(0x10_0000),
        "HeapQueryInformation" => ret!(0),
        "HeapAlloc" => ret!(m.alloc(c)?),
        "GlobalAlloc" => ret!(m.alloc(b)?),
        "CoTaskMemAlloc" => ret!(m.alloc(a)?),
        "HeapFree" => {
            if c != 0 && !m.dealloc(c) {
                return bad(format!("HeapFree of unknown {c:#x}"));
            }
            ret!(1)
        }
        "GlobalFree" | "CoTaskMemFree" => {
            m.dealloc(a);
            ret!(0)
        }
        "HeapSize" => ret!(m.heap.get(&c).copied().unwrap_or(u64::MAX)),
        "HeapReAlloc" => {
            let n = m.heap.get(&c).copied().unwrap_or(0);
            let v = m.read(c, n.min(d) as usize)?;
            let at = m.alloc(d)?;
            m.write(at, &v)?;
            m.dealloc(c);
            ret!(at)
        }
        "VirtualAlloc" => {
            let kind = c as u32;
            if a != 0 && kind & 0x1000 != 0 {
                ret!(a & !0xfff)
            } else {
                ret!(m.region(b)?)
            }
        }
        "VirtualFree" => {
            if c & 0x8000 != 0 {
                m.release(a);
            }
            ret!(1)
        }
        "VirtualProtect" => {
            if d != 0 {
                m.w32(d, 4)?; // PAGE_READWRITE
            }
            ret!(1)
        }
        "VirtualQuery" => {
            let r = m
                .regions
                .range(..=a)
                .next_back()
                .map(|(s, n)| (*s, *n))
                .filter(|(s, n)| a < s + n);
            let (img, isz) = m.image;
            let page = a & !0xfff;
            let (base, size, state, prot, ty) = if let Some((s, n)) = r {
                (s, s + n - page, 0x1000, 4, 0x20000)
            } else if a >= img && a < img + isz {
                (img, img + isz - page, 0x1000, 4, 0x100_0000)
            } else {
                (0, 0x10000, 0x10000, 1, 0)
            };
            m.write(b, &[0; 48])?;
            m.w64(b, page)?;
            m.w64(b + 8, base)?;
            m.w32(b + 16, prot)?;
            m.w64(b + 24, size)?;
            m.w32(b + 32, state)?;
            m.w32(b + 36, prot)?;
            m.w32(b + 40, ty)?;
            ret!(48)
        }
        "TlsAlloc" | "FlsAlloc" => {
            m.tls.push(Some(()));
            ret!(m.tls.len() - 1)
        }
        "TlsFree" | "FlsFree" => ret!(1),
        "TlsGetValue" | "FlsGetValue" => {
            let t = m.threads[me].teb;
            let v = m.r64(t + 0x1480 + 8 * (a & 0xff))?;
            m.threads[me].error = 0;
            ret!(v)
        }
        "TlsSetValue" | "FlsSetValue" => {
            let t = m.threads[me].teb;
            m.w64(t + 0x1480 + 8 * (a & 0xff), b)?;
            ret!(1)
        }
        // Text.
        "MultiByteToWideChar" => {
            let at = c;
            let len = d as i32;
            let mut v = if len < 0 {
                let mut s = m.cstr_bytes(at)?;
                s.push(0);
                s
            } else {
                m.read(at, len as usize)?
            };
            let w: Vec<u16> = if a as u32 == 65001 {
                String::from_utf8_lossy(&v).encode_utf16().collect()
            } else {
                v.drain(..).map(u16::from).collect()
            };
            let (out, cap) = (m.arg(4)?, m.arg(5)? & 0xffff_ffff);
            if cap == 0 {
                return ret!(w.len());
            }
            if cap < w.len() as u64 {
                return err(m, 122, 0);
            }
            let b: Vec<u8> = w.iter().flat_map(|c| c.to_le_bytes()).collect();
            m.write(out, &b)?;
            ret!(w.len())
        }
        "WideCharToMultiByte" => {
            let len = d as i32;
            let mut w = vec![];
            if len < 0 {
                let mut p = c;
                loop {
                    let x = m.r16(p)?;
                    w.push(x);
                    if x == 0 {
                        break;
                    }
                    p += 2;
                }
            } else {
                for i in 0..len as u64 {
                    w.push(m.r16(c + 2 * i)?);
                }
            }
            let v: Vec<u8> = if a as u32 == 65001 {
                String::from_utf16_lossy(&w).into_bytes()
            } else {
                w.iter()
                    .map(|&x| if x < 256 { x as u8 } else { b'?' })
                    .collect()
            };
            let (out, cap) = (m.arg(4)?, m.arg(5)? & 0xffff_ffff);
            if cap == 0 {
                return ret!(v.len());
            }
            if cap < v.len() as u64 {
                return err(m, 122, 0);
            }
            m.write(out, &v)?;
            ret!(v.len())
        }
        "GetStringTypeW" => {
            for i in 0..c & 0xffff_ffff {
                let ch = m.r16(b + 2 * i)?;
                let k = char::from_u32(ch as u32).unwrap_or('\0');
                let mut t = 0u16;
                if k.is_uppercase() {
                    t |= 1
                }
                if k.is_lowercase() {
                    t |= 2
                }
                if k.is_ascii_digit() {
                    t |= 4
                }
                if k.is_whitespace() {
                    t |= 8
                }
                if k.is_ascii_punctuation() {
                    t |= 16
                }
                if k.is_control() {
                    t |= 32
                }
                if k == ' ' || k == '\t' {
                    t |= 64
                }
                if k.is_ascii_hexdigit() {
                    t |= 128
                }
                if k.is_alphabetic() {
                    t |= 256
                }
                m.write(d + 2 * i, &t.to_le_bytes())?;
            }
            ret!(1)
        }
        "LCMapStringEx" | "LCMapStringW" => {
            let mut w = vec![];
            let len = d as i32;
            if len < 0 {
                return bad("LCMapString of a terminated string");
            }
            for i in 0..len as u64 {
                w.push(m.r16(c + 2 * i)?);
            }
            let map = |x: u16| {
                let k = char::from_u32(x as u32).unwrap_or('\0');
                let r = if b & 0x200 != 0 {
                    k.to_uppercase().next()
                } else if b & 0x100 != 0 {
                    k.to_lowercase().next()
                } else {
                    Some(k)
                };
                r.filter(|r| (*r as u32) < 0x10000 && k != '\0')
                    .map_or(x, |r| r as u16)
            };
            let (out, cap) = (m.arg(4)?, m.arg(5)? & 0xffff_ffff);
            if cap == 0 {
                return ret!(w.len());
            }
            let v: Vec<u8> = w.into_iter().map(map).flat_map(u16::to_le_bytes).collect();
            m.write(out, &v)?;
            ret!(v.len() / 2)
        }
        "GetUserDefaultLCID" | "GetThreadLocale" => ret!(0x409),
        // Locks, waits and threads.
        "InitializeCriticalSection"
        | "InitializeCriticalSectionAndSpinCount"
        | "InitializeCriticalSectionEx"
        | "InitializeSRWLock"
        | "InitializeConditionVariable" => ret!(1),
        "DeleteCriticalSection" => {
            m.locks.remove(&a);
            ret!(0)
        }
        "EnterCriticalSection" => match m.locks.get_mut(&a) {
            None => {
                m.locks.insert(a, (me, 1));
                ret!(0)
            }
            Some((o, n)) if *o == me => {
                *n += 1;
                ret!(0)
            }
            _ => wait(m, Wait::Critical(a), u64::MAX),
        },
        "TryEnterCriticalSection" => match m.locks.get_mut(&a) {
            None => {
                m.locks.insert(a, (me, 1));
                ret!(1)
            }
            Some((o, n)) if *o == me => {
                *n += 1;
                ret!(1)
            }
            _ => ret!(0),
        },
        "LeaveCriticalSection" => {
            if let Some((_, n)) = m.locks.get_mut(&a) {
                *n -= 1;
                if *n == 0 {
                    m.locks.remove(&a);
                }
            }
            ret!(0)
        }
        "AcquireSRWLockExclusive" | "AcquireSRWLockShared" => {
            let w = Wait::Srw(a, name.ends_with("Shared"));
            match ready(m, me, &w)? {
                Some(_) => ret!(0),
                None => wait(m, w, u64::MAX),
            }
        }
        "TryAcquireSRWLockExclusive" | "TryAcquireSRWLockShared" => {
            let w = Wait::Srw(a, name.ends_with("Shared"));
            ret!(ready(m, me, &w)?.is_some())
        }
        "ReleaseSRWLockExclusive" => {
            m.srw.remove(&a);
            ret!(0)
        }
        "ReleaseSRWLockShared" => {
            if let Some(v) = m.srw.get_mut(&a) {
                *v -= 1;
            }
            ret!(0)
        }
        "InitOnceExecuteOnce" => {
            let state = m.r64(a)?;
            if state & 2 != 0 {
                if d != 0 {
                    m.w64(d, state & !3)?;
                }
                return ret!(1);
            }
            let ctx = if d != 0 { d } else { m.alloc(8)? };
            let ok = m.call(b, &[a, c, ctx])?;
            if ok != 0 {
                let val = m.r64(ctx)?;
                m.w64(a, (val & !3) | 2)?;
            }
            if d == 0 {
                m.dealloc(ctx);
            }
            ret!(ok != 0)
        }
        "InitOnceBeginInitialize" => {
            let state = m.r64(a)?;
            if state & 2 != 0 {
                m.w32(c, 0)?;
                if d != 0 {
                    m.w64(d, state & !3)?;
                }
                ret!(1)
            } else if b & 1 != 0 {
                // INIT_ONCE_CHECK_ONLY
                m.w32(c, 0)?;
                err(m, 0, 0)
            } else {
                m.w32(c, 1)?;
                ret!(1)
            }
        }
        "InitOnceComplete" => {
            if b & 4 == 0 {
                // Not INIT_ONCE_INIT_FAILED
                m.w64(a, (c & !3) | 2)?;
            }
            ret!(1)
        }
        "WaitOnAddress" => {
            let size = (c as usize).clamp(1, 8);
            let current = m.read(a, size)?;
            let undesired = m.read(b, size)?;
            if current != undesired {
                ret!(1)
            } else {
                wait(
                    m,
                    Wait::Address {
                        addr: a,
                        size,
                        undesired,
                    },
                    d,
                )
            }
        }
        "WakeByAddressSingle" | "WakeByAddressAll" => {
            let n = m
                .threads
                .iter()
                .filter(|t| matches!(&t.waiting, Some((Wait::Address { addr, .. }, _)) if *addr == a))
                .count() as u32;
            m.address_wakes.insert(
                a,
                if name.ends_with("All") {
                    n
                } else {
                    n.min(m.address_wakes.get(&a).copied().unwrap_or(0) + 1)
                },
            );
            ret!(0)
        }
        "SleepConditionVariableCS" => {
            m.locks.remove(&b);
            wait(m, Wait::Condition { var: a, cs: b }, c)
        }
        "WakeConditionVariable" | "WakeAllConditionVariable" => {
            let n = m
                .threads
                .iter()
                .filter(
                    |t| matches!(&t.waiting, Some((Wait::Condition { var, .. }, _)) if *var == a),
                )
                .count() as u32;
            m.signals.insert(
                a,
                if name.contains("All") {
                    n
                } else {
                    n.min(m.signals.get(&a).copied().unwrap_or(0) + 1)
                },
            );
            ret!(0)
        }
        "CreateEventW" => ret!(m.handle(Object::Event {
            manual: b as u32 != 0,
            set: c as u32 != 0
        })),
        "CreateMutexW" => ret!(m.handle(Object::Mutex {
            owner: (b as u32 != 0).then_some(me),
            count: (b as u32 != 0) as u32
        })),
        "CreateSemaphoreW" => ret!(m.handle(Object::Semaphore {
            count: b as i32 as i64,
            max: c as i32 as i64
        })),
        "SetEvent" | "ResetEvent" => {
            if let Some(Object::Event { set, .. }) = m.objects.get_mut(&a) {
                *set = name == "SetEvent";
            }
            ret!(1)
        }
        "ReleaseSemaphore" => {
            if let Some(Object::Semaphore { count, max }) = m.objects.get_mut(&a) {
                let old = *count;
                *count = (old + b as i32 as i64).min(*max);
                if c != 0 {
                    m.w32(c, old as u32)?;
                }
            }
            ret!(1)
        }
        "ReleaseMutex" => {
            if let Some(Object::Mutex { owner, count }) = m.objects.get_mut(&a) {
                *count -= 1;
                if *count == 0 {
                    *owner = None
                }
            }
            ret!(1)
        }
        "?Baselib_SystemSemaphore_Create@il2cpp_baselib@@YA?AUBaselib_SystemSemaphore_Handle@1@XZ" =>
        {
            ret!(m.handle(Object::Semaphore {
                count: 0,
                max: i64::MAX
            }))
        }
        "?Baselib_SystemSemaphore_CreateInplace@il2cpp_baselib@@YA?AUBaselib_SystemSemaphore_Handle@1@PEAX@Z" =>
        {
            ret!(m.handle(Object::Semaphore {
                count: 0,
                max: i64::MAX
            }))
        }
        "?Baselib_SystemSemaphore_TryAcquire@il2cpp_baselib@@YA_NUBaselib_SystemSemaphore_Handle@1@@Z" =>
        {
            let w = Wait::Semaphore(a);
            ret!(ready(m, me, &w)?.is_some())
        }
        "?Baselib_SystemSemaphore_TryTimedAcquire@il2cpp_baselib@@YA_NUBaselib_SystemSemaphore_Handle@1@I@Z" => {
            if !matches!(m.objects.get(&a), Some(Object::Semaphore { .. })) {
                return err(m, 6, 0);
            }
            let w = Wait::Semaphore(a);
            if ready(m, me, &w)?.is_some() { return ret!(1); }
            if b as u32 == 0 { return ret!(0); }
            m.threads[me].result = u64::from(b as u32);
            Ok(Out::Wait(w))
        }
        "?Baselib_Thread_YieldExecution@il2cpp_baselib@@YAXXZ" => wait(m, Wait::Yield, 0),
        "?Baselib_SystemSemaphore_Acquire@il2cpp_baselib@@YAXUBaselib_SystemSemaphore_Handle@1@@Z" => {
            wait(m, Wait::Semaphore(a), u64::MAX)
        }
        "?Baselib_SystemSemaphore_Release@il2cpp_baselib@@YAXUBaselib_SystemSemaphore_Handle@1@I@Z" =>
        {
            if let Some(Object::Semaphore { count, .. }) = m.objects.get_mut(&a) {
                *count += b as u32 as i64;
            }
            ret!(0)
        }
        "?Baselib_SystemSemaphore_Free@il2cpp_baselib@@YAXUBaselib_SystemSemaphore_Handle@1@@Z"
        | "?Baselib_SystemSemaphore_FreeInplace@il2cpp_baselib@@YAXUBaselib_SystemSemaphore_Handle@1@@Z" =>
        {
            m.objects.remove(&a);
            ret!(0)
        }
        "WaitForSingleObjectEx" => wait(
            m,
            Wait::Handles {
                handles: vec![a],
                all: false,
            },
            b,
        ),
        "WaitForMultipleObjectsEx" => {
            let mut handles = vec![];
            for i in 0..a & 0xff {
                handles.push(m.r64(b + 8 * i)?);
            }
            wait(
                m,
                Wait::Handles {
                    handles,
                    all: c as u32 != 0,
                },
                d,
            )
        }
        "Sleep" | "SleepEx" => {
            if a as u32 == 0 {
                wait(m, Wait::Yield, 0)
            } else {
                wait(
                    m,
                    Wait::Handles {
                        handles: vec![],
                        all: false,
                    },
                    a,
                )
            }
        }
        "SwitchToThread" => wait(m, Wait::Yield, 0),
        "CreateThread" => {
            let flags = m.arg(4)? as u32;
            let out = m.arg(5)?;
            let id = m.spawn(c, d, b, flags & 4 != 0)?;
            if out != 0 {
                m.w32(out, 0x1000 + 4 * id as u32)?;
            }
            ret!(m.threads[id].handle)
        }
        "ResumeThread" => {
            if let Some(Object::Thread(t)) = m.objects.get(&a) {
                let t = *t;
                m.threads[t].suspended = false;
            }
            ret!(1)
        }
        "SuspendThread" => match m.objects.get(&a) {
            Some(Object::Thread(t)) => {
                let t = *t;
                if t == me {
                    return bad("guest thread suspends itself");
                }
                ret!(std::mem::replace(&mut m.threads[t].suspended, true))
            }
            _ => err(m, 6, 0xffff_ffffu32 as u64),
        },
        "GetThreadContext" => {
            let Some(Object::Thread(t)) = m.objects.get(&a) else {
                return err(m, 6, 0);
            };
            let t = *t;
            let mine = m.vm.cpu.regs.clone();
            if t != me {
                m.vm.cpu.regs = m.threads[t].regs.clone();
            }
            let x = unwind::Context::capture(m);
            m.vm.cpu.regs = mine;
            x.store(m, b)?;
            ret!(1)
        }
        "SetThreadPriority" => ret!(1),
        "GetThreadPriority" => ret!(0),
        "GetExitCodeThread" => {
            let v = match m.objects.get(&a) {
                Some(Object::Thread(t)) => m.threads[*t].done.unwrap_or(259),
                _ => 259,
            };
            m.w32(b, v as u32)?;
            ret!(1)
        }
        "DuplicateHandle" => {
            let h = if b == u64::MAX - 1 {
                m.threads[me].handle
            } else {
                b
            };
            m.w64(d, h)?;
            ret!(1)
        }
        "FindFirstFileW" => find::first(m,a,b,0,0,0),
        "FindFirstFileExW" => {
            let flags = m.arg(5)? as u32;
            if m.arg(4)? != 0 { return err(m,87,u64::MAX); }
            find::first(m,a,c,b as u32,d as u32,flags)
        }
        "FindNextFileW" => find::next(m,a,b),
        "FindClose" => {
            if !matches!(m.objects.get(&a),Some(Object::Search(_))) { return err(m,6,0); }
            m.objects.remove(&a);
            ret!(1)
        }
        "CloseHandle" => {
            if !matches!(m.objects.get(&a), Some(Object::Thread(_))) {
                m.objects.remove(&a);
            }
            ret!(1)
        }
        "CoInitializeEx" | "CoUninitialize" => ret!(0),
        "CoGetContextToken" => {
            // An IUnknown standing for the apartment; it lives as long as the guest.
            let table = m.alloc(40)?;
            for (i, f) in [
                "IUnknown::QueryInterface",
                "IUnknown::AddRef",
                "IUnknown::Release",
                "IComThreadingInfo::GetCurrentApartmentType",
                "IComThreadingInfo::GetCurrentThreadType",
            ]
            .iter()
            .enumerate()
            {
                let s = m.stub(f);
                m.w64(table + 8 * i as u64, s)?;
            }
            let o = m.alloc(8)?;
            m.w64(o, table)?;
            m.w64(a, o)?;
            ret!(0)
        }
        "IUnknown::QueryInterface" => {
            m.w64(c, a)?;
            ret!(0)
        }
        "IComThreadingInfo::GetCurrentApartmentType" => {
            m.w32(b, 1)?;
            ret!(0)
        }
        "IComThreadingInfo::GetCurrentThreadType" => {
            m.w32(b, 0)?;
            ret!(0)
        }
        "IUnknown::AddRef" | "IUnknown::Release" => ret!(1),
        "CoCreateFreeThreadedMarshaler" => ret!(0x8000_4001u32),
        "ws2_32.dll#115" => {
            m.write(b, &[0; 408])?;
            m.write(b, &[2, 2, 2, 2])?;
            ret!(0)
        }
        "ws2_32.dll#116" => ret!(0),
        // Files, read only.
        "CreateDirectoryW" | "CreateDirectoryA" => {
            let path = if name.ends_with('W') { m.wstr(a)? } else { m.cstr(a)? };
            files::create_directory(m, &path)
        }
        "CreateFileW" | "CreateFileA" => {
            let path = if name.ends_with('W') { m.wstr(a)? } else { m.cstr(a)? };
            let mode = m.arg(4)? as u32;
            let flags = m.arg(5)? as u32;
            files::open(m, &path, b as u32, c as u32, mode, flags)
        }
        "GetFileAttributesW" | "GetFileAttributesA" => {
            let p = if name.ends_with('W') {
                m.wstr(a)?
            } else {
                m.cstr(a)?
            };
            let Some(s) = local(&p).and_then(|p| m.files.stat(&p)) else {
                return err(m, 2, 0xffff_ffffu32 as u64);
            };
            ret!(match s {
                Stat::Directory => 0x10,
                Stat::File(_) => 0x80,
            })
        }
        "GetFileSizeEx" => match m.objects.get(&a) {
            Some(Object::File { data, .. }) => {
                let n = data.len() as u64;
                m.w64(b, n)?;
                ret!(1)
            }
            _ => err(m, 6, 0),
        },
        "GetFileInformationByHandleEx" => files::info(m, a, b as u32, c, d as u32),
        // Each write is committed to the overlay before it reports success.
        "FlushFileBuffers" => match m.objects.get(&a) {
            Some(Object::File { access, .. }) if access & 2 != 0 => ret!(1),
            Some(Object::File { .. }) => err(m,5,0),
            _ => err(m,6,0),
        },
        "SetEndOfFile" => files::store(m,a,None),
        "WriteFile" if !matches!(m.objects.get(&a),Some(Object::Std(_))) => {
            if d != 0 { m.w32(d, 0)?; }
            if m.arg(4)? != 0 { return err(m, 87, 0); }
            files::store(m,a,Some((b,c as u32,d)))
        }
        "ReadFile" => {
            let Some(Object::File { data, pos, access, .. }) = m.objects.get_mut(&a) else {
                return err(m, 6, 0);
            };
            if *access & 1 == 0 { return err(m,5,0); }
            let s = (*pos as usize).min(data.len());
            let n = (c as u32 as usize).min(data.len() - s);
            let v = data[s..s + n].to_vec();
            *pos += n as u64;
            m.write(b, &v)?;
            if d != 0 {
                m.w32(d, n as u32)?;
            }
            ret!(1)
        }
        "WriteFile" | "WriteConsoleW" => {
            if !matches!(m.objects.get(&a), Some(Object::Std(_))) {
                return err(m, 5, 0);
            }
            let v = m.read(b, c as u32 as usize)?;
            eprint!("{}", String::from_utf8_lossy(&v));
            if d != 0 {
                m.w32(d, c as u32)?;
            }
            ret!(1)
        }
        "SetFilePointer" | "SetFilePointerEx" => {
            let ex = name.ends_with("Ex");
            let failure = if ex { 0 } else { u32::MAX as u64 };
            let displacement = if ex { b as i64 } else if c == 0 {
                b as i32 as i64
            } else {
                ((m.r32(c)? as i64) << 32) | b as u32 as i64
            };
            let Some(Object::File { data, pos, .. }) = m.objects.get_mut(&a) else {
                return err(m,6,failure);
            };
            let from = match d as u32 {
                0 => 0,
                1 => *pos as i64,
                2 => data.len() as i64,
                _ => return err(m,87,failure),
            };
            let Some(value) = from.checked_add(displacement) else { return err(m,87,failure) };
            if value < 0 { return err(m,131,failure); }
            if !ex && c == 0 && value > i64::from(u32::MAX) { return err(m,87,failure); }
            *pos = value as u64;
            if c != 0 {
                if ex { m.w64(c,value as u64)?; } else { m.w32(c,(value >> 32) as u32)?; }
            }
            if ex { ret!(1) } else { err(m,0,value as u32 as u64) }
        }
        "CreateFileMappingW" => match m.objects.get(&a) {
            Some(Object::File { data, .. }) => {
                let v = data.clone();
                ret!(m.handle(Object::Mapping(v)))
            }
            _ => err(m, 6, 0),
        },
        "MapViewOfFile" => {
            let Some(Object::Mapping(v)) = m.objects.get(&a) else {
                return err(m, 6, 0);
            };
            let v = v.clone();
            let off = ((c & 0xffff_ffff) << 32 | d & 0xffff_ffff) as usize;
            let n = m.arg(4)? as usize;
            let n = if n == 0 {
                v.len() - off
            } else {
                n.min(v.len() - off)
            };
            let at = m.region(n as u64)?;
            m.write(at, &v[off..off + n])?;
            ret!(at)
        }
        "UnmapViewOfFile" => ret!(m.release(a)),
        "GetFileAttributesExW" => {
            let p = m.wstr(a)?;
            let Some(s) = local(&p).and_then(|p| m.files.stat(&p)) else {
                return err(m, 2, 0);
            };
            let (kind, n) = match s {
                Stat::Directory => (0x10, 0),
                Stat::File(n) => (0x80, n),
            };
            m.write(c, &[0; 36])?;
            if let Some(path) = local(&p) {
                m.w64(c + 20, files::modified(m, &path))?;
            }
            m.w32(c, kind)?;
            m.w32(c + 28, (n >> 32) as u32)?;
            m.w32(c + 32, n as u32)?;
            ret!(1)
        }
        "GetLongPathNameW" | "GetLongPathNameA" => {
            if a == 0 || (b == 0 && c as u32 != 0) {
                return err(m, 87, 0);
            }
            let wide = name.ends_with('W');
            // Input and output can be the same buffer. The asset mount
            // exposes long names only, without an NTFS short-name index.
            let input = if wide { m.wstr(a)? } else { m.cstr(a)? };
            let Some(rel) = local(&input) else { return err(m, 3, 0) };
            if input.is_empty() {
                return err(m, 2, 0);
            }
            if !rel.is_empty() && m.files.stat(&rel).is_none() {
                let parent = rel.rsplit_once('/').map(|pair| pair.0);
                let code = if parent.is_some_and(|p| !matches!(m.files.stat(p), Some(Stat::Directory))) {
                    3
                } else {
                    2
                };
                return err(m, code, 0);
            }
            if wide {
                copy_wide(m, &input, b, c as u32 as u64)
            } else {
                copy_ansi(m, &input, b, c as u32 as u64)
            }
        }
        "GetFullPathNameW" => {
            let p = m.wstr(a)?;
            let p = if p.contains(':') {
                p
            } else {
                format!("C:\\game\\{p}")
            };
            copy_wide(m, &p, c, b)
        }
        "IsValidLocale" | "IsValidLocaleName" => ret!(1),
        "EnumSystemLocalesW" => ret!(1),
        "GetUserDefaultLocaleName" | "GetSystemDefaultLocaleName" => {
            copy_wide(m, "en-US", a, b)?;
            ret!(6)
        }
        "ResolveLocaleName" => {
            copy_wide(m, "en-US", b, c)?;
            ret!(6)
        }
        "LCIDToLocaleName" => {
            copy_wide(m, "en-US", b, c)?;
            ret!(6)
        }
        "LocaleNameToLCID" => ret!(0x409),
        "GetLocaleInfoW" | "GetLocaleInfoEx" => {
            let k = b as u32;
            let Some(text) = locale(k & 0xffff) else {
                return bad(format!("{name} {k:#x}"));
            };
            if k & 0x2000_0000 != 0 {
                if d > 0 {
                    m.w32(c, text.parse().unwrap_or(0))?;
                }
                return ret!(2);
            }
            if d == 0 {
                return ret!(text.len() + 1);
            }
            copy_wide(m, text, c, d)?;
            ret!(text.len() + 1)
        }
        "CompareStringOrdinal" => {
            let ignore = m.arg(4)? as u32 != 0;
            let mut x = read_wchars(m, a, b as i32)?;
            let mut y = read_wchars(m, c, d as i32)?;
            if ignore {
                for v in x.iter_mut().chain(&mut y) {
                    *v = char::from_u32(*v as u32)
                        .and_then(|ch| ch.to_uppercase().next())
                        .filter(|ch| (*ch as u32) < 65536)
                        .map_or(*v, |ch| ch as u16);
                }
            }
            ret!(match x.cmp(&y) {
                std::cmp::Ordering::Less => 1,
                std::cmp::Ordering::Equal => 2,
                _ => 3,
            })
        }
        "CompareStringW" | "CompareStringEx" => {
            let (p, n) = (m.arg(4)?, m.arg(5)? as i32);
            let mut x = read_wchars(m, c, d as i32)?;
            let mut y = read_wchars(m, p, n)?;
            if b & 1 != 0 {
                for v in x.iter_mut().chain(&mut y) {
                    *v = char::from_u32(*v as u32)
                        .and_then(|c| c.to_uppercase().next())
                        .filter(|c| (*c as u32) < 65536)
                        .map_or(*v, |c| c as u16)
                }
            }
            ret!(match x.cmp(&y) {
                std::cmp::Ordering::Less => 1,
                std::cmp::Ordering::Equal => 2,
                _ => 3,
            })
        }
        "GetTimeZoneInformation" | "GetDynamicTimeZoneInformation" => {
            if name == "GetDynamicTimeZoneInformation" {
                m.write(a, &[0; 432])?;
            } else {
                m.write(a, &[0; 172])?;
            }
            ret!(0)
        }
        "CryptAcquireContextW" => {
            m.w64(a, 0x55)?;
            ret!(1)
        }
        "CryptReleaseContext" => ret!(1),
        "CryptGenRandom" | "BCryptGenRandom" => {
            let cng = name == "BCryptGenRandom";
            if cng {
                // Only the system-preferred RNG is exposed, never a host handle.
                if d as u32 & !3 != 0 || (a != 0 && d & 2 != 0) || b == 0 {
                    return Ok(Out::Ret(0xc000000d));
                }
                if a != 0 || d & 2 == 0 {
                    return Ok(Out::Ret(0xc0000008));
                }
            }
            let (output, len) = if cng { (b,c) } else { (c,b) };
            let len = u64::from(len as u32);
            if output.checked_add(len).is_none() {
                return if cng { Ok(Out::Ret(0xc000000d)) } else { err(m,87,0) };
            }
            let mut chunk = [0u8; 4096];
            let mut offset = 0;
            while offset < len {
                let count = (len - offset).min(chunk.len() as u64) as usize;
                if getrandom::fill(&mut chunk[..count]).is_err() {
                    return if cng { Ok(Out::Ret(0xc0000001)) } else { err(m,0x8009_0020,0) };
                }
                m.write(output + offset, &chunk[..count])?;
                offset += count as u64;
            }
            ret!(!cng)
        }
        // Exceptions.
        "RaiseException" => {
            if !m.debug_symbols.is_empty() {
                eprintln!("guest raise {a:#x} {}",m.backtrace());
            }
            let n = (c as u32).min(15) as u64;
            let mut info = vec![];
            for i in 0..n {
                info.push(m.r64(d + 8 * i)?);
            }
            unwind::raise(m, a as u32, b as u32, &info)
        }
        "RtlUnwindEx" => unwind::unwind(m, a, b, c, d),
        "RtlUnwind" => unwind::unwind(m, a, b, c, d),
        "RtlPcToFileHeader" => {
            let (s, n) = m.image;
            let v = if a >= s && a < s + n { s } else { 0 };
            m.w64(b, v)?;
            ret!(v)
        }
        "RtlLookupFunctionEntry" => {
            let e = unwind::lookup(m, a)?;
            let s = m.image.0;
            m.w64(b, if e.is_some() { s } else { 0 })?;
            ret!(e.unwrap_or(0))
        }
        "RtlCaptureContext" => {
            let c = unwind::Context::caller(m)?;
            c.store(m, a)?;
            ret!(0)
        }
        "RtlVirtualUnwind" => {
            let ctx = m.arg(4)?;
            let (data, est) = (m.arg(5)?, m.arg(6)?);
            let mut x = unwind::Context::load(m, ctx)?;
            x.rip = c;
            let f = unwind::step(m, &mut x, a & 2 != 0)?;
            x.store(m, ctx)?;
            m.w64(est, f.establisher)?;
            let (h, p) = f.handler.unwrap_or((0, 0));
            if data != 0 {
                m.w64(data, p)?;
            }
            ret!(h)
        }
        "RtlCaptureStackBackTrace" => {
            let mut x = unwind::Context::caller(m)?;
            let mut n = 0;
            for i in 0..(a + b) & 0xffff {
                if x.rip >= STUBS {
                    break;
                }
                if i >= a {
                    m.w64(c + 8 * n, x.rip)?;
                    n += 1;
                }
                unwind::step(m, &mut x, false)?;
            }
            ret!(n)
        }
        "MessageBoxA" => {
            let (x, y) = (m.cstr(b)?, m.cstr(c)?);
            bad(format!("guest message box: {y}: {x}"))
        }
        "TerminateProcess" | "ExitProcess" => {
            bad(format!("guest ended the process\n{}", m.backtrace()))
        }
        _ => bad(format!(
            "{name}({a:#x}, {b:#x}, {c:#x}, {d:#x}) is not implemented\n{}",
            m.backtrace()
        )),
    }
}
fn copy_ansi(m: &mut Machine, s: &str, at: u64, cap: u64) -> Res<Out> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    if cap < b.len() as u64 {
        return err(m, 122, b.len() as u64);
    }
    m.write(at, &b)?;
    Ok(Out::Ret(b.len() as u64 - 1))
}

fn read_wchars(m: &mut Machine, at: u64, n: i32) -> Res<Vec<u16>> {
    let mut v = vec![];
    let mut i = 0;
    loop {
        if n >= 0 && i >= n as u64 {
            break;
        }
        let x = m.r16(at + 2 * i)?;
        if n < 0 && x == 0 {
            break;
        }
        v.push(x);
        i += 1;
    }
    Ok(v)
}

impl Machine {
    pub fn cstr_bytes(&mut self, mut at: u64) -> Res<Vec<u8>> {
        let mut v = vec![];
        loop {
            let b = self.scalar::<1>(at)?[0];
            if b == 0 {
                return Ok(v);
            }
            v.push(b);
            at += 1;
        }
    }
}
