//! Plugin.Parser.cs adds include offsets to object states, copies sounds
//! unchanged and consumes the last object for a state-change sound.
#![forbid(unsafe_code)]
use glam::DVec3;
use openbve_formats::{FormatError, animated::load_animated, texture::TextureSlot};
use std::{
    error::Error,
    path::{Path, PathBuf},
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/animated")
        .join(name)
}

#[test]
fn nested_includes_keep_source_relative_references_and_offsets() -> Result<(), Box<dyn Error>> {
    let collection = load_animated(&fixture("assembly.animated"), None)?;
    let [object] = collection.objects.as_slice() else {
        return Err("included objects".into());
    };
    assert_eq!(object.declaration.position, DVec3::new(5., 7., 9.));
    let [Some(mesh), None, None] = object.states.as_slice() else {
        return Err("state slots".into());
    };
    assert_eq!(collection.warnings.len(), 1, "{:?}", collection.warnings);
    assert!(collection.warnings[0].message.contains("absent.csv"));
    let material = &mesh.batches[0].material;
    assert_eq!(material.wrap, Some([true, true]));
    assert!(
        material
            .load_texture(TextureSlot::Daytime)?
            .ok_or("texture")?
            .is_fully_transparent()
    );
    let [sound, change] = collection.sounds.as_slice() else {
        return Err("sounds".into());
    };
    assert_eq!(sound.declaration.position, DVec3::new(7., 8., 9.));
    assert!(sound.object.is_none());
    let file = sound.files[0].as_ref().ok_or("sound path")?;
    assert!(file.0.ends_with("animated/click.wav"));
    assert_eq!(change.files, [Some(file.clone()), None, Some(file.clone())]);
    let controlled = change
        .object
        .as_ref()
        .ok_or("missing state-change object")?;
    assert_eq!(controlled.declaration.position, DVec3::new(1., 2., 3.));
    assert_eq!(
        controlled.states[0]
            .as_ref()
            .ok_or("static include")?
            .indices
            .len(),
        3
    );
    Ok(())
}

#[test]
fn include_cycle_is_a_typed_error() {
    assert!(matches!(load_animated(&fixture("cycle.animated"), None),
        Err(FormatError::Invalid(message)) if message.contains("cycle")));
}
