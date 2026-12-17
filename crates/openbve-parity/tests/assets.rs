//! MeshBuilder.Apply in OpenBveApi/Objects/Helpers/MeshBuilder.cs selects
//! one decal or separate alpha mask for day and night. Light maps key white.
#![forbid(unsafe_code)]
use openbve_formats::{Material, TransparencyClass, mesh::read_mesh, texture::TextureSlot};
use std::{error::Error, path::Path};

#[test]
fn load_both_legacy_csv_decals_through_material_slots() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/text");
    for object in ["Object/駅/decal.csv", "Train/車庫/decal.csv"] {
        let mesh = read_mesh(&root.join(object))?;
        assert!(mesh.warnings.is_empty(), "{:?}", mesh.warnings);
        let material = &mesh.batches[0].material;
        for slot in [TextureSlot::Daytime, TextureSlot::Nighttime] {
            let image = material
                .load_texture(slot)?
                .ok_or("missing material image")?;
            assert_eq!(image.transparency, TransparencyClass::PartialCutout);
            assert_eq!(image.rgba, [128, 128, 128, 0]);
        }
        assert!(material.load_texture(TextureSlot::LightMap)?.is_none());
    }
    Ok(())
}

#[test]
fn loksim_mask_overrides_color_key_and_lightmaps_use_white() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut mesh = read_mesh(&root.join("loksim/panel.l3dobj"))?;
    let m = &mut mesh.batches[0].material;
    assert!(
        m.load_texture(TextureSlot::Daytime)?
            .ok_or("missing texture")?
            .is_fully_transparent()
    );
    m.transparency_texture = m.daytime.clone();
    m.lightmap = m.daytime.clone();
    assert_eq!(
        m.load_texture(TextureSlot::Daytime)?
            .ok_or("missing mask")?
            .rgba,
        [0, 0, 255, 85]
    );
    assert_eq!(
        m.load_texture(TextureSlot::LightMap)?
            .ok_or("missing light map")?
            .rgba,
        [0, 0, 255, 255]
    );
    let missing = Material {
        daytime: Some("relative.bmp".into()),
        ..Default::default()
    };
    assert!(missing.load_texture(TextureSlot::Daytime).is_err());
    Ok(())
}
