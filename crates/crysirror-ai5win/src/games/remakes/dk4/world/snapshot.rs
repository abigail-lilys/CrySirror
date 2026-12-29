//! 4e09a0 reads a saved town into the staging area. Selector 10
//! applies it to the loaded town. Never deserialize native pointers.
use super::*;

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let (b, next) = self
            .0
            .split_at_checked(n)
            .ok_or_else(|| error("short town save"))?;
        self.0 = next;
        Ok(b)
    }
    fn count(&mut self, limit: usize) -> R<usize> {
        let n = u(self.take(4)?, 0) as usize;
        if n > limit {
            return Err(error("town save count"));
        }
        Ok(n)
    }
    fn rows(&mut self, size: usize, limit: usize) -> R<std::slice::ChunksExact<'a, u8>> {
        let n = self.count(limit)?;
        Ok(self.take(n * size)?.chunks_exact(size))
    }
    fn grid(&mut self, shape: [i32; 2]) -> R<Vec<u8>> {
        let dims = [self.count(10240)?, self.count(10240)?];
        if dims != shape.map(|v| v as usize) {
            return Err(error("town save dimensions"));
        }
        let table = self.rows(156, 65536)?.collect::<Vec<_>>();
        self.take(2 * dims[0] * dims[1])?
            .chunks_exact(2)
            .map(|pair| {
                let i = u16::from_le_bytes([pair[0], pair[1]]) as usize;
                table
                    .get(i)
                    .map(|record| record[0])
                    .ok_or_else(|| error("town save cell"))
            })
            .collect()
    }
}
fn name(b: &[u8]) -> R<&[u8]> {
    let end = b
        .iter()
        .position(|&c| c == 0)
        .ok_or_else(|| error("town save name"))?;
    Ok(&b[..end])
}

impl Snapshot {
    pub(super) fn load(e: &Engine, map: &World, slot: u32) -> R<Self> {
        let key = format!("base{slot:02}.dat");
        let raw = e
            .read_save(&key)
            .or_else(|| e.read_save(&format!("SAVE_DK4/{key}")))
            .ok_or_else(|| error(&key))?;
        let mut r = Reader(&raw);
        let rows = r.rows(1321, 4096)?;
        if rows.len() != map.objects.len() {
            return Err(error("town save object count"));
        }
        let mut objects = map.objects.clone();
        let mut indices = vec![];
        for (o, row) in objects.iter_mut().zip(rows) {
            indices.push(u(row, 1305) as usize);
            o.name = name(&row[..1024])?.to_vec();
            o.pos = [1024, 1028, 1032].map(|i| f(row, i));
            if !o.pos.iter().all(|v| v.is_finite()) {
                return Err(error("town save position"));
            }
            o.angle = (u(row, 1036) as i32 as f32).to_radians();
            o.enabled = u(row, 1309) != 0;
            o.turnable = u(row, 1317) != 0;
            o.previous = None;
            o.clip = None;
            o.marker = if u(row, 1040) != 0 {
                let offset = f(row, 1044);
                if !offset.is_finite() {
                    return Err(error("town save marker"));
                }
                Some(Arc::new(Marker::load(e, name(&row[1048..1304])?, offset)?))
            } else {
                None
            };
        }
        let count = r.count(4096)?;
        let mut names = vec![];
        for _ in 0..count {
            let n = r.count(1024)?;
            names.push(name(r.take(n)?)?);
        }
        for (o, index) in objects.iter_mut().zip(indices) {
            let model = names
                .get(index)
                .ok_or_else(|| error("town save model index"))?;
            if !model.is_empty() {
                o.name = model.to_vec();
            }
        }
        for row in r.rows(272, 4096)? {
            let o = objects
                .get_mut(u(row, 0) as usize)
                .ok_or_else(|| error("town save object link"))?;
            o.id = u(row, 4);
            o.interactive = u(row, 268) != 0;
        }
        let solid = r.grid([map.width, map.height])?;
        let mut signs = vec![];
        for row in r.rows(272, 4096)? {
            let at = [256, 260, 264].map(|i| u(row, i) as i32);
            let marker = Arc::new(Marker::load(
                e,
                name(&row[..256])?,
                u(row, 268) as i32 as f32 * 0.1,
            )?);
            signs.push(Sign { at, marker });
        }
        let links = r.rows(8, 4096)?.map(|row| [u(row, 0), u(row, 4)]).collect();
        Ok(Self {
            ground: map.ground.clone(),
            objects,
            solid,
            links,
            signs,
            registered: vec![],
        })
    }
}
#[cfg(test)]
#[test]
fn dictionary_grid_rejects_bad_indices_and_lengths() {
    let mut b = vec![];
    for v in [2u32, 1, 2] {
        b.extend(v.to_le_bytes());
    }
    b.resize(12 + 312, 0);
    b[168] = 1;
    b.extend([1, 0, 0, 0]);
    assert_eq!(Reader(&b).grid([2, 1]).unwrap(), [1, 0]);
    assert!(Reader(&b).grid([1, 2]).is_err());
    b[324] = 2;
    assert!(Reader(&b).grid([2, 1]).is_err());
    assert!(Reader(&b[..327]).grid([2, 1]).is_err());
}
