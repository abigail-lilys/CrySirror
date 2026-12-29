// SPDX-License-Identifier: MPL-2.0
//! AnimatorOverrideController uses original clip identity as its key. Managed
//! ApplyOverrides calls SetClip(...,false) repeatedly, then SendNotification.
use super::*;
use crate::managed::{Fields, Value as Field};
use crate::native::bind::material;
use std::collections::HashSet;
const CLASS: &str = "UnityEngine.AnimatorOverrideController";

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Asset {
    File(Source),
    Live(i32),
}
impl Asset {
    pub(super) fn id(e: &Engine, id: i32) -> R<Self> {
        let w = e.world()?;
        let Kind::Asset(a) = &w.obj(id)?.kind else {
            return Err(host("expected Unity animation asset"));
        };
        Ok(a.source.map_or(Self::Live(id), Self::File))
    }
    fn from_value(e: &Engine, v: &Value) -> R<Option<Self>> {
        if *v == Value::Null {
            return Ok(None);
        }
        let id = e.world()?.id(v)?;
        Ok(Some(Self::id(e, id)?))
    }
    pub(super) fn pointer(e: &Engine, file: Option<usize>, p: PPtr) -> R<Option<Self>> {
        if p.is_null() {
            return Ok(None);
        }
        if p.file_id == props::INSTANCE_FILE {
            return Ok(Some(Self::id(e, p.path_id as i32)?));
        }
        let file = file.ok_or_else(|| host("asset PPtr without a serialized file"))?;
        Ok(resolve(&mut *e.files()?, file, p)?.map(Self::File))
    }
    pub(super) fn wrapper(self, e: &Engine, vm: &mut Runtime) -> R<Value> {
        let id = match self {
            Self::Live(id) => Some(id),
            Self::File(src) => loader::load(e, vm, src)?,
        };
        Ok(e.world()?.wrapper_opt(id))
    }
    fn fields(self, e: &Engine) -> R<(Fields, Option<usize>)> {
        match self {
            Self::File(s) => Ok((e.files()?.decode(s).map_err(anyhow_err)?, Some(s.file))),
            Self::Live(id) => props::component_fields(e, id),
        }
    }
    fn class(self, e: &Engine) -> R<i32> {
        match self {
            Self::File(s) => Ok(e.files()?.info(s).map_err(anyhow_err)?.class_id),
            Self::Live(id) => Ok(e.world()?.obj(id)?.class),
        }
    }
    fn name(self, e: &Engine) -> R<String> {
        let live = match self {
            Self::Live(id) => Some(id),
            Self::File(src) => e
                .loaded
                .lock()
                .map_err(|_| host("loaded lock"))?
                .get(&src)
                .copied(),
        };
        if let Some(id) = live
            && let Some(o) = e.world()?.objects.get(&id)
        {
            return Ok(o.name.clone());
        }
        Ok(self
            .fields(e)?
            .0
            .string("m_Name")
            .unwrap_or_default()
            .to_owned())
    }
}
fn wrap(v: Option<Asset>, e: &Engine, vm: &mut Runtime) -> R<Value> {
    match v {
        Some(a) => a.wrapper(e, vm),
        None => Ok(Value::Null),
    }
}

#[derive(Default)]
pub(super) struct Config {
    base: Option<Source>,
    originals: Vec<Asset>,
    ordered: Option<Vec<Asset>>,
    edits: HashMap<Asset, Asset>,
    revision: u64,
    pub(super) decoded: Option<Arc<Motion>>,
}
fn originals(e: &Engine, base: Source) -> R<Vec<Asset>> {
    let f = e.files()?.decode(base).map_err(anyhow_err)?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in f
        .array("m_AnimationClips")
        .ok_or_else(|| host("AnimatorController has no clip table"))?
    {
        let Field::PPtr(ptr) = item else {
            return Err(host("invalid AnimatorController clip reference"));
        };
        if let Some(k) = Asset::pointer(e, Some(base.file), *ptr)?
            && seen.insert(k)
        {
            out.push(k);
        }
    }
    Ok(out)
}
fn init(e: &Engine, key: Asset) -> R<()> {
    if e.animators()?.overrides.contains_key(&key) {
        return Ok(());
    }
    let (f, file) = key.fields(e)?;
    let base = match Asset::pointer(e, file, f.pptr("m_Controller").unwrap_or_default())? {
        None => None,
        Some(Asset::File(src)) if e.files()?.info(src).map_err(anyhow_err)?.class_id == 91 => {
            Some(src)
        }
        _ => return Err(host("invalid serialized AnimatorOverrideController base")),
    };
    let mut c = Config::default();
    if let Some(b) = base {
        c.originals = originals(e, b)?;
        c.base = base;
    }
    for row in f.array("m_Clips").unwrap_or_default() {
        let Field::Struct(r) = row else {
            return Err(host("invalid serialized animator override entry"));
        };
        if let (Some(orig), Some(over)) = (
            Asset::pointer(e, file, r.pptr("m_OriginalClip").unwrap_or_default())?,
            Asset::pointer(e, file, r.pptr("m_OverrideClip").unwrap_or_default())?,
        ) && c.originals.contains(&orig)
        {
            c.edits.insert(orig, over);
        }
    }
    e.animators()?.overrides.insert(key, c);
    Ok(())
}
pub(super) fn binding(e: &Engine, key: Asset) -> R<Option<(Source, Option<(Asset, u64)>)>> {
    match key.class(e)? {
        91 => match key {
            Asset::File(s) => Ok(Some((s, None))),
            _ => Err(host("AnimatorController missing player data")),
        },
        221 => {
            init(e, key)?;
            let a = e.animators()?;
            let c = &a.overrides[&key];
            Ok(c.base.map(|base| (base, Some((key, c.revision)))))
        }
        n => Err(host(format!("invalid Animator controller class {n}"))),
    }
}
pub(super) fn edits(e: &Engine, key: Asset) -> R<HashMap<Asset, Asset>> {
    Ok(e.animators()?.overrides[&key].edits.clone())
}
fn set_base(e: &Engine, key: Asset, next: Option<Asset>) -> R<()> {
    init(e, key)?;
    let base = next
        .map(|k| binding(e, k))
        .transpose()?
        .flatten()
        .map(|p| p.0);
    if e.animators()?.overrides[&key].base == base {
        return Ok(());
    }
    let originals = base
        .map(|s| originals(e, s))
        .transpose()?
        .unwrap_or_default();
    let mut a = e.animators()?;
    let c = a.overrides.get_mut(&key).unwrap();
    c.edits.retain(|key, _| originals.contains(key));
    c.originals = originals;
    c.ordered = None;
    c.base = base;
    invalidate(c);
    Ok(())
}
fn invalidate(c: &mut Config) {
    c.revision = c.revision.wrapping_add(1);
    c.decoded = None;
}
fn owner(e: &Engine, v: &Value) -> R<Asset> {
    let k = Asset::from_value(e, v)?.ok_or_else(|| host("null AnimatorOverrideController"))?;
    init(e, k)?;
    Ok(k)
}
// AI RVA 0x7fed90 copies the base controller's PPtrs, sorts signed
// instance IDs, then removes duplicate IDs. File path IDs are not instance IDs.
fn at_index(e: &Engine, vm: &mut Runtime, key: Asset, index: usize) -> R<Option<Asset>> {
    let items = {
        let a = e.animators()?;
        let c = &a.overrides[&key];
        if let Some(v) = &c.ordered {
            return Ok(v.get(index).copied());
        }
        c.originals.clone()
    };
    let mut sorted = Vec::with_capacity(items.len());
    for clip in items {
        let obj = clip.wrapper(e, vm)?;
        let id = e.world()?.id(&obj)?;
        sorted.push((id, clip));
    }
    sorted.sort_unstable_by_key(|(id, _)| *id);
    let ordered = sorted.into_iter().map(|(_, clip)| clip).collect::<Vec<_>>();
    let clip = ordered.get(index).copied();
    e.animators()?.overrides.get_mut(&key).unwrap().ordered = Some(ordered);
    Ok(clip)
}
fn named(e: &Engine, key: Asset, name: &str) -> R<Option<Asset>> {
    let originals = e.animators()?.overrides[&key].originals.clone();
    for k in originals {
        if k.name(e)? == name {
            return Ok(Some(k));
        }
    }
    Ok(None)
}
fn get(e: &Engine, key: Asset, clip: Option<Asset>, effective: bool) -> R<Option<Asset>> {
    let a = e.animators()?;
    let c = &a.overrides[&key];
    Ok(clip
        .filter(|k| c.originals.contains(k))
        .and_then(|k| c.edits.get(&k).copied().or(effective.then_some(k))))
}
fn set(e: &Engine, key: Asset, clip: Option<Asset>, over: Option<Asset>, notify: bool) -> R<()> {
    let mut a = e.animators()?;
    let c = a.overrides.get_mut(&key).unwrap();
    if let Some(k) = clip.filter(|k| c.originals.contains(k)) {
        if let Some(v) = over {
            c.edits.insert(k, v);
        } else {
            c.edits.remove(&k);
        }
        if notify {
            invalidate(c);
        }
    }
    Ok(())
}
pub(super) fn animation_clips(e: &Engine, key: Asset) -> R<Vec<Asset>> {
    init(e, key)?;
    let a = e.animators()?;
    let c = &a.overrides[&key];
    Ok(c.originals
        .iter()
        .map(|k| c.edits.get(k).copied().unwrap_or(*k))
        .collect())
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, CLASS, &["ShouldHideDuplicateOriginalClips"], 0, false, |e, _, a| {
        let key = owner(e, &a[0])?;
        init(e, key)?;
        let state = e.animators()?;
        let mut seen = std::collections::HashSet::new();
        Ok(crate::native::math::boolean(state.overrides[&key].originals.iter().any(|v| !seen.insert(*v))))
    });
    on(
        vm,
        e,
        CLASS,
        &[
            "Internal_Create",
            "Internal_CreateAnimatorOverrideController",
        ],
        2,
        true,
        |e, vm, a| {
            let id = material::new_asset(e, vm, a[0].as_object()?, 221, "", Fields::default())?;
            set_base(e, Asset::Live(id), Asset::from_value(e, &a[1])?)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        CLASS,
        &["get_runtimeAnimatorController"],
        0,
        false,
        |e, vm, a| {
            let key = owner(e, &a[0])?;
            let base = e.animators()?.overrides[&key].base;
            Ok(Some(wrap(base.map(Asset::File), e, vm)?))
        },
    );
    on(
        vm,
        e,
        CLASS,
        &["set_runtimeAnimatorController"],
        1,
        false,
        |e, _, a| {
            let key = owner(e, &a[0])?;
            set_base(e, key, Asset::from_value(e, &a[1])?)?;
            Ok(None)
        },
    );
    if e.unity_version.starts_with("4.") || e.unity_version.starts_with("5.") {
        for (name, overrides) in [("GetOriginalClips", false), ("GetOverrideClips", true)] {
            on(vm, e, CLASS, &[name], 0, false, move |e, vm, a| {
                let key = owner(e, &a[0])?;
                let len = e.animators()?.overrides[&key].originals.len();
                let mut clips = Vec::with_capacity(len);
                for i in 0..len {
                    let original = at_index(e, vm, key, i)?;
                    let entry = if overrides { get(e, key, original, false)? } else { original };
                    clips.push(wrap(entry, e, vm)?);
                }
                let ty = e.managed_type(vm, "UnityEngine.AnimationClip")?;
                Ok(Some(Value::Object(vm.new_array(ty, clips)?)))
            });
        }
    }
    on(
        vm,
        e,
        CLASS,
        &["get_overridesCount"],
        0,
        false,
        |e, _, a| {
            let key = owner(e, &a[0])?;
            Ok(Some(Value::I32(
                e.animators()?.overrides[&key].originals.len() as i32,
            )))
        },
    );
    on(
        vm,
        e,
        CLASS,
        &["GetOriginalClip", "Internal_GetOriginalClip"],
        1,
        false,
        |e, vm, a| {
            let key = owner(e, &a[0])?;
            let i = a[1].as_i32()? as usize;
            let clip = at_index(e, vm, key, i)?;
            Ok(Some(wrap(clip, e, vm)?))
        },
    );
    on(
        vm,
        e,
        CLASS,
        &["GetOverrideClip", "Internal_GetOverrideClip"],
        1,
        false,
        |e, vm, a| {
            let key = owner(e, &a[0])?;
            let k = Asset::from_value(e, &a[1])?;
            Ok(Some(wrap(get(e, key, k, false)?, e, vm)?))
        },
    );
    for (name, by_name) in [
        ("GetClip", false),
        ("Internal_GetClip", false),
        ("Internal_GetClipByName", true),
    ] {
        on(vm, e, CLASS, &[name], 2, false, move |e, vm, a| {
            let key = owner(e, &a[0])?;
            let original = if by_name {
                named(e, key, &text(vm, &a[1])?)?
            } else {
                Asset::from_value(e, &a[1])?
            };
            Ok(Some(wrap(
                get(e, key, original, a[2].as_i32()? != 0)?,
                e,
                vm,
            )?))
        });
    }
    for (name, by_name) in [
        ("SetClip", false),
        ("Internal_SetClip", false),
        ("Internal_SetClipByName", true),
    ] {
        on(
            vm,
            e,
            CLASS,
            &[name],
            if by_name { 2 } else { 3 },
            false,
            move |e, vm, a| {
                let key = owner(e, &a[0])?;
                let original = if by_name {
                    named(e, key, &text(vm, &a[1])?)?
                } else {
                    Asset::from_value(e, &a[1])?
                };
                set(
                    e,
                    key,
                    original,
                    Asset::from_value(e, &a[2])?,
                    by_name || a[3].as_i32()? != 0,
                )?;
                Ok(None)
            },
        );
    }
    on(vm, e, CLASS, &["SendNotification"], 0, false, |e, _, a| {
        let key = owner(e, &a[0])?;
        invalidate(e.animators()?.overrides.get_mut(&key).unwrap());
        Ok(None)
    });
    on(
        vm,
        e,
        CLASS,
        &["PerformOverrideClipListCleanup"],
        0,
        false,
        |e, _, a| {
            let key = owner(e, &a[0])?;
            let mut all = e.animators()?;
            let c = all.overrides.get_mut(&key).unwrap();
            c.edits.retain(|k, _| c.originals.contains(k));
            Ok(None)
        },
    );
}
