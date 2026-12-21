//! Portable layout and input checks performed before native recording.
use crate::{
    Buffer, BufferKind, IndexedIndirect, Instance, Pipeline, PipelineKind, Result, RhiError,
    Shader, Texture, TextureFormat,
    shader::{self, Stage, Translation},
};

pub(crate) fn copy_words(
    src: &impl Buffer,
    from: u32,
    dst: &impl Buffer,
    to: u32,
    count: u32,
    same: bool,
) -> Result<()> {
    if same
        || count == 0
        || from
            .checked_add(count)
            .is_none_or(|end| end > src.size_bytes() / 4)
        || to
            .checked_add(count)
            .is_none_or(|end| end > dst.size_bytes() / 4)
    {
        return Err(RhiError::Invalid("invalid or aliased buffer copy"));
    }
    Ok(())
}

pub(crate) fn buffer(kind: BufferKind, words: &[u32]) -> Result<u32> {
    if words.is_empty()
        || (kind == BufferKind::Indirect && !words.len().is_multiple_of(IndexedIndirect::WORDS))
    {
        return Err(RhiError::Invalid(
            "empty buffer or incomplete indirect record",
        ));
    }
    u32::try_from(size_of_val(words))
        .map_err(|_| RhiError::Invalid("buffer exceeds u32 byte range"))
}

pub(crate) fn texture(width: u32, height: u32) -> Result<()> {
    // Use the D3D feature level 11 upper bound on the portable path.
    if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
        return Err(RhiError::Invalid("invalid texture extent"));
    }
    Ok(())
}

pub(crate) fn shader(input: Shader<'_>, stage: Stage) -> Result<Translation> {
    let translated = shader::translate(input.wgsl, stage, input.entry)?;
    layout(translated, stage)
}

pub(crate) fn presentation(fragment: Shader<'_>) -> Result<Translation> {
    let translated = shader::translate(fragment.wgsl, Stage::Fragment, fragment.entry)?;
    if !matches!(translated.bindings.as_slice(),
        [(0,naga::AddressSpace::Storage { access })] if *access == naga::StorageAccess::LOAD)
    {
        return Err(RhiError::Invalid(
            "present requires one read-only storage binding",
        ));
    }
    Ok(translated)
}

pub(crate) fn sampled_bindings_match(bindings: &[(u32, naga::AddressSpace)], count: usize) -> bool {
    let mut slots: Vec<_> = bindings.iter().map(|(slot, _)| *slot).collect();
    slots.sort_unstable();
    slots.into_iter().eq(0..5 + count as u32)
}

pub(crate) fn sampled(input: Shader<'_>, count: usize) -> Result<Translation> {
    if !(1..=crate::MATERIAL_REGISTERS.len()).contains(&count) {
        return Err(RhiError::Invalid("expected one to sixteen material arrays"));
    }
    let translated = shader::translate_sampled(input)?;
    if !sampled_bindings_match(&translated.bindings, count) {
        return Err(RhiError::Invalid(
            "material pipeline bindings do not match the texture arrays and samplers",
        ));
    }
    Ok(translated)
}

pub(crate) fn layout_bindings_valid(bindings: &[(u32, naga::AddressSpace)], stage: Stage) -> bool {
    match (stage, bindings) {
        (_, []) => true,
        (Stage::Compute, [(0, naga::AddressSpace::Storage { access })])
            if access.contains(naga::StorageAccess::STORE) =>
        {
            true
        }
        _ => false,
    }
}

pub(crate) fn presentation_bindings_valid(bindings: &[(u32, naga::AddressSpace)]) -> bool {
    matches!(
        bindings,
        [(0, naga::AddressSpace::Storage { access })] if *access == naga::StorageAccess::LOAD
    )
}

pub(crate) fn layout(translated: Translation, stage: Stage) -> Result<Translation> {
    if !layout_bindings_valid(&translated.bindings, stage) {
        return Err(RhiError::Invalid(
            "shader resources incompatible with pipeline layout",
        ));
    }
    Ok(translated)
}

pub(crate) fn dispatch(
    pipeline: &impl Pipeline,
    storage: &impl Buffer,
    groups: [u32; 3],
) -> Result<()> {
    if pipeline.kind() != PipelineKind::Compute || storage.kind() == BufferKind::Index {
        return Err(RhiError::Invalid(
            "dispatch requires a compute pipeline and writable buffer",
        ));
    }
    if groups.iter().any(|n| !(1..=65535).contains(n)) {
        return Err(RhiError::Invalid("invalid dispatch dimensions"));
    }
    Ok(())
}

pub(crate) fn draw(
    pipeline: &impl Pipeline,
    color: &impl Texture,
    depth: &impl Texture,
    indices: &impl Buffer,
    arguments: &impl Buffer,
) -> Result<()> {
    if pipeline.kind() != PipelineKind::Render {
        return Err(RhiError::Invalid("draw requires a render pipeline"));
    }
    if color.format() != TextureFormat::Rgba8Unorm
        || depth.format() != TextureFormat::Depth32Float
        || color.extent() != depth.extent()
    {
        return Err(RhiError::Invalid(
            "draw requires matching RGBA8 and D32 targets",
        ));
    }
    if indices.kind() != BufferKind::Index || arguments.kind() != BufferKind::Indirect {
        return Err(RhiError::Invalid(
            "draw requires index and indirect buffers",
        ));
    }
    Ok(())
}

pub(crate) fn blas(vertices: &[[f32; 3]], indices: &[u32]) -> Result<()> {
    if vertices.is_empty()
        || indices.is_empty()
        || !indices.len().is_multiple_of(3)
        || size_of_val(vertices) > u32::MAX as usize
        || size_of_val(indices) > u32::MAX as usize
        || !vertices.iter().flatten().all(|v| v.is_finite())
        || indices.iter().any(|&i| i as usize >= vertices.len())
    {
        return Err(RhiError::Invalid("invalid indexed triangle geometry"));
    }
    Ok(())
}

pub(crate) fn tlas<B>(instances: &[Instance<'_, B>]) -> Result<()> {
    if instances.is_empty() || instances.len() > 0xff_ffff {
        return Err(RhiError::Invalid("invalid TLAS instance count"));
    }
    for instance in instances {
        let [a, b, c] = instance.transform.map(|row| row.map(f64::from));
        let determinant = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);
        if instance.id > 0xff_ffff
            || !instance.transform.iter().flatten().all(|v| v.is_finite())
            || determinant == 0.0
        {
            return Err(RhiError::Invalid("invalid acceleration structure instance"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acceleration_inputs_reject_nonfinite_or_singular_data() -> Result<()> {
        let mut vertices = [[0., 1., 0.], [1., 0., 0.], [0., 0., 0.]];
        blas(&vertices, &[0, 1, 2])?;
        vertices[2][0] = f32::NAN;
        assert!(matches!(
            blas(&vertices, &[0, 1, 2]),
            Err(RhiError::Invalid(_))
        ));
        let mut instance = Instance {
            blas: &(),
            transform: [[-1., 0., 0., 3.], [0., 1., 0., 0.], [0., 0., 1., 0.]],
            id: 0xff_ffff,
            mask: 0,
        };
        tlas(std::slice::from_ref(&instance))?;
        instance.transform[1][3] = f32::INFINITY;
        assert!(matches!(
            tlas(std::slice::from_ref(&instance)),
            Err(RhiError::Invalid(_))
        ));
        instance.transform[1] = instance.transform[0];
        assert!(matches!(tlas(&[instance]), Err(RhiError::Invalid(_))));
        Ok(())
    }
}
