// SPDX-License-Identifier: MPL-2.0
//! Global shader keywords for the installed 2019.4.9f1 Windows Mono profile.
//! Global and per-shader local IDs are separate (0..256 versus 256..320).
use super::super::{material, on};
use crate::managed::{Fields, Value as Serialized};
use std::sync::Arc;
use crate::native::{Engine, Shared, R, host};
use crysirror_dotnet::clr::{Runtime, Value};

const OWNER: &str = "UnityEngine.Rendering.ShaderKeyword";
const VERSION: &str = "2019.4.9f1";
const MAX_GLOBAL: usize = 256;
const USER_DEFINED: i32 = 16;
const MAX_LOCAL: usize = 64;

// UnityPlayer initializes 0..33; the stock built-in shader archive registers
// indices 34..37 before the first managed callback in the installed KKS build.
// Exact index/type pairs verified in the shipped managed wrapper on Wine.
pub(crate) const STARTUP: &[(&str,i32)] = &[
    ("SPOT", 2),
    ("DIRECTIONAL", 2),
    ("DIRECTIONAL_COOKIE", 2),
    ("POINT", 2),
    ("POINT_COOKIE", 2),
    ("SHADOWS_DEPTH", 2),
    ("SHADOWS_SCREEN", 2),
    ("SHADOWS_CUBE", 2),
    ("SHADOWS_SOFT", 2),
    ("SHADOWS_SPLIT_SPHERES", 2),
    ("SHADOWS_SINGLE_CASCADE", 2),
    ("LIGHTMAP_ON", 10),
    ("DIRLIGHTMAP_COMBINED", 10),
    ("DYNAMICLIGHTMAP_ON", 10),
    ("LIGHTMAP_SHADOW_MIXING", 10),
    ("SHADOWS_SHADOWMASK", 10),
    ("LIGHTPROBE_SH", 2),
    ("FOG_LINEAR", 10),
    ("FOG_EXP", 10),
    ("FOG_EXP2", 10),
    ("_EMISSION", 2),
    ("VERTEXLIGHT_ON", 2),
    ("SOFTPARTICLES_ON", 2),
    ("UNITY_HDR_ON", 2),
    ("LOD_FADE_CROSSFADE", 2),
    ("INSTANCING_ON", 10),
    ("PROCEDURAL_INSTANCING_ON", 10),
    ("UNITY_SINGLE_PASS_STEREO", 10),
    ("ETC1_EXTERNAL_ALPHA", 2),
    ("STEREO_INSTANCING_ON", 10),
    ("STEREO_MULTIVIEW_ON", 10),
    ("STEREO_CUBEMAP_RENDER_ON", 10),
    ("EDITOR_VISUALIZATION", 2),
    ("BILLBOARD_FACE_CAMERA_POS", 6),
    ("UNITY_PASS_SHADOWCASTER", 16),
    ("_ADDITIONAL_LIGHT_SHADOWS", 16),
    ("_ADDITIONAL_LIGHTS_VERTEX", 16),
    ("_ADDITIONAL_LIGHTS", 16),
];

pub(crate) fn active(e: &Engine) -> bool {
    e.unity_version == VERSION
}

#[derive(Default)]
pub(crate) struct Registry {
    added: Vec<String>,
}

impl Registry {
    fn index(&self, key: &str) -> Option<usize> {
        STARTUP.iter().position(|(name,_)| *name == key).or_else(|| {
            self.added.iter().position(|name| name == key).map(|i| STARTUP.len()+i)
        })
    }

    fn entry(&self, i: i32) -> Option<(&str,i32)> {
        let i = usize::try_from(i).ok()?;
        STARTUP.get(i).copied().or_else(|| {
            i.checked_sub(STARTUP.len())
                .and_then(|j| self.added.get(j)).map(|s| (s.as_str(), USER_DEFINED))
        })
    }

    pub(crate) fn reserve(&mut self, key: &str) -> bool {
        if self.index(key).is_some() {
            return true;
        }
        if self.added.len() >= MAX_GLOBAL - STARTUP.len() {
            return false;
        }
        self.added.push(key.to_owned());
        true
    }
}

pub(crate) fn key(vm: &Runtime, arg: &Value) -> R<String> {
    if arg.is_null() {
        return Ok(String::new());
    }
    let data = vm.string_value(arg)?;
    let units = data.split(|&u| u == 0).next().unwrap_or(&[]);
    String::from_utf16(units).map_err(|_| host("invalid shader keyword text"))
}

fn raw_index(vm: &Runtime, value: &Value) -> R<i32> {
    let Value::Struct(k) = crate::native::math::deref(vm, value)? else {
        return Err(host("expected ShaderKeyword value"));
    };
    for (field, value) in &k.fields {
        if vm.assembly(field.assembly)?.field(field.token)?.name == "m_KeywordIndex" {
            return value.as_i32();
        }
    }
    Err(host("ShaderKeyword index field missing"))
}

fn rows<'a>(f: &'a Fields, key: &str) -> impl Iterator<Item = &'a Fields> {
    f.array(key).unwrap_or_default().iter().filter_map(|x| {
        if let Serialized::Struct(r) = x { Some(r) } else { None }
    })
}

fn shader_id(e: &Engine, arg: &Value) -> R<i32> {
    let w = e.world()?;
    let id = w.id(arg)?;
    if w.obj(id)?.class != material::CLASS_SHADER {
        return Err(host("expected a live Shader"));
    }
    Ok(id)
}

fn local_names(e: &Engine, shader: i32) -> R<Arc<Vec<String>>> {
    if let Some(names) = e.gfx()?.local_keywords_2019.get(&shader).cloned() {
        return Ok(names);
    }
    // The loader drops heavyweight m_ParsedForm after wrapper creation.
    // Re-open the original serialized shader, not its merged variant set.
    let source = {
        let w = e.world()?;
        match &w.obj(shader)?.kind {
            crate::native::world::Kind::Asset(a) => a.source,
            _ => None,
        }
    }.ok_or_else(|| host("shader has no original local keyword table"))?;
    let fields = e.files()?.decode(source).map_err(crate::native::anyhow_err)?;
    let form = fields.fields("m_ParsedForm").ok_or_else(|| host("missing original Shader.m_ParsedForm"))?;
    let mut names = Vec::new();
    for pass in rows(form, "m_SubShaders").flat_map(|ss| rows(ss, "m_Passes")) {
        let map = rows(pass, "m_NameIndices").filter_map(|r| {
            Some((r.int("second")?,r.string("first")?))
        }).collect::<std::collections::BTreeMap<_,_>>();
        for prog in ["progVertex","progFragment","progGeometry","progHull","progDomain"] {
            let Some(stage) = pass.fields(prog) else { continue; };
            for sub in rows(stage, "m_SubPrograms") {
                for x in sub.array("m_LocalKeywordIndices").unwrap_or_default() {
                    let Serialized::Int(i) = x else { return Err(host("invalid shader local keyword index")); };
                    let name = map.get(i).ok_or_else(|| host("shader local key missing from pass name table"))?;
                    if !names.iter().any(|v| v == name) {
                        if names.len() == MAX_LOCAL {
                            return Err(host("more than 64 shader-local keywords"));
                        }
                        names.push((*name).to_owned());
                    }
                }
            }
        }
    }
    let names = Arc::new(names);
    e.gfx()?.local_keywords_2019.insert(shader, names.clone());
    Ok(names)
}

fn shader_keyword_info(e: &Engine, shader: i32, index: i32) -> R<Option<(String, i32)>> {
    let i = usize::try_from(index).ok();
    match i {
        Some(i) if (MAX_GLOBAL..MAX_GLOBAL+MAX_LOCAL).contains(&i) =>
            Ok(local_names(e, shader)?.get(i-MAX_GLOBAL).cloned().map(|name| (name,USER_DEFINED))),
        _ => Ok(e.gfx()?.keyword_registry_2019.entry(index).map(|(name,t)| (name.to_owned(),t))),
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !active(e) {
        return;
    }
    on(vm, e, OWNER, &["GetGlobalKeywordIndex"], 1, true, |e, vm, args| {
        let k = key(vm, &args[0])?;
        let i = e.gfx()?.keyword_registry_2019.index(&k).map_or(-1, |i| i as i32);
        Ok(Some(Value::I32(i)))
    });
    on(vm, e, OWNER, &["GetGlobalKeywordName_Injected"], 1, true, |e, vm, args| {
        let i = raw_index(vm, &args[0])?;
        let name = e.gfx()?.keyword_registry_2019.entry(i).map(|(s,_)| s.to_owned());
        match name {
            Some(s) => e.string(vm, &s),
            None => Ok(Some(Value::Null)),
        }
    });
    on(vm, e, OWNER, &["GetGlobalKeywordType_Injected"], 1, true, |e, vm, args| {
        let i = raw_index(vm, &args[0])?;
        let t = e.gfx()?.keyword_registry_2019.entry(i).map_or(0, |(_,t)| t);
        Ok(Some(Value::I32(t)))
    });
    on(vm, e, OWNER, &["GetKeywordIndex"], 2, true, |e, vm, args| {
        let shader=shader_id(e,&args[0])?;
        let k = key(vm, &args[1])?;
        let local = local_names(e,shader)?.iter().position(|name| *name == k);
        let i = if let Some(i) = local {
            (MAX_GLOBAL+i) as i32
        } else {
            e.gfx()?.keyword_registry_2019.index(&k).map_or(-1, |i| i as i32)
        };
        Ok(Some(Value::I32(i)))
    });
    on(vm, e, OWNER, &["GetKeywordName_Injected"], 2, true, |e,vm,args| {
        let shader=shader_id(e,&args[0])?;
        let i=raw_index(vm,&args[1])?;
        match shader_keyword_info(e, shader, i)? {
            Some((name,_)) => e.string(vm,&name),
            None => Ok(Some(Value::Null)),
        }
    });
    on(vm, e, OWNER, &["GetKeywordType_Injected"], 2, true, |e,vm,args| {
        let shader=shader_id(e,&args[0])?;
        let i=raw_index(vm,&args[1])?;
        let t=shader_keyword_info(e, shader, i)?.map_or(0,|(_,t)|t);
        Ok(Some(Value::I32(t)))
    });
}

#[test]
#[ignore = "requires installed KKS 2019 CoreModule"]
fn installed_kks_2019_keyword_registry_matches_stock_global_lifecycle() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine(VERSION, [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let ty = vm.find_type(core, OWNER)?;
    let field = vm.instance_fields(&ty)?.into_iter().find(|f| {
        vm.assembly(f.assembly).and_then(|a| a.field(f.token))
            .is_ok_and(|f| f.name == "m_KeywordIndex")
    }).expect("original keyword field");
    let value = |vm: &mut Runtime, i| -> R<Value> {
        let Value::Struct(mut s) = vm.default_value(&ty)? else {
            return Err(host("expected ShaderKeyword default"));
        };
        s.fields.insert(field.clone(), Value::I32(i));
        Ok(Value::Struct(s))
    };
    let string = |vm: &mut Runtime, name: Option<&str>| -> R<Value> {
        name.map(|n| vm.string(n).map(Value::Object)).transpose().map(|v| v.unwrap_or(Value::Null))
    };
    let index = |vm: &mut Runtime, name: Option<&str>| -> anyhow::Result<i32> {
        let arg = string(vm, name)?;
        Ok(vm.invoke_static(core, OWNER, "GetGlobalKeywordIndex", &[arg])?.unwrap().as_i32()?)
    };
    let info = |vm: &mut Runtime, i| -> anyhow::Result<(Option<String>,i32)> {
        let arg = value(vm, i)?;
        let name = vm.invoke_static(core, OWNER, "GetGlobalKeywordName", &[arg.clone()])?.unwrap();
        let t = vm.invoke_static(core, OWNER, "GetGlobalKeywordType", &[arg])?.unwrap().as_i32()?;
        Ok((if name.is_null() { None } else { Some(crate::native::text(vm, &name)?) }, t))
    };
    let shader_op = |vm: &mut Runtime, op: &str, key: Option<&str>| -> R<Option<Value>> {
        let arg = string(vm, key)?;
        vm.invoke_static(core, "UnityEngine.Shader", op, &[arg])
    };
    for (i, &(name, t)) in STARTUP.iter().enumerate() {
        assert_eq!(index(&mut vm, Some(name))?, i as i32);
        assert_eq!(info(&mut vm, i as i32)?, (Some(name.into()), t));
    }
    for i in [-1, 38, 255, 256, 319, i32::MAX] {
        assert_eq!(info(&mut vm, i)?, (None,0));
    }
    assert_eq!(index(&mut vm, Some("_QA_A"))?, -1);
    assert_eq!(index(&mut vm, Some("_QA_A"))?, -1);
    assert_eq!(shader_op(&mut vm, "IsKeywordEnabled", Some("_QA_A"))?.unwrap().as_i32()?,0);
    assert_eq!(index(&mut vm, Some("_QA_A"))?,38);
    shader_op(&mut vm, "DisableKeyword", Some("_QA_B"))?;
    assert_eq!(index(&mut vm, Some("_QA_B"))?,39);
    shader_op(&mut vm, "EnableKeyword", Some("_QA_C"))?;
    assert_eq!(index(&mut vm, Some("_QA_C"))?,40);
    assert_eq!(shader_op(&mut vm, "IsKeywordEnabled", Some("_QA_C"))?.unwrap().as_i32()?,1);
    shader_op(&mut vm, "EnableKeyword", Some("_QA_D\0tail"))?;
    assert_eq!(index(&mut vm, Some("_QA_D\0tail"))?,41);
    assert_eq!(info(&mut vm,41)?,(Some("_QA_D".into()),16));
    shader_op(&mut vm, "EnableKeyword", None)?;
    assert_eq!(index(&mut vm, Some(""))?,42);
    assert_eq!(index(&mut vm, None)?,42);
    for i in 0..220 {
        let key = format!("_CRYS_QA_CAP_{i}");
        shader_op(&mut vm, "EnableKeyword", Some(&key))?;
        assert_eq!(index(&mut vm,Some(&key))?, if i<=212 {i+43} else {-1});
    }
    assert_eq!(info(&mut vm,255)?,(Some("_CRYS_QA_CAP_212".into()),16));
    assert_eq!(info(&mut vm,256)?,(None,0));
    let g = e.gfx()?;
    assert!(g.global_keywords.contains(&"_QA_C".into()));
    assert!(!g.global_keywords.contains(&"_QA_B".into()));
    assert!(!g.global_keywords.contains(&"_CRYS_QA_CAP_213".into()));
    Ok(())
}


#[test]
#[ignore = "requires installed KKS 2019 CoreModule and stock built-in shaders"]
fn installed_kks_2019_local_keyword_registry_matches_authored_assets() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine(VERSION, [640, 480]);
    crate::native::session::mount_test_assets(&e, &dir, "kks-shader-local")?;
    crate::native::bind::install(&mut vm, &e);
    let ty=vm.find_type(core, OWNER)?;
    let index_field = vm.instance_fields(&ty)?.into_iter().find(|f| {
        vm.assembly(f.assembly).and_then(|a| a.field(f.token))
            .is_ok_and(|f| f.name == "m_KeywordIndex")
    }).expect("original shader keyword index");
    let inspect = |vm: &mut Runtime, shader: &Value, index: i32| -> anyhow::Result<_> {
        let Value::Struct(mut k) = vm.default_value(&ty)? else {anyhow::bail!("keyword struct")};
        k.fields.insert(index_field.clone(), Value::I32(index));
        let args=[shader.clone(),Value::Struct(k)];
        let name=vm.invoke_static(core,OWNER,"GetKeywordName",&args)?.unwrap();
        let t=vm.invoke_static(core,OWNER,"GetKeywordType",&args)?.unwrap().as_i32()?;
        Ok((if name.is_null() {None} else {Some(crate::native::text(vm,&name)?)},t))
    };
    let index = |vm: &mut Runtime, shader: &Value, key: &str| -> anyhow::Result<i32> {
        let name=Value::Object(vm.string(key)?);
        Ok(vm.invoke_static(core,OWNER,"GetKeywordIndex",&[shader.clone(),name])?.unwrap().as_i32()?)
    };
    let mut loaded = Vec::new();
    for (sh, expected) in [
        ("UI/Default",&["UNITY_UI_ALPHACLIP","UNITY_UI_CLIP_RECT"][..]),
        ("Standard",&["_ALPHATEST_ON"][..]),
        ("Sprites/Default",&["PIXELSNAP_ON"][..]),
        ("Unlit/Texture",&[][..]),
        ("Hidden/Internal-Colored",&[][..]),
    ] {
        let name=Value::Object(vm.string(sh)?);
        let shader=vm.invoke_static(core,"UnityEngine.Shader","Find",&[name])?.unwrap();
        assert!(!shader.is_null(),"{sh}");
        assert_eq!(index(&mut vm,&shader,"LIGHTMAP_ON")?,11);
        assert_eq!(index(&mut vm,&shader,"_CRYS_QA_UNKNOWN")?,-1);
        for (i,&name) in expected.iter().enumerate() {
            assert_eq!(index(&mut vm,&shader,name)?,256+i as i32);
            assert_eq!(inspect(&mut vm,&shader,256+i as i32)?,(Some(name.into()),16));
        }
        assert_eq!(inspect(&mut vm,&shader,0)?,(Some("SPOT".into()),2));
        assert_eq!(inspect(&mut vm,&shader,11)?,(Some("LIGHTMAP_ON".into()),10));
        assert_eq!(inspect(&mut vm,&shader,256+expected.len() as i32)?,(None,0));
        assert_eq!(inspect(&mut vm,&shader,320)?,(None,0));
        loaded.push(shader);
    }
    // A local index is interpreted using the owning shader, not whichever
    // material loaded first; registering a global name doesn't mask locals.
    let key=Value::Object(vm.string("UNITY_UI_CLIP_RECT")?);
    vm.invoke_static(core,"UnityEngine.Shader","EnableKeyword",&[key])?;
    assert_eq!(index(&mut vm,&loaded[0],"UNITY_UI_CLIP_RECT")?,257);
    assert_eq!(index(&mut vm,&loaded[1],"UNITY_UI_CLIP_RECT")?,38);
    assert_eq!(inspect(&mut vm,&loaded[1],256)?,(Some("_ALPHATEST_ON".into()),16));
    assert_eq!(inspect(&mut vm,&loaded[1],257)?,(None,0));
    let id=e.world()?.id(&loaded[0])?;
    assert!(e.gfx()?.local_keywords_2019.contains_key(&id));
    e.gfx()?.forget_asset(id, material::CLASS_SHADER);
    assert!(!e.gfx()?.local_keywords_2019.contains_key(&id));
    Ok(())
}
