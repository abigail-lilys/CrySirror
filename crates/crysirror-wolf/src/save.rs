// SPDX-License-Identifier: MPL-2.0
//! Save records.
//!
//! `Game.exe` names a save by a file: an integer slot n is
//! `Save/SaveData%02i.sav` (writer `0x9B0BF0`), and since 3.30 a string
//! variable gives the file name itself (the Base System saves
//! `Save/System.sav` and `Save/SaveDataNN.sav` this way). The native
//! `.sav` body is not implemented, so each file name maps to
//! this adapter's versioned JSON record: every variable (normal, spare,
//! strings, system, self variables of map and common events), the three
//! databases, XY arrays, the player's position and graphic, and the party.

use serde_json::{Value, json};

use crate::game::Game;
use crate::vars::{COMMON_SELF, CommonSelf, Db, MAP_SELF, Scope, Vars, World, XyArray, XyKey};

pub const FORMAT: &str = "crysirror-wolf-save";
pub const VERSION: u32 = 1;

/// The file a 220/221/222 save operand names.
pub fn file_name(vars: &Vars, w: &mut dyn World, operand: i32, scope: Scope) -> String {
    if vars.is_string(operand, scope) {
        vars.get_string(w, operand, scope)
    } else {
        format!("Save/SaveData{:02}.sav", vars.get(w, operand, scope))
    }
}

/// The record's storage key: the normalised, lower-case file name
/// (Windows file names are case-insensitive).
pub fn key(name: &str) -> Option<String> {
    crate::files::normalise(name).filter(|n| crate::files::writable_name(n)).map(|n| n.to_lowercase())
}

/// The slot number of a save file name (`SaveDataNN`), for Sys25.
pub fn slot_number(name: &str) -> Option<i32> {
    let stem = name.rsplit(['/', '\\']).next()?.split('.').next()?;
    stem.strip_prefix("SaveData")?.parse().ok()
}

/// An empty record (222 writes into a save that does not exist yet).
pub fn empty() -> Value {
    json!({"format": FORMAT, "version": VERSION, "normal": [], "strings": [], "system": [], "system_strings": []})
}

fn db_json(d: &Db) -> Value {
    Value::Array(
        d.db
            .types
            .iter()
            .map(|t| Value::Array(t.data.iter().map(|x| json!({"name": x.name, "ints": x.ints, "strings": x.strings})).collect()))
            .collect(),
    )
}

fn db_restore(d: &mut Db, v: &Value) {
    let Some(types) = v.as_array() else { return };
    for (t, data) in d.db.types.iter_mut().zip(types) {
        let Some(data) = data.as_array() else { continue };
        let template = t.data.first().cloned().unwrap_or_default();
        t.data.resize(data.len(), template);
        for (x, s) in t.data.iter_mut().zip(data) {
            x.name = s["name"].as_str().unwrap_or("").to_owned();
            if let Ok(ints) = serde_json::from_value::<Vec<i32>>(s["ints"].clone()) {
                x.ints = ints;
            }
            if let Ok(strings) = serde_json::from_value::<Vec<String>>(s["strings"].clone()) {
                x.strings = strings;
            }
        }
    }
}

/// A save's value of operand `v` (`221`): normal, spare, string and
/// system variables, and database cells (`1000000000`/`1100000000`/
/// `1300000000` + type·10⁶ + datum·100 + field, read with the live
/// database's field layout). Sys24 reports whether the save exists.
pub fn saved_value(vars: &Vars, save: Option<&Value>, v: i32) -> Value {
    let Some(s) = save else {
        return if (3_000_000..4_000_000).contains(&v) { json!("") } else { json!(0) };
    };
    match v {
        9_000_024 => json!(1),
        2_000_000..=2_999_999 => {
            let r = (v - 2_000_000) as usize;
            s["normal"][r / 100_000][r % 100_000].clone()
        }
        3_000_000..=3_999_999 => s["strings"][(v - 3_000_000) as usize].clone(),
        9_000_000..=9_099_999 => s["system"][(v - 9_000_000) as usize].clone(),
        9_900_000..=9_999_999 => s["system_strings"][(v - 9_900_000) as usize].clone(),
        1_000_000_000..=1_399_999_999 => {
            let crate::vars::Slot::Db { db, ty, datum, field } = crate::vars::slot(v, Scope::default()) else { return json!(0) };
            let (live, key) = match db {
                crate::vars::DbKind::User => (&vars.user, "user"),
                crate::vars::DbKind::Changeable => (&vars.changeable, "changeable"),
                crate::vars::DbKind::System => (&vars.sysdb, "sysdb"),
            };
            let Some(t) = live.db.types.get(ty) else { return json!(0) };
            let mut one = Db { db: crate::data::database::Database { version: live.db.version, types: vec![t.clone()] } };
            db_restore(&mut one, &json!([s[key][ty].clone()]));
            if one.is_string(0, field) { json!(one.string(0, datum, field)) } else { json!(one.int(0, datum, field)) }
        }
        _ => json!(0),
    }
}

/// A picture's resting state: running moves are stored at their targets;
/// running picture effects are not kept.
fn picture_json(p: &crate::game::Picture) -> Value {
    let (x, y, zoom, angle, opacity, color) = match &p.tween {
        Some(t) => (t.x, t.y, t.zoom, t.angle, t.opacity, t.color),
        None => (p.x, p.y, p.zoom, p.angle, p.opacity, p.color),
    };
    json!({
        "kind": p.kind, "file": p.file, "text": p.text, "x": x, "y": y, "anchor": p.anchor, "zoom": zoom,
        "angle": angle, "opacity": opacity, "blend": p.blend, "pattern": p.pattern, "divide": p.divide,
        "color": color, "scroll_linked": p.scroll_linked, "free_quad": p.free_quad, "z_order": p.z_order,
    })
}

fn picture_restore(s: &Value) -> crate::game::Picture {
    let f = |k: &str| s[k].as_f64().unwrap_or(0.) as f32;
    let i = |k: &str| s[k].as_i64().unwrap_or(0);
    crate::game::Picture {
        kind: i("kind") as u8,
        file: s["file"].as_str().unwrap_or("").to_owned(),
        text: s["text"].as_str().unwrap_or("").to_owned(),
        x: f("x"),
        y: f("y"),
        anchor: i("anchor") as u8,
        zoom: serde_json::from_value(s["zoom"].clone()).unwrap_or([100.; 2]),
        angle: f("angle"),
        opacity: f("opacity"),
        blend: i("blend") as u8,
        pattern: i("pattern") as i32,
        divide: serde_json::from_value(s["divide"].clone()).unwrap_or([1; 2]),
        color: serde_json::from_value(s["color"].clone()).unwrap_or([100; 3]),
        scroll_linked: s["scroll_linked"].as_bool().unwrap_or(false),
        free_quad: serde_json::from_value(s["free_quad"].clone()).unwrap_or(None),
        z_order: i("z_order") as i32,
        ..Default::default()
    }
}

/// The complete record of a play.
pub fn snapshot(g: &Game) -> Value {
    let v = &g.vars;
    // System variables as scripts read them (play time and other
    // computed values included).
    let system: Vec<i32> = (0..v.system.len()).map(|i| crate::sysvars::read(g, i).unwrap_or(v.system[i])).collect();
    let xy: Vec<Value> = v
        .xy
        .iter()
        .map(|(k, a)| {
            let key = match k {
                XyKey::Number(n) => json!(n),
                XyKey::Name(s) => json!(s),
            };
            json!({"key": key, "columns": a.columns})
        })
        .collect();
    let common_self: Vec<Value> = v.common_self.iter().map(|c| json!({"ints": c.ints.to_vec(), "strings": c.strings.to_vec()})).collect();
    json!({
        "format": FORMAT, "version": VERSION,
        "map": g.map_id, "x": g.player.x, "y": g.player.y, "dir": g.player.dir, "graphic": g.player.graphic,
        "party": g.party.iter().map(|c| c.graphic.clone()).collect::<Vec<_>>(),
        "normal": v.normal, "strings": v.strings, "system": system, "system_strings": v.system_strings,
        "map_self": v.map_self.iter().map(|s| s.to_vec()).collect::<Vec<_>>(),
        "common_self": common_self,
        "user": db_json(&v.user), "changeable": db_json(&v.changeable), "sysdb": db_json(&v.sysdb),
        "xy": xy,
        "pictures": g.pictures.iter().filter(|(_, p)| !p.erasing).map(|(n, p)| json!([n, picture_json(p)])).collect::<Vec<_>>(),
        "tone": g.fx.tone_target.map_or(g.fx.tone, |(t, _)| t),
    })
}

/// Restores the variables of a record (the caller transfers to its map
/// and then restores the map's self variables). Fails on another format
/// before changing anything.
pub fn restore_vars(g: &mut Game, s: &Value) -> anyhow::Result<()> {
    if s["format"].as_str().is_some_and(|f| f != FORMAT) || s["version"].as_u64().is_some_and(|n| n > u64::from(VERSION)) {
        anyhow::bail!("unsupported save record {:?} {:?}", s["format"], s["version"]);
    }
    let normal = serde_json::from_value(s["normal"].clone())?;
    let strings = serde_json::from_value(s["strings"].clone())?;
    let system = serde_json::from_value(s["system"].clone())?;
    let system_strings = serde_json::from_value(s["system_strings"].clone())?;
    let v = &mut g.vars;
    (v.normal, v.strings, v.system, v.system_strings) = (normal, strings, system, system_strings);
    if let Some(list) = s["common_self"].as_array() {
        for (c, r) in v.common_self.iter_mut().zip(list) {
            let ints: Vec<i32> = serde_json::from_value(r["ints"].clone()).unwrap_or_default();
            let strings: Vec<String> = serde_json::from_value(r["strings"].clone()).unwrap_or_default();
            *c = CommonSelf::default();
            for (d, x) in c.ints.iter_mut().zip(ints.into_iter().take(COMMON_SELF)) {
                *d = x;
            }
            for (d, x) in c.strings.iter_mut().zip(strings) {
                *d = x;
            }
        }
    }
    db_restore(&mut v.user, &s["user"]);
    db_restore(&mut v.changeable, &s["changeable"]);
    db_restore(&mut v.sysdb, &s["sysdb"]);
    v.xy.clear();
    for e in s["xy"].as_array().into_iter().flatten() {
        let key = match &e["key"] {
            Value::String(n) => XyKey::Name(n.clone()),
            k => XyKey::Number(k.as_i64().unwrap_or(0) as i32),
        };
        let columns = serde_json::from_value(e["columns"].clone()).unwrap_or_default();
        v.xy.insert(key, XyArray { columns });
    }
    // Computed system values (play time, frame counter) take the saved
    // value as their new base.
    for i in [28usize, 29] {
        if let Some(n) = g.vars.system.get(i).copied() {
            crate::sysvars::write(g, i, n);
        }
    }
    // The screen as saved: its pictures and tone, no effect in progress.
    g.pictures = s["pictures"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| Some((e[0].as_i64()? as i32, picture_restore(&e[1]))))
        .collect();
    g.picture_delays.clear();
    g.fx = crate::game::ScreenFx { tone: serde_json::from_value(s["tone"].clone()).unwrap_or_default(), ..Default::default() };
    g.player.dir = s["dir"].as_u64().unwrap_or(2) as u8;
    g.player.graphic = s["graphic"].as_str().unwrap_or("").to_owned();
    if let Some(party) = s["party"].as_array() {
        g.party.truncate(party.len());
        for (i, p) in party.iter().enumerate() {
            let graphic = p.as_str().unwrap_or("").to_owned();
            match g.party.get_mut(i) {
                Some(c) => c.graphic = graphic,
                None => g.party.push(crate::game::Character { graphic, ..g.player.clone() }),
            }
        }
    }
    Ok(())
}

/// The map's self variables of a record.
pub fn map_self(s: &Value) -> Vec<[i32; MAP_SELF]> {
    s["map_self"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            let mut a = [0; MAP_SELF];
            for (d, x) in a.iter_mut().zip(e.as_array().into_iter().flatten()) {
                *d = x.as_i64().unwrap_or(0) as i32;
            }
            a
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_names_follow_game_exe() {
        assert_eq!(key("Save/SaveData01.sav").as_deref(), Some("save/savedata01.sav"));
        assert_eq!(key("Save\\System.sav").as_deref(), Some("save/system.sav"));
        assert_eq!(key("../x.sav"), None);
        assert_eq!(key("C:/x.sav"), None);
        assert_eq!(slot_number("Save/SaveData07.sav"), Some(7));
        assert_eq!(slot_number("Save/SaveData12.sav"), Some(12));
        assert_eq!(slot_number("Save/System.sav"), None);
    }

    #[test]
    fn saved_values_read_the_record() {
        let vars = Vars::default();
        let s = json!({"normal": [[0, 42]], "strings": ["a", "b"], "system": [0, 0, 7], "system_strings": []});
        assert_eq!(saved_value(&vars, Some(&s), 2_000_001), json!(42));
        assert_eq!(saved_value(&vars, Some(&s), 3_000_001), json!("b"));
        assert_eq!(saved_value(&vars, Some(&s), 9_000_002), json!(7));
        assert_eq!(saved_value(&vars, Some(&s), 9_000_024), json!(1));
        assert_eq!(saved_value(&vars, None, 9_000_024), json!(0));
        assert_eq!(saved_value(&vars, None, 3_000_000), json!(""));
    }

    #[test]
    fn pictures_keep_their_targets() {
        let p = crate::game::Picture {
            kind: 1,
            file: "Picture/A.png".into(),
            x: 1.,
            zoom: [100.; 2],
            opacity: 0.,
            tween: Some(crate::game::PictureTween { frames: 9, x: 50., y: 60., zoom: [200.; 2], opacity: 255., color: [100; 3], ..Default::default() }),
            z_order: 3,
            ..Default::default()
        };
        let q = picture_restore(&picture_json(&p));
        assert_eq!((q.kind, q.file.as_str(), q.x, q.y, q.zoom, q.opacity, q.z_order), (1, "Picture/A.png", 50., 60., [200.; 2], 255., 3));
        assert!(q.tween.is_none());
    }
}
