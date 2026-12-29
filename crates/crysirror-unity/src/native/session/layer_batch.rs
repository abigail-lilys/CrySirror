// SPDX-License-Identifier: MPL-2.0
//! Retained Unity layers share the runtime's schema-1 byte limit and the
//! scene's command limit. All packets are submitted in the same player tick.
use anyhow::{Result, ensure};
use crysirror_scene::projected_mesh::Part;
use std::collections::HashMap;

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_OPS: usize = 4096;
const START: &[u8] = br#"{"layers":["#;
const END: &[u8] = b"]}";
const MAX_OP: usize = MAX_BYTES - START.len() - END.len();

#[derive(Default)]
pub(super) struct Layers {
    puts: Vec<(u32, Vec<u8>)>,
    canvases: u32,
}

impl Layers {
    pub(super) fn put(&mut self, id: u32, op: serde_json::Value) -> Result<()> {
        self.puts.push((id, serde_json::to_vec(&op)?));
        Ok(())
    }

    // Write f32 fields directly. Building a Value first promotes every position,
    // UV and tint to f64 and serializes digits the consumer cannot use.
    pub(super) fn canvas(&mut self, size: [f32; 2], parts: &[Part], camera: Option<usize>) -> Result<()> {
        let id = 1000 + self.canvases;
        #[derive(serde::Serialize)]
        struct Frame<'a> {
            size: [f32; 2],
            parts: &'a [Part],
        }
        // The third slot of each camera follows its clear and world view.
        // IDs preserve canvas sorting and batch order within the slot.
        let order = camera.map_or([0, id as i32], |index| [-10000, 3 * index as i32 + 2]);
        let mut op =
            format!(r#"{{"op":"put","layer":{{"id":{id},"order":[{},{}],"rect":"#, order[0], order[1]).into_bytes();
        serde_json::to_writer(&mut op, &[0., 0., size[0], size[1]])?;
        op.extend_from_slice(br#","paint":{"kind":"projected_mesh","frame":"#);
        serde_json::to_writer(&mut op, &Frame { size, parts })?;
        op.extend_from_slice(b"}}}");
        if op.len() <= MAX_OP {
            self.puts.push((id, op));
            self.canvases += 1;
            return Ok(());
        }
        drop(op);
        // Each projected layer has a private depth attachment. Unity's ordered
        // 2D canvas parts can split, but a depth-dependent pass cannot.
        ensure!(
            !parts.iter().any(|p| p.depth_test || p.depth_write),
            "oversized depth-dependent Unity canvas"
        );
        if parts.len() > 1 {
            let (a, b) = parts.split_at(parts.len() / 2);
            self.canvas(size, a, camera)?;
            return self.canvas(size, b, camera);
        }
        let part = &parts[0];
        ensure!(
            part.indices.len() >= 6 && part.indices.len() % 3 == 0,
            "indivisible Unity canvas command exceeds host limit"
        );
        let (a, b) = part.indices.split_at(part.indices.len() / 6 * 3);
        for indices in [a, b] {
            self.canvas(size, &[submesh(part, indices)?], camera)?;
        }
        Ok(())
    }

    pub(super) fn encode(
        self,
        sent: &mut HashMap<u32, Vec<u8>>,
        refresh: bool,
    ) -> Result<Vec<Vec<u8>>> {
        let mut packets = Packets::default();
        let mut current = HashMap::with_capacity(self.puts.len());
        for (id, op) in self.puts {
            if refresh || sent.get(&id) != Some(&op) {
                packets.push(&op)?;
            }
            current.insert(id, op);
        }
        // Include stale split layers even on an upload-epoch change.
        let mut removed: Vec<_> = sent.keys().filter(|id| !current.contains_key(id)).collect();
        removed.sort_unstable();
        for id in removed {
            packets.push(&serde_json::to_vec(
                &serde_json::json!({"op":"remove","id":id}),
            )?)?;
        }
        *sent = current;
        packets.flush();
        Ok(packets.done)
    }
}

fn submesh(src: &Part, indices: &[u32]) -> Result<Part> {
    let mut part = Part {
        vertices: Vec::new(),
        indices: Vec::with_capacity(indices.len()),
        program: src.program.clone(),
        texture: src.texture.clone(),
        blend: src.blend.clone(),
        add: src.add,
        linear: src.linear,
        depth_test: src.depth_test,
        depth_write: src.depth_write,
    };
    let mut remap = vec![u32::MAX; src.vertices.len()];
    for &i in indices {
        let slot = remap
            .get_mut(i as usize)
            .ok_or_else(|| anyhow::anyhow!("Unity canvas index out of range"))?;
        if *slot == u32::MAX {
            *slot = part.vertices.len() as u32;
            part.vertices.push(src.vertices[i as usize].clone());
        }
        part.indices.push(*slot);
    }
    Ok(part)
}

#[derive(Default)]
struct Packets {
    done: Vec<Vec<u8>>,
    pending: Vec<u8>,
    count: usize,
}
impl Packets {
    fn push(&mut self, op: &[u8]) -> Result<()> {
        ensure!(op.len() <= MAX_OP, "Unity layer command exceeds host limit");
        if self.count == MAX_OPS || self.pending.len() + 1 + op.len() + END.len() > MAX_BYTES {
            self.flush();
        }
        if self.count == 0 {
            self.pending.extend_from_slice(START);
        } else {
            self.pending.push(b',');
        }
        self.pending.extend_from_slice(op);
        self.count += 1;
        Ok(())
    }
    fn flush(&mut self) {
        if self.count > 0 {
            self.pending.extend_from_slice(END);
            self.done.push(std::mem::take(&mut self.pending));
            self.count = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::state::ClientId;
    use crysirror_scene::{
        EngineSystems, ServiceBatch,
        layer::{LayerCommand, Paint},
        projected_mesh::Vertex,
    };

    #[test]
    fn camera_canvas_follows_its_view_but_precedes_the_next_camera() -> Result<()> {
        let mut layers = Layers::default();
        for cam in [Some(0), Some(1), None] {
            layers.canvas([1280., 720.], &[], cam)?;
        }
        let orders = layers.puts.iter().map(|(_, bytes)| {
            let op: serde_json::Value = serde_json::from_slice(bytes).unwrap();
            op["layer"]["order"].clone()
        }).collect::<Vec<_>>();
        assert_eq!(orders, serde_json::json!([[-10000,2],[-10000,5],[0,1002]]).as_array().unwrap().as_slice());
        Ok(())
    }

    #[test]
    fn exact_envelope_and_command_boundaries() -> Result<()> {
        let mut p = Packets::default();
        let mut op = br#"{"op":"remove","id":1}"#.to_vec();
        op.resize(MAX_OP, b' ');
        p.push(&op)?;
        op.push(b' ');
        assert!(p.push(&op).is_err());
        for _ in 0..=MAX_OPS {
            p.push(br#"{"op":"remove","id":2}"#)?;
        }
        p.flush();
        assert_eq!(p.done[0].len(), MAX_BYTES);
        let counts: Vec<usize> = p
            .done
            .iter()
            .map(|bytes| {
                serde_json::from_slice::<ServiceBatch>(bytes)
                    .unwrap()
                    .layers
                    .len()
            })
            .collect();
        assert_eq!(counts, [1, MAX_OPS, 1]);
        Ok(())
    }

    fn mesh(len: u32) -> Part {
        let vertices = (0..len)
            .map(|i| Vertex {
                position: [(i % 1920) as f32, (i / 1920) as f32, 0.5, 1.],
                uv: [i as f32 / len as f32, 0.12403857],
                color: [0.7, 0.87, 0.81, 0.33333334],
                varyings: Vec::new(),
            })
            .collect();
        Part {
            vertices,
            indices: (0..len).collect(),
            program: None,
            texture: None,
            blend: None,
            add: [0.; 3],
            linear: true,
            depth_test: false,
            depth_write: false,
        }
    }

    #[test]
    fn oversized_canvas_preserves_every_index_and_retires_split_layers() -> Result<()> {
        let parts = [mesh(6), mesh(54000), mesh(9)];
        let frame = |parts: &[Part]| -> Result<Layers> {
            let mut l = Layers::default();
            l.canvas([1920., 1080.], parts, None)?;
            Ok(l)
        };
        let mut sent = HashMap::new();
        let mut engine = EngineSystems::default();
        let client = ClientId(1);
        let batches = frame(&parts)?.encode(&mut sent, false)?;
        assert!(batches.len() >= 2);
        let mut expected = parts
            .iter()
            .flat_map(|p| p.indices.iter().map(|&i| &p.vertices[i as usize]));
        let mut id = 1000;
        for bytes in batches {
            assert!(bytes.len() <= MAX_BYTES);
            let b: ServiceBatch = serde_json::from_slice(&bytes)?;
            engine.submit(client, &b)?;
            for op in b.layers {
                let LayerCommand::Put { layer } = op else {
                    panic!()
                };
                assert_eq!(layer.id, id);
                id += 1;
                let Paint::ProjectedMesh { frame, .. } = layer.paint else {
                    panic!()
                };
                for part in &frame.parts {
                    for &i in &part.indices {
                        let a = &part.vertices[i as usize];
                        let b = expected.next().unwrap();
                        assert_eq!((a.position, a.uv, a.color), (b.position, b.uv, b.color));
                    }
                }
            }
        }
        assert!(expected.next().is_none());
        assert!(frame(&parts)?.encode(&mut sent, false)?.is_empty());
        for bytes in frame(&parts[..1])?.encode(&mut sent, true)? {
            engine.submit(client, &serde_json::from_slice(&bytes)?)?;
        }
        assert!(engine.layers.get(client, 1000).is_some());
        for i in 1001..id {
            assert!(engine.layers.get(client, i).is_none());
        }
        Ok(())
    }
}
