// SPDX-License-Identifier: MPL-2.0
//! Startup camera clears from the scene, bundle or stripped release layout.
//! SolidColor clears of the primary backbuffer are retained
//! rectangles in CrySirror's existing layer compositor.
use crate::{
    ObjectInfo, SerializedFile, TreeRegistry, class_id, managed::Fields, player_scene::StartupScene,
};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;

struct Camera {
    owner: i64,
    enabled: bool,
    clear_flags: u32,
    color: [f32; 4],
    viewport: [f32; 4],
    depth: f32,
    primary: bool,
}
/// Prefer the player's own schema. A missing tree can also occur when
/// no bundle contains this class. Never guess a byte offset by object size.
fn fields(file: &SerializedFile, entry: &ObjectInfo, registry: &TreeRegistry) -> Result<Fields> {
    if file.tree(entry).is_some() || registry.lookup(entry.class_id, None).is_some() {
        return file.decode_using(entry, registry);
    }
    let tree = crate::layouts::layout(&file.unity_version, entry.class_id).with_context(|| {
        format!(
            "unsupported Unity class {} layout {} (format {})",
            entry.class_id, file.unity_version, file.format
        )
    })?;
    tree.decode(&file.bytes(entry)?)
}

impl Camera {
    fn read(f: &Fields) -> Result<Self> {
        let owner = f.pptr("m_GameObject").context("Camera owner")?;
        ensure!(
            owner.file_id == 0 && !owner.is_null(),
            "invalid scene Camera owner"
        );
        let clear_flags = u32::try_from(f.int("m_ClearFlags").context("Camera clear flags")?)?;
        ensure!(
            (1..=4).contains(&clear_flags),
            "unsupported Camera clear flags {clear_flags}"
        );
        let vector = |name: &str| -> Result<[f32; 4]> {
            f.components(name)
                .and_then(|a| a.try_into().ok())
                .with_context(|| format!("invalid Camera {name}"))
        };
        let color = vector("m_BackGroundColor")?;
        let viewport = vector("m_NormalizedViewPortRect")?;
        let depth = f.float("m_Depth").context("Camera depth")? as f32;
        ensure!(
            color.iter().chain(&viewport).all(|v| v.is_finite()) && depth.is_finite(),
            "non-finite Camera clear geometry"
        );
        let enabled = match f.int("m_Enabled") {
            Some(n) => {
                ensure!(matches!(n, 0 | 1), "invalid Camera enabled flag");
                n != 0
            }
            None => f.bool("m_Enabled").context("Camera enabled flag")?,
        };
        let texture = f.pptr("m_TargetTexture").context("Camera target texture")?;
        let display = f.int("m_TargetDisplay").context("Camera target display")?;
        Ok(Self {
            owner: owner.path_id,
            enabled,
            clear_flags,
            color,
            viewport,
            depth,
            primary: texture.is_null() && display == 0,
        })
    }
}

/// Data for the visible display only; depth-only and nothing preserve earlier
/// camera colors. A skybox requires its material and is reported separately.
#[derive(Default)]
pub(super) struct DisplayClears {
    pub count: usize,
    pub skyboxes: usize,
    pub batch: Option<Vec<u8>>,
}
impl DisplayClears {
    pub fn read(
        level: &SerializedFile,
        scene: &StartupScene,
        registry: &TreeRegistry,
        canvas: [u32; 2],
    ) -> Result<Self> {
        let infos = level
            .objects
            .iter()
            .filter(|o| o.class_id == class_id::CAMERA);
        if infos.clone().next().is_none() {
            return Ok(Self::default());
        }
        let mut cameras = Vec::new();
        let owners: HashMap<_, _> = scene.game_objects.iter().map(|o| (o.id, o)).collect();
        for entry in infos {
            // Other generations keep their existing mounted-camera path.
            if !(15..=22).contains(&level.format)
                && (level.tree(entry).is_some()
                    || registry.lookup(class_id::CAMERA, None).is_some())
            {
                continue;
            }
            ensure!(entry.size <= 512, "oversized Camera {}", entry.path_id);
            let camera = fields(level, entry, registry)
                .and_then(|f| Camera::read(&f))
                .with_context(|| format!("Camera {}", entry.path_id))?;
            let owner = owners
                .get(&camera.owner)
                .context("Camera references unknown GameObject")?;
            ensure!(
                owner.components.contains(&entry.path_id),
                "Camera absent from its owning GameObject"
            );
            if camera.enabled && owner.active_in_hierarchy && camera.primary {
                ensure!(
                    cameras.len() < crysirror_scene::layer::MAX_LAYERS,
                    "too many active display cameras"
                );
                cameras.push(camera);
            }
        }
        if cameras.iter().any(|c| c.clear_flags == 1) {
            // With Skybox clear flags, Unity clears to the camera background
            // when neither its Skybox component nor RenderSettings has a material.
            let mut global = None;
            let mut overrides = std::collections::HashSet::new();
            for entry in &level.objects {
                match entry.class_id {
                    class_id::RENDER_SETTINGS => {
                        ensure!(
                            global.is_none() && entry.size <= 4096,
                            "invalid scene RenderSettings"
                        );
                        global = Some(
                            fields(level, entry, registry)?
                                .pptr("m_SkyboxMaterial")
                                .context("RenderSettings skybox")?,
                        );
                    }
                    45 => {
                        ensure!(entry.size == 28, "invalid scene Skybox component");
                        let sky = fields(level, entry, registry)?;
                        let owner = sky.pptr("m_GameObject").context("Skybox owner")?;
                        let enabled = sky.bool("m_Enabled").context("Skybox enabled flag")?;
                        let material = sky.pptr("m_CustomSkybox").context("Skybox material")?;
                        let go = owners.get(&owner.path_id).context("Skybox owner missing")?;
                        ensure!(
                            owner.file_id == 0 && go.components.contains(&entry.path_id),
                            "Skybox ownership mismatch"
                        );
                        if enabled && !material.is_null() {
                            overrides.insert(owner.path_id);
                        }
                    }
                    _ => (),
                }
            }
            if global.is_some_and(|material| material.is_null()) {
                for cam in &mut cameras {
                    if cam.clear_flags == 1 && !overrides.contains(&cam.owner) {
                        cam.clear_flags = 2;
                    }
                }
            }
        }
        Self::compose(cameras, canvas)
    }

    fn compose(mut cameras: Vec<Camera>, [width, height]: [u32; 2]) -> Result<Self> {
        cameras.sort_by(|a, b| a.depth.total_cmp(&b.depth));
        let mut out = Self::default();
        let mut layers = Vec::new();
        for camera in cameras {
            match camera.clear_flags {
                1 => {
                    out.skyboxes += 1;
                    continue;
                }
                2 => (),
                _ => continue,
            }
            let [x, y, w, h] = camera.viewport;
            let edge = |v: f32, size: u32| v.clamp(0., 1.) * size as f32;
            let x0 = edge(x, width);
            let x1 = edge(x + w, width);
            let y0 = edge(1. - (y + h), height);
            let y1 = edge(1. - y, height);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let mut color = camera.color.map(|v| (255. * v.clamp(0., 1.)).round() as u8);
            // Display backbuffer clears replace RGB, including colors authored
            // with alpha zero. No render-texture alpha is represented here.
            color[3] = 255;
            let id = layers.len() as u32 + 1;
            layers.push(serde_json::json!({"op":"put","layer":{"id":id,"order":[-10000,id],"rect":[x0,y0,x1-x0,y1-y0],"paint":{"kind":"solid","color":color}}}));
        }
        out.count = layers.len();
        if !layers.is_empty() {
            out.batch = Some(serde_json::to_vec(&serde_json::json!({"layers":layers}))?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{service::MemoryAssetReader, state::ClientId};
    use crysirror_scene::{EngineSystems, ServiceBatch, layer::Paint};
    use std::{fs, path::PathBuf, sync::Arc};

    // Standalone class-20 records written independently of the release catalog.
    // Pixel viewport, target and depth must all survive physical-camera additions.
    fn record(lens_bytes: usize, size: usize) -> Vec<u8> {
        let mut raw = vec![0; size];
        raw[4] = 1; // owner
        raw[12] = 1;
        raw[16] = 2;
        for (offset, value) in [
            (20, 0.125f32),
            (24, 0.5),
            (28, 1.0),
            (36 + lens_bytes, 0.25),
            (40 + lens_bytes, 0.5),
            (44 + lens_bytes, 0.5),
            (48 + lens_bytes, 0.5),
            (72 + lens_bytes, -7.0),
        ] {
            raw[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        raw
    }

    #[test]
    fn release_cameras_keep_lens_offsets_and_render_targets() -> Result<()> {
        for (version, lens, size) in [
            ("5.6.7f1", 0, 117),
            ("2017.1.5f1", 0, 117),
            ("2017.2.5p1", 0, 116),
            ("2017.3.1f1", 0, 120),
            ("2017.4.40f1", 0, 120),
            ("2018.1.9f2", 0, 120),
            ("2018.2.21f1", 24, 144),
            ("2018.3.14f1", 28, 148),
            ("2019.4.41f2", 28, 148),
            ("2020.3.49f1", 28, 148),
            ("2021.3.45f2", 28, 148),
            ("2022.1.25f1", 28, 148),
            ("2022.2.23f1", 64, 184),
            ("2023.2.22f1", 64, 184),
        ] {
            let tree = crate::layouts::layout(version, 20).context("Camera schema")?;
            let mut data = record(lens, size);
            let read = |bytes: &[u8]| Camera::read(&tree.decode(bytes).context(version)?);
            let camera = read(&data)?;
            assert!(camera.primary && camera.enabled, "{version}");
            assert_eq!(camera.depth, -7.);
            assert_eq!(camera.viewport, [0.25, 0.5, 0.5, 0.5]);
            assert_eq!(camera.color, [0.125, 0.5, 1., 0.]);
            data[96 + lens] = 1;
            assert!(!read(&data)?.primary);
            data[96 + lens] = 0;
            data[88 + lens] = 4;
            assert!(!read(&data)?.primary);
            assert!(read(&data[..size - 1]).is_err());
            data.push(0);
            assert!(read(&data).is_err());
        }
        Ok(())
    }

    fn stripped_scene(version: &str, camera: &[u8]) -> Result<SerializedFile> {
        // Format 17, no serialized type trees. GameObject #1 owns Transform
        // #2 and Camera #3. Exercise the same metadata and startup readers as play.
        let mut go = vec![0; 39];
        go[0] = 2;
        go[8] = 2;
        go[20] = 3;
        go[38] = 1;
        let mut transform = vec![0; 68];
        transform[4] = 1;
        let mut meta = version.as_bytes().to_vec();
        meta.push(0);
        meta.extend(19i32.to_le_bytes());
        meta.push(0);
        meta.extend(3i32.to_le_bytes());
        for id in [1i32, 4, 20] {
            meta.extend(id.to_le_bytes());
            meta.extend([0, 255, 255]);
            meta.extend([0; 16]);
        }
        meta.extend(3i32.to_le_bytes());
        let mut data = vec![];
        for (i, bytes) in [go.as_slice(), transform.as_slice(), camera]
            .iter()
            .enumerate()
        {
            meta.resize(meta.len().next_multiple_of(4), 0);
            data.resize(data.len().next_multiple_of(8), 0);
            meta.extend((i as i64 + 1).to_le_bytes());
            meta.extend((data.len() as u32).to_le_bytes());
            meta.extend((bytes.len() as u32).to_le_bytes());
            meta.extend((i as i32).to_le_bytes());
            data.extend_from_slice(bytes);
        }
        meta.extend([0; 9]);
        let start = (20 + meta.len()).next_multiple_of(16);
        let mut file = vec![];
        for n in [meta.len(), start + data.len(), 17, start] {
            file.extend((n as u32).to_be_bytes());
        }
        file.extend([0; 4]);
        file.extend(meta);
        file.resize(start, 0);
        file.extend(data);
        SerializedFile::open(Arc::new(MemoryAssetReader(file.into())))
    }

    #[test]
    fn issue_45_stripped_2017_3_draws_primary_viewport() -> Result<()> {
        let clear = |version, raw: &[u8]| -> Result<DisplayClears> {
            let file = stripped_scene(version, raw)?;
            let scene = StartupScene::read(&file, |_| anyhow::bail!("unexpected external"))?;
            DisplayClears::read(&file, &scene, &TreeRegistry::default(), [640, 480])
        };
        let mut data = record(0, 120);
        let clears = clear("2017.3.1f1", &data)?;
        let mut systems = EngineSystems::default();
        let client = ClientId(1);
        let batch: ServiceBatch = serde_json::from_slice(&clears.batch.context("missing clear")?)?;
        systems.submit(client, &batch)?;
        let layer = systems
            .layers
            .get(client, 1)
            .context("missing background")?;
        assert_eq!(layer.rect, [160., 0., 320., 240.]);
        assert!(matches!(
            layer.paint,
            Paint::Solid {
                color: [32, 128, 255, 255]
            }
        ));
        assert!(clear("2017.3.1f1", &data[..119]).is_err());
        assert!(clear("2018.2.21f1", &data).is_err());
        assert!(clear("2099.3.1f1", &data).is_err());
        data[12] = 0;
        assert_eq!(clear("2017.3.1f1", &data)?.count, 0);
        data[12] = 1;
        data[4] = 42;
        assert!(clear("2017.3.1f1", &data).is_err());
        Ok(())
    }

    #[test]
    fn ordered_display_clears_flip_and_clip_unity_viewports() -> Result<()> {
        let camera = |clear_flags, depth, color, viewport| Camera {
            owner: 1,
            enabled: true,
            primary: true,
            clear_flags,
            depth,
            color,
            viewport,
        };
        let clears = DisplayClears::compose(
            vec![
                camera(2, 7., [0., 1., 0., 0.], [-0.1, 0.5, 0.6, 0.75]),
                camera(3, 8., [1.; 4], [0., 0., 1., 1.]),
                camera(2, -3., [1., 0., 0., 1.], [0., 0., 1., 1.]),
            ],
            [100, 80],
        )?;
        let batch: ServiceBatch =
            serde_json::from_slice(clears.batch.as_deref().context("missing clears")?)?;
        let mut systems = EngineSystems::default();
        let owner = ClientId(1);
        systems.submit(owner, &batch)?;
        let base = systems.layers.get(owner, 1).context("base layer")?;
        let inset = systems.layers.get(owner, 2).context("inset layer")?;
        assert_eq!(clears.count, 2);
        assert_eq!(base.rect, [0., 0., 100., 80.]);
        assert_eq!(inset.rect, [0., 0., 50., 40.]);
        assert!(base.order < inset.order);
        assert!(matches!(
            base.paint,
            Paint::Solid {
                color: [255, 0, 0, 255]
            }
        ));
        assert!(matches!(
            inset.paint,
            Paint::Solid {
                color: [0, 255, 0, 255]
            }
        ));
        Ok(())
    }

    #[test]
    #[ignore = "set UNITY_FIXTURE_DOWNLOADS to the directory containing the installed Windows players"]
    fn installed_cameras_match_their_three_native_layouts() -> Result<()> {
        let root = PathBuf::from(
            std::env::var_os("UNITY_FIXTURE_DOWNLOADS").context("UNITY_FIXTURE_DOWNLOADS")?,
        );
        // EmotionCreators level10 renders to an external texture; KKS level3
        // has a primary clear with alpha zero. AI's level7 camera clears black.
        let cases = [
            (
                "game-illusion-Emotion-Creators/EmotionCreators_Data/level10",
                362,
                24,
                false,
                0.,
                [0.8014706, 0.85212976, 1., 1.],
            ),
            (
                "game-illusion-AI-Syoujyo/AI-Syoujyo_Data/level7",
                11,
                8,
                true,
                0.,
                [0., 0., 0., 1.],
            ),
            (
                "game-illusion-Koikatsu-Sunshine/KoikatsuSunshine_Data/level3",
                16145,
                481,
                true,
                -30.,
                [0.32413816, 1., 0., 0.],
            ),
        ];
        for (name, id, owner, primary, depth, color) in cases {
            let file = SerializedFile::open(Arc::new(MemoryAssetReader(
                fs::read(root.join(name))?.into(),
            )))?;
            let entry = file.object(id).context("missing original Camera")?;
            assert_eq!(entry.class_id, class_id::CAMERA);
            let cam = Camera::read(&fields(&file, entry, &TreeRegistry::default())?)?;
            assert!(cam.enabled);
            assert_eq!(cam.owner, owner);
            assert_eq!(cam.primary, primary);
            assert_eq!(cam.clear_flags, 2);
            assert_eq!(cam.depth, depth);
            assert_eq!(cam.color, color);
            assert_eq!(cam.viewport, [0., 0., 1., 1.]);
        }
        Ok(())
    }
}
