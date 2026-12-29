// SPDX-License-Identifier: MPL-2.0
//! Lists that the original keeps in its program instead of its archives: where places are
//! on the map, the order of the music, and that of the scripts. This crate has none of
//! them. It looks for lists of their shape in the program that lies next to the archives,
//! or takes them from a text file there, for editions whose program is packed.

use crate::files::Store;
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

/// The text file: a line `place 3 400 300` for each place, in the order of their numbers,
/// says its field and where a person stands there; `music 0 5 2` is an order of pieces.
pub const FILE: &str = "crysirror-leaf.txt";
/// Places on the map, the way home among them.
const PLACES: usize = 22;
pub const FIELDS: i32 = 5;
const LARGEST: usize = 32 << 20;
/// A list with fewer pieces of music or scripts than that may be anything.
const PIECES: usize = 12;
const SCRIPTS: usize = 100;

/// Where someone stands on the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub field: i32,
    pub at: [i32; 2],
}

/// What was found; an empty list was not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tables {
    pub places: Vec<Place>,
    pub music: Vec<i32>,
    /// Numbers of scripts.
    pub scripts: Vec<i32>,
}

fn numbers(data: &[u8]) -> Vec<i32> {
    let words = data.as_chunks::<4>().0.iter();
    words.map(|word| i32::from_le_bytes(*word)).collect()
}

/// Rows of a field, a place on the screen, and a number that is the same for the same
/// spot and counts up otherwise.
fn places(data: &[i32]) -> Option<Vec<Place>> {
    let row = |at: usize| -> Option<(Place, i32)> {
        let row = data.get(at..at + 4)?;
        let place = Place {
            field: row[0],
            at: [row[1], row[2]],
        };
        let fits = (0..FIELDS).contains(&place.field)
            && (100..800).contains(&place.at[0])
            && (100..600).contains(&place.at[1])
            && (0..PLACES as i32).contains(&row[3]);
        fits.then_some((place, row[3]))
    };
    let table = |start: usize| -> Option<Vec<Place>> {
        let mut spots: Vec<Place> = Vec::new();
        let mut out = Vec::new();
        for index in 0..PLACES {
            let (place, spot) = row(start + index * 4)?;
            match spots.get(spot as usize) {
                Some(known) if *known == place => {}
                None if spots.len() == spot as usize && !spots.contains(&place) => {
                    spots.push(place);
                }
                _ => return None,
            }
            out.push(place);
        }
        // Someone stands on every field.
        let fields: BTreeSet<_> = out.iter().map(|place| place.field).collect();
        (fields.len() == FIELDS as usize).then_some(out)
    };
    (0..data.len()).find_map(table)
}

/// The longest run of numbers of which each comes once and is one of `known`. Ascending
/// ones may be anything.
fn order(data: &[i32], known: &BTreeSet<i32>) -> Vec<i32> {
    let mut best: &[i32] = &[];
    let mut start = 0;
    let mut seen = BTreeSet::new();
    for (index, value) in data.iter().enumerate() {
        if !known.contains(value) {
            seen.clear();
            start = index + 1;
            continue;
        }
        while !seen.insert(*value) {
            seen.remove(&data[start]);
            start += 1;
        }
        let run = &data[start..=index];
        if run.len() > best.len() && !run.is_sorted() {
            best = run;
        }
    }
    let least = PIECES.max(known.len() / 2);
    if best.len() < least {
        return Vec::new();
    }
    best.to_vec()
}

/// The longest run of ascending numbers most of which are those of scripts.
fn scripts(data: &[i32], known: &BTreeSet<i32>) -> Vec<i32> {
    let mut best: &[i32] = &[];
    let mut start = 0;
    for index in 0..data.len() {
        if index > start && data[index - 1] >= data[index] {
            start = index;
        }
        let run = &data[start..=index];
        let ends = data.get(index + 1).is_none_or(|next| *next <= data[index]);
        if ends && run.len() >= SCRIPTS && run.len() > best.len() {
            let fits = run.iter().filter(|value| known.contains(value)).count();
            if fits * 10 >= run.len() * 8 {
                best = run;
            }
        }
    }
    // What stands before the list may ascend as well.
    let first = best.iter().position(|value| known.contains(value));
    best[first.unwrap_or(best.len())..].to_vec()
}

fn from_text(text: &str) -> Result<Tables> {
    let mut out = Tables::default();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim_start_matches('\u{feff}').trim();
        let mut words = line.split_whitespace();
        let kind = words.next().unwrap_or("#");
        if kind.starts_with('#') {
            continue;
        }
        let numbers: Result<Vec<i32>, _> = words.map(str::parse).collect();
        let numbers = numbers.with_context(|| format!("line {}", index + 1))?;
        match (kind, &numbers[..]) {
            ("place", [field, x, y]) => out.places.push(Place {
                field: *field,
                at: [*x, *y],
            }),
            ("music", pieces) => out.music.extend(pieces),
            ("scripts", scripts) => out.scripts.extend(scripts),
            _ => anyhow::bail!("line {}: {line:?}", index + 1),
        }
    }
    ensure!(out.scripts.len() <= 1000, "too many LF scenario IDs");
    let fields = out.places.iter().map(|place| place.field);
    ensure!(
        fields.clone().all(|field| (0..FIELDS).contains(&field)),
        "a field that is not 0 to 4"
    );
    Ok(out)
}

impl Tables {
    /// Looks in programs of the game's folder. `music` and `known` are the numbers of all
    /// pieces and scripts that are there.
    pub fn find(store: &Store, music: &BTreeSet<i32>, known: &BTreeSet<i32>) -> Self {
        let mut out = Self::default();
        match store.beside(FILE, LARGEST) {
            Ok(Some(text)) => match from_text(&String::from_utf8_lossy(&text)) {
                Ok(tables) => out = tables,
                Err(error) => log::warn!("Leaf: {FILE}: {error:#}"),
            },
            Ok(None) => {}
            Err(error) => log::warn!("Leaf: {FILE}: {error:#}"),
        }
        for name in store.programs() {
            let data = match store.beside(name, LARGEST) {
                Ok(Some(data)) if data.starts_with(b"MZ") => numbers(&data),
                Ok(_) => continue,
                Err(error) => {
                    log::warn!("Leaf: {name}: {error:#}");
                    continue;
                }
            };
            if out.places.is_empty() {
                out.places = places(&data).unwrap_or_default();
            }
            if out.music.is_empty() {
                out.music = order(&data, music);
            }
            if out.scripts.is_empty() {
                out.scripts = scripts(&data, known);
            }
        }
        // The native flag is indexed by the original table position.
        // A missing BGM entry must not shift the following unlocks.
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list that this test makes up.
    fn rows() -> Vec<i32> {
        let row = |index: i32| {
            // Two of them share a spot.
            let spot = if index < 9 { index } else { index - 1 };
            [spot % 5, 100 + 30 * spot, 590 - 20 * spot, spot]
        };
        let last = |index: i32| if index == 9 { row(8) } else { row(index) };
        (0..PLACES as i32).flat_map(last).collect()
    }

    #[test]
    fn places_are_known_by_their_shape() {
        let rows = rows();
        let data = [&[7, 0, 0, 0, 1, 300, 200][..], &rows, &[9, 9]].concat();
        let found = places(&data).unwrap();
        assert_eq!(found.len(), PLACES);
        assert_eq!(found[8], found[9]);
        assert_eq!((found[0].field, found[0].at), (0, [100, 590]));
        let mut broken = data.clone();
        broken[7 + 3] = 4;
        assert!(places(&broken).is_none());
        assert!(places(&data[..60]).is_none());
        assert!(places(&[0; 200]).is_none());
    }

    #[test]
    fn orders_are_known_by_what_is_there() {
        let known: BTreeSet<i32> = (0..20).chain([50]).collect();
        let own: Vec<i32> = (0..20).map(|index| index * 7 % 20).chain([50]).collect();
        let up: Vec<i32> = (0..20).collect();
        let data = [&up[..], &[99, 5], &own, &[0, 77]].concat();
        assert_eq!(order(&data, &known), own);
        assert!(order(&up, &known).is_empty());
        let numbers: BTreeSet<i32> = (0..300).map(|index| index * 10 + 1).collect();
        let list: Vec<i32> = numbers.iter().copied().skip(5).collect();
        let data = [&[900, 3][..], &list, &[2, 1]].concat();
        assert_eq!(scripts(&data, &numbers), list);
        assert!(scripts(&data, &BTreeSet::new()).is_empty());
    }

    #[test]
    fn a_text_may_stand_in() {
        let text = "# mine\nplace 1 400 300\nplace 4 500 200\nmusic 5 10 7\n";
        let tables = from_text(text).unwrap();
        assert_eq!(tables.places[1].at, [500, 200]);
        assert_eq!(tables.music, [5, 10, 7]);
        assert!(from_text("place 9 1 1").is_err());
        assert!(from_text("place 1 one 1").is_err());
        assert!(from_text("what 1").is_err());
    }
}
