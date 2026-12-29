// SPDX-License-Identifier: MPL-2.0
//! The manual pages are cropped canvases. Keep only the base and the
//! current page after a frame change, even on a slow archive reader.
use super::super::panel::surface;
use super::*;

struct Link {
    rect: [i32; 4],
    destination: u8,
    highlight: Arc<RgbaImage>,
}

pub(super) struct Sheet {
    links: Vec<Link>,
    background: Option<Arc<RgbaImage>>,
    page: Arc<RgbaImage>,
    rect: [i32; 4],
    number: u8,
}
struct Visible {
    links: Vec<Link>,
    hover: Option<(usize, String)>,
    highlight_slot: u32,
    slot: u32,
    path: String,
    rect: [i32; 4],
    number: u8,
}
#[derive(Default)]
pub(super) struct Book {
    background: Option<String>,
    visible: Option<Visible>,
    pub(super) pending: Option<Task<Sheet>>,
}
impl Book {
    pub(super) fn number(&self) -> Option<u8> {
        self.visible.as_ref().map(|v| v.number)
    }
    pub(super) fn request(&mut self, number: u8, pool: &TaskPool, machine: &Machine) -> Result<()> {
        let client = machine.vm.client;
        let bank = machine
            .banks
            .stills
            .get(6)
            .context("missing LUCA manual")?
            .clone();
        let first = self.background.is_none();
        let prefix = match machine.language {
            Language::Japanese => "",
            Language::English => "en_",
            Language::SimplifiedChinese => "zc_",
        };
        self.pending = Some(pool.spawn(move |cancel| {
            let cx = DecodeContext::new(client).with_cancellation(cancel);
            let background = first
                .then(|| art(&*bank, "manual_BG", CANVAS, &cx))
                .transpose()?;
            let name = format!("{prefix}manual{number:02}");
            let id = bank
                .resolve(&name)
                .with_context(|| format!("LUCA manual {name}"))?;
            let decode = |id| -> Result<_> {
                let (place, raw) = crate::stage::picture(&*bank, id, &cx)?;
                ensure!(place.canvas == CANVAS, "LUCA manual canvas");
                let [x, y] = place.origin.map(i32::from);
                let [w, h] = place.visible.map(|v| v as i32);
                ensure!(
                    x >= 0 && y >= 0 && x + w <= 1920 && y + h <= 1080,
                    "LUCA manual placement"
                );
                Ok(([x, y, w, h], surface(client, raw)?))
            };
            let (rect, page) = decode(id)?;
            // The numbered Linkto overlays are independent CZ regions.
            // The final component is the one-based destination page.
            let prefix = format!("{name}_Linkto_");
            let mut links = Vec::new();
            for entry in bank.entries() {
                let Some(rest) = entry.path.strip_prefix(&prefix) else {
                    continue;
                };
                let (ordinal, dest) = rest.split_once('_').context("LUCA manual link")?;
                let destination: u8 = dest.parse()?;
                ensure!(
                    links.len() < 7
                        && ordinal.parse::<usize>()? == links.len() + 1
                        && (1..=15).contains(&destination),
                    "LUCA manual link range"
                );
                let (rect, highlight) = decode(entry.id)?;
                links.push(Link {
                    rect,
                    destination,
                    highlight,
                });
            }
            Ok(Sheet {
                background,
                page,
                rect,
                links,
                number,
            })
        })?);
        Ok(())
    }
    pub(super) fn retire(&self, paths: &mut Vec<String>) {
        paths.extend(self.background.iter().cloned());
        if let Some(visible) = &self.visible {
            paths.push(visible.path.clone());
            if let Some((_, path)) = &visible.hover {
                paths.push(path.clone());
            }
        }
    }
    pub(super) fn draw(&self, layers: &mut Vec<Value>, font: &str) {
        if let (Some(bg), Some(sheet)) = (&self.background, &self.visible) {
            put(layers, [0, 0, 1920, 1080], image(bg));
            put(layers, sheet.rect, image(&sheet.path));
            if let Some((index, path)) = &sheet.hover {
                put(layers, sheet.links[*index].rect, image(path));
            }
            put(
                layers,
                [0, 1016, 1920, 64],
                json!({"kind":"solid","color":[12,37,64,245]}),
            );
            let label = format!("<     {:02} / 15     >          Esc", sheet.number);
            put(
                layers,
                [742, 1026, 700, 50],
                text(font, &label, 32, [252, 252, 252, 255]),
            );
        }
    }
}
impl Menu {
    pub(super) fn book_step(
        &mut self,
        host: &mut dyn HostServices,
        settings: &Settings,
        pool: &TaskPool,
        machine: &Machine,
        key: u64,
        point: [i32; 2],
    ) -> Result<()> {
        let click = key & buttons::MOUSE_LEFT != 0;
        if key & BACK != 0 || click && point[1] >= 1016 && point[0] >= 1010 {
            self.select(Page::Main, Manual);
            self.draw(host, settings)?;
            let mut paths = vec![];
            std::mem::take(&mut self.manual).retire(&mut paths);
            let mut result = Ok(());
            for path in paths {
                result = result.and(host.release_image_resource(self.client, &path));
            }
            return Ok(result?);
        }
        if let Some(job) = &mut self.manual.pending {
            if let Some(sheet) = job.poll_owner()? {
                self.manual.pending = None;
                if let Some(bg) = sheet.background {
                    let handle = host.publish_image_resource(self.client, BASE + 4, bg)?;
                    self.manual.background = Some(handle.path.relative().to_owned());
                }
                let slot = self.manual.visible.as_ref().map_or(6, |v| v.slot ^ 1);
                let handle = host.publish_image_resource(self.client, BASE + slot, sheet.page)?;
                let old = self.manual.visible.replace(Visible {
                    slot,
                    links: sheet.links,
                    hover: None,
                    highlight_slot: 8,
                    path: handle.path.relative().to_owned(),
                    rect: sheet.rect,
                    number: sheet.number,
                });
                let draw = self.draw(host, settings);
                let turning = old.is_some();
                if let Some(old) = old {
                    host.release_image_resource(self.client, &old.path)?;
                    if let Some((_, path)) = old.hover {
                        host.release_image_resource(self.client, &path)?;
                    }
                }
                draw?;
                if turning {
                    self.cue(host, Cue::Page)?;
                }
            }
            return Ok(());
        }
        let sheet = self
            .manual
            .visible
            .as_mut()
            .context("missing LUCA manual page")?;
        let number = sheet.number;
        let hit = sheet.links.iter().position(|link| inside(point, link.rect));
        if click && let Some(index) = hit {
            let target = sheet.links[index].destination;
            return self.manual.request(target, pool, machine);
        }
        if hit != sheet.hover.as_ref().map(|(index, _)| *index) {
            let highlight = if let Some(index) = hit {
                sheet.highlight_slot ^= 1;
                let handle = host.publish_image_resource(
                    self.client,
                    BASE + sheet.highlight_slot,
                    sheet.links[index].highlight.clone(),
                )?;
                Some((index, handle.path.relative().to_owned()))
            } else {
                None
            };
            let old = std::mem::replace(&mut sheet.hover, highlight);
            let draw = self.draw(host, settings);
            if let Some((_, path)) = old {
                host.release_image_resource(self.client, &path)?;
            }
            draw?;
        }
        let previous = key & (buttons::LEFT | buttons::PAGE_UP | buttons::WHEEL_UP) != 0
            || click && point[0] < 850;
        let next = key & (buttons::RIGHT | buttons::PAGE_DOWN | buttons::WHEEL_DOWN | ADVANCE) != 0;
        if previous && number > 1 {
            self.manual.request(number - 1, pool, machine)?;
        } else if !previous && next && number < 15 {
            self.manual.request(number + 1, pool, machine)?;
        }
        Ok(())
    }
}
