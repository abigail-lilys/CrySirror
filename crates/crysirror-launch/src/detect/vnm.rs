// SPDX-License-Identifier: MPL-2.0
//! Visual Novel Maker: `data/ENGINE.js` beside a page that loads it — a
//! deployed or web build (`index.html`, scripts bundled in `data/SCRIPTS.js`)
//! or a project/test folder (`GameOffline.html` loading `development/*.js`).
//! The screen size is `$PARAMS.resolution` (in `development/$PARAMS_*.js`
//! or the bundled scripts), 1280×720 when absent. Game fonts are the
//! `@font-face` rules of `resources/fonts.css` (family → file under
//! `resources/`) and the files of `resources/Graphics/Fonts` by name.
use super::*;
use crate::source_path::SourceFile;
use sha2::{Digest, Sha256};
use std::io::Read;

fn resolution(text: &str) -> Option<[u32; 2]> {
    let at = text.find("\"resolution\"")?;
    let rest = &text[at..text.len().min(at + 200)];
    let num = |key: &str| -> Option<u32> {
        let p = rest.find(key)? + key.len();
        let digits: String = rest[p..].chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    };
    Some([num("\"width\"")?.clamp(1, 8192), num("\"height\"")?.clamp(1, 8192)])
}

const FONT_EXTS: [&str; 5] = ["ttf", "otf", "ttc", "woff", "woff2"];

/// (family, url) of each `@font-face` rule.
fn font_faces(css: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for rule in css.split("@font-face").skip(1) {
        let Some(body) = rule.split_once('{').and_then(|(_, b)| b.split_once('}')).map(|(b, _)| b) else { continue };
        let value = |key: &str| -> Option<String> {
            let at = body.find(key)? + key.len();
            let v = body[at..].trim_start().strip_prefix(':')?.split(';').next()?.trim();
            Some(v.to_owned())
        };
        let Some(family) = value("font-family").map(|f| f.trim_matches(['\'', '"']).to_owned()) else { continue };
        let Some(url) = value("src").and_then(|s| {
            let inner = s.split_once("url(")?.1.split_once(')')?.0;
            Some(inner.trim().trim_matches(['\'', '"']).to_owned())
        }) else { continue };
        out.push((family, url));
    }
    out
}

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let root = dir.canonicalize()?;
    let Some(data) = find(names, "data").filter(|d| root.join(d).is_dir()) else {
        return Ok(None);
    };
    let data_names = listing(&root.join(data))?;
    if find(&data_names, "ENGINE.js").is_none() {
        return Ok(None);
    }
    let page = ["index.html", "GameOffline.html", "Game.html"].into_iter().find_map(|p| find(names, p).cloned());
    let Some(page) = page else { return Ok(None) };
    let checked = |relative: &str| -> Result<SourcePath> {
        let p = root.join(relative).canonicalize()?;
        ensure!(p.starts_with(&root), "Visual Novel Maker resource outside installation");
        Ok(p)
    };
    let read = |relative: &str, limit: u64| -> Result<String> {
        let mut b = Vec::new();
        SourceFile::open(checked(relative)?)?.take(limit).read_to_end(&mut b)?;
        Ok(String::from_utf8_lossy(&b).into_owned())
    };
    let mut size = None;
    if let Some(dev) = find(names, "development")
        && let Some(params) = listing(&root.join(dev))?.into_iter().find(|n| n.starts_with("$PARAMS"))
    {
        size = resolution(&read(&format!("{dev}/{params}"), 1 << 20)?);
    }
    if size.is_none()
        && let Some(scripts) = find(&data_names, "SCRIPTS.js")
    {
        size = resolution(&read(&format!("{data}/{scripts}"), 16 << 20)?);
    }
    let [width, height] = size.unwrap_or([1280, 720]);
    let mut project = project(name, [width, height], "vnm", json!({"page": page, "width": width, "height": height}));
    if let Some(res) = find(names, "resources") {
        let res_names = listing(&root.join(res))?;
        let mut fonts = serde_json::Map::new();
        // A path under resources/ with each component matched without case,
        // as the Windows/NW.js file system resolves it.
        let resolve = |url: &str| -> Result<Option<String>> {
            let mut rel = res.clone();
            for part in url.split('/').filter(|p| !p.is_empty() && *p != ".") {
                ensure!(part != "..", "Visual Novel Maker font outside resources");
                let dir = root.join(&rel);
                if !dir.is_dir() {
                    return Ok(None);
                }
                let Some(name) = find(&listing(&dir)?, part).cloned() else { return Ok(None) };
                rel = format!("{rel}/{name}");
            }
            Ok(Some(rel))
        };
        let is_font = |file: &str| file.rsplit_once('.').is_some_and(|(_, e)| FONT_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)));
        if let Some(css) = find(&res_names, "fonts.css") {
            for (family, url) in font_faces(&read(&format!("{res}/{css}"), 1 << 20)?) {
                if fonts.len() < 64 && is_font(&url) && let Some(rel) = resolve(&url)? {
                    checked(&rel)?;
                    fonts.insert(family, json!(rel));
                }
            }
        }
        if let Some(dir) = resolve("Graphics/Fonts")? {
            for f in listing(&root.join(&dir))? {
                if let Some((stem, _)) = f.rsplit_once('.').filter(|_| is_font(&f))
                    && fonts.len() < 64
                    && !fonts.contains_key(stem)
                {
                    let rel = format!("{dir}/{f}");
                    checked(&rel)?;
                    fonts.insert(stem.to_owned(), json!(rel));
                }
            }
        }
        if !fonts.is_empty() {
            project["fonts"] = json!(fonts);
        }
    }
    let mut scope = Sha256::new();
    scope.update(root.to_string().as_bytes());
    let scope = format!("{:x}", scope.finalize());
    project["clients"][0]["game"] = json!(format!("vnm-{}", &scope[..24]));
    Ok(Some(Plan { engine: "Visual Novel Maker", project, profiles: Default::default(), mounts: Vec::new(), evidence: Vec::new() }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolution_from_params_and_bundles() {
        let params = "Object.mixin(window.$PARAMS, {\n    \"resolution\": {\n        \"width\": 1280,\n        \"height\": 720\n    },";
        assert_eq!(resolution(params), Some([1280, 720]));
        assert_eq!(resolution("x={\"resolution\":{\"width\":960,\"height\":540}}"), Some([960, 540]));
        assert_eq!(resolution("no params"), None);
    }
    #[test]
    fn font_faces_from_resources_css() {
        let css = "@font-face { font-family: 'Rubik-Regular'; src: url('Graphics/Fonts/Rubik-Regular.woff'); }\n@font-face{font-family:\"Tallys\";src:url(Graphics/Fonts/Tallys.woff)}";
        assert_eq!(font_faces(css), vec![
            ("Rubik-Regular".to_owned(), "Graphics/Fonts/Rubik-Regular.woff".to_owned()),
            ("Tallys".to_owned(), "Graphics/Fonts/Tallys.woff".to_owned()),
        ]);
    }
}
