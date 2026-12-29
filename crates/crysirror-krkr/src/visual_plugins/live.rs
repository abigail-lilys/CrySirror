// SPDX-License-Identifier: MPL-2.0
//! wamsoft/krkrlive2d 4cd50a5fa45eb08b77094428c271a54eb90e19e3.
//! Motion groups follow wtnbgo/live2d 195392657cef7c8a89c42cfc2c0bae2eb976697e
//! src/LAppModel.cpp.
use super::*;
use crysirror_puppet_live2d::{
    effects::EyeBlink,
    frame,
    motion::{Kind, Motion, MotionManager},
    user_model::UserModel,
};

// MyCubismModel::LoadUserData reserves the exact value "mosaic" on
// ArtMesh entries. Other tags are authored metadata, not geometry.
fn mosaic_targets(bytes: &[u8]) -> anyhow::Result<std::collections::BTreeSet<String>> {
    ensure!(bytes.len() <= 8 << 20, "Live2D user data limit");
    let doc: serde_json::Value =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))?;
    let entries = doc["UserData"]
        .as_array()
        .context("missing Live2D UserData")?;
    ensure!(entries.len() <= 65536, "Live2D user data entry limit");
    let mut ids = std::collections::BTreeSet::new();
    for entry in entries {
        if entry["Target"] == "ArtMesh" && entry["Value"] == "mosaic" {
            let id = entry["Id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("missing Live2D mosaic mesh id")?;
            ids.insert(id.to_owned());
        }
    }
    Ok(ids)
}
struct Data {
    mosaic_ids: Arc<std::collections::BTreeSet<String>>,
    source: (Arc<dyn ClientStorage>, String),
    settings: Vec<u8>,
    deps: BTreeMap<String, Vec<u8>>,
    textures: Vec<SnapshotTexture>,
    groups: Vec<String>,
    names: BTreeMap<String, String>,
    expressions: Vec<String>,
}
#[derive(Clone, Default)]
struct Track {
    manager: MotionManager,
    name: String,
    loop_flag: i64,
}
fn motion_basename(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .split('.')
        .next()
        .unwrap_or_default()
}
pub(super) struct Player {
    data: Arc<Data>,
    user: UserModel,
    mosaic_cell: [f32; 2],
    matrix: [f32; 6],
    scale: f32,
    voice: f64,
    weight: f64,
    expression: String,
    expression_names: Vec<String>,
    tracks: BTreeMap<String, Track>,
    names: BTreeMap<String, String>,
    types: BTreeMap<String, i64>,
    extra_bytes: usize,
    diff: BTreeMap<usize, f64>,
    multiply: std::collections::BTreeSet<usize>,
    events: Vec<String>,
    params: BTreeMap<usize, f64>,
    parts: BTreeMap<usize, f64>,
}
impl Player {
    fn new(data: Arc<Data>, mut user: UserModel) -> Self {
        user.model.update();
        Self {
            expression_names: data.expressions.clone(),
            names: data.names.clone(),
            types: BTreeMap::from([("diff".into(), 1), ("Idle".into(), 1)]),
            extra_bytes: 0,
            diff: BTreeMap::new(),
            multiply: Default::default(),
            data,
            user,
            mosaic_cell: [16.; 2],
            matrix: [1., 0., 0., 1., 0., 0.],
            scale: 1.,
            voice: 0.,
            weight: 1.,
            expression: String::new(),
            tracks: BTreeMap::new(),
            events: vec![],
            params: BTreeMap::new(),
            parts: BTreeMap::new(),
        }
    }
    fn load(
        mut files: Files,
        settings: Vec<u8>,
        source: (Arc<dyn ClientStorage>, String),
    ) -> anyhow::Result<Self> {
        let mut deps = BTreeMap::new();
        let user = UserModel::load(&settings, &mut |name| {
            let bytes = files.read(name)?;
            deps.insert(name.to_string(), bytes.clone());
            Ok(bytes)
        })?;
        let textures = user
            .textures
            .iter()
            .map(|n| files.texture(n))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut groups = vec!["main".to_owned(), "diff".to_owned(), "Idle".to_owned()];
        let mut names = BTreeMap::new();
        let root: serde_json::Value =
            serde_json::from_slice(settings.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&settings))?;
        if let Some(defs) = root["FileReferences"]["Motions"].as_object() {
            for (group, items) in defs {
                for (i, m) in items.as_array().into_iter().flatten().enumerate() {
                    if let Some(path) = m["File"].as_str() {
                        names.insert(format!("{group}_{i}"), motion_basename(path).to_owned());
                    }
                }
            }
        }
        for name in &user.motion_order {
            if let Some((g, _)) = name.rsplit_once('_')
                && !groups.iter().any(|s| s == g)
            {
                groups.push(g.to_string());
            }
        }
        let mosaic_ids = match root["FileReferences"]["UserData"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            Some(file) => mosaic_targets(&files.read(file)?)?,
            None => Default::default(),
        };
        let expressions = user.expressions.keys().cloned().collect();
        Ok(Self::new(
            Arc::new(Data {
                mosaic_ids: Arc::new(mosaic_ids),
                source,
                settings,
                deps,
                textures,
                groups,
                names,
                expressions,
            }),
            user,
        ))
    }
    fn expression(&mut self, key: String, fix: bool) -> Result<()> {
        if key.is_empty() {
            if !fix {
                self.user.expression_manager.stop_all();
                self.expression.clear();
            }
            return Ok(());
        }
        let motion = self
            .user
            .expressions
            .get(&key)
            .cloned()
            .ok_or_else(|| err("missing expression"))?;
        if fix {
            let Kind::Expression(e) = &motion.kind else {
                return Err(err("invalid expression"));
            };
            self.user.model.load_parameters();
            for (&i, &v) in &self.params {
                self.user.model.set(i, v, 1.);
            }
            e.apply(&mut self.user.model, 1.);
            for (name, _, _) in &e.parameters {
                if let Some(i) = self.user.model.parameter_index(name) {
                    self.params.insert(i, self.user.model.get(i));
                }
            }
            self.user.model.save_parameters();
            self.user.model.update();
        } else {
            if self.user.expression_manager.entries.len() >= 256 {
                return Err(err("expression crossfade limit"));
            }
            self.user.expression_manager.start(motion);
            self.expression = key;
        }
        Ok(())
    }
    fn start(&mut self, group: String, key: &str, options: Options) -> Result<()> {
        let mut m = self
            .user
            .motions
            .get(key)
            .cloned()
            .ok_or_else(|| err("missing motion"))?;
        let name = self
            .names
            .get(key)
            .ok_or_else(|| err("missing motion file name"))?;
        if options.loop_flag >= 0 || options.fade_in.is_some() || options.fade_out.is_some() {
            let motion = Arc::make_mut(&mut m);
            if options.loop_flag >= 0
                && let Kind::Curves(c) = &mut motion.kind
            {
                c.is_loop = options.loop_flag != 0;
                c.is_loop_fade_in = false;
            }
            if let Some(f) = options.fade_in {
                motion.fade_in = f;
            }
            if let Some(f) = options.fade_out {
                motion.fade_out = f;
            }
        }
        let track = self.tracks.entry(group.clone()).or_default();
        if track.manager.entries.len() >= 256 {
            return Err(err("motion crossfade limit"));
        }
        track.name = format!("{group}.{name}");
        track.loop_flag = options.loop_flag;
        track.manager.start(m);
        if self.types.get(&group).copied().unwrap_or(0) == 0 {
            self.diff.clear();
        }
        Ok(())
    }
    fn step(&mut self, dt: f64) {
        let ids = self.user.lip_sync_ids.clone();
        let (main, diff): (Vec<_>, Vec<_>) = self
            .tracks
            .iter_mut()
            .partition(|(g, _)| self.types.get(g.as_str()).copied().unwrap_or(0) == 0);
        self.user.update_tracks(
            dt,
            main.into_iter().map(|(_, t)| &mut t.manager),
            diff.into_iter().map(|(_, t)| &mut t.manager),
            |m| {
                for (&i, &n) in &self.params {
                    m.set(i, n, 1.);
                }
                for (&i, &delta) in &self.diff {
                    let base = m.get(i);
                    m.set(
                        i,
                        if self.multiply.contains(&i) {
                            base * delta
                        } else {
                            base + delta
                        },
                        1.,
                    );
                }
                for (&i, &n) in &self.parts {
                    m.set_part_opacity(i, n);
                }
                if self.voice != 0. {
                    for id in &ids {
                        m.add_id(id, self.voice, self.weight);
                    }
                }
            },
        );
        self.events.clear();
        for (group, t) in &mut self.tracks {
            if self.types.get(group).copied().unwrap_or(0) != 0 {
                t.manager.events.clear()
            } else {
                self.events.append(&mut t.manager.events)
            }
        }
        self.tracks.retain(|_, t| !t.manager.finished());
    }
    fn index(&self, v: &V, part: bool) -> Result<usize> {
        let moc = self.user.model.core.moc();
        let ids = if part {
            &moc.parts.ids
        } else {
            &moc.parameters.ids
        };
        match v {
            V::String(s) => ids.iter().position(|id| id == s),
            _ => usize::try_from(v.to_integer()?)
                .ok()
                .filter(|&n| n < ids.len()),
        }
        .ok_or_else(|| err("Live2D parameter or part not found"))
    }
    fn draw(&self, [w, h]: [u32; 2]) -> anyhow::Result<PuppetFrame> {
        let frame = frame::frame(&self.user.model.core, &self.user.textures);
        let [a, b, c, d, x, y] = self.matrix;
        let [cx, cy] = self.user.model.core.moc().canvas.origin;
        let s = self.scale;
        frame.into_canvas(
            [w as f32, h as f32],
            [
                a * s,
                b * s,
                c * s,
                d * s,
                x + w as f32 * 0.5 - (a * cx + c * cy) * s,
                y + h as f32 * 0.5 - (b * cx + d * cy) * s,
            ],
        )
    }
}
struct Options {
    loop_flag: i64,
    fade_in: Option<f64>,
    fade_out: Option<f64>,
}
fn sidecar_path(name: &str, suffix: &str) -> Result<String> {
    let path = name.replace('\\', "/");
    if path.len() > 1024
        || path.contains([':', '\0'])
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(err("invalid Live2D motion name"));
    }
    Ok(format!("{path}.{suffix}.json"))
}
fn sidecar(
    data: &Data,
    folder: &str,
    path: &str,
    remaining: usize,
    cancel: &crysirror_tasks::Cancellation,
) -> anyhow::Result<Vec<u8>> {
    let (mut files, settings) = Files::open(data.source.clone(), ".model3.json", cancel.clone())?;
    ensure!(
        settings == data.settings,
        "Live2D model changed while loading motion"
    );
    files.budget = files.budget.min(remaining.min(8 << 20));
    let nested = format!("{folder}/{path}");
    let prefix = files.path.rsplit_once('/').map_or("", |(p, _)| p);
    let candidate = if prefix.is_empty() {
        nested.clone()
    } else {
        format!("{prefix}/{nested}")
    };
    let present = if let Some(zip) = &files.zip {
        crysirror_resource::zip::Archive::parse(zip)?
            .find_ignore_case(&candidate)
            .is_some()
    } else {
        let key = VfsPath::new(Mount::Asset, &candidate).map_err(|e| anyhow::anyhow!("{e}"))?;
        files.storage.open_read(&key).is_ok()
    };
    files.read(if present { &nested } else { path })
}

fn expression(rt: &mut Rt, h: H, a: &[V], fix: bool) -> Result<V> {
    let p = rt
        .host_mut()
        .visuals
        .live
        .get_mut(&h.0)
        .ok_or_else(|| err("no Live2D model"))?;
    let mut key = if a.is_empty() && fix {
        String::new()
    } else {
        text(a, 0)?
    };
    if fix && key.is_empty() {
        key = p.expression.clone();
    }
    if key.is_empty() || p.user.expressions.contains_key(&key) {
        p.expression(key, fix)?;
        return Ok(V::Void);
    }
    let path = sidecar_path(&key, "exp3")?;
    let data = p.data.clone();
    let remaining = (32usize << 20).saturating_sub(p.extra_bytes);
    if p.expression_names.len() >= 4096 || remaining == 0 {
        return Err(err("Live2D expression cache limit"));
    }
    submit(rt, h, move |cancel| {
        let bytes = sidecar(&data, "expressions", &path, remaining, &cancel)?;
        let motion = Arc::new(Motion::expression(&bytes)?);
        let len = bytes.len();
        cancel.check()?;
        Ok(Box::new(move |rt: &mut Rt, h: H| {
            let p = rt
                .host_mut()
                .visuals
                .live
                .get_mut(&h.0)
                .ok_or_else(|| err("expired Live2D model"))?;
            if !Arc::ptr_eq(&p.data, &data) {
                return Err(err("replaced Live2D model"));
            }
            p.user.expressions.insert(key.clone(), motion);
            p.expression_names.push(key.clone());
            p.extra_bytes += len;
            p.expression(key, fix)?;
            rt.set_resume_value(V::Void);
            Ok(())
        }))
    })
}

fn start_motion(rt: &mut Rt, h: H, a: &[V]) -> Result<V> {
    let mut group = text(a, 0)?;
    if group.is_empty() {
        group = "main".into();
    }
    let fade_in = if a.len() > 3 {
        Some(num(a, 3)?).filter(|&v| v > 0.)
    } else {
        None
    };
    let options = Options {
        loop_flag: a.get(2).map(V::to_integer).transpose()?.unwrap_or(-1),
        fade_in,
        fade_out: if a.len() > 4 {
            Some(num(a, 4)?).filter(|&v| v >= 0.).or(fade_in)
        } else {
            fade_in
        },
    };
    let p = rt
        .host_mut()
        .visuals
        .live
        .get_mut(&h.0)
        .ok_or_else(|| err("no Live2D model"))?;
    if !p.data.groups.contains(&group) {
        return Err(err("unknown Live2D motion group"));
    }
    let name = match arg(a, 1)? {
        V::String(n) => n.clone(),
        v => {
            let i = usize::try_from(v.to_integer()?).map_err(err)?;
            p.start(group.clone(), &format!("{group}_{i}"), options)?;
            return Ok(V::Void);
        }
    };
    if let Some(key) = p
        .user
        .motion_order
        .iter()
        .find(|k| {
            k.rsplit_once('_').is_some_and(|(g, _)| g == group)
                && (**k == name || p.names.get(*k) == Some(&name))
        })
        .cloned()
    {
        p.start(group, &key, options)?;
        return Ok(V::Void);
    }
    // LAppModel::LoadMotionData resolves named motion files lazily inside
    // the same model package. Do not retain the whole archive per player.
    let path = sidecar_path(&name, "motion3")?;
    let data = p.data.clone();
    let remaining = (32usize << 20).saturating_sub(p.extra_bytes);
    if p.names.len() >= 4096 || remaining == 0 {
        return Err(err("Live2D motion cache limit"));
    }
    let eyes = p.user.eye_blink_ids.clone();
    let lips = p.user.lip_sync_ids.clone();
    submit(rt, h, move |cancel| {
        let bytes = sidecar(&data, "motions", &path, remaining, &cancel)?;
        let mut motion = Motion::motion3(&bytes)?;
        if let Kind::Curves(c) = &mut motion.kind {
            c.eye_blink_ids = eyes;
            c.lip_sync_ids = lips;
        }
        let len = bytes.len();
        cancel.check()?;
        Ok(Box::new(move |rt: &mut Rt, h: H| {
            let p = rt
                .host_mut()
                .visuals
                .live
                .get_mut(&h.0)
                .ok_or_else(|| err("expired Live2D model"))?;
            if !Arc::ptr_eq(&p.data, &data) {
                return Err(err("replaced Live2D model"));
            }
            let mut i = 0;
            while p.names.contains_key(&format!("{group}_{i}")) {
                i += 1;
            }
            let key = format!("{group}_{i}");
            p.names.insert(key.clone(), name);
            p.user.motion_order.push(key.clone());
            p.user.motions.insert(key.clone(), Arc::new(motion));
            p.extra_bytes += len;
            p.start(group, &key, options)?;
            rt.set_resume_value(V::Void);
            Ok(())
        }))
    })
}

fn install_model(p: Player) -> Publish {
    Box::new(move |rt, h| {
        let models = &mut rt.host_mut().visuals.live;
        if !models.contains_key(&h.0) && models.len() >= 16 {
            return Err(err("Live2D model limit"));
        }
        models.insert(h.0, p);
        Ok(())
    })
}
fn duplicate(rt: &mut Rt, h: H, source: H, return_clone: bool) -> Result<V> {
    let p = rt
        .host()
        .visuals
        .live
        .get(&source.0)
        .ok_or_else(|| err("Live2D source missing"))?;
    let data = p.data.clone();
    let mosaic_cell = p.mosaic_cell;
    let tracks = p.tracks.clone();
    let expression_names = p.expression_names.clone();
    let expressions = p.user.expressions.clone();
    let expression_manager = p.user.expression_manager.clone();
    let (names, types, diff, multiply) = (
        p.names.clone(),
        p.types.clone(),
        p.diff.clone(),
        p.multiply.clone(),
    );
    let (motions, order, extra) = (
        p.user.motions.clone(),
        p.user.motion_order.clone(),
        p.extra_bytes,
    );
    let (eyes, lips) = (p.user.eye_blink_ids.clone(), p.user.lip_sync_ids.clone());
    let params = p.user.model.core.parameters.clone();
    let parts = p.user.model.core.part_opacities.clone();
    let (matrix, scale, expression, overrides, part_overrides) = (
        p.matrix,
        p.scale,
        p.expression.clone(),
        p.params.clone(),
        p.parts.clone(),
    );
    submit(rt, h, move |cancel| {
        let user = UserModel::load(&data.settings, &mut |name| {
            cancel.check()?;
            data.deps
                .get(name)
                .cloned()
                .context("missing model dependency")
        })?;
        let mut p = Player::new(data, user);
        p.user.model.core.parameters = params;
        p.user.model.core.part_opacities = parts;
        p.user.model.save_parameters();
        p.user.model.update();
        p.mosaic_cell = mosaic_cell;
        p.tracks = tracks;
        p.names = names;
        p.types = types;
        p.diff = diff;
        p.multiply = multiply;
        p.user.motions = motions;
        p.user.motion_order = order;
        p.user.eye_blink_ids = eyes;
        p.user.lip_sync_ids = lips;
        p.extra_bytes = extra;
        p.matrix = matrix;
        p.scale = scale;
        p.params = overrides;
        p.parts = part_overrides;
        p.expression_names = expression_names;
        p.user.expressions = expressions;
        p.user.expression_manager = expression_manager;
        p.expression = expression;
        let install = install_model(p);
        Ok(Box::new(move |rt: &mut Rt, h: H| {
            install(rt, h)?;
            if return_clone {
                rt.set_resume_value(V::Object(h));
            }
            Ok(())
        }))
    })
}
fn call(rt: &mut Rt, h: H, a: &[V], name: &str) -> Result<V> {
    match name {
        "clear" => {
            rt.host_mut().visuals.live.remove(&h.0);
            return Ok(V::Void);
        }
        "load" => {
            let source = rt
                .host()
                .storage()?
                .model_source(&text(a, 0)?)
                .map_err(err)?;
            return submit(rt, h, move |cancel| {
                let (files, settings) = Files::open(source.clone(), ".model3.json", cancel)?;
                Ok(install_model(Player::load(files, settings, source)?))
            });
        }
        "setExpression" | "fixExpression" => return expression(rt, h, a, name == "fixExpression"),
        "startMotion" => return start_motion(rt, h, a),
        "loadModel" => return duplicate(rt, h, obj(a, 0)?, false),
        "clone" => {
            let device = rt.object_member(h, "__device");
            let (class, args) = if device.object_handle().is_some() {
                ("Live2DPlayer", vec![device])
            } else {
                ("Live2DModel", vec![])
            };
            let result = rt.construct(rt.global_member(class), args)?;
            duplicate(
                rt,
                result.object_handle().ok_or_else(|| err("clone failed"))?,
                h,
                true,
            )?;
            return Ok(V::Void);
        }
        "render" => {
            let size = scene_size(rt, h)?;
            let p = rt
                .host()
                .visuals
                .live
                .get(&h.0)
                .ok_or_else(|| err("no Live2D model"))?;
            let (frame, textures) = (p.draw(size).map_err(err)?, p.data.textures.clone());
            let mut mesh = MeshSnapshot::new(frame, textures).map_err(err)?;
            if !p.data.mosaic_ids.is_empty() {
                mesh = mesh
                    .with_mosaic(p.data.mosaic_ids.clone(), p.mosaic_cell)
                    .map_err(err)?;
            }
            crate::gles::mesh(rt, mesh)?;
            return Ok(V::Void);
        }
        _ => (),
    }
    let Some(p) = rt.host_mut().visuals.live.get_mut(&h.0) else {
        return match name {
            "canSync" | "isPlaying" | "isMosaicModel" => Ok(V::Integer(0)),
            n if n.ends_with("Count") => Ok(V::Integer(0)),
            _ => Err(err("no Live2D model")),
        };
    };
    let idx = |i| -> Result<usize> { usize::try_from(arg(a, i)?.to_integer()?).map_err(err) };
    Ok(match name {
        "isMosaicModel" => V::Integer(i64::from(!p.data.mosaic_ids.is_empty())),
        "setMosaicParam" => {
            let cell = [num(a, 0)? as f32, num(a, 1)? as f32];
            if cell.iter().any(|v| *v < 1.) {
                return Err(err("mosaic size must be at least one pixel"));
            }
            p.mosaic_cell = cell;
            V::Void
        }
        "setScale" => {
            p.scale = num(a, 0)? as f32;
            V::Void
        }
        "getScale" => V::Real(p.scale.into()),
        "setMatrix" => {
            for (v, i) in p.matrix.iter_mut().zip([0, 3, 1, 4, 2, 5]) {
                *v = num(a, i)? as f32;
            }
            V::Void
        }
        "getExpressionCount" => V::Integer(p.expression_names.len() as i64),
        "getExpressionName" => {
            V::String(p.expression_names.get(idx(0)?).cloned().unwrap_or_default())
        }
        "getExpression" => V::String(p.expression.clone()),
        "getMotionGroupCount" => V::Integer(p.data.groups.len() as i64),
        "getMotionGroupName" => V::String(p.data.groups.get(idx(0)?).cloned().unwrap_or_default()),
        "getMotionCount" => {
            let g = text(a, 0)?;
            V::Integer(
                p.user
                    .motion_order
                    .iter()
                    .filter(|s| s.rsplit_once('_').is_some_and(|x| x.0 == g))
                    .count() as i64,
            )
        }
        "getMotionName" => {
            let key = format!("{}_{}", text(a, 0)?, idx(1)?);
            V::String(p.names.get(&key).cloned().unwrap_or_default())
        }
        "getMotionType" => V::Integer(*p.types.get(&text(a, 0)?).unwrap_or(&0)),
        "setMotionType" => {
            let group = text(a, 0)?;
            if p.data.groups.contains(&group) {
                p.types.insert(group, arg(a, 1)?.to_integer()?);
            }
            V::Void
        }
        "stopMotion" => {
            let group = if a.is_empty() {
                String::new()
            } else {
                text(a, 0)?
            };
            if group.is_empty() {
                p.tracks.clear()
            } else {
                p.tracks.remove(&group);
            }
            V::Void
        }
        "getCurrentMotions" => {
            let fields: Vec<_> = p
                .tracks
                .values()
                .map(|t| {
                    [
                        ("name", V::String(t.name.clone())),
                        ("loop", V::Integer(t.loop_flag)),
                    ]
                })
                .collect();
            let items: Vec<_> = fields.iter().map(|x| dict(rt, x)).collect();
            return Ok(array(rt, items));
        }
        "isPlaying" => V::Integer(
            if a.is_empty() {
                !p.tracks.is_empty()
            } else {
                p.tracks.contains_key(&text(a, 0)?)
            }
            .into(),
        ),
        "getParameterCount" => V::Integer(p.user.model.parameter_count() as i64),
        "getPartCount" => V::Integer(p.user.model.core.part_opacities.len() as i64),
        "getParameterInfo" | "getPartInfo" => {
            let part = name == "getPartInfo";
            let i = p.index(arg(a, 0)?, part)?;
            let m = p.user.model.core.moc();
            let id = if part {
                &m.parts.ids[i]
            } else {
                &m.parameters.ids[i]
            };
            let mut fields = vec![
                ("id", V::String(id.clone())),
                ("name", V::String(id.clone())),
            ];
            if part {
                fields.push(("value", V::Real(p.user.model.part_opacity(i))))
            } else {
                for (k, n) in [
                    ("min", m.parameters.min[i]),
                    ("max", m.parameters.max[i]),
                    ("default", m.parameters.default[i]),
                ] {
                    fields.push((k, V::Real(n.into())));
                }
            }
            return Ok(dict(rt, &fields));
        }
        "getParameterValue" => V::Real(p.user.model.get(p.index(arg(a, 0)?, false)?)),
        "getPartValue" => V::Real(p.user.model.part_opacity(p.index(arg(a, 0)?, true)?)),
        "setParameterType" => {
            let i = p.index(arg(a, 0)?, false)?;
            if arg(a, 1)?.to_integer()? != 0 {
                p.multiply.insert(i);
            } else {
                p.multiply.remove(&i);
            }
            p.diff.remove(&i);
            V::Void
        }
        "setDiffParameterValue" => {
            let i = p.index(arg(a, 0)?, false)?;
            p.diff.insert(i, num(a, 1)?);
            V::Void
        }
        "setParameterValue" => {
            let i = p.index(arg(a, 0)?, false)?;
            let v = num(a, 1)?;
            p.params.insert(i, v);
            p.user.model.set(i, v, 1.);
            p.user.model.update();
            V::Void
        }
        "setPartValue" => {
            let i = p.index(arg(a, 0)?, true)?;
            let v = num(a, 1)?.clamp(0., 1.);
            p.parts.insert(i, v);
            p.user.model.set_part_opacity(i, v);
            p.user.model.update();
            V::Void
        }
        "progress" => {
            p.step((num(a, 0)? / 1000.).clamp(0., 5.));
            V::Void
        }
        "canSync" => V::Integer(1),
        "sync" => {
            p.user.model.update();
            V::Void
        }
        "setVoiceValue" => {
            p.voice = num(a, 0)?;
            V::Void
        }
        "setVoiceWeight" => {
            p.weight = num(a, 0)?.clamp(0., 1.);
            V::Void
        }
        "addLipSyncId" | "addEyeBlinkId" => {
            let id = p.user.model.core.moc().parameters.ids[p.index(arg(a, 0)?, false)?].clone();
            if name == "addLipSyncId" {
                if !p.user.lip_sync_ids.contains(&id) {
                    p.user.lip_sync_ids.push(id);
                }
            } else {
                if !p.user.eye_blink_ids.contains(&id) {
                    p.user.eye_blink_ids.push(id.clone());
                }
                let blink = p
                    .user
                    .eye_blink
                    .get_or_insert_with(|| EyeBlink::new(vec![], 1));
                if !blink.ids.contains(&id) {
                    blink.ids.push(id);
                }
            }
            V::Void
        }
        "setBlinkingMode" | "setBlinkingSettings" | "setBlinkingInterval" => {
            let eye = p
                .user
                .eye_blink
                .get_or_insert_with(|| EyeBlink::new(vec![], 1));
            match name {
                "setBlinkingMode" => eye.enabled = arg(a, 0)?.is_truthy(),
                "setBlinkingInterval" => eye.interval = num(a, 0)? / 1000.,
                _ => {
                    eye.closing = num(a, 0)? / 1000.;
                    eye.closed = num(a, 1)? / 1000.;
                    eye.opening = num(a, 2)? / 1000.;
                }
            }
            V::Void
        }
        "getEventCount" => V::Integer(p.events.len() as i64),
        "getEventName" => V::String(p.events.get(idx(0)?).cloned().unwrap_or_default()),
        _ => return Err(err("unsupported Live2D operation")),
    })
}
pub(crate) fn install(rt: &mut Rt) {
    for class in ["Live2DDevice", "Live2DModel", "Live2DPlayer"] {
        let ctor = rt.alloc_native_constructor(move |rt: &mut Rt, t: Option<H>, a: Vec<V>| {
            let h = instance(rt, t, class);
            if class == "Live2DDevice" {
                device(rt, h, &a)?;
            } else {
                if class == "Live2DPlayer" {
                    rt.set_object_member(h, "__device", V::Object(obj(&a, 0)?));
                }
                for name in [
                    "load",
                    "clear",
                    "clone",
                    "getExpressionCount",
                    "getExpressionName",
                    "setExpression",
                    "getExpression",
                    "fixExpression",
                    "getMotionGroupCount",
                    "getMotionGroupName",
                    "getMotionCount",
                    "getMotionName",
                    "getMotionType",
                    "setMotionType",
                    "startMotion",
                    "stopMotion",
                    "getCurrentMotions",
                    "getParameterCount",
                    "getParameterInfo",
                    "getParameterValue",
                    "setParameterValue",
                    "setParameterType",
                    "setDiffParameterValue",
                    "progress",
                    "canSync",
                    "sync",
                    "addLipSyncId",
                    "addEyeBlinkId",
                    "isPlaying",
                    "isMosaicModel",
                    "getPartCount",
                    "getPartInfo",
                    "getPartValue",
                    "setPartValue",
                    "getEventCount",
                    "getEventName",
                ]
                .into_iter()
                .chain(
                    [
                        "render",
                        "loadModel",
                        "setScale",
                        "setMosaicParam",
                        "getScale",
                        "setMatrix",
                        "setVoiceValue",
                        "setVoiceWeight",
                        "setBlinkingInterval",
                        "setBlinkingSettings",
                        "setBlinkingMode",
                    ]
                    .into_iter()
                    .filter(move |_| class == "Live2DPlayer"),
                ) {
                    rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
                        let h = this_of(rt, t, name)?;
                        call(rt, h, &a, name)
                    });
                }
            }
            Ok(V::Object(h))
        });
        rt.add_object_class_info(ctor, class);
        rt.set_global_member(class, V::Object(ctor));
    }
}

#[test]
fn model_sidecars_are_relative_and_confined_to_the_package() {
    assert_eq!(
        sidecar_path(r"pose\walk", "motion3").unwrap(),
        "pose/walk.motion3.json"
    );
    assert_eq!(sidecar_path("smile", "exp3").unwrap(), "smile.exp3.json");
    for name in [
        "",
        "../x",
        "a/../../x",
        "/root",
        "file://x",
        r"C:\x",
        "a//x",
    ] {
        assert!(sidecar_path(name, "motion3").is_err());
    }
}

#[test]
fn only_mosaic_art_meshes_are_captured() {
    let ids=mosaic_targets(br#"{"UserData":[{"Target":"ArtMesh","Id":"A","Value":"mosaic"},{"Target":"Part","Id":"B","Value":"mosaic"},{"Target":"ArtMesh","Id":"C","Value":"Mosaic"}]}"#).unwrap();
    assert_eq!(ids.into_iter().collect::<Vec<_>>(), ["A"]);
    assert!(mosaic_targets(br#"{"UserData":[{"Target":"ArtMesh","Value":"mosaic"}]}"#).is_err());
}
