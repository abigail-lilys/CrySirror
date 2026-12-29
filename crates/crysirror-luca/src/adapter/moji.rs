// SPDX-License-Identifier: MPL-2.0
//! LB_EN task::Moji (0x552B20, 0x552DF0). A line holds its final
//! atlas row until explicitly cleared. An ordinary clear is asynchronous.
use super::*;
use crate::vm::{LbTask, anime::Moji};
use crysirror_core::image_processing::{ImageResource, RgbaImage};
use crysirror_resource::Archive;

const BASE: u32 = 0x4c55_4400;
pub(super) struct Sheet(Arc<RgbaImage>);
pub(super) fn prepare(
    op: Moji,
    language: Language,
    bank: &dyn Archive,
    cx: &DecodeContext,
) -> Result<Option<Sheet>> {
    if op.index == 0 {
        return Ok(None);
    }
    let id = 25669 + 2 * u32::from(op.index) + u32::from(language != Language::Japanese);
    let (place, surface) = crate::stage::picture(bank, id, cx)?;
    ensure!(
        place.visible[1] >= 16 && place.visible[1] % 16 == 0,
        "invalid Moji sheet {id}"
    );
    Ok(Some(Sheet(Arc::new(RgbaImage::new(
        cx.client,
        place.visible,
        surface.rgba.into(),
    )?))))
}
struct Line {
    asset: String,
    rect: [f32; 4],
    reverse: bool,
}
#[derive(Default)]
pub(super) struct Track {
    lines: Vec<Line>,
    shade: i16,
    transition: Option<(u64, Moji)>,
    wait: Option<Event>,
    visible: bool,
}
impl Track {
    pub(super) fn running(&self) -> bool {
        self.transition.is_some()
    }
    pub(super) fn admit(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        event: Event,
        sheet: Option<Sheet>,
    ) -> Result<()> {
        ensure!(vm.owns(&event) && self.wait.is_none(), "stale Moji event");
        let Some(LbTask::Moji(op)) = event.task.as_ref() else {
            bail!("missing Moji operation")
        };
        let op = *op;
        if let Some(Sheet(image)) = sheet {
            if !op.second {
                self.close(host, vm.client)?;
            } else {
                ensure!(
                    self.lines.len() == 1 && self.transition.is_none(),
                    "Moji second line without a held primary"
                );
                ensure!(op.shade == self.shade, "unsupported Moji backdrop change");
            }
            let [w, h] = image.size();
            let (w, h) = (w as f32 * 1.5, (h / 16) as f32 * 1.5);
            let mut y = (1080. - h) / 2.;
            if op.mode == 3 {
                let shift = (h - 18.) / 2.;
                y += if op.second { shift } else { -shift };
            }
            let asset = host
                .publish_image_resource(vm.client, BASE + 1 + self.lines.len() as u32, image)?
                .path
                .relative()
                .to_owned();
            self.lines.push(Line {
                asset,
                rect: [(1920. - w) / 2., y, w, h],
                reverse: op.mode % 2 == 0,
            });
            self.shade = op.shade;
        } else if self.lines.is_empty() {
            return vm.complete(event);
        }
        self.transition = Some((host.now_ms(), op));
        self.advance(host, vm.client, false)?;
        if op.index != 0 || op.mode == 2 {
            self.wait = Some(event);
            Ok(())
        } else {
            vm.complete(event)
        }
    }
    pub(super) fn poll(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        skip: bool,
    ) -> Result<bool> {
        self.advance(host, vm.client, skip)?;
        if !self.running()
            && let Some(event) = self.wait.take()
        {
            vm.complete(event)?;
        }
        Ok(self.wait.is_none())
    }
    pub(super) fn advance(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        skip: bool,
    ) -> Result<()> {
        let Some((start, op)) = self.transition else {
            return Ok(());
        };
        let ms = u64::from(op.ms);
        let t = if skip {
            ms
        } else {
            host.now_ms().saturating_sub(start).min(ms)
        };
        let clear = op.index == 0;
        if clear && t == ms {
            return self.close(host, client);
        }
        let mut layers = Vec::with_capacity(3);
        let frame = if t == ms {
            15
        } else {
            (t / (ms / 16).max(1)).min(15)
        };
        let alpha = if clear {
            (ms - t) * 255 / ms
        } else {
            t * 255 / ms
        };
        if self.shade != 0 {
            // Approximate the signed native backdrop with a screen tint.
            let color = if self.shade < 0 { 0 } else { 255 };
            let tint = if op.second { 255 } else { alpha };
            let opacity = u64::from(self.shade.unsigned_abs()) * tint / 255;
            layers.push(json!({"op":"put","layer":{"id":BASE,"order":[10,0],"rect":[0,0,1920,1080],"opacity":opacity,
                "paint":{"kind":"solid","color":[color,color,color,255]}}}));
        }
        for (i, line) in self.lines.iter().enumerate() {
            let (row, opacity) = if clear {
                (if line.reverse { 15 - frame } else { 15 }, alpha)
            } else if i + 1 == self.lines.len() {
                (
                    frame,
                    if line.reverse {
                        alpha
                    } else {
                        (2 * alpha).min(255)
                    },
                )
            } else {
                (15, 255)
            };
            let v = row as f32 / 16.;
            layers.push(json!({"op":"put","layer":{"id":BASE+1+i as u32,"order":[10,i+1],"rect":line.rect,"opacity":opacity,
                "uv":[0.,v,1.,v+1./16.],"paint":{"kind":"image","asset":line.asset}}}));
        }
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
        self.visible = true;
        if t == ms {
            self.transition = None;
        }
        Ok(())
    }
    pub(super) fn close(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.visible {
            let first = usize::from(self.shade == 0);
            let layers: Vec<_> = (first..=self.lines.len())
                .map(|i| json!({"op":"remove","id":BASE+i as u32}))
                .collect();
            host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
            self.visible = false;
        }
        while let Some(line) = self.lines.last() {
            host.release_image_resource(client, &line.asset)?;
            self.lines.pop();
        }
        self.transition = None;
        self.shade = 0;
        Ok(())
    }
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_LB_EN"]
fn lb_en_installation_anime_moji_sheets() -> Result<()> {
    use crysirror_core::service::MemoryAssetReader;
    use crysirror_resource::luca_pak::LucaPak;
    let root = std::path::PathBuf::from(std::env::var("CRYSIRROR_TEST_LB_EN")?);
    let cx = DecodeContext::new(ClientId(1));
    let pak = Arc::new(MemoryAssetReader(
        std::fs::read(root.join("files/OTHCG.PAK"))?.into(),
    ));
    let bank = LucaPak::open_classic(pak, &cx)?;
    for index in (1..=15).chain(35..=96) {
        let op = Moji {
            ms: 1000,
            index,
            mode: 0,
            second: false,
            shade: 0,
        };
        for lang in [Language::Japanese, Language::English] {
            let sheet = prepare(op, lang, &*bank, &cx)?.context("missing sheet")?;
            assert_eq!(sheet.0.size()[1], 16 * 66, "{lang:?} index {index}");
        }
    }
    Ok(())
}
