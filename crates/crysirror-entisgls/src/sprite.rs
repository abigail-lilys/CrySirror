// SPDX-License-Identifier: MPL-2.0
//! Cotopha object identity and display-list membership. The host owns images,
//! geometry, inherited opacity, and the retained scene.
use crate::{
    image::Text,
    message::{Change, Messages},
    value::Value,
    vm::{Effect, Sound},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_scene::animation::CubicBezierPath;
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Paint {
    Image(Text),
    Form(crate::form::Frame),
    Solid([u8; 4]),
    Text(Text, crate::form::TextStyle),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Layer {
    pub band: Option<[u32; 2]>,
    revision: u64,
    pub mask: Option<(Text, u16, u16)>,
    pub shading: Option<(bool, bool, u16)>,
    pub color_filter: Option<(bool, u16)>,
    pub scale: [f32; 2],
    pub rotate: f32,
    pub font: Text,
    pub id: u32,
    pub parent: Option<u32>,
    pub rect: [i32; 4],
    pub opacity: u8,
    pub visible: bool,
    pub paint: Paint,
    pub window: bool,
}

#[derive(Clone)]
pub(crate) struct Command {
    pub id: Text,
    pub notification: i32,
    pub parameter: i32,
    priority: i32,
}

#[derive(Default)]
struct Camera {
    screen: Option<[f32; 3]>,
    eye: [f32; 3],
    target: [f32; 3],
    angle: f32,
    paths: [Option<Vec<CubicBezierPath>>; 2],
    roll: Option<Vec<CubicBezierPath>>,
}
struct Node {
    writable: bool,
    frames: crate::frames::Frames,
    revision: u64,
    camera: Camera,
    stereo: [f32; 2],
    shading: Option<(bool, bool, u16)>,
    color_filter: Option<(bool, u16)>,
    mask: Option<(Text, u16, u16)>,
    motion: Option<Vec<CubicBezierPath>>,
    rotation: Option<Vec<CubicBezierPath>>,
    degrees: f32,
    blend: Option<Vec<CubicBezierPath>>,
    projection: [f32; 4],
    origin: [i32; 2],
    center: [i32; 2],
    font: Text,
    border: bool,
    shadow: u8,
    effect: [f32; 5],
    style: crate::form::TextStyle,
    view: Option<[i32; 4]>,
    children: Vec<Arc<u32>>,
    button: Option<crate::form::Item>,
    scroll: [[i32; 2]; 2],
    repeat: Option<(u64, u64)>,
    draw_flags: i64,
    hit_transparent: bool,
    key_input: bool,
    wheel_input: bool,
    checked: bool,
    enabled: bool,
    cursor_visible: bool,
    locks: u32,
    target: Option<u16>,
    curve: Option<Vec<CubicBezierPath>>,
    scale: [f32; 2],
    transition: Option<(u64, u64, u16, u16)>,
    commands: Vec<Command>,
    queue_enabled: bool,
    life: Weak<u32>,
    class: &'static str,
    name: Text,
    caption: Text,
    parent: Option<u32>,
    priority: i32,
    serial: u64,
    cooperation: i32,
    options: u32,
    placement: [Option<i32>; 4],
    pos: [i32; 2],
    size: [i32; 2],
    transparency: u16,
    visible: bool,
    opened: bool,
    implicit_display: bool,
    page_extent: Option<[i32; 2]>,
    attached: bool,
    background: Option<[u8; 4]>,
    paint: Option<Paint>,
}

// Consecutive cubics share an endpoint and receive equal portions of the
// activation interval. At t=1 sample the final segment at its endpoint.
fn sample(paths: &[CubicBezierPath], t: f64) -> [f32; 3] {
    let p = t * paths.len() as f64;
    let i = (p as usize).min(paths.len() - 1);
    paths[i]
        .sample((p - i as f64) as f32)
        .expect("validated sprite path")
}

impl Node {
    fn sprite(&self) -> bool {
        self.class != "Resource"
    }
    fn degree(&self) -> u16 {
        self.shading
            .map(|v| v.2)
            .or_else(|| self.color_filter.map(|(_, n)| n))
            .or_else(|| self.mask.as_ref().map(|v| v.2))
            .unwrap_or(self.transparency)
    }
    fn set_degree(&mut self, value: u16) {
        if let Some((_, _, d)) = &mut self.shading {
            *d = value
        } else if let Some((_, d)) = &mut self.color_filter {
            *d = value
        } else if let Some((_, _, d)) = &mut self.mask {
            *d = value
        } else {
            self.transparency = value
        }
    }
    fn tick(&mut self, now: u64) -> bool {
        let Some((start, end, from, to)) = self.transition else {
            return false;
        };
        let t = if now >= end {
            1.
        } else {
            now.saturating_sub(start) as f64 / (end - start) as f64
        };
        let mut degree = ((1. - t) * from as f64 + t * to as f64).round() as u16;
        if let Some(paths) = &self.blend {
            degree = sample(paths, t)[0].round().clamp(0., 256.) as u16;
        }
        self.set_degree(degree);
        if let Some(curve) = &self.rotation {
            self.degrees = sample(curve, t)[0];
        }
        if let Some(curve) = &self.camera.roll {
            self.camera.angle = sample(curve, t)[0];
        }
        if let Some(curve) = &self.motion {
            let [x, y, z] = sample(curve, t);
            let unit = if self.draw_flags & 0x40 != 0 {
                65536.
            } else {
                1.
            };
            self.pos = [(x * unit).round() as i32, (y * unit).round() as i32];
            self.projection[2] = z;
        }
        for (p, path) in [&mut self.camera.eye, &mut self.camera.target]
            .into_iter()
            .zip(&self.camera.paths)
        {
            if let Some(path) = path {
                *p = sample(path, t);
            }
        }
        if let Some(curve) = &self.curve {
            let [x, y, _] = sample(curve, t);
            self.scale = [x, y];
        }
        if now >= end {
            self.transition = None;
            self.curve = None;
            self.motion = None;
            self.rotation = None;
            self.camera.roll = None;
            self.blend = None;
            self.camera.paths = [None, None];
        }
        now < end
    }
    fn layer(&self, id: u32) -> Layer {
        let [x, y] = self.pos;
        let [w, h] = self.size;
        Layer {
            band: self.frames.band(),
            revision: self.revision,
            color_filter: self.color_filter,
            shading: self.shading,
            mask: self.mask.clone(),
            id,
            scale: self.scale,
            rotate: self.degrees.to_radians(),
            font: self.font.clone(),
            parent: self.parent,
            rect: if let Some([left, top, width, height]) = self.view {
                [x.saturating_add(left), y.saturating_add(top), width, height]
            } else {
                [x, y, w.max(1), h.max(1)]
            },
            visible: self.visible && !self.scale.contains(&0.),
            opacity: (((256 - self.transparency) as u32 * 255 + 128) / 256) as u8,
            window: self.class == "Window",
            paint: self
                .paint
                .clone()
                .unwrap_or_else(|| Paint::Solid(self.background.unwrap_or([0; 4]))),
        }
    }
}

#[derive(Default)]
pub(crate) struct Scene {
    // Last logical size accepted by the host. Input arrives in these units.
    pub(crate) canvas: Option<[u32; 2]>,
    nodes: BTreeMap<u32, Node>,
    messages: Messages,
    focus: Option<u32>,
    navigated: bool,
    repeat: Option<(u32, u32, bool, Option<u64>)>,
    pointer: [i32; 2],
    volumes: BTreeMap<i32, f32>,
    serial: u64,
}

fn int(x: &Value) -> Result<i32> {
    Ok(x.integer()?.try_into()?)
}
fn dimensions(w: i32, h: i32) -> Result<[i32; 2]> {
    ensure!(
        (1..=16384).contains(&w) && (1..=16384).contains(&h),
        "invalid Cotopha surface size {w}x{h}"
    );
    Ok([w, h])
}
fn fields(class: &'static str, members: &[(&'static str, i32)]) -> Value {
    Value::Fields(class, members.into())
}

impl Scene {
    pub fn create(&mut self, class: &str) -> Result<Value> {
        let class = match class {
            "Sprite" => "Sprite",
            "SuperSprite" => "SuperSprite",
            "MovieSprite" => "MovieSprite",
            "Window" => "Window",
            "Resource" => "Resource",
            "MessageSprite" => "MessageSprite",
            _ => bail!("unsupported Cotopha class {class}"),
        };
        let value = if class == "MessageSprite" {
            self.messages.create()?
        } else {
            let id = (128..512)
                .find(|i| !self.nodes.contains_key(i))
                .context("Cotopha object limit")?;
            Value::Object(Arc::new(id))
        };
        let handle = value.handle()?;
        self.nodes.insert(
            **handle,
            Node {
                writable: false,
                life: Arc::downgrade(handle),
                class,
                name: "".into(),
                parent: None,
                priority: 0,
                serial: 0,
                children: vec![],
                button: None,
                scroll: [[0, 0]; 2],
                repeat: None,
                frames: Default::default(),
                revision: 0,
                camera: Camera::default(),
                stereo: [1.; 2],
                color_filter: None,
                shading: None,
                mask: None,
                motion: None,
                rotation: None,
                degrees: 0.,
                blend: None,
                projection: [1., 1., 0., 0.],
                origin: [0; 2],
                center: [0; 2],
                draw_flags: 0,
                hit_transparent: false,
                key_input: true,
                wheel_input: true,
                font: "default".into(),
                border: false,
                shadow: 0,
                effect: [0., 0., 1., 1., 0.],
                caption: "".into(),
                checked: false,
                enabled: true,
                cursor_visible: true,
                locks: 0,
                target: None,
                transition: None,
                curve: None,
                scale: [1.; 2],
                commands: Vec::new(),
                queue_enabled: false,
                style: Default::default(),
                view: None,
                cooperation: 0,
                options: 0,
                placement: [None; 4],
                pos: [0; 2],
                size: [0; 2],
                transparency: 0,
                visible: true,
                opened: false,
                implicit_display: false,
                page_extent: None,
                attached: false,
                background: None,
                paint: None,
            },
        );
        Ok(value)
    }
    fn get(&self, id: u32) -> Result<&Node> {
        self.nodes.get(&id).context("expired Cotopha object")
    }
    pub fn set_projection(&mut self, id: u32, p: [f32; 4]) -> Result<()> {
        ensure!(
            p.iter().all(|v| v.is_finite() && v.abs() <= 1.0e9),
            "invalid sprite projection"
        );
        self.edit(id)?.projection = p;
        Ok(())
    }
    pub fn projection(&self, id: u32) -> Result<[f32; 4]> {
        Ok(self.get(id)?.projection)
    }
    pub fn blend_curve(&mut self, id: u32, path: Vec<CubicBezierPath>) -> Result<()> {
        ensure!(!path.is_empty(), "empty blend path");
        for segment in &path {
            segment.validate()?;
        }
        self.edit(id)?.blend = Some(path);
        Ok(())
    }
    pub fn rotation_curve(
        &mut self,
        id: u32,
        path: Option<Vec<CubicBezierPath>>,
        camera: bool,
    ) -> Result<()> {
        let n = self.edit(id)?;
        if camera {
            n.camera.roll = path;
        } else {
            n.rotation = path;
        }
        Ok(())
    }
    pub fn motion_curve(&mut self, id: u32, path: Option<Vec<CubicBezierPath>>) -> Result<()> {
        self.edit(id)?.motion = path;
        Ok(())
    }
    pub fn camera(&mut self, id: u32, eye: [f32; 3], target: [f32; 3], angle: f32) -> Result<()> {
        ensure!(angle.is_finite(), "invalid camera angle");
        let c = &mut self.edit(id)?.camera;
        c.eye = eye;
        c.target = target;
        c.angle = angle;
        Ok(())
    }
    pub fn camera_curves(
        &mut self,
        id: u32,
        a: Option<Vec<CubicBezierPath>>,
        b: Option<Vec<CubicBezierPath>>,
    ) -> Result<()> {
        self.edit(id)?.camera.paths = [a, b];
        Ok(())
    }
    pub fn scale_curve(&mut self, id: u32, path: Option<Vec<CubicBezierPath>>) -> Result<()> {
        for p in path.iter().flatten() {
            ensure!(
                p.control.iter().flatten().all(|v| v.abs() <= 256.),
                "scale exceeds bounds"
            );
        }
        self.edit(id)?.curve = path;
        Ok(())
    }
    pub fn owner_handle(&self, id: u32) -> Result<std::sync::Weak<u32>> {
        Ok(self.get(id)?.life.clone())
    }
    pub fn draw_flags(&self, id: u32) -> Result<i64> {
        Ok(self.get(id)?.draw_flags)
    }
    pub fn set_draw_flags(&mut self, id: u32, flags: i64) -> Result<()> {
        self.edit(id)?.draw_flags = flags;
        Ok(())
    }
    pub fn set_color_effect(&mut self, id: u32, name: &str, flags: i64) -> Result<()> {
        let n = self.edit(id)?;
        let name = name.to_ascii_lowercase();
        n.shading = match name.as_str() {
            "shadingoff" | "shadinglight" => Some((name == "shadinglight", flags & 1 != 0, 0)),
            _ => None,
        };
        n.color_filter = match name.as_str() {
            "shadingoff" | "shadinglight" => None,
            "nothing" | "" => None,
            "filterwhite" | "filterlight" => Some((true, 0)),
            "filterblack" | "filterdark" => Some((false, 0)),
            _ => bail!("unsupported SuperSprite effect {name}"),
        };
        Ok(())
    }
    pub fn set_origin(&mut self, id: u32, origin: [i32; 2]) -> Result<()> {
        let n = self.edit(id)?;
        n.origin = origin;
        n.center = origin;
        Ok(())
    }
    pub fn center(&self, id: u32) -> Result<[i32; 2]> {
        Ok(self.get(id)?.center)
    }
    pub fn set_center(&mut self, id: u32, center: [i32; 2]) -> Result<()> {
        self.edit(id)?.center = center;
        Ok(())
    }
    fn map_pointer(&self, size: [i32; 2], pos: [i32; 2]) -> [i32; 2] {
        let canvas = self.canvas.unwrap_or([800, 600]);
        std::array::from_fn(|i| {
            (i64::from(pos[i]) * i64::from(size[i]))
                .div_euclid(i64::from(canvas[i]))
                .clamp(i32::MIN as i64, i32::MAX as i64) as i32
        })
    }

    pub fn window_point(&self, id: u32, pos: [i32; 2]) -> Result<[i32; 2]> {
        Ok(self.map_pointer(self.get(id)?.size, pos))
    }

    // The first open window owns the shared canvas. Detached DrawImage
    // transactions use the original layers, without presentation scaling.
    pub fn display_size(&self) -> Option<[u32; 2]> {
        let n = self
            .nodes
            .values()
            .find(|n| n.opened && n.class == "Window")?;
        Some(n.size.map(|v| v as u32))
    }
    pub fn position_alpha(&self, id: u32) -> Result<([i32; 2], u16)> {
        let n = self.get(id)?;
        Ok((n.pos, n.transparency))
    }
    pub fn set_position_alpha(&mut self, id: u32, pos: [i32; 2], alpha: u16) -> Result<()> {
        let n = self.edit(id)?;
        n.pos = pos;
        n.transparency = alpha.min(256);
        Ok(())
    }
    pub fn stereo(&self, id: u32) -> Result<[f32; 2]> {
        Ok(self.get(id)?.stereo)
    }
    pub fn set_stereo(&mut self, id: u32, gains: [f32; 2]) -> Result<()> {
        ensure!(gains.iter().all(|g| g.is_finite()), "invalid volume");
        self.edit(id)?.stereo = gains.map(|v| v.clamp(0., 4.));
        Ok(())
    }
    pub fn gain(&self, group: i32) -> f32 {
        self.volumes.get(&group).copied().unwrap_or(1.)
            * self.volumes.get(&i32::MIN).copied().unwrap_or(1.)
    }
    pub fn instance_of(&self, id: u32, base: &str) -> Result<bool> {
        let class = self.class(id)?;
        Ok(class == base
            || base == "Sprite"
                && matches!(
                    class,
                    "MovieSprite" | "SuperSprite" | "MessageSprite" | "Window"
                )
            || base == "Resource" && class != "Window")
    }
    pub fn class(&self, id: u32) -> Result<&'static str> {
        Ok(self.get(id)?.class)
    }
    fn edit(&mut self, id: u32) -> Result<&mut Node> {
        self.nodes.get_mut(&id).context("expired Cotopha object")
    }
    pub fn surface(&self, id: u32, frame: i32) -> Result<Layer> {
        let node = self.get(id)?;
        let mut layer = node.layer(id);
        ensure!(
            frame >= 0 && (frame as u32) < node.frames.count(),
            "invalid DrawImage frame"
        );
        if let Some([_, count]) = layer.band {
            layer.band = Some([frame as u32, count]);
        }
        layer.rect = [0, 0, node.size[0], node.size[1]];
        layer.visible = true;
        layer.opacity = 255;
        layer.parent = None;
        layer.scale = [1.; 2];
        layer.rotate = 0.;
        layer.shading = None;
        layer.mask = None;
        layer.color_filter = None;
        Ok(layer)
    }
    pub fn writable(&self, id: u32) -> Result<bool> {
        let n = self.get(id)?;
        Ok(n.writable && n.size.iter().all(|&i| i > 0))
    }
    pub fn drawn(&mut self, id: u32, path: Text) -> Result<()> {
        let node = self.edit(id)?;
        node.paint = Some(Paint::Image(path));
        node.revision = node.revision.wrapping_add(1);
        Ok(())
    }
    pub fn clear_movie(&mut self, id: u32) -> Result<()> {
        let node = self.edit(id)?;
        node.paint = None;
        node.size = [0; 2];
        Ok(())
    }
    pub fn loaded(&mut self, id: u32, path: Text, size: [u32; 2]) -> Result<()> {
        let node = self.edit(id)?;
        node.size = dimensions(size[0].try_into()?, size[1].try_into()?)?;
        node.frames = Default::default();
        node.writable = false;
        node.paint = Some(Paint::Image(path));
        Ok(())
    }
    pub fn set_frames(&mut self, id: u32, frames: crate::frames::Frames) -> Result<()> {
        self.edit(id)?.frames = frames;
        Ok(())
    }
    fn attach(&mut self, parent: u32, child: u32, priority: i32) -> Result<()> {
        let target = self.get(child)?;
        ensure!(
            target.sprite() && target.class != "Window",
            "invalid sprite child"
        );
        let mut cursor = Some(parent);
        while let Some(id) = cursor {
            ensure!(id != child, "Cotopha sprite cycle");
            cursor = self.get(id)?.parent;
        }
        self.serial += 1;
        let serial = self.serial;
        let node = self.edit(child)?;
        node.parent = Some(parent);
        node.attached = true;
        node.priority = priority;
        node.serial = serial;
        self.infer_display(child)
    }
    // Some launchers supply the dimensions outside the script. A centered
    // camera defines the display. Before the camera exists, a full-page
    // skin with its own matching backdrop can establish the initial extent.
    fn infer_display(&mut self, id: u32) -> Result<()> {
        let n = self.get(id)?;
        let Some(parent) = n.parent else {
            return Ok(());
        };
        let window = self.get(parent)?;
        if !window.implicit_display {
            return Ok(());
        }
        let [w, h] = n.size;
        let centered = n
            .camera
            .screen
            .is_some_and(|[cx, cy, _]| cx * 2. == w as f32 && cy * 2. == h as f32);
        let full_page = n.page_extent == Some(n.size)
            && n.pos == [0, 0]
            && w >= window.size[0]
            && h >= window.size[1];
        if w > 0 && h > 0 && (centered || full_page) {
            self.edit(parent)?.size = [w, h];
        }
        Ok(())
    }
    // ECSSprite looks up optional skin items at each call. Missing
    // decorations have an empty rectangle and no mutable properties.
    fn find_named(&self, root: u32, name: &str) -> Result<Option<u32>> {
        if name.is_empty() {
            return Ok(Some(root));
        }
        for (&id, n) in &self.nodes {
            if &*n.name != name {
                continue;
            }
            let mut cursor = n.parent;
            while let Some(i) = cursor {
                if i == root {
                    return Ok(Some(id));
                }
                cursor = self.get(i)?.parent;
            }
        }
        Ok(None)
    }
    pub fn form(&mut self, id: u32, page: &crate::form::Page) -> Result<()> {
        let size = dimensions(page.size[0], page.size[1])?;
        let n = self.edit(id)?;
        n.size = size;
        n.pos = page.pos;
        n.page_extent = page
            .items
            .iter()
            .any(|item| {
                !item.button
                    && item.rect == [0, 0, size[0], size[1]]
                    && matches!(item.normal, Paint::Form(_) | Paint::Image(_))
            })
            .then_some(size);
        // Form pages list the frontmost controls first. Allocate in declaration
        // order for keyboard traversal, then attach back to front for painting.
        let mut controls = Vec::with_capacity(page.items.len());
        for item in &page.items {
            let handle = self.create("Sprite")?;
            let child = **handle.handle()?;
            let [x, y, w, h] = item.rect;
            let n = self.edit(child)?;
            n.pos = [x, y];
            n.size = dimensions(w, h)?;
            n.name = item.name.clone();
            n.paint = Some(item.normal.clone());
            if let Paint::Text(text, _) = &item.normal {
                n.caption = text.clone();
            }
            if item.button {
                n.button = Some(item.clone());
            }
            controls.push(handle.handle()?.clone());
        }
        for child in controls.iter().rev() {
            self.attach(id, **child, 0)?;
        }
        self.edit(id)?.children = controls;
        self.infer_display(id)
    }
    pub fn interact(
        &mut self,
        step: i32,
        confirm: bool,
        pointer: [i32; 2],
        click: bool,
    ) -> Result<()> {
        self.interact_wheel(step, confirm, pointer, click, 0)
    }
    pub fn interact_wheel(
        &mut self,
        step: i32,
        confirm: bool,
        pointer: [i32; 2],
        click: bool,
        wheel: i32,
    ) -> Result<()> {
        let moved = self.pointer != pointer;
        let mut wheel_target = None;
        self.pointer = pointer;
        let mut buttons = Vec::new();
        let mut hovered = None;
        let mut hit_order = None;
        let mut local = [0i64; 2];
        for (&id, node) in &self.nodes {
            if node.button.is_none() {
                continue;
            }
            let mut root = node;
            let mut key_input = node.key_input;
            let mut wheel_input = node.wheel_input;
            let mut win = id;
            let [mut x, mut y] = node.pos;
            while root.visible
                && root.enabled
                && let Some(parent) = root.parent
            {
                win = parent;
                let Some(p) = self.nodes.get(&parent) else {
                    break;
                };
                root = p;
                key_input &= root.key_input;
                wheel_input &= root.wheel_input;
                x = x.saturating_add(root.pos[0]);
                y = y.saturating_add(root.pos[1]);
            }
            if !root.opened || !root.visible || !root.enabled || !root.queue_enabled {
                continue;
            }
            let [wx, wy] = self.map_pointer(root.size, pointer);
            let px = i64::from(wx) - i64::from(x);
            let py = i64::from(wy) - i64::from(y);
            if !node.hit_transparent
                && (0..node.size[0] as i64).contains(&px)
                && (0..node.size[1] as i64).contains(&py)
            {
                // Siblings under the pointer follow the same priority and
                // attachment order as layers, independently of handle reuse.
                let order = (std::cmp::Reverse(node.priority), node.serial);
                if hit_order.is_none_or(|(parent, last)| parent != node.parent || order > last) {
                    hit_order = Some((node.parent, order));
                    hovered = Some(id);
                    local = [px, py];
                    wheel_target = wheel_input.then_some((win, id));
                }
            }
            if key_input || (!confirm && step == 0) || click {
                buttons.push((win, id));
            }
        }
        if wheel != 0
            && let Some((win, id)) = wheel_target
        {
            let node = self.edit(id)?;
            if let Some((axis, _)) = node.button.as_ref().and_then(|b| b.slider.as_ref()) {
                let pair = &mut node.scroll[*axis];
                let value = pair[0].saturating_add(wheel).clamp(0, pair[1]);
                if value != pair[0] {
                    pair[0] = value;
                    let key = Value::Str(node.name.clone());
                    self.call(
                        win,
                        "QueueCommand",
                        &[key, Value::Int(0), Value::Int(value.into())],
                        0,
                    )?;
                }
            }
        }
        if buttons.is_empty() {
            self.repeat = None;
            self.focus = None;
            self.navigated = false;
            return Ok(());
        }
        if (moved || click) && hovered.is_some() {
            self.focus = hovered;
        }
        let old = buttons.iter().position(|(_, i)| Some(*i) == self.focus);
        if old.is_none() || moved || click {
            self.navigated = false;
        }
        self.navigated |= step != 0;
        let old = old.unwrap_or(0);
        let (win, id) = buttons[(old as i32 + step).rem_euclid(buttons.len() as i32) as usize];
        // A dialogue form also contains toolbar buttons. Its first button
        // must not consume the script's advance key just because it was
        // inserted first. Arrow navigation or a pointer can focus it.
        let page = self.get(id)?.parent;
        let implicit_dialogue_focus = !self.navigated
            && hovered != Some(id)
            && page.is_some()
            && self
                .nodes
                .values()
                .any(|n| n.class == "MessageSprite" && n.parent == page);
        if implicit_dialogue_focus {
            self.focus = None;
            self.repeat = None;
            return Ok(());
        }
        self.focus = Some(id);
        if self
            .repeat
            .is_some_and(|(_, old, mouse, _)| old != id || (mouse && hovered != Some(id)))
        {
            self.repeat = None;
        }
        if confirm || (click && hovered == Some(id)) {
            let key = self.get(id)?.name.clone();
            let mut args = vec![Value::Str(key)];
            if click && hovered == Some(id) {
                let node = self.edit(id)?;
                if let Some((axis, bar)) = node.button.as_ref().and_then(|b| b.slider.as_ref()) {
                    let i = *axis;
                    let knob = bar.rect.context("scroll knob dimensions")?[2 + i] as i64;
                    let travel = (node.size[i] as i64 - knob).max(1);
                    let range = node.scroll[i][1] as i64;
                    let pos =
                        ((local[i] - knob / 2).clamp(0, travel) * range + travel / 2) / travel;
                    node.scroll[i][0] = pos as i32;
                    args.extend([Value::Int(0), Value::Int(pos)]);
                }
            }
            self.call(win, "QueueCommand", &args, 0)?;
            self.repeat = self.get(id)?.repeat.map(|_| (win, id, click, None));
        }
        Ok(())
    }
    pub fn repeat_input(&mut self, now: u64, confirm: bool, pointer: bool) -> Result<()> {
        let Some((win, id, mouse, deadline)) = self.repeat.take() else {
            return Ok(());
        };
        if !(if mouse { pointer } else { confirm }) {
            return Ok(());
        }
        let Some(node) = self.nodes.get(&id) else {
            return Ok(());
        };
        let Some((delay, interval)) = node.repeat else {
            return Ok(());
        };
        let next = deadline.unwrap_or_else(|| now.saturating_add(delay));
        let next = if deadline.is_some() && now >= next {
            let key = node.name.clone();
            self.call(win, "QueueCommand", &[Value::Str(key)], now)?;
            now.saturating_add(interval)
        } else {
            next
        };
        self.repeat = Some((win, id, mouse, Some(next)));
        Ok(())
    }
    pub fn locked(&self) -> bool {
        self.nodes
            .values()
            .any(|n| n.locks > 0 && n.life.strong_count() > 0)
    }
    pub fn command(&mut self, id: u32, remove: bool) -> Result<Option<Command>> {
        let queue = &mut self.edit(id)?.commands;
        if queue.is_empty() {
            return Ok(None);
        }
        Ok(Some(if remove {
            queue.remove(0)
        } else {
            queue[0].clone()
        }))
    }
    pub fn message_style(&mut self, id: u32, style: crate::form::TextStyle) -> Result<()> {
        let n = self.edit(id)?;
        n.style = style;
        if let Some(Paint::Text(_, old)) = &mut n.paint {
            *old = style;
        }
        Ok(())
    }
    pub fn message_view(&mut self, id: u32, rect: Option<[i32; 4]>) -> Result<()> {
        self.edit(id)?.view = rect;
        Ok(())
    }
    pub fn call(
        &mut self,
        id: u32,
        name: &str,
        args: &[Value],
        now: u64,
    ) -> Result<(Value, Effect)> {
        let class = self.class(id)?;
        if class == "Resource" {
            let action = match (name, args) {
                ("LoadSound", [Value::Str(path), rest @ ..]) if rest.len() <= 1 => {
                    if let Some(limit) = rest.first() {
                        limit.integer()?;
                    }
                    Some(Sound::Load(path.clone()))
                }
                ("Play", _) if args.len() <= 2 => Some(Sound::Play(
                    args.first().map(Value::integer).transpose()?.unwrap_or(-1),
                    args.get(1).map(Value::integer).transpose()?.unwrap_or(0) as i32,
                )),
                ("Stop", []) => Some(Sound::Stop),
                ("CancelVolumeEnvelope", []) => Some(Sound::CancelEnvelope),
                ("IsPendingEnvelope", []) => Some(Sound::PendingEnvelope),
                ("Pause", []) => Some(Sound::Pause(true)),
                ("Restart", []) => Some(Sound::Pause(false)),
                ("IsPlaying", []) => Some(Sound::Playing),
                ("SetVolume", [l, r]) => Some(Sound::Volume([l.real()? as f32, r.real()? as f32])),
                ("Release", []) => Some(Sound::Release),
                _ => None,
            };
            if let Some(action) = action {
                if let Sound::Volume(gains) = action {
                    self.set_stereo(id, gains)?;
                }

                let n = self.edit(id)?;
                if matches!(action, Sound::Load(_) | Sound::Release) {
                    n.frames = Default::default();
                    n.paint = None;
                    n.size = [0; 2];
                    n.background = None;
                }
                return Ok((
                    Value::Int(0),
                    Effect::Sound(n.life.upgrade().context("resource expired")?, action),
                ));
            }
        }
        let window = class == "Window";
        let mut effect = Effect::Next;
        let mut value = Value::Int(0);
        match (name, args) {
            ("GetTotalVolume", [key]) if class == "Resource" => {
                let group = key.integer()? as i32;
                value = Value::Real(*self.volumes.get(&group).unwrap_or(&1.0) as f64);
            }
            ("SetTotalVolume", [key, vol]) if class == "Resource" => {
                let group = key.integer()? as i32;
                ensure!(
                    group == i32::MIN || (0..9).contains(&group),
                    "unknown playback group"
                );
                self.volumes.insert(group, vol.real()? as f32);
            }
            ("LoadImage", [Value::Str(path)])
                if matches!(class, "Sprite" | "SuperSprite" | "Resource") =>
            {
                let n = self.edit(id)?;
                n.size = [0; 2];
                n.frames = Default::default();
                n.paint = None;
                effect = Effect::LoadImage(
                    n.life.upgrade().context("image owner expired")?,
                    path.clone(),
                );
            }
            ("Release", []) => {
                let n = self.edit(id)?;
                n.frames = Default::default();
                n.paint = None;
                n.size = [0; 2];
                n.background = None;
                if class == "MessageSprite" {
                    self.messages.call(id, "ClearMessage", &[], now)?;
                }
            }
            ("GetImageInfo" | "GetInfo", []) => {
                let [w, h] = self.get(id)?.size;
                if w == 0 && class == "Resource" {
                    return Ok((Value::Null, Effect::Next));
                }
                value = fields(
                    "ImageInfo",
                    &[
                        ("nFormatType", 1),
                        ("nImageWidth", w),
                        ("nImageHeight", h),
                        ("nBitsPerPixel", if w > 0 { 32 } else { 0 }),
                        (
                            "nFrameCount",
                            if w > 0 {
                                self.get(id)?.frames.count() as i32
                            } else {
                                0
                            },
                        ),
                        ("xHotSpot", self.get(id)?.origin[0]),
                        ("yHotSpot", self.get(id)?.origin[1]),
                        ("nResourceBytes", w.saturating_mul(h).saturating_mul(4)),
                    ],
                );
            }
            _ if class == "Resource" => bail!("unsupported Resource.{name}/{}", args.len()),
            ("Lock", a) if window && a.len() <= 1 => {
                if let Some(t) = a.first() {
                    t.integer()?;
                }
                let n = self.edit(id)?;
                n.locks = n.locks.checked_add(1).context("window lock overflow")?;
            }
            ("Unlock", []) if window => {
                let n = self.edit(id)?;
                n.locks = n.locks.checked_sub(1).context("unbalanced Unlock")?;
            }
            ("IsWindowActive", []) if window => {
                let w = self.get(id)?;
                value = Value::boolean(w.opened && w.visible);
            }
            ("ShowCursor", [v]) if window => self.edit(id)?.cursor_visible = v.truth()?,
            ("IsShowCursor", []) if window => value = Value::boolean(self.get(id)?.cursor_visible),
            ("CallMouseMove", []) if window => {
                self.pointer = [i32::MIN; 2];
            }
            ("CheckButton", [key, checked]) => {
                let checked = checked.truth()?;
                if let Some(child) = self.find_named(id, &key.text()?)? {
                    self.edit(child)?.checked = checked;
                }
            }
            ("IsButtonChecked", [key]) => {
                value = Value::boolean(
                    self.find_named(id, &key.text()?)?
                        .and_then(|i| self.nodes.get(&i))
                        .is_some_and(|n| n.checked),
                )
            }
            ("Enable", [on, rest @ ..]) if rest.len() <= 1 => {
                let on = on.truth()?;
                let key = rest
                    .first()
                    .map(Value::text)
                    .transpose()?
                    .unwrap_or_default();
                if let Some(target) = self.find_named(id, &key)? {
                    self.edit(target)?.enabled = on;
                }
            }
            ("SetScreenPosition", [x, y, z]) => {
                let screen = [x.real()? as f32, y.real()? as f32, z.real()? as f32];
                ensure!(
                    screen.iter().all(|v| v.is_finite() && v.abs() < 1.0e9),
                    "invalid screen position"
                );
                self.edit(id)?.camera.screen = Some(screen);
                self.infer_display(id)?;
            }
            ("SetAlphaImage", [source, range]) => {
                let range = int(range)?;
                let src = self.get(**source.handle()?)?;
                let mask = match &src.paint {
                    Some(Paint::Image(path)) if (1..256).contains(&range) => {
                        Some((path.clone(), range as u16, 0))
                    }
                    _ => None,
                };
                self.edit(id)?.mask = mask;
            }
            ("GetBlendDegree", []) => value = Value::Int(self.get(id)?.degree().into()),
            ("SetBlendDegree", [v]) => self.edit(id)?.set_degree(int(v)?.clamp(0, 256) as u16),
            ("SetBlendingEnvelope", [target]) => {
                self.edit(id)?.target = Some(int(target)?.clamp(0, 256) as u16)
            }
            ("BeginActivation", [duration, rest @ ..]) if rest.len() <= 1 => {
                ensure!(
                    rest.first().map(int).transpose()?.unwrap_or(0) == 0,
                    "unsupported sprite activation mode"
                );
                let n = self.edit(id)?;
                let end = now.saturating_add(duration.integer()?.max(0) as u64);
                ensure!(
                    n.target.is_some()
                        || n.curve.is_some()
                        || n.motion.is_some()
                        || n.rotation.is_some()
                        || n.camera.roll.is_some()
                        || n.blend.is_some()
                        || n.camera.paths.iter().any(Option::is_some),
                    "activation without an envelope"
                );
                let target = n.target.take().unwrap_or(n.degree());
                n.transition = Some((now, end, n.degree(), target));
                n.tick(now);
            }
            ("FlushActivation" | "CancelActivation", []) => {
                let n = self.edit(id)?;
                n.tick(if name == "FlushActivation" {
                    u64::MAX
                } else {
                    now
                });
                n.transition = None;
                n.curve = None;
                n.motion = None;
                n.rotation = None;
                n.camera.roll = None;
                n.blend = None;
                n.camera.paths = [None, None];
                n.target = None;
            }
            ("IsActivation", []) => {
                value = Value::boolean(
                    self.get(id)?
                        .transition
                        .is_some_and(|(_, end, ..)| now < end),
                )
            }
            ("EnableCommandQueue", a) if window && a.len() <= 1 => {
                self.edit(id)?.queue_enabled = a.first().map(int).transpose()?.unwrap_or(-1) != 0;
            }
            ("FlushCommandQueue", a) if window && a.len() <= 2 => {
                let n = self.edit(id)?;
                n.queue_enabled = a.first().map(int).transpose()?.unwrap_or(-1) != 0;
                let threshold = a.get(1).map(int).transpose()?.unwrap_or(10);
                n.commands.retain(|c| c.priority > threshold);
            }
            ("QueueCommand", a) if window && (1..=5).contains(&a.len()) => {
                // Direct calls insert even when automatic event queuing is disabled.
                let id_text = a[0].text()?;
                let field = |i| a.get(i).map(int).transpose().map(|v| v.unwrap_or(0));
                let cmd = Command {
                    id: id_text,
                    notification: field(1)?,
                    parameter: field(2)?,
                    priority: field(3)?,
                };
                let commands = &mut self.edit(id)?.commands;
                if field(4)? != 0
                    && let Some(i) = commands.iter().position(|c| c.id == cmd.id)
                {
                    commands.remove(i);
                }
                ensure!(commands.len() < 4096, "window command limit");
                let i = commands.partition_point(|c| c.priority >= cmd.priority);
                commands.insert(i, cmd);
            }
            ("GetOptionalFuncFlag", []) if window => {
                value = Value::Int(self.get(id)?.options as i64)
            }
            ("SetOptionalFuncFlag", [flags]) if window => {
                self.edit(id)?.options = flags.integer()? as u32
            }
            ("InitWindowPosition", a) if window && a.len() <= 4 => {
                let mut placement = [None; 4];
                for (slot, v) in placement.iter_mut().zip(a) {
                    let n = v.integer()? as i32;
                    *slot = (n != i32::MIN).then_some(n);
                }
                self.edit(id)?.placement = placement;
            }
            ("CreateDisplay", a) if window && a.len() <= 6 => {
                if let Some(title) = a.first() {
                    title.text()?;
                }
                for arg in a.iter().skip(1) {
                    arg.integer()?;
                }
                let n = self.edit(id)?;
                n.size = dimensions(
                    a.get(2).map(int).transpose()?.unwrap_or(640),
                    a.get(3).map(int).transpose()?.unwrap_or(480),
                )?;
                n.name = a.first().map(Value::text).transpose()?.unwrap_or_default();
                n.cooperation = a.get(1).map(int).transpose()?.unwrap_or(0);
                n.implicit_display = a.len() <= 2;
                n.opened = true;
            }
            ("ChangeCooperationLevel", a) if window && a.len() <= 1 => {
                let level = a.first().map(int).transpose()?.unwrap_or(0);
                ensure!(
                    matches!(level, 0 | 1 | 3 | 7),
                    "unknown window cooperation level"
                );
                self.edit(id)?.cooperation = level;
            }
            ("ChangeDisplaySize", a) if window && a.len() <= 4 => {
                for arg in a {
                    arg.integer()?;
                }
                self.edit(id)?.implicit_display = false;
                self.edit(id)?.size = dimensions(
                    a.first().map(int).transpose()?.unwrap_or(640),
                    a.get(1).map(int).transpose()?.unwrap_or(480),
                )?;
            }
            ("GetDisplaySize", []) if window => {
                let [w, h] = self.get(id)?.size;
                value = fields("Size", &[("w", w), ("h", h)]);
            }
            ("CloseDisplay" | "CloseWindow", []) if window => self.edit(id)?.opened = false,
            ("SyncTimePaint", [timeout]) if window => {
                // A positive or infinite wait resumes on the next host tick.
                if int(timeout)? != 0 {
                    effect = Effect::Sleep(0);
                }
            }
            ("AsyncTimePaint", []) if window => {
                let node = self.edit(id)?;
                node.revision = node.revision.wrapping_add(1);
            }
            ("Refresh", []) | ("UpdateRect", [] | [Value::Table(_)] | [Value::Null]) => {
                // Retained host invalidation is at whole-layer granularity.
                let node = self.edit(id)?;
                node.revision = node.revision.wrapping_add(1);
            }
            ("BeginAnimation", args) if args.len() <= 5 => {
                self.edit(id)?.frames.start(args, now)?
            }
            ("EndAnimation", []) => {
                let f = &mut self.edit(id)?.frames;
                f.tick(now);
                f.stop();
            }
            ("IsDuringAnimation", []) => value = Value::boolean(self.edit(id)?.frames.tick(now)),
            ("UpdateWindow", []) if window => effect = Effect::Sleep(0),
            ("CreateSprite", [format, w, h]) => {
                format.integer()?;
                let n = self.edit(id)?;
                n.writable = true;
                n.size = dimensions(int(w)?, int(h)?)?;
                n.frames = Default::default();
                n.paint = None;
            }
            ("SetBackColor", [color, enable]) => {
                let rgb = color.integer()? as u32;
                self.edit(id)?.background = enable.truth()?.then_some([
                    (rgb >> 16) as u8,
                    (rgb >> 8) as u8,
                    rgb as u8,
                    255,
                ]);
            }
            ("AttachImage", [resource, ..])
                if args.len() <= 2 || matches!(args, [_, _, Value::Null]) =>
            {
                let frame = args.get(1).map(int).transpose()?.unwrap_or(-1);
                let src = self.get(**resource.handle()?)?;
                ensure!(
                    matches!(src.paint, Some(Paint::Image(_))),
                    "AttachImage requires a loaded image"
                );
                let (size, paint, origin) = (src.size, src.paint.clone(), src.origin);
                let mut frames = src.frames.clone();
                frames.attach(frame)?;
                self.set_origin(id, origin)?;
                let n = self.edit(id)?;
                n.size = size;
                n.writable = false;
                n.frames = frames;
                n.paint = paint;
            }
            (
                "GetHorzScrollPos" | "SetHorzScrollPos" | "GetVertScrollPos" | "SetVertScrollPos"
                | "GetHorzScrollRange" | "SetHorzScrollRange" | "GetVertScrollRange"
                | "SetVertScrollRange",
                a,
            ) => {
                let setter = name.starts_with("Set");
                let offset = usize::from(setter);
                ensure!((offset..=offset + 1).contains(&a.len()), "scroll arity");
                let key = a
                    .get(offset)
                    .map(Value::text)
                    .transpose()?
                    .unwrap_or_default();
                if let Some(target) = self.find_named(id, &key)? {
                    let axis = usize::from(name.contains("Vert"));
                    let pair = &mut self.edit(target)?.scroll[axis];
                    let i = usize::from(name.ends_with("Range"));
                    if setter {
                        pair[i] = int(&a[0])?.max(0);
                        pair[0] = pair[0].min(pair[1]);
                    } else {
                        value = Value::Int(pair[i].into());
                    }
                }
            }
            ("SetSpriteText", [key, text]) => {
                let text = text.text()?;
                if let Some(child) = self.find_named(id, &key.text()?)? {
                    let n = self.edit(child)?;
                    n.caption = text.clone();
                    if let Some(Paint::Text(s, _)) = &mut n.paint {
                        *s = text;
                    }
                }
            }
            ("GetSpriteText", a) if a.len() <= 1 => {
                let key = a.first().map(Value::text).transpose()?.unwrap_or_default();
                value = Value::Str(if let Some(child) = self.find_named(id, &key)? {
                    self.get(child)?.caption.clone()
                } else {
                    "".into()
                });
            }
            ("SendCommand", [Value::Str(target), Value::Str(xml)]) => {
                let Some(child) = self.find_named(id, target)? else {
                    return Ok((Value::Int(0), Effect::Next));
                };
                let doc = roxmltree::Document::parse_with_options(
                    xml,
                    roxmltree::ParsingOptions {
                        nodes_limit: 128,
                        ..Default::default()
                    },
                )?;
                let command = doc.root_element();
                if command.has_tag_name("input") {
                    let n = self.edit(child)?;
                    if let Some(key) = command.attribute("key") {
                        n.key_input = key == "true";
                    }
                    if let Some(wheel) = command.attribute("wheel") {
                        n.wheel_input = wheel == "true";
                    }
                    return Ok((Value::Int(0), Effect::Next));
                }
                if command.has_tag_name("push_repeat") {
                    let delay = command
                        .attribute("before_repeat")
                        .unwrap_or("0")
                        .parse::<u64>()?;
                    let interval = command
                        .attribute("interval")
                        .unwrap_or("0")
                        .parse::<u64>()?;
                    self.edit(child)?.repeat = (interval > 0).then_some((delay, interval));
                    return Ok((Value::Int(0), Effect::Next));
                }
                ensure!(
                    command.has_tag_name("basic_flag")
                        && command.attributes().all(|a| a.name() == "hit_transparency"),
                    "unsupported sprite command {}",
                    command.tag_name().name()
                );
                self.edit(child)?.hit_transparent =
                    command.attribute("hit_transparency") == Some("true");
            }
            ("AddSprite", [p, child]) => self.attach(id, **child.handle()?, int(p)?)?,
            ("DetachSprite", [child]) => {
                let child = self.edit(**child.handle()?)?;
                if child.parent == Some(id) {
                    child.parent = None
                }
            }
            ("DetachAllSprite", []) => {
                for child in self.nodes.values_mut().filter(|n| n.parent == Some(id)) {
                    child.parent = None
                }
            }
            ("GetParent", []) => {
                if let Some(parent) = self.get(id)?.parent {
                    let n = self.get(parent)?;
                    let obj = n.life.upgrade().context("expired parent")?;
                    value = if n.class == "MessageSprite" {
                        Value::Message(obj)
                    } else {
                        Value::Object(obj)
                    };
                }
            }
            ("SetSpriteID", [key]) => self.edit(id)?.name = key.text()?,
            ("GetSpriteID", []) => value = Value::Str(self.get(id)?.name.clone()),
            ("SetVisible", [v]) => self.edit(id)?.visible = v.truth()?,
            ("IsVisible", []) => value = Value::boolean(self.get(id)?.visible),
            ("MovePosition", [x, y]) => self.edit(id)?.pos = [int(x)?, int(y)?],
            ("GetPosition", []) => {
                let [x, y] = self.get(id)?.pos;
                value = fields("Point", &[("x", x), ("y", y)]);
            }
            ("SetTransparency" | "ChangePriority", [n, ..]) if args.len() <= 2 => {
                let target = if let Some(key) = args.get(1) {
                    let key = key.text()?;
                    int(n)?;
                    let Some(child) = self.find_named(id, &key)? else {
                        return Ok((Value::Int(0), Effect::Next));
                    };
                    child
                } else {
                    id
                };
                let sprite = self.edit(target)?;
                if name == "SetTransparency" {
                    sprite.transparency = int(n)?.clamp(0, 256) as u16
                } else {
                    sprite.priority = int(n)?
                }
            }
            ("GetPriority" | "GetTransparency" | "GetRectangle", a) if a.len() <= 1 => {
                let target = if let Some(key) = a.first() {
                    let Some(child) = self.find_named(id, &key.text()?)? else {
                        let result = if name == "GetRectangle" {
                            fields(
                                "Rect",
                                &[("left", 0), ("top", 0), ("right", -1), ("bottom", -1)],
                            )
                        } else {
                            Value::Int(0)
                        };
                        return Ok((result, Effect::Next));
                    };
                    child
                } else {
                    id
                };
                let sprite = self.get(target)?;
                let [mut x, mut y] = sprite.pos;
                // Call_GetRectangle maps a named child's bounds through
                // every parent up to and including the receiving sprite.
                if name == "GetRectangle" {
                    let mut cursor = target;
                    while cursor != id {
                        cursor = self.get(cursor)?.parent.context("detached sprite")?;
                        let [dx, dy] = self.get(cursor)?.pos;
                        x = x.saturating_add(dx);
                        y = y.saturating_add(dy);
                    }
                }
                let [w, h] = sprite.size;
                value = match name {
                    "GetPriority" => Value::Int(sprite.priority.into()),
                    "GetTransparency" => Value::Int(sprite.transparency.into()),
                    _ => fields(
                        "Rect",
                        &[
                            ("left", x),
                            ("top", y),
                            ("right", x.saturating_add(w - 1)),
                            ("bottom", y.saturating_add(h - 1)),
                        ],
                    ),
                };
            }
            ("SetMessageEffect", params) if class == "MessageSprite" && params.len() <= 5 => {
                let mut effect = [0., 0., 1., 1., 0.];
                for (dst, param) in effect.iter_mut().zip(params) {
                    let f = param.real()? as f32;
                    ensure!(
                        f.is_finite() && f.abs() <= 32768.,
                        "message effect out of bounds"
                    );
                    *dst = f;
                }
                self.edit(id)?.effect = effect;
            }
            ("SetFontBordering", [b]) if class == "MessageSprite" => {
                self.edit(id)?.border = b.truth()?
            }
            ("SetShadowTransparency", [t]) if class == "MessageSprite" => {
                self.edit(id)?.shadow = ((256 - int(t)?.clamp(0, 256)) * 255 / 256) as u8
            }
            ("SetFontFace", [Value::Str(face)]) if class == "MessageSprite" => {
                self.edit(id)?.font = face.clone()
            }
            _ if class == "MessageSprite" => {
                value = self.messages.call(id, name, args, now)?;
                if let ("CreateMessage", [w, h]) = (name, args) {
                    self.edit(id)?.size = [int(w)?, int(h)?];
                }
            }
            _ => bail!("unsupported {class}.{name}/{}", args.len()),
        }
        Ok((value, effect))
    }

    pub fn layers(&mut self, now: u64) -> (Vec<Layer>, bool) {
        let nodes = &mut self.nodes;
        let mut animating = false;
        for (&id, n) in nodes.iter_mut() {
            animating |= n.tick(now);
            animating |= n.frames.tick(now);
            if let Some(b) = &n.button {
                let state = if n.checked {
                    b.checked.as_ref()
                } else if self.focus == Some(id) {
                    b.focus.as_ref()
                } else {
                    None
                };
                n.paint = Some(
                    state
                        .cloned()
                        .map(Paint::Form)
                        .unwrap_or_else(|| b.normal.clone()),
                );
            }
        }
        let pending = self.messages.update(now, |change| match change {
            Change::Show(id, rect, text) => {
                if let Some(n) = nodes.get_mut(&id) {
                    n.size = [rect[2], rect[3]];
                    n.paint = Some(Paint::Text(text.into(), n.style))
                }
            }
            Change::Remove(id) => {
                if let Some(n) = nodes.get_mut(&id) {
                    n.paint = None
                }
            }
        });
        nodes.retain(|_, n| n.life.strong_count() > 0);
        let mut children = BTreeMap::<u32, Vec<(i32, u64, u32)>>::new();
        let mut stack = Vec::new();
        let mut detached = Vec::new();
        for (&id, n) in nodes.iter() {
            if let Some(parent) = n.parent {
                if nodes.get(&parent).is_none() {
                    detached.push(id);
                    continue;
                }
                children
                    .entry(parent)
                    .or_default()
                    .push((n.priority, n.serial, id));
            } else if n.opened || (n.class == "MessageSprite" && !n.attached && n.paint.is_some()) {
                stack.push(id);
            }
        }
        for id in detached {
            nodes.get_mut(&id).unwrap().parent = None;
        }
        stack.reverse();
        let mut layers = Vec::new();
        while let Some(id) = stack.pop() {
            let n = &nodes[&id];
            let mut layer = n.layer(id);
            if n.class == "MessageSprite"
                && let Paint::Text(_, style) = &mut layer.paint
            {
                self.messages.style(id, style, &mut layer.font);
            }
            // A sprite server composites its children before applying its
            // effect. Propagate the nearest rule to each retained image.
            if matches!(layer.paint, Paint::Image(_) | Paint::Form(_)) {
                let mut parent = n.parent;
                while let Some(p) = parent.and_then(|key| nodes.get(&key)) {
                    if layer.shading.is_none() {
                        layer.shading = p.shading;
                    }
                    if layer.mask.is_none() {
                        layer.mask = p.mask.clone();
                    }
                    if layer.color_filter.is_none() {
                        layer.color_filter = p.color_filter;
                    }
                    parent = p.parent;
                }
            } else {
                layer.mask = None;
                layer.shading = None;
                layer.color_filter = None;
            }
            if let Some((false, true, degree)) = layer.shading {
                layer.opacity =
                    (u32::from(layer.opacity) * (65536 - u32::from(degree).pow(2)) / 65536) as u8;
            }
            let [sx, sy, depth, reference] = n.projection;
            let mut point = glam::Vec3::new(n.pos[0] as f32, n.pos[1] as f32, depth);
            if n.draw_flags & 0x40 != 0 {
                point.x /= 65536.;
                point.y /= 65536.;
            }
            let mut zoom = 1.;
            if n.draw_flags & 0x8000 != 0 {
                if let Some(camera) = n
                    .parent
                    .and_then(|parent| nodes.get(&parent))
                    .map(|n| &n.camera)
                    && let Some([cx, cy, focal]) = camera.screen
                {
                    point -= glam::Vec3::new(cx, cy, 0.);
                    let eye = glam::Vec3::from(camera.eye);
                    let target = glam::Vec3::from(camera.target);
                    if (target - eye).cross(glam::Vec3::Y).length_squared() > 1e-9 {
                        let view = glam::Mat4::look_at_lh(eye, target, glam::Vec3::Y);
                        point = glam::Quat::from_rotation_z(-camera.angle)
                            * view.transform_point3(point);
                        layer.rotate -= camera.angle;
                    }
                    if point.z >= 1. {
                        point.x = point.x * focal / point.z + cx;
                        point.y = point.y * focal / point.z + cy;
                    }
                }
                // EGL culls behind-camera and extremely distant projections
                // before converting the point back to fixed-point coordinates.
                if point.z < 1. || point.x.abs() >= 16384. || point.y.abs() >= 16384. {
                    point = glam::Vec3::ZERO;
                }
                zoom = if point.z >= 1. {
                    reference / point.z
                } else {
                    0.
                };
            }
            if n.draw_flags & 0x8040 != 0 {
                layer.rect[0] = point.x.round() as i32;
                layer.rect[1] = point.y.round() as i32;
            }
            layer.scale[0] *= sx * zoom;
            layer.scale[1] *= sy * zoom;
            layer.visible &= layer
                .scale
                .iter()
                .all(|s| s.is_finite() && s.abs() > 1e-6 && s.abs() <= 1024.);
            if layer.visible && n.center != [0; 2] {
                let unit = if n.draw_flags & 0x40 != 0 { 65536. } else { 1. };
                let pivot = glam::Vec2::new(n.center[0] as f32, n.center[1] as f32) / unit;
                let shift =
                    glam::Mat2::from_angle(layer.rotate) * (pivot * glam::Vec2::from(layer.scale));
                for (pos, offset) in layer.rect.iter_mut().zip(shift.to_array()) {
                    *pos = pos.saturating_sub(offset.round() as i32);
                    if pos.unsigned_abs() > 65535 {
                        layer.visible = false;
                        *pos = 0;
                    }
                }
            }
            if !layer.visible {
                layer.scale = [1.; 2];
            }
            if n.class == "MessageSprite"
                && let Paint::Text(text, style) = &layer.paint
            {
                // The shared text layer fades a run as one unit.
                let t = self.messages.fade_ratio(id, now);
                let [x, y, sx, sy, r] = n.effect;
                layer.rect[0] = layer.rect[0].saturating_add((x * t).round() as i32);
                layer.rect[1] = layer.rect[1].saturating_add((y * t).round() as i32);
                layer.scale[0] *= 1. + t * (sx - 1.);
                layer.scale[1] *= 1. + t * (sy - 1.);
                layer.rotate = (r * t).to_radians();
                layer.opacity = (f32::from(layer.opacity) * (1. - t)).round() as u8;
                layer.visible &= !layer.scale.contains(&0.);
                let runs = self.messages.runs(id);
                for (run, &(start, [x, y])) in runs.iter().enumerate() {
                    if start >= text.len() {
                        break;
                    }
                    let end = runs
                        .get(run + 1)
                        .map_or(text.len(), |r| r.0.min(text.len()));
                    let text = if start == 0 && end == text.len() {
                        text.clone()
                    } else {
                        Arc::from(&text[start..end])
                    };
                    let mut layer = layer.clone();
                    // Each additional run owns its fill and five possible outline layers.
                    if run != 0 {
                        layer.id = 8192 + (id * 128 + run as u32) * 6;
                    }
                    layer.rect[0] = layer.rect[0].saturating_add(x);
                    layer.rect[1] = layer.rect[1].saturating_add(y);
                    layer.paint = Paint::Text(text.clone(), *style);
                    let border = if n.border { 255 } else { 0 };
                    for (index, (dx, dy, alpha)) in [
                        (2, 2, n.shadow),
                        (-1, 0, border),
                        (0, -1, border),
                        (1, 0, border),
                        (0, 1, border),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if alpha == 0 {
                            continue;
                        }
                        let mut copy = layer.clone();
                        copy.id = if run == 0 {
                            1024 + id * 5
                        } else {
                            layer.id + 1
                        } + index as u32;
                        copy.rect[0] = copy.rect[0].saturating_add(dx);
                        copy.rect[1] = copy.rect[1].saturating_add(dy);
                        copy.paint = Paint::Text(
                            text.clone(),
                            crate::form::TextStyle {
                                color: [0, 0, 0, alpha],
                                ..*style
                            },
                        );
                        layers.push(copy);
                    }
                    layers.push(layer);
                }
            } else {
                layers.push(layer);
            }
            if let Some((axis, bar)) = n.button.as_ref().and_then(|b| b.slider.as_ref())
                && let Some([_, _, w, h]) = bar.rect
            {
                let i = *axis;
                let [pos, range] = n.scroll[i];
                let mut rect = [0, 0, w, h];
                rect[i] = ((n.size[i] - rect[2 + i]).max(0) as i64 * pos as i64
                    / range.max(1) as i64) as i32;
                layers.push(Layer {
                    band: None,
                    revision: n.revision,
                    color_filter: None,
                    shading: None,
                    mask: None,
                    id: 4096 + id,
                    parent: Some(id),
                    rect,
                    opacity: 255,
                    visible: true,
                    scale: [1.; 2],
                    rotate: 0.,
                    font: "default".into(),
                    window: false,
                    paint: Paint::Form(bar.clone()),
                });
            }
            if let Some(items) = children.get_mut(&id) {
                // EGL draws the highest priority number first (back to front).
                items.sort_unstable_by_key(|&(priority, serial, _)| {
                    (std::cmp::Reverse(priority), serial)
                });
                stack.extend(items.iter().rev().map(|&(_, _, child)| child));
            }
        }
        (layers, pending || animating)
    }
}
