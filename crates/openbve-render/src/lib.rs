//! Scene preparation, visibility, and lighting above the graphics interface.
//!
//! Reference renderer entry point is `reference/OpenBVE-master/source/LibRender2/BaseRenderer.cs`.

#![forbid(unsafe_code)]

mod frame;
mod material;
pub use material::{
    DERIVED_MIP_SCHEMA_VERSION, DerivedMipBlob, EmitterOverride, Finish, ImageId, MaterialState,
    ParkedMaterials, PreparedTextures, Residency, TextureCacheKey, TexturePreparePlan,
    TextureUpload, default_texture_budget,
};
pub mod geometry;
pub mod lighting;
pub mod switch_map;
pub mod texture;
pub mod ui;
pub mod visibility;
pub use frame::*;

/// Complete list of static compute shaders and 1..=16 material shader variants
/// owned by `openbve-render` for offline precompilation (`assets/shaders-bin/`).
pub fn static_shaders() -> Vec<openbve_rhi::shader::StaticShaderSpec> {
    use openbve_rhi::shader::{ShaderKind, Stage, StaticShaderSpec};
    let common = include_str!("lighting/common.wgsl");
    let inline = [common, include_str!("lighting/inline.wgsl")].join("\n");
    let fallback = [common, include_str!("lighting/fallback/fallback.wgsl")].join("\n");
    let shadows = include_str!("lighting/fallback/shadows.wgsl");
    let visibility = include_str!("visibility/visibility.wgsl");
    let bins = include_str!("bin.wgsl");

    let compute = |name: &str, wgsl: &str, entry: &str, emit_sm5: bool| StaticShaderSpec {
        name: name.into(),
        kind: ShaderKind::Standard,
        stage: Stage::Compute,
        entry: entry.into(),
        wgsl: wgsl.into(),
        dxil_hlsl: None,
        emit_sm5,
        emit_dxil: true,
    };

    let mut specs = vec![
        compute("render_vis_begin_early", visibility, "begin_early", true),
        compute("render_vis_begin_late", visibility, "begin_late", true),
        compute("render_vis_reduce", visibility, "reduce", true),
        compute("render_vis_advance", visibility, "advance", true),
        compute("render_vis_cull", visibility, "cull", true),
        compute(
            "render_spline_place",
            include_str!("geometry/spline.wgsl"),
            "place",
            true,
        ),
        compute("render_init", include_str!("init.wgsl"), "initialize", true),
        compute("render_bin_early", bins, "early", true),
        compute("render_bin_late", bins, "late", true),
        compute("render_bin_wide", bins, "wide", true),
        compute(
            "render_taa_resolve",
            include_str!("taa.wgsl"),
            "resolve",
            true,
        ),
        compute(
            "render_upscale",
            include_str!("upscale.wgsl"),
            "upscale",
            true,
        ),
        compute("light_composite", common, "composite", true),
        compute(
            "light_exposure_hist",
            include_str!("lighting/exposure.wgsl"),
            "exposure_hist",
            true,
        ),
        compute(
            "light_exposure_adapt",
            include_str!("lighting/exposure.wgsl"),
            "exposure_adapt",
            true,
        ),
        // Inline RT denoiser/lighting shaders are used on DX12 and Vulkan only.
        compute("light_inline_temporal", &inline, "temporal", false),
        compute("light_inline_wavelet_one", &inline, "wavelet_one", false),
        compute("light_inline_wavelet_two", &inline, "wavelet_two", false),
        compute("light_inline_noisy", &inline, "noisy", false),
        compute("light_raster_clear", shadows, "clear_shadows", true),
        compute("light_raster_shadows", shadows, "shadows", true),
        compute("light_raster_strips", shadows, "shadow_strips", true),
        compute("light_raster_fallback", &fallback, "fallback", true),
    ];

    for count in 1..=openbve_rhi::MATERIAL_REGISTERS.len() {
        specs.push(StaticShaderSpec {
            name: format!("render_material_{count:02}"),
            kind: ShaderKind::Sampled,
            stage: Stage::Compute,
            entry: "shade".into(),
            wgsl: material::material_shader_source(count),
            dxil_hlsl: None,
            emit_sm5: true,
            emit_dxil: true,
        });
    }
    specs
}
