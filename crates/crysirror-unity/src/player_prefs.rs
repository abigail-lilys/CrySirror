// SPDX-License-Identifier: MPL-2.0
//! Application-scoped Unity PlayerPrefs. The preference store belongs to the
//! guest's save capability; no host registry key is opened.
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use crysirror_dotnet::clr::{Error, Runtime, Value, runtime::MethodKey};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard},
};

fn preference_path(company: &str, product: &str) -> Result<VfsPath> {
    // Unity scopes standalone preferences by both PlayerSettings names. Hash
    // length-delimited UTF-8 to keep punctuation and path separators inert.
    let mut identity = (company.len() as u64).to_le_bytes().to_vec();
    identity.extend(company.as_bytes());
    identity.extend(product.as_bytes());
    let digest: String = crysirror_resource::checksum::sha256(&identity)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(VfsPath::new(
        Mount::Save,
        &format!("crysirror-unity-playerprefs/{digest}"),
    )?)
}
const MAGIC: &[u8; 8] = b"CSUPREF1";
const MAX_BYTES: usize = 16 << 20;

#[derive(Clone, PartialEq)]
enum Stored {
    Int(i32),
    Float(u32),
    Text(Vec<u16>),
}
impl Stored {
    fn size(&self) -> usize {
        match self {
            Self::Int(_) | Self::Float(_) => 4,
            Self::Text(v) => 4 + 2 * v.len(),
        }
    }
}
struct Preferences {
    storage: Arc<dyn ClientStorage>,
    path: VfsPath,
    values: BTreeMap<Vec<u16>, Stored>,
    size: usize,
    changed: BTreeSet<Vec<u16>>,
    clear_all: bool,
}

fn text_data(out: &mut Vec<u8>, s: &[u16]) {
    out.extend((s.len() as u32).to_le_bytes());
    for unit in s {
        out.extend(unit.to_le_bytes());
    }
}
fn text_read(r: &mut crate::reader::Reader<'_>) -> Result<Vec<u16>> {
    let units = r.u32()? as usize;
    let bytes = r.take(
        units
            .checked_mul(2)
            .context("invalid preference string length")?,
    )?;
    Ok(bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect())
}

impl Preferences {
    fn open(storage: Arc<dyn ClientStorage>, path: VfsPath) -> Result<Self> {
        let mut prefs = Self {
            storage,
            path: path.clone(),
            values: BTreeMap::new(),
            size: MAGIC.len(),
            changed: BTreeSet::new(),
            clear_all: false,
        };
        // Resolve through the provider so a missing preference file is distinct
        // from read failures. Refuse a corrupt store before accepting mutations.
        match prefs.storage.metadata(Mount::Save, path.relative()) {
            Ok(None) => return Ok(prefs),
            Ok(Some(meta)) => ensure!(
                meta.size.is_some_and(|n| n <= MAX_BYTES as u64),
                "invalid Unity preferences file size"
            ),
            Err(crysirror_core::Error::Unsupported(_)) => {}
            Err(e) => return Err(e.into()),
        }
        {
            let data = match prefs.storage.open_read(&path) {
                Ok(reader) => crysirror_resource::io::read_all_checked(
                    reader.as_ref(),
                    MAX_BYTES as u64,
                    &|| Ok(()),
                )?,
                Err(crysirror_core::Error::Unsupported(_)) => match prefs.storage.read(&path) {
                    Ok(data) => data,
                    Err(crysirror_core::Error::NotFound) => return Ok(prefs),
                    Err(e) => return Err(e.into()),
                },
                Err(crysirror_core::Error::NotFound) => return Ok(prefs),
                Err(e) => return Err(e.into()),
            };
            ensure!(
                data.len() <= MAX_BYTES,
                "Unity preferences exceed host storage budget"
            );
            let mut r = crate::reader::Reader::new(&data);
            ensure!(r.take(8)? == MAGIC, "unknown Unity preferences format");
            while r.remaining() > 0 {
                let key = text_read(&mut r)?;
                let value = match r.u8()? {
                    0 => Stored::Int(r.i32()?),
                    1 => Stored::Float(r.u32()?),
                    2 => Stored::Text(text_read(&mut r)?),
                    _ => anyhow::bail!("invalid Unity preferences type"),
                };
                ensure!(
                    prefs.values.insert(key, value).is_none(),
                    "duplicate Unity preference key"
                );
            }
            prefs.size = data.len();
        }
        Ok(prefs)
    }
    fn set(&mut self, key: Vec<u16>, value: Stored) -> bool {
        let old = self.values.get(&key);
        if old == Some(&value) {
            return true;
        }
        let key_size = 5 + 2 * key.len();
        let size = self.size - old.map_or(0, |v| key_size + v.size()) + key_size + value.size();
        if size > MAX_BYTES {
            return false;
        }
        self.changed.insert(key.clone());
        self.values.insert(key, value);
        self.size = size;
        true
    }
    fn flush(&mut self) -> Result<()> {
        if !self.clear_all && self.changed.is_empty() {
            return Ok(());
        }
        // Two live players may use the same scoped preferences. Merge changed
        // keys against the latest committed store before its atomic replacement.
        static COMMIT: Mutex<()> = Mutex::new(());
        let _commit = COMMIT
            .lock()
            .map_err(|_| anyhow::anyhow!("Unity preference commit lock poisoned"))?;
        let mut values = if self.clear_all {
            BTreeMap::new()
        } else {
            std::mem::take(&mut Self::open(self.storage.clone(), self.path.clone())?.values)
        };
        for key in &self.changed {
            if let Some(v) = self.values.get(key) {
                values.insert(key.clone(), v.clone());
            } else {
                values.remove(key);
            }
        }
        let size = values
            .iter()
            .map(|(key, value)| 5 + 2 * key.len() + value.size())
            .sum::<usize>()
            + MAGIC.len();
        ensure!(
            size <= MAX_BYTES,
            "Unity preferences exceed host storage budget"
        );
        let mut data = Vec::with_capacity(size);
        data.extend(MAGIC);
        for (k, v) in &values {
            text_data(&mut data, k);
            match v {
                Stored::Int(x) => {
                    data.push(0);
                    data.extend(x.to_le_bytes());
                }
                Stored::Float(bits) => {
                    data.push(1);
                    data.extend(bits.to_le_bytes());
                }
                Stored::Text(s) => {
                    data.push(2);
                    text_data(&mut data, s);
                }
            }
        }
        self.storage.write_atomic(&self.path, &data)?;
        self.size = size;
        self.values = values;
        self.changed.clear();
        self.clear_all = false;
        Ok(())
    }
}
impl Drop for Preferences {
    fn drop(&mut self) {
        if let Err(e) = self.flush() {
            eprintln!("Unity PlayerPrefs shutdown save: {e:#}");
        }
    }
}

fn access(p: &Mutex<Preferences>) -> crysirror_dotnet::clr::Result<MutexGuard<'_, Preferences>> {
    p.lock()
        .map_err(|_| Error::Host("Unity PlayerPrefs lock poisoned".into()))
}

// Early players expose void setters. Bind the private target for the
// managed 1.x wrappers, the direct setter for 2.0, and keep later
// Set* IL in charge of translating a failed TrySet* into an exception.
fn preference_targets(vm: &Runtime, get: &'static str, set: &'static str) -> (String, String, bool) {
    const TY: &str = "UnityEngine.PlayerPrefs";
    let suffix = &get[3..];
    let public = format!("Set{suffix}");
    let native = |name: &str| {
        vm.assemblies().any(|(id, a)| {
            a.name == "UnityEngine" && vm.find_method(id, TY, name, 2).ok()
                .and_then(|h| a.method(h.token).ok()).is_some_and(|m| {
                    m.body.is_none() && m.impl_flags & 0x1003 == 0x1000
                        && !m.signature.has_this && m.signature.return_type == crysirror_dotnet::clr::metadata::TypeSig::Void
                })
        })
    };
    let private = format!("Internal_{public}Custom");
    if native(&private) {
        (format!("Internal_{get}Custom"), private, true)
    } else if native(&public) {
        (get.into(), public, true)
    } else {
        (get.into(), set.into(), false)
    }
}

pub(super) fn install(
    vm: &mut Runtime,
    storage: Arc<dyn ClientStorage>,
    company: &str,
    product: &str,
) -> Result<()> {
    let state = Arc::new(Mutex::new(Preferences::open(
        storage,
        preference_path(company, product)?,
    )?));
    const TY: &str = "UnityEngine.PlayerPrefs";
    for (get, set, kind) in [
        ("GetInt", "TrySetInt", "System.Int32"),
        ("GetFloat", "TrySetFloat", "System.Single"),
        ("GetString", "TrySetSetString", "System.String"),
    ] {
        let (get, set, void) = preference_targets(vm, get, set);
        let p = state.clone();
        vm.bind(
            MethodKey::new(TY, &get, &["System.String", kind], true),
            move |vm, a| {
                let key = vm.string_value(&a[0])?;
                let p = access(&p)?;
                let value = match (kind, p.values.get(&key)) {
                    ("System.Int32", Some(Stored::Int(n))) => Value::I32(*n),
                    ("System.Single", Some(Stored::Float(n))) => Value::F32(f32::from_bits(*n)),
                    ("System.String", Some(Stored::Text(s))) => {
                        Value::Object(vm.string_utf16(s.clone())?)
                    }
                    _ => a[1].clone(),
                };
                Ok(Some(value))
            },
        );
        let p = state.clone();
        vm.bind(
            MethodKey::new(TY, &set, &["System.String", kind], true),
            move |vm, a| {
                let key = vm.string_value(&a[0])?;
                let stored = match (kind, &a[1]) {
                    ("System.Int32", Value::I32(n)) => Stored::Int(*n),
                    ("System.Single", Value::F32(n)) => Stored::Float(n.to_bits()),
                    ("System.String", v) => Stored::Text(vm.string_value(v)?),
                    _ => return Err(Error::InvalidProgram("Unity preference value type".into())),
                };
                let saved = access(&p)?.set(key, stored);
                if void {
                    if !saved {
                        return Err(Error::Host("Unity PlayerPrefs storage limit exceeded".into()));
                    }
                    Ok(None)
                } else {
                    Ok(Some(Value::I32(i32::from(saved))))
                }
            },
        );
    }
    let p = state.clone();
    vm.bind(
        MethodKey::new(TY, "HasKey", &["System.String"], true),
        move |vm, a| {
            Ok(Some(Value::I32(i32::from(
                access(&p)?.values.contains_key(&vm.string_value(&a[0])?),
            ))))
        },
    );
    let p = state.clone();
    vm.bind(
        MethodKey::new(TY, "DeleteKey", &["System.String"], true),
        move |vm, a| {
            let key = vm.string_value(&a[0])?;
            let mut p = access(&p)?;
            if let Some(v) = p.values.remove(&key) {
                p.size -= 5 + 2 * key.len() + v.size();
                p.changed.insert(key);
            }
            Ok(None)
        },
    );
    let p = state.clone();
    vm.bind(MethodKey::new(TY, "DeleteAll", &[], true), move |_, _| {
        let mut p = access(&p)?;
        p.values.clear();
        p.size = MAGIC.len();
        p.changed.clear();
        p.clear_all = true;
        Ok(None)
    });
    vm.bind(MethodKey::new(TY, "Save", &[], true), move |_, _| {
        access(&state)?
            .flush()
            .map_err(|e| Error::Io(format!("{e:#}")))?;
        Ok(None)
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::state::ClientId;
    use crysirror_runtime::vfs::DiskVfs;
    use std::{fs, path::PathBuf};

    #[test]
    #[ignore = "set UNITY_FRAMEWORK_DIR to an original monolithic framework"]
    fn original_old_preferences_survive_domain_restart() -> Result<()> {
        let data = PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let dll = fs::read(data.join("UnityEngine.dll"))?;
        let scratch = std::env::temp_dir().join(format!(
            "crysirror-old-prefs-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
        ));
        fs::create_dir(&scratch)?;
        let mut vfs = DiskVfs::new(&data, &scratch)?;
        vfs.register(ClientId(1), "unity", "prefs")?;
        for (product, write, expected) in [("A",true,42),("B",false,-1),("A",false,42)] {
            let mut vm = Runtime::with_game_config(Default::default());
            let id = vm.load_assembly(&dll)?;
            install(&mut vm, vfs.storage(ClientId(1))?, "Company", product)?;
            let ty = "UnityEngine.PlayerPrefs";
            for (suffix, value, default) in [
                ("Int", Value::I32(42), Value::I32(-1)),
                ("Float", Value::F32(-0.125), Value::F32(8.)),
                ("String", Value::Object(vm.string("記憶")?), Value::Object(vm.string("?")?)),
            ] {
                let key = Value::Object(vm.string(suffix)?);
                if write {
                    assert_eq!(vm.invoke_static(id, ty, &format!("Set{suffix}"), &[key.clone(), value.clone()])?, None);
                }
                let actual=vm.invoke_static(id,ty,&format!("Get{suffix}"),&[key,default.clone()])?.context("missing preference")?;
                let want=if expected == 42 {value} else {default};
                if suffix=="String" {
                    assert_eq!(vm.string_value(&actual)?,vm.string_value(&want)?);
                } else {assert_eq!(actual,want);}
            }
        }
        fs::remove_dir_all(scratch)?;
        Ok(())
    }

    #[test]
    #[ignore = "set UNITY_DATA to the original Mono player data directory"]
    fn original_preferences_preserve_typed_values_and_scoped_save_boundaries() -> Result<()> {
        let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
        let scratch = std::env::temp_dir().join(format!(
            "crysirror-unity-prefs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&scratch)?;
        let mut vfs = DiskVfs::new(&data, &scratch)?;
        vfs.register(ClientId(1), "unity", "prefs")?;
        vfs.register(ClientId(2), "unity", "different-game")?;
        let storage = vfs.storage(ClientId(1))?;
        let file = preference_path("Test Company", "Player")?;
        let dll = fs::read(data.join("Managed/UnityEngine.CoreModule.dll"))?;
        let bcl = fs::read(data.join("Managed/mscorlib.dll"))?;
        let domain = |storage| -> Result<(Runtime, usize)> {
            let mut vm = Runtime::new();
            vm.load_assembly(&bcl)?;
            let core = vm.load_assembly(&dll)?;
            install(&mut vm, storage, "Test Company", "Player")?;
            Ok((vm, core))
        };
        let ty = "UnityEngine.PlayerPrefs";
        let (mut vm, core) = domain(storage.clone())?;
        let key = Value::Object(vm.string("AddressablesRuntimeDataPath")?);
        let value = Value::Object(vm.string("file:///other/settings.json")?);
        let fallback = Value::Object(vm.string("default/settings.json")?);
        assert_eq!(
            vm.invoke_static(core, ty, "GetString", &[key.clone(), fallback.clone()])?,
            Some(fallback)
        );
        vm.invoke_static(core, ty, "SetString", &[key.clone(), value])?;
        let number = Value::Object(vm.string("int")?);
        vm.invoke_static(core, ty, "SetInt", &[number, Value::I32(-173)])?;
        let fp = Value::Object(vm.string("float")?);
        vm.invoke_static(
            core,
            ty,
            "SetFloat",
            &[fp, Value::F32(f32::from_bits(0x7fc00017))],
        )?;
        assert!(!storage.exists(&file));
        vm.invoke_static(core, ty, "Save", &[])?;
        assert!(storage.exists(&file));
        assert!(!storage.exists(&preference_path("Test Company", "Studio")?));
        assert!(!vfs.storage(ClientId(2))?.exists(&file));
        drop(vm);
        let (mut vm, core) = domain(storage.clone())?;
        let key = Value::Object(vm.string("AddressablesRuntimeDataPath")?);
        let float = Value::Object(vm.string("float")?);
        let Some(Value::F32(x)) = vm.invoke_static(core, ty, "GetFloat", &[float])? else {
            anyhow::bail!("wrong float type")
        };
        assert_eq!(x.to_bits(), 0x7fc00017);
        let number = Value::Object(vm.string("int")?);
        assert_eq!(
            vm.invoke_static(core, ty, "GetInt", &[number.clone()])?,
            Some(Value::I32(-173))
        );
        let text = vm
            .invoke_static(core, ty, "GetString", std::slice::from_ref(&key))?
            .context("string")?;
        assert_eq!(
            vm.get_string(text.as_object()?)?,
            "file:///other/settings.json"
        );
        vm.invoke_static(core, ty, "DeleteKey", std::slice::from_ref(&key))?;
        assert_eq!(
            vm.invoke_static(core, ty, "HasKey", &[key])?,
            Some(Value::I32(0))
        );
        vm.invoke_static(core, ty, "DeleteAll", &[])?;
        drop(vm); // implicit save at runtime shutdown
        let (mut vm, core) = domain(storage.clone())?;
        let number = Value::Object(vm.string("int")?);
        assert_eq!(
            vm.invoke_static(core, ty, "HasKey", &[number])?,
            Some(Value::I32(0))
        );
        drop(vm);
        // Both domains loaded the same empty state. Each commits a distinct key.
        let mut a = Preferences::open(storage.clone(), file.clone())?;
        let mut b = Preferences::open(storage.clone(), file.clone())?;
        let akey: Vec<_> = "alpha".encode_utf16().collect();
        let bkey: Vec<_> = "beta".encode_utf16().collect();
        assert!(a.set(akey.clone(), Stored::Int(1)));
        assert!(b.set(bkey.clone(), Stored::Int(2)));
        a.flush()?;
        b.flush()?;
        let merged = Preferences::open(storage.clone(), file.clone())?;
        assert!(matches!(merged.values.get(&akey), Some(Stored::Int(1))));
        assert!(matches!(merged.values.get(&bkey), Some(Stored::Int(2))));
        let corrupt = b"invalid prefs";
        storage.write_atomic(&file, corrupt)?;
        assert!(domain(storage.clone()).is_err());
        assert_eq!(storage.read(&file)?, corrupt);
        fs::remove_dir_all(scratch)?;
        Ok(())
    }
}
