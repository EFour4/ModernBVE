# AGENTS.md — OpenBVE-RS Architecture & Verification Harness

## 1. Mission & Ground Truth
- `./reference/OpenBVE-master/source/` is the read-only C# ground truth (`OpenBVE`, `OpenBveApi`, `LibRender2`, format plugins, and physics).
- Never guess legacy file format quirks or train physics constants. Inspect the corresponding C# source in `./reference/OpenBVE-master/source/` first and write a parity test before moving on.
- The workspace path may contain spaces. Use `std::path::Path` or `PathBuf` for paths, anchor test fixtures at `CARGO_MANIFEST_DIR`, and quote shell paths or pass arguments separately.

## Donor Rust workspace
- Inspect the local `openbve-route-studio` checkout before implementing math, formats, mesh processing or BVHs. Adapt its pure Rust logic and tests after comparing with the C# source. Preserve license notices.
- Check every reused parser against the simulator, including runtime-only commands. Extend the AST and add parity cases for missing behavior. Never silently discard directives.
- Keep editor UI and wgpu dependencies out of the simulator. Extract renderer-independent geometry and materials. Keep native backends in `openbve-rhi`.

## 2. Workspace Layout (Strict Modular Boundaries)
- `crates/openbve-math`: Dual-precision coordinates (`WorldPos64` in `f64` for 100+ km routes converted to camera-relative `f32` via `glam` to prevent floating-point jitter), track splines, AABBs, frustums.
- `crates/openbve-formats`: Parsers for `.csv`/`.rw` routes, `.b3d`/`.csv`/`.animated`/`.x`/`.loksim3d` meshes (upgraded to 32-bit vertex indices), `.ace`/standard textures, `train.dat`, `panel2.cfg`, and `ats.cfg` with explicit encoding detection (`encoding_rs` for UTF-8, Shift-JIS, Big5, Windows-1252).
- `crates/openbve-rhi`: Trait-based Render Hardware Interface + Frame Graph supporting runtime selection (`--backend vulkan|dx12|dx11`):
  - `vulkan`: `ash` + `gpu-allocator`, Vulkan 1.3, bindless descriptor indexing, `VK_KHR_acceleration_structure` + `VK_KHR_ray_query`.
  - `dx12`: `windows` crate (`Direct3D12`), SM 6.6 bindless heaps, `ExecuteIndirect`, DXR 1.1 (`RaytracingAccelerationStructure` + inline `RayQuery`).
  - `dx11`: `windows` crate (`Direct3D11` FL 11_0/11_1), SM 5.0 HLSL via `naga`, instanced indirect batching, automatic raster/compute lighting fallback (zero hardware RT assumptions on DX11).
- `crates/openbve-render`: GPU-driven renderer, render graph barrier automation, meshlets/LODs, hybrid ray tracing + denoiser, and non-RT fallbacks.
- `crates/openbve-sim`: Deterministic fixed-timestep rail physics, signalling, adhesion, braking, cant, and AI trains.
- `crates/openbve-audio`: 3D spatial Doppler & tunnel reverb audio (`wav`, `flac`, `ogg`).
- `crates/openbve-plugin-host`: Out-of-process IPC host bridging legacy 32-bit Win32 ATS DLLs and .NET `OpenBveApi` train plugins so crashes or 32-bit ABI limits never taint the 64-bit Rust engine.
- `crates/openbve-parity`: Differential test runner comparing C# reference fixtures against Rust outputs.
- `crates/openbve-app`: `winit` desktop binary and CLI flags (`/route`, `/train`, `--backend`, `--rt on|off|auto`).

## 3. Mandatory Rust Coding Standards
- Use Rust 2024. Never use `gen` as an identifier or module name.
- **Zero Panics in Libraries**: `unwrap()`, `expect()`, `todo!()`, and `unimplemented!()` are FORBIDDEN outside tests. Use `thiserror` for typed domain errors in library crates and `anyhow::Result` with `.context(...)` in binaries.
- **Type Safety**: Model domain invariants with enums and newtypes (`TrackPositionMeters(f64)`, `CarIndex(usize)`) rather than raw primitives.
- **Unsafe Isolation**: `unsafe` is forbidden outside `openbve-rhi` and `openbve-plugin-host`. Every `unsafe` block MUST carry a `// SAFETY:` comment documenting the upheld hardware/FFI invariant.
- **Shaders**: Author unified shaders in WGSL/HLSL compiled through a deterministic build/validation pipeline (`naga` + DXC). Do not use archived `rust-gpu`.

## 4. Hard Verification Gate (Run After Every Task)
Before marking any task complete or starting the next module, all four commands MUST exit 0:
1. `cargo fmt --all -- --check`
2. `cargo check --workspace --all-targets --all-features`
3. `cargo clippy --workspace --all-targets --all-features -- -D warnings`
4. `cargo test --workspace`
If any check fails, fix the root cause immediately. Never silence warnings with `#[allow(...)]` unless justified by FFI bindings.
