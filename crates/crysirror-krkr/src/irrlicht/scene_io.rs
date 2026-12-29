// SPDX-License-Identifier: MPL-2.0
//! CSceneManager, CIrrMeshWriter, CSTLMeshWriter (krkr2 dec49af9).
//! Keep paths in the owning device's filesystem. The standard .irr node
//! attributes use left-handed coordinates, including embedded geometry.
mod animators;
use super::*;
use V::{Integer as I, Object as O, Real as F, String as Str};
use crysirror_scene::vertex_animation::{Clip, Triangle};
use roxmltree::Node;
use std::fmt::Write;
pub(super) const IRR: i64 = u32::from_le_bytes(*b"irrm") as i64;
pub(super) const STL: i64 = u32::from_le_bytes(*b"stl\0") as i64;
pub(super) const DAE: i64 = u32::from_le_bytes(*b"coll") as i64;
const MAX: usize = 64 << 20;
fn xml(data: &[u8]) -> Result<String> {
    if data.len() > MAX {
        return Err(err("scene size limit"));
    }
    if data.starts_with(&[255, 254]) || data.starts_with(&[254, 255]) {
        if data.len() % 2 != 0 {
            return Err(err("UTF16 length"));
        }
        let units = data[2..]
            .chunks_exact(2)
            .map(|b| {
                if data[0] == 255 {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            })
            .collect::<Vec<_>>();
        String::from_utf16(&units).map_err(err)
    } else {
        String::from_utf8(data.to_vec()).map_err(err)
    }
}
fn child<'a, 'b>(n: Node<'a, 'b>, tag: &str) -> Result<Node<'a, 'b>> {
    n.children()
        .find(|c| c.has_tag_name(tag))
        .ok_or_else(|| err(format!("missing {tag}")))
}
fn float(s: &str) -> Result<f32> {
    let x = s.parse::<f32>().map_err(err)?;
    if !x.is_finite() {
        return Err(err("invalid coordinate"));
    }
    Ok(x)
}
fn geometry(n: Node<'_, '_>) -> Result<Clip> {
    let mut faces = vec![];
    for b in n.children().filter(|c| c.has_tag_name("buffer")) {
        let v = child(b, "vertices")?;
        let stride = match v.attribute("type").unwrap_or("standard") {
            "standard" => 9,
            "2tcoords" => 11,
            "tangents" => 15,
            _ => return Err(err("vertex format")),
        };
        let mut it = v.text().unwrap_or("").split_whitespace();
        let mut verts = vec![];
        while let Some(x) = it.next() {
            if verts.len() >= 1_000_000 {
                return Err(err("vertex count"));
            }
            let mut next = || it.next().ok_or_else(|| err("short vertex"));
            let p = [float(x)?, float(next()?)?, float(next()?)?];
            for _ in 0..4 {
                next()?;
            }
            let uv = [float(next()?)?, float(next()?)?];
            for _ in 9..stride {
                next()?;
            }
            verts.push((p, uv));
        }
        let indices = child(b, "indices")?;
        let mut ids = indices.text().unwrap_or("").split_whitespace();
        let at = |s: &str| {
            verts
                .get(s.parse::<usize>().map_err(err)?)
                .copied()
                .ok_or_else(|| err("vertex index"))
        };
        while let Some(i) = ids.next() {
            if faces.len() >= 333333 {
                return Err(err("triangle count"));
            }
            faces.push([
                at(i)?,
                at(ids.next().ok_or_else(|| err("short face"))?)?,
                at(ids.next().ok_or_else(|| err("short face"))?)?,
            ]);
        }
    }
    Clip::from_triangles(&faces).map_err(err)
}
pub(super) fn parse_mesh(data: &[u8]) -> Result<Clip> {
    let xml = xml(data)?;
    let doc = roxmltree::Document::parse(&xml).map_err(err)?;
    geometry(doc.root_element())
}
fn native(face: &Triangle) -> ([glam::Vec3; 3], glam::Vec3) {
    let p = face.map(|([x, y, z], _)| glam::vec3(x, y, -z));
    (p, (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero())
}
fn xyz(v: glam::Vec3) -> String {
    format!("{} {} {}", v.x, v.y, v.z)
}
fn mesh_xml(out: &mut String, faces: &[Triangle]) -> Result<()> {
    out.push_str("<mesh version=\"1.0\">\n");
    // Irrlicht's standard mesh buffer uses 16-bit indices.
    for group in faces.chunks(21845) {
        let n = group.len() * 3;
        writeln!(
            out,
            "<buffer><vertices type=\"standard\" vertexCount=\"{n}\">"
        )
        .unwrap();
        for face in group {
            let (p, normal) = native(face);
            for (point, (_, [u, v])) in p.into_iter().zip(face) {
                writeln!(out, "{} {} ffffffff {u} {v}", xyz(point), xyz(normal)).unwrap();
            }
            if out.len() > MAX {
                return Err(err("mesh size limit"));
            }
        }
        writeln!(out, "</vertices><indices indexCount=\"{n}\">").unwrap();
        for i in 0..n {
            write!(out, "{i} ").unwrap();
        }
        out.push_str("</indices></buffer>\n");
    }
    out.push_str("</mesh>\n");
    Ok(())
}
fn encode(faces: &[Triangle], kind: i64, flags: i64) -> Result<Vec<u8>> {
    if faces.len() > 333333 {
        return Err(err("triangle count"));
    }
    if kind == STL && flags & 2 != 0 {
        let mut b = vec![0; 80];
        b[..7].copy_from_slice(b"binary ");
        b.extend((faces.len() as u32).to_le_bytes());
        for face in faces {
            let (p, n) = native(face);
            for v in [n, p[0], p[1], p[2]] {
                b.extend(v.to_array().into_iter().flat_map(f32::to_le_bytes));
            }
            b.extend([0; 2]);
        }
        return Ok(b);
    }
    let mut out = String::new();
    match kind {
        IRR => mesh_xml(&mut out, faces)?,
        STL => {
            out.push_str("solid mesh\n");
            for face in faces {
                let (p, n) = native(face);
                writeln!(out, "facet normal {}\nouter loop", xyz(n)).unwrap();
                for point in p {
                    writeln!(out, "vertex {}", xyz(point)).unwrap();
                }
                out.push_str("endloop\nendfacet\n");
                if out.len() > MAX {
                    return Err(err("mesh size limit"));
                }
            }
            out.push_str("endsolid mesh\n");
        }
        DAE => {
            let n = faces.len() * 3;
            out.push_str(r##"<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1"><asset><created>1970-01-01T00:00:00Z</created><modified>1970-01-01T00:00:00Z</modified><up_axis>Y_UP</up_axis></asset><library_geometries><geometry id="geom"><mesh>"##);
            for (id, stride, names) in [("pos", 3, "XYZ"), ("uv", 2, "ST")] {
                write!(
                    out,
                    r##"<source id="{id}"><float_array id="{id}-data" count="{}">"##,
                    n * stride
                )
                .unwrap();
                for face in faces {
                    for (p, [u, v]) in face {
                        if stride == 3 {
                            write!(out, "{} ", xyz((*p).into())).unwrap()
                        } else {
                            write!(out, "{u} {} ", 1. - v).unwrap()
                        }
                    }
                    if out.len() > MAX {
                        return Err(err("mesh size limit"));
                    }
                }
                write!(out,r##"</float_array><technique_common><accessor source="#{id}-data" count="{n}" stride="{stride}">"##).unwrap();
                for key in names.chars() {
                    write!(out, r#"<param name="{key}" type="float"/>"#).unwrap();
                }
                out.push_str("</accessor></technique_common></source>");
            }
            write!(out,r##"<vertices id="vertices"><input semantic="POSITION" source="#pos"/></vertices><triangles count="{}"><input semantic="VERTEX" source="#vertices" offset="0"/><input semantic="TEXCOORD" source="#uv" offset="0" set="0"/><p>"##,faces.len()).unwrap();
            for i in 0..n {
                write!(out, "{i} ").unwrap();
            }
            out.push_str(r##"</p></triangles></mesh></geometry></library_geometries><library_visual_scenes><visual_scene id="main"><node><instance_geometry url="#geom"/></node></visual_scene></library_visual_scenes><scene><instance_visual_scene url="#main"/></scene></COLLADA>"##);
        }
        _ => return Err(err("mesh writer type")),
    }
    Ok(out.into_bytes())
}
fn file(rt: &Rt, d: H, f: H, write: bool) -> Result<(String, usize)> {
    let class = if write { "IWriteFile" } else { "IReadFile" };
    if !rt.object_class_infos(f).iter().any(|c| c == class)
        || field(rt, f, "__fileSystem")? != field(rt, d, "fileSystem")?
    {
        return Err(err(class));
    }
    Ok((
        rt.object_member(f, "__filePath").to_tjs_string()?,
        integer(rt, f, "__pos")?.try_into().map_err(err)?,
    ))
}
fn write_file(rt: &mut Rt, d: H, f: H, data: &[u8]) -> Result<()> {
    let (path, at) = file(rt, d, f, true)?;
    let end = at
        .checked_add(data.len())
        .filter(|n| *n <= MAX)
        .ok_or_else(|| err("file size limit"))?;
    let mut buf = rt.read_storage_binary(&path, "")?;
    buf.resize(buf.len().max(end), 0);
    buf[at..end].copy_from_slice(data);
    crate::binary_stream::commit(rt, &path, &buf)?;
    rt.set_object_member(f, "__pos", I(end as i64));
    Ok(())
}
pub(super) fn register(rt: &mut Rt, m: H, d: H) {
    for op in ["loadScene", "loadSceneFile", "saveScene", "saveSceneFile"] {
        rt.register_object_native(m, op, move |rt: &mut Rt, _, a: Vec<V>| {
            let stream = op.ends_with("File");
            if a.is_empty() {
                return Err(TjsError::bad_param_count());
            }
            if op.starts_with("save") {
                let bytes = save(rt, m)?;
                if stream {
                    write_file(rt, d, obj(&a, 0)?, &bytes)?;
                } else {
                    let path = files::output(rt, d, &string(&a, 0, op)?)?;
                    crate::binary_stream::commit(rt, &path, &bytes)?;
                }
            } else if stream {
                let f = obj(&a, 0)?;
                let (path, at) = file(rt, d, f, false)?;
                let bytes = files::read(
                    rt,
                    d,
                    &if path.contains("://") {
                        path
                    } else {
                        format!("/{path}")
                    },
                )?;
                restore(
                    rt,
                    m,
                    d,
                    bytes.get(at..).ok_or_else(|| err("stream position"))?,
                )?;
                rt.set_object_member(f, "__pos", I(bytes.len() as i64));
            } else {
                let bytes = files::read(rt, d, &string(&a, 0, op)?)?;
                restore(rt, m, d, &bytes)?;
            }
            Ok(I(1))
        });
    }
    rt.register_object_native(m, "createMeshWriter", move |rt: &mut Rt, _, a: Vec<V>| {
        let kind = need_int(&a, 0, "writer")?;
        if !matches!(kind, IRR | STL | DAE) {
            return Ok(V::Null);
        }
        let w = rt.alloc_ordinary_object();
        rt.add_object_class_info(w, "IMeshWriter");
        rt.register_object_native(w, "getType", move |_: &mut Rt, _, _| Ok(I(kind)));
        rt.register_object_native(w, "writeMesh", move |rt: &mut Rt, _, a: Vec<V>| {
            if a.len() < 3 {
                return Err(TjsError::bad_param_count());
            }
            let mesh = obj(&a, 1)?;
            let Shape::Mesh(faces) = mesh::sample_mesh(rt, mesh, mesh)? else {
                return Err(err("mesh"));
            };
            let data = encode(&faces, kind, int(&a, 2, 0)?)?;
            write_file(rt, d, obj(&a, 0)?, &data)?;
            Ok(I(1))
        });
        Ok(O(w))
    });
}

fn attr(out: &mut String, t: &str, k: &str, v: &str) {
    let v = v
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\r', "&#13;")
        .replace('\n', "&#10;");
    writeln!(out, r#"<{t} name="{k}" value="{v}"/>"#).unwrap();
}
const NUM: &[(&str, &str)] = &[
    ("Fovy", "fov"),
    ("Aspect", "aspectRatio"),
    ("ZNear", "nearValue"),
    ("ZFar", "farValue"),
    ("WaveHeight", "waveHeight"),
    ("WaveSpeed", "waveSpeed"),
    ("WaveLength", "waveLength"),
    ("FramesPerSecond", "__speed"),
    ("Infinity", "__distance"),
    ("HorizontalResolution", "__cols"),
    ("VerticalResolution", "__rows"),
    ("TexturePercentage", "__fraction"),
    ("SpherePercentage", "__arc"),
    ("TerrainExtent", "__terrainExtent"),
];
const VECTORS: &[(&str, &str)] = &[
    ("Position", "position"),
    ("Rotation", "rotation"),
    ("Scale", "scale"),
    ("Target", "target"),
    ("UpVector", "upVector"),
];
const FLAGS: &[(&str, &str)] = &[
    ("Wireframe", "__wire"),
    ("Lighting", "__lit"),
    ("GouraudShading", "__smooth"),
    ("FogEnable", "__fog"),
];
fn save(rt: &Rt, m: H) -> Result<Vec<u8>> {
    let root = field(rt, m, "__root")?;
    let mut out = String::from("<irr_scene>\n");
    let mut stack = vec![root];
    for n in graph::nodes(rt, m, root)?.into_iter().skip(1) {
        let p = field(rt, n, "parent")?;
        while stack.last() != Some(&p) {
            stack.pop().ok_or_else(|| err("node parent"))?;
            out.push_str("</node>\n");
        }
        if stack.len() > 64 || out.len() > MAX {
            return Err(err("scene limit"));
        }
        stack.push(n);
        let kind = rt.object_member(n, "__kind").to_tjs_string()?;
        let ty = graph::TYPES
            .iter()
            .find(|t| t.2 == kind)
            .ok_or_else(|| err(&kind))?
            .1;
        writeln!(out, r#"<node type="{ty}"><attributes>"#).unwrap();
        let get = |k| rt.object_member(n, k);
        for (tag, key, k) in [
            ("string", "Name", "name"),
            ("int", "Id", "id"),
            ("string", "Text", "__text"),
            (
                "float",
                if ty == "sphere" { "Radius" } else { "Size" },
                "__size",
            ),
        ] {
            if rt.has_object_member(n, k) {
                attr(&mut out, tag, key, &get(k).to_tjs_string()?);
            }
        }
        for &(key, k) in NUM {
            if rt.has_object_member(n, k) {
                attr(&mut out, "float", key, &get(k).to_tjs_string()?);
            }
        }
        for &(key, k) in VECTORS {
            if get(k).object_handle().is_some() {
                let [x, y, z] = vector(rt, n, k)?;
                attr(&mut out, "vector3d", key, &format!("{x}, {y}, {z}"));
            }
        }
        for (key, k) in [
            ("Visible", "visible"),
            ("Looping", "__loop"),
            ("UseZFail", "__fail"),
        ] {
            if rt.has_object_member(n, k) {
                attr(
                    &mut out,
                    "bool",
                    key,
                    if get(k).is_truthy() { "true" } else { "false" },
                );
            }
        }
        if let Some(mat) = get("__matrix").object_handle() {
            attr(
                &mut out,
                "matrix",
                "RelativeTransformationMatrix",
                &math::load(rt, mat)?
                    .to_cols_array()
                    .map(|x| x.to_string())
                    .join(", "),
            );
        }
        if let Some(light) = get("__light").object_handle() {
            attr(
                &mut out,
                "float",
                "Radius",
                &rt.object_member(light, "radius").to_tjs_string()?,
            );
            let col = field(rt, light, "diffuseColor")?;
            let mut rgba = vec![];
            for key in ["r", "g", "b", "a"] {
                rgba.push(rt.object_member(col, key).to_real()?.to_string());
            }
            attr(&mut out, "colorf", "DiffuseColor", &rgba.join(", "));
        }
        if let Some(s) = get("size").object_handle() {
            for (key, k) in [("Width", "width"), ("Height", "height")] {
                attr(
                    &mut out,
                    "float",
                    key,
                    &rt.object_member(s, k).to_tjs_string()?,
                );
            }
            for (key, k) in [("Shade_Top", "__top"), ("Shade_Down", "__bottom")] {
                let [r, g, b, a] = driver::color(rt, &get(k))?;
                attr(
                    &mut out,
                    "color",
                    key,
                    &format!("{a:02x}{r:02x}{g:02x}{b:02x}"),
                );
            }
        }
        let mut embed = None;
        if let Some(mesh) = get("__mesh").object_handle() {
            if rt.has_object_member(mesh, "__source") {
                attr(
                    &mut out,
                    "string",
                    "Mesh",
                    &rt.object_member(mesh, "__source").to_tjs_string()?,
                );
            } else {
                embed = Some(mesh);
            }
        }
        out.push_str("</attributes><materials><attributes>\n");
        for &(key, k) in FLAGS {
            attr(
                &mut out,
                "bool",
                key,
                if get(k).is_truthy() { "true" } else { "false" },
            );
        }
        attr(
            &mut out,
            "int",
            "MaterialType",
            &integer(rt, n, "__materialType")?.to_string(),
        );
        for (i, k) in ["__texture", "__texture1", "__texture2", "__texture3"]
            .into_iter()
            .enumerate()
        {
            if let Some(tex) = get(k).object_handle() {
                attr(
                    &mut out,
                    "texture",
                    &format!("Texture{}", i + 1),
                    &rt.object_member(tex, "__path").to_tjs_string()?,
                );
            }
        }
        out.push_str("</attributes></materials>\n");
        animators::save(rt, n, &mut out)?;
        if let Some(mesh) = embed
            && let Shape::Mesh(faces) = mesh::sample_mesh(rt, mesh, mesh)?
        {
            mesh_xml(&mut out, &faces)?;
        }
    }
    for _ in 1..stack.len() {
        out.push_str("</node>\n");
    }
    out.push_str("</irr_scene>\n");
    if out.len() > MAX {
        return Err(err("scene size limit"));
    }
    Ok(out.into_bytes())
}
fn tuple<const N: usize>(s: &str) -> Result<[f32; N]> {
    let mut it = s
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty());
    let mut v = [0.; N];
    for f in &mut v {
        *f = float(it.next().ok_or_else(|| err("missing component"))?)?;
    }
    if it.next().is_some() {
        return Err(err("unexpected component"));
    }
    Ok(v)
}
fn load_node(rt: &mut Rt, m: H, d: H, p: H, n: Node<'_, '_>, depth: usize) -> Result<()> {
    if depth > 64 {
        return Err(err("scene depth"));
    }
    let ty = n.attribute("type").unwrap_or("");
    let mut op = graph::TYPES
        .iter()
        .find(|t| t.1.eq_ignore_ascii_case(ty))
        .ok_or_else(|| err(format!("scene node type {ty}")))?
        .2;
    let mut attrs = std::collections::BTreeMap::new();
    for b in n.children().filter(|c| c.has_tag_name("attributes")).chain(
        child(n, "materials")
            .and_then(|v| child(v, "attributes"))
            .ok(),
    ) {
        for a in b.children().filter(|c| c.is_element()) {
            if let (Some(k), Some(v)) = (a.attribute("name"), a.attribute("value")) {
                attrs.insert(k, v);
            }
        }
    }
    let get = |k: &str| attrs.get(k).copied();
    let num = |k: &str, def: f32| -> Result<V> {
        Ok(F(get(k).map(float).transpose()?.unwrap_or(def) as f64))
    };
    let flag = |k: &str, def: bool| {
        I(get(k)
            .map_or(def, |s| s.eq_ignore_ascii_case("true") || s == "1")
            .into())
    };
    let color = |k: &str| {
        u32::from_str_radix(get(k).unwrap_or("ffffffff").trim_start_matches("0x"), 16)
            .map(|x| I(x.into()))
            .map_err(err)
    };
    let id = I(get("Id").unwrap_or("-1").parse().map_err(err)?);
    let parent = O(p);
    let mut textures = Vec::new();
    for i in 1..=4 {
        if let Some(path) = get(&format!("Texture{i}")).filter(|s| !s.is_empty()) {
            textures.push((
                i,
                rt.call_object_method(d, "getTexture", vec![Str(path.into())])?,
            ));
        }
    }
    let args = match op {
        "addEmptySceneNode" | "addDummyTransformationSceneNode" => vec![parent, id],
        "addCubeSceneNode" => vec![num("Size", 10.)?, parent, id],
        "addSphereSceneNode" => vec![num("Radius", 5.)?, num("PolyCountX", 16.)?, parent, id],
        "addCameraSceneNode" => vec![parent, V::Null, V::Null, id],
        "addParticleSystemSceneNode" => vec![I(0), parent, id],
        "addLightSceneNode" => {
            let rgba = tuple::<4>(get("DiffuseColor").unwrap_or("1 1 1 1"))?;
            let l = lighting::construct(rt, "SColorf", &rgba.map(|v| F(v.into())))?;
            vec![parent, V::Null, O(l), num("Radius", 100.)?, id]
        }
        "addSkyDomeSceneNode" => vec![
            textures
                .first()
                .ok_or_else(|| err("sky texture"))?
                .1
                .clone(),
            num("HorizontalResolution", 16.)?,
            num("VerticalResolution", 8.)?,
            num("TexturePercentage", 1.)?,
            num("SpherePercentage", 1.)?,
            parent,
            id,
        ],
        "addBillboardSceneNode" | "addTextSceneNode" | "addBillboardTextSceneNode" => {
            let dim = O(value(
                rt,
                "dimension2df",
                &[num("Width", 10.)?, num("Height", 10.)?],
            )?);
            let text = Str(get("Text").unwrap_or("").into());
            let top = color("Shade_Top")?;
            let bot = color("Shade_Down")?;
            match op {
                "addTextSceneNode" => vec![V::Null, text, top, parent, V::Null, id],
                "addBillboardTextSceneNode" => {
                    vec![V::Null, text, parent, dim, V::Null, id, top, bot]
                }
                _ => vec![parent, dim, V::Null, id, top, bot],
            }
        }
        "shadowVolume" => vec![id, flag("UseZFail", true), num("Infinity", 10000.)?],
        "addAnimatedMeshSceneNode"
        | "addMeshSceneNode"
        | "addWaterSurfaceSceneNode"
        | "addTerrainSceneNode" => {
            let mesh = if let Some(path) = get("Mesh").filter(|v| !v.is_empty()) {
                rt.call_object_method(m, "getMesh", vec![Str(path.into())])?
            } else {
                O(mesh::generated(rt, geometry(child(n, "mesh")?)?)?)
            };
            if op == "addTerrainSceneNode" {
                op = "addMeshSceneNode";
            }
            if op == "addWaterSurfaceSceneNode" {
                vec![
                    mesh,
                    num("WaveHeight", 2.)?,
                    num("WaveSpeed", 300.)?,
                    num("WaveLength", 10.)?,
                    parent,
                    id,
                ]
            } else {
                vec![mesh, parent, id]
            }
        }
        _ => return Err(err("unsupported node")),
    };
    let h = if op == "shadowVolume" {
        rt.call_object_method(p, "addShadowVolumeSceneNode", args)?
    } else {
        rt.call_object_method(m, op, args)?
    }
    .object_handle()
    .ok_or_else(|| err("node factory"))?;
    if ty == "terrain" {
        rt.set_object_member(h, "__kind", Str("addTerrainSceneNode".into()));
    }
    rt.set_object_member(h, "name", Str(get("Name").unwrap_or("").into()));
    rt.set_object_member(h, "visible", flag("Visible", true));
    for &(key, k) in VECTORS {
        if let Some(v) = get(key) {
            let coord = value(rt, "vector3df", &tuple::<3>(v)?.map(|v| F(v.into())))?;
            rt.set_object_member(h, k, O(coord));
        }
    }
    for &(key, k) in NUM {
        if let Some(v) = get(key) {
            rt.set_object_member(h, k, F(float(v)?.into()));
        }
    }
    if let Some(mat) = get("RelativeTransformationMatrix") {
        math::save(
            rt,
            field(rt, h, "__matrix")?,
            glam::Mat4::from_cols_array(&tuple(mat)?),
        )?;
    }
    for &(key, k) in FLAGS {
        if get(key).is_some() {
            rt.set_object_member(h, k, flag(key, false));
        }
    }
    if get("MaterialType").is_some() {
        rt.set_object_member(h, "__materialType", num("MaterialType", 0.)?);
    }
    if get("Looping").is_some() {
        rt.set_object_member(h, "__loop", flag("Looping", true));
    }
    for (i, t) in textures {
        rt.set_object_member(
            h,
            ["__texture", "__texture1", "__texture2", "__texture3"][i - 1],
            t,
        );
    }
    animators::restore(rt, m, d, h, n)?;
    for c in n.children().filter(|c| c.has_tag_name("node")) {
        load_node(rt, m, d, h, c, depth + 1)?;
    }
    Ok(())
}
fn restore(rt: &mut Rt, m: H, d: H, bytes: &[u8]) -> Result<()> {
    let s = xml(bytes)?;
    let doc = roxmltree::Document::parse(&s).map_err(err)?;
    let root = doc.root_element();
    if !root.has_tag_name("irr_scene") {
        return Err(err("expected irr_scene"));
    }
    let start = integer(rt, m, "__count")?;
    let camera = rt.object_member(m, "activeCamera");
    let parent = field(rt, m, "__root")?;
    for c in root.children().filter(|v| v.has_tag_name("node")) {
        if let Err(e) = load_node(rt, m, d, parent, c, 1) {
            for i in start..integer(rt, m, "__count")? {
                rt.delete_object_member(m, &format!("__node{i}"));
            }
            rt.set_object_member(m, "__count", I(start));
            rt.set_object_member(m, "activeCamera", camera);
            return Err(e);
        }
    }
    Ok(())
}
