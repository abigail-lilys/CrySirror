// SPDX-License-Identifier: MPL-2.0
//! Format 5 standalone player, 1.2.2 and 1.6.x.
use super::*;
use crate::managed::Value as Field;
use crate::native::{
    bind::{core, props},
    host, text,
    world::Kind,
};
const SHADER_LAYER: &str = "UnityEngine.ShaderLayer";
const MOTOR: &str = "UnityEngine.EulerRotationMotor";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    motor(vm, e);
    frames(vm, e);
    lattice(vm, e);
    publisher(vm, e);
    scene_calls(vm, e);
    shader_calls(vm, e);
    draw(vm, e);
    let collider = "UnityEngine.GooballCollider";
    on(vm, e, collider, &["get_enabled"], 0, false, |e, _, a| {
        let w = e.world()?;
        let Kind::Component(c) = &w.obj(w.id(&a[0])?)?.kind else {
            return Err(host("expected GooballCollider"));
        };
        Ok(boolean(c.enabled))
    });
    on(vm, e, collider, &["set_enabled"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        core::set_behaviour_enabled(e, vm, id, bool_arg(&a[1])?, true)?;
        Ok(None)
    });
    props::table(
        vm,
        e,
        SHADER_LAYER,
        &[("material", "m_Material", props::P::Object)],
    );
    for owner in ["UnityEngine.GameObject", "UnityEngine.Component"] {
        // GameObject::get_shaderLayer asks for class 0x44 in both i386 players.
        on(vm, e, owner, &["get_shaderLayer"], 0, false, |e, _, a| {
            let w = e.world()?;
            let go = w.owner(w.id(&a[0])?)?;
            for &id in &w.go(go)?.components {
                if w.obj(id)?.class == 68 {
                    return Ok(Some(w.wrapper(id)?));
                }
            }
            Ok(Some(Value::Null))
        });

        // SendAction is distinct from SendMessage. 1.2.2 0x93e16 and
        // 1.6.1 0x9048c call the script dispatcher, then look up class
        // 111 and invoke the named Play routine with Stop / StopAll.
        send_action(vm, e, owner, true);
    }
}

fn motor(vm: &mut Runtime, e: &Shared) {
    // 1.6.1 i386 6a75c/6a780/6a7bc/6a79e return +48/+58/+64/+70.
    // 1.2.2 has the same two three-float drives, unlike ConfigurableJoint.
    for (prop, field, ty, default) in [
        (
            "targetRotation",
            "m_TargetRotation",
            "UnityEngine.Quaternion",
            &[0., 0., 0., 1.][..],
        ),
        (
            "targetAngularVelocity",
            "m_TargetAngularVelocity",
            "UnityEngine.Vector3",
            &[0.; 3][..],
        ),
        (
            "axisDrive",
            "m_AxisRotationDrive",
            "UnityEngine.JointDrive",
            &[0.; 3][..],
        ),
        (
            "otherDrive",
            "m_OtherRotationDrive",
            "UnityEngine.JointDrive",
            &[0.; 3][..],
        ),
    ] {
        on(
            vm,
            e,
            MOTOR,
            &[&format!("get_{prop}")],
            0,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let v = props::get_floats(e, id, field, default)?;
                Ok(Some(e.layouts.make(vm, ty, &v)?))
            },
        );
        on(
            vm,
            e,
            MOTOR,
            &[&format!("set_{prop}")],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let v = if prop == "targetRotation" {
                    crate::native::world::unit_rotation(e.layouts.quat(vm, &a[1])?)
                        .to_array()
                        .to_vec()
                } else {
                    e.layouts.read(vm, ty, &a[1])?
                };
                props::update_fields(e, id, |fields| {
                    props::set_field(fields, field, Field::Floats(v))
                })?;
                Ok(None)
            },
        );
    }
}

// Both texture classes share the same clamping routine (1.6.1 1fa1f0).
// The selected image precedes its mips, not one frame per mip.
fn frames(vm: &mut Runtime, e: &Shared) {
    for ty in ["UnityEngine.FileTexture", "UnityEngine.Texture2D"] {
        on(vm, e, ty, &["get_frameCount"], 0, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let count = props::get_num(e, id, "m_ImageCount", 1.)? as i32;
            Ok(Some(Value::I32(count)))
        });
        on(vm, e, ty, &["get_frame"], 0, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(
                props::get_num(e, id, "m_Frame", 0.)? as i32
            )))
        });
        on(vm, e, ty, &["set_frame"], 1, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let count = props::get_num(e, id, "m_ImageCount", 1.)? as i32;
            if count <= 0 {
                return Err(host("invalid texture frame count"));
            }
            let index = a[1].as_i32()?.clamp(0, count - 1);
            if index != props::get_num(e, id, "m_Frame", 0.)? as i32 {
                props::update_fields(e, id, |f| {
                    props::set_field(f, "m_Frame", Field::Int(i64::from(index)))
                })?;
                let mut g = e.gfx()?;
                g.textures.remove(&id);
                g.texture_updated(id);
            }
            Ok(None)
        });
    }
}

use crate::native::math::f32_arg;
use glam::{Vec3, Vec4};

fn scene_calls(vm: &mut Runtime, e: &Shared) {
    // In 1.2.2 and 1.6.x the managed name stays lodMesh even though
    // the private functions changed from GetLodMesh to GetSharedMesh.
    props::table(
        vm,
        e,
        "UnityEngine.LodMeshFilter",
        &[("lodMesh", "m_Mesh", props::P::Object)],
    );
    // 1.6.1 0x95164. Move the pivot without moving its first child, THEN
    // rotate around that pivot. The return value is the pre-tilt point.
    on(
        vm,
        e,
        "UnityEngine.Tilter",
        &["Tilt"],
        3,
        true,
        |e, vm, a| {
            let p = e.layouts.vec3(vm, &a[1])?;
            let q = e.layouts.quat(vm, &a[2])?;
            let old = {
                let mut w = e.world()?;
                let t = w.id(&a[0])?;
                let child = *w
                    .tr(t)?
                    .children
                    .first()
                    .ok_or_else(|| host("tilter has no transform child"))?;
                let old = w.world_position(child)?;
                w.set_world_position(t, p)?;
                w.set_world_position(child, old)?;
                w.set_world_rotation(t, q)?;
                old
            };
            Ok(Some(e.layouts.new_vec3(vm, old)?))
        },
    );
    // 0x95396 passes an axis-aligned Bounds (not just its centre) to
    // the light selector. Exclude disabled, culled and vertex-only lights.
    on(
        vm,
        e,
        "UnityEngine.LightExtension",
        &["GetPixelLights"],
        2,
        true,
        |e, vm, a| {
            let p = e.layouts.vec3(vm, &a[0])?;
            let radius = f32_arg(&a[1])?.abs();
            let ty = e.managed_type(vm, "UnityEngine.Light")?;
            let mut items = Vec::new();
            {
                let w = e.world()?;
                for &id in w.component_ids(108) {
                    let Kind::Component(c) = &w.obj(id)?.kind else {
                        continue;
                    };
                    let f = &c.fields;
                    if !c.enabled
                        || !w.active_in_hierarchy(c.go)
                        || f.int("m_RenderMode") == Some(2)
                    {
                        continue;
                    }
                    let kind = f.int("m_Type").unwrap_or(2);
                    if kind != 1 {
                        let t = w.transform_of(c.go)?;
                        let delta = p - w.world_position(t)?;
                        let range = f.float("m_Range").unwrap_or(10.) as f32;
                        let closest = (delta.abs() - Vec3::splat(radius)).max(Vec3::ZERO);
                        if range <= 0. || closest.length_squared() > range * range {
                            continue;
                        }
                        if kind == 0 {
                            let axis = w.world_rotation(t)? * Vec3::Z;
                            let theta =
                                (f.float("m_SpotAngle").unwrap_or(30.) as f32 * 0.5).to_radians();
                            let z = delta.dot(axis);
                            let r = radius * 3f32.sqrt();
                            if z < -r
                                || (delta - axis * z).length() * theta.cos() - z * theta.sin() > r
                            {
                                continue;
                            }
                        }
                    }
                    items.push(w.wrapper(id)?);
                }
            }
            Ok(Some(Value::Object(vm.new_array(ty, items)?)))
        },
    );
    // 0x8a626 deliberately faults the guest. Contain that failure at
    // the VM boundary, never execute its null write in the host process.
    on(
        vm,
        e,
        "UnityEngine.Application",
        &["Internal_CommitSuicideCustom"],
        0,
        true,
        |_, _, _| {
            Err(host(
                "Application.CommitSuicide requested fatal guest termination",
            ))
        },
    );
}

fn shader_calls(vm: &mut Runtime, e: &Shared) {
    const SH: &str = "UnityEngine.Shader";
    const P: &str = "UnityEngine.ShaderProperties";
    for (ty, name) in [(P, "Internal_SetColor"), (SH, "Internal_SetColorCustom")] {
        on(vm, e, ty, &[name], 2, true, |e, vm, a| {
            let key = text(vm, &a[0])?;
            let color = Vec4::from_array(e.layouts.color(vm, &a[1])?);
            e.gfx()?.global_vectors.insert(key, color);
            Ok(None)
        });
    }
    on(vm, e, P, &["Internal_SetFloat"], 2, true, |e, vm, a| {
        e.gfx()?
            .global_floats
            .insert(text(vm, &a[0])?, f32_arg(&a[1])?);
        Ok(None)
    });
    on(vm, e, P, &["Internal_SetTexture"], 2, true, |e, vm, a| {
        let key = text(vm, &a[0])?;
        let id = e.world()?.try_id(&a[1]);
        let mut g = e.gfx()?;
        if let Some(id) = id {
            g.global_textures.insert(key, id);
        } else {
            g.global_textures.remove(&key);
        }
        Ok(None)
    });
    on(vm, e, SH, &["ClearAll"], 0, true, |e, _, _| {
        let mut g = e.gfx()?;
        g.parsed_shaders.clear();
        g.gl.pass_material = None;
        g.gl.pass_texture = None;
        Ok(None)
    });
}

fn draw(vm: &mut Runtime, e: &Shared) {
    use crate::native::bind::{camera, graphics, material};
    use crysirror_scene::layer::Blend;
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
    const GL: &str = "UnityEngine.GL";
    const G: &str = "UnityEngine.Graphics";
    on(
        vm,
        e,
        "UnityEngine.Camera",
        &["DoClear"],
        0,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            camera::do_clear(e, vm, id)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        "UnityEngine.Shader",
        &["get_textureUnitCount"],
        0,
        true,
        |e, _, _| Ok(Some(Value::I32(e.gfx()?.gl.texture_env.len() as i32))),
    );
    // The old GL call selects GL_TEXTURE_ENV_COLOR. It does not change
    // the current vertex color. The backend exposes only stage zero.
    on(vm, e, GL, &["MultiTexColor"], 2, true, |e, vm, a| {
        let unit = a[0].as_i32()? as usize;
        let color = e.layouts.color(vm, &a[1])?;
        let mut g = e.gfx()?;
        *g.gl
            .texture_env
            .get_mut(unit)
            .ok_or_else(|| host("invalid GL texture unit"))? = Vec4::from_array(color);
        Ok(None)
    });
    on(vm, e, GL, &["SetAppBlendModes"], 2, true, |e, _, a| {
        let pair = (a[0].as_i32()?, a[1].as_i32()?);
        let blend = match pair {
            (1, 0) => Blend::Opaque,
            (5, 10) => Blend::Normal,
            (5, 1) | (1, 1) => Blend::Add,
            (2, 0) | (0, 3) => Blend::Multiply,
            (1, 6) => Blend::Screen,
            _ => {
                return Err(host(format!(
                    "unsupported GL application blend factors {pair:?}"
                )));
            }
        };
        e.gfx()?.gl.app_blend = Some(blend);
        Ok(None)
    });
    on(vm, e, G, &["DrawMeshRaw"], 1, true, |e, _, a| {
        let model = e.gfx()?.gl.model_view;
        graphics::queue_now(e, &a[0], -1, model)?;
        Ok(None)
    });
    for (name, offset) in [("DrawQuad", 1), ("DrawQuad2", 0)] {
        on(vm, e, G, &[name], 2 + offset, true, move |e, vm, a| {
            let center = e.layouts.vec3(vm, &a[offset])?;
            let size = f32_arg(&a[offset + 1])?;
            let pass = if offset == 1 {
                let id = e.world()?.id(&a[0])?;
                let texture = material::material(e, vm, id)?
                    .textures
                    .get("_MainTex")
                    .and_then(|t| t.texture);
                Some((id, texture))
            } else {
                None
            };
            let mut gfx = e.gfx()?;
            let g = &mut gfx.gl;
            if let Some((id, t)) = pass {
                g.pass_material = Some(id);
                g.pass_texture = t;
            }
            // 0x10451e emits a camera-facing square with half-extent size.
            let p = g.model_view.transform_point3(center);
            let vertices = [(0., 1.), (1., 1.), (1., 0.), (0., 0.)]
                .into_iter()
                .map(|(u, v)| {
                    (
                        p + Vec3::new(2. * u - 1., 2. * v - 1., 0.) * size,
                        g.color,
                        Vec3::new(u, v, 0.),
                    )
                })
                .collect();
            g.primitives
                .push((7, g.projection, vertices, g.pass_texture, g.app_blend));
            Ok(None)
        });
    }
}

// 0xb0d1e rotates the existing lattice basis so its Y column agrees
// with the requested world up. 0xb0630/0xb04a6 accumulate forces in
// this frame, using the inverse owner rotation (not inverse scale).
fn lattice(vm: &mut Runtime, e: &Shared) {
    use crate::native::classes::LATTICE;
    use glam::Quat;
    for name in ["SetUpVector", "AddForce"] {
        on(vm, e, LATTICE, &[name], 1, false, move |e, vm, a| {
            let v = e.layouts.vec3(vm, &a[1])?;
            let (id, owner) = {
                let w = e.world()?;
                let id = w.id(&a[0])?;
                (id, w.world_rotation(w.transform_of(w.owner(id)?)?)?)
            };
            let local = owner.inverse() * v;
            let basis = props::get_floats(e, id, "m_LatticeRotation", &Quat::IDENTITY.to_array())?;
            let basis = Quat::from_slice(&basis);
            if name == "SetUpVector" {
                let up = local
                    .try_normalize()
                    .ok_or_else(|| host("GooLattice requires a nonzero up vector"))?;
                let rotation = (Quat::from_rotation_arc(basis * Vec3::Y, up) * basis).normalize();
                let acceleration =
                    Vec3::from_slice(&props::get_floats(e, id, "m_Acceleration", &[0.; 3])?);
                let acceleration = rotation.inverse() * (owner.inverse() * acceleration);
                props::update_fields(e, id, |f| {
                    props::set_field(f, "m_UpVector", Field::Floats(v.to_array().to_vec()));
                    props::set_field(
                        f,
                        "m_LatticeRotation",
                        Field::Floats(rotation.to_array().to_vec()),
                    );
                    props::set_field(
                        f,
                        "m_LocalAcceleration",
                        Field::Floats(acceleration.to_array().to_vec()),
                    );
                })?;
            } else {
                let old =
                    Vec3::from_slice(&props::get_floats(e, id, "m_AccumulatedForce", &[0.; 3])?);
                let sum = old + basis.inverse() * local;
                props::update_fields(e, id, |f| {
                    props::set_field(
                        f,
                        "m_AccumulatedForce",
                        Field::Floats(sum.to_array().to_vec()),
                    )
                })?;
            }
            Ok(None)
        });
    }
}

// Five private exports of the GooBall player. Dispatch only if the
// loaded Application really declares them. Do not derive publisher
// state from the OS, a save, environment variables or user preferences.
fn publisher(vm: &mut Runtime, e: &Shared) {
    const APP: &str = "UnityEngine.Application";
    const PAGE: &str = "http://www.ambrosiasw.com/games/gooball/";
    let service = |e: &crate::native::Engine| {
        e.settings()?
            .publisher
            .clone()
            .ok_or_else(|| host("GooBall publisher service unavailable"))
    };
    let failure = |err: anyhow::Error| host(format!("GooBall publisher service: {err}"));
    on(
        vm,
        e,
        APP,
        &["Internal_IsPanther"],
        0,
        true,
        move |e, _, _| {
            // 0x8a644 caches the first successful query in the player.
            let cached = e.settings()?.panther;
            let status = if let Some(flag) = cached {
                flag
            } else {
                let flag = service(e)?.panther_status().map_err(failure)?;
                e.settings()?.panther = Some(flag);
                flag
            };
            Ok(boolean(status))
        },
    );
    on(
        vm,
        e,
        APP,
        &["Internal_GetLicenseName"],
        0,
        true,
        move |e, vm, _| {
            let name = service(e)?.license_name().map_err(failure)?;
            e.string(vm, &name)
        },
    );
    on(
        vm,
        e,
        APP,
        &["Internal_RegisterAmbrosiaNow"],
        0,
        true,
        move |e, _, _| {
            // 0x8a672 invokes the UI first, then requests a normal quit.
            service(e)?.request_registration().map_err(failure)?;
            let mut settings = e.settings()?;
            settings.quit_exit_code = 0;
            settings.quit_requested = true;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        APP,
        &["Internal_DownloadLatestVersionNow"],
        0,
        true,
        move |e, _, _| {
            // 0x8a69e leaves fullscreen before requesting the fixed URL.
            e.settings()?.fullscreen = false;
            service(e)?.request_update_page(PAGE).map_err(failure)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        APP,
        &["Internal_LatestVersionOfGooball"],
        0,
        true,
        move |e, vm, _| {
            // 0x90040 retries an unavailable record. A first successful lookup
            // populates the cache but still returns null. Equality with the
            // shipped 1.0.2 suppresses the update, not a semver comparison.
            let (cached, service) = {
                let s = e.settings()?;
                (s.publisher_version.clone(), s.publisher.clone())
            };
            if let Some(version) = cached {
                return if version == "1.0.2" {
                    Ok(Some(Value::Null))
                } else {
                    e.string(vm, &version)
                };
            }
            if let Some(service) = service {
                let version = service.gooball_version().map_err(failure)?;
                e.settings()?.publisher_version = version;
            }
            Ok(Some(Value::Null))
        },
    );
}

pub(super) fn send_action(vm: &mut Runtime, e: &Shared, owner: &'static str, custom: bool) {
    let early = e.unity_version.starts_with("1.2.");
    let play = if custom {
        vm.named_callback(
            "UnityEngine.Animation",
            if early {
                "Internal_PlayNamed"
            } else {
                "Internal_CUSTOM_Play"
            },
            3,
            true,
        )
    } else {
        vm.named_callback("UnityEngine.Animation", "Play", 2, false)
    };
    on(
        vm,
        e,
        owner,
        &[if custom {
            "Internal_CUSTOM_SendAction"
        } else {
            "SendAction"
        }],
        if custom { 4 } else { 3 },
        custom,
        move |e, vm, a| {
            let name = text(vm, &a[1])?;
            let go = {
                let w = e.world()?;
                w.owner(w.id(&a[0])?)?
            };
            core::send_message(e, vm, go, &name, &a[2], false, false)?;
            let component = {
                let w = e.world()?;
                if !w.objects.contains_key(&go) {
                    return Ok(None);
                }
                let c = w
                    .go(go)?
                    .components
                    .iter()
                    .find(|&&id| w.obj(id).is_ok_and(|o| o.class == 111));
                c.map(|&id| w.wrapper(id)).transpose()?
            };
            if let Some(animation) = component {
                let play = play
                    .as_ref()
                    .ok_or_else(|| host("missing Animation.Play callback"))?;
                play(
                    vm,
                    &[
                        animation,
                        a[1].clone(),
                        Value::I32(if early { 0 } else { 4 }),
                    ],
                )?;
            }
            Ok(None)
        },
    );
}
