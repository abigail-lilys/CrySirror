// SPDX-License-Identifier: MPL-2.0
//! Early standalone Mono ABIs from Unity 2 through Unity 5.
use super::*;
use crate::native::{
    bind::{
        auto, camera, graphics, material, particles,
        props::{self, P},
        renderer, values,
    },
    host,
    math::f32_arg,
    text,
};
use glam::{Vec2, Vec4};

const APP: &str = "UnityEngine.Application";
const SH: &str = "UnityEngine.Shader";

// 3.4.2 standalone GetNumericVersion (RVA 172f90). Packed decimal,
// with the channel in bits 13..15 and up to three build digits.
fn numeric(s: &str) -> i32 {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return 0;
    }
    let mut i = 0;
    fn field(raw: &[u8], i: &mut usize, count: usize) -> i32 {
        let mut n = 0;
        for _ in 0..count {
            let Some(&b) = raw.get(*i).filter(|x| x.is_ascii_digit()) else {
                break;
            };
            n = (n << 4) | i32::from(b - b'0');
            *i += 1;
        }
        n
    }
    let mut n = field(bytes, &mut i, 2) << 24;
    for shift in [20, 16] {
        if bytes.get(i) == Some(&b'.') {
            i += 1;
            n |= field(bytes, &mut i, 1) << shift;
        }
    }
    let channel = match bytes.get(i).map(u8::to_ascii_lowercase) {
        Some(b'd') => 1,
        Some(b'a') => 2,
        Some(b'b') => 3,
        None | Some(b'f' | b'r') => 4,
        _ => 0,
    };
    i += 1;
    n | (channel << 13) | field(bytes, &mut i, 3)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    assets(vm, e);
    player_calls(vm, e);
    for (get, set, field) in [
        ("get_widthCurve", "set_widthCurve", "m_WidthCurve"),
        ("get_heightCurve", "set_heightCurve", "m_HeightCurve"),
        ("get_rotationCurve", "set_rotationCurve", "m_RotationCurve"),
    ] {
        const PR: &str = "UnityEngine.ParticleRenderer";
        on(vm, e, PR, &[get], 0, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let curve =
                props::with_fields(e, id, |f, _| f.fields(field).map(values::curve_from_fields))?;
            values::wrap_curve(e, vm, curve.unwrap_or_default()).map(Some)
        });
        on(vm, e, PR, &[set], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let values::NativeValue::Curve(c) = e.native_get(values::ptr(vm, &a[1])?)? else {
                return Err(host("expected AnimationCurve"));
            };
            let f = crate::managed::Value::Struct(particles::curve_fields(&c));
            props::update_fields(e, id, |fields| props::set_field(fields, field, f))?;
            Ok(None)
        });
    }
    on(
        vm,
        e,
        "UnityEngine.Renderer",
        &["Render"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let Some(mesh_id) = renderer::renderer_mesh(e, vm, id)? else {
                return Ok(None);
            };
            let (mesh, matrix) = {
                let w = e.world()?;
                (
                    w.wrapper(mesh_id)?,
                    w.world_matrix(w.transform_of(w.owner(id)?)?)?,
                )
            };
            graphics::queue_now(e, &mesh, a[1].as_i32()?, matrix)?;
            Ok(None)
        },
    );
    for (name, shared, n) in [
        ("get_bindPoses", "get_bindposes", 0),
        ("set_bindPoses", "set_bindposes", 1),
    ] {
        let Some(cb) = vm.named_callback("UnityEngine.Mesh", shared, n, false) else {
            continue;
        };
        on(
            vm,
            e,
            "UnityEngine.SkinnedMeshRenderer",
            &[name],
            n,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let mesh =
                    renderer::renderer_mesh(e, vm, id)?.ok_or_else(|| host("no skinned mesh"))?;
                let mut args = a.to_vec();
                args[0] = e.world()?.wrapper(mesh)?;
                cb(vm, &args)
            },
        );
    }
    for (name, target) in [
        ("Load", "LoadAsset_Internal"),
        ("LoadAll", "LoadAssetWithSubAssets_Internal"),
    ] {
        alias(
            vm,
            e,
            ("UnityEngine.ResourceFile", name, 2, INSTANCE),
            ("UnityEngine.AssetBundle", target, 2, INSTANCE),
            same,
        );
    }
    // 3.4.2 at 0x140272020 and 4.0.1 at 0x14037dcb0 raise
    // an exception even though Application.CaptureScreenshot works.
    on(
        vm,
        e,
        "UnityEngineInternal.Reproduction",
        &["CaptureScreenshot"],
        0,
        true,
        |_, _, _| {
            Err(crysirror_dotnet::clr::Error::Managed {
                type_name: "System.Exception".into(),
                message: "This method only works with internal development builds.".into(),
                stack_trace: Vec::new(),
            })
        },
    );
    on(vm, e, SH, &["SetGlobalTexGenMode"], 2, true, |e, vm, a| {
        let key = text(vm, &a[0])?;
        e.gfx()?.global_texgen.insert(key, a[1].as_i32()?);
        Ok(None)
    });
    on(
        vm,
        e,
        SH,
        &["SetGlobalTextureMatrixName"],
        2,
        true,
        |e, vm, a| {
            let key = text(vm, &a[0])?;
            let matrix = text(vm, &a[1])?;
            if matrix.is_empty() {
                e.gfx()?.global_texture_matrices.remove(&key);
            } else {
                e.gfx()?.global_texture_matrices.insert(key, matrix);
            }
            Ok(None)
        },
    );
    unity1::send_action(vm, e, "UnityEngine.GameObject", false);
    for (name, arity) in [
        ("get_coefficients", 0),
        ("set_coefficients", 1),
        ("SetEnabledFading", 2),
    ] {
        alias(
            vm,
            e,
            ("UnityEngine.SkinnedCloth", name, arity, INSTANCE),
            ("UnityEngine.Cloth", name, arity, INSTANCE),
            same,
        );
    }
    props::table(
        vm,
        e,
        "UnityEngine.SkinnedCloth",
        &[
            ("worldVelocityScale", "m_WorldVelocityScale", P::Float(0.5)),
            (
                "worldAccelerationScale",
                "m_WorldAccelerationScale",
                P::Float(1.0),
            ),
        ],
    );
    on(
        vm,
        e,
        APP,
        &["GetNumericUnityVersion"],
        1,
        true,
        |_, vm, a| Ok(Some(Value::I32(numeric(&text(vm, &a[0])?)))),
    );
    on(vm, e, APP, &["GetBuildUnityVersion"], 0, true, |e, _, _| {
        let (f, _) = auto::static_fields(e, auto::BUILD_SETTINGS)?;
        let version = f
            .string("m_Version")
            .or_else(|| f.string("version"))
            .unwrap_or(&e.unity_version);
        Ok(Some(Value::I32(numeric(version))))
    });
    for arity in 0..=1 {
        on(vm, e, APP, &["CommitSuicide"], arity, true, |_, _, a| {
            let mode = a.first().map(Value::as_i32).transpose()?.unwrap_or(0);
            Err(host(format!(
                "Application.CommitSuicide requested fatal guest termination (mode {mode})"
            )))
        });
    }
    on(
        vm,
        e,
        "UnityEngine.Debug",
        &["DebugBreak"],
        0,
        true,
        |e, _, _| {
            e.warn("Debug.DebugBreak: no native debugger attached to the guest");
            Ok(None)
        },
    );
    for (name, n, st) in [("DoClear", 0, false), ("INTERNAL_CALL_DoClear", 1, true)] {
        on(vm, e, "UnityEngine.Camera", &[name], n, st, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            camera::do_clear(e, vm, id)?;
            Ok(None)
        });
    }
    on(
        vm,
        e,
        "UnityEngine.RenderTexture",
        &["SetBorderColor"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let color = e.layouts.color(vm, &a[1])?;
            e.gfx()?
                .texture_borders
                .insert(id, color.map(|x| x.clamp(0., 1.)));
            Ok(None)
        },
    );
    on(vm, e, SH, &["ClearAll"], 0, true, |e, _, _| {
        let mut g = e.gfx()?;
        g.parsed_shaders.clear();
        g.gl.pass_material = None;
        g.gl.pass_texture = None;
        Ok(None)
    });
    for key in ["Float", "Color", "Texture"] {
        on(
            vm,
            e,
            SH,
            &[&format!("SetStatic{key}")],
            2,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let name = text(vm, &a[1])?;
                match key {
                    "Float" => {
                        let v = f32_arg(&a[2])?;
                        material::update_material(e, vm, id, |d| {
                            d.floats.insert(name, v);
                        })?;
                    }
                    "Color" => {
                        let v = Vec4::from_array(e.layouts.color(vm, &a[2])?);
                        material::update_material(e, vm, id, |d| {
                            d.colors.insert(name, v);
                        })?;
                    }
                    _ => {
                        let v = e.world()?.try_id(&a[2]);
                        material::update_material(e, vm, id, |d| {
                            d.textures.entry(name).or_default().texture = v;
                        })?;
                    }
                }
                Ok(None)
            },
        );
        on(
            vm,
            e,
            SH,
            &[&format!("GetStatic{key}")],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let name = text(vm, &a[1])?;
                let d = material::material(e, vm, id)?;
                Ok(Some(match key {
                    "Float" => Value::F32(d.floats.get(&name).copied().unwrap_or_default()),
                    "Color" => e.layouts.new_color(
                        vm,
                        d.colors.get(&name).copied().unwrap_or_default().to_array(),
                    )?,
                    _ => e
                        .world()?
                        .wrapper_opt(d.textures.get(&name).and_then(|t| t.texture)),
                }))
            },
        );
    }
    on(
        vm,
        e,
        "UnityEngine.Material",
        &["Internal_GetTexturePivot"],
        3,
        true,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let key = text(vm, &a[1])?;
            let (fields, _) = props::component_fields(e, id)?;
            let mut pivot = Vec2::ZERO;
            if let Some(crate::managed::Value::Array(envs)) =
                props::field(&fields, "m_SavedProperties.m_TexEnvs")
            {
                for env in envs {
                    if let crate::managed::Value::Struct(pair) = env
                        && pair.string("first") == Some(&key)
                        && let Some(v) = props::floats(props::field(pair, "second.m_Pivot"), 2)
                    {
                        pivot = Vec2::from_slice(&v);
                    }
                }
            }
            e.layouts.put_vec2(vm, &a[2], pivot)?;
            Ok(None)
        },
    );
    for ty in [
        "UnityEngine.DistanceJoint2D",
        "UnityEngine.HingeJoint2D",
        "UnityEngine.SliderJoint2D",
        "UnityEngine.SpringJoint2D",
    ] {
        props::table(
            vm,
            e,
            ty,
            &[
                ("anchor", "m_Anchor", P::Vec2([0.; 2])),
                ("connectedAnchor", "m_ConnectedAnchor", P::Vec2([0.; 2])),
            ],
        );
    }
    props::table(
        vm,
        e,
        "UnityEngine.Joint2D",
        &[("collideConnected", "m_EnableCollision", P::Bool(false))],
    );
    props::table(
        vm,
        e,
        "UnityEngine.Font",
        &[("hackedOffset", "m_HackedOffset", P::Vec2([0.; 2]))],
    );
    props::table(
        vm,
        e,
        "UnityEngine.ClothRenderer",
        &[(
            "pauseWhenNotVisible",
            "m_PauseWhenNotVisible",
            P::Bool(true),
        )],
    );
    const PS: &str = "UnityEngine.ParticleSystem";
    alias(
        vm,
        e,
        (PS, "InstanceIDToCollider", 1, STATIC),
        (
            "UnityEngine.ParticleCollisionEvent",
            "InstanceIDToColliderComponent",
            1,
            STATIC,
        ),
        same,
    );
    alias(
        vm,
        e,
        (PS, "Internal_Simulate", 1, INSTANCE),
        (PS, "Simulate", 4, INSTANCE),
        |args| args.extend([Value::I32(0), Value::I32(1), Value::I32(1)]),
    );
}

#[test]
fn packed_version() {
    for (s, want) in [
        ("", 0),
        ("3.4.2f3", 0x03428003),
        ("4.7.2b12", 0x04726012),
        ("2.5.1", 0x02518000),
        ("3.0.0a103", 0x03004103),
    ] {
        assert_eq!(numeric(s), want);
    }
}

// The standalone PersistentManager enumerates each serialized file's IDs;
// the second argument to LoadWithPathAndFileID indexes that ordered set.
// 2.6.1 Windows player 48b9d0 / 4876f0. Only mounted files are visible.
fn assets(vm: &mut Runtime, e: &Shared) {
    use crate::native::{assets::key, bind::core, classes, loader};
    const AU: &str = "UnityEngine.AssetUtility";
    for (name, n) in [("GetObjectCountAtPath", 1), ("LoadWithPathAndFileID", 2)] {
        on(vm, e, AU, &[name], n, true, move |e, vm, a| {
            let path = key(&text(vm, &a[0])?);
            let files = e.files()?;
            let entry = files.files.iter().enumerate().find(|(_, x)| x.name == path);
            if n == 1 {
                return Ok(Some(Value::I32(
                    entry.map_or(0, |(_, f)| f.file.objects.len() as i32),
                )));
            }
            let Some((file, entry)) = entry else {
                return Ok(Some(Value::Null));
            };
            let i = a[1].as_i32()? as usize;
            if i >= entry.file.objects.len() {
                return Ok(Some(Value::Null));
            }
            let mut ids: Vec<_> = entry.file.objects.iter().map(|info| info.path_id).collect();
            drop(files);
            ids.select_nth_unstable(i);
            loader::load_pptr(
                e,
                vm,
                file,
                crate::PPtr {
                    file_id: 0,
                    path_id: ids[i],
                },
            )
            .map(Some)
        });
    }
    // StringToClassID -> Produce -> ObjectToMonoObject, VA 487670.
    on(vm, e, AU, &["CreateEngineObject"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let short = name.strip_prefix("UnityEngine.").unwrap_or(&name);
        let Some(class) = (1..2000).find(|&c| classes::name(c) == Some(short)) else {
            return Ok(Some(Value::Null));
        };
        if class == 1 {
            let id = core::create_game_object(e, vm, None, "", false)?;
            return Ok(Some(e.world()?.wrapper(id)?));
        }
        if classes::is_component(class) {
            return Err(host(
                "standalone component creation needs an owning GameObject",
            ));
        }
        let Ok(ty) = e.managed_type(vm, &format!("UnityEngine.{short}")) else {
            return Ok(Some(Value::Null));
        };
        let obj = vm.new_object(&ty)?;
        material::new_asset(e, vm, obj, class, "", Default::default())?;
        Ok(Some(Value::Object(obj)))
    });
    // 4862e0, 486300 and 486320 all issue a player diagnostic, then
    // return. There is no file creation, editor database or path mutation.
    for (name, n) in [
        ("CreateAsset", 3),
        ("AddAssetToSameFile", 2),
        ("SaveAsset", 1),
    ] {
        on(vm, e, AU, &[name], n, true, move |e, _, _| {
            let verb = if n == 2 {
                "AddAssetToSameFile"
            } else {
                "SaveAsset"
            };
            e.warn(format!("{verb} is not supported in the player!"));
            Ok(None)
        });
    }
}

fn player_calls(vm: &mut Runtime, e: &Shared) {
    // 2.6.1 RenderTexture::SetTemporarilyAllowIndieRenderTexture
    // 0x5114b0 maintains a signed nesting depth, not a boolean switch.
    on(
        vm,
        e,
        "UnityEngine.RenderTexture",
        &["SetTemporarilyAllowIndieRenderTexture"],
        1,
        true,
        |e, _, a| {
            let delta = if bool_arg(&a[0])? { 1 } else { -1 };
            let mut g = e.gfx()?;
            g.temporary_render_texture_depth = g.temporary_render_texture_depth.wrapping_add(delta);
            Ok(None)
        },
    );
    // Event.get_dragObject supplies the object identity and managed
    // handle separately; clearDragObject clears both fields.
    on(
        vm,
        e,
        "UnityEngine.Event",
        &["Internal_ExtractDragObject"],
        2,
        true,
        |e, vm, a| {
            if let Some(obj) = vm.resolve_gc_handle(&a[1])? {
                return Ok(Some(Value::Object(obj)));
            }
            let id = i32::try_from(a[0].as_native_int()?).ok();
            let w = e.world()?;
            Ok(Some(
                w.wrapper_opt(id.filter(|i| w.objects.contains_key(i))),
            ))
        },
    );
    // 4.5.5 / 4.7.2 (RVA 3823a0): resolve an array from the GC handle,
    // invoke each method against inst; an exception does not stop the list.
    on(
        vm,
        e,
        "UnityEngine.WeakListenerBindings",
        &["InvokeCallbacks"],
        3,
        true,
        |e, vm, a| {
            use crysirror_dotnet::clr::{heap::ObjectData, value::RuntimeToken};
            if a[0].is_null() {
                return Ok(None);
            }
            let Some(array) = vm.resolve_gc_handle(&a[1])? else {
                return Ok(None);
            };
            let callbacks = vm.array_values(&Value::Object(array))?;
            let params = if a[2].is_null() {
                Vec::new()
            } else {
                vm.array_values(&a[2])?
            };
            for callback in callbacks {
                let method = match callback {
                    Value::MethodPtr(m) | Value::Token(RuntimeToken::Method(m)) => m,
                    ref v => (vm
                        .method_of_object(v)?
                        .ok_or_else(|| host("unresolved weak listener method handle"))?).into(),
                };
                let sig = vm
                    .assembly(method.assembly)?
                    .method(method.token)?
                    .signature
                    .clone();
                let mut args = Vec::with_capacity(params.len() + 1);
                if sig.has_this {
                    args.push(a[0].clone());
                }
                for (idx, param) in params.iter().enumerate() {
                    let mut value = param.clone();
                    if let Value::Object(o) = param
                        && let Some(t) = sig.params.get(idx)
                    {
                        let ty = vm.signature_type(method.assembly, t, &[], &[])?;
                        if vm.value_type_handle(&ty)?
                            && let ObjectData::Boxed { value: inner, .. } = vm.heap.get(*o)?
                        {
                            value = inner.clone();
                        }
                    }
                    args.push(value);
                }
                match vm.call(std::sync::Arc::unwrap_or_clone(method), &args) {
                    Ok(_) => {}
                    Err(err @ crysirror_dotnet::clr::Error::Managed { .. }) => {
                        e.warn(format!("WeakListener exception: {err}"))
                    }
                    Err(err) => return Err(err),
                }
            }
            Ok(None)
        },
    );
    // 4.7.2 win64_development 3754e0, 375540, 3755a0. Each checks
    // GetCurrentThreadID and branches straight to the epilogue on success.
    // SetTransformParent does not invoke Transform.SetParent in this build.
    let main = std::thread::current().id();
    for (name, n) in [
        ("RecordObject", 2),
        ("RecordObjects", 2),
        ("SetTransformParent", 3),
    ] {
        on(
            vm,
            e,
            "UnityEngine.RuntimeUndo",
            &[name],
            n,
            true,
            move |_, _, _| {
                if std::thread::current().id() != main {
                    return Err(crysirror_dotnet::clr::Error::Managed {
                        type_name: "System.ArgumentException".into(),
                        message: format!("{name} can only be called from the main thread."),
                        stack_trace: Vec::new(),
                    });
                }
                Ok(None)
            },
        );
    }
    // 4.2.2 Touch.Internal_GetPtr is ObjectToScriptingObjectImpl. A
    // legacy native wrapper carries the engine's scoped instance token.
    on(
        vm,
        e,
        "UnityEngine.Touch",
        &["Internal_GetPtr"],
        1,
        true,
        |e, _, a| {
            let ptr = a[0].as_native_int()?;
            let w = e.world()?;
            let id = i32::try_from(ptr)
                .ok()
                .filter(|&id| w.obj(id).is_ok_and(|o| o.class == 1));
            Ok(Some(w.wrapper_opt(id)))
        },
    );
}
