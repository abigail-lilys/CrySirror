// SPDX-License-Identifier: MPL-2.0
//! Native extension records emitted by the 0302 text writer at x86
//! 0x51d6f4, 0x51de04 and 0x51e725. Only these writer-specific line
//! layouts are read here. Standard .X is parsed by crysirror-scene.
//! Identifiers retain their original bytes, including Shift-JIS names.
use anyhow::{Context, Result, ensure};

#[derive(Debug, PartialEq)]
pub struct Track<T> {
    pub set: Vec<u8>,
    pub name: Vec<u8>,
    pub target: Vec<u8>,
    pub data: T,
}

#[derive(Debug, PartialEq)]
pub struct MaterialKey {
    pub time: i32,
    pub diffuse: [f32; 4],
    pub power: f32,
    pub specular: [f32; 3],
    pub emissive: [f32; 3],
}

#[derive(Debug, PartialEq)]
pub struct LightKey {
    pub time: i32,
    pub color: [f32; 3],
    pub scalar: f32,
    pub pair: [f32; 2],
}

#[derive(Debug, PartialEq)]
pub enum TextureMode {
    Manual,
    Loop,
    Once,
    Random1,
    Random2,
    ScrollX,
    ScrollY,
    Raster,
}

#[derive(Debug, PartialEq)]
pub struct TextureControl {
    pub mode: TextureMode,
    pub patterns: [i32; 2],
    pub direction: i32,
    pub start: i32,
    pub end: i32,
    pub wait: i32,
    pub stop: i32,
    pub parameters: [i32; 2],
}

#[derive(Debug, Default)]
pub struct Tracks {
    pub materials: Vec<Track<Vec<MaterialKey>>>,
    pub lights: Vec<Track<Vec<LightKey>>>,
    pub textures: Vec<Track<TextureControl>>,
}

struct Lines<'a>(std::slice::Split<'a, u8, fn(&u8) -> bool>);
impl<'a> Lines<'a> {
    fn read(&mut self) -> Option<&'a [u8]> {
        for line in &mut self.0 {
            let line = line
                .split_at(
                    line.windows(2)
                        .position(|w| w == b"//")
                        .unwrap_or(line.len()),
                )
                .0
                .trim_ascii();
            if !line.is_empty() {
                return Some(line);
            }
        }
        None
    }
    fn line(&mut self) -> Result<&'a [u8]> {
        self.read().context("truncated ILLUSION extension")
    }
    fn int(&mut self) -> Result<i32> {
        let line = self
            .line()?
            .strip_suffix(b";")
            .context("missing ILLUSION integer terminator")?;
        Ok(std::str::from_utf8(line.trim_ascii())?.parse()?)
    }
    fn floats<const N: usize>(&mut self) -> Result<[f32; N]> {
        let line = self.line()?;
        ensure!(line.ends_with(b";"), "missing ILLUSION key terminator");
        let mut fields = line.split(|&b| b == b';');
        let mut values = [0.; N];
        for v in &mut values {
            *v = std::str::from_utf8(fields.next().context("short ILLUSION key")?.trim_ascii())?
                .parse::<f32>()?;
            ensure!(v.is_finite(), "nonfinite ILLUSION key");
        }
        ensure!(
            fields.all(|x| x.trim_ascii().is_empty()),
            "extra ILLUSION key data"
        );
        Ok(values)
    }
    fn keys<T>(
        &mut self,
        ty: &[u8],
        mut read: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut keys = Vec::new();
        loop {
            let line = self.line()?;
            if line == b"}" {
                break;
            }
            ensure!(
                header(line, ty).is_some() && keys.len() < 65_536,
                "invalid ILLUSION key block"
            );
            keys.push(read(self)?);
            ensure!(self.line()? == b"}", "missing ILLUSION key terminator");
        }
        Ok(keys)
    }
}

fn header<'a>(line: &'a [u8], ty: &[u8]) -> Option<&'a [u8]> {
    let rest = line.strip_prefix(ty)?;
    if !rest.first().is_some_and(u8::is_ascii_whitespace) {
        return None;
    }
    Some(rest.strip_suffix(b"{")?.trim_ascii())
}

impl Tracks {
    /// The exporter's three independent sets can follow a mesh or appear
    /// in their own .X document. No implicit playback mode is selected.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.starts_with(b"xof 0302txt 0032") && bytes.len() <= 64 << 20,
            "expected a legacy 0302 text document"
        );
        let mut lines = Lines(bytes[16..].split(|&b| b == b'\n'));
        let mut tracks = Self::default();
        while let Some(line) = lines.read() {
            let Some((ty, set)) = [
                (
                    b"MaterialAnimation".as_slice(),
                    b"MaterialAnimationSet".as_slice(),
                ),
                (b"LightAnimation", b"LightAnimationSet"),
                (b"TextureAnimation", b"TextureAnimationSet"),
            ]
            .into_iter()
            .find_map(|(ty, label)| header(line, label).map(|set| (ty, set))) else {
                continue;
            };
            ensure!(set.len() <= 1024, "ILLUSION set name too long");
            loop {
                let line = lines.line()?;
                if line == b"}" {
                    break;
                }
                ensure!(
                    tracks.materials.len() + tracks.lights.len() + tracks.textures.len() < 4096,
                    "too many ILLUSION tracks"
                );
                let name = header(line, ty).context("invalid ILLUSION track header")?;
                let target = lines
                    .line()?
                    .strip_prefix(b"{")
                    .and_then(|v| v.strip_suffix(b"}"))
                    .context("missing ILLUSION track target")?
                    .trim_ascii();
                ensure!(
                    !target.is_empty() && target.len() <= 1024 && name.len() <= 1024,
                    "invalid ILLUSION track name"
                );
                let (set, name, target) = (set.to_vec(), name.to_vec(), target.to_vec());
                match ty {
                    b"MaterialAnimation" => {
                        let data = lines.keys(b"MaterialAnimationKey", |r| {
                            Ok(MaterialKey {
                                time: r.int()?,
                                diffuse: r.floats()?,
                                power: r.floats::<1>()?[0],
                                specular: r.floats()?,
                                emissive: r.floats()?,
                            })
                        })?;
                        tracks.materials.push(Track {
                            set,
                            name,
                            target,
                            data,
                        });
                    }
                    b"LightAnimation" => {
                        let data = lines.keys(b"LightAnimationKey", |r| {
                            Ok(LightKey {
                                time: r.int()?,
                                color: r.floats()?,
                                scalar: r.floats::<1>()?[0],
                                pair: r.floats()?,
                            })
                        })?;
                        tracks.lights.push(Track {
                            set,
                            name,
                            target,
                            data,
                        });
                    }
                    _ => {
                        let mode = match lines.int()? {
                            0 => TextureMode::Manual,
                            1 => TextureMode::Loop,
                            2 => TextureMode::Once,
                            3 => TextureMode::Random1,
                            4 => TextureMode::Random2,
                            5 => TextureMode::ScrollX,
                            6 => TextureMode::ScrollY,
                            7 => TextureMode::Raster,
                            _ => anyhow::bail!("unknown ILLUSION texture control mode"),
                        };
                        let data = TextureControl {
                            mode,
                            patterns: [lines.int()?, lines.int()?],
                            direction: lines.int()?,
                            start: lines.int()?,
                            end: lines.int()?,
                            wait: lines.int()?,
                            stop: lines.int()?,
                            parameters: [lines.int()?, lines.int()?],
                        };
                        ensure!(
                            lines.line()? == b"}",
                            "missing ILLUSION texture control terminator"
                        );
                        tracks.textures.push(Track {
                            set,
                            name,
                            target,
                            data,
                        });
                    }
                }
            }
        }
        Ok(tracks)
    }
}
