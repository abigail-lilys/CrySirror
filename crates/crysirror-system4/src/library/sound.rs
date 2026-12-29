//! Libraries that play sounds in words of their own. All of them use the
//! channels of the sprite engine's sound part.
use super::{
    Answer, Desk, Outcome,
    exfile::{Cell, Database},
    float, int, nothing, truth, word,
};
use crate::vm::numbers::Numbers;
use crate::{assets::Class, native_audio::Loose};
use std::{collections::BTreeMap, io::Write};

#[derive(Default)]
pub(super) struct Sound {
    /// What plays on the channels of `vmMusic`.
    music: BTreeMap<i32, i32>,
    turn: i32,
    /// What the game's lists say of sounds that have names.
    named: Option<BTreeMap<Vec<u8>, Named>>,
    players: BTreeMap<i32, Player>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Named {
    group: i32,
    range: [i32; 2],
}
/// Short sounds that may play over each other.
#[derive(Clone, Debug)]
struct Player {
    /// The same sound does not begin again before this many milliseconds.
    span: i32,
    many: bool,
    /// Channels and the names of what they play.
    playing: Vec<(i32, Vec<u8>)>,
}
impl Default for Player {
    fn default() -> Self {
        Self {
            span: 0,
            many: true,
            playing: Vec::new(),
        }
    }
}
/// The channels of sounds with an id, of players, and one to measure with.
const IDS: i32 = 20_000;
const PLAYERS: i32 = 50_000;
const SCRATCH: i32 = 49_999;
const MUSIC_GROUP: i32 = 1;
const EFFECT_GROUP: i32 = 2;
/// The channel of `SoundFilePlayer`, behind those that scripts use.
const PLAYER: i32 = 65_000;
/// Files of `BanMisc` begin with this and are encrypted with the key.
const MD11: &[u8; 4] = b"MD\x01\x01";
const MD11_KEY: u32 = 0x0018_ec03;

fn pack(values: &[i32]) -> anyhow::Result<Vec<u8>> {
    let raw: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&raw)?;
    let mut packed = z.finish()?;
    crysirror_resource::legacy_stream::mt19937_1998_xor(&mut packed, MD11_KEY);
    let mut out = MD11.to_vec();
    out.extend(u32::try_from(raw.len())?.to_le_bytes());
    out.extend(packed);
    Ok(out)
}
fn unpack(file: &[u8]) -> Option<Vec<i32>> {
    let mut packed = file.strip_prefix(MD11)?.get(4..)?.to_vec();
    crysirror_resource::legacy_stream::mt19937_1998_xor(&mut packed, MD11_KEY);
    let raw = super::inflate(&packed, word(file, 4)? as usize)?;
    let (values, rest) = raw.as_chunks::<4>();
    rest.is_empty()
        .then(|| values.iter().map(|v| i32::from_le_bytes(*v)).collect())
}

impl Sound {
    pub(super) fn call(&mut self, library: &[u8], name: &str, desk: &mut Desk<'_>) -> Answer {
        match library {
            b"BanMisc" => self.ban(name, desk),
            b"SoundFilePlayer" => player(name, desk),
            b"vmMusic" => self.vm_music(name, desk),
            _ => self.vm_sound(name, desk),
        }
    }
    fn ban(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "Init" => nothing(),
            "IsMute" => int(0),
            "SaveStruct" => {
                let mut values = Vec::new();
                desk.machine
                    .put_structure(desk.page(0)?, true, &mut values)?;
                let file = desk.work(move |_| pack(&values))?;
                let ok = desk.write_file(&desk.text(1)?, file.to_vec())?;
                truth(ok)
            }
            "LoadStruct" => {
                let name = desk.text(1)?;
                let Some(file) = desk.named_file(&name)? else {
                    return truth(false);
                };
                let values = desk.work(move |_| Ok(unpack(&file)))?;
                let slot = desk.page(0)?;
                let ok = match values.as_ref() {
                    Some(values) => {
                        desk.machine
                            .take_structure(slot, true, &mut Numbers::new(values))?
                    }
                    None => false,
                };
                if !ok {
                    log::warn!(
                        "System4 BanMisc: {} cannot be read",
                        String::from_utf8_lossy(&name)
                    );
                }
                truth(ok)
            }
            // Its time and volume are not followed; it starts at once.
            "FadePlay" => {
                let [channel, number] = desk.ints(0)?;
                if desk.sound("Music_Prepare", &[channel, number])? != 0 {
                    desk.sound("Music_Play", &[channel])?;
                }
                nothing()
            }
            "IsPlay" | "Stop" | "IsFade" => {
                int(desk.sound(&format!("Music_{name}"), &desk.ints::<1>(0)?)?)
            }
            "Fade" => int(desk.sound("Music_Fade", &desk.ints::<4>(0)?)?),
            "SoundLoad" => int(desk.sound("Sound_Prepare", &desk.ints::<2>(0)?)?),
            "SoundPlay" => {
                let [channel, times] = desk.ints(0)?;
                if times != 1 {
                    desk.sound("Sound_SetLoopCount", &[channel, times.max(0)])?;
                }
                int(desk.sound("Sound_Play", &[channel])?)
            }
            "SoundRelease" => int(desk.sound("Sound_Unprepare", &desk.ints::<1>(0)?)?),
            "SoundFade" => int(desk.sound("Sound_Fade", &desk.ints::<4>(0)?)?),
            "SoundStop" | "SoundReverseLR" | "SoundIsPlay" => {
                let name = name.replacen("Sound", "Sound_", 1);
                int(desk.sound(&name, &desk.ints::<1>(0)?)?)
            }
            _ => Ok(None),
        }
    }
    fn vm_music(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "Init" => nothing(),
            "Prepare" => {
                let [channel, number] = desk.ints(0)?;
                // The piece that already plays goes on.
                if self.music.get(&channel) == Some(&number) {
                    return truth(true);
                }
                let ok = desk.sound("Music_Prepare", &[channel, number])?;
                if ok != 0 {
                    self.music.insert(channel, number);
                }
                int(ok)
            }
            "Play" | "Stop" | "IsPlay" | "StopFade" | "IsFade" | "GetPos" | "GetLength" => {
                int(desk.sound(&format!("Music_{name}"), &desk.ints::<1>(0)?)?)
            }
            "Fade" => int(desk.sound("Music_Fade", &desk.ints::<4>(0)?)?),
            _ => Ok(None),
        }
    }
    /// The last sound engine: sounds go by an id that scripts choose and by name.
    pub(super) fn by_name(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let channel = |id: i32| {
            if (0..SCRATCH - IDS).contains(&id) {
                IDS + id
            } else {
                SCRATCH
            }
        };
        let same = |name: &str| format!("Sound_{name}");
        match name {
            "IsExistID" => truth(desk.sound("Sound_GetLength", &[channel(desk.int(0)?)])? > 0),
            "Prepare" => {
                let (id, title, long) = (desk.int(0)?, desk.text(1)?, desk.flag(2)?);
                if !(0..SCRATCH - IDS).contains(&id) {
                    return truth(false);
                }
                truth(self.prepare(desk, channel(id), &title, long)?)
            }
            "Unprepare" | "Play" | "Stop" | "IsPlay" | "Pause" | "Restart" | "IsPause"
            | "StopFade" | "IsFade" => {
                truth(desk.sound(&same(name), &[channel(desk.int(0)?)])? != 0)
            }
            "GetLoopCount" | "GetPos" | "GetLength" | "GetGroupNum" => {
                int(desk.sound(&same(name), &[channel(desk.int(0)?)])?)
            }
            "SetLoopCount" | "Seek" => {
                let [id, value] = desk.ints(0)?;
                truth(desk.sound(&same(name), &[channel(id), value.max(0)])? != 0)
            }
            // The curve of a fade is not followed.
            "Fade" => {
                let [id, time] = desk.ints(0)?;
                let volume = (desk.real(2)?.clamp(0., 1.) * 100. + 0.5) as i32;
                let stop = desk.flag(3)?.into();
                truth(desk.sound("Sound_Fade", &[channel(id), time.max(0), volume, stop])? != 0)
            }
            "MillisecondsToSamples" => {
                let [time, rate] = desk.ints::<2>(0)?.map(i64::from);
                int((time * rate / 1000) as i32)
            }

            "IsExistFile" => {
                let title = desk.text(0)?;
                truth(named_sound(desk, &title)?.is_some())
            }
            "GetLengthFromFile" => {
                let title = desk.text(0)?;
                if !self.prepare(desk, SCRATCH, &title, false)? {
                    return int(0);
                }
                let length = desk.sound("Sound_GetLength", &[SCRATCH])?;
                desk.sound("Sound_Unprepare", &[SCRATCH])?;
                int(length)
            }
            "GetGroupNumFromFile" => {
                let title = desk.text(0)?;
                int(self
                    .known(desk)?
                    .get(&title)
                    .map_or(EFFECT_GROUP, |n| n.group))
            }
            "GetSoundFileName" => {
                let number = desk.int(0)?;
                let found = self
                    .known(desk)?
                    .keys()
                    .find(|name| leading_number(name) == Some(number))
                    .cloned();
                desk.set_text(1, found.clone().unwrap_or_default())?;
                truth(found.is_some())
            }
            "GetGroupVolume" => float(desk.audio.group_volume(desk.int(0)?)),

            "IsExistSeID" => truth(self.players.contains_key(&desk.int(0)?)),
            "SetSeParam" => {
                let [id, span] = desk.ints(0)?;
                if id < 0 {
                    return truth(false);
                }
                let many = desk.flag(2)?;
                let player = self.players.entry(id).or_default();
                (player.span, player.many) = (span, many);
                truth(true)
            }
            "PlaySe" => {
                let (id, title) = (desk.int(0)?, desk.text(1)?);
                if id < 0 {
                    return truth(false);
                }
                let mut player = self.players.get(&id).cloned().unwrap_or_default();
                player.playing = still_playing(desk, &player)?;
                for (channel, other) in &player.playing {
                    if *other == title && desk.sound("Sound_GetPos", &[*channel])? < player.span {
                        self.players.insert(id, player);
                        return truth(false);
                    }
                }
                if !player.many {
                    for (channel, _) in player.playing.iter().filter(|p| p.1 == title) {
                        desk.sound("Sound_Unprepare", &[*channel])?;
                    }
                    player.playing.retain(|p| p.1 != title);
                }
                let mut others = self
                    .players
                    .iter()
                    .filter(|(n, _)| **n != id)
                    .flat_map(|(_, p)| &p.playing);
                let taken = |channel: i32| player.playing.iter().any(|p| p.0 == channel);
                let used = others.by_ref().map(|p| p.0).collect::<Vec<_>>();
                let channel = (PLAYERS..PLAYER)
                    .find(|c| !taken(*c) && !used.contains(c))
                    .unwrap_or(PLAYERS);
                let done = self.prepare(desk, channel, &title, false)?
                    && desk.sound("Sound_Play", &[channel])? != 0;
                if done {
                    player.playing.push((channel, title));
                }
                self.players.insert(id, player);
                truth(done)
            }
            "StopSe" => {
                let id = desk.int(0)?;
                let Some(player) = self.players.get(&id) else {
                    return truth(false);
                };
                for (channel, _) in &player.playing {
                    desk.sound("Sound_Unprepare", &[*channel])?;
                }
                self.players.entry(id).or_default().playing.clear();
                truth(true)
            }
            "IsPlaySe" => {
                let id = desk.int(0)?;
                let Some(player) = self.players.get(&id) else {
                    return truth(false);
                };
                let left = still_playing(desk, player)?;
                let any = !left.is_empty();
                self.players.entry(id).or_default().playing = left;
                truth(any)
            }
            _ => Ok(None),
        }
    }
    fn prepare(
        &mut self,
        desk: &mut Desk<'_>,
        channel: i32,
        title: &[u8],
        long: bool,
    ) -> Outcome<bool> {
        let known = self.known(desk)?.get(title).copied();
        let Some(bytes) = named_sound(desk, title)? else {
            log::warn!(
                "System4 sound: there is no {}",
                desk.code_page().readable(title)
            );
            return Ok(false);
        };
        let group = known.map_or(if long { MUSIC_GROUP } else { EFFECT_GROUP }, |n| n.group);
        let sound = Loose {
            bytes: bytes.into(),
            group: usize::try_from(group).unwrap_or(0),
            times: u32::from(!long),
            range: known.map(|n| n.range),
        };
        Ok(desk.loose_sound(channel, sound)? != 0)
    }
    /// The lists of sounds that have names, read once.
    fn known(&mut self, desk: &mut Desk<'_>) -> Outcome<&BTreeMap<Vec<u8>, Named>> {
        if self.named.is_none() {
            let mut all = BTreeMap::new();
            for (class, list) in [
                (Class::Sound, "timemap_sound"),
                (Class::Voice, "timemap_voice"),
            ] {
                let number = desk
                    .bridge
                    .assets
                    .as_ref()
                    .and_then(|a| a.number(class, list));
                let Some(file) = number
                    .map(|n| desk.numbered(class, n))
                    .transpose()?
                    .flatten()
                else {
                    continue;
                };
                let rows = desk.work(move |_| {
                    let file = Database::read(&file);
                    Ok(file.map_or(Vec::new(), |f| {
                        f.columns(
                            "SoundInfo",
                            ["Name", "Group", "LoopBeginSample", "LoopEndSample"],
                        )
                    }))
                })?;
                for row in rows.iter() {
                    if let [
                        Cell::Text(name),
                        Cell::Int(group),
                        Cell::Int(begin),
                        Cell::Int(end),
                    ] = row
                    {
                        all.entry(name.clone()).or_insert(Named {
                            group: *group,
                            range: [*begin, *end],
                        });
                    }
                }
            }
            self.named = Some(all);
            desk.over_again();
        }
        Ok(self.named.get_or_insert_default())
    }
    fn vm_sound(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "Init" | "SetType" => nothing(),
            "Load" => int(desk.sound("Sound_Prepare", &desk.ints::<2>(0)?)?),
            "Unload" => {
                let [channel, count] = desk.ints(0)?;
                for n in 0..count.clamp(0, 4096) {
                    desk.sound("Sound_Unprepare", &[channel.saturating_add(n)])?;
                }
                nothing()
            }
            "Play" | "RingPlay" => {
                let [mut channel, ring] = desk.ints(0)?;
                if name == "RingPlay" && ring > 0 {
                    channel = channel.saturating_add(self.turn.rem_euclid(ring));
                }
                desk.sound("Sound_Stop", &[channel])?;
                let ok = desk.sound("Sound_Play", &[channel])?;
                if name == "RingPlay" {
                    self.turn = self.turn.wrapping_add(1);
                }
                int(ok)
            }
            "IsPlay" => {
                let [channel, count] = desk.ints(0)?;
                let mut any = false;
                for n in 0..count.clamp(0, 4096) {
                    any |= desk.sound("Sound_IsPlay", &[channel.saturating_add(n)])? != 0;
                }
                truth(any)
            }
            _ => Ok(None),
        }
    }
}
/// The bytes of a sound or a voice by its name.
fn named_sound(desk: &mut Desk<'_>, title: &[u8]) -> Outcome<Option<Vec<u8>>> {
    let name = desk.code_page().readable(title).into_owned();
    for class in [Class::Sound, Class::Voice] {
        let number = desk
            .bridge
            .assets
            .as_ref()
            .and_then(|a| a.number(class, &name));
        if let Some(file) = number
            .map(|n| desk.numbered(class, n))
            .transpose()?
            .flatten()
        {
            return Ok(Some(file.to_vec()));
        }
    }
    Ok(None)
}
/// What a player still plays; the channels of the rest are let go.
fn still_playing(desk: &mut Desk<'_>, player: &Player) -> Outcome<Vec<(i32, Vec<u8>)>> {
    let mut left = Vec::new();
    for (channel, title) in &player.playing {
        if desk.sound("Sound_IsPlay", &[*channel])? != 0 {
            left.push((*channel, title.clone()));
        } else {
            desk.sound("Sound_Unprepare", &[*channel])?;
        }
    }
    Ok(left)
}
fn leading_number(name: &[u8]) -> Option<i32> {
    let digits = name.iter().take_while(|b| b.is_ascii_digit()).count();
    std::str::from_utf8(&name[..digits]).ok()?.parse().ok()
}
fn player(name: &str, desk: &mut Desk<'_>) -> Answer {
    match name {
        "Load" => {
            let file = desk.text(0)?;
            truth(desk.sound_file(PLAYER, &file)? != 0)
        }
        "Release" => {
            desk.sound("Sound_Unprepare", &[PLAYER])?;
            nothing()
        }
        "Play" => {
            desk.sound("Sound_SetLoopCount", &[PLAYER, desk.int(0)?.max(0)])?;
            truth(desk.sound("Sound_Play", &[PLAYER])? != 0)
        }
        "Stop" => truth(desk.sound("Sound_Stop", &[PLAYER])? != 0),
        "IsPlay" => truth(desk.sound("Sound_IsPlay", &[PLAYER])? != 0),
        "GetDuration" => int(desk.sound("Sound_GetTimeLength", &[PLAYER])?),
        "GetPosition" => int(desk.sound("Sound_GetPos", &[PLAYER])?),
        "BeginFadeVolume" => {
            let [volume, time] = desk.ints(0)?;
            truth(desk.sound("Sound_Fade", &[PLAYER, time.max(0), volume, 0])? != 0)
        }
        "StopFadeVolume" => truth(desk.sound("Sound_StopFade", &[PLAYER])? != 0),
        "IsFadeVolume" => truth(desk.sound("Sound_IsFade", &[PLAYER])? != 0),
        "Update" => truth(true),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_of_a_file() {
        let values = [1, -2, 0x7fff_ffff];
        let file = pack(&values).unwrap();
        assert_eq!(unpack(&file).unwrap(), values);
        assert!(unpack(&file[..file.len() / 2]).is_none());
        assert!(unpack(b"[1,2]").is_none());
    }
}
