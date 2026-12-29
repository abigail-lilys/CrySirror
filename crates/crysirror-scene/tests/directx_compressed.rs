use crysirror_scene::milkshape::DirectXAsset;
use miniz_oxide::deflate::compress_to_vec;

fn compressed() -> Vec<u8> {
    let body = br#"Mesh tile {
        4; 0;0;0;, 1;0;0;, 1;1;0;, 0;1;0;;
        1; 4;0,1,2,3;;
        MeshMaterialList {
            1;1;0;;
            Material { 1;1;1;1;; 0; 0;0;0;; 0;0;0;;
                TextureFilename { "tile.bmp"; }
            }
        }
    }"#;
    let mut bytes = b"xof 0303tzip0032".to_vec();
    bytes.extend((16 + body.len() as u32).to_le_bytes());
    for block in body.chunks(97) {
        let data = compress_to_vec(block, 6);
        bytes.extend((block.len() as u16).to_le_bytes());
        bytes.extend((2 + data.len() as u16).to_le_bytes());
        bytes.extend(b"CK");
        bytes.extend(data);
    }
    bytes
}

#[test]
fn compressed_quad_keeps_material_on_both_faces() {
    let model = DirectXAsset::bind_mesh(&compressed()).unwrap();
    assert_eq!(model.skin(None, 0.).unwrap().len(), 2);
    assert_eq!(model.texture(0), Some("tile.bmp"));
    assert_eq!(model.texture(1), Some("tile.bmp"));
    assert_eq!(model.texture(2), None);
}

#[test]
fn malformed_blocks_do_not_return_partial_geometry() {
    let mut bytes = compressed();
    bytes[24] = 0;
    assert!(DirectXAsset::bind_mesh(&bytes).is_err());
    let mut bytes = compressed();
    bytes.pop();
    assert!(DirectXAsset::bind_mesh(&bytes).is_err());
    let mut bytes = compressed();
    bytes[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(DirectXAsset::bind_mesh(&bytes).is_err());
}
