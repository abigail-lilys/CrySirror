// SPDX-License-Identifier: MPL-2.0
//! wamsoft/krkrlivliv 167b98e4: the TJS class `LivLivPlayer`
//! (LivLivPlayer.cpp, manual.tjs), the package reader (Package.cpp) and the
//! mesh sink (GpuSink.cpp). A character is `crysirror_puppet::livliv`; its
//! draw lists become `crysirror_image::mesh2d` batches painted in place at
//! their point of a `GLESAdaptor.capture`. Images are shared by clones;
//! pose, expression and visibility belong to each player.
use super::*;
use crysirror_image::mesh2d::{self, Batch, Item, Texture};
use crysirror_puppet::livliv::{
    Box4, Character, Image, ImagePtr, Vec2,
    mark::Mark,
    model::{Keyforms, ModelDef, limits, read_keyforms, read_model},
    params::{PARAM_INFOS, Params, TUNING_INFOS},
    puppet::{Blend, DrawList, Fit, LayerImages, Stencil, Touch},
    random_seed,
};
use std::sync::OnceLock;

/// What a package holds (`LivLivPackage`): read once, shared by clones.
pub(crate) struct Package {
    model: ModelDef,
    images: Vec<LayerImages>,
    keyforms: Option<Arc<Keyforms>>,
    /// The text mark's picture, its text height and the room around it.
    mark_text: Option<(ImagePtr, f64, f64)>,
    textures: OnceLock<Arc<Textures>>,
}
/// Uploaded pictures (`GpuTexture`): `slot[i]` indexes `list` for
/// `Puppet::textures()[i]`, `None` for an empty picture.
#[derive(Default)]
struct Textures {
    list: Vec<Texture>,
    slot: Vec<Option<usize>>,
}
impl Textures {
    fn of(images: &[ImagePtr]) -> anyhow::Result<Self> {
        let mut t = Self::default();
        for im in images {
            if im.w <= 0 || im.h <= 0 {
                t.slot.push(None);
                continue;
            }
            // Drawn shrunk most of the time, so mipmapped; alpha is
            // premultiplied before the upload so the edges do not bleed.
            let mut px = im.rgba.to_vec();
            for p in px.chunks_exact_mut(4) {
                let a = u32::from(p[3]);
                for c in &mut p[..3] {
                    let v = u32::from(*c) * a + 128;
                    *c = ((v + (v >> 8)) >> 8) as u8;
                }
            }
            let (w, h) = (im.w as u32, im.h as u32);
            let mut tex = Texture::new(w, h, mesh2d::TEXTURE_MIPMAPS)?;
            tex.update(0, 0, w, h, &px, w as usize * 4, mesh2d::PIXEL_RGBA)?;
            t.slot.push(Some(t.list.len()));
            t.list.push(tex);
        }
        Ok(t)
    }
}

pub(crate) struct LivLiv {
    pack: Arc<Package>,
    ch: Character,
    mark: Mark,
    mark_textures: Option<Arc<Textures>>,
}
impl LivLiv {
    fn start(pack: Arc<Package>) -> anyhow::Result<Self> {
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed).wrapping_add(1);
        let seed = random_seed().wrapping_add(0x9e37_79b9u32.wrapping_mul(n));
        let mut ch = Character::new(seed);
        ch.load(pack.model.clone(), &pack.images, pack.keyforms.clone())?;
        let mut mark = Mark::default();
        if pack.model.watermark == "livliv" {
            mark.set_logo(pack.model.watermark_center);
        } else if let Some((img, size, pad)) = &pack.mark_text {
            mark.set_text(img.clone(), *size, *pad);
        }
        ch.update(0.);
        Ok(Self { pack, ch, mark, mark_textures: None })
    }
    /// `prepare`: the pictures as mesh textures.
    fn prepare(&mut self) -> Result<Arc<Textures>> {
        let t = match self.pack.textures.get() {
            Some(t) => t.clone(),
            None => {
                let t = Arc::new(Textures::of(self.ch.puppet.textures()).map_err(|_| err("LivLivPlayer: a texture cannot be created"))?);
                self.pack.textures.get_or_init(|| t).clone()
            }
        };
        if self.mark_textures.is_none() && self.mark.active() {
            self.mark_textures = Some(Arc::new(Textures::of(self.mark.textures()).map_err(|_| err("LivLivPlayer: a texture cannot be created"))?));
        }
        Ok(t)
    }
}

/// `GpuSink::draw`: a draw list as a mesh batch through the matrix `m`.
fn batch(list: &DrawList, textures: &Textures, m: &[f64; 6]) -> Option<Batch> {
    let mut items = Vec::with_capacity(list.items.len());
    for d in &list.items {
        if d.stencil == Stencil::Write && d.index_count == 0 {
            items.push(Item { kind: mesh2d::ITEM_CLEAR_STENCIL, ..Item::default() });
            continue;
        }
        let Some(&Some(t)) = usize::try_from(d.texture).ok().and_then(|i| textures.slot.get(i)) else { continue };
        if d.index_count == 0 {
            continue;
        }
        let mut it = Item { texture: Some(t), stencil_ref: d.stencil_ref, first_index: d.first_index, index_count: d.index_count, ..Item::default() };
        match d.stencil {
            // One threshold per draw, so each item's cut shifts its alpha.
            Stencil::Write => {
                it.stencil = mesh2d::STENCIL_WRITE;
                it.flags = mesh2d::FLAG_ALPHA_MULADD;
                it.alpha_add = 0.5 - d.cut;
            }
            Stencil::Test => it.stencil = mesh2d::STENCIL_TEST,
            Stencil::None => {}
        }
        match d.blend {
            Blend::Normal => it.blend = mesh2d::BLEND_PREMULTIPLIED,
            Blend::Add => it.blend = mesh2d::BLEND_ADD,
            Blend::Multiply => {
                it.blend = mesh2d::BLEND_MULTIPLY;
                it.filter = mesh2d::FILTER_BLEND;
                it.post = mesh2d::POST_MUL_ALPHA;
                it.filter_color = [1. - d.absorb[0], 1. - d.absorb[1], 1. - d.absorb[2], 1.];
            }
        }
        items.push(it);
    }
    if items.is_empty() {
        return None;
    }
    let s = list.s;
    let k = [m[0] * s, m[1] * s, m[2] * s, m[3] * s, m[0] * list.tx + m[2] * list.ty + m[4], m[1] * list.tx + m[3] * list.ty + m[5]];
    Some(Batch {
        matrix: k.map(|v| v as f32),
        opacity: 1.,
        mask_threshold: 0.5,
        positions: list.positions.chunks_exact(2).map(|p| [p[0], p[1]]).collect(),
        tex_coords: list.tex_coords.chunks_exact(2).map(|p| [p[0], p[1]]).collect(),
        colors: list.colors.iter().map(|c| c.to_le_bytes()).collect(),
        indices: list.indices.clone(),
        items,
    })
}

// ---------------------------------------------------------------- package
const IMAGE_BYTES: usize = 512 << 20;

fn decode(bytes: &[u8], name: &str) -> anyhow::Result<ImagePtr> {
    let im = crysirror_image::decode_standard(bytes).with_context(|| format!("{name} is not a WebP or PNG picture"))?;
    let max = limits::TEXTURE as u32;
    ensure!(im.width > 0 && im.height > 0 && im.width <= max && im.height <= max, "{name} is too large a picture");
    Ok(Arc::new(Image { w: im.width as i32, h: im.height as i32, rgba: Arc::new(im.rgba) }))
}

/// `LoadLivLivPackage`: a `.livliv` (ZIP, rooted at its shallowest
/// `model.json`) or a folder's `model.json`.
fn read_package(files: &mut Files, json: &[u8], lang: &str) -> anyhow::Result<(ModelDef, Vec<LayerImages>, Option<Arc<Keyforms>>)> {
    let mut model = read_model(json, lang)?;
    // Read in order, decode in parallel; a picture named twice is decoded once.
    let mut names: Vec<String> = Vec::new();
    let mut raw: Vec<Vec<u8>> = Vec::new();
    let mut index = BTreeMap::new();
    let mut total = 0usize;
    for l in &model.layers {
        for f in std::iter::once(&l.texture).chain(&l.frames).chain([&l.mask, &l.talk, &l.brow_tex]) {
            if !f.is_empty() && !index.contains_key(f) {
                index.insert(f.clone(), names.len());
                let b = files.read(f).with_context(|| format!("cannot read {f}"))?;
                total += b.len();
                ensure!(total <= IMAGE_BYTES, "its pictures are too large");
                names.push(f.clone());
                raw.push(b);
            }
        }
    }
    let threads = std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 8).min(names.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut images: Vec<Option<anyhow::Result<ImagePtr>>> = (0..names.len()).map(|_| None).collect();
    let slots: Vec<std::sync::Mutex<&mut Option<anyhow::Result<ImagePtr>>>> = images.iter_mut().map(std::sync::Mutex::new).collect();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= names.len() {
                        break;
                    }
                    let r = decode(&raw[i], &names[i]);
                    **slots[i].lock().unwrap() = Some(r);
                }
            });
        }
    });
    drop(slots);
    let images = images.into_iter().map(|r| r.expect("every picture decoded")).collect::<anyhow::Result<Vec<_>>>()?;
    let image = |f: &String| if f.is_empty() { None } else { Some(images[index[f]].clone()) };
    let layers = model
        .layers
        .iter()
        .map(|l| LayerImages { main: image(&l.texture), frames: l.frames.iter().map(image).collect(), mask: image(&l.mask), talk: image(&l.talk), brow: image(&l.brow_tex) })
        .collect();
    let mut keyforms = None;
    if !model.keyforms.is_empty() {
        let name = model.keyforms.clone();
        match files.read(&name) {
            Ok(k) if k.len() <= limits::KEYFORMS => match read_keyforms(&k) {
                Some(k) => keyforms = Some(k),
                None => model.warnings.push("keyforms are not used: they cannot be read".into()),
            },
            Ok(_) => model.warnings.push("keyforms are not used: they are too large".into()),
            Err(e) => model.warnings.push(format!("keyforms are not used: {e}")),
        }
    }
    Ok((model, layers, keyforms))
}

/// The text mark (`paintMarkText`): white bold 48-pixel text with a soft
/// shadow, drawn by the engine's own font.
fn paint_mark_text(rt: &mut Rt, text: &str) -> Result<ImagePtr> {
    const SRC: &str = "function(text) { var w = Window.mainWindow; if (w === void) throw new Exception('no window');
        var l = new Layer(w, w.primaryLayer), f = l.font; f.height = 48; f.bold = true;
        var p = 24, tw = Math.min(4096, f.getTextWidth(text) + p * 2), th = f.getTextHeight(text) + p * 2;
        l.setImageSize(tw, th); l.setSizeToImageSize(); l.fillRect(0, 0, tw, th, 0);
        l.drawText(p, p, text, 0xffffff, 217, true, 1024, 0, 12, 0, 0); return l; }";
    let f = rt.execute_anonymous_expression("LivLivPlayer.mark", SRC, None)?;
    let layer = rt.call_function(f, vec![V::String(text.into())])?;
    let h = layer.object_handle().ok_or_else(|| err("the text mark cannot be drawn"))?;
    let (size, rgba) = crate::province_ex::pixels(rt, h, "LivLivPlayer.mark")?;
    rt.execute_anonymous_expression("LivLivPlayer.mark", "invalidate this", Some(h)).ok();
    Ok(Arc::new(Image { w: size[0] as i32, h: size[1] as i32, rgba: Arc::new(rgba.to_vec()) }))
}

// ---------------------------------------------------------------- TJS
fn no_model() -> TjsError {
    err("LivLivPlayer: no model is loaded")
}
fn param(name: &str) -> Result<&'static crysirror_puppet::livliv::params::ParamInfo> {
    PARAM_INFOS.iter().find(|i| i.name == name).ok_or_else(|| err(format!("LivLivPlayer: no such parameter: {name}")))
}
fn fit_of(a: &[V], i: usize) -> Result<Fit> {
    Ok(match a.get(i) {
        None | Some(V::Void) => Fit::Frame,
        Some(v) => match v.to_tjs_string()?.as_str() {
            "whole" => Fit::Whole,
            "knee" => Fit::Knee,
            _ => Fit::Frame,
        },
    })
}
fn real_or(a: &[V], i: usize, d: f64) -> Result<f64> {
    match a.get(i) {
        None | Some(V::Void) => Ok(d),
        Some(v) => v.to_real(),
    }
}
fn bool_or(a: &[V], i: usize, d: bool) -> bool {
    match a.get(i) {
        None | Some(V::Void) => d,
        Some(v) => v.is_truthy(),
    }
}
fn matrix(rt: &Rt, h: H) -> [f64; 6] {
    let m = rt.object_member(h, "__matrix");
    let Some(o) = m.object_handle() else { return [1., 0., 0., 1., 0., 0.] };
    std::array::from_fn(|i| rt.object_member(o, &i.to_string()).to_real().unwrap_or(0.))
}
fn set_matrix(rt: &mut Rt, h: H, m: [f64; 6]) {
    let o = match rt.object_member(h, "__matrix").object_handle() {
        Some(o) => o,
        None => {
            let o = rt.alloc_ordinary_object();
            rt.set_object_member(h, "__matrix", V::Object(o));
            o
        }
    };
    for (i, v) in m.into_iter().enumerate() {
        rt.set_object_member(o, &i.to_string(), V::Real(v));
    }
}
/// Screen → model coordinates (a point on the shape last drawn).
fn to_model(m: &[f64; 6], c: &Character, x: f64, y: f64) -> Option<Vec2> {
    let det = m[0] * m[3] - m[1] * m[2];
    if !(det.abs() > 1e-12) {
        return None;
    }
    let (x, y) = (x - m[4], y - m[5]);
    let p = c.puppet.from_view([(m[3] * x - m[2] * y) / det, (m[0] * y - m[1] * x) / det]);
    p[0].is_finite().then_some(p)
}
fn to_screen(m: &[f64; 6], c: &Character, p: Vec2) -> Vec2 {
    let v = c.puppet.to_view(p);
    [m[0] * v[0] + m[2] * v[1] + m[4], m[1] * v[0] + m[3] * v[1] + m[5]]
}
fn box_dict(rt: &mut Rt, b: Box4) -> V {
    dict(rt, &[("left", V::Real(b[0])), ("top", V::Real(b[1])), ("width", V::Real(b[2] - b[0])), ("height", V::Real(b[3] - b[1]))])
}
fn strings(rt: &mut Rt, v: impl IntoIterator<Item = String>) -> V {
    array(rt, v.into_iter().map(V::String))
}

fn properties(rt: &mut Rt, h: H, k: &str) -> Result<V> {
    if k == "parameters" {
        let rows: Vec<_> = PARAM_INFOS
            .iter()
            .map(|i| vec![("name", V::String(i.name.into())), ("min", V::Real(i.lo)), ("max", V::Real(i.hi)), ("value", V::Real((i.get)(&Params::default())))])
            .collect();
        let rows: Vec<_> = rows.iter().map(|r| dict(rt, r)).collect();
        return Ok(array(rt, rows));
    }
    if k == "actions" {
        return Ok(strings(rt, Character::action_names().into_iter().map(String::from)));
    }
    let Some(p) = rt.host().visuals.livliv.get(&h.0) else {
        return Ok(match k {
            "name" | "author" | "license" | "licenseText" | "expression" => V::String(String::new()),
            "warnings" | "layers" | "toggles" | "expressions" => array(rt, []),
            "physicsScale" | "bodyMotion" | "talkMotion" => V::Real(0.),
            _ => V::Integer(0),
        });
    };
    let (c, m) = (&p.ch, &p.pack.model);
    let b = |v: bool| V::Integer(v.into());
    let rows: Vec<Vec<(&str, V)>> = match k {
        "expressions" => m.expressions.iter().map(|e| vec![("id", V::String(e.id.clone())), ("label", V::String(e.label.clone()))]).collect(),
        "toggles" => c
            .puppet
            .toggles
            .list()
            .into_iter()
            .map(|t| vec![("id", V::String(t.id)), ("group", V::String(t.group)), ("label", V::String(t.label)), ("on", b(t.on)), ("initial", b(t.def))])
            .collect(),
        "layers" => m
            .layers
            .iter()
            .map(|l| vec![("id", V::String(l.id.clone())), ("name", V::String(l.name.clone())), ("visible", b(!c.puppet.hidden.contains(&l.id)))])
            .collect(),
        "warnings" => return Ok(strings(rt, m.warnings.clone())),
        _ => {
            return Ok(match k {
                "loaded" => V::Integer(1),
                "name" => V::String(m.name.clone()),
                "author" => V::String(m.author.clone()),
                "license" => V::String(m.license.clone()),
                "licenseText" => V::String(m.license_text.clone()),
                "width" => V::Integer(m.canvas_w as i64),
                "height" => V::Integer(m.canvas_h as i64),
                "fullBody" => b(c.puppet.grounded()),
                "expression" => V::String(c.expression().into()),
                "acting" => b(c.acting()),
                "idle" => b(c.idle),
                "away" => b(c.away()),
                "attend" => b(c.attend()),
                "talkBounce" => b(c.talk_bounce),
                "bodyMotion" => V::Real(c.body_motion),
                "talkMotion" => V::Real(c.talk_motion),
                "physicsScale" => V::Real(c.puppet.physics_scale),
                _ => return Err(err("unknown LivLiv property")),
            });
        }
    };
    let rows: Vec<_> = rows.iter().map(|r| dict(rt, r)).collect();
    Ok(array(rt, rows))
}
fn set_property(rt: &mut Rt, h: H, k: &str, v: &V) -> Result<()> {
    let c = &mut rt.host_mut().visuals.livliv.get_mut(&h.0).ok_or_else(no_model)?.ch;
    match k {
        "idle" => c.idle = v.is_truthy(),
        "away" => c.set_away(v.is_truthy()),
        "attend" => c.set_attend(v.is_truthy()),
        "talkBounce" => c.talk_bounce = v.is_truthy(),
        "bodyMotion" => c.body_motion = v.to_real()?,
        "talkMotion" => c.talk_motion = v.to_real()?,
        "physicsScale" => c.puppet.physics_scale = v.to_real()?,
        _ => return Err(err("read-only LivLiv property")),
    }
    Ok(())
}

fn call(rt: &mut Rt, h: H, a: &[V], op: &str) -> Result<V> {
    match op {
        "available" => return Ok(V::Integer(rt.host().loaded_plugins.contains("krkrgles.dll").into())),
        "load" => {
            let path = text(a, 0)?;
            let source = rt.host().storage()?.model_source(&path).map_err(err)?;
            let lang = rt.object_member(h, "language").to_tjs_string()?;
            let shown = path.clone();
            return submit(rt, h, move |cancel| {
                let read = || -> anyhow::Result<_> {
                    let (mut files, json) = Files::open_root(source, "model.json", cancel)?;
                    ensure!(json.len() <= limits::MODEL_JSON, "its model.json is too large");
                    read_package(&mut files, &json, &lang)
                };
                let loaded = read().map_err(|e| format!("LivLivPlayer: cannot load {shown}: {e:#}"));
                Ok(Box::new(move |rt: &mut Rt, h: H| {
                    let (model, images, keyforms) = loaded.map_err(err)?;
                    let mark_text = if model.watermark == "text" && !model.watermark_text.is_empty() {
                        let img = paint_mark_text(rt, &model.watermark_text).map_err(|e| err(format!("LivLivPlayer: cannot load {path}: the text mark cannot be drawn: {e}")))?;
                        Some((img, 48., 24.))
                    } else {
                        None
                    };
                    let pack = Arc::new(Package { model, images, keyforms, mark_text, textures: OnceLock::new() });
                    let players = &rt.host().visuals.livliv;
                    if players.len() >= 32 && !players.contains_key(&h.0) {
                        return Err(err("LivLiv player limit"));
                    }
                    let p = LivLiv::start(pack).map_err(|e| err(format!("LivLivPlayer: cannot load {path}: {e:#}")))?;
                    for w in &p.pack.model.warnings {
                        rt.host_mut().push_log(format!("LivLivPlayer: {path}: {w}"));
                    }
                    rt.host_mut().visuals.livliv.insert(h.0, p);
                    rt.set_object_member(h, "storage", V::String(path));
                    Ok(())
                }))
            });
        }
        "clear" => {
            rt.host_mut().visuals.livliv.remove(&h.0);
            rt.set_object_member(h, "storage", V::String(String::new()));
            return Ok(V::Void);
        }
        // Another of the same model: pictures shared, pose and face from the start.
        "clone" => {
            let src = rt.host().visuals.livliv.get(&h.0).map(|p| {
                let mut t = p.ch.puppet.tuning;
                (p.pack.clone(), TUNING_INFOS.iter().map(|i| (i.name, *(i.field)(&mut t))).collect::<Vec<_>>())
            });
            if src.is_some() && rt.host().visuals.livliv.len() >= 32 {
                return Err(err("LivLiv player limit"));
            }
            let result = rt.construct(rt.global_member("LivLivPlayer"), vec![])?;
            let dest = result.object_handle().ok_or_else(|| err("LivLiv clone failed"))?;
            for k in ["storage", "language"] {
                rt.set_object_member(dest, k, rt.object_member(h, k));
            }
            set_matrix(rt, dest, matrix(rt, h));
            if let Some((pack, tuning)) = src {
                let mut p = LivLiv::start(pack).map_err(err)?;
                for (name, v) in tuning {
                    p.ch.set_tuning(name, v);
                }
                rt.host_mut().visuals.livliv.insert(dest.0, p);
            }
            return Ok(result);
        }
        "setMatrix" => {
            let n = |i| num(a, i);
            set_matrix(rt, h, [n(0)?, n(3)?, n(1)?, n(4)?, n(2)?, n(5)?]);
            return Ok(V::Void);
        }
        "fit" => {
            if a.len() < 4 {
                return Err(TjsError::bad_param_count());
            }
            let f = rt.host().visuals.livliv.get(&h.0).ok_or_else(no_model)?.ch.puppet.fit_box(fit_of(a, 4)?);
            let [x, y, w, hh] = [num(a, 0)?, num(a, 1)?, num(a, 2)?, num(a, 3)?];
            let s = (w / (f[2] - f[0])).min(hh / (f[3] - f[1]));
            set_matrix(rt, h, [s, 0., 0., s, x + w / 2. - s * (f[0] + f[2]) / 2., y + hh - s * f[3]]);
            return Ok(V::Void);
        }
        "render" => {
            if !rt.host().visuals.livliv.contains_key(&h.0) {
                return Ok(V::Integer(0));
            }
            // TVPGpuDrawMesh2D draws into the innermost drawing Canvas
            // (GPU mode) or the GLES capture.
            let canvas = crate::gpu_canvas::drawing(rt);
            if !canvas && crate::gles::active(rt).is_none() {
                return Ok(V::Integer(0));
            }
            let m = matrix(rt, h);
            let p = rt.host_mut().visuals.livliv.get_mut(&h.0).unwrap();
            let tex = p.prepare()?;
            let mut list = DrawList::default();
            p.ch.puppet.draw(&mut list);
            let mut batches = Vec::new();
            batches.extend(batch(&list, &tex, &m).map(|b| (b, tex.clone())));
            if let (true, Some(mt)) = (p.mark.active(), p.mark_textures.clone()) {
                let unit = 1. / (m[0] * m[3] - m[1] * m[2]).abs().sqrt().max(1e-6);
                p.mark.draw(&mut list, &p.ch.puppet.fit_box(Fit::Frame), unit, p.ch.time() * 1000.);
                batches.extend(batch(&list, &mt, &m).map(|b| (b, mt)));
            }
            if !batches.is_empty() {
                let draw = move |target: &mut mesh2d::Target, check: &dyn Fn() -> anyhow::Result<()>| {
                    for (b, tex) in &batches {
                        let refs: Vec<&Texture> = tex.list.iter().collect();
                        mesh2d::draw(target, b, &refs, check)?;
                    }
                    Ok(())
                };
                if canvas {
                    crate::gpu_canvas::paint_mesh(rt, Box::new(draw))?;
                } else {
                    crate::gles::paint(
                        rt,
                        Box::new(move |t, clip| {
                            let mut target = mesh2d::Target {
                                width: t.size[0],
                                height: t.size[1],
                                rgba: &mut *t.rgba,
                                stencil: Some(&mut *t.stencil),
                                matrix: [1., 0., 0., 1., 0., 0.],
                                clip,
                                stencil_clip: t.test.map(|s| (s, 1)),
                            };
                            draw(&mut target, t.check)
                        }),
                    )?;
                }
            }
            return Ok(V::Integer(1));
        }
        _ => (),
    }
    let m = matrix(rt, h);
    let Some(p) = rt.host_mut().visuals.livliv.get_mut(&h.0) else {
        return if matches!(op, "progress" | "resetPhysics" | "prepare" | "restoreTextures") { Ok(V::Void) } else { Err(no_model()) };
    };
    let c = &mut p.ch;
    let need = |n: usize| if a.len() < n { Err(TjsError::bad_param_count()) } else { Ok(()) };
    match op {
        "getFrame" => {
            let b = c.puppet.fit_box(fit_of(a, 0)?);
            return Ok(box_dict(rt, b));
        }
        "setMove" => {
            need(2)?;
            c.move_xy = [arg(a, 0)?.to_real()?, arg(a, 1)?.to_real()?];
            c.move_scale = real_or(a, 2, 1.)?;
        }
        "progress" => {
            let mut t = (arg(a, 0)?.to_real()? / 1000.).clamp(0., 1.);
            while t > 0. {
                c.update(t.min(1. / 30.));
                t -= 1. / 30.;
            }
        }
        "prepare" => {
            p.prepare()?;
        }
        // The textures live in host memory, so nothing is lost with a device.
        "restoreTextures" => {}
        "resetPhysics" => c.puppet.reset_physics(),
        "setParameter" => *(param(&text(a, 0)?)?.field)(&mut c.params) = arg(a, 1)?.to_real()?,
        "getParameter" => return Ok(V::Real((param(&text(a, 0)?)?.get)(&c.params))),
        "getShownParameter" => return Ok(V::Real((param(&text(a, 0)?)?.get)(c.shown()))),
        "setTuning" => {
            need(1)?;
            return Ok(V::Integer(c.set_tuning(&text(a, 0)?, real_or(a, 1, f64::NAN)?).into()));
        }
        "getTuning" => {
            return Ok(match c.tuning(&text(a, 0)?) {
                Some(v) if v >= 0. => V::Real(v),
                _ => V::Void,
            });
        }
        "setExpression" => {
            let id = match a.first() {
                None | Some(V::Void) => String::new(),
                Some(v) => v.to_tjs_string()?,
            };
            return Ok(V::Integer(c.set_expression(&id, real_or(a, 1, 1.)?, real_or(a, 2, 1.)?, bool_or(a, 3, false)).into()));
        }
        "act" => {
            need(1)?;
            return Ok(V::Integer(c.act(&text(a, 0)?, real_or(a, 1, 1.)?).into()));
        }
        "blink" => c.blink(),
        "setToggle" => {
            need(2)?;
            return Ok(V::Integer(c.puppet.toggles.set(&text(a, 0)?, bool_or(a, 1, true), bool_or(a, 2, false)).into()));
        }
        "setLayerVisible" => {
            let id = text(a, 0)?;
            if arg(a, 1)?.is_truthy() {
                c.puppet.hidden.remove(&id);
            } else {
                c.puppet.hidden.insert(id);
            }
        }
        "setMouth" => {
            need(1)?;
            c.set_mouth(arg(a, 0)?.to_real()?, real_or(a, 1, 0.)?);
        }
        "lookAt" => c.look_at(arg(a, 0)?.to_real()?, arg(a, 1)?.to_real()?),
        "lookAway" => c.look_away(),
        "pointer" => {
            need(2)?;
            if let Some(q) = to_model(&m, c, arg(a, 0)?.to_real()?, arg(a, 1)?.to_real()?) {
                c.pointer(q[0], q[1], bool_or(a, 2, true));
            }
        }
        "poke" => {
            need(2)?;
            let k = match to_model(&m, c, arg(a, 0)?.to_real()?, arg(a, 1)?.to_real()?) {
                Some(q) => c.puppet.poke(q[0], q[1], real_or(a, 2, 1.)?),
                None => 0,
            };
            return Ok(V::Integer(k.into()));
        }
        "touch" => {
            let phase = match text(a, 0)?.as_str() {
                "down" => Touch::Down,
                "move" => Touch::Move,
                "up" => Touch::Up,
                _ => Touch::Cancel,
            };
            let ok = to_model(&m, c, arg(a, 1)?.to_real()?, arg(a, 2)?.to_real()?).is_some_and(|q| c.puppet.touch(phase, q[0], q[1]));
            return Ok(V::Integer(ok.into()));
        }
        "hitTest" => {
            let ids = to_model(&m, c, arg(a, 0)?.to_real()?, arg(a, 1)?.to_real()?).map_or_else(Vec::new, |q| c.puppet.layers_at(q[0], q[1]));
            return Ok(strings(rt, ids));
        }
        "getAnchor" => {
            let Some((at, s)) = c.puppet.anchor(&text(a, 0)?) else { return Ok(V::Void) };
            let (pa, pb) = (to_screen(&m, c, at), to_screen(&m, c, [at[0] + s[0], at[1] + s[1]]));
            let fields = [
                ("x", V::Real(pa[0])),
                ("y", V::Real(pa[1])),
                ("angle", V::Real((pb[1] - pa[1]).atan2(pb[0] - pa[0]).to_degrees())),
                ("scale", V::Real((pb[0] - pa[0]).hypot(pb[1] - pa[1]))),
            ];
            return Ok(dict(rt, &fields));
        }
        _ => return Err(err("unknown LivLiv operation")),
    }
    Ok(V::Void)
}

const READ_ONLY: [&str; 17] = [
    "loaded",
    "name",
    "author",
    "license",
    "licenseText",
    "width",
    "height",
    "fullBody",
    "warnings",
    "parameters",
    "expression",
    "expressions",
    "actions",
    "acting",
    "toggles",
    "layers",
    "storage",
];
const READ_WRITE: [&str; 7] = ["idle", "away", "attend", "bodyMotion", "talkMotion", "talkBounce", "physicsScale"];
const METHODS: [&str; 31] = [
    "available",
    "load",
    "clear",
    "clone",
    "getFrame",
    "setMatrix",
    "fit",
    "setMove",
    "progress",
    "prepare",
    "restoreTextures",
    "render",
    "resetPhysics",
    "setParameter",
    "getParameter",
    "getShownParameter",
    "setTuning",
    "getTuning",
    "setExpression",
    "act",
    "blink",
    "setToggle",
    "setLayerVisible",
    "setMouth",
    "lookAt",
    "lookAway",
    "pointer",
    "poke",
    "touch",
    "hitTest",
    "getAnchor",
];

pub(crate) fn install(rt: &mut Rt) {
    let class = rt.alloc_native_constructor(|rt: &mut Rt, t: Option<H>, _| {
        let h = instance(rt, t, "LivLivPlayer");
        rt.set_object_member(h, "language", V::String("ja".into()));
        rt.set_object_member(h, "storage", V::String(String::new()));
        for k in READ_ONLY.into_iter().filter(|k| *k != "storage") {
            rt.register_object_native_property(
                h,
                k,
                move |rt, t| {
                    let h = this_of(rt, t, k)?;
                    properties(rt, h, k)
                },
                |_, _, _| Err(err("read-only LivLiv property")),
            );
        }
        for k in READ_WRITE {
            rt.register_object_native_property(
                h,
                k,
                move |rt, t| {
                    let h = this_of(rt, t, k)?;
                    properties(rt, h, k)
                },
                move |rt, t, v| {
                    let h = this_of(rt, t, k)?;
                    set_property(rt, h, k, &v)
                },
            );
        }
        for op in METHODS {
            rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
                let h = this_of(rt, t, op)?;
                call(rt, h, &a, op)
            });
        }
        Ok(V::Object(h))
    });
    rt.add_object_class_info(class, "LivLivPlayer");
    rt.set_global_member("LivLivPlayer", V::Object(class));
}
