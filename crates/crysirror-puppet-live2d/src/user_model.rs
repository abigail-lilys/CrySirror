// SPDX-License-Identifier: MPL-2.0
//! A Cubism 4 model as `model3.json` describes it (`CubismModelSettingJson`
//! and `CubismUserModel` of the shipped framework): the moc3, textures,
//! physics, pose, expressions, motion groups (with their fade times and the
//! EyeBlink/LipSync parameter groups as motion effect ids), the layout and
//! the default breath set Visual Novel Maker and the Cubism samples use.
use crate::cubism4::Model;
use crate::effects::{Breath, BreathParameter, EyeBlink, Pose};
use crate::framework::FrameworkModel;
use crate::moc3::Moc3;
use crate::motion::{Kind, Motion, MotionManager};
use crate::physics::Physics;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Reads a file of the model by its path relative to `model3.json`.
pub type ReadFile<'a> = dyn FnMut(&str) -> Result<Vec<u8>> + 'a;

pub struct UserModel {
    pub model: FrameworkModel,
    pub textures: Vec<String>,
    /// Motions by `<group>_<index>` (as Visual Novel Maker names them), in
    /// group order.
    pub motions: BTreeMap<String, Arc<Motion>>,
    pub motion_order: Vec<String>,
    pub expressions: BTreeMap<String, Arc<Motion>>,
    pub motion_manager: MotionManager,
    pub expression_manager: MotionManager,
    pub physics: Option<Physics>,
    pub pose: Option<Pose>,
    pub eye_blink: Option<EyeBlink>,
    pub breath: Breath,
    pub eye_blink_ids: Vec<String>,
    pub lip_sync_ids: Vec<String>,
    /// `Layout` of model3.json (CenterX, CenterY, X, Y, Width, Height).
    pub layout: BTreeMap<String, f64>,
}

fn s(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

impl UserModel {
    pub fn load(settings: &[u8], read: &mut ReadFile) -> Result<Self> {
        let root: Value = serde_json::from_slice(settings.strip_prefix(b"\xef\xbb\xbf").unwrap_or(settings)).context("model3.json")?;
        let refs = root.get("FileReferences").context("model3 FileReferences")?;
        let moc = Arc::new(Moc3::parse(&read(s(refs.get("Moc")).context("model3 Moc")?)?)?);
        let mut model = FrameworkModel::new(Model::new(moc)?);
        let textures: Vec<String> = refs.get("Textures").and_then(Value::as_array).map(|t| t.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
        ensure!(textures.len() <= 64, "model3 texture count");
        let group = |name: &str| -> Vec<String> {
            root.get("Groups")
                .and_then(Value::as_array)
                .and_then(|g| g.iter().find(|x| x.get("Name").and_then(Value::as_str) == Some(name)))
                .and_then(|g| g.get("Ids").and_then(Value::as_array))
                .map(|ids| ids.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
                .unwrap_or_default()
        };
        let (eye_blink_ids, lip_sync_ids) = (group("EyeBlink"), group("LipSync"));
        let mut expressions = BTreeMap::new();
        for e in refs.get("Expressions").and_then(Value::as_array).into_iter().flatten() {
            let (Some(name), Some(file)) = (s(e.get("Name")), s(e.get("File"))) else { continue };
            expressions.insert(name.to_owned(), Arc::new(Motion::expression(&read(file)?)?));
        }
        let physics = s(refs.get("Physics")).map(|f| -> Result<Physics> { Physics::parse(&read(f)?) }).transpose()?;
        let pose = s(refs.get("Pose")).map(|f| -> Result<Pose> { Pose::parse(&read(f)?) }).transpose()?;
        let eye_blink = (!eye_blink_ids.is_empty()).then(|| EyeBlink::new(eye_blink_ids.clone(), 0x5eed_1234));
        let breath = Breath::new(
            [("ParamAngleX", 15., 6.5345), ("ParamAngleY", 8., 3.5345), ("ParamAngleZ", 10., 5.5345), ("ParamBodyAngleX", 4., 15.5345), ("ParamBreath", 0.5, 3.2345)]
                .into_iter()
                .map(|(id, peak, cycle)| BreathParameter { id: id.into(), offset: 0., peak, cycle, weight: 0.5 })
                .collect(),
        );
        let layout = root.get("Layout").and_then(Value::as_object).map(|l| l.iter().filter_map(|(k, v)| v.as_f64().map(|v| (k.clone(), v))).collect()).unwrap_or_default();
        model.save_parameters();
        let mut motions = BTreeMap::new();
        let mut motion_order = Vec::new();
        if let Some(groups) = refs.get("Motions").and_then(Value::as_object) {
            for (name, list) in groups {
                for (i, m) in list.as_array().into_iter().flatten().enumerate() {
                    let Some(file) = s(m.get("File")) else { continue };
                    let mut motion = Motion::motion3(&read(file)?)?;
                    if let Some(v) = m.get("FadeInTime").and_then(Value::as_f64).filter(|v| *v >= 0.) {
                        motion.fade_in = v;
                    }
                    if let Some(v) = m.get("FadeOutTime").and_then(Value::as_f64).filter(|v| *v >= 0.) {
                        motion.fade_out = v;
                    }
                    if let Kind::Curves(c) = &mut motion.kind {
                        c.eye_blink_ids = eye_blink_ids.clone();
                        c.lip_sync_ids = lip_sync_ids.clone();
                    }
                    let key = format!("{name}_{i}");
                    motion_order.push(key.clone());
                    motions.insert(key, Arc::new(motion));
                }
            }
        }
        Ok(Self {
            model,
            textures,
            motions,
            motion_order,
            expressions,
            motion_manager: MotionManager::default(),
            expression_manager: MotionManager::default(),
            physics,
            pose,
            eye_blink,
            breath,
            eye_blink_ids,
            lip_sync_ids,
            layout,
        })
    }

    /// One step in the order of the Cubism samples' `LAppModel.update`:
    /// motions (on the saved parameters), eye blink when no motion updated,
    /// expressions, breath, physics, pose, then the model.
    pub fn update(&mut self, dt: f64) {
        self.update_with(dt, |_| {});
    }
    /// [`Self::update`] with `hook` applied after breath, before physics.
    pub fn update_with(&mut self, dt: f64, hook: impl FnOnce(&mut FrameworkModel)) {
        self.update_tracks(dt, std::iter::empty(), std::iter::empty(), hook)
    }

    /// Advance independent tracks once per model step. Absolute tracks write
    /// the persistent pose. Relative contributions stay local to this step.
    pub fn update_tracks<'a>(&mut self, dt:f64,
        absolute:impl IntoIterator<Item=&'a mut MotionManager>,
        relative:impl IntoIterator<Item=&'a mut MotionManager>,
        hook:impl FnOnce(&mut FrameworkModel)){
        self.model.load_parameters();
        let mut updated = !self.motion_manager.finished() && self.motion_manager.update(&mut self.model, dt);
        for m in absolute { updated |= m.update(&mut self.model,dt); }
        self.model.save_parameters();
        for m in relative { updated |= m.update_layer(&mut self.model,dt,true); }
        if !updated && let Some(e) = self.eye_blink.as_mut().filter(|e| e.enabled) {
            e.update(&mut self.model, dt);
        }
        if !self.expression_manager.finished() {
            self.expression_manager.update(&mut self.model, dt);
        }
        self.breath.update(&mut self.model, dt);
        hook(&mut self.model);
        if let Some(p) = &mut self.physics {
            p.evaluate(&mut self.model, dt);
        }
        if let Some(p) = &mut self.pose {
            p.update(&mut self.model, dt);
        }
        self.model.update();
    }
}
