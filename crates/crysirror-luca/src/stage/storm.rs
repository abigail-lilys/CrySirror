// SPDX-License-Identifier: MPL-2.0
//! Harmonia task::SandStorm, mode 2. Native layout at Win64 RVA 0x3518C0.
//! Child transforms and infinite repeats belong to the shared layer service.
use super::*;
use crysirror_core::image_processing::RgbaImage;

const FIRST: u32 = 0x4c55_0200;
const PARTS: u32 = 0x4c55_0300;

// PARTS offset, horizontal and vertical period in ms, vertex alpha.
// Zero period leaves the axis stationary. Each scrolling axis has two tiles.
const PLAN: [(usize, u32, u32, u8); 8] = [
    (6, 40000, 0, 255),
    (6, 35000, 0, 255),
    (5, 30000, 0, 255),
    (4, 25000, 0, 255),
    (1, 20000, 20000, 96),
    (0, 15000, 15000, 96),
    (3, 0, 18000, 64),
    (2, 24000, 16000, 48),
];
pub(super) fn size(index: usize) -> [u32; 2] {
    if index < 4 {
        [1920, 1222]
    } else {
        [2130, 1536]
    }
}
pub(super) fn image_bytes() -> usize {
    (0..7)
        .map(|i| {
            let [w, h] = size(i);
            w as usize * h as usize * 4
        })
        .sum()
}
pub(super) struct Storm(pub(super) Vec<String>);
impl Storm {
    pub(super) fn publish(
        host: &mut dyn HostServices,
        client: ClientId,
        images: Vec<Arc<RgbaImage>>,
    ) -> Result<Self> {
        ensure!(images.len() == 7, "LUCA SandStorm texture count");
        let mut storm = Self(Vec::with_capacity(7));
        for (i, image) in images.into_iter().enumerate() {
            match host.publish_image_resource(client, PARTS + i as u32, image) {
                Ok(upload) => storm.0.push(upload.path.relative().to_owned()),
                Err(e) => {
                    storm.release(host, client)?;
                    return Err(e.into());
                }
            }
        }
        Ok(storm)
    }
    pub(super) fn release(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        let mut result = Ok(());
        for path in self.0 {
            result = result.and(
                host.release_image_resource(client, &path)
                    .map_err(Into::into),
            );
        }
        result
    }
    pub(super) fn put(&self, parent: Address, commands: &mut Vec<Value>) {
        let mut id = FIRST;
        for (index, tx, ty, alpha) in PLAN {
            let [w, h] = size(index).map(|n| n as i32);
            for x in 0..=i32::from(tx > 0) {
                for y in 0..=i32::from(ty > 0) {
                    let left = (1920 - w) / 2 + (x - i32::from(tx > 0)) * w;
                    let top = (1080 - h) / 2 + (y - i32::from(ty > 0)) * h;
                    commands.push(json!({"op":"put","layer":{
                        "id":id,"parent":parent.id(),"order":parent.order(),"rect":[left,top,w,h],
                        "opacity":alpha,"paint":{"kind":"image","asset":self.0[index]}
                    }}));
                    for (property, duration, to) in [("x", tx, left + w), ("y", ty, top + h)] {
                        if duration != 0 {
                            commands.push(json!({"op":"begin_motion","id":id,
                                "track":{"property":property,"to":to,"duration":duration,"repeat":-1}}));
                        }
                    }
                    id += 1;
                }
            }
        }
        debug_assert_eq!(id, FIRST + 22);
    }
    pub(super) fn remove(commands: &mut Vec<Value>) {
        commands.extend((FIRST..FIRST + 22).map(|id| json!({"op":"remove","id":id})));
    }
}
