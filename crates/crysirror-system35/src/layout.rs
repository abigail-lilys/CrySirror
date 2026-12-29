//! What the files of an installed game are, by name alone.

use crate::io::Kind;

const SAVES: usize = 26;

/// One volume of an archive family.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub kind: Kind,
    /// Zero for the volume that ends in A.
    pub number: u8,
    pub name: String,
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub volumes: Vec<Volume>,
    /// Symbol file of System 3.9.
    pub symbols: Option<String>,
    /// Loop points of the music archive.
    pub loop_table: Option<String>,
    /// List of files that stand for the tracks of the disc.
    pub playlist: Option<String>,
    pub save_names: Vec<String>,
}

fn has_ending(name: &str, ending: &str) -> bool {
    name.len()
        .checked_sub(ending.len())
        .and_then(|at| name.get(at..))
        .is_some_and(|e| e.eq_ignore_ascii_case(ending))
}

impl Layout {
    /// Sort the names of a game folder. `None` without a scenario archive.
    pub fn scan<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut out = Self::default();
        let (mut base, mut old_saves) = (None, false);
        let mut names: Vec<&str> = names.into_iter().collect();
        names.sort_unstable();
        for name in names {
            let is = |other: &str| name.eq_ignore_ascii_case(other);
            if is("adisk.ald") {
                out.volumes.push(Volume {
                    kind: Kind::Scenario,
                    number: 0,
                    name: name.into(),
                });
            } else if is("System39.ain") {
                out.symbols = Some(name.into());
            } else if is("playlist.txt") || is("_inmm.ini") && out.playlist.is_none() {
                out.playlist = Some(name.into());
            } else if has_ending(name, ".bgi") {
                out.loop_table = Some(name.into());
            } else if has_ending(name, "sleep.asd") && name.len() == 10 {
                old_saves = true;
            } else if has_ending(name, ".ald") {
                let mut tail = name[..name.len() - 4].chars().rev();
                let (Some(volume), Some(family)) = (tail.next(), tail.next()) else {
                    continue;
                };
                let kind = match family.to_ascii_uppercase() {
                    'S' => Kind::Scenario,
                    'G' => Kind::Graphics,
                    'W' => Kind::Wave,
                    'M' => Kind::Midi,
                    'D' => Kind::Data,
                    'R' => Kind::Resource,
                    'B' => Kind::Music,
                    _ => continue,
                };
                if !volume.is_ascii_alphabetic() {
                    continue;
                }
                if kind == Kind::Scenario && base.is_none() {
                    base = Some(&name[..name.len() - 5]);
                }
                let number = volume.to_ascii_uppercase() as u8 - b'A';
                out.volumes.push(Volume {
                    kind,
                    number,
                    name: name.into(),
                });
            }
        }
        if !out.volumes.iter().any(|v| v.kind == Kind::Scenario) {
            return None;
        }
        out.save_names = (0..SAVES as u8)
            .map(|i| match base {
                // The save letter follows the case of the archive's letter.
                Some(b) if !old_saves => {
                    let first = if b.ends_with('S') { b'A' } else { b'a' };
                    format!("{b}{}.asd", (first + i) as char)
                }
                _ => format!("{}sleep.asd", (b'a' + i) as char),
            })
            .collect();
        Some(out)
    }
}

/// Whether an archive's first entry is a scenario page of these engines.
/// `read` fills a buffer from an offset and tells whether it could.
pub fn has_scenario(mut read: impl FnMut(u64, &mut [u8]) -> bool) -> bool {
    let mut head = [0; 6];
    if !read(0, &mut head) {
        return false;
    }
    // Sector of the first entry, in 256 bytes.
    let entry = u64::from(u32::from_le_bytes([0, head[3], head[4], head[5]]));
    let (mut size, mut tag) = ([0; 4], [0; 4]);
    entry != 0
        && read(entry, &mut size)
        && read(entry + u64::from(u32::from_le_bytes(size)), &mut tag)
        && matches!(&tag, b"S350" | b"S351" | b"153S" | b"S360" | b"S380")
}

/// Files of the disc tracks, index one based. The first line is a title, or
/// the data track, and each line after it is a track from the second on.
pub fn playlist(text: &str) -> Vec<String> {
    let mut out = vec![String::new(); 2];
    out.extend(text.lines().skip(1).map(|l| l.trim().replace('\\', "/")));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_volumes_and_saves() {
        let names = [
            "GameSB.ALD",
            "gamesa.ald",
            "gameGA.ald",
            "gameWA.ald",
            "system39.AIN",
            "tune.bgi",
            "x.ald",
            "読めS1.ald",
        ];
        let l = Layout::scan(names).unwrap();
        let has = |k, n, f: &str| {
            l.volumes.contains(&Volume {
                kind: k,
                number: n,
                name: f.into(),
            })
        };
        assert_eq!(l.volumes.len(), 4);
        assert!(
            has(Kind::Scenario, 1, "GameSB.ALD")
                && has(Kind::Scenario, 0, "gamesa.ald")
                && has(Kind::Wave, 0, "gameWA.ald")
        );
        assert_eq!(
            (l.symbols.as_deref(), l.loop_table.as_deref()),
            (Some("system39.AIN"), Some("tune.bgi"))
        );
        assert_eq!(
            (l.save_names[0].as_str(), l.save_names[25].as_str()),
            ("GameSA.asd", "GameSZ.asd")
        );
        assert_eq!(
            Layout::scan(["adisk.ald", "bSLEEP.asd"])
                .unwrap()
                .save_names[1],
            "bsleep.asd"
        );
        assert!(Layout::scan(["gameGA.ald", "System40.ini"]).is_none());
    }
    #[test]
    fn tracks_start_at_two() {
        assert_eq!(
            playlist("title\r\nBGM\\02.wav\r\n\r\n"),
            ["", "", "BGM/02.wav", ""]
        );
    }
}
