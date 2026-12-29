// SPDX-License-Identifier: MPL-2.0
//! Scenario registrations at 0x187780 cases 33 through 35. Keep logical
//! coordinates until the owner binds them to a display.
use super::*;

#[derive(Default)]
pub(crate) struct Tables {
    lists: BTreeMap<(u8, u16), Box<[u8]>>,
    triangles: Vec<Box<[[i16; 6]]>>,
    bytes: usize,
}

impl Tables {
    pub(super) fn load(game: &Harmonia, cx: &DecodeContext) -> Result<Self> {
        let mut tables = Self::default();
        if game.lb_en()
            && let Some(id) = game.scripts.resolve("_quake")
        {
            let bytes = crysirror_resource::read_all(&*game.scripts.open(id, cx)?, 1 << 20)?;
            let mut pc = 0;
            while pc < bytes.len() {
                let r = game.record(&bytes, pc)?;
                ensure!(r.opcode == 0x22, "invalid LB_EN _QUAKE");
                tables.register(r.opcode, r.operands)?;
                pc = r.next;
            }
        }
        Ok(tables)
    }
    pub(super) fn register(&mut self, opcode: u8, mut data: &[u8]) -> Result<()> {
        let id = word(&mut data)?;
        let replacing = self.lists.get(&(opcode, id)).map_or(0, |v| v.len());
        let bytes = self.bytes - replacing + data.len();
        ensure!(bytes <= 8 << 20, "LUCA motion table budget exceeded");
        if opcode == 0x23 {
            let count = word(&mut data)? as usize;
            ensure!(
                id as usize == self.triangles.len() && count * 12 == data.len(),
                "invalid LUCA triangle list"
            );
            let mut triangles = Vec::with_capacity(count);
            for _ in 0..count {
                let mut vertices = [0; 6];
                for n in &mut vertices {
                    *n = word(&mut data)? as i16;
                }
                triangles.push(vertices);
            }
            self.triangles.push(triangles.into_boxed_slice());
        } else {
            ensure!(id < 1000, "invalid LUCA motion list index");
            self.lists.insert((opcode, id), data.into());
        }
        self.bytes = bytes;
        Ok(())
    }

    // 0x1974C0 commits the last point, not the sum of the deltas.
    pub(crate) fn spline_end(&self, id: u16) -> Result<[i16; 2]> {
        let mut data = self
            .lists
            .get(&(0x21, id))
            .context("unregistered LUCA spline")?
            .as_ref();
        let mut point = [0, 0];
        while !data.is_empty() && word(&mut data)? != 0 {
            point = [word(&mut data)? as i16, word(&mut data)? as i16];
        }
        Ok(point)
    }
}

impl Tables {
    // 0x14EEA0 walks triples until a zero duration. Publish only complete
    // lists so a malformed tail cannot change a layer before failing.
    pub(crate) fn shake(&self, id: u16) -> Result<Vec<(u32, [i16; 2])>> {
        let mut data = self
            .lists
            .get(&(0x22, id))
            .context("unregistered LUCA shake list")?
            .as_ref();
        let mut points = Vec::new();
        let mut end = 0u32;
        while !data.is_empty() {
            let frames = word(&mut data)?;
            if frames == 0 {
                break;
            }
            ensure!(
                frames <= 32767 && points.len() < 4096,
                "invalid LUCA shake list length"
            );
            end += u32::from(frames);
            points.push((end, [word(&mut data)? as i16, word(&mut data)? as i16]));
        }
        ensure!(
            !points.is_empty() && data.is_empty(),
            "invalid LUCA shake list"
        );
        Ok(points)
    }
}
