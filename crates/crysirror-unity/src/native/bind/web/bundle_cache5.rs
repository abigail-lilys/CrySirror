// SPDX-License-Identifier: MPL-2.0
//! Per-player LRU for versioned HTTP AssetBundles. Retain the transport
//! backing already shared with the loader. Never hold local file handles.
//! A hit still goes through bundle preparation and the caller's CRC check.
use super::*;
use crate::native::bind::misc_core::hash_bytes;
use std::collections::VecDeque;

type Reader = Arc<dyn crysirror_core::service::AssetReader>;
type Stamp = [u8; 16];
const LIMIT: usize = 16 << 20;
const ENTRIES: usize = 64;
struct Entry {
    url: String,
    version: Stamp,
    data: Reader,
    size: usize,
}
pub(super) struct Cache {
    entries: VecDeque<Entry>,
    size: usize,
    limit: usize,
    enabled: bool,
    scope: Option<(String, String)>,
    ceiling: usize,
}
impl Default for Cache {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            size: 0,
            limit: LIMIT,
            enabled: true,
            scope: None,
            ceiling: LIMIT,
        }
    }
}

impl Cache {
    // The player has a single active cache. A different authorized namespace
    // cannot inherit URL hits from the old one. Keep the host memory cap.
    fn select(&mut self, name: String, domain: String, bytes: i64) {
        let scope = (name, domain);
        if self.scope.as_ref() != Some(&scope) {
            self.trim(0, 0);
            self.scope = Some(scope);
        }
        self.ceiling = bytes.clamp(0, LIMIT as i64) as usize;
        self.limit = self.ceiling;
        self.trim(self.limit, ENTRIES);
    }
    fn index(&self, url: &str, stamp: Stamp) -> Option<usize> {
        self.entries
            .iter()
            .position(|x| x.url == url && x.version == stamp)
    }
    fn touch(&mut self, url: &str, stamp: Stamp) -> Option<Reader> {
        let i = self.index(url, stamp)?;
        let entry = self.entries.remove(i)?;
        let data = entry.data.clone();
        self.entries.push_back(entry);
        Some(data)
    }
    fn remove_url(&mut self, url: &str) -> bool {
        let before = self.size;
        self.entries.retain(|x| {
            if x.url != url {
                return true;
            }
            self.size -= x.size;
            false
        });
        self.size != before
    }
    fn trim(&mut self, limit: usize, entries: usize) {
        while self.size > limit || self.entries.len() > entries {
            let Some(entry) = self.entries.pop_front() else {
                break;
            };
            self.size -= entry.size;
        }
    }
    pub(super) fn insert(&mut self, url: &str, stamp: Stamp, data: Reader, size: u64) {
        if !self.enabled || size == 0 || size > self.limit as u64 || url.len() > 8192 {
            return;
        }
        if let Some(i) = self.index(url, stamp)
            && let Some(old) = self.entries.remove(i)
        {
            self.size -= old.size;
        }
        let size = size as usize;
        self.trim(self.limit - size, ENTRIES - 1);
        if self.entries.try_reserve(1).is_err() {
            return;
        }
        self.entries.push_back(Entry {
            url: url.to_owned(),
            version: stamp,
            data,
            size,
        });
        self.size += size;
    }
    pub(super) fn hit(&mut self, r: &mut Request, stamp: Stamp, crc: u32, key: isize) -> R<bool> {
        if !self.enabled || r.method != "GET" || !r.headers.is_empty() || r.upload.is_some() {
            return Ok(false);
        }
        let Some(data) = self.touch(&r.url, stamp) else {
            return Ok(false);
        };
        let path = VfsPath::new(
            crysirror_core::path::Mount::Asset,
            &format!("downloaded/bundle-{key}"),
        )
        .map_err(|e| host(e.to_string()))?;
        r.phase = Phase::DownloadedBundle(data, path, crc);
        Ok(true)
    }
}

pub(super) fn middle(e: &Engine) -> bool {
    matches!(e.unity_version.split('.').next(), Some("2" | "3" | "4" | "5"))
}

pub(super) fn stamp(vm: &Runtime, v: &Value) -> R<Stamp> {
    if let Value::I32(version) = v {
        let mut stamp = [0; 16];
        stamp[12..].copy_from_slice(&version.to_le_bytes());
        return Ok(stamp);
    }
    hash_bytes(vm, v)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const C: &str = "UnityEngine.Caching";
    if middle(e) {
        // CachingManager::Authorize, 2.6.1 and 4.7.2. Never infer trust
        // from the guest name/domain. Failed requests leave the LRU intact.
        let arity = if e.unity_version.starts_with("2.") {
            4
        } else {
            5
        };
        on(vm, e, C, &["Authorize"], arity, true, move |e, vm, a| {
            let name = text(vm, &a[0])?;
            let domain = text(vm, &a[1])?;
            let bytes = match a[2] {
                Value::I32(n) => i64::from(n),
                Value::I64(n) => n,
                _ => return Err(host("expected signed cache size")),
            };
            let expiration = (arity == 5).then(|| a[3].as_i32()).transpose()?;
            let signature = text(vm, &a[arity - 1])?;
            if bytes < 0 || name.is_empty() || domain.is_empty() || signature.is_empty() {
                return Ok(boolean(false));
            }
            let service = e.settings()?.publisher.clone();
            let verified = service.and_then(|s| {
                s.verify_cache_request(&name, &domain, bytes, expiration, &signature)
            });
            match verified {
                Some(true) => state(e)?.cache.select(name, domain, bytes),
                None => e.warn("Caching.Authorize: no trusted verifier"),
                Some(false) => {}
            }
            Ok(boolean(verified == Some(true)))
        });
        on(vm, e, C, &["DeleteFromCache"], 1, true, |e, vm, a| {
            let url = text(vm, &a[0])?;
            Ok(boolean(state(e)?.cache.remove_url(&url)))
        });
        // 3.4.2 standalone 0x140294c80 explicitly returns -1 even on
        // a hit. The player supports multiple versions of the same URL.
        on(vm, e, C, &["GetVersionFromCache"], 1, true, |e, vm, a| {
            let url = text(vm, &a[0])?;
            let legacy = e.unity_version.starts_with("3.4.");
            let c = &state(e)?.cache;
            let latest = c.entries.iter().rev().find(|x| x.url == url);
            let version = latest.filter(|_| !legacy).map_or(-1, |x| {
                i32::from_le_bytes(x.version[12..].try_into().unwrap())
            });
            Ok(Some(Value::I32(version)))
        });
    }
    for name in [
        "INTERNAL_CALL_IsVersionCached",
        "INTERNAL_CALL_MarkAsUsed",
        "IsVersionCached",
        "MarkAsUsed",
    ] {
        on(vm, e, C, &[name], 2, true, move |e, vm, a| {
            let url = text(vm, &a[0])?;
            let version = stamp(vm, &a[1])?;
            let cache = &mut state(e)?.cache;
            Ok(boolean(if name.ends_with("MarkAsUsed") {
                cache.touch(&url, version).is_some()
            } else {
                cache.index(&url, version).is_some()
            }))
        });
    }
    on(vm, e, C, &["CleanCache"], 0, true, |e, _, _| {
        state(e)?.cache.trim(0, 0);
        Ok(if e.unity_version.starts_with("2.") {
            None
        } else {
            boolean(true)
        })
    });
    on(vm, e, C, &["get_enabled"], 0, true, |e, _, _| {
        Ok(boolean(state(e)?.cache.enabled))
    });
    on(vm, e, C, &["set_enabled"], 1, true, |e, _, a| {
        state(e)?.cache.enabled = a[0].as_i32()? != 0;
        Ok(None)
    });
    on(
        vm,
        e,
        C,
        &["set_maximumAvailableDiskSpace"],
        1,
        true,
        |e, _, a| {
            let Value::I64(limit) = a[0] else {
                return Err(host("expected cache byte limit"));
            };
            let cache = &mut state(e)?.cache;
            cache.limit = limit.clamp(0, cache.ceiling as i64) as usize;
            cache.trim(cache.limit, ENTRIES);
            Ok(None)
        },
    );
    for name in [
        "get_spaceFree",
        "get_spaceAvailable",
        "get_spaceUsed",
        "get_spaceOccupied",
        "get_maximumAvailableDiskSpace",
    ] {
        on(vm, e, C, &[name], 0, true, move |e, _, _| {
            let c = &state(e)?.cache;
            let n = match name {
                "get_spaceOccupied" | "get_spaceUsed" => c.size,
                "get_maximumAvailableDiskSpace" => c.limit,
                _ => c.limit - c.size,
            };
            Ok(Some(
                if matches!(name, "get_spaceUsed" | "get_spaceAvailable") {
                    Value::I32(n as i32)
                } else {
                    Value::I64(n as i64)
                },
            ))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authorized_scope_and_quota_are_isolated() {
        let mut c = Cache::default();
        let data: Reader = Arc::new(crysirror_core::service::MemoryAssetReader(
            vec![1, 2, 3].into(),
        ));
        c.select("a".into(), "example.invalid".into(), i64::MAX);
        assert_eq!(c.limit, LIMIT);
        c.insert("url", [1; 16], data.clone(), 3);
        c.select("a".into(), "example.invalid".into(), 4);
        assert_eq!(c.size, 3);
        c.select("a".into(), "other.invalid".into(), 4);
        assert_eq!(c.size, 0);
        c.insert("url", [1; 16], data, 3);
        c.select("a".into(), "other.invalid".into(), 2);
        assert_eq!(c.size, 0);
        assert_eq!(c.ceiling, 2);
    }

    #[test]
    fn versions_and_budget() {
        let mut c = Cache {
            limit: 6,
            ..Default::default()
        };
        let data: Reader = Arc::new(crysirror_core::service::MemoryAssetReader(
            vec![1, 2, 3].into(),
        ));
        let url = "https://example.invalid/map";
        for v in [1, 2] {
            c.insert(url, [v; 16], data.clone(), 3);
        }
        assert!(c.touch("https://other.invalid/map", [1; 16]).is_none());
        assert!(c.touch(url, [1; 16]).is_some());
        c.insert(url, [3; 16], data.clone(), 3);
        assert!(c.index(url, [2; 16]).is_none());
        assert_eq!(c.size, 6);
        assert!(!c.remove_url("other"));
        assert!(c.remove_url(url));
        assert_eq!(c.size, 0);
        assert!(!c.remove_url(url));
        for v in [1, 3] {
            c.insert(url, [v; 16], data.clone(), 3);
        }
        let mut r = Request {
            url: url.into(),
            ..Default::default()
        };
        assert!(c.hit(&mut r, [1; 16], 979, 7).unwrap());
        assert!(matches!(r.phase,Phase::DownloadedBundle(ref src,_,979) if Arc::ptr_eq(src,&data)));
        c.trim(0, 0);
        assert_eq!(c.size, 0);
        assert!(c.entries.is_empty());
    }
}
