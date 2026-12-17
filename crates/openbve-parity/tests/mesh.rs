//! Numeric reference from generate-mesh.ps1 (MeshBuilder.cs). Additional
//! cases adapt Studio's bve-formats/tests/csv_b3d.rs to C# face-corner
//! normals, material epochs and the 32-bit renderer-independent index layout.
#![forbid(unsafe_code)]
use glam::{DVec2, DVec3};
use openbve_formats::{
    common::{BlendMode, GlowAttenuation},
    mesh::{parse_b3d, parse_csv},
};
use std::{error::Error, fs, path::Path};
type Test = Result<(), Box<dyn Error>>;

#[test]
fn file_loaders_resolve_materials_at_declaring_asset() -> Test {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mesh");
    for name in ["day.csv", "link.x"] {
        let mesh = openbve_formats::mesh::read_mesh(&base.join(name))?;
        let material = &mesh.batches[0].material;
        let path = Path::new(material.daytime.as_ref().ok_or("missing daytime")?);
        assert!(path.is_absolute() && path.is_file());
        let image = openbve_formats::texture::load_texture(path, material.transparent_color)?;
        if name == "day.csv" {
            assert_eq!(material.lightmap, material.daytime);
            assert_eq!(image.rgba[3], 0);
            assert_eq!(mesh.warnings.len(), 1);
            assert!(mesh.warnings[0].message.contains("missing.bmp"));
        } else {
            assert_eq!(image.rgba[3], 255);
            assert!(mesh.warnings.is_empty());
        }
    }
    Ok(())
}

#[test]
fn store_rejected_boolean_flags_and_overlay_text() -> Test {
    let mesh = parse_b3d(
        "[MeshBuilder]\nCube 1,2,3\n[Texture]\n   Text Main, Line 2\nEnableCrossFading 1\nDisableShadowCasting 1\nWrapMode ClampRepeat",
        Path::new("sign.b3d"),
    )?;
    let m = &mesh.batches[0].material;
    assert_eq!(m.wrap, Some([false, true]));
    assert_eq!(mesh.warnings.len(), 2);
    assert!(!m.cross_fade && !m.no_shadow);
    assert_eq!(m.properties[0].1, "Main, Line 2");
    assert_eq!(m.properties[1].1, "1");
    assert_eq!(m.properties[2].1, "1");
    Ok(())
}

#[test]
fn transformed_csv_b3d_match_compiled_meshbuilder() -> Test {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mesh/mesh.txt");
    let golden = fs::read_to_string(&p)?;
    let csv = "CreateMeshBuilder\nAddVertex,1,2,3,1,2,3\nAddVertex,2,2,3,1,2,3\nAddVertex,1,3,3,1,2,3\nAddFace2,0,1,2\nSetTextureCoordinates,1,.5,1.5,.125,.25\nScale,-3,2,4\nRotate,0,1,0,60\nTranslate,1,2,3\nShear,1,0,0,0,2,0,.25\nMirror,0,0,1";
    let a = parse_csv(csv, &p)?;
    let b3d = csv
        .replace("CreateMeshBuilder", "[MeshBuilder]")
        .replace("AddVertex", "Vertex")
        .replace("AddFace2", "Face2")
        .replace("SetTextureCoordinates", "[Texture]\nCoordinates");
    let b3d = b3d
        .lines()
        .map(|s| s.replacen(',', " ", 1))
        .collect::<Vec<_>>()
        .join("\r\n");
    let b = parse_b3d(&b3d, &p)?;
    assert_eq!(a, b);
    assert_eq!(a.vertices.len(), 3);
    assert_eq!(a.indices, [0, 1, 2]);
    for (v, row) in a.vertices.iter().zip(golden.lines()) {
        let r = row
            .split_whitespace()
            .map(str::parse::<f64>)
            .collect::<Result<Vec<_>, _>>()?;
        assert!(v.position.distance(DVec3::from_slice(&r)) < 1e-12);
        assert!(v.normal.distance(DVec3::from_slice(&r[3..])) < 1e-12);
    }
    assert_eq!(a.vertices[1].uv, DVec2::new(0.5, 1.5));
    assert_eq!(a.vertices[1].light_uv, Some(DVec2::new(0.125, 0.25)));
    assert!(a.batches[0].double_sided);
    assert_eq!(a.batches[0].material.wrap, Some([false, true]));
    Ok(())
}

#[test]
fn material_epochs_and_scoped_all_transforms() -> Test {
    let csv = "CreateMeshBuilder\nAddVertex,0,0,0\nAddVertex,1,0,0\nAddVertex,0,1,0\nAddFace,0,1,2\nSetColor,12,22,33,100\nAddFace2,1,2,0\nLoadTexture,day.png,night.bmp\nSetDecalTransparentColor,0,0,255\nSetBlendMode,Additive,7.5,DivisionExponent2\nCreateMeshBuilder\nCube,1,2,3\nSetEmissiveColorAll,45,46,47,50\nTranslateAll,5,0,0\nScaleAll,2,1,1\nTranslate,0,3,0";
    let m = parse_csv(csv, Path::new("a.csv"))?;
    assert_eq!(m.batches.len(), 3);
    assert_eq!(m.batches[0].material.color, [12, 22, 33, 100]);
    assert_eq!(m.batches[1].material.color, [255; 4]);
    for b in &m.batches[..2] {
        let a = &b.material;
        assert_eq!(a.daytime.as_deref(), Some("day.png"));
        assert_eq!(a.nighttime.as_deref(), Some("night.bmp"));
        assert_eq!(a.transparent_color, Some([0, 0, 255]));
        assert_eq!(a.blend, BlendMode::Additive);
        assert_eq!(a.glow_half_distance, 8);
        assert_eq!(a.glow_attenuation, GlowAttenuation::DivideExponent2);
    }
    assert_eq!(m.vertices[0].position, DVec3::new(10., 0., 0.));
    assert_eq!(m.vertices[3].position, DVec3::new(12., 5., -3.));
    assert_eq!(m.batches[2].material.daytime, None);
    assert!(
        m.batches
            .iter()
            .all(|b| b.material.emissive_enabled && b.material.emissive == [45, 46, 47, 50])
    );
    Ok(())
}

#[test]
fn csv_and_b3d_accept_enum_cache_underscore_aliases() -> Test {
    // Formats.OpenBve/EnumCache.cs retries names after removing underscores.
    let csv = parse_csv(
        "Create_Mesh_Builder\nAdd_Vertex,0,0,0,Add_Face_2,0,1,2\nAdd_Vertex,1,0,0\nAdd_Vertex,0,1,0\nSet_Blend_Mode,Glow,6.5,Division_Exponent_2\nSet_Wrap_Mode,Repeat_Clamp",
        Path::new("signal.csv"),
    )?;
    let b3d = parse_b3d(
        "[Mesh_Builder]\nVertex 0,0,0\nVertex 1,0,0\nVertex 0,1,0\nFace_2 0,1,2\nBlend_Mode Glow,6.5,Divide_Exponent_2\nWrap_Mode Repeat_Clamp",
        Path::new("signal.b3d"),
    )?;
    assert_eq!(csv, b3d);
    assert!(csv.warnings.is_empty());
    assert_eq!(csv.indices, [0, 1, 2]);
    assert!(csv.batches[0].double_sided);
    let m = &csv.batches[0].material;
    assert_eq!(m.blend, BlendMode::Additive);
    assert_eq!(m.glow_half_distance, 6);
    assert_eq!(m.glow_attenuation, GlowAttenuation::DivideExponent2);
    assert_eq!(m.wrap, Some([true, false]));
    Ok(())
}

#[test]
fn missing_enum_arguments_reset_defaults_but_empty_fields_are_invalid() -> Test {
    let names = "CreateMeshBuilder\nCube,1,1,1\nSetWrapMode,RepeatRepeat\nSetBlendMode,Glow,15";
    let path = Path::new("lamps.csv");
    let reset = parse_csv(&format!("{names}\nSetWrapMode\nSetBlendMode"), path)?;
    assert!(reset.warnings.is_empty());
    let m = &reset.batches[0].material;
    assert_eq!(m.wrap, Some([false, false]));
    assert_eq!(m.blend, BlendMode::Normal);
    assert_eq!(m.glow_half_distance, 0);
    let invalid = parse_csv(&format!("{names}\nSetWrapMode,\nSetBlendMode,,10"), path)?;
    assert_eq!(invalid.warnings.len(), 2);
    let m = &invalid.batches[0].material;
    assert_eq!(m.wrap, Some([true, true]));
    assert_eq!(m.blend, BlendMode::Additive);
    assert_eq!(m.glow_half_distance, 15);
    Ok(())
}

#[test]
fn malformed_blending_fields_recover_independently() -> Test {
    // CSVB3DFile.GetBlendMode parses the distance with double.TryParse, not
    // TryParseDoubleVb6. A bad attenuation name retains the exponent-four default.
    let mesh = parse_csv(
        "CreateMeshBuilder\nCube,1,2,3\nSetBlendMode,Glow,5000,unknown\nSetBlendMode,bogus,1,None\nCreateMeshBuilder\nCube,2,3,4\nSetBlendMode,Additive,7m,DivideExponent2",
        Path::new("lamps.csv"),
    )?;
    let a = &mesh.batches[0].material;
    assert_eq!(a.blend, BlendMode::Additive);
    assert_eq!(a.glow_attenuation, GlowAttenuation::DivideExponent4);
    assert_eq!(a.glow_half_distance, 4095);
    let b = &mesh.batches[1].material;
    assert_eq!(b.blend, BlendMode::Additive);
    assert_eq!(b.glow_attenuation, GlowAttenuation::None);
    assert_eq!(b.glow_half_distance, 0);
    assert_eq!(
        mesh.warnings.iter().map(|w| w.line).collect::<Vec<_>>(),
        [3, 4, 7]
    );
    Ok(())
}

#[test]
fn cube_and_cylinder_use_flat_caps_and_smooth_sides() -> Test {
    let cube = parse_csv("CreateMeshBuilder\nCube,1,2,3", Path::new("a.csv"))?;
    assert_eq!(cube.indices.len(), 36);
    assert_eq!(cube.vertices.len(), 24);
    assert_eq!(&cube.indices[..6], &[0, 1, 2, 0, 2, 3]);
    assert_eq!(cube.vertices[0].normal, DVec3::NEG_Z);
    let c = parse_b3d("[MeshBuilder]\nCylinder 4,1,2,2", Path::new("a.b3d"))?;
    assert_eq!(c.indices.len(), 42); // Cylinder.cs appends a closing degenerate triangle on each cap
    assert_eq!(&c.indices[..6], &[2, 3, 1, 2, 1, 0]);
    assert!(
        c.vertices[0]
            .normal
            .distance(DVec3::new(2., 1., 0.).normalize())
            < 1e-12
    );
    assert_eq!(c.vertices[c.indices[24] as usize].normal, DVec3::NEG_Y);
    assert_eq!(c.vertices[c.indices[33] as usize].normal, DVec3::Y);
    Ok(())
}

#[test]
fn malformed_normal_components_warn_without_dropping_station_faces() -> Test {
    // CSVB3DFile.GetNextVertex/GetVector3 and NumberFormats.TryParseDoubleVb6.
    let mesh = parse_b3d(
        "[MeshBuilder]\nVertex 0,0,0,0,-,1,0\nVertex 1,0,0\nVertex 0,1,0\nFace 0,1,2",
        Path::new("station.b3d"),
    )?;
    assert_eq!(mesh.indices.len(), 3);
    assert_eq!(mesh.vertices[0].normal, DVec3::Z);
    assert!(
        mesh.warnings
            .iter()
            .any(|w| w.line == 2 && w.message.contains("argument 5"))
    );
    Ok(())
}

#[test]
fn generated_and_authored_normals_do_not_bleed_across_edges() -> Test {
    let m = parse_csv(
        "CreateMeshBuilder\nAddVertex,0,0,0,0,5,0\nAddVertex,1,0,0\nAddVertex,0,1,0\nAddVertex,0,0,1\nAddFace,0,1,2\nAddFace,0,2,3\nGenerateNormals",
        Path::new("a.csv"),
    )?;
    assert_eq!(m.vertices[0].normal, DVec3::Y);
    assert_eq!(m.vertices[m.indices[2] as usize].normal, DVec3::Z);
    assert_eq!(m.vertices[m.indices[4] as usize].normal, DVec3::X);
    Ok(())
}

#[test]
fn primitive_normal_offsets_and_mirror_all_distinguish_active_builder() -> Test {
    // Plugin.NewParser.currentNormals only grows for AddVertex, even when
    // a procedural primitive has already filled the first vertex slots.
    let b = "CreateMeshBuilder\nCube,1,1,1\nAddVertex,0,0,0,1,0,0\nAddFace,0,1,2\n";
    let m = parse_csv(&format!("{b}{b}MirrorAll,0,0,1"), Path::new("a.csv"))?;
    let normal = |i: usize| m.vertices[m.indices[i] as usize].normal;
    assert_eq!(normal(38), DVec3::X);
    assert_eq!(normal(77), DVec3::NEG_X);
    assert_eq!(normal(36), DVec3::Z);
    assert_eq!(normal(75), DVec3::Z);
    Ok(())
}

#[test]
fn u32_indices_cover_large_single_builder() -> Test {
    let mut csv = String::from("CreateMeshBuilder\n");
    csv.push_str(&"AddVertex,0,0,0\n".repeat(70_001));
    csv.push_str("AddVertex,1,0,0\nAddVertex,0,1,0\nAddFace,70000,70001,70002");
    let m = parse_csv(&csv, Path::new("big.csv"))?;
    assert_eq!(m.vertices.len(), 70_003);
    assert_eq!(m.indices, [70000, 70001, 70002]);
    Ok(())
}

#[test]
fn malformed_geometry_unknown_commands_and_multicolumn() -> Test {
    let p = Path::new("test.csv");
    assert!(parse_csv("CreateMeshBuilder\nAddFace,0,1,33", p).is_err());
    let m = parse_csv(
        "CreateMeshBuilder\rAddVertex,0,0,0,AddFace,0,1,2\rAddVertex,1m,0,0\rAddVertex,0,1,0\rUnexpectedCommand,42",
        p,
    )?;
    assert_eq!(m.indices, [0, 1, 2]);
    assert_eq!(m.warnings.len(), 1);
    Ok(())
}

#[test]
fn compiled_vb6_prefixes_match_mesh_and_animation_fields() -> Test {
    use openbve_formats::animated::{AnimatedSection, parse_animated};
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mesh/prefixes.txt");
    for row in fs::read_to_string(&path)?.lines() {
        let (value, expected) = row.split_once('\t').ok_or("invalid fixture")?;
        let expected: f64 = expected.parse()?;
        let mesh = parse_csv(&format!("CreateMeshBuilder\nCube,{value},1,1"), &path)?;
        assert_eq!(mesh.vertices[0].position.x, expected);
        let doc = parse_animated(
            &format!("[Object]\nPosition={value},1,1\nStates=a.csv"),
            &path,
        )?;
        let [AnimatedSection::Object(obj)] = doc.sections.as_slice() else {
            return Err("expected one object".into());
        };
        assert_eq!(obj.position.x, expected);
    }
    Ok(())
}

#[test]
fn numeric_prefix_and_color_recovery_follow_vb6() -> Test {
    let m = parse_csv(
        "CreateMeshBuilder\nCube, 1.2E+2m,–1 0m,2.5E+foo\nSetColor,500,invalid,0.5,-2",
        Path::new("a.csv"),
    )?;
    assert_eq!(m.vertices[0].position, DVec3::new(120., -10., -2.5));
    assert_eq!(m.batches[0].material.color, [255, 0, 0, 255]);
    assert_eq!(m.warnings.len(), 3);
    Ok(())
}

#[test]
fn absent_primitive_arguments_differ_from_empty_fields() -> Test {
    // CSVB3DFile.GetNextVector3 and TryGetNextDoubleArray skip zero-length
    // argument arrays. An explicitly empty field still supplies zero.
    let p = Path::new("test.csv");
    let m = parse_csv("CreateMeshBuilder\nCube\nCylinder\nCube,1,2,3", p)?;
    assert_eq!(m.indices.len(), 36);
    assert_eq!(m.vertices[0].position, DVec3::new(1., 2., -3.));
    assert_eq!(m.warnings.len(), 1);
    let m = parse_csv("CreateMeshBuilder\nCube,,,", p)?;
    assert_eq!(m.indices.len(), 36);
    assert!(m.vertices.iter().all(|v| v.position == DVec3::ZERO));
    Ok(())
}
