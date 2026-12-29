// SPDX-License-Identifier: MPL-2.0
//! Data-only subset of EFormResourceManager::ReadSkinFile.
use crate::image::Text;
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    pub asset: Text,
    pub rect: Option<[i32; 4]>,
}
#[derive(Clone)]
pub(crate) struct Item {
    pub name: Text,
    pub normal: crate::sprite::Paint,
    pub focus: Option<Frame>,
    pub checked: Option<Frame>,
    pub button: bool,
    pub slider: Option<(usize, Frame)>,
    pub rect: [i32; 4],
}
pub(crate) struct Page {
    pub pos: [i32; 2],
    pub size: [i32; 2],
    pub items: Vec<Item>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextStyle {
    pub size: u16,
    pub color: [u8; 4],
}
impl Default for TextStyle {
    fn default() -> Self {
        Self {
            size: 24,
            color: [255; 4],
        }
    }
}
pub(crate) struct Skin {
    pub text_styles: BTreeMap<Text, TextStyle>,
    pub pages: BTreeMap<Text, Result<Page>>,
    pub images: BTreeMap<Text, Text>,
}
fn attr<'a>(node: roxmltree::Node<'a, '_>, key: &str) -> Result<&'a str> {
    node.attribute(key)
        .with_context(|| format!("missing skin {key}"))
}
pub(crate) fn parse(data: &[u8], root: &str) -> Result<Skin> {
    let text = match std::str::from_utf8(data) {
        Ok(s) => std::borrow::Cow::Borrowed(s),
        Err(_) => encoding_rs::SHIFT_JIS
            .decode_without_bom_handling_and_without_replacement(data)
            .context("skin encoding")?,
    };
    let doc = roxmltree::Document::parse_with_options(
        &text,
        roxmltree::ParsingOptions {
            nodes_limit: 32768,
            ..Default::default()
        },
    )?;
    let skin = doc.root_element();
    ensure!(skin.has_tag_name("skin"), "expected skin");
    let mut images = BTreeMap::new();
    for n in skin
        .children()
        .filter(|n| n.has_tag_name("resource"))
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name("image"))
    {
        let path = attr(n, "src")?.replace('\\', "/");
        ensure!(
            !path.split('/').any(|s| matches!(s, "" | "." | "..")) && !path.contains(':'),
            "invalid skin path"
        );
        images.insert(attr(n, "id")?, Text::from(format!("{root}/{path}")));
    }
    let frame = |key: &str| -> Result<Frame> {
        let (id, rect) = if let Some((id, r)) = key.split_once(":RECT(") {
            let values = r
                .strip_suffix(')')
                .context("skin rect")?
                .split(',')
                .map(|s| s.trim().parse::<i32>())
                .collect::<Result<Vec<_>, _>>()?;
            ensure!(
                values.len() == 4 && values.iter().all(|n| (0..=32768).contains(n)),
                "invalid skin rectangle"
            );
            (id, Some([values[0], values[1], values[2], values[3]]))
        } else {
            (key, None)
        };
        Ok(Frame {
            asset: images
                .get(id)
                .with_context(|| format!("unknown form image {id}"))?
                .clone(),
            rect,
        })
    };
    let mut styles = BTreeMap::new();
    for n in skin
        .children()
        .filter(|n| n.has_tag_name("declare_style"))
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name("style"))
    {
        styles.insert(attr(n, "id")?, n);
    }
    let mut text_styles = BTreeMap::new();
    for (&name, style) in &styles {
        if style.attribute("type") != Some("static_text") {
            continue;
        }
        let mut params = TextStyle::default();
        for c in style.children() {
            if c.has_tag_name("font")
                && let Some(size) = c.attribute("size").and_then(|s| s.parse::<u16>().ok())
            {
                params.size = size.clamp(1, 512);
            }
            if c.has_tag_name("text") {
                if let Some(color) = c
                    .attribute("color")
                    .and_then(|s| u32::from_str_radix(s.trim_end_matches('H'), 16).ok())
                {
                    params.color = [(color >> 16) as u8, (color >> 8) as u8, color as u8, 255];
                }
                if let Some(t) = c
                    .attribute("transparency")
                    .and_then(|s| s.parse::<u16>().ok())
                {
                    params.color[3] = ((256 - u32::from(t.min(256))) * 255 / 256) as u8;
                }
            }
        }
        text_styles.insert(Text::from(name), params);
    }
    let mut pages = BTreeMap::new();
    for page in skin.children().filter(|n| n.has_tag_name("page")) {
        // Loading a skin also registers pages that may never be opened.
        // Report unsupported widgets at CreateFormPage, with the page ID.
        let id = attr(page, "id")?;
        let parsed = (|| -> Result<Page> {
            let size = [
                attr(page, "width")?.parse()?,
                attr(page, "height")?.parse()?,
            ];
            let mut items = vec![];
            for n in page.children().filter(|n| n.is_element()) {
                let button = n.has_tag_name("button");
                let mut slider = None;
                let (normal, focus, checked) = if n.has_tag_name("scroll_bar") {
                    let style = styles.get(attr(n, "style")?).context("scroll bar style")?;
                    let child = |key: &str| {
                        style
                            .children()
                            .find(|c| c.has_tag_name(key))
                            .context("missing scroll style")
                    };
                    let axis = match attr(child("arrange")?, "type")? {
                        "horz" => 0,
                        "vert" => 1,
                        _ => bail!("unknown scroll direction"),
                    };
                    let base = child("normal")?;
                    slider = Some((axis, frame(attr(base, "bar")?)?));
                    (
                        crate::sprite::Paint::Form(frame(attr(base, "column")?)?),
                        child("focus")
                            .ok()
                            .and_then(|c| c.attribute("column"))
                            .map(frame)
                            .transpose()?,
                        None,
                    )
                } else if button {
                    let style = styles.get(attr(n, "style")?).context("button style")?;
                    let variant = |name: &str| {
                        style
                            .children()
                            .find(|n| n.has_tag_name(name))
                            .and_then(|n| n.attribute("image"))
                            .map(frame)
                            .transpose()
                    };
                    (
                        crate::sprite::Paint::Form(variant("normal")?.context("normal image")?),
                        variant("focus")?,
                        variant("active_pushed")?,
                    )
                } else if n.has_tag_name("image") {
                    (
                        crate::sprite::Paint::Form(frame(attr(n, "rsrc")?)?),
                        None,
                        None,
                    )
                } else if n.has_tag_name("static_text") {
                    (
                        crate::sprite::Paint::Text(
                            n.attribute("text").unwrap_or_default().into(),
                            n.attribute("style")
                                .and_then(|s| text_styles.get(s))
                                .copied()
                                .unwrap_or_default(),
                        ),
                        None,
                        None,
                    )
                } else {
                    bail!("unsupported form item {}", n.tag_name().name())
                };
                let number = |key: &str, default: i32| -> Result<i32> {
                    Ok(n.attribute(key)
                        .map(str::parse)
                        .transpose()?
                        .unwrap_or(default))
                };
                let mut rect = [
                    number("x", 0)?,
                    number("y", 0)?,
                    number("width", size[0])?,
                    number("height", size[1])?,
                ];
                if let Some((axis, _)) = slider
                    && let crate::sprite::Paint::Form(f) = &normal
                {
                    let [_, _, w, h] = f.rect.context("scroll column dimensions")?;
                    let extent = number("width", [w, h][axis])?;
                    rect[2] = w;
                    rect[3] = h;
                    rect[2 + axis] = extent;
                }
                ensure!(items.len() < 256, "too many form items");
                items.push(Item {
                    name: attr(n, "id")?.into(),
                    normal,
                    focus,
                    checked,
                    rect,
                    button: button || slider.is_some(),
                    slider,
                });
            }
            Ok(Page {
                pos: [
                    page.attribute("x").unwrap_or("0").parse()?,
                    page.attribute("y").unwrap_or("0").parse()?,
                ],
                size,
                items,
            })
        })();
        ensure!(
            pages.insert(id.into(), parsed).is_none(),
            "duplicate form {id}"
        );
    }
    Ok(Skin {
        text_styles,
        pages,
        images: images
            .into_iter()
            .map(|(name, path)| (name.into(), path))
            .collect(),
    })
}
