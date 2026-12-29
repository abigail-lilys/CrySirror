// SPDX-License-Identifier: MPL-2.0
//! Typed SM5 texture views. Each level is tightly packed in x, y, slice order.
//! Stores use a single UAV level. SRV ld reads the mip from address.w even
//! for a two-dimensional resource (D3D11 functional specification, ld).
use super::*;
mod sampling;
pub use sampling::{AddressMode, Filter, Sampler};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Float,
    Half,
    Unorm8,
    Uint,
    Sint,
}

impl Encoding {
    /// Quantize at store time: a later typed load observes the converted value.
    pub fn encode(self, word: u32) -> u32 {
        match self {
            Self::Unorm8 => {
                let unit = f32::from_bits(word).max(0.).min(1.);
                ((unit * 255.).round_ties_even() / 255.).to_bits()
            }
            Self::Half => half::f16::from_f32(f32::from_bits(word)).to_f32().to_bits(),
            _ => word,
        }
    }
}

pub struct Image {
    pub width: u32,
    pub height: u32,
    /// None for Texture2D. A one-slice Texture2DArray remains an array.
    pub layers: Option<u32>,
    pub channels: u8,
    pub encoding: Encoding,
    pub levels: Vec<Vec<[u32; 4]>>,
}

#[derive(Default)]
pub struct Images {
    pub samplers: BTreeMap<u32, Sampler>,
    pub inputs: BTreeMap<u32, Image>,
    pub outputs: BTreeMap<u32, Image>,
}

impl Image {
    fn validate(&self, decl: &crate::decode::Instruction, output: bool) -> Result<()> {
        let dim = decl.controls & 31;
        ensure!(
            dim == if self.layers.is_some() { 8 } else { 3 },
            "texture dimension mismatch"
        );
        let [ret] = decl.extra[..] else {
            bail!("expected typed return declaration")
        };
        let kind = ret & 15;
        ensure!(
            ret == kind * 0x1111
                && match self.encoding {
                    Encoding::Float | Encoding::Half => kind == 5,
                    Encoding::Unorm8 => matches!(kind, 1 | 5),
                    Encoding::Uint => kind == 4,
                    Encoding::Sint => kind == 3,
                },
            "incompatible typed view {ret:x}"
        );
        let count = self.layers.unwrap_or(1);
        ensure!(
            self.width > 0 && self.height > 0 && count > 0 && matches!(self.channels, 1..=4),
            "empty texture"
        );
        let max = self.width.max(self.height).ilog2() + 1;
        ensure!(
            !self.levels.is_empty()
                && self.levels.len() <= max as usize
                && (!output || self.levels.len() == 1),
            "invalid mip count"
        );
        for (n, level) in self.levels.iter().enumerate() {
            let (w, h) = self.size(n);
            ensure!(
                w.checked_mul(h).and_then(|v| v.checked_mul(count as usize)) == Some(level.len()),
                "typed image extent"
            );
        }
        Ok(())
    }
    fn size(&self, n: usize) -> (usize, usize) {
        (
            (self.width >> n).max(1) as usize,
            (self.height >> n).max(1) as usize,
        )
    }
    fn address(&self, coord: Vec4, n: usize) -> Option<usize> {
        self.levels.get(n)?;
        let (w, h) = self.size(n);
        let x = coord[0] as usize;
        let y = coord[1] as usize;
        let z = if self.layers.is_some() { coord[2] } else { 0 };
        if x >= w || y >= h || z >= self.layers.unwrap_or(1) {
            return None;
        }
        Some((z as usize * h + y) * w + x)
    }
    fn load(&self, coord: Vec4, n: usize) -> Vec4 {
        let mut pixel = self
            .address(coord, n)
            .map(|k| self.levels[n][k])
            .unwrap_or_default();
        if self.channels < 4 {
            pixel[self.channels as usize..].fill(0);
            pixel[3] = match self.encoding {
                Encoding::Float | Encoding::Half | Encoding::Unorm8 => 1f32.to_bits(),
                _ => 1,
            };
        }
        pixel
    }
    fn store(&mut self, coord: Vec4, v: Vec4) {
        let Some(k) = self.address(coord, 0) else {
            return;
        };
        for c in 0..self.channels as usize {
            self.levels[0][k][c] = self.encoding.encode(v[c]);
        }
    }
}

#[derive(Default)]
pub(super) struct Declarations {
    pub(super) samplers: std::collections::BTreeSet<u32>,
    inputs: std::collections::BTreeSet<u32>,
    outputs: std::collections::BTreeSet<u32>,
}

impl Declarations {
    pub(super) fn declare(
        &mut self,
        i: &crate::decode::Instruction,
        b: &Bindings,
        images: &Images,
    ) -> Result<()> {
        let r = i.operands.first().context("missing texture register")?;
        let slot = r.reg();
        let output = i.opcode == 156;
        let map = if output {
            ensure!(
                r.ty == Reg::Uav && !b.outputs.contains_key(&slot) && self.outputs.insert(slot),
                "duplicate or invalid u{slot}"
            );
            &images.outputs
        } else {
            ensure!(
                r.ty == Reg::Resource && !b.inputs.contains_key(&slot) && self.inputs.insert(slot),
                "duplicate or invalid t{slot}"
            );
            &images.inputs
        };
        map.get(&slot)
            .context("missing typed image")?
            .validate(i, output)
    }

    pub(super) fn atomic<'a>(
        &self,
        images: &'a mut Images,
        slot: u32,
        coord: Vec4,
    ) -> Result<Option<&'a mut u32>> {
        ensure!(
            self.outputs.contains(&slot),
            "undeclared typed atomic output"
        );
        let img = images
            .outputs
            .get_mut(&slot)
            .context("missing atomic image")?;
        ensure!(
            img.channels == 1 && matches!(img.encoding, Encoding::Uint | Encoding::Sint),
            "atomic access requires r32uint or r32sint"
        );
        Ok(img.address(coord, 0).map(|k| &mut img.levels[0][k][0]))
    }

    pub(super) fn access(
        &self,
        t: &mut Thread<'_>,
        i: &crate::decode::Instruction,
        images: &mut Images,
    ) -> Result<()> {
        let [dst, addr, src] = i.operands.as_slice() else {
            bail!("texture operation arity")
        };
        let mut coord = t.read(addr)?;
        if i.opcode == 164 {
            ensure!(
                dst.ty == Reg::Uav && self.outputs.contains(&dst.reg()) && dst.mask() == 15,
                "invalid typed store"
            );
            let out = images
                .outputs
                .get_mut(&dst.reg())
                .context("missing texture UAV")?;
            out.store(coord, t.read(src)?);
            return Ok(());
        }
        let (image, mip) = if i.opcode == 45 {
            ensure!(
                src.ty == Reg::Resource && self.inputs.contains(&src.reg()),
                "undeclared SRV"
            );
            for lane in 0..2 {
                coord[lane] = coord[lane].wrapping_add_signed(i.offsets.0[lane] as i32);
            }
            (&images.inputs[&src.reg()], coord[3])
        } else {
            ensure!(
                src.ty == Reg::Uav && self.outputs.contains(&src.reg()),
                "undeclared UAV"
            );
            (&images.outputs[&src.reg()], 0)
        };
        let pixel = image.load(coord, mip as usize);
        t.write(dst, src.swizzle().map(|c| pixel[c as usize]))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn half_uav_rounds_on_each_store() {
        let mut view = super::Image {
            width: 1,
            height: 1,
            layers: None,
            channels: 2,
            encoding: super::Encoding::Half,
            levels: vec![vec![[0; 4]]],
        };
        view.store([0; 4], [1.00048828125f32, -0., -1., 0.].map(f32::to_bits));
        assert_eq!(view.load([0; 4], 0), [1f32, -0., 0., 1.].map(f32::to_bits));
    }

    use super::*;
    // LD on a 2D view ignores .z and reads .w. Give the two lanes
    // deliberately different values. Pixel and compute use the same stream.
    fn load_program(pixel: bool, mip: u32) -> Program {
        let mut code = vec![
            if pixel { 0x50u32 } else { 0x50050 },
            0,
            4 << 24 | 3 << 11 | 88,
            1 << 20 | 7 << 12 | 2,
            0,
            0x5555,
            2 << 24 | 104,
            1,
        ];
        if !pixel {
            code.extend([
                4 << 24 | 3 << 11 | 156,
                1 << 20 | 30 << 12 | 2,
                0,
                0x5555,
                4 << 24 | 155,
                2,
                1,
                1,
            ]);
        }
        code.extend([
            10 << 24 | 45,
            1 << 20 | 0xf2,
            0,
            4 << 12 | 2,
            0,
            0,
            37,
            mip,
            1 << 20 | 7 << 12 | 0xe46,
            0,
        ]);
        if !pixel {
            code.extend([
                6 << 24 | 164,
                1 << 20 | 30 << 12 | 0xf2,
                0,
                32 << 12 | 0xe46,
                1 << 20 | 0xe46,
                0,
            ]);
        }
        code.push(1 << 24 | 62);
        code[1] = code.len() as u32;
        crate::decode::decode(
            &code
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }
    fn bindings() -> Images {
        let mut b = Images::default();
        b.inputs.insert(
            0,
            Image {
                width: 2,
                height: 2,
                layers: None,
                channels: 4,
                encoding: Encoding::Float,
                levels: vec![vec![[15; 4]; 4], vec![[1, 2, 3, 4]]],
            },
        );
        b.outputs.insert(
            0,
            Image {
                width: 1,
                height: 1,
                layers: None,
                channels: 4,
                encoding: Encoding::Float,
                levels: vec![vec![[99; 4]]],
            },
        );
        b
    }
    #[test]
    fn typed_load_mip_oob_discard_and_invalid_extents() -> Result<()> {
        for (mip, expected) in [(0, [15; 4]), (1, [1, 2, 3, 4]), (2, [0; 4])] {
            let out = dispatch_resources(
                &load_program(false, mip),
                [1; 3],
                Bindings::default(),
                bindings(),
            )?;
            assert_eq!(out.images[&0].levels[0], vec![expected]);
        }
        let mut bad = bindings();
        bad.inputs.get_mut(&0).unwrap().levels[1].clear();
        assert!(
            dispatch_resources(&load_program(false, 1), [1; 3], Bindings::default(), bad).is_err()
        );
        let mut typed = load_program(false, 0);
        typed.instructions[0].opcode = 156;
        typed.instructions[0].operands[0].ty = Reg::Uav;
        typed.instructions[0].operands[0].indices[0].imm = 1;
        typed.instructions[4].opcode = 163;
        typed.instructions[4].operands[2].ty = Reg::Uav;
        typed.instructions[4].operands[2].indices[0].imm = 1;
        let mut b = bindings();
        let mut src = b.inputs.remove(&0).unwrap();
        src.levels.truncate(1);
        b.outputs.insert(1, src);
        let out = dispatch_resources(&typed, [1; 3], Bindings::default(), b)?;
        assert_eq!(out.images[&0].levels[0], vec![[15; 4]]);
        Ok(())
    }
    #[test]
    fn pixel_load_uses_fourth_component_for_mip() -> Result<()> {
        let shader = crate::Shader {
            program: load_program(true, 1),
            inputs: vec![],
            outputs: vec![],
        };
        let text = shader.to_wgsl(1, &crate::Linkage::default())?.wgsl;
        assert!(
            text.lines()
                .any(|l| l.contains("textureLoad(") && l.contains(".w)")),
            "{text}"
        );
        let module = naga::front::wgsl::parse_str(&text)?;
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)?;
        Ok(())
    }
}
