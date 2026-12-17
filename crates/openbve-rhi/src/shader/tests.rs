use super::*;

const GRAPHICS: &str = r#"
    @group(0) @binding(1) var image: texture_2d<f32>;
    @group(0) @binding(2) var linear_sampler: sampler;

    @vertex fn vs() -> @builtin(position) vec4f {
        return vec4f(0.0, 0.0, 0.5, 1.0);
    }
    @fragment fn fs() -> @location(0) vec4f {
        return textureSample(image, linear_sampler, vec2f(0.5));
    }
"#;
const COMPUTE: &str = r#"
    @group(0) @binding(0) var<storage, read_write> output_words: array<u32>;
    override factor: u32 = 7u;
    @compute @workgroup_size(4)
    fn InputPatch(@builtin(global_invocation_id) id: vec3u) {
        output_words[id.x] = factor * id.x;
    }
"#;

#[test]
fn deterministic_compute_has_one_raw_uav_and_spirv_header() -> Result<(), ShaderError> {
    let compiled = translate(COMPUTE, Stage::Compute, "InputPatch")?;
    assert_eq!(compiled, translate(COMPUTE, Stage::Compute, "InputPatch")?);
    assert_eq!(compiled.spirv.first(), Some(&0x0723_0203));
    assert!(compiled.spirv.len() > 5);
    for target in [compiled.sm5, compiled.sm6] {
        // InputPatch is an HLSL keyword. Native compilation needs the reflected symbol.
        assert_ne!(target.entry, "InputPatch");
        assert!(target.source.contains("RWByteAddressBuffer"));
        assert_eq!(target.source.matches("register(").count(), 1);
        assert!(target.source.contains("register(u0)"));
        assert!(target.source.contains(&format!("void {}(", target.entry)));
    }
    Ok(())
}

#[test]
fn spirv_entry_model_and_descriptor_decorations() -> Result<(), ShaderError> {
    use spirv::{Decoration, ExecutionModel, Op};
    for (source, stage, name, model, expected) in [
        (
            GRAPHICS,
            Stage::Vertex,
            "vs",
            ExecutionModel::Vertex,
            vec![],
        ),
        (
            GRAPHICS,
            Stage::Fragment,
            "fs",
            ExecutionModel::Fragment,
            vec![1, 2],
        ),
        (
            COMPUTE,
            Stage::Compute,
            "InputPatch",
            ExecutionModel::GLCompute,
            vec![0],
        ),
    ] {
        let compiled = translate(source, stage, name)?;
        let mut stream = &compiled.spirv[5..];
        let mut models = Vec::new();
        let mut bindings = Vec::new();
        let mut sets = Vec::new();
        while let Some(&header) = stream.first() {
            let count = (header >> 16) as usize;
            assert!((1..=stream.len()).contains(&count));
            let (inst, rest) = stream.split_at(count);
            stream = rest;
            match Op::from_u32(header & 0xffff) {
                Some(Op::EntryPoint) => models.push(inst[1]),
                Some(Op::Decorate) if inst[2] == Decoration::Binding as u32 => {
                    bindings.push(inst[3])
                }
                Some(Op::Decorate) if inst[2] == Decoration::DescriptorSet as u32 => {
                    sets.push(inst[3])
                }
                _ => {}
            }
        }
        bindings.sort_unstable();
        assert_eq!(models, [model as u32]);
        assert_eq!(bindings, expected);
        assert_eq!(sets, vec![0; expected.len()]);
    }
    Ok(())
}

#[test]
fn isolates_graphics_stages_and_binds_samplers_directly() -> Result<(), ShaderError> {
    let vertex = translate(GRAPHICS, Stage::Vertex, "vs")?;
    let pixel = translate(GRAPHICS, Stage::Fragment, "fs")?;
    assert_ne!(vertex.spirv, pixel.spirv);
    for target in [vertex.sm5, vertex.sm6] {
        assert!(target.source.contains("SV_Position"));
        assert!(!target.source.contains("register("));
    }
    for target in [pixel.sm5, pixel.sm6] {
        assert!(target.source.contains("register(t1)"));
        assert!(target.source.contains("register(s2)"));
        assert!(!target.source.contains("space"));
        assert!(!target.source.contains("nagaSamplerHeap"));
    }
    Ok(())
}

#[test]
fn reports_location_for_bad_wgsl_and_rejects_invalid_stage_or_binding() {
    assert!(matches!(translate("@@", Stage::Vertex, "vs"),
        Err(ShaderError::Parse(diagnostic)) if diagnostic.contains("wgsl:1:")));
    assert!(matches!(
        translate("@vertex fn vs() {}", Stage::Vertex, "vs"),
        Err(ShaderError::Validation(_))
    ));
    assert!(matches!(
        translate(GRAPHICS, Stage::Fragment, "vs"),
        Err(ShaderError::Entry(Stage::Fragment, _))
    ));
    assert!(matches!(
        translate(
            &COMPUTE.replace("@group(0)", "@group(1)"),
            Stage::Compute,
            "InputPatch"
        ),
        Err(ShaderError::Binding(_))
    ));
    assert!(matches!(
        translate(&COMPUTE.replace(" = 7u", ""), Stage::Compute, "InputPatch"),
        Err(ShaderError::Specialization(_))
    ));
}

#[test]
fn dxc_validates_all_stages_and_is_reproducible() -> Result<(), ShaderError> {
    let Some(compiler) = find_dxc() else {
        if cfg!(windows) || std::env::var_os("DXC").is_some() {
            return Err(ShaderError::Dxc(
                "install the Windows SDK or set DXC to the compiler path".into(),
            ));
        }
        return Ok(());
    };
    let reverse_z = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/reverse_z.wgsl"
    ));
    for (source, stage, entry) in [
        (GRAPHICS, Stage::Vertex, "vs"),
        (GRAPHICS, Stage::Fragment, "fs"),
        (COMPUTE, Stage::Compute, "InputPatch"),
        (reverse_z, Stage::Vertex, "vs"),
        (reverse_z, Stage::Fragment, "fs"),
    ] {
        let shader = translate(source, stage, entry)?;
        let dxil = shader.compile_dxil(&compiler)?;
        assert!(dxil.windows(4).any(|chunk| chunk == b"DXIL"));
        assert_eq!(dxil, shader.compile_dxil(&compiler)?);
    }
    let mut invalid = translate(GRAPHICS, Stage::Vertex, "vs")?;
    invalid.sm6.source = "#error diagnostic_probe".into();
    assert!(matches!(invalid.compile_dxil(&compiler),
        Err(ShaderError::Dxc(message)) if message.contains("diagnostic_probe")));
    Ok(())
}
