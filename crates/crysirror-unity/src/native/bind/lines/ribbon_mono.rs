// SPDX-License-Identifier: MPL-2.0
//! Authenticated standalone Linux Mono line/trail state used by CPU BakeMesh.
//! The trail buffer represents explicitly supplied points, not an emitter.
use super::{bake, modern_mono, *};
use crate::native::{
    bind::{
        camera::CLASS_CAMERA,
        mesh::CLASS_MESH,
        props::mono6::{
            asset_receiver, component_receiver, matches_call, valid_reference, verified_linux_core,
        },
    },
    world::{self, Kind},
};
use crysirror_dotnet::clr::{TypeHandle, metadata::TypeSig, runtime::MethodKey};

#[path = "ribbon_fields.rs"]
pub(super) mod fields;

const TRAIL_CLASS: i32 = 96;
const MAX_TRAIL_POINTS: usize = 1_048_576;
type Arg = (&'static str, TypeSig);
const PTR: Arg = ("System.IntPtr", TypeSig::I);
const BOOL: Arg = ("System.Boolean", TypeSig::Bool);
const FLOAT: Arg = ("System.Single", TypeSig::R4);
const INT: Arg = ("System.Int32", TypeSig::I4);

struct Owner<'a> {
    engine: &'a Shared,
    ty: TypeHandle,
    name: &'static str,
    class: i32,
}
impl Owner<'_> {
    fn binding(&self, vm: &Runtime, leaf: &str, args: &[Arg], ret: &TypeSig) -> Option<MethodKey> {
        let mut types = vec![PTR.1];
        types.extend(args.iter().map(|arg| arg.1.clone()));
        let method = vm
            .find_method(self.ty.assembly, self.name, leaf, types.len())
            .ok()?;
        let def = vm
            .assembly(self.ty.assembly)
            .ok()?
            .method(method.token)
            .ok()?;
        if def.owner != self.ty.token
            || !matches_call(def, &types, ret)
            || vm.has_any_binding(self.name, leaf, types.len(), true)
        {
            return None;
        }
        let mut names = vec![PTR.0];
        names.extend(args.iter().map(|arg| arg.0));
        Some(MethodKey::new(self.name, leaf, &names, true))
    }

    fn install(
        &self,
        vm: &mut Runtime,
        leaf: &str,
        params: &[Arg],
        ret: &TypeSig,
        call: impl Fn(&Engine, &mut Runtime, i32, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
    ) {
        let Some(key) = self.binding(vm, leaf, params, ret) else {
            return;
        };
        let (e, ty, class, argc) = (
            self.engine.clone(),
            self.ty.clone(),
            self.class,
            params.len(),
        );
        vm.bind(key, move |vm, args| {
            let Some((ptr, rest)) = args.split_first() else {
                return Err(world::null_reference());
            };
            if rest.len() != argc {
                return Err(host("wrong ribbon native argument count"));
            }
            let obj = component_receiver(&e, vm, &ty, class, ptr)?;
            let id = e.world()?.id(&obj)?;
            call(&e, vm, id, rest)
        });
    }

    fn property(
        &self,
        vm: &mut Runtime,
        property: &str,
        flat: &'static str,
        nested: &'static str,
        arg: Arg,
        default: f64,
    ) {
        let getter = format!("get_{property}_Injected");
        let setter = format!("set_{property}_Injected");
        if self.binding(vm, &getter, &[], &arg.1).is_none()
            || self
                .binding(vm, &setter, std::slice::from_ref(&arg), &TypeSig::Void)
                .is_none()
        {
            return;
        }
        let read_type = arg.1.clone();
        let write_type = arg.1.clone();
        self.install(vm, &getter, &[], &arg.1, move |e, _, id, _| {
            let n = props::with_fields(e, id, |f, _| {
                props::num(props::field(f, flat))
                    .or_else(|| props::num(props::field(f, nested)))
                    .unwrap_or(default)
            })?;
            Ok(Some(match read_type {
                TypeSig::R4 => Value::F32(n as f32),
                TypeSig::Bool => Value::I32(i32::from(n != 0.)),
                _ => Value::I32(n as i32),
            }))
        });
        self.install(vm, &setter, &[arg], &TypeSig::Void, move |e, _, id, a| {
            let value = match (&write_type, &a[0]) {
                (TypeSig::R4, Value::F32(n)) => managed::Value::Float(f64::from(*n)),
                (TypeSig::Bool, Value::I32(n)) => managed::Value::Bool(*n != 0),
                (TypeSig::I4 | TypeSig::ValueType(_), Value::I32(n)) => {
                    managed::Value::Int(i64::from(*n))
                }
                _ => return Err(host("wrong ribbon native property value")),
            };
            props::update_fields(e, id, |f| {
                let path = modern_mono::path_for(f, flat, nested);
                props::set_field(f, path, value);
            })?;
            Ok(None)
        });
    }

    fn bake(&self, vm: &mut Runtime, mesh: TypeHandle, camera: TypeHandle) {
        let trail = self.class == TRAIL_CLASS;
        self.install(
            vm,
            "BakeMesh_Injected",
            &[PTR, PTR, BOOL],
            &TypeSig::Void,
            move |e, vm, id, args| {
                let [m, c, Value::I32(transform)] = args else {
                    return Err(host("wrong native BakeMesh arguments"));
                };
                let dst = asset_receiver(e, vm, &mesh, CLASS_MESH, m)?;
                let cam = component_receiver(e, vm, &camera, CLASS_CAMERA, c)?;
                let (dst, cam) = {
                    let w = e.world()?;
                    let dst = w.id(&dst)?;
                    let cam = w.id(&cam)?;
                    if !matches!(&w.obj(dst)?.kind, Kind::Asset(a) if a.source.is_none()) {
                        return Err(host("BakeMesh requires a runtime-owned destination Mesh"));
                    }
                    (dst, cam)
                };
                bake::bake(e, id, dst, Some(cam), *transform != 0, trail, true)?;
                Ok(None)
            },
        );
    }

    fn trail_points(&self, vm: &mut Runtime, vector: TypeHandle) {
        self.install(
            vm,
            "get_positionCount_Injected",
            &[],
            &TypeSig::I4,
            |e, _, id, _| {
                let n = props::with_fields(e, id, |f, _| {
                    f.array("m_Positions").map_or(0, |p| p.len())
                })?;
                Ok(Some(Value::I32(
                    i32::try_from(n).map_err(|_| host("trail position count"))?,
                )))
            },
        );
        let byref = (
            "UnityEngine.Vector3&",
            TypeSig::ByRef(Box::new(TypeSig::ValueType(vector.token))),
        );
        for (leaf, write) in [
            ("SetPosition_Injected", true),
            ("GetPosition_Injected", false),
        ] {
            let vector = vector.clone();
            self.install(
                vm,
                leaf,
                &[INT, byref.clone()],
                &TypeSig::Void,
                move |e, vm, id, a| {
                    let [Value::I32(n), v] = a else {
                        return Err(host("wrong TrailRenderer position arguments"));
                    };
                    if !valid_reference(vm, v, Some(&vector))? {
                        return Err(host("TrailRenderer requires an exact Vector3 reference"));
                    }
                    let index = usize::try_from(*n).ok();
                    if write {
                        let p = e.layouts.vec3(vm, v)?;
                        let mut found = false;
                        let exists = props::with_fields(e, id, |f, _| {
                            index.is_some_and(|i| {
                                f.array("m_Positions").is_some_and(|all| i < all.len())
                            })
                        })?;
                        if exists {
                            modern_mono::edit_positions(e, id, |all| {
                                if let Some(slot) = index.and_then(|i| all.get_mut(i)) {
                                    *slot = managed::Value::Floats(p.to_array().to_vec());
                                    found = true;
                                }
                                Ok(())
                            })?;
                        }
                        if !found {
                            e.warn("TrailRenderer.SetPosition index out of bounds!");
                        }
                    } else {
                        let point = props::with_fields(e, id, |f, _| {
                            index
                                .and_then(|i| f.array("m_Positions")?.get(i))
                                .and_then(|p| props::floats(Some(p), 3))
                                .filter(|p| p.len() >= 3)
                                .map(|p| Vec3::new(p[0], p[1], p[2]))
                        })?;
                        if point.is_none() {
                            e.warn("TrailRenderer.GetPosition index out of bounds!");
                        }
                        e.layouts.put_vec3(vm, v, point.unwrap_or(Vec3::ZERO))?;
                    }
                    Ok(None)
                },
            );
        }
        self.install(
            vm,
            "AddPosition_Injected",
            &[byref],
            &TypeSig::Void,
            move |e, vm, id, a| {
                if !valid_reference(vm, &a[0], Some(&vector))? {
                    return Err(host("TrailRenderer requires an exact Vector3 reference"));
                }
                let point = e.layouts.vec3(vm, &a[0])?;
                modern_mono::edit_positions(e, id, |all| {
                    if all.len() >= MAX_TRAIL_POINTS {
                        return Err(host("TrailRenderer explicit point capacity"));
                    }
                    all.try_reserve(1).map_err(|err| host(err.to_string()))?;
                    all.push(managed::Value::Floats(point.to_array().to_vec()));
                    Ok(())
                })?;
                Ok(None)
            },
        );
        self.install(vm, "Clear_Injected", &[], &TypeSig::Void, |e, _, id, _| {
            modern_mono::edit_positions(e, id, |all| {
                all.clear();
                Ok(())
            })?;
            Ok(None)
        });
    }
}

fn verified(vm: &Runtime, e: &Engine) -> Option<usize> {
    if !matches!(
        e.unity_version.as_str(),
        "2023.2.22f1" | "6000.0.85f2" | "6000.7.0f1"
    ) {
        return None;
    }
    let manager = e.bundles().ok()?.resource_file?;
    if e.files().ok()?.files.get(manager)?.file.platform != 24 {
        return None;
    }
    vm.assemblies()
        .find(|(_, a)| {
            a.name == "UnityEngine.CoreModule" && verified_linux_core(e, a.module_version_id)
        })
        .map(|(a, _)| a)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some(a) = verified(vm, e) else { return };
    let (Ok(mesh), Ok(camera), Ok(vector), Ok(mode), Ok(alignment)) = (
        vm.find_type(a, "UnityEngine.Mesh"),
        vm.find_type(a, "UnityEngine.Camera"),
        vm.find_type(a, "UnityEngine.Vector3"),
        vm.find_type(a, "UnityEngine.LineTextureMode"),
        vm.find_type(a, "UnityEngine.LineAlignment"),
    ) else {
        return;
    };
    for (name, class) in [(LR, CLASS_LINE_RENDERER), (TR, TRAIL_CLASS)] {
        let Ok(ty) = vm.find_type(a, name) else {
            continue;
        };
        let o = Owner {
            engine: e,
            ty,
            class,
            name,
        };
        o.property(
            vm,
            "textureMode",
            "m_TextureMode",
            "m_Parameters.textureMode",
            (
                "UnityEngine.LineTextureMode",
                TypeSig::ValueType(mode.token),
            ),
            0.,
        );
        o.property(
            vm,
            "alignment",
            "m_Alignment",
            "m_Parameters.alignment",
            (
                "UnityEngine.LineAlignment",
                TypeSig::ValueType(alignment.token),
            ),
            0.,
        );
        o.property(
            vm,
            "generateLightingData",
            "m_GenerateLightingData",
            "m_Parameters.generateLightingData",
            BOOL,
            0.,
        );
        o.bake(vm, mesh.clone(), camera.clone());
        fields::install(vm, &o);
        if class == CLASS_LINE_RENDERER {
            o.property(
                vm,
                "useWorldSpace",
                "m_UseWorldSpace",
                "m_UseWorldSpace",
                BOOL,
                1.,
            );
            o.install(
                vm,
                "Simplify_Injected",
                &[FLOAT],
                &TypeSig::Void,
                |e, _, id, a| {
                    let [Value::F32(tolerance)] = a else {
                        return Err(host("wrong native line tolerance"));
                    };
                    if !tolerance.is_finite() || *tolerance < 0. {
                        return Err(host("unsupported line simplification tolerance"));
                    }
                    let all = positions(e, id)?;
                    if all.iter().any(|p| !p.is_finite()) {
                        return Err(host("invalid line simplification geometry"));
                    }
                    let kept = rdp_keep(&all, *tolerance)
                        .into_iter()
                        .map(|i| all[i])
                        .collect::<Vec<_>>();
                    store_positions(e, id, &kept)?;
                    Ok(None)
                },
            );
        } else {
            o.property(
                vm,
                "widthMultiplier",
                "m_WidthMultiplier",
                "m_Parameters.widthMultiplier",
                FLOAT,
                1.,
            );
            o.property(
                vm,
                "numCornerVertices",
                "m_NumCornerVertices",
                "m_Parameters.numCornerVertices",
                INT,
                0.,
            );
            o.property(
                vm,
                "numCapVertices",
                "m_NumCapVertices",
                "m_Parameters.numCapVertices",
                INT,
                0.,
            );
            o.trail_points(vm, vector.clone());
        }
    }
}

#[cfg(test)]
#[path = "ribbon_mono_tests.rs"]
mod tests;
