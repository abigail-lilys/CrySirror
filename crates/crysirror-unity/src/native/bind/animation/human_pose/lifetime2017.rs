// SPDX-License-Identifier: MPL-2.0
//! Unity 2017 Mono pose-handler ownership, and scoped forward/inverse pose solvers.
use super::*;

/// Keep the authored skeletal data plus its target bindings alive for each
/// handler independently. Missing target paths are valid at construction
/// (the original also accepts an empty transform hierarchy).
#[allow(dead_code)] // Retargeting/reconstruction does not consume these buffers yet.
pub(in crate::native::bind::animation) struct Resources {
    root: i32,
    avatar: i32,
    source: Fields,
    transforms: Vec<Option<i32>>,
    locals: Vec<GatheredLocal>,
}

/// Original 7C5390 refreshes only translation and orientation of the
/// captured source links. The scratch TRS scale, initialized to one, is not
/// fetched from either the target Transform or the authored Avatar. Missing
/// links leave their initialized slot intact. This is input gathering only:
/// native 1E4E30 performs separate human-frame / muscle reconstruction.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(super) struct GatheredLocal {
    pub(super) translation: Vec3,
    pub(super) rotation: Quat,
    pub(super) scale: Vec3,
}
impl Default for GatheredLocal {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl Resources {
    #[allow(dead_code)] // A real Get binding needs the remaining retarget stage.
    fn gather_sources(&mut self, world: &crate::native::world::World) -> R<&[GatheredLocal]> {
        // Validate the links before writing. Lifetime after destruction of
        // a Transform tree is not yet within the verified 2017 read scope.
        for id in self.transforms.iter().copied().flatten() {
            world.tr(id)?;
        }
        for (slot, id) in self.locals.iter_mut().zip(&self.transforms) {
            if let Some(id) = id {
                let tr = world.tr(*id)?;
                slot.translation = tr.position;
                slot.rotation = tr.rotation;
            }
        }
        Ok(&self.locals)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod pose_gather;
mod set2017;
pub(super) use set2017::avatar_bind_anatomy;

fn resources(e: &Engine, avatar: i32, root: i32) -> R<Resources> {
    let (source, _) = props::component_fields(e, avatar)?;
    let w = e.world()?;
    w.tr(root)?;
    if w.obj(avatar)?.class != 90 {
        return Err(host("expected an Avatar"));
    }
    let Some(F::Array(ids)) = props::field(&source, "m_Avatar.m_AvatarSkeleton.data.m_ID") else {
        return Err(host(
            "Unity 2017 pose handler requires a decoded avatar skeleton",
        ));
    };
    let paths = match props::field(&source, "m_TOS") {
        Some(F::Array(entries)) => entries
            .iter()
            .filter_map(|entry| {
                let F::Struct(p) = entry else { return None };
                let hash = props::num(props::field(p, "first"))? as u32;
                let F::String(path) = props::field(p, "second")? else {
                    return None;
                };
                Some((hash, path.as_str()))
            })
            .collect::<HashMap<_, _>>(),
        _ => HashMap::new(),
    };
    let transforms: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| {
            if i == 0 {
                Some(root)
            } else {
                paths
                    .get(&(props::num(Some(id))? as u32))
                    .and_then(|path| w.find_child(root, path))
            }
        })
        .collect();
    Ok(Resources {
        root,
        avatar,
        source,
        locals: vec![GatheredLocal::default(); transforms.len()],
        transforms,
    })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version != "2017.4.24f1" && !e.unity_version.starts_with("5.") {
        return;
    }
    // AnimationModule 2017 wraps native 809040 -> 7CD6C0 with managed
    // null/valid/human guards. The native call stores an owned pointer, not
    // a return value, and creates independent skeleton/pose buffers.
    on(
        vm,
        e,
        POSE,
        &["Internal_HumanPoseHandler"],
        2,
        false,
        |e, vm, a| {
            let this = a[0].as_object()?;
            if vm.get_field(this, "m_Ptr")?.as_native_int()? != 0 {
                return Err(host("Unity 2017 pose handler is already initialized"));
            }
            let (avatar, root) = {
                let w = e.world()?;
                let id = |v| w.try_id(v).ok_or_else(crate::native::world::null_reference);
                (id(&a[1])?, id(&a[2])?)
            };
            let resource = resources(e, avatar, root)?;
            let mut reg = e.animators()?;
            let key = reg
                .next_pose
                .checked_add(1)
                .ok_or_else(|| host("pose handle overflow"))?;
            vm.set_field(this, "m_Ptr", Value::NativeInt(key))?;
            reg.next_pose = key;
            reg.poses_2017.insert(key, resource);
            Ok(None)
        },
    );
    // 808F80 destroys the allocation and zeros the field. Disposing an
    // already-zero pointer does not access the scene or its root.
    set2017::install(vm, e);
    on(vm, e, POSE, &["Dispose"], 0, false, |e, vm, a| {
        let this = a[0].as_object()?;
        let key = vm.get_field(this, "m_Ptr")?.as_native_int()?;
        if key != 0 {
            e.animators()?.poses_2017.remove(&key);
            vm.set_field(this, "m_Ptr", Value::NativeInt(0))?;
        }
        Ok(None)
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::native::{bind, session};

    #[test]
    #[ignore = "requires the installed original Unity 2017.4.24f1 AnimationModule"]
    fn installed_ec_2017_human_pose_handler_owns_independent_resources() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
        let mut vm = Runtime::with_game_config(Default::default());
        for n in ["mscorlib", "UnityEngine.CoreModule"] {
            vm.load_assembly(&std::fs::read(dir.join(format!("{n}.dll")))?)?;
        }
        let module =
            vm.load_assembly(&std::fs::read(dir.join("UnityEngine.AnimationModule.dll"))?)?;
        let e = session::empty_engine("2017.4.24f1", [640, 480]);
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("Fixture", "Fixture.unity", 0);
        e.world()?.active_scene = scene;
        let (root, hips, other) = {
            let mut create = |n| -> R<i32> {
                let go = bind::core::create_game_object(&e, &mut vm, None, n, false)?;
                e.world()?.transform_of(go)
            };
            (create("qa-root")?, create("qa_Hips")?, create("wrongRoot")?)
        };
        e.world()?.set_parent(hips, Some(root), false)?;
        let root_value = e.world()?.wrapper(root)?;
        let other_value = e.world()?.wrapper(other)?;
        let avatar_ty = vm.find_type(module, "UnityEngine.Avatar")?;
        let ptr_ty = vm.find_type(module, POSE)?;
        let construct = vm.find_method(module, POSE, ".ctor", 2)?;
        let dispose = vm.find_method(module, POSE, "Dispose", 0)?;
        let hash = i64::from(crc32("qa_Hips"));
        let mut source = Fields::default();
        props::set_field(
            &mut source,
            "m_Avatar.m_AvatarSkeleton.data.m_ID",
            F::Array(vec![F::Int(0), F::Int(hash)]),
        );
        props::set_field(
            &mut source,
            "m_Avatar.m_HumanSkeletonIndexArray",
            F::Array(vec![F::Int(1)]),
        );
        props::set_field(
            &mut source,
            "m_TOS",
            F::Array(vec![F::Struct(Fields(vec![
                ("first".into(), F::Int(hash)),
                ("second".into(), F::String("qa_Hips".into())),
            ]))]),
        );
        let avatar = vm.new_object(&avatar_ty)?;
        let avatar_id = material::new_asset(&e, &mut vm, avatar, 90, "fixture humanoid", source)?;
        // Genuine cf_body_00Avatar from p_cf_body_bone/ p_cf_body_00 in the
        // installed EC bundle. Stock player reports valid=True, human=False.
        let game = dir
            .parent()
            .and_then(std::path::Path::parent)
            .ok_or_else(|| anyhow::anyhow!("Unity 2017 game root"))?;
        let bundle_path = "abdata/chara/oo_base.unity3d";
        let bundle =
            crate::bundle::Bundle::open(Arc::new(crysirror_core::service::MemoryAssetReader(
                std::fs::read(game.join(bundle_path))?.into(),
            )))?;
        let path =
            crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, bundle_path)?;
        let file = {
            let mut files = e.files()?;
            let index = files.open_bundle(&path, bundle)?;
            files.bundles[index].files[0]
        };
        let generic = crate::native::loader::load(
            &e,
            &mut vm,
            Source {
                file,
                path_id: 8543214252501933291,
            },
        )?
        .ok_or_else(|| anyhow::anyhow!("cf_body_00Avatar"))?;
        let generic = e.world()?.wrapper(generic)?;
        let invalid = vm.new_object(&avatar_ty)?;
        material::new_asset(
            &e,
            &mut vm,
            invalid,
            90,
            "fixture invalid",
            Fields::default(),
        )?;
        let new = |vm: &mut Runtime, src, dst| -> anyhow::Result<Value> {
            let h = Value::Object(vm.new_object(&ptr_ty)?);
            vm.invoke(construct.clone(), &[h.clone(), src, dst])?;
            Ok(h)
        };
        let ptr = |vm: &mut Runtime, h: &Value| -> anyhow::Result<isize> {
            Ok(vm.get_field(h.as_object()?, "m_Ptr")?.as_native_int()?)
        };
        let a = new(&mut vm, Value::Object(avatar), root_value.clone())?;
        let b = new(&mut vm, Value::Object(avatar), root_value.clone())?;
        let a_id = ptr(&mut vm, &a)?;
        let b_id = ptr(&mut vm, &b)?;
        assert!(a_id != 0 && b_id != 0 && a_id != b_id); // retail live True True True
        {
            let reg = e.animators()?;
            let data = &reg.poses_2017[&a_id];
            assert_eq!(data.root, root);
            assert_eq!(data.avatar, avatar_id);
            assert!(props::field(&data.source, "m_Avatar").is_some());
            assert_eq!(data.transforms, [Some(root), Some(hips)]);
        }
        vm.invoke(dispose.clone(), &[a.clone()])?;
        assert_eq!(ptr(&mut vm, &a)?, 0);
        assert_eq!(ptr(&mut vm, &b)?, b_id);
        assert_eq!(e.animators()?.poses_2017.len(), 1);
        vm.invoke(dispose.clone(), &[a.clone()])?;
        assert_eq!(ptr(&mut vm, &a)?, 0);
        vm.invoke(dispose.clone(), &[b.clone()])?;
        assert_eq!(ptr(&mut vm, &b)?, 0);
        assert!(e.animators()?.poses_2017.is_empty());

        // Stock original accepts a live target Transform without children.
        let empty = new(&mut vm, Value::Object(avatar), other_value)?;
        let k = ptr(&mut vm, &empty)?;
        assert_ne!(k, 0);
        assert_eq!(
            e.animators()?.poses_2017[&k].transforms,
            [Some(other), None]
        );
        vm.invoke(dispose, &[empty.clone()])?;
        assert_eq!(ptr(&mut vm, &empty)?, 0);
        for (v, t, expected, site) in [
            (
                Value::Object(avatar),
                Value::Null,
                "System.ArgumentNullException",
                "IL_0028",
            ),
            (
                Value::Null,
                root_value.clone(),
                "System.ArgumentNullException",
                "IL_003f",
            ),
            (
                Value::Object(invalid),
                root_value.clone(),
                "HumanPoseHandler avatar is invalid",
                "IL_0055",
            ),
            (
                generic,
                root_value,
                "HumanPoseHandler avatar is not human",
                "IL_006b",
            ),
        ] {
            let result = new(&mut vm, v, t);
            let err = result.expect_err("installed managed constructor must reject invalid inputs");
            let found = format!("{err:#}");
            assert!(found.contains(expected) && found.contains(site), "{found}");
        }
        assert!(e.animators()?.poses_2017.is_empty());
        Ok(())
    }
}
