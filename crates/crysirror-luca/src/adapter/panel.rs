// SPDX-License-Identifier: MPL-2.0
//! A modal viewer owns input while the scenario retains its MESSAGE receipt.
use super::*;
use crysirror_core::image_processing::RgbaImage;
use crysirror_resource::Archive;

pub(super) enum Panel {
    Album(album::Album),
    Slots(slots::Browser),
}

impl Panel {
    pub(super) fn loading(&self) -> bool {
        match self {
            Self::Album(v) => v.loading(),
            Self::Slots(v) => v.loading(),
        }
    }
    pub(super) fn step(
        &mut self,
        host: &mut dyn HostServices,
        pool: &TaskPool,
        input: InputFrame,
        font: &str,
        stage: &mut Stage,
    ) -> Result<bool> {
        match self {
            Self::Album(v) => v.step(host, pool, input, font),
            Self::Slots(v) => v.step(host, pool, input, font, stage),
        }
    }
    pub(super) fn close(self, host: &mut dyn HostServices) -> Result<()> {
        match self {
            Self::Album(v) => v.close(host),
            Self::Slots(v) => v.close(host),
        }
    }
}

pub(super) fn surface(
    client: ClientId,
    s: crysirror_image::ImageSurface,
) -> Result<Arc<RgbaImage>> {
    Ok(Arc::new(RgbaImage::new(
        client,
        [s.width, s.height],
        s.rgba.into(),
    )?))
}

pub(super) fn art(
    bank: &dyn Archive,
    name: &str,
    size: [u32; 2],
    cx: &DecodeContext,
) -> Result<Arc<RgbaImage>> {
    let id = bank
        .resolve(name)
        .with_context(|| format!("LUCA UI asset {name}"))?;
    let image = crate::stage::read_cz(bank, id, cx)?;
    ensure!(
        image.size()[1] == size[1] && (size[0]..=size[0] + 15).contains(&image.size()[0]),
        "LUCA UI size for {name}: {:?}",
        image.size()
    );
    let data = if image.size() == size {
        image.into_surface()?
    } else {
        image.region([0, 0], size)?
    };
    surface(cx.client, data)
}
