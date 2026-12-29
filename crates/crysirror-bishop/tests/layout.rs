// SPDX-License-Identifier: MIT
//! 07.5 acceptance: `.layout` panels and `*_anim_sc.txt` playlists reach the
//! shared scene surface.
//!
//! The fixtures are synthetic: a `define.bsa`-shaped archive carrying one
//! layout document, its base/button `.bsg` images and a three-frame playlist.
//! No game data is stored in the repository.

use crysirror_bishop::archive::BsaArchive;
use crysirror_bishop::layout::{
    ANIMATION_VISUAL_BASE, Animation, AnimationPlayer, Document, PANEL_IMAGE_BASE,
    PANEL_VISUAL_BASE, PublishedFrame, publish_panel,
};
use crysirror_core::image_processing::ImageResource;
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{FileSystem, HostServices, UploadedImage};
use crysirror_core::state::{ClientId, Command, Sprite, Visual};
use crysirror_resource::DecodeContext;
use std::sync::Arc;

const CLIENT: ClientId = ClientId(41);

/// A recording host: the shared command stream and the published image sizes.
#[derive(Default)]
struct RecordingHost {
    commands: Vec<Command>,
    published: Vec<([u32; 2], String)>,
}

impl FileSystem for RecordingHost {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::NotFound)
    }

    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for RecordingHost {
    fn submit(&mut self, _: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        self.commands.extend_from_slice(commands);
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        0
    }

    fn publish_image_resource(
        &mut self,
        _: ClientId,
        _id: u32,
        image: Arc<dyn ImageResource>,
    ) -> crysirror_core::Result<UploadedImage> {
        let size = image.size();
        let path = VfsPath::new(
            Mount::Asset,
            &format!("__image_resource/{}", self.published.len()),
        )?;
        self.published.push((size, path.relative().to_owned()));
        Ok(UploadedImage {
            path,
            size,
            opaque: image.opaque(),
        })
    }
}

fn build_bsa(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let count = entries.len();
    let index_size = count * 12;
    let mut data = Vec::new();
    let mut offsets = Vec::with_capacity(count);
    for (_, body) in entries {
        offsets.push(16 + data.len() as u32);
        data.extend_from_slice(body);
    }
    let index_offset = (16 + data.len()) as u32;
    let names_base = index_offset as usize + index_size;
    let mut names = Vec::new();
    let mut records = Vec::with_capacity(index_size);
    for ((name, body), offset) in entries.iter().zip(&offsets) {
        records.extend_from_slice(&(names.len() as i32).to_le_bytes());
        records.extend_from_slice(&offset.to_le_bytes());
        records.extend_from_slice(&(body.len() as u32).to_le_bytes());
        names.extend_from_slice(name.as_bytes());
        names.push(0);
    }
    let mut volume = Vec::with_capacity(names_base + names.len());
    volume.extend_from_slice(b"BSA");
    volume.push(b'r');
    volume.extend_from_slice(b"c\0");
    volume.extend_from_slice(&[0, 0]);
    volume.extend_from_slice(&3i16.to_le_bytes());
    volume.extend_from_slice(&(count as i16).to_le_bytes());
    volume.extend_from_slice(&index_offset.to_le_bytes());
    volume.extend_from_slice(&data);
    volume.extend_from_slice(&records);
    volume.extend_from_slice(&names);
    volume
}

/// An uncompressed 32-bit `BSS-Graphics` frame filled with one pixel.
fn bsg_flat(width: u16, height: u16) -> Vec<u8> {
    let unpacked = width as usize * height as usize * 4;
    let mut file = vec![0u8; 0x40];
    file[..13].copy_from_slice(b"BSS-Graphics\0");
    file[0x12..0x16].copy_from_slice(&(unpacked as i32).to_le_bytes());
    file[0x16..0x18].copy_from_slice(&width.to_le_bytes());
    file[0x18..0x1A].copy_from_slice(&height.to_le_bytes());
    file[0x32..0x36].copy_from_slice(&(0x40i32).to_le_bytes());
    file[0x36..0x3A].copy_from_slice(&(unpacked as i32).to_le_bytes());
    let mut data = vec![0u8; unpacked];
    for pixel in data.chunks_exact_mut(4) {
        pixel.copy_from_slice(&[0x30, 0x20, 0x10, 0xFF]);
    }
    file.extend_from_slice(&data);
    file
}

const LAYOUT: &str = r#"
{
    base: "panel_base"
    buttons: [
        { name: "btn_ok", max_state: 1, pos: [10, 20], hit_region: [10, 20, 30, 20] }
        { name: "btn_missing", max_state: 1, pos: [50, 60], hit_region: [50, 60, 40, 12] }
    ]
}
"#;

const ANIMATION: &str = r#"<layer fps="10" begin="0" end="2" continue="false" count="0">
    <frame no="0" layer="0"/>
    <frame no="1" layer="1"/>
    <frame no="2" layer="2"/>
</layer>"#;

fn archive() -> BsaArchive {
    let base = bsg_flat(4, 3);
    let button = bsg_flat(30, 20);
    let bsa = build_bsa(&[
        ("system_config_ex.layout", LAYOUT.as_bytes()),
        ("panel_base.bsg", &base),
        ("btn_ok.bsg", &button),
    ]);
    let source: Arc<dyn crysirror_core::service::AssetReader> =
        Arc::new(crysirror_core::service::MemoryAssetReader(Arc::from(bsa)));
    BsaArchive::open(source, &DecodeContext::new(CLIENT)).expect("the fixture index opens")
}

fn sprites(host: &RecordingHost) -> Vec<&Sprite> {
    host.commands
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite),
                Visual::Text(_) => None,
            },
            _ => None,
        })
        .collect()
}

/// Anchor (07.5): the panel base and button become shared sprites after
/// `publish_image_resource`; the button's extent is the decoded `.bsg` size at
/// the layout's `pos`; an unmounted image keeps its declared `hit_region` and
/// is not drawn with a fabricated bitmap.
#[test]
fn bishop_layout_panel_publishes_measured_button_layers() {
    let archive = archive();
    let document = Document::parse(LAYOUT.as_bytes()).expect("the layout parses");
    let mut host = RecordingHost::default();
    let panel = publish_panel(
        CLIENT,
        &mut host,
        "system_config_ex.layout",
        &document,
        Some(&archive),
        PANEL_VISUAL_BASE,
        PANEL_IMAGE_BASE,
    )
    .expect("the panel publishes");
    assert_eq!(panel.visuals.len(), 2, "base + one decoded button");
    assert_eq!(panel.diagnostics.len(), 0, "{:?}", panel.diagnostics);
    assert_eq!(panel.undrawn.len(), 1, "one button has no mounted image");
    assert_eq!(panel.undrawn[0].name, "btn_missing");
    assert_eq!(panel.undrawn[0].declared, Some([50, 60, 40, 12]));
    assert_eq!(
        host.published,
        vec![
            ([4, 3], "__image_resource/0".to_owned()),
            ([30, 20], "__image_resource/1".to_owned())
        ],
        "the base and the button image were published"
    );
    let sprites = sprites(&host);
    assert_eq!(sprites.len(), 2);
    assert_eq!(
        (sprites[0].bounds.width, sprites[0].bounds.height),
        (crysirror_bishop::vm::CANVAS[0], crysirror_bishop::vm::CANVAS[1]),
        "the base fills the canvas"
    );
    assert_eq!(
        (
            sprites[1].bounds.x,
            sprites[1].bounds.y,
            sprites[1].bounds.width,
            sprites[1].bounds.height
        ),
        (10, 20, 30, 20),
        "the button draws at its declared pos with its decoded extent"
    );

    let before = host.commands.len();
    panel
        .remove(CLIENT, &mut host)
        .expect("the panel removes its layers");
    assert_eq!(host.commands.len() - before, 2);
}

/// Anchor (07.5): without a mounted archive the panel publishes nothing and
/// keeps the declared button rectangles as geometry — a visible record, not a
/// silent blank panel.
#[test]
fn bishop_layout_panel_without_a_mount_keeps_declared_extents() {
    let document = Document::parse(LAYOUT.as_bytes()).expect("the layout parses");
    let mut host = RecordingHost::default();
    let panel = publish_panel(
        CLIENT,
        &mut host,
        "system_config_ex.layout",
        &document,
        None,
        PANEL_VISUAL_BASE,
        PANEL_IMAGE_BASE,
    )
    .expect("the panel reports its geometry");
    assert!(panel.visuals.is_empty());
    assert_eq!(panel.undrawn.len(), 2);
    for button in &panel.undrawn {
        assert!(button.declared.is_some(), "{} keeps its hit_region", button.path);
    }
    assert_eq!(
        panel.diagnostics.len(),
        1,
        "the base's missing mount is recorded"
    );
    assert!(host.commands.is_empty());
}

fn published_frames() -> Vec<PublishedFrame> {
    [([4, 3], "layer0"), ([8, 6], "layer1"), ([2, 2], "layer2")]
        .into_iter()
        .map(|(size, name)| PublishedFrame {
            path: VfsPath::new(Mount::Asset, name).expect("frame path"),
            size,
        })
        .collect()
}

/// Anchor (07.5): the playlist steps on the shared `FrameSequenceClock` and
/// each changed frame replaces the shared sprite's image handle and extent;
/// a non-looping playlist completes on its last frame, and `stop` removes the
/// layer.
#[test]
fn bishop_animation_advances_published_shared_layers() {
    let animation = Animation::parse(ANIMATION.as_bytes()).expect("the playlist parses");
    assert_eq!(animation.frames(), 3);
    assert_eq!(animation.interval_ms(), 100);
    let mut player =
        AnimationPlayer::start(animation, published_frames(), ANIMATION_VISUAL_BASE)
            .expect("the frames bind");
    let mut host = RecordingHost::default();

    assert!(player
        .advance(CLIENT, &mut host, 0)
        .expect("frame 0 publishes"));
    assert_eq!(player.frame(), 0);
    assert_eq!(player.layer(), Some(0));
    let sprites_now = sprites(&host);
    assert_eq!(sprites_now.len(), 1);
    assert_eq!(
        sprites_now[0].asset.relative(),
        "layer0",
        "frame 0 carries layer 0's image"
    );
    assert_eq!(
        (sprites_now[0].bounds.width, sprites_now[0].bounds.height),
        (4, 3)
    );

    assert!(player
        .advance(CLIENT, &mut host, 100)
        .expect("frame 1 publishes"));
    assert_eq!(player.frame(), 1);
    let sprites_now = sprites(&host);
    assert_eq!(
        sprites_now[1].asset.relative(),
        "layer1",
        "advancing the clock replaces the published image handle"
    );
    assert_eq!(
        (sprites_now[1].bounds.width, sprites_now[1].bounds.height),
        (8, 6),
        "the frame's extent follows the active layer image"
    );
    assert!(player
        .advance(CLIENT, &mut host, 100)
        .expect("frame 2 publishes"));
    assert_eq!(player.frame(), 2);
    assert!(player.complete(), "a non-looping playlist ends on its last frame");
    assert!(
        !player
            .advance(CLIENT, &mut host, 100)
            .expect("a completed playlist is stable"),
        "no new layer is submitted at the terminal frame"
    );

    let before = host.commands.len();
    player.stop(CLIENT, &mut host).expect("the layer removes");
    assert_eq!(host.commands.len() - before, 1);
    assert!(matches!(
        host.commands.last(),
        Some(Command::RemoveVisual { id }) if *id == ANIMATION_VISUAL_BASE
    ));
}

/// A playlist frame naming a layer outside the published images fails by
/// name instead of drawing a guessed image.
#[test]
fn bishop_animation_missing_layer_fails_by_name() {
    let animation = Animation::parse(ANIMATION.as_bytes()).expect("the playlist parses");
    let error = AnimationPlayer::start(animation, published_frames()[..1].to_vec(), 1)
        .expect_err("layer 1/2 are not published");
    let text = format!("{error:#}");
    assert!(text.contains("outside the 1 published frame image"), "{text}");
    assert!(text.contains("layout"), "{text}");
}
