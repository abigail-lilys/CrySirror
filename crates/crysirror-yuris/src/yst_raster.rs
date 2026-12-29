// SPDX-License-Identifier: MPL-2.0
//! Bounded whole-image YST effects through the shared image worker.
use anyhow::{Result, bail, ensure};
use crysirror_core::{
    image_processing::{ImageInput, ImageJob},
    service::HostServices,
    state::ClientId,
};
use serde_json::{Value, json};

const NATIVE_LUMA_WEIGHTS: [i32; 3] = [77, 150, 29];

pub(super) enum BitmapEdit {
    Saturation(i32),
    Lightness([i32; 3]),
    Brightness(i32),
    Reverse,
    Monochrome(i32),
    Mosaic(u16),
    Diffusion { radius: u16, seed: u32 },
    Blur(i32),
    Flip { horizontal: bool },
}

impl BitmapEdit {
    pub(super) fn effect(&self) -> Value {
        let (matrix, offset, divisor) = match *self {
            Self::Saturation(value) => {
                // Keep author-neutral 128 and move RGB toward/away from a
                // shared luma. Original Win32 coefficients are not attested.
                let matrix = std::array::from_fn(|row| {
                    std::array::from_fn(|column| {
                        NATIVE_LUMA_WEIGHTS[column] * (128 - value)
                            + if row == column { 256 * value } else { 0 }
                    })
                });
                (matrix, [0; 3], 32768)
            }
            Self::Lightness(values) => {
                let matrix = std::array::from_fn(|row| {
                    std::array::from_fn(|column| {
                        if row != column {
                            0
                        } else if values[row] <= 128 {
                            values[row]
                        } else {
                            256 - values[row]
                        }
                    })
                });
                (matrix, values.map(|v| (v - 128).max(0) * 255), 128)
            }
            Self::Brightness(value) => ([[1, 0, 0], [0, 1, 0], [0, 0, 1]], [value - 128; 3], 1),
            Self::Reverse => return json!({"kind":"invert"}),
            Self::Monochrome(threshold) => {
                let table = (0..256)
                    .map(|index| {
                        let value = if index >= threshold { 255u8 } else { 0 };
                        [value, value, value, 255]
                    })
                    .collect::<Vec<_>>();
                return json!({"kind":"luma_lookup","spec":{
                    "index":{"kind":"weighted_rgb","coefficients":NATIVE_LUMA_WEIGHTS,"fractional_bits":8},
                    "table":table,"preserve_alpha":true
                }});
            }
            Self::Mosaic(cell) => return json!({"kind":"full_block_average","cell":cell}),
            Self::Diffusion { radius, seed } => {
                return json!({"kind":"pixel_scatter","radius":radius,"seed":seed});
            }
            Self::Blur(radius) => {
                return json!({"kind":"box_blur","area":[-radius,-radius,radius,radius]});
            }
            Self::Flip { horizontal } => {
                return json!({"kind":"flip","horizontal":horizontal,"vertical":!horizontal});
            }
        };
        json!({"kind":"integer_color_matrix","spec":{"matrix":matrix,"offset":offset,"divisor":divisor}})
    }

    pub fn begin(
        self,
        host: &mut dyn HostServices,
        owner: ClientId,
        asset: &str,
        size: [u32; 2],
        generated: bool,
    ) -> Result<ImageJob> {
        ensure!(
            u64::from(size[0]) * u64::from(size[1]) <= 2_097_152,
            "YST raster budget"
        );
        let resource = if generated {
            let Some(surface) = host.published_image_resource(owner, asset)? else {
                bail!("YST raster source generation expired");
            };
            ensure!(
                surface.client() == owner && surface.size() == size,
                "YST raster source provenance/size"
            );
            Some(surface)
        } else {
            None
        };
        let images = host.image_metadata(owner)?;
        let source = match resource {
            Some(surface) => ImageInput::Resource(surface),
            None => {
                ensure!(images.size(asset)? == size, "YST raster source is resized");
                ImageInput::Asset {
                    path: asset.into(),
                    size,
                    fingerprint: Some(images.fingerprint(asset)?),
                }
            }
        };
        Ok(images.begin_process(source, serde_json::to_vec(&[self.effect()])?.into())?)
    }
}
