// SPDX-License-Identifier: MPL-2.0
//! Typed compute texture bindings are local to a shader and kernel. A global
//! name resolves at dispatch, including when a CommandBuffer changes it.
use crate::native::{
    Engine, R,
    bind::{material, props, rendertexture},
    gfx::Pixels,
    host,
};
use crysirror_dotnet::clr::Value;
use crysirror_dxbc::compute as cs;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) enum Binding {
    Direct { id: i32, mip: i32, element: i32 },
    Global(i32),
}
impl Binding {
    pub(crate) fn references(&self, target: i32) -> bool {
        matches!(self,Self::Direct{id,..} if *id==target)
    }
}

pub(in crate::native::bind) fn set(e: &Engine, a: &[Value], target: Option<i32>) -> R<()> {
    let shader = e.world()?.id(&a[0])?;
    let key = (shader, a[1].as_i32()?, a[2].as_i32()?);
    let mip = a.get(4).map(Value::as_i32).transpose()?.unwrap_or(0);
    let element = a.get(5).map(Value::as_i32).transpose()?.unwrap_or(0);
    let mut g = e.gfx()?;
    if let Some(id) = target {
        g.compute_textures
            .insert(key, Binding::Direct { id, mip, element });
    } else {
        g.compute_textures.remove(&key);
    }
    Ok(())
}
pub(in crate::native::bind) fn set_global(e: &Engine, a: &[Value]) -> R<()> {
    let shader = e.world()?.id(&a[0])?;
    e.gfx()?.compute_textures.insert(
        (shader, a[1].as_i32()?, a[2].as_i32()?),
        Binding::Global(a[3].as_i32()?),
    );
    Ok(())
}

#[derive(Clone)]
pub(crate) struct Level {
    revision: u64,
    width: u32,
    height: u32,
    layers: Option<u32>,
    channels: u8,
    // A single texel represents a uniform full-target clear.
    pixels: Arc<Vec<[u32; 4]>>,
    encoding: cs::Encoding,
}

fn rgba(p: [u32; 4]) -> [u8; 4] {
    p.map(|x| (f32::from_bits(x).clamp(0., 1.) * 255.).round_ties_even() as u8)
}

fn unpack(p: &Pixels) -> Vec<[u32; 4]> {
    p.rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|v| v.map(|x| (f32::from(x) / 255.).to_bits()))
        .collect()
}

fn graphics_format(f: &crate::managed::Fields) -> i64 {
    f.int("m_GraphicsFormat")
        .or_else(|| f.int("m_ColorFormat"))
        .unwrap_or_else(|| match f.int("m_Format") {
            Some(2) => 48,
            Some(13) => 46,
            Some(15) => 45,
            Some(11) => 52,
            Some(12) => 50,
            Some(14) => 49,
            Some(0 | 7) | None => 8,
            _ => -1,
        })
}

fn color_layout(fmt: i64, flags: i64) -> Option<(cs::Encoding, u8)> {
    if flags & 4 != 0 {
        return None;
    }
    Some(match fmt {
        8 => (cs::Encoding::Unorm8, 4),
        45 | 46 | 48 => (cs::Encoding::Half, (fmt - 44) as u8),
        49 | 50 | 52 => (cs::Encoding::Float, (fmt - 48) as u8),
        _ => return None,
    })
}

impl Level {
    pub(in crate::native::bind) fn clear(e: &Engine, id: i32, color: [f32; 4]) -> R<Option<Self>> {
        props::with_fields(e, id, |f, _| {
            let flags = f.int("m_Flags").unwrap_or(0);
            let (encoding, channels) = color_layout(graphics_format(f), flags)?;
            let layers = match f.int("m_Dimension").unwrap_or(2) {
                2 => None,
                5 => Some(
                    u32::try_from(f.int("m_VolumeDepth").unwrap_or(1))
                        .ok()
                        .filter(|n| (1..=2048).contains(n))?,
                ),
                _ => return None,
            };
            if layers.is_none() && encoding == cs::Encoding::Unorm8 {
                return None;
            }
            let mut p = color.map(|x| encoding.encode(x.to_bits()));
            if channels < 4 {
                p[channels as usize..].fill(0);
                p[3] = 1f32.to_bits();
            }
            Some(Self {
                revision: 0,
                width: 0,
                height: 0,
                layers,
                channels,
                pixels: Arc::new(vec![p]),
                encoding,
            })
        })
    }
    pub(in crate::native::bind) fn with_preview(mut self, p: &Pixels) -> Self {
        self.width = p.width;
        self.height = p.height;
        self.revision = p.revision;
        self
    }

    /// Preserve full range when reading a floating-point UAV. Convert to
    /// the renderer's display encoding only for explicitly lower-bit reads.
    pub(in crate::native::bind) fn capture(
        &self,
        region: Option<[i32; 6]>,
        format: Option<i32>,
    ) -> R<Option<(Vec<Vec<u8>>, [i32; 3])>> {
        let (w, h, d) = (
            self.width as i32,
            self.height as i32,
            self.layers.unwrap_or(1) as i32,
        );
        let [x, rw, y, rh, z, depth] = region.unwrap_or([0, w, 0, h, 0, d]);
        if [(x, rw, w), (y, rh, h), (z, depth, d)]
            .iter()
            .any(|&(a, n, m)| a < 0 || n <= 0 || a > m - n)
        {
            return Ok(None);
        }
        let fmt = format.unwrap_or(match self.channels {
            _ if self.encoding == cs::Encoding::Unorm8 => 4,
            _ if self.encoding == cs::Encoding::Half => 15 + self.channels.ilog2() as i32,
            1 => 18,
            2 => 19,
            _ => 20,
        });
        let size = (rw as usize)
            .checked_mul(rh as usize)
            .and_then(|n| n.checked_mul(depth as usize))
            .and_then(|n| n.checked_mul(16));
        if size.is_none_or(|bytes| bytes > 128 * 1024 * 1024) {
            return Err(host("compute texture readback too large"));
        }
        let mut result = Vec::new();
        for layer in z..z + depth {
            let mut block = Vec::new();
            for row in y..y + rh {
                let start = (layer as usize * h as usize + (h - 1 - row) as usize) * w as usize
                    + x as usize;
                for index in start..start + rw as usize {
                    let p = self.pixels[if self.pixels.len() == 1 { 0 } else { index }];
                    match fmt {
                        18..=20 => {
                            for word in &p[..1usize << (fmt - 18)] {
                                block.extend(word.to_le_bytes());
                            }
                        }
                        15..=17 => {
                            for word in &p[..1usize << (fmt - 15)] {
                                block.extend(
                                    half::f16::from_f32(f32::from_bits(*word)).to_le_bytes(),
                                );
                            }
                        }
                        _ => block.extend(rgba(p)),
                    }
                }
            }
            result.push(if matches!(fmt, 15..=20) {
                block
            } else {
                material::textures::encode_texels(&block, fmt)?
            });
        }
        Ok(Some((result, [rw, rh, depth])))
    }
}

pub(in crate::native::bind) fn stored(e: &Engine, id: i32, mip: i32) -> R<Option<Level>> {
    let g = e.gfx()?;
    let Some(chain) = g.mip_chains.get(&id) else {
        return Ok(None);
    };
    let p = if mip == 0 {
        g.textures.get(&id)
    } else {
        chain.published.get(&(mip as u32))
    };
    Ok(chain
        .compute_levels
        .get(&(mip as u32))
        .filter(|s| p.is_some_and(|p| p.revision == s.revision))
        .cloned())
}

pub(super) struct View {
    id: i32,
    mip: i32,
    layers: Option<u32>,
    channels: u8,
    encoding: cs::Encoding,
    render: bool,
}

impl View {
    pub(super) fn resolve(
        e: &Engine,
        shader: i32,
        kernel: i32,
        key: &str,
        dim: i64,
        out: bool,
    ) -> R<Self> {
        let (id, mip, element) = {
            let mut g = e.gfx()?;
            let pid = g.property_id(key);
            match g
                .compute_textures
                .get(&(shader, kernel, pid))
                .copied()
                .unwrap_or(Binding::Global(pid))
            {
                Binding::Direct { id, mip, element } => (id, mip, element),
                Binding::Global(prop) => {
                    let name = g
                        .registered_property_name(prop)
                        .ok_or_else(|| host("unknown global texture property"))?;
                    (
                        *g.global_textures
                            .get(name)
                            .ok_or_else(|| host(format!("unbound compute texture {key}")))?,
                        0,
                        0,
                    )
                }
            }
        };
        if !matches!(element, 0 | 3) {
            return Err(host("compute depth/stencil element unsupported"));
        }
        let class = e.world()?.obj(id)?.class;
        let render = rendertexture::is_render_texture(class);
        let (dimension, layers, flags, samples, fmt) = props::with_fields(e, id, |f, _| {
            (
                f.int("m_Dimension")
                    .unwrap_or(if class == 187 { 5 } else { 2 }),
                f.int("m_VolumeDepth")
                    .or_else(|| f.int("m_Depth"))
                    .unwrap_or(1),
                f.int("m_Flags").unwrap_or(0),
                f.int("m_AntiAliasing").unwrap_or(1),
                graphics_format(f),
            )
        })?;
        if !matches!(dim, 2 | 5)
            || dim != dimension
            || samples != 1
            || (!render && !matches!(class, 28 | 187))
        {
            return Err(host(format!(
                "unsupported compute texture dimension for {key}"
            )));
        }
        if out && (!render || flags & 16 == 0) {
            return Err(host(format!("compute output {key} needs random write")));
        }
        let (encoding, channels) = if render {
            color_layout(fmt, flags)
                .ok_or_else(|| host(format!("unsupported render texture format {fmt} for {key}")))?
        } else {
            (cs::Encoding::Unorm8, 4)
        };
        let layers = if dim == 5 {
            if !(1..=2048).contains(&layers) {
                return Err(host("invalid compute array layers"));
            }
            Some(layers as u32)
        } else {
            None
        };
        // Unity binds the full SRV for reads. mipLevel selects a UAV view.
        let mip = if out { mip } else { 0 };
        if mip < 0 || mip >= material::mips::count(e, id)? {
            return Err(host("compute mip outside texture"));
        }
        Ok(Self {
            id,
            mip,
            layers,
            channels,
            encoding,
            render,
        })
    }

    pub(super) fn resource(&self) -> (i32,i32) {
        (self.id,self.mip)
    }
    pub(super) fn snapshot(&self, e: &Engine, out: bool, budget: &mut usize) -> R<cs::Image> {
        let id = self.id;
        let count = if out {
            1
        } else {
            material::mips::count(e, id)?
        };
        if !(1..=32).contains(&count) {
            return Err(host("compute texture mip count"));
        }
        let mut levels = Vec::new();
        let (mut width, mut height) = (0, 0);
        for mip in self.mip..self.mip + count {
            let (w, h) = material::mips::size(e, id, mip)?;
            if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) {
                return Err(host("compute texture extent"));
            }
            let n = (w as usize * h as usize)
                .checked_mul(self.layers.unwrap_or(1) as usize)
                .ok_or_else(|| host("image extent overflow"))?;
            *budget = budget
                .checked_sub(
                    n.checked_mul(16)
                        .ok_or_else(|| host("image extent overflow"))?,
                )
                .ok_or_else(|| host("software dispatch scratch limit"))?;
            if mip == self.mip {
                width = w as u32;
                height = h as u32;
            }
            let pixels = if let Some(old) = stored(e, id, mip)? {
                if old.encoding != self.encoding
                    || old.layers != self.layers
                    || old.channels != self.channels
                    || old.width != w as u32
                    || old.height != h as u32
                {
                    return Err(host("stale compute texture descriptor"));
                }
                if old.pixels.len() == 1 {
                    vec![old.pixels[0]; n]
                } else {
                    old.pixels.as_ref().clone()
                }
            } else if !self.render && self.layers.is_some() {
                let g = e.gfx()?;
                let (_, p) = g
                    .volumes
                    .get(&id)
                    .and_then(|v| v.published_level(mip))
                    .ok_or_else(|| host("missing published texture array"))?;
                p.iter()
                    .map(|v| v.map(|x| (f32::from(x) / 255.).to_bits()))
                    .collect()
            } else if self.render && out {
                // A dispatch can still fail after binding. Do not allocate or
                // invalidate the live target before the kernel succeeds.
                let g = e.gfx()?;
                let preview = if mip == 0 {
                    g.textures.get(&id)
                } else {
                    g.mip_chains
                        .get(&id)
                        .and_then(|c| c.published.get(&(mip as u32)))
                };
                match preview {
                    None => vec![[0; 4]; n],
                    Some(p) if self.layers.is_none() => unpack(p),
                    Some(p) if p.rgba.iter().all(|&b| b == 0) => vec![[0; 4]; n],
                    _ => return Err(host("missing render array slices")),
                }
            } else {
                if self.layers.is_some() {
                    return Err(host("missing render array slices"));
                }
                let p = material::mips::published(e, id, mip)?;
                unpack(&p)
            };
            levels.push(pixels);
        }
        Ok(cs::Image {
            width,
            height,
            layers: self.layers,
            channels: self.channels,
            encoding: self.encoding,
            levels,
        })
    }

    pub(super) fn publish(self, e: &Engine, mut image: cs::Image) -> R<()> {
        let mut data = image
            .levels
            .pop()
            .ok_or_else(|| host("empty image result"))?;
        let (width, height) = (image.width, image.height);
        if self.channels < 4 {
            for pixel in &mut data {
                pixel[self.channels as usize..].fill(0);
                pixel[3] = 1f32.to_bits();
            }
        }
        let p = Pixels {
            width,
            height,
            rgba: data[..width as usize * height as usize]
                .iter()
                .copied()
                .flat_map(rgba)
                .collect::<Vec<_>>()
                .into(),
            revision: 0,
        };
        let mip = self.mip as u32;
        if mip > 0 {
            rendertexture::ensure_pixels(e, self.id)?;
        }
        material::mips::copy_levels(e, self.id, vec![(mip, p)])?;
        if self.layers.is_some() || self.encoding != cs::Encoding::Unorm8 {
            let mut g = e.gfx()?;
            let revision = if mip == 0 {
                g.textures[&self.id].revision
            } else {
                g.mip_chains[&self.id].published[&mip].revision
            };
            g.mip_chains
                .entry(self.id)
                .or_default()
                .compute_levels
                .insert(
                    mip,
                    Level {
                        width,
                        height,
                        revision,
                        layers: self.layers,
                        channels: self.channels,
                        pixels: Arc::new(data),
                        encoding: self.encoding,
                    },
                );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
