//! Tables of the games of one series: `MonsterInfo` (a text about the monsters
//! of the 3D games) and `Toushin3Loader` (the maps of Toushin Toshi III).
use super::{
    Answer, Desk, Outcome, Reader, aar::Aar, float, inflate, int, nothing, plain::Plain, truth,
    word,
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug, Default, PartialEq)]
struct Motion {
    name: String,
    data: String,
    effect: String,
    looped: bool,
    frames: [i32; 2],
    loop_frames: [i32; 2],
}
#[derive(Clone, Debug, PartialEq)]
struct Monster {
    name: String,
    model: String,
    effect: String,
    size: f32,
    at: [f32; 3],
    makes_shadow: bool,
    shows_shadow: bool,
    bone: f32,
    motions: Vec<Motion>,
}
impl Default for Monster {
    fn default() -> Self {
        Self {
            name: String::new(),
            model: String::new(),
            effect: String::new(),
            size: 1.,
            at: [0.; 3],
            makes_shadow: true,
            shows_shadow: true,
            bone: 0.,
            motions: Vec::new(),
        }
    }
}
/// The place of a number in a list that grows to hold it.
fn grown<T: Clone + Default>(all: &mut Vec<T>, number: &str) -> Result<usize> {
    let number: usize = number
        .trim()
        .parse()
        .context("a number is expected in brackets")?;
    ensure!(number < 65536, "the number {number} is too large");
    all.resize(all.len().max(number + 1), T::default());
    Ok(number)
}
/// Reads lines like `名前 = "…"` inside `モンスター[n] = {` and `モーション[n] = {`.
fn monsters(text: &str) -> Result<Vec<Monster>> {
    let mut all: Vec<Monster> = Vec::new();
    let (mut monster, mut motion) = (None, None);
    for (n, line) in text.lines().enumerate() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let near = || format!("line {}: {line}", n + 1);
        if line == "}" {
            if motion.take().is_none() {
                monster.take().with_context(near)?;
            }
            continue;
        }
        let (name, value) = line.split_once('=').with_context(near)?;
        let (name, value) = (name.trim(), value.trim());
        let bracket = |start: &str| {
            Some(
                name.strip_prefix(start)?
                    .trim_start()
                    .strip_prefix('[')?
                    .trim_end()
                    .strip_suffix(']')?,
            )
        };
        if let (Some(number), None) = (bracket("モンスター"), monster) {
            monster = Some(grown(&mut all, number).with_context(near)?);
            continue;
        }
        let this = &mut all[monster.with_context(near)?];
        if let (Some(number), None) = (bracket("モーション"), motion) {
            motion = Some(grown(&mut this.motions, number).with_context(near)?);
            continue;
        }
        let text = || {
            value
                .strip_prefix('"')
                .and_then(|v| v.split_once('"'))
                .map(|v| v.0.to_owned())
                .with_context(near)
        };
        let numbers = || {
            let value = value
                .trim_start_matches('(')
                .split(')')
                .next()
                .unwrap_or("");
            let numbers = value
                .split(',')
                .map(|n| n.trim().trim_end_matches('f').parse::<f32>().ok());
            numbers.collect::<Option<Vec<_>>>().with_context(near)
        };
        let pair = || {
            let found = numbers()?;
            Ok::<_, anyhow::Error>([
                *found.first().with_context(near)? as i32,
                *found.get(1).with_context(near)? as i32,
            ])
        };
        let one = || numbers()?.first().copied().with_context(near);
        match (motion, name) {
            (None, "名前") => this.name = text()?,
            (None, "データ") => this.model = text()?,
            (None, "スケール") => this.size = one()?,
            (None, "位置") => this.at = numbers()?.try_into().ok().with_context(near)?,
            (None, "影生成") => this.makes_shadow = one()? != 0.,
            (None, "影描画") => this.shows_shadow = one()? != 0.,
            (None, "影ボーン半径") => this.bone = one()?,
            (None, "常備エフェクト") => this.effect = text()?,
            (Some(at), name) => {
                let motion = &mut this.motions[at];
                match name {
                    "名前" => motion.name = text()?,
                    "データ" => motion.data = text()?,
                    "エフェクト" => motion.effect = text()?,
                    "タイプ" if value == "ループ" => motion.looped = true,
                    "フレーム" => motion.frames = pair()?,
                    "ループフレーム" => motion.loop_frames = pair()?,
                    _ => anyhow::bail!("{} is not known", near()),
                }
            }
            _ => anyhow::bail!("{} is not known", near()),
        }
    }
    ensure!(monster.is_none(), "the text ends inside a monster");
    Ok(all)
}

#[derive(Default)]
pub(super) struct Battle {
    pub(super) archive: Option<Arc<Option<Aar>>>,
    monsters: Vec<Monster>,
    /// Lists by their kind: how many things there are, and the place in their bytes.
    lists: BTreeMap<usize, (i32, Arc<Vec<u8>>, usize)>,
    open: Option<(Arc<Vec<u8>>, usize)>,
}
impl Battle {
    pub(super) fn monster(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "Load" => {
                let archive = desk.red(self.archive.clone(), "Data/ReignData.red")?;
                self.archive = Some(archive.clone());
                let (file, page) = (desk.unicode(0)?, desk.code_page());
                let found = desk.work(move |_| {
                    let Some(text) = archive
                        .as_ref()
                        .as_ref()
                        .map(|a| a.read(&file))
                        .transpose()?
                        .flatten()
                    else {
                        return Ok(None);
                    };
                    Ok(monsters(&page.readable(&text))
                        .inspect_err(|e| log::warn!("System4 MonsterInfo: {file}: {e:#}"))
                        .ok())
                })?;
                if let Some(found) = found.as_ref() {
                    self.monsters.clone_from(found);
                }
                return truth(found.is_some());
            }
            "Release" => {
                self.monsters.clear();
                return nothing();
            }
            "GetNumof" => return int(self.monsters.len() as i32),
            _ => {}
        }
        let monster = usize::try_from(desk.int(0)?)
            .ok()
            .and_then(|n| self.monsters.get(n));
        let motion = |desk: &Desk<'_>| {
            let number = usize::try_from(desk.int(1)?).ok();
            Ok::<_, anyhow::Error>(monster.zip(number).and_then(|(m, n)| m.motions.get(n)))
        };
        let real = |get: fn(&Monster) -> f32| float(monster.map_or(0., get));
        let give = |desk: &mut Desk<'_>, i: usize, text: &str| {
            let text = desk.code_page().encode(text).unwrap_or_default();
            desk.set_text(i, text)?;
            nothing()
        };
        match name {
            "GetViewName" | "GetPolyName" | "GetWearEffectName" => {
                let Some(monster) = monster else {
                    return nothing();
                };
                let text = match name {
                    "GetViewName" => &monster.name,
                    "GetPolyName" => &monster.model,
                    _ => &monster.effect,
                };
                give(desk, 1, text)
            }
            "GetMotionName" | "GetMotionDataName" | "GetMotionEffectName" => {
                let text = motion(desk)?.map_or("", |m| match name {
                    "GetMotionName" => &m.name,
                    "GetMotionDataName" => &m.data,
                    _ => &m.effect,
                });
                give(desk, 2, text)
            }
            "GetMotionType" => int(motion(desk)?.map_or(0, |m| if m.looped { 2 } else { 0 })),
            "GetBeginFrame" => float(motion(desk)?.map_or(0., |m| m.frames[0] as f32)),
            "GetEndFrame" => float(motion(desk)?.map_or(0., |m| m.frames[1] as f32)),
            "GetBeginLoopFrame" => float(motion(desk)?.map_or(0., |m| m.loop_frames[0] as f32)),
            "GetEndLoopFrame" => float(motion(desk)?.map_or(0., |m| m.loop_frames[1] as f32)),
            "GetNumofMotion" => int(monster.map_or(0, |m| m.motions.len() as i32)),
            "GetPosX" => real(|m| m.at[0]),
            "GetPosY" => real(|m| m.at[1]),
            "GetPosZ" => real(|m| m.at[2]),
            "GetScale" => real(|m| m.size),
            "GetShadowVolumeBoneRadius" => real(|m| m.bone),
            "GetDrawShadow" => int(monster.map_or(0, |m| m.shows_shadow.into())),
            "GetMakeShadow" => int(monster.map_or(0, |m| m.makes_shadow.into())),
            // The texts have no words for these.
            "GetSpecular" | "GetShadowOffsetX" | "GetShadowOffsetZ" => float(0.),
            "GetShadowOffsetY" => float(1.5),
            "GetShadowBoxSizeX" | "GetShadowBoxSizeY" | "GetShadowBoxSizeZ" => float(3.),
            "GetCameraSetting" => int(0),
            "GetColumnPos" => {
                for i in 1..4 {
                    desk.set(i, 0)?;
                }
                truth(true)
            }
            "GetColumnHeight" => float(2.),
            "GetColumnRadius" => float(1.),
            _ => Ok(None),
        }
    }

    /// The part of the map file that `pick` finds, unpacked.
    fn section(
        desk: &mut Desk<'_>,
        pick: impl FnOnce(&[u8]) -> Option<(i32, usize, usize)> + Send + 'static,
    ) -> Outcome<Option<(i32, Arc<Vec<u8>>)>> {
        let Some(file) = desk.asset_file("Data/Toushin3Map.dat")? else {
            log::warn!("System4 Toushin3Loader: there is no Data/Toushin3Map.dat");
            return Ok(None);
        };
        let found = desk.work(move |_| {
            if !file.starts_with(b"TS3M") || word(&file, 4) != Some(100) {
                return Ok(None);
            }
            Ok(pick(&file).and_then(|(count, at, size)| {
                let packed = file.get(at..at.checked_add(size)?)?;
                Some((
                    count,
                    Arc::new(inflate(packed.get(4..)?, word(packed, 0)? as usize)?),
                ))
            }))
        })?;
        Ok(found.as_ref().clone())
    }
    pub(super) fn maps(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        const LISTS: [&str; 3] = ["MapInfo", "ObjectInfo", "BillboardInfo"];
        if let Some((kind, verb)) = LISTS
            .iter()
            .enumerate()
            .find_map(|(i, list)| Some((i, name.strip_suffix(list)?)))
        {
            return match verb {
                "Load" => {
                    if !self.lists.contains_key(&kind) {
                        let list = Self::section(desk, move |file| {
                            let at = word(file, 8 + kind * 4)? as usize;
                            Some((word(file, at)? as i32, at + 8, word(file, at + 4)? as usize))
                        })?;
                        if let Some((count, bytes)) = list {
                            self.lists.insert(kind, (count, bytes, 0));
                        }
                    }
                    truth(self.lists.contains_key(&kind))
                }
                "Unload" => truth(self.lists.remove(&kind).is_some()),
                "Get" => {
                    let Some((_, bytes, at)) = self.lists.get_mut(&kind) else {
                        return truth(false);
                    };
                    // The members of the script's structures, a T for a text.
                    let form = ["NTNNNT", "NTNNNNNNN", "NNNNNNNNNNNNNN"][kind];
                    let mut r = Reader { bytes, at: *at };
                    let read = form.bytes().map(|kind| match kind {
                        b'T' => r.text().map(Plain::Text),
                        _ => r.int().map(Plain::Number),
                    });
                    let Some(values) = read.collect::<Option<Vec<_>>>() else {
                        return truth(false);
                    };
                    let after = r.at;
                    let page = desk.page(0)?;
                    let Plain::Structure(number, mut members) = desk.plain(page)? else {
                        return truth(false);
                    };
                    members
                        .iter_mut()
                        .zip(values)
                        .for_each(|(to, value)| *to = value);
                    desk.put(page, &Plain::Structure(number, members))?;
                    *at = after;
                    truth(true)
                }
                _ => Ok(None),
            };
        }
        if let Some(kind) = LISTS.iter().position(|list| {
            name.strip_prefix("Get")
                .and_then(|n| n.strip_suffix("Count"))
                == Some(list)
        }) {
            return int(self.lists.get(&kind).map_or(-1, |list| list.0));
        }
        match name {
            "LoadMapData" | "LoadMapSound" => {
                let (section, number) = (if name == "LoadMapData" { 3 } else { 4 }, desk.int(0)?);
                let found = Self::section(desk, move |file| {
                    let at = word(file, 8 + section * 4)? as usize;
                    let entry = |i: usize| Some([0, 4, 8].map(|n| word(file, at + 4 + i * 12 + n)));
                    let entry = (0..word(file, at)? as usize)
                        .map_while(entry)
                        .find(|e| e[0].is_none_or(|n| n as i32 == number))?;
                    Some((0, entry[2]? as usize, entry[1]? as usize))
                })?;
                if found.is_none() {
                    log::warn!("System4 Toushin3Loader.{name}: {number} was not found");
                }
                self.open = found.map(|(_, bytes)| (bytes, 0));
                // The original says yes also when there is no such map.
                truth(true)
            }
            "UnloadMapData" | "UnloadMapSound" => truth(self.open.take().is_some()),
            "GetByte" | "GetInt" | "GetFloat" | "GetString" => {
                let Some((bytes, at)) = &mut self.open else {
                    return truth(false);
                };
                let mut r = Reader { bytes, at: *at };
                match name {
                    "GetString" => match r.text() {
                        Some(text) => desk.set_text(0, text)?,
                        None => return truth(false),
                    },
                    "GetByte" => match r.take(1) {
                        Some(byte) => desk.set(0, byte[0].into())?,
                        None => return truth(false),
                    },
                    _ => match r.int() {
                        Some(value) => desk.set(0, value)?,
                        None => return truth(false),
                    },
                }
                *at = r.at;
                truth(true)
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_about_monsters() {
        let text = "// comment\r\n\r\nモンスター[2] = {\r\n\t名前 = \"ハニー\"\r\n\tデータ\t= \"hani\"\r\n\tスケール = 1.5\r\n\
            \t位置 = ( 1.0 , -2.0 , 3 )\r\n\t影描画 = 0\r\n\tモーション[ 1 ] = {\r\n\t\t名前 = \"待機\"\r\n\t\tタイプ\t\t= ループ\r\n\
            \t\tフレーム = 3 , 40\r\n\t\tループフレーム = 5, 30\r\n\t}\r\n}\r\n";
        let all = monsters(text).unwrap();
        assert_eq!(
            (all.len(), all[2].name.as_str(), all[2].size, all[2].at),
            (3, "ハニー", 1.5, [1., -2., 3.])
        );
        assert!(!all[2].shows_shadow && all[2].makes_shadow);
        let motion = &all[2].motions[1];
        assert_eq!(
            (motion.looped, motion.frames, motion.loop_frames),
            (true, [3, 40], [5, 30])
        );
        assert!(
            format!(
                "{:#}",
                monsters("モンスター[0] = {\n色 = 3\n}").unwrap_err()
            )
            .contains("line 2")
        );
        assert!(monsters("モンスター[0] = {").is_err());
    }
}
