//! Client-scoped ordered coverage targets. Logical layer declarations retain
//! commands; renderers rebuild the transient coverage plane for each frame.
use super::*;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Operation {
    #[default]
    None,
    Write,
    Reset {
        value: u8,
    },
}
/// Resolve a retained glyph view without duplicating its reveal clock. Every
/// view observes the source's current engine-owned run at extraction time.
pub(super) fn payload(
    owner: &BTreeMap<u32, LayerSpec>,
    paint: &Paint,
    freeze: bool,
) -> Result<(Paint, Operation)> {
    let mut paint = paint.clone();
    let operation = match paint {
        Paint::CoverageWrite { paint: inner } => {
            paint = *inner;
            Operation::Write
        }
        Paint::CoverageReset { value } => {
            return Ok((Paint::Solid { color: [0; 4] }, Operation::Reset { value }));
        }
        _ => Operation::None,
    };
    if let Paint::GlyphView {
        source,
        offset,
        range,
        raster_size,
    } = &paint
    {
        let source = owner
            .get(source)
            .context("glyph view source layer missing")?;
        let mut value = source.paint.clone();
        let Paint::GlyphRun { glyphs, reveal, .. } = &mut value else {
            bail!("glyph view source is not a positioned glyph run")
        };
        let [start, end] = range.unwrap_or([0, glyphs.len()]);
        ensure!(
            start <= end && end <= glyphs.len(),
            "glyph view range exceeds source run"
        );
        let translation = [source.rect[0] + offset[0], source.rect[1] + offset[1]];
        if freeze || raster_size.is_some() {
            if let Some(phase) = reveal.take() {
                glyphs.truncate(phase.status(glyphs.len()).visible);
            }
        } else if range.is_some() {
            if let Some(phase) = reveal {
                let original_initial = phase.initial_visible;
                phase.initial_visible =
                    phase.initial_visible.saturating_sub(start).min(end - start);
                if let Some(steps) = phase.prefix_steps.as_mut() {
                    for step in steps {
                        *step = step.saturating_sub(start).min(end - start);
                    }
                } else {
                    // A subrange must still spend the source's earlier ticks;
                    // independent row clocks would reveal every row at once.
                    phase.prefix_steps = Some(
                        (original_initial + 1..=end)
                            .map(|n| n.saturating_sub(start).min(end - start))
                            .collect(),
                    );
                }
            }
        }
        glyphs.truncate(end.min(glyphs.len()));
        glyphs.drain(..start.min(glyphs.len()));
        let empty = glyphs.is_empty();
        for glyph in glyphs {
            for axis in 0..2 {
                glyph.baseline[axis] += translation[axis];
            }
            if let Some(crop) = &mut glyph.crop {
                for axis in 0..2 {
                    crop[axis] += translation[axis];
                }
            }
            if let Some(image) = &mut glyph.image {
                for axis in 0..2 {
                    image.rect[axis] += translation[axis];
                }
            }
        }
        paint = if let Some(size) = *raster_size {
            let inner = LayerSpec {
                pose_copies: None,
                clock_paused: false,
                id: 1,
                parent: None,
                rect: [0., 0., size[0] as f32, size[1] as f32],
                paint: if empty {
                    Paint::Solid { color: [0; 4] }
                } else {
                    value
                },
                transform: SpriteTransform::default(),
                order: [0, 0],
                tie_order: None,
                clip: None,
                viewport_clip: None,
                source_crop: None,
                opacity: 255,
                visible: true,
                blend: Blend::Normal,
                uv: None,
                sampling: ImageSampling::default(),
                filter: None,
            };
            let snapshot = Paint::Snapshot {
                size,
                layers: Arc::new(vec![inner]),
            };
            snapshot.validate()?;
            snapshot
        } else {
            value
        };
    }
    Ok((paint, operation))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glyph_range_views_follow_source_ticks_instead_of_starting_a_row_clock() {
        let mut source: LayerSpec = serde_json::from_value(
            serde_json::json!({"id":1,"rect":[2,3,100,100],"visible":false,
            "paint":{"kind":"glyph_run","font":"fixture","size":12,"glyphs":[
                {"character":"a","baseline":[0,0]},{"character":"b","baseline":[10,0]},
                {"character":"c","baseline":[0,20]},{"character":"d","baseline":[10,20]}],
                "reveal":{"interval_ms":0,"rate_per_second":10}}}),
        )
        .unwrap();
        let view = Paint::GlyphView {
            source: 1,
            offset: [1., 2.],
            range: Some([2, 4]),
            raster_size: None,
        };
        for (elapsed, visible) in [(0, 0), (100, 0), (200, 0), (300, 1), (400, 2)] {
            let Paint::GlyphRun {
                reveal: Some(reveal),
                ..
            } = &mut source.paint
            else {
                panic!()
            };
            reveal.elapsed_ms = elapsed;
            let owner = BTreeMap::from([(1, source.clone())]);
            let (
                Paint::GlyphRun {
                    glyphs,
                    reveal: Some(phase),
                    ..
                },
                _,
            ) = payload(&owner, &view, false).unwrap()
            else {
                panic!()
            };
            assert_eq!(phase.visible_count(glyphs.len()), visible);
            phase.validate(glyphs.len()).unwrap();
            assert_eq!(glyphs[0].character, 'c');
            assert_eq!(glyphs[0].baseline, [3., 25.]);
            let (
                Paint::GlyphRun {
                    glyphs,
                    reveal: None,
                    ..
                },
                _,
            ) = payload(&owner, &view, true).unwrap()
            else {
                panic!()
            };
            assert_eq!(glyphs.len(), visible);
        }
        let owner = BTreeMap::from([(1, source)]);
        assert!(
            payload(
                &owner,
                &Paint::GlyphView {
                    source: 1,
                    offset: [0.; 2],
                    range: Some([2, 5]),
                    raster_size: None,
                },
                false
            )
            .is_err()
        );
    }
    #[test]
    fn glyph_range_preserves_cluster_steps_and_previously_visible_prefix() {
        let source:LayerSpec=serde_json::from_value(serde_json::json!({"id":1,"rect":[0,0,100,100],
            "paint":{"kind":"glyph_run","font":"fixture","size":12,"glyphs":[
                {"character":"a","baseline":[0,0]},{"character":"b","baseline":[0,0]},
                {"character":"c","baseline":[0,0]},{"character":"d","baseline":[0,0]}],
                "reveal":{"interval_ms":0,"rate_per_second":10,"initial_visible":1,"elapsed_ms":100,"prefix_steps":[3,4]}}})).unwrap();
        let owner = BTreeMap::from([(1, source)]);
        let view = Paint::GlyphView {
            source: 1,
            offset: [0.; 2],
            range: Some([2, 4]),
            raster_size: None,
        };
        let (
            Paint::GlyphRun {
                glyphs,
                reveal: Some(phase),
                ..
            },
            _,
        ) = payload(&owner, &view, false).unwrap()
        else {
            panic!()
        };
        assert_eq!(phase.prefix_steps, Some(vec![1, 2]));
        assert_eq!(phase.visible_count(glyphs.len()), 1);
    }

    #[test]
    fn raster_glyph_view_freezes_reveal_into_snapshot_and_supports_subtree_capture() {
        let root: LayerSpec = serde_json::from_value(serde_json::json!({
            "id": 10,
            "rect": [0, 0, 640, 480],
            "paint": {"kind": "group"}
        }))
        .unwrap();
        let source: LayerSpec = serde_json::from_value(serde_json::json!({
            "id": 1,
            "parent": 10,
            "rect": [4, 6, 300, 70],
            "visible": false,
            "paint": {
                "kind": "glyph_run",
                "font": "fixture",
                "size": 16,
                "glyphs": [
                    {
                        "character": "a",
                        "baseline": [10, 20],
                        "image": {
                            "asset": "sheet.png",
                            "rect": [10, 4, 16, 16],
                            "uv": [0, 0, 1, 1]
                        }
                    },
                    {"character": "b", "baseline": [30, 20]}
                ],
                "reveal": {"interval_ms": 100, "initial_visible": 0}
            }
        }))
        .unwrap();
        let view: LayerSpec = serde_json::from_value(serde_json::json!({
            "id": 2,
            "parent": 10,
            "rect": [20, 30, 160, 80],
            "uv": [0.25, 0.0, 0.75, 1.0],
            "paint": {
                "kind": "glyph_view",
                "source": 1,
                "offset": [2, 3],
                "raster_size": [320, 80]
            },
            "filter": {
                "mask": {
                    "asset": "rule.png",
                    "channel": "red",
                    "offset": 640.0,
                    "scale": -4.0,
                    "preserve_source_alpha": true
                }
            }
        }))
        .unwrap();
        let mut system = LayerSystem::default();
        system.install(ClientId(1), &[root, source, view]).unwrap();

        // At elapsed_ms == 0 no glyph is revealed yet: raster view emits a
        // transparent snapshot while keeping the outer UV and rule mask.
        let frame0 = system.frame([640, 480]).unwrap();
        assert_eq!(frame0.len(), 1);
        assert_eq!(frame0[0].uv, [0.25, 0.0, 0.75, 1.0]);
        assert!(frame0[0].filter.as_ref().and_then(|f| f.mask.as_ref()).is_some());
        match &frame0[0].paint {
            Paint::Snapshot { size, layers } => {
                assert_eq!(*size, [320, 80]);
                assert_eq!(layers.len(), 1);
                assert!(matches!(layers[0].paint, Paint::Solid { color: [0, 0, 0, 0] }));
            }
            other => panic!("expected raster snapshot, got {other:?}"),
        }

        // Advancing one reveal tick freezes only the visible prefix (1 glyph)
        // and shifts both baseline and inline picture rect by source.rect + offset.
        system
            .apply_batch(ClientId(1), &[LayerCommand::AdvanceTime { delta_ms: 100 }])
            .unwrap();
        let frame1 = system.frame([640, 480]).unwrap();
        assert_eq!(frame1.len(), 1);
        match &frame1[0].paint {
            Paint::Snapshot { size, layers } => {
                assert_eq!(*size, [320, 80]);
                match &layers[0].paint {
                    Paint::GlyphRun { glyphs, reveal, .. } => {
                        assert!(reveal.is_none());
                        assert_eq!(glyphs.len(), 1);
                        assert_eq!(glyphs[0].character, 'a');
                        assert_eq!(glyphs[0].baseline, [16., 29.]);
                        assert_eq!(
                            glyphs[0].image.as_ref().unwrap().rect,
                            [16., 13., 16., 16.]
                        );
                    }
                    other => panic!("expected frozen glyph run, got {other:?}"),
                }
            }
            other => panic!("expected raster snapshot, got {other:?}"),
        }

        // Subtree capture succeeds even while the source reveal is incomplete.
        let captured = system.snapshot_subtree_specs(ClientId(1), 10).unwrap();
        let view_node = captured.iter().find(|l| l.id == 2).unwrap();
        assert!(matches!(view_node.paint, Paint::Snapshot { size: [320, 80], .. }));

        // Invalid zero raster dimensions fail validation.
        assert!(
            Paint::GlyphView {
                source: 1,
                offset: [0., 0.],
                range: None,
                raster_size: Some([0, 80]),
            }
            .validate()
            .is_err()
        );
    }
}
