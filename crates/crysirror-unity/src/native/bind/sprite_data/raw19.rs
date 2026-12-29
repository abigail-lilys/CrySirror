// SPDX-License-Identifier: MPL-2.0
//! Unity 2019.4 sprite raw vertex buffer ABI. All addresses are guest
//! allocation offsets. The serialized descriptor and stream packing remain
//! separate from the CPU presenter's editable channel views.
use super::*;

const ATTRIBUTES: usize = 14;
const STREAMS: usize = 4;
const MAX_BYTES: usize = 128 << 20;
// Retail 14B7F30, 1766450 and 14B8010; see 70F9D0 when adding an attribute.
const FORMAT_SIZE: [usize; 12] = [4, 2, 1, 1, 2, 2, 1, 1, 2, 2, 4, 4];
const DEFAULT_FORMAT: [(u8, u8); ATTRIBUTES] = [
    (0, 3),
    (0, 3),
    (0, 4),
    (2, 4),
    (0, 2),
    (0, 2),
    (0, 2),
    (0, 2),
    (0, 2),
    (0, 2),
    (0, 2),
    (0, 2),
    (0, 4),
    (10, 4),
];

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Descriptor {
    stream: u8,
    offset: u8,
    format: u8,
    dimension: u8,
}

impl Descriptor {
    fn named(k: usize) -> Self {
        let (format, dimension) = DEFAULT_FORMAT[k];
        Self {
            stream: u8::from(k >= 3),
            offset: 0,
            format,
            dimension,
        }
    }

    fn width(self) -> R<usize> {
        let dimension = usize::from(self.dimension & 0x0f);
        if dimension > 4 {
            return Err(host("invalid 2019 sprite channel dimension"));
        }
        let b = FORMAT_SIZE
            .get(usize::from(self.format))
            .ok_or_else(|| host("unsupported 2019 sprite channel format"))?;
        Ok(dimension * b)
    }

    fn active(self) -> bool {
        self.stream != 0 || self.offset != 0 || self.format != 0 || self.dimension != 0
    }
}

#[derive(Clone, Copy, Default)]
struct Stream {
    base: usize,
    pitch: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Layout {
    descriptors: [Descriptor; ATTRIBUTES],
    streams: [Stream; STREAMS],
    pub(super) count: usize,
    bytes: usize,
}

impl Layout {
    fn new(descriptors: [Descriptor; ATTRIBUTES], count: usize) -> R<Self> {
        let mut streams = [Stream::default(); STREAMS];
        for d in descriptors.into_iter().filter(|d| d.active()) {
            let k = usize::from(d.stream);
            let stream = streams
                .get_mut(k)
                .ok_or_else(|| host("invalid 2019 sprite stream index"))?;
            let width = d.width()?;
            if width == 0 || usize::from(d.offset) != stream.pitch {
                return Err(host("unsupported 2019 sprite attribute offset"));
            }
            stream.pitch += width;
        }
        let mut offset = 0;
        for stream in &mut streams {
            if stream.pitch == 0 {
                continue;
            }
            stream.base = offset;
            let end = offset + stream.pitch * count;
            if end > MAX_BYTES {
                return Err(host("2019 sprite vertex storage capacity exceeded"));
            }
            offset = end.next_multiple_of(16);
        }
        let bytes = streams
            .iter()
            .filter(|s| s.pitch != 0)
            .map(|s| s.base + s.pitch * count)
            .max()
            .unwrap_or(0);
        Ok(Self {
            descriptors,
            streams,
            count,
            bytes,
        })
    }

    fn repack(&self, count: usize, mask: u16) -> R<Self> {
        let mut descriptors = self.descriptors;
        let mut offsets = [0; STREAMS];
        for (k, d) in descriptors.iter_mut().enumerate() {
            if mask & (1 << k) != 0 {
                *d = Descriptor::named(k);
            }
            if d.active() {
                // Original additions use the default stream assignment for all
                // channels, but preserve the format/dimension of existing ones.
                if mask != 0 {
                    d.stream = Descriptor::named(k).stream;
                }
                let s = usize::from(d.stream);
                d.offset = offsets[s]
                    .try_into()
                    .map_err(|_| host("2019 sprite channel offset exceeds byte"))?;
                offsets[s] += d.width()?;
            }
        }
        Self::new(descriptors, count)
    }

    fn field(&self, k: usize) -> (Descriptor, Stream) {
        let d = self.descriptors[k];
        (d, self.streams[usize::from(d.stream)])
    }
}

pub(super) struct Raw {
    pointer: usize,
    layout: Layout,
}

impl Raw {
    fn new(vm: &mut Runtime, layout: Layout, bytes: &[u8]) -> R<Self> {
        if layout.bytes != bytes.len() {
            return Err(host(
                "2019 sprite vertex byte count does not match descriptors",
            ));
        }
        let pointer = if bytes.is_empty() {
            0
        } else {
            let p = vm.allocate_domain_storage(bytes.len(), 16)?;
            if let Err(err) = vm.write_native(p, bytes) {
                vm.release_domain_storage(p)?;
                return Err(err);
            }
            p
        };
        Ok(Self { pointer, layout })
    }

    pub(super) fn serialized(vm: &mut Runtime, f: &crate::managed::Fields) -> R<Option<Self>> {
        use crate::managed::Value;
        let Some(vd) = f.fields("m_RD").and_then(|rd| rd.fields("m_VertexData")) else {
            return Ok(None);
        };
        let Some(Value::Bytes(bytes)) = vd.get("m_DataSize") else {
            return Ok(None);
        };
        let n = vd
            .int("m_VertexCount")
            .ok_or_else(|| host("no 2019 sprite vertex count"))?;
        let n = count(i32::try_from(n).map_err(|_| host("invalid 2019 sprite count"))?)?;
        let descriptors = vd
            .array("m_Channels")
            .ok_or_else(|| host("missing 2019 sprite descriptors"))?;
        let mut decoded = [Descriptor::default(); ATTRIBUTES];
        if descriptors.len() != ATTRIBUTES {
            return Err(host("unsupported 2019 sprite descriptor count"));
        }
        for (d, wire) in decoded.iter_mut().zip(descriptors) {
            let Value::Struct(wire) = wire else {
                return Err(host("invalid 2019 sprite descriptor"));
            };
            let byte = |name| {
                wire.int(name)
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| host("invalid 2019 sprite descriptor byte"))
            };
            *d = Descriptor {
                stream: byte("stream")?,
                offset: byte("offset")?,
                format: byte("format")?,
                dimension: byte("dimension")?,
            };
        }
        Self::new(vm, Layout::new(decoded, n)?, bytes).map(Some)
    }

    pub(super) fn synthetic(vm: &mut Runtime, channels: &Channels) -> R<Self> {
        let n = channels.vertices();
        let base_layout = Layout::new([Descriptor::default(); ATTRIBUTES], n)?;
        let mut mask = 0;
        for k in 0..12 {
            if channels.views.contains_key(&(k as i32)) {
                mask |= 1 << k;
            }
        }
        let layout = base_layout.repack(n, mask)?;
        let mut bytes = vec![0; layout.bytes];
        for k in 0..12 {
            if let Some(v) = channels.views.get(&(k as i32)) {
                write(&layout, &mut bytes, k, &v.read(vm, k as i32)?)?;
            }
        }
        Self::new(vm, layout, &bytes)
    }

    pub(super) fn release(self, vm: &mut Runtime) -> R<()> {
        if self.pointer != 0 {
            vm.release_domain_storage(self.pointer)?;
        }
        Ok(())
    }

    pub(super) fn count(&self) -> usize {
        self.layout.count
    }

    pub(super) fn primary_stride(&self) -> usize {
        self.layout.streams[0].pitch
    }

    pub(super) fn has(&self, k: usize) -> bool {
        self.layout.descriptors[k].active()
    }

    pub(super) fn alias(&self, k: usize) -> R<Option<Slice>> {
        let (d, s) = self.layout.field(k);
        let width = d.width()?;
        let compatible_format = DEFAULT_FORMAT[k] == (d.format, d.dimension & 0x0f);
        Ok(
            (d.active() && compatible_format && width == stride(k as i32)?).then_some(Slice {
                addr: if self.pointer == 0 {
                    0
                } else {
                    self.pointer + s.base + usize::from(d.offset)
                },
                n: self.count(),
                step: s.pitch,
                borrowed: true,
            }),
        )
    }

    // 2019.1 Win64 RVA 72be50 accepts exactly the Position mask in
    // stream zero. Later players also allow other primary attributes.
    pub(super) fn position_only(&self) -> bool {
        let (position, stream) = self.layout.field(0);
        position.stream == 0 && position.offset == 0 && position.format == 0
            && position.dimension == 3 && stream.pitch == 12
            && !self.layout.descriptors[1..].iter().any(|d| d.active() && d.stream == 0)
    }

    pub(super) fn deformable_positions_size(&self) -> R<Option<usize>> {
        // The mask in original 7004a0 applies only to primary stream 0,
        // not to the global attributes. UVs in stream 1 are valid.
        if self.layout.descriptors[3..12].iter().any(|d| d.active() && d.stream == 0) {
            return Ok(None);
        }
        let (position, stream) = self.layout.field(0);
        if position.stream != 0 || position.offset != 0 || position.format != 0
            || position.dimension != 3 || stream.pitch != 12 {
            return Err(host("unsupported non-position Sprite deformable primary stream"));
        }
        Ok(Some(self.layout.count * stream.pitch))
    }

    pub(super) fn info(&self, e: &Engine, vm: &mut Runtime, out: &Value, k: usize) -> R<()> {
        let (d, s) = self.layout.field(k);
        write_info(
            e,
            vm,
            out,
            self.pointer,
            self.count(),
            s.base + usize::from(d.offset),
            s.pitch,
        )
    }

    fn snapshot(&self, vm: &mut Runtime) -> R<Vec<u8>> {
        if self.layout.bytes == 0 {
            return Ok(Vec::new());
        }
        Ok(vm.read_native(self.pointer, self.layout.bytes)?)
    }

    fn rebuild(
        &self,
        vm: &mut Runtime,
        n: usize,
        add: u16,
        record: Option<(usize, &[u8])>,
    ) -> R<Self> {
        let before = self.snapshot(vm)?;
        let after = self.layout.repack(n, add)?;
        let mut bytes = vec![0; after.bytes];
        for k in 0..ATTRIBUTES {
            if !self.has(k) {
                continue;
            }
            let (old, from) = self.layout.field(k);
            let (new, to) = after.field(k);
            let width = old.width()?;
            if new.width()? != width {
                return Err(host("cannot change packed sprite format implicitly"));
            }
            for i in 0..n.min(self.count()) {
                let src = from.base + usize::from(old.offset) + i * from.pitch;
                let dst = to.base + usize::from(new.offset) + i * to.pitch;
                bytes[dst..dst + width].copy_from_slice(&before[src..src + width]);
            }
        }
        if let Some((k, data)) = record {
            write(&after, &mut bytes, k, data)?;
        }
        Self::new(vm, after, &bytes)
    }

    pub(super) fn resized(&self, vm: &mut Runtime, n: usize) -> R<Self> {
        self.rebuild(vm, n, 0, None)
    }

    pub(super) fn set(&mut self, vm: &mut Runtime, k: usize, source: usize) -> R<()> {
        let (d, s) = self.layout.field(k);
        if k >= 12 {
            // Native blend 12/13 is a specialized shared influence buffer.
            // It is not the legacy BoneWeight storage.
            return Err(host(
                "packed 2019 sprite blend-weight mutation is not supported",
            ));
        }
        let width = Descriptor::named(k).width()?;
        let size = width * self.count();
        let data = if size == 0 {
            Vec::new()
        } else {
            vm.read_native(source, size)?
        };
        if !d.active() {
            let next = self.rebuild(vm, self.count(), 1 << k, Some((k, &data)))?;
            let old = std::mem::replace(self, next);
            old.release(vm)?;
            return Ok(());
        }
        if d.width()? != width {
            return Err(host(
                "packed 2019 sprite channel differs from managed input width",
            ));
        }
        if size != 0 && s.pitch == width {
            vm.write_native(self.pointer + s.base + usize::from(d.offset), &data)?;
        } else {
            for (i, value) in data.chunks_exact(width).enumerate() {
                vm.write_native(
                    self.pointer + s.base + usize::from(d.offset) + i * s.pitch,
                    value,
                )?;
            }
        }
        Ok(())
    }
}

fn write(layout: &Layout, bytes: &mut [u8], k: usize, data: &[u8]) -> R<()> {
    let (d, s) = layout.field(k);
    let width = d.width()?;
    if width == 0 || data.len() != width * layout.count {
        return Err(host("invalid packed 2019 sprite channel data length"));
    }
    for (i, value) in data.chunks_exact(width).enumerate() {
        let pos = s.base + usize::from(d.offset) + i * s.pitch;
        bytes[pos..pos + width].copy_from_slice(value);
    }
    Ok(())
}

impl Raw {
    /// A skin can use separate streams for weights and bone indices.
    /// Attribute slots 12 and 13 are not the editable index/pose slices.
    pub(super) fn skin(
        &self,
        vm: &mut Runtime,
        matrices: &[glam::Mat4],
        vertices: &mut [(Vec3, Vec2, Vec4)],
    ) -> R<()> {
        if !self.has(12) && !self.has(13) {
            return Ok(());
        }
        let (w, ws) = self.layout.field(12);
        let (b, bs) = self.layout.field(13);
        let n = usize::from(w.dimension & 15);
        if n == 0
            || usize::from(b.dimension & 15) != n
            || w.format != 0
            || !matches!(b.format, 6 | 8 | 10 | 11)
            || vertices.len() != self.count()
        {
            return Err(host("unsupported sprite bone weight/index layout"));
        }
        let width = FORMAT_SIZE[b.format as usize];
        let data = self.snapshot(vm)?;
        for (i, (p, _, _)) in vertices.iter_mut().enumerate() {
            let mut pos = Vec3::ZERO;
            for j in 0..n {
                let weight = scalar(&data[ws.base + i * ws.pitch + w.offset as usize + j * 4..]);
                if weight == 0. {
                    continue;
                }
                let at = bs.base + i * bs.pitch + b.offset as usize + j * width;
                let mut index = [0u8; 4];
                index[..width].copy_from_slice(&data[at..at + width]);
                let joint = matrices
                    .get(u32::from_le_bytes(index) as usize)
                    .ok_or_else(|| host("SpriteRenderer bone index outside palette"))?;
                pos += joint.transform_point3(*p) * weight;
            }
            *p = pos;
        }
        Ok(())
    }
}
