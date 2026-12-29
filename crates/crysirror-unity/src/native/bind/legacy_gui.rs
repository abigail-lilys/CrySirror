// SPDX-License-Identifier: MPL-2.0
//! GUILayer and its screen-space elements. The 2018 wrappers resolve the
//! camera rectangle in C#; the 2017 ABI passes the camera itself.
use super::{
    camera, core,
    imgui::{draw, state::Gui},
    material, on,
    props::{self, P},
    text, ui,
    values::{self, NativeValue},
};
use crate::managed::Value as Field;
use crate::native::{
    Engine, R, Shared, host,
    math::boolean,
    render::{self, Corner, Group},
    world::Kind,
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Vec2, Vec4};

const TEXT: &str = "UnityEngine.GUIText";
const IMAGE: &str = "UnityEngine.GUITexture";
const ELEMENT: &str = "UnityEngine.GUIElement";
const LAYER: &str = "UnityEngine.GUILayer";
const BORDER: [&str; 4] = [
    "m_LeftBorder",
    "m_RightBorder",
    "m_TopBorder",
    "m_BottomBorder",
];
type Rect = [f32; 4];

fn border(e: &Engine, id: i32) -> R<[i32; 4]> {
    props::with_fields(e, id, |f, _| BORDER.map(|k| f.int(k).unwrap_or(0) as i32))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    let release = super::generated_wrappers::release(&e.unity_version);
    if !(1..=2018).contains(&release)
        && !e.unity_version.starts_with("2019.1.")
        && !e.unity_version.starts_with("2019.2.")
    {
        return;
    }
    let old = release <= 2017;
    props::table(
        vm,
        e,
        TEXT,
        &[
            ("anchor", "m_Anchor", P::Int(0)),
            ("fontSize", "m_FontSize", P::Int(0)),
            ("fontStyle", "m_FontStyle", P::Int(0)),
            ("richText", "m_RichText", P::Bool(true)),
            ("tabSize", "m_TabSize", P::Float(4.0)),
            ("lineSpacing", "m_LineSpacing", P::Float(1.0)),
        ],
    );
    props::table(
        vm,
        e,
        IMAGE,
        &[("pixelInset", "m_PixelInset", P::Rect([0.; 4]))],
    );
    on(
        vm,
        e,
        TEXT,
        &["INTERNAL_get_color", "get_color_Injected"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let c = props::with_fields(e, id, |f, _| render::rgba_color(f, "m_Color", [1.; 4]))?;
            e.layouts.put_color(vm, &a[1], c.to_array())?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        TEXT,
        &["INTERNAL_set_color", "set_color_Injected"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let c = e.layouts.color(vm, &a[1])?;
            props::update_fields(e, id, |f| {
                props::set_field(f, "m_Color", Field::Floats(c.to_vec()))
            })?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        TEXT,
        &["Internal_GetPixelOffset", "get_pixelOffset_Injected"],
        if release == 1 { 2 } else { 1 },
        release == 1,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            e.layouts.put_vec2(vm, &a[1], offset(e, id)?)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        TEXT,
        &[
            "INTERNAL_CALL_Internal_SetPixelOffset",
            "set_pixelOffset_Injected",
        ],
        if old { 2 } else { 1 },
        old,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let p = e.layouts.vec2(vm, &a[1])?;
            props::update_fields(e, id, |f| {
                props::set_field(f, "m_PixelOffset", Field::Floats(p.to_array().to_vec()))
            })?;
            Ok(None)
        },
    );
    on(vm, e, IMAGE, &["get_border"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ty = e.managed_type(vm, "UnityEngine.RectOffset")?;
        let obj = vm.new_object(&ty)?;
        let ptr = e.native_new(NativeValue::Offset(border(e, id)?))?;
        vm.set_field(obj, "m_Ptr", Value::NativeInt(ptr))?;
        Ok(Some(Value::Object(obj)))
    });
    on(vm, e, IMAGE, &["set_border"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let NativeValue::Offset(sides) = e.native_get(values::ptr(vm, &a[1])?)? else {
            return Err(host("GUITexture.border requires RectOffset"));
        };
        props::update_fields(e, id, |f| {
            for (k, x) in BORDER.into_iter().zip(sides) {
                props::set_field(f, k, Field::Int(x.into()));
            }
        })?;
        Ok(None)
    });
    let arity = if old { 3 } else { 2 };
    on(
        vm,
        e,
        ELEMENT,
        &["INTERNAL_CALL_GetScreenRect", "GetScreenRect_Injected"],
        arity,
        old,
        move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let vp = viewport(e, vm, &a[1], old)?;
            let r = geometry(e, vm, id, vp)?.rect;
            e.layouts.put_rect(vm, &a[2], r)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        ELEMENT,
        &["INTERNAL_CALL_HitTest", "HitTest_Injected"],
        arity,
        old,
        move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let p = point(e, vm, &a[1], old)?;
            let vp = viewport(e, vm, &a[2], old)?;
            Ok(boolean(
                contains(vp, p) && contains(geometry(e, vm, id, vp)?.rect, p),
            ))
        },
    );
    if release == 1 {
        // 1.2 has no camera operand: the whole screen is the viewport.
        on(vm, e, ELEMENT, &["HitTest"], 1, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let p = point(e, vm, &a[1], true)?;
            let vp = viewport(e, vm, &Value::Null, true)?;
            Ok(boolean(contains(vp, p) && contains(geometry(e, vm, id, vp)?.rect, p)))
        });
    }
    on(
        vm,
        e,
        LAYER,
        &["INTERNAL_CALL_HitTest", "HitTest_Injected"],
        arity - 1,
        old,
        move |e, vm, a| {
            let p = point(e, vm, &a[1], old)?;
            let cam = {
                let w = e.world()?;
                let id = w.id(&a[0])?;
                let go = w.owner(id)?;
                ui::component(&w, go, 20)
                    .filter(|_| w.active_in_hierarchy(go) && ui::component(&w, go, 92) == Some(id))
            };
            if let Some(cam) = cam {
                let vp = camera::view(e, cam)?.pixel;
                if contains(vp, p) {
                    for id in elements(e, cam)?.into_iter().rev() {
                        if contains(geometry(e, vm, id, vp)?.rect, p) {
                            return Ok(Some(e.world()?.wrapper_opt(Some(id))));
                        }
                    }
                }
            }
            Ok(Some(Value::Null))
        },
    );
}

fn point(e: &Engine, vm: &mut Runtime, v: &Value, old: bool) -> R<Vec2> {
    if old {
        Ok(e.layouts.vec3(vm, v)?.truncate())
    } else {
        e.layouts.vec2(vm, v)
    }
}

fn viewport(e: &Engine, vm: &mut Runtime, v: &Value, old: bool) -> R<Rect> {
    if !old {
        return e.layouts.rect(vm, v);
    }
    if v.is_null() {
        let s = core::screen_size(e);
        return Ok([0., 0., s.x, s.y]);
    }
    let id = e.world()?.id(v)?;
    Ok(camera::view(e, id)?.pixel)
}

fn offset(e: &Engine, id: i32) -> R<Vec2> {
    Ok(Vec2::from_slice(&props::get_floats(
        e,
        id,
        "m_PixelOffset",
        &[0., 0.],
    )?))
}

fn contains([x, y, w, h]: Rect, p: Vec2) -> bool {
    p.x >= x && p.y >= y && p.x < x + w && p.y < y + h
}

fn elements(e: &Engine, cam: i32) -> R<Vec<i32>> {
    let mask = props::with_fields(e, cam, |f, _| {
        f.int("m_CullingMask")
            .or_else(|| f.fields("m_CullingMask")?.int("m_Bits"))
            .unwrap_or(-1) as u32
    })?;
    let w = e.world()?;
    let mut order = vec![];
    for &id in w.component_ids(131).iter().chain(w.component_ids(132)) {
        let Kind::Component(c) = &w.obj(id)?.kind else {
            continue;
        };
        let go = w.go(c.go)?;
        if c.enabled
            && go.scene != crate::native::loader::ASSET_SCENE
            && w.active_in_hierarchy(c.go)
            && mask & (1u32.checked_shl(go.layer as u32).unwrap_or(0)) != 0
        {
            order.push((w.world_position(w.transform_of(c.go)?)?.z, id));
        }
    }
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(order.into_iter().map(|(_, id)| id).collect())
}

struct Geometry {
    rect: Rect,
    label: Option<(Vec2, text::TextMeshLayout)>,
}
fn geometry(e: &Engine, vm: &mut Runtime, id: i32, [x, y, w, h]: Rect) -> R<Geometry> {
    let (pos, scale, class) = {
        let world = e.world()?;
        let tr = world.transform_of(world.owner(id)?)?;
        (
            world.world_position(tr)?,
            world.lossy_scale(tr)?,
            world.obj(id)?.class,
        )
    };
    let center = Vec2::new(x + w * pos.x, y + h * pos.y);
    if class == 131 {
        let r = props::get_floats(e, id, "m_PixelInset", &[0.; 4])?;
        let size = Vec2::new(w * scale.x, h * scale.y);
        let origin = center - size * 0.5;
        return Ok(Geometry {
            rect: [
                origin.x + r[0],
                origin.y + r[1],
                size.x + r[2],
                size.y + r[3],
            ],
            label: None,
        });
    }
    if class != 132 {
        return Err(host(format!("unknown GUIElement class {class}")));
    }
    let mut origin = center + offset(e, id)?;
    let (fields, _) = props::component_fields(e, id)?;
    let body = fields.string("m_Text").unwrap_or("");
    let color = render::rgba_color(&fields, "m_Color", [1.; 4])
        .to_array()
        .map(|v| (v * 255.).round() as u8);
    let font = props::object_id(e, vm, id, "m_Font")?;
    // 2.6.1 GUIText::GetTextOffset, 51e9c4: add Font +c8/+cc after
    // positioning. Bounds and hit testing share the same displaced origin.
    if let Some(font) = font
        && (e.unity_version.starts_with("2.5.") || e.unity_version.starts_with("2.6."))
    {
        origin += Vec2::from_slice(&props::get_floats(e, font, "m_HackedOffset", &[0., 0.])?);
    }
    let num = |field, d| props::get_num(e, id, field, d);
    let label = text::text_mesh_layout(
        e,
        vm,
        font,
        body,
        num("m_FontSize", 0.)? as i32,
        10.,
        num("m_LineSpacing", 1.)? as f32,
        num("m_Anchor", 0.)? as i32,
        num("m_Alignment", 0.)? as i32,
        num("m_FontStyle", 0.)? as u8,
        num("m_RichText", 1.)? != 0.,
        0.,
        color,
        Some(num("m_TabSize", 4.)? as f32),
    )?;
    let rect = label.as_ref().map_or([origin.x, origin.y, 0., 0.], |l| {
        let p = origin + l.min.truncate();
        let s = l.max - l.min;
        [p.x, p.y, s.x, s.y]
    });
    Ok(Geometry {
        rect,
        label: label.map(|l| (origin, l)),
    })
}

pub(crate) fn emit(e: &Engine, vm: &mut Runtime, screen: Vec2, groups: &mut Vec<Group>) -> R<()> {
    {
        let w = e.world()?;
        if w.component_ids(92).is_empty()
            || (w.component_ids(131).is_empty() && w.component_ids(132).is_empty())
        {
            return Ok(());
        }
    }
    let identity = Gui::default();
    for (order, cam) in camera::cameras(e)?.into_iter().enumerate() {
        {
            let w = e.world()?;
            if ui::component(&w, w.owner(cam)?, 92).is_none() {
                continue;
            }
        }
        if !props::with_fields(e, cam, |f, _| render::screen_camera(f))? {
            continue;
        }
        let vp = camera::view(e, cam)?.pixel;
        let [x, y, w, h] = vp;
        let mut draws = vec![];
        for id in elements(e, cam)? {
            let Geometry {
                rect: [left, bottom, width, height],
                label,
            } = geometry(e, vm, id, vp)?;
            if width <= 0. || height <= 0. {
                continue;
            }
            let (texture, polys) = if let Some((origin, l)) = label {
                let Some(tex) = text::mesh_texture(e, vm, l.font)? else {
                    continue;
                };
                let mut tint = Vec4::ONE;
                if let Some(mat) = props::object_id(e, vm, id, "m_Material")? {
                    if let Some(color) = material::material(e, vm, mat)?.colors.get("_Color") {
                        tint *= *color
                    }
                }
                let polys = l
                    .quads
                    .into_iter()
                    .map(|q| {
                        let color = tint * Vec4::from_array(q.color.map(|c| c as f32 / 255.));
                        q.corners
                            .into_iter()
                            .zip(q.uv)
                            .map(|(p, uv)| Corner {
                                p: origin + p.truncate(),
                                uv,
                                color,
                            })
                            .collect()
                    })
                    .collect();
                (tex, polys)
            } else {
                let Some(tex) = props::object_id(e, vm, id, "m_Texture")? else {
                    continue;
                };
                let tint =
                    props::with_fields(e, id, |f, _| render::rgba_color(f, "m_Color", [0.5; 4]))?
                        * 2.;
                let r = [left, screen.y - bottom - height, width, height];
                (
                    tex,
                    draw::nine_slice(
                        &identity,
                        screen.y,
                        r,
                        [0., 0., 1., 1.],
                        border(e, id)?,
                        material::texture_size(e, tex)?,
                        tint,
                    ),
                )
            };
            let polys: Vec<_> = polys
                .into_iter()
                .map(|p| render::clip_polygon(p, [x, y, x + w, y + h]))
                .filter(|p| p.len() >= 3)
                .collect();
            if !polys.is_empty() {
                draws.push(draw::Draw {
                    texture: Some(texture),
                    polys,
                })
            }
        }
        if !draws.is_empty() {
            groups.push(Group {
                camera: None,
                key: (0, i32::MAX, 0, order),
                parts: draw::parts(&draws, screen, "GUILayer"),
            })
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use std::{fs, path::PathBuf};

    #[test]
    fn packed_color_and_half_open_pixel_bounds() {
        use crate::managed::Fields;
        let f = Fields(vec![(
            "m_Color".into(),
            Field::Struct(Fields(vec![("rgba".into(), Field::Int(0xff804020))])),
        )]);
        assert_eq!(
            render::rgba_color(&f, "m_Color", [0.; 4]),
            Vec4::new(32., 64., 128., 255.) / 255.
        );
        let vp = [10., 20., 100., 200.];
        assert!(contains(vp, Vec2::new(10., 20.)));
        assert!(!contains(vp, Vec2::new(110., 50.)));
        assert!(!contains(vp, Vec2::new(30., 220.)));
    }

    #[test]
    #[ignore = "Requires LegacyGuiHarness, matching UnityEngine modules and a local test font"]
    fn managed_components() -> anyhow::Result<()> {
        let root = PathBuf::from(std::env::var_os("LEGACY_GUI_PROBES").unwrap());
        let override_version = std::env::var("GUI_TEST_VERSION").ok();
        let profiles = match override_version.as_deref() {
            Some(version) => vec![("", version)],
            None => vec![("2017", "2017.4.24f1"), ("2018", "2018.2.21f1")],
        };
        for (profile, version) in profiles {
            let mut vm = Runtime::with_game_config(Default::default());
            let dir = PathBuf::from(std::env::var_os(if profile.is_empty() { "GUI_MODULES".to_owned() } else { format!("GUI_{profile}") }).unwrap());
            for module in ["CoreModule", "TextRenderingModule", "IMGUIModule"] {
                vm.load_assembly(&fs::read(dir.join(format!("UnityEngine.{module}.dll")))?)?;
            }
            let probe = vm.load_assembly(&fs::read(root.join(format!("gui{profile}.dll")))?)?;
            let e = session::empty_engine(version, [640, 480]);
            bind::install(&mut vm, &e);
            let scene = e.world()?.new_scene("Probe", "Probe.unity", 0);
            e.world()?.active_scene = scene;
            let cam = core::create_game_object(&e, &mut vm, None, "camera", false)?;
            let pic = core::create_game_object(&e, &mut vm, None, "picture", false)?;
            let label = core::create_game_object(&e, &mut vm, None, "label", false)?;
            let mut args = Vec::new();
            for (go, name) in [
                (cam, "UnityEngine.Camera"),
                (cam, LAYER),
                (pic, IMAGE),
                (label, TEXT),
            ] {
                let ty = e.managed_type(&vm, name)?;
                let id = core::add_component(&e, &mut vm, go, &ty)?;
                args.push(e.world()?.wrapper(id)?);
            }
            let font = vm.new_object(&e.managed_type(&vm, "UnityEngine.Font")?)?;
            let data = fs::read(std::env::var_os("GUI_FONT").unwrap())?;
            material::new_asset(
                &e,
                &mut vm,
                font,
                128,
                "Harness",
                crate::managed::Fields(vec![("m_FontData".into(), Field::Bytes(data))]),
            )?;
            args.push(Value::Object(font));
            let tex = Value::Object(vm.new_object(&e.managed_type(&vm, "UnityEngine.Texture2D")?)?);
            let tid = material::create_texture(&e, &mut vm, &tex, 32, 32, 4)?;
            args.push(tex);
            eprintln!("{version} invoking public GUI APIs");
            let status = vm.invoke_static(probe, "LegacyGuiHarness", "Run", &args)?;
            assert_eq!(status, Some(Value::I32(0)), "{version}");
            let groups = render::frame(&e, &mut vm)?.groups;
            assert_eq!(groups.len(), 1);
            let parts = &groups[0].parts;
            assert_eq!(parts.len(), 2);
            assert_eq!(parts[0].texture, Some(tid));
            assert_eq!(parts[0].part.indices.len(), 54);
            assert!(
                parts[0]
                    .part
                    .vertices
                    .iter()
                    .all(|v| v.color == [0.5, 1., 1., 1.])
            );
            assert!(parts[1].texture.is_some() && parts[1].texture != Some(tid));
            assert!(!parts[1].part.indices.is_empty());
            for v in parts.iter().flat_map(|p| &p.part.vertices) {
                assert!(
                    (160.0..=480.0).contains(&v.position[0])
                        && (120.0..=360.0).contains(&v.position[1]),
                    "outside camera {:?}",
                    v.position
                )
            }
            eprintln!(
                "{version}: texture {} indices, label {} indices",
                parts[0].part.indices.len(),
                parts[1].part.indices.len()
            );
        }
        Ok(())
    }
}
