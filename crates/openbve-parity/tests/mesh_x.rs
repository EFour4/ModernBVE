//! Golden XOF templates derived from NewXParser.ParseSubBlock, TokenID.cs,
//! Block.cs and MsZip.cs under reference/OpenBVE-master/source/Plugins/Object.DirectX.
//! The same nested mesh is serialized as tokens and as text. X row matrices
//! scale local X by two before the parent translates X by three.
#![forbid(unsafe_code)]
use flate2::{Compress, Compression, FlushCompress, Status};
use glam::{DVec2, DVec3};
use openbve_formats::mesh::parse_x;
use std::error::Error;
use std::path::Path;

type Test = Result<(), Box<dyn Error>>;
const TEXT: &str = r#"
# root material
Material tint {
    1;0.5;0;1;; 5; 0;0;0.5;; 0;1;0;;
    TextureFilename {"sign #1.png";}
}
Frame Parent {
    FrameTransformMatrix {1,0,0,0,0,1,0,0,0,0,1,0,3,4,5,1;;}
    Frame Child {
        FrameTransformMatrix {2,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1;;}
        Mesh A {
            3; 1;0;0;, 0;1;0;, 0;0;0;; 1; 3;0,1,2;;
            MeshNormals { 1; 0;0;4;; 1; 3;0,0,0;; }
            MeshTextureCoords { 3; .25;.5;, 1;0;, 0;1;; }
            MeshVertexColors { 1; 2;1;0;0;.5;; }
            MeshMaterialList { 1;1;0;; {tint} }
        }
    }
}
"#;

fn token(v: &mut Vec<u8>, id: u16) {
    v.extend(id.to_le_bytes());
}
fn word(v: &mut Vec<u8>, id: u16, name: &str) {
    token(v, id);
    v.extend((name.len() as u32).to_le_bytes());
    v.extend(name.as_bytes());
}
fn block(v: &mut Vec<u8>, name: &str) {
    word(v, 1, name);
    token(v, 10);
}
fn ints(v: &mut Vec<u8>, is: &[u32]) {
    token(v, 6);
    v.extend((is.len() as u32).to_le_bytes());
    for x in is {
        v.extend(x.to_le_bytes());
    }
}
fn floats(v: &mut Vec<u8>, xs: &[f32], wide: bool) {
    token(v, 7);
    v.extend((xs.len() as u32).to_le_bytes());
    for x in xs {
        if wide {
            v.extend(f64::from(*x).to_le_bytes())
        } else {
            v.extend(x.to_le_bytes())
        }
    }
}
fn binary(wide: bool) -> Vec<u8> {
    let mut v = Vec::new();
    word(&mut v, 1, "Material");
    word(&mut v, 1, "tint");
    token(&mut v, 10);
    floats(
        &mut v,
        &[1., 0.5, 0., 1., 5., 0., 0., 0.5, 0., 1., 0.],
        wide,
    );
    block(&mut v, "TextureFilename");
    word(&mut v, 2, "sign #1.png");
    token(&mut v, 20);
    token(&mut v, 11);
    token(&mut v, 11);
    for (scale, x, y, z) in [(1., 3., 4., 5.), (2., 0., 0., 0.)] {
        block(&mut v, "Frame");
        block(&mut v, "FrameTransformMatrix");
        floats(
            &mut v,
            &[
                scale, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., x, y, z, 1.,
            ],
            wide,
        );
        token(&mut v, 11);
    }
    block(&mut v, "Mesh");
    ints(&mut v, &[3]);
    floats(&mut v, &[1., 0., 0., 0., 1., 0., 0., 0., 0.], wide);
    ints(&mut v, &[1, 3, 0, 1, 2]);
    block(&mut v, "MeshNormals");
    ints(&mut v, &[1]);
    floats(&mut v, &[0., 0., 4.], wide);
    ints(&mut v, &[1, 3, 0, 0, 0]);
    token(&mut v, 11);
    block(&mut v, "MeshTextureCoords");
    ints(&mut v, &[3]);
    floats(&mut v, &[0.25, 0.5, 1., 0., 0., 1.], wide);
    token(&mut v, 11);
    block(&mut v, "MeshVertexColors");
    ints(&mut v, &[1, 2]);
    floats(&mut v, &[1., 0., 0., 0.5], wide);
    token(&mut v, 11);
    block(&mut v, "MeshMaterialList");
    ints(&mut v, &[1, 1, 0]);
    token(&mut v, 10);
    word(&mut v, 1, "tint");
    for _ in 0..5 {
        token(&mut v, 11);
    }
    v
}

fn compressed(input: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut out = ((input.len() + 16) as u32).to_le_bytes().to_vec();
    let mut previous = None;
    for part in input.chunks(input.len().div_ceil(2)) {
        let mut codec = Compress::new(Compression::best(), false);
        if let Some(bytes) = previous {
            codec.set_dictionary(bytes)?;
        }
        let mut buf = vec![0; 32768];
        assert_eq!(
            codec.compress(part, &mut buf, FlushCompress::Finish)?,
            Status::StreamEnd
        );
        out.extend((part.len() as u16).to_le_bytes());
        out.extend((codec.total_out() as u16 + 2).to_le_bytes());
        out.extend(b"CK");
        out.extend(&buf[..codec.total_out() as usize]);
        previous = Some(part);
    }
    Ok(out)
}

#[test]
fn text_binary_and_dictionary_mszip_match_nested_golden() -> Test {
    for version in ["0302", "0303"] {
        for width in ["0032", "0064"] {
            let data = binary(width == "0064");
            for (flavor, payload) in [
                ("txt ", TEXT.as_bytes().to_vec()),
                ("bin ", data.clone()),
                ("tzip", compressed(TEXT.as_bytes())?),
                ("bzip", compressed(&data)?),
            ] {
                let mut bytes = format!("xof {version}{flavor}{width}").into_bytes();
                bytes.extend(payload);
                let m = parse_x(&bytes, Path::new("nested.x"))?;
                assert_eq!(m.indices, [0, 1, 2]);
                assert_eq!(m.vertices[0].position, DVec3::new(5., 4., 5.));
                assert_eq!(m.vertices[1].position, DVec3::new(3., 5., 5.));
                assert_eq!(m.vertices[0].uv, DVec2::new(0.25, 0.5));
                assert!(m.vertices.iter().all(|v| v.normal == DVec3::Z));
                assert_eq!(m.vertices[2].color, Some([1., 0., 0., 0.5]));
                let mat = &m.batches[0].material;
                assert_eq!(mat.color, [255, 127, 0, 255]);
                assert_eq!(mat.specular, [0, 0, 127]);
                assert!(mat.specular_enabled && mat.emissive_enabled);
                assert_eq!(mat.emissive, [0, 255, 0, 255]);
                assert_eq!(mat.daytime.as_deref(), Some("sign #1.png"));
                assert!(m.warnings.is_empty());
            }
        }
    }
    Ok(())
}

#[test]
fn adjacent_frames_inline_materials_and_unknown_blocks() -> Test {
    let file = b"xof 0303txt 0032
      template Placeholder {<00000000-0000-0000-0000-000000000000> DWORD x;}
      Frame A {FrameTransformMatrix {1,0,0,0,0,1,0,0,0,0,1,0,8,0,0,1;;}
      Mesh {4; 0;0;0;, 1;0;0;, 0;1;0;, 1;1;0;; 2; 3;0,1,2;, 3;2,1,3;;
      MeshMaterialList {1;1;0; Material {1;0;0;1;; 0; 0;0;0;; 0;0;0;; }}
      Custom {Nested {1;}}}}
      Frame B { // sibling
      Mesh {3; 0;0;0;, 1;0;0;, 0;1;0;; 1; 3;0,1,2;; }}";
    let m = parse_x(file, Path::new("a.x"))?;
    assert_eq!(m.batches.len(), 2);
    assert_eq!(m.batches[0].index_count, 6);
    assert_eq!(m.batches[0].material.color, [255, 0, 0, 255]);
    assert_eq!(m.vertices[0].position, DVec3::X * 8.);
    assert_eq!(m.vertices[4].position, DVec3::ZERO);
    assert_eq!(m.warnings.len(), 1);
    Ok(())
}

#[test]
fn declaration_words_reconstruct_corner_normals_and_uvs() -> Test {
    let row = "1065353216;0;0;1056964608;1065353216;";
    let text = format!(
        "xof 0303txt 0032 Mesh {{
        3; 0;0;0;, 1;0;0;, 0;1;0;; 1; 3;0,1,2;;
        DeclData {{2; 2;0;3;0;; 1;0;5;0;; 15; {row}{row}{row};}}
    }}"
    );
    let mesh = parse_x(text.as_bytes(), Path::new("decl.x"))?;
    assert_eq!(mesh.vertices.len(), 3);
    for v in mesh.vertices {
        assert_eq!(v.normal, DVec3::X);
        assert_eq!(v.uv, DVec2::new(0.5, 1.));
    }
    Ok(())
}

#[test]
fn invalid_counts_offsets_and_truncation_fail() -> Test {
    let p = Path::new("a.x");
    let mut data = b"xof 0303bin 0032".to_vec();
    data.extend(binary(false));
    for len in 0..data.len() {
        assert!(parse_x(&data[..len], p).is_err(), "byte {len}");
    }
    for malformed in [
        "xof 0303txt 0032 Mesh {4294967295;}",
        "xof 0303txt 0032 Mesh {1;0;0;0;;1;3;0,1,2;;}",
        "xof 0303txt 0032 Mesh {1;nan;0;0;;0;}",
        "xof 0303bzip0032 deadbeef",
        "xof 0303txt 0032 Frame {",
    ] {
        assert!(parse_x(malformed.as_bytes(), p).is_err());
    }
    Ok(())
}
