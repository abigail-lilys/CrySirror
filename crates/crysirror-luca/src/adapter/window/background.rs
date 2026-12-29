// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD message windows and their client-scoped bindings.
use super::*;

// The decode worker prepares both surfaces once. A replacement
// scenario shares immutable pixels, never the outgoing host handles.
pub(in crate::adapter) type Backgrounds = [Arc<crysirror_core::image_processing::RgbaImage>; 2];

pub(in crate::adapter) fn backgrounds(
    parts: &dyn crysirror_resource::Archive,
    installed: bool,
    cx: &DecodeContext,
) -> Result<Option<Backgrounds>> {
    let ids = ["MWIN0", "NWIN"].map(|name| parts.resolve(name));
    if !installed && ids == [None, None] {
        return Ok(None); // script-only project
    }
    ensure!(
        ids == [Some(64116), Some(64139)],
        "unsupported LUCA MWIN0/NWIN entries {ids:?}"
    );
    Ok(Some([
        panel::art(parts, "MWIN0", [1920, 405], cx)?,
        panel::art(parts, "NWIN", [1920, 1080], cx)?,
    ]))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Dialogue,
    Page,
    Intertitle,
}

impl Window {
    pub(super) fn bounds(&self) -> ([u32; 4], [u32; 4], u16) {
        if self.mode != Mode::Dialogue {
            // 0x339D8C copies the configured height before laying out
            // any text. 0x33A370 centers this viewport, never its ink.
            let bounds = if self.backgrounds.is_some() {
                let (width, height): (u32, u32) = if self.language == Language::English {
                    (1562, 824)
                } else {
                    (1550, 761)
                };
                let centered = if self.mode == Mode::Intertitle {
                    46
                } else {
                    height
                };
                let y = (1080 - centered) / 2;
                // Keep a final row's lower bearings inside the clip.
                // The native height used for centering omits the last gap.
                let pitch_height = height.next_multiple_of(65);
                [147, y, width, pitch_height.min(1080 - y)]
            } else {
                [120, 80, 1680, 920]
            };
            ([0, 0, 1920, 1080], bounds, 36)
        } else if self.backgrounds.is_some() {
            // The host's 40 px English advances need a wider measure to
            // keep the longest translated captions inside the lower panel.
            let bounds = if self.language == Language::English {
                [158, 842, 1600, 175]
            } else {
                [253, 845, 1410, 175]
            };
            ([0, 675, 1920, 405], bounds, 40)
        } else {
            ([0, 768, 1920, 312], [144, 818, 1632, 228], 40)
        }
    }

    pub(super) fn background(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        title: bool,
        appearance: TextOptions,
    ) -> Result<serde_json::Value> {
        let spread = self.mode != Mode::Dialogue;
        let alpha = appearance.window_alpha.min(255) as u8;
        Ok(if let Some(images) = &self.backgrounds {
            let index = usize::from(spread);
            let path = &mut self.paths[index];
            if path.is_none() {
                let image = host.publish_image_resource(
                    client,
                    PANEL + 16 + index as u32,
                    images[index].clone(),
                )?;
                *path = Some(image.path.relative().to_owned());
            }
            // 0x33A8B0 skips the configured vertex tint in mode two.
            let alpha = if self.mode == Mode::Intertitle {
                255
            } else {
                alpha
            };
            json!({"kind":"image","asset":path,"tint":[255,255,255,alpha]})
        } else {
            let alpha = if title {
                alpha
            } else if spread {
                132
            } else {
                202
            };
            json!({"kind":"solid","color":[10,16,28,alpha]})
        })
    }
}
