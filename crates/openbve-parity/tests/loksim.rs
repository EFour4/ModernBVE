//! Hand-derived fixtures from Plugins/Object.LokSim/ObjectParser.cs and
//! GroupParser.cs. A unit X rotated about +Y by 90° then +Z by 90° gives
//! -Z. Positions add after rotation. The one-pixel source makes UVs literal.
#![forbid(unsafe_code)]
use glam::{DVec2, DVec3};
use openbve_formats::{
    BatchAction,
    mesh::read_mesh,
    script::{ScriptHost, ScriptState, Variable},
};
use std::{
    error::Error,
    path::{Path, PathBuf},
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/loksim")
        .join(name)
}

#[test]
fn pixel_uvs_and_first_pixel_key_survive_per_face_duplication() -> Result<(), Box<dyn Error>> {
    let mesh = read_mesh(&fixture("panel.l3dobj"))?;
    assert_eq!(mesh.indices, [4, 5, 6, 7, 8, 9]);
    assert_eq!(mesh.vertices[5].position, mesh.vertices[7].position);
    assert_eq!(mesh.vertices[5].uv, DVec2::X);
    assert_eq!(mesh.vertices[7].uv, DVec2::X * 0.5);
    assert_eq!(mesh.vertices[7].normal, DVec3::Z);
    let batch = &mesh.batches[0];
    assert!(batch.double_sided);
    assert_eq!(batch.material.transparent_color, Some([0, 0, 255]));
    assert!(mesh.warnings.is_empty());
    Ok(())
}

struct Cab {
    reverser: f64,
}
impl ScriptHost for Cab {
    fn query(&mut self, var: Variable, _: Option<i32>) -> f64 {
        match var {
            Variable::ReverserNotch => self.reverser,
            Variable::LeftDoors => 1.,
            _ => 0.,
        }
    }
}

#[test]
fn group_rotation_translation_and_show_on_match_reference() -> Result<(), Box<dyn Error>> {
    let mesh = read_mesh(&fixture("outer.l3dgrp"))?;
    assert_eq!(mesh.indices.len(), 12);
    assert!(
        mesh.vertices[5]
            .position
            .distance(DVec3::new(11., 22., 32.))
            < 1e-12
    );
    assert!(mesh.vertices[5].normal.distance(DVec3::Y) < 1e-12);
    assert_eq!(mesh.vertices[14].position, DVec3::new(-4., 0., 0.));
    let controller = &mesh.controllers[0];
    assert_eq!(controller.batches, 1..2);
    let BatchAction::State(ref program) = controller.action else {
        return Err("expected state function".into());
    };
    // The original translator maps the LokSim token 'or' to '&'.
    for (reverser, expected) in [(-1., 0.), (1., -1.)] {
        assert_eq!(
            program.evaluate(&mut Cab { reverser }, &mut ScriptState::default(), 0.),
            expected
        );
    }
    Ok(())
}

#[test]
fn billboard_is_a_y_axis_script_and_cycles_are_diagnosed() -> Result<(), Box<dyn Error>> {
    let mesh = read_mesh(&fixture("billboard.l3dobj"))?;
    assert_eq!(mesh.batches[0].material.transparent_color, Some([0; 3]));
    assert!(!mesh.batches[0].double_sided);
    assert_eq!(mesh.vertices[3].normal, DVec3::Z);
    assert!(matches!(mesh.controllers[0].action,BatchAction::Rotate{axis,..} if axis == DVec3::Y));
    assert!(read_mesh(&fixture("cycle.l3dgrp")).is_err());
    Ok(())
}
