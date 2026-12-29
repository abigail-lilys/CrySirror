// SPDX-License-Identifier: MPL-2.0
//! win32dialog d2c94f61, loadResource. PE modules are only read as resources.
use super::*;
use crysirror_resource::{
    pe::{PeData, PeResourceName as Key},
    pe_dialog::{Field, Template},
};
fn error(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("WIN32Dialog.loadResource: {e}"))
}
fn field(v: Field) -> Variant {
    match v {
        Field::Text(s) => Variant::String(s),
        Field::Ordinal(n) => Variant::Integer(n.into()),
    }
}
pub(crate) fn load(rt: &mut Rt, this: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, this, "WIN32Dialog.loadResource")?;
    let path = match args.first() {
        Some(Variant::String(s)) => s.clone(),
        _ => rt.object_member(h, "__resourceModule").to_tjs_string()?,
    };
    if path.is_empty() {
        return Err(error("missing module"));
    }
    let bytes = rt.read_storage_binary(&path, "")?;
    let pe = PeData::parse(&bytes).map_err(error)?;
    let Some(name) = args
        .get(1)
        .filter(|v| !matches!(v, Variant::Void | Variant::Null))
    else {
        rt.set_object_member(h, "__resourceModule", Variant::String(path));
        rt.delete_object_member(h, "__hasDialogTemplate");
        return Ok(Variant::Void);
    };
    let rows = pe.raw_resources(&Key::Id(5), &|| Ok(())).map_err(error)?;
    let resource = rows
        .iter()
        .filter(|row| match (&row.name, name) {
            (Key::Name(s), Variant::String(v)) => s.eq_ignore_ascii_case(v),
            (Key::Id(i), Variant::Integer(v)) => i64::from(*i) == *v,
            (Key::Id(i), Variant::String(s)) => {
                s.strip_prefix('#').and_then(|v| v.parse::<u32>().ok()) == Some(*i)
            }
            _ => false,
        })
        .min_by_key(|r| r.language)
        .ok_or_else(|| error("dialog resource not found"))?;
    let template = Template::parse(&resource.bytes).map_err(error)?;
    let mut parts = Vec::new();
    for (index, item) in std::iter::once(template.header)
        .chain(template.items)
        .enumerate()
    {
        let part = rt.alloc_dictionary_object();
        for (k, v) in ["x", "y", "cx", "cy"].into_iter().zip(item.rect) {
            rt.set_object_member(part, k, Variant::Integer(v.into()))
        }
        for (k, v) in [
            ("style", item.style),
            ("exStyle", item.extended_style),
            ("id", item.id),
        ] {
            rt.set_object_member(part, k, Variant::Integer(v.into()))
        }
        rt.set_object_member(part, "windowClass", field(item.class));
        rt.set_object_member(part, "title", field(item.title));
        if index == 0
            && let Some((pt, face)) = &template.font
        {
            rt.set_object_member(part, "pointsize", Variant::Integer((*pt).into()));
            rt.set_object_member(part, "typeface", Variant::String(face.clone()));
        }
        parts.push(Variant::Object(part));
    }
    let controls = rt.alloc_array_object(parts);
    rt.set_object_member(h, "__hasDialogTemplate", Variant::Object(controls));
    rt.set_object_member(h, "__resourceModule", Variant::String(path));
    Ok(Variant::Void)
}
pub(crate) fn class_name(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let h = this_of(rt, this, "WIN32Dialog.getItemClassName")?;
    let id = args[0].to_integer()?;
    if let Some(items) = rt
        .object_member(h, "__hasDialogTemplate")
        .object_handle()
        .and_then(|o| rt.array_elements(o))
    {
        for item in items.iter().skip(1).filter_map(Variant::object_handle) {
            if rt.object_member(item, "id").to_integer()? != id {
                continue;
            }
            let class = rt.object_member(item, "windowClass").to_tjs_string()?;
            return Ok(Variant::String(
                match class.as_str() {
                    "128" => "Button",
                    "129" => "Edit",
                    "130" => "Static",
                    "131" => "ListBox",
                    "132" => "ScrollBar",
                    "133" => "ComboBox",
                    _ => &class,
                }
                .to_owned(),
            ));
        }
    }
    Ok(Variant::String(String::new()))
}
