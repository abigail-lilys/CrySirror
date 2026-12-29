//! The functions of the 3D libraries.
use super::super::{
    Answer, Canvas, Desk, HllReturn, Outcome, Page, PageKind, float, int, nothing, solid::unit,
    truth,
};
use super::{
    Kind, Reign,
    actor::{Content, Play, STOPPED},
    effect::{self, Unit},
    format,
    ground::step,
    scene::{Engine, Surface},
};
use anyhow::Result;

/// Settings of one whole number. Those that change nothing here are kept for
/// whoever asks.
const MODES: [&str; 20] = [
    "RenderMode",
    "ShadowMode",
    "BumpMode",
    "VertexBlendMode",
    "FogMode",
    "SpecularMode",
    "LightMapMode",
    "SoftFogEdgeMode",
    "SSAOMode",
    "ShaderPrecisionMode",
    "ShaderDebugMode",
    "DebugInfoMode",
    "HDRMode",
    "BloomMode",
    "GlareMode",
    "TextureResolutionLevel",
    "TextureFilterMode",
    "UsePower2Texture",
    "ShadowMapResolutionLevel",
    "FogType",
];
const NUMBERS: [&str; 11] = [
    "FogNear",
    "FogFar",
    "LSBetaR",
    "LSBetaM",
    "LSG",
    "LSDistance",
    "PostEffectFilterY",
    "PostEffectFilterCb",
    "PostEffectFilterCr",
    "EdgeLength",
    "EdgeReductionRate",
];
const COLORS: [&str; 5] = [
    "FogColor",
    "LSLightColor",
    "LSSunColor",
    "GlobalAmbient",
    "EdgeColor",
];
const WAYS: [&str; 2] = ["LSLightDir", "ShadowMapLightDir"];

fn vector(desk: &Desk<'_>, from: usize) -> Result<[f32; 3]> {
    Ok([desk.real(from)?, desk.real(from + 1)?, desk.real(from + 2)?])
}
/// A place of the script, whose z grows away from the viewer.
fn place(desk: &Desk<'_>, from: usize) -> Result<[f32; 3]> {
    Ok(back(vector(desk, from)?))
}
fn back([x, y, z]: [f32; 3]) -> [f32; 3] {
    [x, y, -z]
}
fn set_floats(desk: &mut Desk<'_>, from: usize, values: &[f32]) -> Result<()> {
    for (i, value) in values.iter().enumerate() {
        desk.set(from + i, value.to_bits() as i32)?;
    }
    Ok(())
}
fn set_word(desk: &mut Desk<'_>, i: usize, word: &str) -> Result<()> {
    let bytes = desk.code_page().encode(word).unwrap_or_default();
    desk.set_text(i, bytes)
}
/// Gives a way to a script: its x, y and z in an array each.
fn set_way(desk: &mut Desk<'_>, from: usize, way: Option<&Vec<[f32; 3]>>) -> Result<()> {
    for axis in 0..3 {
        let values = way
            .into_iter()
            .flatten()
            .map(|at| back(*at)[axis].to_bits() as i32)
            .collect::<Vec<_>>();
        let slot = desk.page(from + axis)?;
        let kind = PageKind::Array {
            kind: 15,
            structure: -1,
            rank: 1,
        };
        desk.machine
            .heap
            .set_page(slot, (!values.is_empty()).then_some(Page { kind, values }))?;
    }
    Ok(())
}
fn answer_text(desk: &mut Desk<'_>, i: usize, word: Option<&str>) -> Answer {
    set_word(desk, i, word.unwrap_or(""))?;
    nothing()
}

impl Reign {
    pub(super) fn function(
        &mut self,
        kind: Kind,
        name: &str,
        desk: &mut Desk<'_>,
    ) -> Outcome<Option<HllReturn>> {
        match name {
            "Update" => return self.update(desk),
            "CreatePlugin" => {
                let number = self.create(desk, kind)?;
                return int(number);
            }
            "SetMagSpeed" => {
                let speed = desk.int(0)?;
                self.engines
                    .iter_mut()
                    .flatten()
                    .for_each(|e| e.speed = speed);
                return nothing();
            }
            "SetOptionAntiAliasing" | "SetOptionWaitVSync" => {
                self.options[usize::from(name.ends_with("VSync"))] = desk.int(0)?;
                return truth(true);
            }
            "GetOptionAntiAliasing" | "GetOptionWaitVSync" => {
                return int(self.options[usize::from(name.ends_with("VSync"))]);
            }
            "GetVertexShaderVersion" | "GetPixelShaderVersion" => return int(30),
            "GetNumofPlugin" => return int(self.engines.iter().flatten().count() as i32),
            _ => {}
        }
        let number = desk.int(0)?;
        if name == "IsExistPlugin" {
            return truth(self.engine(number).is_some());
        }
        let Some(slot) = usize::try_from(number)
            .ok()
            .and_then(|n| self.engines.get_mut(n))
            .filter(|e| e.is_some())
        else {
            return truth(false);
        };
        if name == "ReleasePlugin" {
            *slot = None;
            return truth(true);
        }
        let Some(engine) = slot else {
            return truth(false);
        };
        if !["Get", "Is", "Calc", "Find", "Trans", "Optimize"]
            .iter()
            .any(|start| name.starts_with(start))
        {
            (engine.stale, engine.touched) = (true, true);
        }
        if let Some(done) = engine.settings(name, desk)? {
            return Ok(Some(done));
        }
        if name.starts_with("GetEffect") {
            return engine.effect(name, desk);
        }
        if name != "GetNumofInstance" && name.contains("Instance") || name.contains("CameraQuake") {
            return engine.instance(name, desk);
        }
        engine.whole(name, desk)
    }
}
/// Shows or hides a sprite.
fn show(desk: &mut Desk<'_>, sprite: i32, shown: bool) -> Result<()> {
    if desk.has_sprite(sprite) {
        if let Some(sprites) = desk.bridge.sact.as_mut().and_then(|s| s.sprites.as_mut()) {
            sprites.update(desk.owner, sprite, desk.host, |s| {
                s.visible = shown;
                Ok(())
            })?;
        }
    }
    Ok(())
}
impl Engine {
    /// The many settings that are only set and read.
    fn settings(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let (sets, key) = match (name.strip_prefix("Set"), name.strip_prefix("Get")) {
            (Some(key), _) => (true, key),
            (_, Some(key)) => (false, key),
            _ => return Ok(None),
        };
        if MODES.contains(&key) {
            if !sets {
                return int(self.mode(key));
            }
            let value = desk.int(1)?;
            if key == "FogType"
                && !(0..if self.kind == Kind::Reign { 3 } else { 2 }).contains(&value)
            {
                log::warn!("System4 3D: haze of kind {value} is not known");
                return truth(false);
            }
            self.modes.insert(key.to_owned(), value);
            return truth(true);
        }
        if NUMBERS.contains(&key) {
            if !sets {
                return float(self.level(key)[0]);
            }
            self.levels.insert(key.to_owned(), [desk.real(1)?, 0., 0.]);
            return truth(true);
        }
        let way = WAYS.contains(&key);
        if way || COLORS.contains(&key) {
            if sets {
                let value = vector(desk, 1)?;
                self.levels
                    .insert(key.to_owned(), if way { unit(back(value)) } else { value });
            } else {
                let value = self.level(key);
                set_floats(desk, 1, &if way { back(value) } else { value })?;
            }
            return truth(true);
        }
        Ok(None)
    }
    /// Functions for the scene as a whole.
    fn whole(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "BindPlugin" => {
                let sprite = desk.int(1)?;
                let size = desk
                    .bridge
                    .sact
                    .as_ref()
                    .and_then(|s| s.sprites.as_ref())
                    .and_then(|s| s.get(sprite))
                    .map(|s| s.size);
                let Some(size) = size else {
                    return truth(false);
                };
                (self.surface, self.size) = (Surface::Sprite(sprite), size);
                truth(true)
            }
            "UnbindPlugin" => truth(std::mem::take(&mut self.surface) != Surface::None),
            "BuildModel" => {
                self.go(desk.int(1)?.max(0) as f32);
                truth(true)
            }
            "Suspend" | "Resume" => {
                self.suspended = name == "Suspend";
                if let (Surface::Sprite(sprite), true) = (self.surface, self.kind != Kind::Seal) {
                    show(desk, sprite, !self.suspended)?;
                }
                truth(true)
            }
            "IsSuspend" => truth(self.suspended),
            "GetNumofInstance" => int(self.actors.iter().flatten().count() as i32),
            "SetCameraPos" => {
                self.camera.at = place(desk, 1)?;
                truth(true)
            }
            "SetCameraAngle" | "SetCameraAngleP" | "SetCameraAngleB" => {
                self.camera.turn[angle(name)] = desk.real(1)?;
                truth(true)
            }
            "GetCameraPos" => {
                set_floats(desk, 1, &back(self.camera.at))?;
                truth(true)
            }
            "GetCameraAngle" | "GetCameraAngleP" | "GetCameraAngleB" => {
                set_floats(desk, 1, &[self.camera.turn[angle(name)]])?;
                truth(true)
            }
            "GetCameraZVector" => {
                set_floats(desk, 1, &back(self.camera.front()))?;
                truth(true)
            }
            "SetViewport" => {
                let [x, y, w, h] = desk.ints(1)?;
                if self.surface == Surface::None || w <= 0 || h <= 0 || w > 8192 || h > 8192 {
                    log::warn!("System4 3D: no place for a picture of {w} by {h}");
                    return truth(false);
                }
                let size = [w as u32, h as u32];
                if let Surface::Sprite(sprite) = self.surface {
                    desk.set_picture(sprite, Canvas::new(size, [0, 0, 0, 255])?)?;
                    if let Some(sprites) =
                        desk.bridge.sact.as_mut().and_then(|s| s.sprites.as_mut())
                    {
                        sprites.update(desk.owner, sprite, desk.host, |s| {
                            s.position = [x, y];
                            Ok(())
                        })?;
                    }
                }
                self.size = size;
                truth(true)
            }
            "SetProjection" => {
                let mut lens = [0.; 5];
                for (i, n) in lens.iter_mut().enumerate() {
                    *n = desk.real(i + 1)?;
                }
                self.lens = lens;
                truth(true)
            }
            "SetDrawOption" => match self.options.get_mut(desk.int(1)? as usize) {
                Some(option) => {
                    *option = desk.int(2)?;
                    truth(true)
                }
                None => truth(false),
            },
            "GetDrawOption" => int(self
                .options
                .get(desk.int(1)? as usize)
                .copied()
                .unwrap_or(0)),
            "SetShadowBias" => {
                // The later shadow maps are for shadows of another kind.
                if desk.int(1)? != 0 {
                    return truth(false);
                }
                self.levels
                    .insert("ShadowBias".into(), [desk.real(2)?, 0., 0.]);
                truth(true)
            }
            "GetBackCGName" => {
                let name = self
                    .backs
                    .get(&desk.int(1)?)
                    .map(|b| b.name.clone())
                    .unwrap_or_default();
                desk.set_text(2, name)?;
                truth(true)
            }
            _ if name.starts_with("GetBackCG") => {
                let back = self.backs.get(&desk.int(1)?).cloned().unwrap_or_default();
                match &name[9..] {
                    "Num" => int(back.number),
                    "BlendRate" => float(back.rate),
                    "DestPosX" => float(back.at[0]),
                    "DestPosY" => float(back.at[1]),
                    "Mag" => float(back.size),
                    "Show" => truth(back.shown),
                    _ => Ok(None),
                }
            }
            "SetBackCGName" | "SetBackCGNum" => {
                let slot = desk.int(1)?;
                if !(0..16).contains(&slot) {
                    return truth(false);
                }
                let (number, name) = if name.ends_with("Num") {
                    (desk.int(2)?, Vec::new())
                } else {
                    (0, desk.text(2)?)
                };
                truth(self.load_back(desk, slot, number, &name)?)
            }
            "SetBackCGBlendRate" | "SetBackCGDestPos" | "SetBackCGMag" | "SetBackCGShow" => {
                let slot = desk.int(1)?;
                if !(0..16).contains(&slot) {
                    return truth(false);
                }
                let value = desk.real(2)?;
                let y = if name.ends_with("Pos") {
                    desk.real(3)?
                } else {
                    0.
                };
                let back = self.backs.entry(slot).or_default();
                match &name[9..] {
                    "BlendRate" => back.rate = value,
                    "Mag" => back.size = value,
                    "Show" => back.shown = value != 0.,
                    _ => back.at = [value, y],
                }
                truth(true)
            }
            "ResetLightParam" => {
                self.lights = format::FIRST_LIGHTS.to_vec();
                truth(true)
            }
            "SetLightParam" => match self.lights.get_mut(desk.int(1)? as usize) {
                Some(light) => {
                    *light = desk.real(2)?;
                    truth(true)
                }
                None => truth(false),
            },
            "GetLightParam" => float(
                self.lights
                    .get(desk.int(1)? as usize)
                    .copied()
                    .unwrap_or(0.),
            ),
            "TransformPosToViewPos" => {
                let Some(at) = self.on_screen(place(desk, 1)?) else {
                    return truth(false);
                };
                desk.set(4, at[0])?;
                desk.set(5, at[1])?;
                truth(true)
            }
            "Calc2DDetectionHeight" => {
                let at = [desk.real(1)?, -desk.real(2)?];
                let height = self.stands([at[0], at[1]]).unwrap_or(0.);
                set_floats(desk, 3, &[height])?;
                truth(true)
            }
            "Calc2DDetection" => {
                let (from, to, room) = (place(desk, 1)?, place(desk, 4)?, desk.real(7)?);
                let grounds = self.grounds();
                let flat = grounds
                    .iter()
                    .map(|(g, at)| (*g, [at[0], at[2]]))
                    .collect::<Vec<_>>();
                let at = match step(&flat, [from[0], from[2]], [to[0], to[2]], room) {
                    Some([x, z]) => [x, self.stands([x, z]).unwrap_or(0.), z],
                    None => from,
                };
                set_floats(desk, 8, &back(at))?;
                truth(true)
            }
            "Calc2DDetectionIntersectEyeVector" => {
                let at = desk.ints::<2>(1)?;
                let inside = (0..2).all(|i| (0..self.size[i] as i32).contains(&at[i]));
                let (eye, way) = self.sight(at);
                let hits = self.grounds().into_iter().filter_map(|(ground, at)| {
                    let own = std::array::from_fn(|i| eye[i] - at[i]);
                    let hit = ground.hit(own, way)?;
                    let far = (0..3).map(|i| (hit[i] - own[i]).powi(2)).sum::<f32>();
                    Some((far, std::array::from_fn(|i| hit[i] + at[i])))
                });
                let hit: Option<(f32, [f32; 3])> =
                    hits.min_by(|a, b| a.0.total_cmp(&b.0)).filter(|_| inside);
                if let Some((_, at)) = hit {
                    set_floats(desk, 3, &back(at))?;
                }
                truth(hit.is_some())
            }
            "FindPath" => {
                let (from, to) = (place(desk, 1)?, place(desk, 4)?);
                let grounds = self
                    .grounds()
                    .into_iter()
                    .filter(|(g, _)| !g.loose)
                    .collect::<Vec<_>>();
                let whole = super::ground::Ground::merged(&grounds);
                let way = whole
                    .way(from, to, &self.matrix())
                    .map(|way| whole.straighten(&way));
                let found = way.is_some();
                self.way = way;
                truth(found)
            }
            "GetPathLine" | "GetOptimizedPathLine" => {
                set_way(desk, 1, self.way.as_ref())?;
                truth(true)
            }
            // What the original asks of a graphics card or a loader beside the game.
            "SetShadowMapType" | "SetShadowMapLightLookPos" | "SetShadowBox" => truth(true),
            "IsLoading" | "IsThreadLoadingMode" => truth(false),
            "LoadLightScatteringSetting"
            | "SetGlareBrightnessParam"
            | "SetSSAOParam"
            | "SetThreadLoadingMode"
            | "SetDrawDOF"
            | "SetDOF_L"
            | "SetDOF_F"
            | "SetDOF_f"
            | "GetDrawDOF"
            | "GetDOF_L"
            | "GetDOF_F"
            | "GetDOF_f"
            | "SetShadowRate" => left_out(name),
            "CalcIntersectEyeVec" | "CalcPathFinderIntersectEyeVec" => self.instance(name, desk),
            _ => Ok(None),
        }
    }
    /// The highest floor at a place.
    fn stands(&self, at: [f32; 2]) -> Option<f32> {
        let heights = self
            .grounds()
            .into_iter()
            .filter_map(|(g, from)| Some(g.height([at[0] - from[0], at[1] - from[2]])? + from[1]));
        heights.reduce(f32::max)
    }

    /// Functions for one actor.
    fn instance(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if name == "CreateInstance" {
            return int(self.create() as i32);
        }
        let number = desk.int(1)?;
        let kind = self.kind;
        let Some(actor) = self.actor_mut(number) else {
            return truth(false);
        };
        // Whatever sets, reads or loads the motion or the one that is mixed in.
        let next = usize::from(name.contains("NextMotion"));
        let on = || desk.flag(2);
        let done = match name {
            "ReleaseInstance" => {
                self.actors[number as usize] = None;
                self.ways.remove(&(number as usize));
                true
            }
            "LoadInstance" => {
                let name = desk.text(2)?;
                self.load(desk, number, &name)?
            }
            "LoadInstanceMotion" | "LoadInstanceNextMotion" => {
                let name = desk.text(2)?;
                self.load_motion(desk, number, &name, next)?
            }
            "SetInstanceType" => actor.set_kind(desk.int(2)?, kind),
            "SetInstancePos" => put(&mut actor.at, place(desk, 2)?),
            "SetInstanceVector" => put(&mut actor.way, unit(place(desk, 2)?)),
            "SetInstanceAngle" => put(&mut actor.turn[1], -desk.real(2)?),
            "SetInstanceAngleP" | "SetInstanceAngleB" => {
                put(&mut actor.turn[angle(name)], desk.real(2)?)
            }
            "GetInstancePos" => return floats(desk, &back(actor.at)),
            "GetInstanceAngle" => return floats(desk, &[-actor.turn[1]]),
            "GetInstanceAngleP" | "GetInstanceAngleB" => {
                return floats(desk, &[actor.turn[angle(name)]]);
            }
            "GetInstanceDiffuse" => return floats(desk, &actor.diffuse),
            "GetInstanceAmbient" => return floats(desk, &actor.ambient),
            "GetInstanceAlpha" => return floats(desk, &[actor.alpha]),
            "GetInstanceGrayscaleRate" => return floats(desk, &[actor.gray]),
            "SetInstanceScaleX" | "SetInstanceScaleY" | "SetInstanceScaleZ" => {
                put(&mut actor.size[axis(name)], desk.real(2)?)
            }
            "GetInstanceScaleX" | "GetInstanceScaleY" | "GetInstanceScaleZ" => {
                return float(actor.size[axis(name)]);
            }
            "SetInstanceVertexPos" | "SetInstanceVertexUV" => {
                // Scripts count round the picture, in another order.
                let Some(corner) = [0, 2, 1, 3].get(desk.int(2)? as usize) else {
                    return truth(false);
                };
                let corner = &mut actor.corners[*corner];
                if name.ends_with("UV") {
                    corner.1 = [desk.real(3)?, desk.real(4)?];
                } else {
                    corner.0 = vector(desk, 3)?;
                }
                true
            }
            "SetInstanceDiffuse" => put(&mut actor.diffuse, vector(desk, 2)?),
            "SetInstanceGlobeDiffuse" => put(&mut actor.globe, vector(desk, 2)?),
            "SetInstanceAmbient" => put(&mut actor.ambient, vector(desk, 2)?),
            "SetInstanceAlpha" => put(&mut actor.alpha, desk.real(2)?),
            "SetInstanceGrayscaleRate" => put(&mut actor.gray, desk.real(2)?),
            "SetInstanceDraw" => put(&mut actor.shown, on()?),
            "SetInstanceDrawShadow" => put(&mut actor.shaded, on()?),
            "SetInstanceDrawMakeShadow" => put(&mut actor.casts, on()?),
            "SetInstanceDrawBump" => put(&mut actor.bumps, on()?),
            "SetInstanceUseMagSpeed" => put(&mut actor.fast, on()?),
            "GetInstanceDraw" => actor.shown,
            "GetInstanceDrawShadow" => actor.shaded,
            "GetInstanceDrawMakeShadow" => actor.casts,
            "GetInstanceDrawBump" => actor.bumps,
            "IsInstanceUseMagSpeed" => actor.fast,
            "SetInstanceDrawBackShadow" => {
                if on()? {
                    return left_out(name);
                }
                true
            }
            "GetInstanceDrawType" => return int(actor.adds.into()),
            "SetInstanceDrawType" => match desk.int(2)? {
                n @ 0..=1 => put(&mut actor.adds, n == 1),
                _ => false,
            },
            "SetInstanceDrawParam" | "GetInstanceDrawParam" => {
                if desk.int(2)? != if kind == Kind::Seal { 2 } else { 0 } {
                    return left_out(name);
                }
                if name.starts_with('S') {
                    actor.edge = desk.flag(3)?;
                } else {
                    let edge = actor.edge.into();
                    desk.set(3, edge)?;
                }
                true
            }
            "SetInstanceMeshShow" => {
                let mesh = desk.text(2)?;
                let there = actor
                    .model()
                    .is_some_and(|m| m.parts.iter().any(|p| p.name == mesh));
                actor.hidden.retain(|m| *m != mesh);
                if there && !desk.flag(3)? {
                    actor.hidden.push(mesh);
                }
                there
            }

            "GetInstanceMotionState" => return int(actor.plays[0].map_or(STOPPED, |p| p.state)),
            "GetInstanceMotionFrame" => return float(actor.plays[0].map_or(0., |p| p.frame)),
            "SetInstanceMotionState" | "SetInstanceNextMotionState" => {
                let state = desk.int(2)?;
                actor.plays[next]
                    .as_mut()
                    .is_some_and(|p| (0..3).contains(&state) && put(&mut p.state, state))
            }
            "SetInstanceMotionFrame" | "SetInstanceNextMotionFrame" => {
                let frame = desk.real(2)?.max(0.);
                actor.plays[next]
                    .as_mut()
                    .is_some_and(|p| put(&mut p.frame, frame))
            }
            "SetInstanceMotionFrameRange"
            | "SetInstanceNextMotionFrameRange"
            | "SetInstanceMotionLoopFrameRange"
            | "SetInstanceNextMotionLoopFrameRange" => {
                let range = [desk.real(2)?, desk.real(3)?];
                let what = actor.kind;
                let Some(play): Option<&mut Play> = actor.plays[next].as_mut() else {
                    return truth(false);
                };
                if name.contains("Loop") {
                    play.round = range
                } else {
                    play.range = range
                }
                let numbered = what == super::actor::PICTURE && kind != Kind::Seal;
                !numbered || self.load_numbers(desk, range)?
            }
            "SetInstanceMotionBlendRate" => put(&mut actor.mix, desk.real(2)?),
            "SetInstanceMotionBlend" => put(&mut actor.mixes, on()?),
            "IsInstanceMotionBlend" => actor.mixes,
            "SwapInstanceMotion" => {
                actor.motions.swap(0, 1);
                actor.plays.swap(0, 1);
                actor.stock.motions.swap(0, 1);
                true
            }
            "FreeInstanceNextMotion" => {
                (actor.motions[1], actor.stock.motions[1]) = (None, None);
                actor.plays[1].take().is_some()
            }
            "IsExistInstanceData" | "IsExistInstanceMotion" => {
                let wanted = desk.unicode(2)?;
                let path = if name.ends_with("Motion") {
                    let Some(model) = actor.model() else {
                        return truth(false);
                    };
                    format!("{}\\{wanted}.MOT", model.path)
                } else {
                    let own =
                        |end: &str| format!("{wanted}\\{}{end}", super::model::own_name(&wanted));
                    match actor.kind {
                        super::actor::STILL | super::actor::MOVING => own(".POL"),
                        super::actor::EFFECT => own(".3de"),
                        _ => wanted,
                    }
                };
                self.open(desk)?
                    .as_ref()
                    .as_ref()
                    .is_some_and(|a| a.has(&path))
            }

            "GetInstanceColumnPos" => return floats(desk, &back(actor.column_at)),
            "GetInstanceColumnHeight" => return float(actor.column[0]),
            "GetInstanceColumnRadius" => return float(actor.column[1]),
            "GetInstanceColumnAngle" => return float(actor.column[2]),
            "SetInstanceColumnPos" => put(&mut actor.column_at, place(desk, 2)?),
            "SetInstanceColumnHeight" => put(&mut actor.column[0], desk.real(2)?),
            "SetInstanceColumnRadius" => put(&mut actor.column[1], desk.real(2)?),
            "SetInstanceColumnAngle" => put(&mut actor.column[2], desk.real(2)?),
            "SetInstanceTarget" => {
                let target = desk.int(3)?;
                actor
                    .targets
                    .get_mut(desk.int(2)? as usize)
                    .is_some_and(|t| put(t, target))
            }
            "GetInstanceTarget" => {
                return int(actor
                    .targets
                    .get(desk.int(2)? as usize)
                    .copied()
                    .unwrap_or(-1));
            }
            "GetInstanceFPS" => return float(actor.pace),
            "SetInstanceFPS" => put(&mut actor.pace, desk.real(2)?),
            "GetInstanceBoneIndex" => {
                return int(actor.bone(&desk.text(2)?).map_or(-1, |n| n as i32));
            }
            "GetInstanceNumofBone" => {
                return int(actor.model().map_or(0, |m| m.bones.len() as i32));
            }
            "TransInstanceLocalPosToWorldPosByBone" => {
                let at = usize::try_from(desk.int(2)?)
                    .ok()
                    .zip(Some(place(desk, 3)?));
                let Some(at) = at.and_then(|(bone, offset)| actor.at_bone(bone, offset)) else {
                    return truth(false);
                };
                set_floats(desk, 6, &back(at))?;
                true
            }
            "CalcInstanceHeightDetection" => {
                let (x, z) = (desk.real(2)?, -desk.real(3)?);
                let height = actor.model().and_then(|model| {
                    // Beside the floor its nearest edge counts.
                    let near = || {
                        let four = [[x - 0.5, z], [x + 0.5, z], [x, z - 0.5], [x, z + 0.5]];
                        let heights = four
                            .into_iter()
                            .filter_map(|at| model.height(at))
                            .collect::<Vec<_>>();
                        (!heights.is_empty())
                            .then(|| heights.iter().sum::<f32>() / heights.len() as f32)
                    };
                    model.height([x, z]).or_else(near)
                });
                return float(height.unwrap_or(0.));
            }
            "CalcInstance2DDetectionHeight" => {
                let at = [desk.real(2)?, -desk.real(3)?];
                let ground = actor.model().and_then(|m| m.ground.as_ref());
                return float(ground.and_then(|g| g.height(at)).unwrap_or(0.));
            }
            "CalcInstance2DDetection" => {
                let (from, to, room) = (place(desk, 2)?, place(desk, 5)?, desk.real(11)?);
                let ground = actor.model().and_then(|m| m.ground.clone());
                let at = ground.and_then(|g| {
                    let [x, z] = step(&[(&g, [0.; 2])], [from[0], from[2]], [to[0], to[2]], room)?;
                    Some([x, g.height([x, z])?, z])
                });
                if let Some(at) = at {
                    set_floats(desk, 8, &back(at))?;
                }
                at.is_some()
            }
            "CalcIntersectEyeVec" | "CalcPathFinderIntersectEyeVec" => {
                let ground = actor.model().and_then(|m| m.ground.clone());
                let (eye, way) = self.sight(desk.ints(2)?);
                let at = ground.and_then(|g| g.hit(eye, way));
                if let Some(at) = at {
                    set_floats(desk, 4, &back(at))?;
                }
                at.is_some()
            }
            "FindInstancePath" => {
                let ground = actor.model().and_then(|m| m.ground.clone());
                let way = ground
                    .and_then(|g| {
                        Some(g.way(place(desk, 2).ok()?, place(desk, 5).ok()?, &self.matrix()))
                    })
                    .flatten();
                let found = way.is_some();
                match way {
                    Some(way) => _ = self.ways.insert(number as usize, way),
                    None => _ = self.ways.remove(&(number as usize)),
                }
                found
            }
            "OptimizeInstancePathLine" => {
                let ground = actor.model().and_then(|m| m.ground.clone());
                match (ground, self.ways.get_mut(&(number as usize))) {
                    (Some(ground), Some(way)) => {
                        *way = ground.straighten(way);
                        true
                    }
                    _ => false,
                }
            }
            "GetInstancePathLine" => {
                let way = self.ways.get(&(number as usize));
                if way.is_some() {
                    set_way(desk, 2, way)?;
                }
                way.is_some()
            }
            "GetInstanceShadowVolumeBoneRadius" => return float(actor.room),
            "SetInstanceShadowVolumeBoneRadius" => put(&mut actor.room, desk.real(2)?),
            "GetInstanceDebugDrawShadowVolume" => actor.debug,
            "SetInstanceDebugDrawShadowVolume" => put(&mut actor.debug, on()?),
            "GetCameraQuakeEffectFlag" => {
                matches!(&actor.stock.content, Content::Effect(e) if e.shakes)
            }
            "SetCameraQuakeEffectFlag" => {
                actor.shakes = on()?;
                match &mut actor.stock.content {
                    Content::Effect(effect) => put(&mut effect.shakes, actor.shakes),
                    _ => false,
                }
            }
            "LoadInstanceLightParam" | "StoreInstanceLightParam" => {
                let Some(own) = &mut actor.lights else {
                    return truth(false);
                };
                if name.starts_with('L') {
                    let own = number as usize;
                    let lights = self.lights.clone();
                    self.actors[own]
                        .iter_mut()
                        .for_each(|a| a.lights = Some(lights.clone()));
                } else {
                    self.lights = own.clone();
                }
                true
            }
            "SetInstanceMotionBlendPutTime"
            | "SetInstanceSoftFogEdgeLength"
            | "SetInstanceSpecularReflectRate"
            | "SetInstanceFresnelReflectRate"
            | "SetInstanceCircleShadowRadius" => return left_out(name),
            _ => return Ok(None),
        };
        truth(done)
    }

    /// What the older effects are made of.
    fn effect(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let Some(actor) = self.actor(desk.int(1)?) else {
            return truth(false);
        };
        let effect = if let Content::Effect(effect) = &actor.stock.content {
            Some(effect)
        } else {
            None
        };
        match name {
            "GetEffectFrameRange" => {
                let (Some(_), Some(play)) = (effect, actor.plays[0]) else {
                    return truth(false);
                };
                desk.set(2, play.range[0] as i32)?;
                desk.set(3, play.range[1] as i32)?;
                return truth(true);
            }
            "GetEffectNumofObject" => {
                return int(effect.map_or(0, |e| e.recipe.pieces.len() as i32));
            }
            _ => {}
        }
        let index = desk.int(2)?;
        let piece = effect.and_then(|e| e.recipe.pieces.get(usize::try_from(index).ok()?));
        let what = name
            .strip_prefix("GetEffectNumofObject")
            .or(name.strip_prefix("GetEffectObject"))
            .unwrap_or("");
        let Some(piece): Option<&effect::Piece> = piece else {
            // Nothing is known of an object that is not there.
            return if what.ends_with("Name")
                || what == "Texture" && name.contains("GetEffectObject")
            {
                answer_text(desk, desk.count() - 1, None)
            } else {
                truth(false)
            };
        };
        let fields = &piece.fields;
        let number = |key: &str| fields.number(key, 0.);
        let list = match what {
            "Size2" => "サイズ2",
            "SizeX" => "サイズＸ",
            "SizeY" => "サイズＹ",
            "SizeType" => "サイズタイプ",
            "SizeXType" => "サイズＸタイプ",
            "SizeYType" => "サイズＹタイプ",
            "Damage" => "ダメージ",
            _ => "",
        };
        if name.starts_with("GetEffectNumof") {
            return match what {
                "Pos" => int(2),
                "PosUnit" => int(3),
                "Texture" => int(fields.quoted("テクスチャ").len() as i32),
                "Particle" => int(piece.count as i32),
                _ if !list.is_empty() => int(fields.numbers(list).len() as i32),
                _ => Ok(None),
            };
        }
        if !list.is_empty() {
            let value = usize::try_from(desk.int(3)?)
                .ok()
                .and_then(|n| fields.numbers(list).get(n).copied());
            if what == "Damage" {
                return int(value.unwrap_or(0.) as i32);
            }
            let Some(value) = value else {
                return truth(false);
            };
            desk.set(
                4,
                if what.ends_with("Type") {
                    value as i32
                } else {
                    value.to_bits() as i32
                },
            )?;
            return truth(true);
        }
        let axis = ["X", "Y", "Z"]
            .iter()
            .position(|a| what.starts_with(a))
            .unwrap_or(0);
        let axis = ["Ｘ", "Ｙ", "Ｚ"][axis];
        match what {
            "Type" => int(piece.kind as i32),
            "MoveType" => int(piece.moves as i32),
            "UpVecType" => int(piece.up as i32),
            "MoveCurve" => float(number("移動カーブ")),
            "Frame" => {
                desk.set(3, piece.frames[0] as i32)?;
                desk.set(4, piece.frames[1] as i32)?;
                nothing()
            }
            "StopFrame" => int(number("停止フレーム") as i32),
            "Name" => answer_text(desk, 3, Some(&fields.name)),
            "PolygonName" => answer_text(
                desk,
                3,
                fields.quoted("ポリゴン").first().map(String::as_str),
            ),
            "Texture" => {
                let names = fields.quoted("テクスチャ");
                let index = desk.int(3)?;
                answer_text(
                    desk,
                    4,
                    usize::try_from(index)
                        .ok()
                        .and_then(|n| names.get(n))
                        .map(String::as_str),
                )
            }
            "PosUnitType" | "PosUnitIndex" => {
                let [side, unit] = desk
                    .ints::<2>(3)?
                    .map(|n| usize::try_from(n).unwrap_or(usize::MAX));
                let unit = piece
                    .places
                    .get(side)
                    .and_then(|p| p.get(unit))
                    .unwrap_or(&Unit::None);
                int(match unit {
                    unit if what.ends_with("Type") => unit.number(),
                    Unit::Bone { target, .. } | Unit::Target { target, .. } => *target as i32,
                    _ => 0,
                })
            }
            "Size" => {
                set_floats(desk, 3, &fields.pair("サイズ", true))?;
                truth(true)
            }
            "BlendType" => int(piece.adds.into()),
            "AlphaFadeInTime" => int(number("アルファフェードイン時間") as i32),
            "AlphaFadeOutTime" => int(number("アルファフェードアウト時間") as i32),
            "TextureAnimeTime" => int(number("テクスチャアニメ時間") as i32),
            "AlphaFadeInFrame" => float(number("アルファフェードインフレーム")),
            "AlphaFadeOutFrame" => float(number("アルファフェードアウトフレーム")),
            "TextureAnimeFrame" => float(fields.number("テクスチャアニメフレーム", 1.)),
            "FrameReferenceType" => int((fields.word("フレーム参照") == "ターゲット").into()),
            "FrameReferenceParam" => int(number("フレーム参照") as i32),
            "XRotationAngle"
            | "YRotationAngle"
            | "ZRotationAngle"
            | "XRevolutionAngle"
            | "YRevolutionAngle"
            | "ZRevolutionAngle"
            | "XRevolutionDistance"
            | "YRevolutionDistance"
            | "ZRevolutionDistance" => {
                let key = match &what[1..] {
                    "RotationAngle" => "自転角度",
                    "RevolutionAngle" => "公転角度",
                    _ => "公転距離",
                };
                set_floats(desk, 3, &fields.pair(&format!("{axis}軸{key}"), false))?;
                nothing()
            }
            "CurveLength" => {
                set_floats(
                    desk,
                    3,
                    &[
                        number("カーブＸ距離"),
                        number("カーブＹ距離"),
                        -number("カーブＺ距離"),
                    ],
                )?;
                truth(true)
            }
            "ChildFrame" => int(number("子フレーム") as i32),
            "ChildLength" => float(number("子距離")),
            "ChildBeginSlope" => float(number("子傾き")),
            "ChildEndSlope" => float(fields.number("子傾き２", 1.)),
            "ChildCreateBeginFrame" => float(number("子生成開始フレーム")),
            "ChildCreateEndFrame" => float(number("子生成終了フレーム")),
            "ChildMoveDirType" => int(number("子移動方向タイプ").min(1.) as i32),
            "DirType" => int(number("方向タイプ").min(1.) as i32),
            "OffsetX" => float(number("オフセットＸ")),
            "OffsetY" => float(number("オフセットＹ")),
            _ => Ok(None),
        }
    }
}
fn put<T>(to: &mut T, value: T) -> bool {
    *to = value;
    true
}
/// Gives an actor's numbers to references behind its own number.
fn floats(desk: &mut Desk<'_>, values: &[f32]) -> Answer {
    set_floats(desk, 2, values)?;
    truth(true)
}
/// Which angle a function is about: P is up, B is round.
fn angle(name: &str) -> usize {
    match name.as_bytes().last() {
        Some(b'P') => 0,
        Some(b'B') => 2,
        _ => 1,
    }
}
fn axis(name: &str) -> usize {
    match name.as_bytes().last() {
        Some(b'X') => 0,
        Some(b'Y') => 1,
        _ => 2,
    }
}
/// Something that this engine does not draw.
fn left_out(name: &str) -> Answer {
    log::warn!("System4 3D: {name} does nothing");
    truth(false)
}
