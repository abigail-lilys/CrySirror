// SPDX-License-Identifier: MPL-2.0
// Small authored skeletal meshes, one translated parent and a single animated hand.
pub fn write(dir: &std::path::Path) {
    let text = r#"xof 0303txt 0032
Frame root {
 FrameTransformMatrix { 1,0,0,0, 0,1,0,0, 0,0,1,0, 2,0,0,1;; }
 Frame hand {}
 Mesh tri {
  3;2;0;0;,3;0;0;,2;1;0;;
  1;3;0,1,2;;
  MeshTextureCoords { 3;0;0;,1;0;,0;1;; }
  SkinWeights { "hand";3;0,1,2;1,1,1;1,0,0,0,0,1,0,0,0,0,1,0,-2,0,0,1;; }
 }
}
AnimationSet pose { Animation { {hand}
 AnimationKey {2;2;0;3;0,0,0;;,10;3;10,0,0;;; }
 AnimationKey {1;2;0;3;1,1,1;;,10;3;1,3,1;;; }
} }
"#;
    std::fs::write(dir.join("arm.x"), text).unwrap();
    // Emit the binary stream independently of the text tokenizer.
    let mut bin = b"xof 0303bin 0032".to_vec();
    fn name(b: &mut Vec<u8>, s: &str) {
        b.extend(1u16.to_le_bytes());
        b.extend((s.len() as u32).to_le_bytes());
        b.extend(s.as_bytes());
    }
    fn list(b: &mut Vec<u8>, v: &[f32]) {
        b.extend(7u16.to_le_bytes());
        b.extend((v.len() as u32).to_le_bytes());
        b.extend(v.iter().flat_map(|v| v.to_le_bytes()));
    }
    fn ints(b: &mut Vec<u8>, v: &[u32]) {
        b.extend(6u16.to_le_bytes());
        b.extend((v.len() as u32).to_le_bytes());
        b.extend(v.iter().flat_map(|v| v.to_le_bytes()));
    }
    fn begin(b: &mut Vec<u8>, s: &str) {
        if !s.is_empty() {
            name(b, s);
        }
        b.extend(10u16.to_le_bytes());
    }
    fn end(b: &mut Vec<u8>) {
        b.extend(11u16.to_le_bytes());
    }
    name(&mut bin, "Frame");
    begin(&mut bin, "root");
    begin(&mut bin, "FrameTransformMatrix");
    list(
        &mut bin,
        &[
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 2., 0., 0., 1.,
        ],
    );
    end(&mut bin);
    name(&mut bin, "Frame");
    begin(&mut bin, "hand");
    begin(&mut bin, "Mesh");
    ints(&mut bin, &[3]);
    list(&mut bin, &[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
    ints(&mut bin, &[1, 3, 0, 1, 2]);
    end(&mut bin);
    end(&mut bin);
    end(&mut bin);
    begin(&mut bin, "AnimationSet");
    begin(&mut bin, "Animation");
    begin(&mut bin, "");
    name(&mut bin, "hand");
    end(&mut bin);
    for (kind, first, last) in [
        (2, [0., 0., 0.], [10., 0., 0.]),
        (1, [1., 1., 1.], [1., 3., 1.]),
    ] {
        begin(&mut bin, "AnimationKey");
        ints(&mut bin, &[kind, 2, 0, 3]);
        list(&mut bin, &first);
        ints(&mut bin, &[10, 3]);
        list(&mut bin, &last);
        end(&mut bin);
    }
    end(&mut bin);
    end(&mut bin);
    std::fs::write(dir.join("arm-bin.x"), bin).unwrap();

    fn chunk(tag: &[u8; 4], body: Vec<u8>) -> Vec<u8> {
        let mut v = tag.to_vec();
        v.extend((body.len() as u32).to_le_bytes());
        v.extend(body);
        v
    }
    fn floats(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
    fn node(s: &str, x: f32) -> Vec<u8> {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        v.extend(floats(&[x, 0., 0., 1., 1., 1., 1., 0., 0., 0.]));
        v
    }
    let mut data = 1u32.to_le_bytes().to_vec();
    let mut root = node("root", 2.);
    let mut mesh = vec![255; 4];
    let mut vs = vec![0; 12];
    vs.extend(floats(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]));
    mesh.extend(chunk(b"VRTS", vs));
    mesh.extend(chunk(
        b"TRIS",
        [-1i32, 0, 1, 2]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect(),
    ));
    root.extend(chunk(b"MESH", mesh));
    let mut hand = node("hand", 0.);
    let mut weights = Vec::new();
    for i in 0u32..3 {
        weights.extend(i.to_le_bytes());
        weights.extend(1f32.to_le_bytes());
    }
    hand.extend(chunk(b"BONE", weights));
    let mut keys = 3u32.to_le_bytes().to_vec();
    for t in [0u32, 10] {
        keys.extend(t.to_le_bytes());
        keys.extend(floats(&[t as f32, 0., 0., 1., 1. + t as f32 / 5., 1.]));
    }
    hand.extend(chunk(b"KEYS", keys));
    root.extend(chunk(b"NODE", hand));
    data.extend(chunk(b"NODE", root));
    std::fs::write(dir.join("arm.b3d"), chunk(b"BB3D", data)).unwrap();
}
