// SPDX-License-Identifier: MPL-2.0
//! Camera7. The 2004 x86 build reads count and 28-byte records at
//! 0x5853f0, edits slots at 0x584c53 and applies them at 0x584e5b.
//! A normal bank and an alternate-view bank have independent cursors.
use super::Reader;
use anyhow::{Result, ensure};
use crysirror_scene::primitive_scene::{Camera, Lens, Transform};
use glam::{EulerRot, Quat, Vec3};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraRecord(pub [f32; 7]);

impl CameraRecord {
    fn validate(self) -> Result<()> {
        ensure!(
            self.0.iter().all(|x| x.is_finite()),
            "non-finite camera value"
        );
        Ok(())
    }

    /// Convert the native orbit around a translated pivot to the shared
    /// right-handed camera convention. The caller supplies the projection.
    pub fn view(self, lens: Lens, near: f32, far: f32) -> Result<Camera> {
        self.validate()?;
        let [pitch, yaw, x, y, z, _, distance] = self.0;
        let orbit = Quat::from_rotation_y(-yaw) * Quat::from_rotation_x(-pitch);
        let eye = Vec3::new(x, y, -z) + orbit * (Vec3::NEG_Z * distance);
        let (rx, ry, rz) = orbit.to_euler(EulerRot::XYZ);
        let camera = Camera {
            lens,
            transform: Transform {
                position: eye.to_array(),
                rotation: [rx, ry, rz],
                scale: [1.; 3],
            },
            target: None,
            near,
            far,
        };
        ensure!(camera.matrix()?.is_finite(), "invalid ILLUSION projection");
        Ok(camera)
    }
}

pub fn cameras(bytes: &[u8]) -> Result<Vec<CameraRecord>> {
    let mut r = Reader(bytes);
    let count = r.word()? as usize;
    ensure!(
        count <= CameraBank::CAPACITY && count * 28 == r.0.len(),
        "invalid ILLUSION camera record count"
    );
    (0..count)
        .map(|_| {
            let mut values = [0.; 7];
            for v in &mut values {
                *v = r.scalar()?;
            }
            Ok(CameraRecord(values))
        })
        .collect()
}

#[derive(Clone, Default, Debug)]
pub struct CameraBank {
    records: Vec<CameraRecord>,
    next: Option<usize>,
}

impl CameraBank {
    pub const CAPACITY: usize = 20;
    pub fn load(bytes: &[u8]) -> Result<Self> {
        Ok(Self {
            records: cameras(bytes)?,
            next: None,
        })
    }
    pub fn records(&self) -> &[CameraRecord] {
        &self.records
    }
    /// Return native bytes to the caller's scoped save service. No source writes.
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(4 + self.records.len() * 28);
        bytes.extend((self.records.len() as u32).to_le_bytes());
        for entry in &self.records {
            for v in entry.0 {
                bytes.extend(v.to_le_bytes());
            }
        }
        bytes
    }
    pub fn append(&mut self, record: CameraRecord) -> Result<bool> {
        self.insert_at(self.records.len(), record)
    }
    pub fn insert(&mut self, record: CameraRecord) -> Result<bool> {
        let Some(next) = self.next else {
            return Ok(false);
        };
        self.insert_at(next, record)
    }
    fn insert_at(&mut self, index: usize, record: CameraRecord) -> Result<bool> {
        if self.records.len() >= Self::CAPACITY {
            return Ok(false);
        }
        record.validate()?;
        self.records.insert(index, record);
        Ok(true)
    }
    pub fn cycle(&mut self) -> Option<CameraRecord> {
        self.select(self.next.unwrap_or(0))
    }
    pub fn select(&mut self, next: usize) -> Option<CameraRecord> {
        let value = *self.records.get(next)?;
        self.next = Some((next + 1) % self.records.len());
        Some(value)
    }

    pub fn rewind(&mut self) {
        self.next = Some(0);
    }

    /// VA 0x584f61 removes the last applied slot, wrapping backwards
    /// when the next slot is zero. Unselected banks remove the first.
    pub fn remove(&mut self) -> Option<CameraRecord> {
        let size = self.records.len();
        if size == 0 {
            return None;
        }
        let index = match self.next {
            None => 0,
            Some(0) => size - 1,
            Some(i) => i - 1,
        };
        let removed = self.records.remove(index);
        self.next = match self.records.len() {
            0 => None,
            len => Some(index % len),
        };
        Some(removed)
    }
}

impl CameraBank {
    /// Apply the preset editor's input phase (x86 VA 0x584c30). Native
    /// state 3 means a press edge. The caller gates this by editor mode,
    /// avoiding conflicts with movement in other modes. Multiple edges
    /// in one frame execute in the original scan order.
    pub fn handle_input(
        &mut self,
        input: crysirror_core::service::InputFrame,
        live: CameraRecord,
    ) -> Result<Option<CameraRecord>> {
        use crysirror_core::service::buttons;
        let edge = |mask: u64| input.buttons_pressed & mask != 0;
        if edge(buttons::KEY_S) {
            self.append(live)?;
        } // DIK 0x1f
        if edge(buttons::KEY_F) {
            self.insert(live)?;
        } // DIK 0x21
        let applied = if edge(buttons::KEY_R) {
            self.cycle()
        } else {
            None
        }; // DIK 0x13
        if edge(buttons::KEY_D) {
            self.remove();
        } // DIK 0x20
        if edge(buttons::KEY_W) {
            self.rewind();
        } // DIK 0x11
        Ok(applied)
    }
}
