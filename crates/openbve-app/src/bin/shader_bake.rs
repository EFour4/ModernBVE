//! Deterministic offline shader precompiler for ModernBVE (`assets/shaders-bin/`).
//!
//! Emits verified `.spv` (Vulkan 1.3), signed `.dxil` (DX12 SM 6.6 via pinned DXC),
//! and `.cso` (DX11 SM 5.0 via FXC on Windows) alongside a BLAKE3 `manifest.json`.
#![forbid(unsafe_code)]

use anyhow::{Context, Result, bail};
use openbve_rhi::shader::{ShaderKind, Stage, StaticShaderSpec, bake_all, verify_bundle};
use std::{env, path::PathBuf, time::Instant};

fn all_static_shaders() -> Vec<StaticShaderSpec> {
    let mut specs = openbve_rhi::shader::static_shaders();
    specs.extend(openbve_render::static_shaders());
    specs.push(StaticShaderSpec {
        name: "present_compose_fs".into(),
        kind: ShaderKind::Presentation,
        stage: Stage::Fragment,
        entry: "blit".into(),
        wgsl: include_str!("../desktop/compose.wgsl").into(),
        dxil_hlsl: None,
        emit_sm5: true,
        emit_dxil: true,
    });
    specs
}

fn main() -> Result<()> {
    let mut out = PathBuf::from("assets").join("shaders-bin");
    let mut dxc: Option<PathBuf> = None;
    let mut spirv_only = false;
    let mut verify_only = false;

    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let flag = arg.to_str().context("non-UTF-8 argument")?;
        match flag {
            "--out" => {
                out = PathBuf::from(args.next().context("missing path after --out")?);
            }
            "--dxc" => {
                dxc = Some(PathBuf::from(
                    args.next().context("missing compiler path after --dxc")?,
                ));
            }
            "--spirv-only" => spirv_only = true,
            "--verify" => verify_only = true,
            "-h" | "--help" => {
                println!(
                    "Usage: modernbve-shader-bake [--out DIR] [--dxc PATH] [--spirv-only] [--verify]"
                );
                return Ok(());
            }
            other => bail!("unknown argument: {other}"),
        }
    }

    let start = Instant::now();
    if verify_only {
        let count = verify_bundle(&out).context("verifying shader bundle")?;
        println!(
            "Verified {count} precompiled shaders in {} ({:.2} ms)",
            out.display(),
            start.elapsed().as_secs_f64() * 1000.
        );
        return Ok(());
    }

    let specs = all_static_shaders();
    let summary = bake_all(&out, &specs, dxc.as_deref(), spirv_only)
        .with_context(|| format!("precompiling shaders into {}", out.display()))?;
    let verified = verify_bundle(&out).context("post-bake verification failed")?;
    println!(
        "Baked & verified {verified}/{} shaders (spv={}, dxil={}, cso={}) -> {} [manifest={}] in {:.2} s",
        summary.shaders,
        summary.spv_count,
        summary.dxil_count,
        summary.cso_count,
        out.display(),
        &summary.manifest_blake3[..16],
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
