// SPDX-License-Identifier: MPL-2.0
//! Portable CHOOSECOLOR semantics: RGB controls and sixteen custom swatches.
use super::*;
fn update(rt: &mut Rt, h: ObjectHandle, rgb: i64, sliders: bool) -> Result<()> {
    let [_, r, g, b] = (rgb as u32).to_be_bytes();
    if sliders {
        for (i, n) in [r, g, b].into_iter().enumerate() {
            controls::call(
                rt,
                Some(h),
                [10 + i as i64, n as i64, 0, 255, 0]
                    .map(Variant::Integer)
                    .to_vec(),
                "setScrollInfo",
            )?;
        }
    }
    rt.set_object_member(h, "__rgb", Variant::Integer(rgb & 0xffffff));
    set_item_text(
        rt,
        Some(h),
        vec![
            Variant::Integer(15),
            Variant::String(format!("#{r:02X}{g:02X}{b:02X}")),
        ],
    )?;
    if let Some(widget) = control(rt, h, 14).map(|c| c.widget) {
        use crysirror_scene::ui::menu::MenuBitmap;
        let icon = MenuBitmap::Pixels(vec![[r, g, b, 255]; MenuBitmap::SIDE.pow(2)]);
        rt.host_mut()
            .ui_op(json!({"op":"set_bitmap","id":widget,"bitmap":icon}));
    }
    Ok(())
}
pub(crate) fn choose(rt: &mut Rt, _: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant> {
    let opts = args.get(1).and_then(Variant::object_handle);
    let opt = |k: &str| opts.map(|o| rt.object_member(o, k)).unwrap_or_default();
    let initial = opt("color").to_integer()? & 0xffffff;
    let custom = !opt("disableCustomColor").is_truthy();
    let palette = opt("palette").object_handle();
    let mut colors = [
        0x000000, 0x808080, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff,
        0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xff8000,
    ];
    if let Some(values) = palette.and_then(|p| rt.array_elements(p)) {
        for (dst, v) in colors.iter_mut().zip(values) {
            *dst = v.to_integer()? & 0xffffff
        }
    }
    let h = rt.alloc_ordinary_object();
    rt.set_object_member(h, "__picker", Variant::Integer(1));
    if let Some(p) = palette {
        rt.set_object_member(h, "__palette", Variant::Object(p))
    }
    let mut parts = vec![];
    let mut add = |id: i64, class: i64, title: &str, rect: [i64; 4], color: Option<i64>| {
        let part = rt.alloc_dictionary_object();
        for (k, v) in ["x", "y", "cx", "cy"].into_iter().zip(rect) {
            rt.set_object_member(part, k, Variant::Integer(v))
        }
        rt.set_object_member(part, "windowClass", Variant::Integer(class));
        rt.set_object_member(part, "id", Variant::Integer(id));
        rt.set_object_member(part, "title", Variant::String(title.into()));
        if let Some(rgb) = color {
            rt.set_object_member(part, "__swatch", Variant::Integer(rgb))
        }
        parts.push(Variant::Object(part));
    };
    add(0, 0, "RGB", [0, 0, 222, 160], None);
    for (i, rgb) in colors.into_iter().enumerate() {
        let j = i as i64;
        add(
            100 + j,
            128,
            "",
            [8 + j % 8 * 26, 5 + j / 8 * 22, 23, 20],
            Some(rgb),
        );
    }
    if custom {
        for (i, label) in ["R", "G", "B"].into_iter().enumerate() {
            let y = 55 + i as i64 * 22;
            add(20 + i as i64, 130, label, [8, y, 16, 16], None);
            add(10 + i as i64, 132, "", [24, y, 120, 15], None)
        }
    }
    add(14, 130, "", [150, 54, 60, 40], None);
    add(15, 130, "", [150, 96, 60, 18], None);
    add(1, 128, "OK", [118, 128, 44, 20], None);
    add(2, 128, "Cancel", [166, 128, 46, 20], None);
    let parts = rt.alloc_array_object(parts);
    rt.set_object_member(h, "__hasDialogTemplate", Variant::Object(parts));
    rt.register_object_native(h, "onInit", move |rt: &mut Rt, _, _| {
        update(rt, h, initial, custom)?;
        Ok(Variant::Void)
    });
    rt.register_object_native(h, "onCommand", move |rt: &mut Rt, _, a: Vec<Variant>| {
        let id = a[1].to_integer()? & 65535;
        match id {
            1 | 2 => {
                let rgb = rt.object_member(h, "__rgb").to_integer()?;
                if id == 1
                    && custom
                    && let Some(p) = palette
                    && rt.array_elements(p).is_some()
                {
                    let mut entries = colors;
                    entries[0] = rgb;
                    for (i, c) in entries.iter().enumerate() {
                        rt.put_object_member(p, &i.to_string(), Variant::Integer(*c))?;
                    }
                }
                return close_template(
                    rt,
                    Some(h),
                    vec![Variant::Integer(if id == 1 { rgb } else { -1 })],
                );
            }
            10..=12 => {
                let mut rgb = 0;
                for i in 10..=12 {
                    rgb = rgb * 256 + control(rt, h, i).map_or(0, |c| c.scroll.pos)
                }
                update(rt, h, rgb, false)?;
            }
            100..=115 => update(rt, h, colors[id as usize - 100], custom)?,
            _ => (),
        }
        Ok(Variant::Void)
    });
    open_template(rt, h)
}
