# OpenBVE-RS migration state

## Phase 1 · Step 1 · Workspace foundation

**Complete on 2026-12-17.** Step 2 results and the next checkpoint follow the Step 1 record.

## Reference inventory

The read-only snapshot is at `../reference/OpenBVE-master/source/` relative to this ledger.
The root `AGENTS.md` now points to this snapshot. The adjacent archive
`OpenBVE-master.zip` has SHA-256 `d989ce07db7942d04bfafbcf832d2e4a7aff37b23f7acc710f70b985c9c38b98`.

The source tree contains 1,216 C# files. The following are inspected entry points,
relative to that tree. Step 1 covered workspace structure only, with zero golden fixtures.

| Area | Inspected files |
| --- | --- |
| Math and track | `OpenBveApi/Math/Vectors/Vector3.cs`, `OpenBveApi/Routes/Track.TrackFollower.cs` |
| Route formats | `Plugins/Route.CsvRw/CsvRwRouteParser.cs` |
| Rendering | `LibRender2/BaseRenderer.cs`, `LibRender2/Shadows/FrustumUtils.cs` |
| Train simulation | `TrainManager/TrainManager.cs` |
| Audio | `SoundManager/Sounds.Update.cs` |
| Plugin isolation | `Plugins/Win32PluginProxy/Win32PluginProxy.cs` |
| Startup | `OpenBVE/System/Program.cs`, `OpenBVE/System/Program/CommandLine.cs` |

For Phase 5, the inspected C# command line splits options on `=`. Cover both
the reference forms `/route=...` and `/train=...` and the requested colon forms.

## Verified invariants

- Cargo metadata lists eight libraries and the `openbve-app` binary. All nine
  manifests inherit the Rust 2024 edition and workspace lint policy.
- Every current target outside `openbve-rhi` and `openbve-plugin-host` forbids
  unsafe code. The workspace denies unsafe operations in unsafe functions,
  undocumented unsafe blocks, `unwrap`, `expect`, `panic!`, `todo!`, and `unimplemented!`.
- The desktop target requires 64-bit pointers. It supports `--version` only.
  Two executable smoke tests cover build identification and rejection of mixed
  version and launch arguments. Simulator startup is pending Phase 5.

## Verification history

Phase 1, Step 1 passed on `x86_64-pc-windows-msvc` with Rust and Cargo 1.98.1.
Run the following from `openbve-rs/` after each sub-step and stop on any failure.

| Command | Exit | Result |
| --- | --- | --- |
| `cargo fmt --all` | 0 | Formatted |
| `cargo fmt --all -- --check` | 0 | Clean |
| `cargo check --workspace --all-targets --all-features` | 0 | All nine packages checked |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 0 | Zero warnings |
| `cargo test --workspace` | 0 | 2 passed, 0 failed, 0 ignored |

## Phase 1 · Step 2 · Geometry and numerical parity

**Complete on 2026-12-17.** The workspace gate passed on x86_64 Windows MSVC
with Rust 1.98.1. The new math library uses `glam` and `thiserror` only.
Both crates and all new integration test targets forbid unsafe code.

### C# coverage

Paths below are relative to `../reference/OpenBVE-master/source/`. Each row
identifies the behavior covered, without implying a whole-file translation.

| Source files | Implemented behavior |
| --- | --- |
| `OpenBveApi/Math/Vectors/Vector2.cs`, `OpenBveApi/Math/Vectors/Vector3.cs` | Planar rotation, normalization, GetVector3, Rotate, RotatePlane, Cross and basis transforms |
| `OpenBveApi/World/Orientation3.cs`, `OpenBveApi/World/Transformations.cs`, `OpenBVE/Game/World.cs` | Legacy default basis and track/camera yaw, negative local pitch, negative local roll |
| `OpenBveApi/Routes/Track.Direction.cs`, `OpenBveApi/Routes/Track.TrackElement.cs` | Travel direction, poses, geometry and rail properties |
| `OpenBveApi/Routes/Track.cs` | Gauge, GetInaccuracies, ComputeCantTangents and geometric SmoothTurns including length, yaw and grade correction |
| `OpenBveApi/Routes/Track.TrackFollower.cs` | UpdateAbsolute world coordinates, signed partial arcs, Hermite cant, noise blending, adhesion, weather and pitch |
| `Plugins/Route.CsvRw/CsvRwRouteParser.RouteData.cs`, `Plugins/Route.CsvRw/Structures/Route/Rail.cs` | Geometry defaults and independent incoming/outgoing rail offsets |
| `Plugins/Route.CsvRw/Namespaces/Track/Track.cs`, `Plugins/Route.CsvRw/Namespaces/NonTrack/Options.cs`, `Plugins/Route.CsvRw/Namespaces/NonTrack/Route.cs` | Signed/unsigned primary cant, turn presence, resolved pitch, radius, adhesion and gauge conventions |
| `Plugins/Route.CsvRw/CsvRwRouteParser.ApplyRouteData.cs` | Primary blocks, horizontal half-angle chords, secondary rail placement, point cant conversion and subdivision policy |
| `TrainManager/Car/CarBase.cs` | Roll spring, angular mean of axle cants, gauge pivot, lift and roll from UpdateTopplingCantAndSpring |

Inspected for conventions only were `OpenBveApi/Math/Matrix4.cs` (Matrix4D),
`OpenBveApi/Math/Quaternion.cs`, `OpenBveApi/Math/Vectors/Vector4.cs`,
`OpenBveApi/Objects/Mesh.cs`, `LibRender2/BaseRenderer.cs` and
`LibRender2/Shadows/FrustumUtils.cs`. The new graphics math uses LH +Z forward
and zero-to-one clip depth. No legacy OpenGL projection or general quaternion
API was ported.

### Donor and geometry decisions

- Inspected `openbve-route-studio/`. The optional local seed was absent. Adapted
  `bve-core/src/{alignment,track}.rs`, `bve-core/tests/spline_geometry.rs`
  and `bve-editor/src/{camera,renderer,geom,bvh}.rs` for block integration,
  basis construction, camera subtraction, bounds, slabs and tests.
  Attribution is in `LICENSE-Studio-MIT`. Cargo has no editor, UI or wgpu dependency.
- `Orientation3.Default` uses the literal `Vector3.Up` (−Y). The track basis uses
  +Y. Cant is separate from the unrolled centerline. The low rail stays anchored
  when the gauge pivot is applied. Roll spring state advances on simulation ticks.
- Binary search selects the outgoing block at a boundary. The stateless follower
  always reports the selected joint's raw cant and radius, avoiding stale values
  from a prior call. First and last elements extrapolate as in the reference.
  Secondary rails use contiguous spans. Mesh interpolation uses the actual chord
  while the follower advances by nominal metres along its unit direction.
- CSV/RW uses straight and circular geometry, including its original chord
  rounding and approximate turn fitting. An explicit zero Turn enables subdivision.
  Standalone cubic Hermite and planar clothoid evaluation does not replace the
  reference path. Varying-curvature queries above 1,024 integration steps return
  a typed error. The reference warns for CurveTransition and PitchTransition.

### Golden fixtures and verified invariants

The 37 numerical tests in `crates/openbve-parity/tests/` passed in debug and
release. They include C# comparisons and independent analytic tests.

| Suite | Passed | Evidence |
| --- | ---: | --- |
| `frames.rs` | 8 | Rotation signs, orthonormal basis, 1 km indexing, model/view transforms and 15,000 samples from 0.1–500 m at 150 km with errors below 0.05 mm |
| `track.rs` | 8 | 45 C# rows, 4 km S-curve, +120/−90 per mille, 160 joints per gauge below 1e-9 m centerline discontinuity, secondary chords, turns and 60 km precision |
| `cant.rs` | 9 | Sign rules, point conversion, tangent limiting, inaccuracy, spring response and low-rail pivot for 1.435 m and 1.067 m gauges |
| `culling.rs` | 7 | Standard-Z and default Reverse-Z for perspective and orthographic lenses, all six planes, transformed views, boxes, spheres and ray slabs |
| `spline.rs` | 5 | Analytic cubic derivatives, Fresnel samples, inflections, circular and straight limits and invalid inputs |

From the workspace root, run
`pwsh -NoProfile -File "./crates/openbve-parity/tests/fixtures/generate-track.ps1"`
to regenerate `track.txt`. The script compiles selected numeric C# bodies from
this snapshot against resolved block inputs. It omits host events and the object
viewer branch. Two runs produced identical SHA-256
`cdcae76c945eca2731565038b8f93ef75f039952a90267e7c34e7173f241b050`.
Cargo tests read the checked-in text using a manifest-relative path and require
no C# toolchain. Tolerances are 1e-9 m for positions, 1e-11 for axes and 1e-13 m
for cant. The S-curve joint bound applies to unsmoothed blocks. Smoothed turns
are checked against C# samples and retain its discrete approximation.

### Step 2 verification

Disabled Cargo incremental compilation for the verification runs because the
Windows cache reported a hard-link fallback. No lints were suppressed.

| Command | Exit | Result |
| --- | --- | --- |
| `cargo fmt --all` | 0 | Formatted |
| `cargo fmt --all -- --check` | 0 | Clean |
| `cargo check --workspace --all-targets --all-features` | 0 | All nine packages |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 0 | Zero warnings |
| `cargo test --workspace` | 0 | 39 passed, 0 failed, 0 ignored, including 2 app smoke tests |
| `cargo test --release -p openbve-parity` | 0 | 37 passed |
| `cargo doc -p openbve-math --no-deps` | 0 | Rustdoc warnings denied |

## Phase 1 · Step 3A · Asset and object formats

**P1_3A verified on 2026-12-17.** The workspace now has 58 asset tests,
37 numerical parity tests and two application smoke tests. The cases below
define the verified scope. The compatibility notes record remaining differences.

### Implementation and donor reuse

- `.cargo/config.toml` disables incremental compilation for this workspace.
  Both crates forbid unsafe code. The format dependency tree contains no
  graphics backend or editor UI. The public types live in `openbve-formats/src/common.rs`.
- Inspected `openbve-route-studio/crates/`, including `bve-mesh-ops`. Adapted
  `bve-core/src/{assets,encoding}.rs` and `bve-formats/src/{text,texture,mesh,csv_b3d,animated,function}.rs`
  for encoding probes, component lookup, image dispatch, mesh storage, tokenization,
  declaration parsing and expression scanning. Adapted the CSV/B3D, animated
  and function tests. Kept the simulator's face-corner normals, winding,
  material lifetimes, conditional evaluation and query catalogue. No mesh
  optimization runs at parse time. Attribution is in `LICENSE-Studio-MIT`
  and `LICENSE-OpenBVE-BSD`.
- The disk mesh readers resolve material filenames against the declaring asset.
  In-memory parsers and animated declarations preserve authored references.
  `load_animated` expands nested includes, resolves states and sound paths,
  and rejects cycles or more than 32 levels of nested files.
  Callers can use `AssetVfs` with a shared package root to bound traversal.
  The unscoped combine helpers return the last candidate even if absent,
  following the C# fallback rule.

### Reference map

The following paths are relative to `../reference/OpenBVE-master/source/`.
The module documentation and tables below identify the
reference routines and data definitions used for this checkpoint. Host and
renderer classes are cited for their asset semantics only.

| Area | C# sources |
| --- | --- |
| Paths, text and numeric fields | `OpenBveApi/System/{Path,Path.Loksim3D,Text,TextEncoding}.cs`, `OpenBveApi/Math/Math.cs` |
| Standard textures and ACE | `Plugins/Texture.BmpGifJpegPngTiff/{Plugin.Parser,BMP/BmpDecoder,GIF/GifDecoder,PNG/PngDecoder}.cs`, `Plugins/Texture.Ace/Plugin.Parser.cs`, `OpenBVE/System/Options.cs` |
| Transparency, colors and wrap | `OpenBveApi/Textures/{Textures,Textures.Functions,Textures.OpenGLWrapMode,Textures.TransparencyType}.cs`, `OpenBveApi/Graphics/Colors.{Color24,Color32}.cs` |
| Mesh and materials | `OpenBveApi/Objects/{Mesh,MeshFace,MeshMaterial,MeshMaterial.Flags,Glow,Helpers/Material,Helpers/MeshBuilder,ObjectTypes/StaticObject}.cs`, `OpenBveApi/Math/{Matrix4,Vectors/Vector3}.cs` |
| CSV and B3D | `Plugins/Formats.OpenBve/{CSVB3D/CSVB3DFile,Enums/CSVB3D/CSVB3DKey,Enums/CSVB3D/CSVB3DSection}.cs`, `Plugins/Object.CsvB3d/{Plugin.NewParser,Primitives/Cube,Primitives/Cylinder}.cs` |
| DirectX | `Plugins/Object.DirectX/{Plugin,Parsers/NewXParser,Helpers/Block,Helpers/MsZip,Helpers/Templates,Helpers/TokenID,Helpers/VertexElement}.cs` |
| LokSim3D | `Plugins/Object.LokSim/{Plugin,Functions,ObjectParser,GroupParser}.cs` |
| Animated assets | `Plugins/Object.Animated/{Plugin.Parser,Enums/AnimatedKey,Enums/AnimatedSection}.cs`, `Plugins/Formats.OpenBve/{CFG/ConfigFile,Block}.cs`, `OpenBveApi/Objects/ObjectTypes/AnimatedObject/{AnimatedObject,AnimatedWorldObject,AnimatedWorldObject.StateSound}.cs` |
| Compiler, interpreter and damping | `OpenBveApi/FunctionScripts/{FunctionScript,FunctionScript.Notation,Instructions}.cs`, `OpenBVE/Game/ObjectManager/AnimatedObjects/FunctionScripts.cs`, `OpenBveApi/{Objects/Damping,Math/Extensions,Interface/Time,System/Hosts/HostInterface}.cs` |
| Enum aliases and palette defaults | `Plugins/Formats.OpenBve/EnumCache.cs`, `OpenBveApi/Graphics/Colors.ColorPalettes.cs` |
| Moving objects and sounds | `OpenBveApi/Objects/ObjectTypes/{AnimatedObject/TrackFollowingObject,WorldSound}.cs`, `OpenBveApi/Routes/Track.TrackFollower.cs` |

### Verified invariants

| Suite | Tests | Evidence |
| --- | ---: | --- |
| `encoding_vfs` | 6 | BOMs, legacy codecs, original offsets, malformed input, CP932 and CP950 sibling references, ordinal case, parent traversal and fallbacks |
| `assets` | 2 | Disk objects through VFS, material texture lookup, color keys and masks |
| `textures` | 14 | Native RGBA8, exact keys before filtering, 1/2/4/8/24/32-bit BMP, missing and short palettes, PNG, GIF frames, JPEG, TIFF, masks, raw and compressed ACE RGB, mask, alpha and DXT1 |
| `mesh` | 15 | VB6 prefixes, CSV/B3D aliases, blend and wrap recovery, transforms, procedural geometry, normals, UVs, 70,003 vertices with indices 70000–70002 |
| `mesh_x` | 4 | XOF 0302/0303, 32/64-bit floats and txt/bin/tzip/bzip in 16 combinations, dictionary decompression, nested frames, normals, UVs, colors, materials, DeclData and malformed streams |
| `loksim` | 3 | Per-face pixel UVs, first-pixel key, double-sided flags, nested group transforms, visibility, billboard and cycle handling |
| `animated` | 6 | Axis functions, damping, refresh, UV wrapping, state changes, initial state zero, absolute axle and relative sound movement |
| `animated_assets` | 2 | Nested object offsets, sound ownership, case-insensitive state paths, missing slots, forced texture repeat and cycle rejection |
| `script` | 6 | 384 C# numerical samples within 1e-12, 172 compiler query spellings, three additional interpreter bindings, indexed plugin state, doors, seeded binary Plus evaluation order, previous value and stack validation |

### Reproducible fixtures

Under `crates/openbve-parity/tests/fixtures/`, reran `text/generate.ps1`,
`mesh/generate-mesh.ps1`, `texture/generate-texture.ps1` and `script/generate.ps1`
in separate PowerShell 7 processes. The generators compile selected C# bodies
with isolated dependencies. The emitted bytes matched on regeneration.
DirectX, LokSim and animated declaration expectations are derived by hand
from the cited source. Tests use `CARGO_MANIFEST_DIR` or inline input and
require no installed C# runtime. `.gitattributes` preserves fixture bytes.

| Artifact | SHA-256 |
| --- | --- |
| `SHA256SUMS` covering 22 Step 3A fixture files | `296686666c39d18e1e4f9a0aec0408001e68a15c8cf89018a25a1123c56bb66e` |
| `mesh/mesh.txt` | `c9702b93355ed1fa63ae2aa371171e341d38f35a04678329a8c33f471c3bd2c9` |
| `mesh/prefixes.txt` | `b2129af6edb42722de854f10617559e5dfa26c35504f822abcb9af2f96b235a8` |
| `script/queries.txt` | `de48be3b411b5cfda47e1246a3e60a3dc8763dcd05677b8cd4d77dcac4781b49` |
| `script/traces.txt` | `96c6d13b768c8aa7f1bb646179237229adda57c405e331481905cab09ecf674a` |
| `texture/pixels.txt` | `b1f1398da0810c0707c6b3ef58b6962dc8a02559eaf357eff11d5549a2f37c1e` |

### Compatibility notes

- Automatic detection uses chardetng, strict UTF-8 validation and filename
  exceptions. Short or ambiguous inputs can differ from Ude. Supply an
  explicit encoding to bypass guessing. Malformed input returns a typed error.
- The image crate handles standard codecs. Optional palette approximation,
  GDI-specific behavior and optional BveTsHacks file exceptions are outside
  this path. An entirely transparent image is a cutout with
  `is_fully_transparent()` true. For RGB plus an RGBA mask the Rust reader
  uses the expanded opaque source alpha where C# reads past its source buffer.
- CSV/B3D text overlays stay as metadata. The reference GetNextBool rejects
  crossfade and shadow inputs. Warnings and metadata retain those directives.
  LokSim package and user search folders are caller-supplied.
- The host provides runtime query values. External C# script paths are
  preserved with diagnostics and execution returns an unsupported-feature error.
  The VM supports a shared seeded host stream. Fixed random functions sample
  once per script state on first use. Extra aliases include asin, acos,
  atan2, radius, cant and sectionaspectnumber.
- Invalid assets can fail earlier than in the legacy loader. Limits include
  512 MiB texture buffers, one million cylinder sides and 96 script nesting
  levels. The fixture suite does not establish compatibility with every
  community object or optional compatibility setting.

### Step 3A verification

Ran `cargo fmt --all` before the gate. All commands exited 0 without warnings.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Clean |
| `cargo check --workspace --all-targets --all-features` | All nine crates |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | Clean |
| `cargo test --workspace` | 97 passed, 0 failed, 0 ignored |
| `cargo test --release -p openbve-parity` | 95 passed, 0 failed, 0 ignored |
| `cargo doc -p openbve-formats --no-deps` | Clean with `RUSTDOCFLAGS=-D warnings` |

## Phase 1 · Step 3B · CSV/RW routes and train formats

**Complete on 2026-12-17.** Added `openbve_formats::{route,train,cab}` and 48 parity tests.
Studio `bve-core/src/route.rs` and `tests/legacy_routes.rs` supplied rail and signal logic and cases
under `LICENSE-Studio-MIT`. Studio traffic previews lacked the simulator train and cab loaders.

| Rust surface | C# sources relative to the snapshot |
| --- | --- |
| Route expansion and normalized commands | `Plugins/Route.CsvRw/CsvRwRouteParser.{Preprocess,PreprocessOptions,Functions}.cs`, `Structures/Expression.cs`, `OpenBveApi/Math/Math.cs` |
| Settings, scenery, stations, railway events | `Plugins/Route.CsvRw/Namespaces/{NonTrack,Track}/`, `Structures/`, `XML/{StationXml,MarkerScript,DynamicLight,DynamicBackground}.cs` |
| Block inheritance, rail spans, event deltas | `CsvRwRouteParser.{RouteData,ApplyRouteData}.cs`, `OpenBveApi/Routes/Track.cs` SmoothTurns, `RouteManager2/Events/Transponder.Types.cs` |
| Consist and train.dat | `Plugins/Train.OpenBve/Train/BVE/{TrainDatParser,TrainDatparser.Formats,ExtensionsCfgParser}.cs`, `TrainManager/Power/BVE/BVEAccelerationCurve.cs` |
| Cab, sounds, ATS | `Plugins/Train.OpenBve/Panel/{PanelCfgParser,Panel2CfgParser}.cs`, `Sound/SoundCfg.{Base,Bve2,Bve4,Ats}.cs`, `Plugins/Formats.OpenBve/{CFG/ConfigFile,Block}.cs`, `TrainManager/SafetySystems/Plugin/Plugin.Functions.cs` |

Reproduce compiled C# traces with `crates/openbve-parity/tests/fixtures/{preprocess,route,train}/generate.ps1`.
They exercise preprocessing, geometry switch cases and both acceleration formulas. Other cases use source-derived expectations.
The new tests cover expansion/XML (8), runtime routes (16), train/consist (12) and cab/sound/ATS (12).
Routes preserve source commands and diagnostics. The math builder consumes resolved blocks and separate secondary spans.
Assets remain host-loadable references. Optional per-route patches, Hmmsim extensions and external XML sub-blocks have limited coverage.
Limits include 64 include levels, 500,000 blocks, 2 million subdivided elements and 65,536 cars.
Ran fmt and fmt check, all-target/all-feature workspace check and Clippy with warnings denied, and workspace tests.
All exited 0. **145 passed, 0 failed, 0 ignored.** Formats rustdoc passed with warnings denied.

## Phase 2 · A · RHI, render graph, shaders and Direct3D 11

**Complete on 2026-12-17.** `openbve-rhi` provides safe device, queue, encoder, buffer, texture and pipeline traits.
The ordered graph tracks whole resources, rejects conflicting roles and orders repeated writes.
DX11 unbinds views on transitions, retains recorded resources and rejects foreign devices. RT is unsupported.

| RHI behavior | C# reference under `LibRender2/` |
| --- | --- |
| Indexed instance counts and element offsets | `BaseRenderer.cs` 2270–2306, `openGL/IndexBufferObject.cs` 132–155 |
| Depth equality and cascade write-to-read transitions | `BaseRenderer.cs` 468–469, `Shadows/CascadedShadowMap.cs` 126–142 |
| Per-stage compilation and error logs | `Shaders/AbstractShader.cs` 101–133 |

Studio `bve-editor/src/renderer.rs` 1836–1841, 2113–2117 guided Reverse-Z (D32, clear 0, GreaterEqual).
Naga translates validated WGSL to SPIR-V, SM5 and SM6.6 HLSL. FXC compiles SM5, DXC validates DXIL.
Windows tests resolve DXC through `DXC`, PATH or the x64 Windows SDK. Pin `DXC` for repeatable builds.
The initial graphics layout uses vertex/instance IDs and RGBA8+D32. Compute binds one writable raw buffer at u0.
Hardware FL 11_1 and WARP passed headless compute, GPU-written indirect batches and exact color/depth readback.
Forced FL 11_0 WARP also executed SM5. Added 11 unit and 5 integration tests in `openbve-rhi`.
Workspace fmt, fmt check, all-target/all-feature check and Clippy (-D warnings), and tests exited 0.
**161 passed, 0 failed, 0 ignored.**

## Phase 2 · B · Vulkan 1.3 and Direct3D 12

**Complete on 2026-12-17.** Both headless backends use gpu-allocator and synchronous queue completion.
DX12 uses fences, a shader-visible heap, SM6.6 direct indexing and ExecuteIndirect with GPU-expanded
root constants for WGSL vertex and instance offsets. WARP and forced SM5 offsets passed.
Vulkan uses ash, timeline semaphores, dynamic rendering, descriptor indexing and DrawIndexedIndirectCount.
CountedEncoder reads a GPU-written count. AccelerationDevice builds indexed BLAS and retains them in TLAS.

| Shared offscreen behavior | C# reference under LibRender2 |
| --- | --- |
| u32 index offsets and instance counts | openGL/IndexBufferObject.cs 153–155, BaseRenderer.cs 2270–2306 |
| Equal-depth replacement | BaseRenderer.cs 468–469, 623 |

Studio bve-editor/src/renderer.rs 1839 and 2116 guided the D32 Reverse-Z clear and comparison.
Native DXR 1.1 and Vulkan KHR queries tested hit distance, IDs, masks and misses after dropping source handles.
DX11 and DX12 hardware and WARP, plus Vulkan on the RTX 5070 Ti, passed shared compute and RGBA8/D32 readback.
Verified missing-ICD skip separately. No Vulkan CPU ICD or validation layer was installed.
RHI has 17 unit and 8 integration tests. Workspace fmt, fmt check, all-target/all-feature check,
Clippy with warnings denied and workspace tests exited 0. **170 passed, 0 failed, 0 ignored.**

## P3 · GPU-driven renderer

**Complete on 2026-12-17.** `openbve-render::Renderer` submits a tiled WGSL compute rasterizer.
The RHI copies persistent geometry, spline transforms and resident BC blocks into reusable frame storage.
Two visibility passes consume previous and current reverse-Z pyramids. No CPU visibility readback is needed.

| Behavior | Reference relative to OpenBVE-master/source |
| --- | --- |
| u32 draws, eye-relative transforms and inclusive depth | LibRender2/BaseRenderer.cs 468–469, 1602, 2153–2155, 2270–2306 and openGL/IndexBufferObject.cs 153–155 |
| Track frames and repeat placement | Plugins/Route.CsvRw/CsvRwRouteParser.ApplyRouteData.cs 785–788, 836, 876 and Structures/Route/Pole.cs 20–56 |
| Frustum and glass depth policy | LibRender2/Shadows/FrustumUtils.cs 14–35 and OpenBVE/Graphics/NewRenderer.cs 234–249 |
| Keyed mip colors and coverage | OpenBveApi/Textures/Textures.Functions.cs 559–578, LibRender2/Textures/TextureManager.cs 792–814, BaseRenderer.cs 1325–1337 and ../assets/Shaders/default.frag 292–300 |

Studio sources under LICENSE-Studio-MIT include bve-editor/src/{meshdata,culling,renderer}.rs and
bve-mesh-ops/src/loft.rs. Motion conventions reference bve-fidelity/src/upscaler.rs (LICENSE-Fidelity-MIT).
Callers choose material, LOD, resident mip and repeat intervals. Safe collapses yield up to three LODs.
Meshlets hold up to 64 vertices and 126 triangles. BC7 mode 6, BC5 and BC4 are sampled in WGSL.
Four-sample alpha coverage, weighted blended glass and 16-phase jittered TAA are modern renderer choices.
Tests cover geometry (9), texture streaming (6), visibility (5) and integrated frames (3).
DX11 WARP, DX12 and Vulkan verified late visibility recovery, glass order, tile overflow and reduced
subpixel wire variation at 150 km. Full-route performance remains unmeasured.
Workspace fmt, fmt check, all-target/all-feature check, Clippy with warnings denied and tests exited 0.
**193 passed, 0 failed, 0 ignored.**

## P4 · Hybrid lighting and raster fallback

**Complete on 2026-12-17.** `openbve_render::lighting::LitRenderer` shades resolved surfaces before TAA.
The app initializes the selected graph with `--rt auto|on|off`. Unsupported tiers always use raster.
DXR 1.1 and Vulkan KHR use asynchronous compact copies after synchronous BLAS size queries.
RoutePage shares fixed meshlets. Moving geometry uses pooled refits and a camera-relative TLAS each frame.
Inline passes trace central and disk sun rays, RTAO, one diffuse bounce with sun visibility and gated gloss.
SVGF uses motion, depth, normals, luminance moments and two à trous passes. RT treats cutouts as opaque.
Raster uses four stabilized cascades, GTAO, SSR and radial tunnel irradiance probes.

| Behavior | Reference under OpenBVE-master |
| --- | --- |
| Sun, two-sided casters and alpha | source/LibRender2/Shadows/Shadows.cs 123–145, 258–283 and assets/Shaders/shadow_depth.frag 39–53 |
| Splits, stable bounds and snapping | source/LibRender2/Shadows/FrustumUtils.cs 44–57, 79–96 and CascadedShadowCaster.cs 15–23, 110–169 |
| Shadow filtering | assets/Shaders/default.frag 126–183 |

Studio bve-editor/src/bvh.rs 121–145 guided refit policy and bve-fidelity/src/upscaler.rs 20–27 guided motion.
Added 2 RHI, 9 render and 2 CLI tests. Golden buffers cover 150 km coordinates, 1 cm wires, penumbra,
moving doors, SVGF rejection and variance reduction on Vulkan and DX12, plus DX11 WARP fallback.
DX12 GPU validation reported no errors. Vulkan passed readback without an installed Khronos validation layer.
Workspace fmt, fmt check, all-target/all-feature check and Clippy with warnings denied passed.
**206 passed, 0 failed, 0 ignored.**

## P5_A · Deterministic rail physics and spatial audio

**Complete on 2026-12-17.** `openbve_sim::World` advances primary-track traffic at 120 Hz with interpolated car poses.
Train uses a rigid consist, per-car pneumatic equipment, charged main reservoirs and deterministic AI feedback.
BVE notch curves are standard. Optional measured VVFI envelopes, extra curve drag and tunnel factors require caller data.

| Behavior | Reference under OpenBVE-master/source |
| --- | --- |
| Integration, slip, roll | TrainManager/Train/TrainBase.Physics.cs 254–290, Car/CarBase.cs 911–1113 and 1185–1537, Car/Axle/BVEAxle.cs 23–40, Car/Systems/ReadhesionDevice.cs 32–104 |
| Motor and atmosphere | TrainManager/Motor/BVE4/BVEMotorCar.cs 21–45, Power/BVE/BVEAccelerationCurve.cs, RouteManager2/Climate/Atmosphere.cs 20–116 |
| Brakes and delays | Plugins/Train.OpenBve/Train/BVE/TrainDatParser.cs 1251–1330, TrainManager/Handles/{Power,Brake}, Brake/CarBrake.cs 90–120, Brake/AirBrake/{AutomaticAirBrake,ElectricCommandBrake,ElectromagneticStraightAirBrake}.cs, Train/BrakeSystem.cs 13–96 and 204–223 |
| Stops, interlocks and AI | RouteManager2/Stations/RouteStation.cs 48–118, TrainManager/Train/{Station,Doors}.cs, OpenBVE/Game/AI/AI.SimpleHuman.cs 474–609 and 779–899 |
| Signals and beacons | RouteManager2/CurrentRoute.cs 161–400, SignalManager/Section.cs 146–221, Events/Transponder.cs 39–76, TrainManager/SafetySystems/Plugin/Plugin.cs 664–695 |
| Sound | TrainManager/Car/Systems/{RunSounds,FlangeSounds}.cs, Train/TrainBase.Physics.cs 191–231, Motor/BVE4/MotorSound.cs 59–155, OpenBVE/Audio/Sounds.Update.cs 48–170 |
| Decoding | Plugins/Sound.{RiffWave,Vorbis}/Plugin.Parser.cs, Plugins/Sound.Flac/Decoder.cs, OpenBveApi/Sounds/Sounds.cs 126–301 |

Headless stereo mixer accepts car/listener state and WAV PCM/float/MS ADPCM, FLAC or Ogg Vorbis sound banks.
Same-clip motor interpolation and damped tunnel reverb are extensions. Studio had no matching train dynamics.
`openbve-parity/tests/fixtures/physics/generate.ps1` compiles C# methods for one empty 40 t motor car, 134 samples.
Stops from 9 m/s measured 42.969428 m automatic, 46.852587 m straight air and 50.116107 m electric service.
From 25 m/s, regenerative braking took 222.240789 m and emergency took 228.451150 m.
Added 22 simulation, 11 audio and 8 differential tests. Workspace fmt, fmt check, all-target/all-feature check,
Clippy with warnings denied and tests exited 0. **247 passed, 0 failed, 0 ignored.**

## P5_B · Plugin bridge and desktop simulator

**Complete on 2026-12-17.** A 64-bit winit app drives the 120 Hz world, lighting renderer and stereo mixer.
Windows uses XInput, GDI readback presentation and WASAPI. Headless defaults to AI at 60 rendered frames/s.
Build the x86 worker with `crates/openbve-plugin-host/worker/build.ps1 -Output target/debug`.
Two bounded 16-slot queues feed sequence-checked pipes. Timeout or crash terminates the session and trips emergency braking.

| Behavior | Reference under OpenBVE-master/source |
| --- | --- |
| Native ABI and clock | Plugins/AtsPluginProxy/AtsPluginProxy/AtsPluginProxy.cpp 9–59, 210–240 and Plugins/Win32PluginProxy/Win32PluginProxy.cs 117–155, 221–276, 359–406 |
| IRuntime | TrainManager/SafetySystems/Plugin/{NetPlugin.cs 92–121, 302–321, Plugin.Functions.cs 113–147, Plugin.cs 136–185, 222–259, 608–695}, TrainManager/Train/TrainBase.cs 518–538 |
| CLI, controls and cameras | OpenBVE/System/{Program/CommandLine.cs 20–36, Input/ProcessControls.Digital.cs 28–63, 575–640, 1091–1117, GameWindow.cs 1074–1103, Program.cs 397–399} |
| Objects and sound | Plugins/Route.CsvRw/Structures/Route/FreeObject.cs 37–42, TrainManager/Car/Systems/FlangeSounds.cs 31–51, TrainManager/SafetySystems/Plugin/ProxyPlugin.cs 197–248 |

Added 13 app and 11 host tests including unmodified Plugins/OpenBveAts/{Plugin.cs 45–65, Train.cs 217–235}.
DX11 raster, DX12 inline and Vulkan raster reached Harbour at 180.102053 m, zero speed, right doors open,
5,400 plugin ticks, one beacon and 2,160,000 stereo frames each. Native ATS also blocked AI traction.
Procedural track and platforms supplement static primary-rail objects and car bodies. No instrument or texture pass.
See app and worker READMEs for controls, managed context and callback limits. Physical devices were not exercised.
Workspace fmt, fmt check, all-target/all-feature check, strict Clippy and tests exited 0. **271 passed, 0 failed, 0 ignored.**

## Phase 6, Step 1 · Hardware presentation and materials

**2026-12-17, overnight-auto, based on 528742d.** Winit presents renderer storage and HUD directly to
DXGI flip-discard or Vulkan Win32 MAILBOX/FIFO. DX12 fences after Present to retire backbuffer use.
DX12 uses DXC SM 6.6 only. DX11 retains SM 5. Hardware preference, GPU validation, frame dumps and controls are in the app README.

| Behavior | OpenBVE reference, relative to source unless noted |
| --- | --- |
| Decals, mips, wrap | OpenBveApi/Textures/Textures.Functions.cs 559–578, OpenBveApi/Objects/Mesh.cs 89–126, LibRender2/Textures/TextureManager.cs 792–814 |
| Winding, night, emission, alpha | LibRender2/BaseRenderer.cs 1602–1610 and 1647–1814, ../assets/Shaders/default.vert 110–122 and default.frag 260–300 |
| Placement and sky | Plugins/Route.CsvRw/CsvRwRouteParser.ApplyRouteData.cs 115–151, 275–305, 663–967 and Structures/Route/FreeObject.cs 37–55 |
| Cab, panel and texture scripts | Plugins/Train.OpenBve/Plugin.cs 587–614, TrainManager/Car/CarBase.cs 713–754, OpenBveApi/Objects/ObjectTypes/AnimatedObject/AnimatedObject.cs 383–410, 688–698, OpenBVE/Game/ObjectManager/AnimatedObjects/FunctionScripts.cs 936–1018, 1230–1240 |

RTX 5070 Ti, Vulkan 621.40 and DXGI 32.0.16.2140. Vulkan 1.3 and DX12 inline rays, DX11 raster.
All three passed physical RGBA/ACE readback, winit resize, HUD and shutdown with validation. Vulkan used a process-local Khronos layer manifest.
Two-frame graphics captures per backend at Lo Wu 4543 m (EAL2024 TGMT-EX) and Tuen Mun 999.5 m (TMLDN 20144), plugins disabled.
The original EAL and TML paths ran 600 callbacks each under sandbox restrictions. SHA-256, write times and attributes matched on all 4,522 checked files.
The app gives ATS a private train copy. Native unload mirrors Win32PluginProxy.cs 175–188 and AtsPluginProxy.cpp 186–205.
Forced relocation in the sandbox exposed duplicate SelTrac relocation entries and caused error 1114 before ATS Load.
Under ordinary Windows settings, workspace copies of TGMT-EX, TML and KCRWR on the demo route loaded SelTrac at 0x6C900000.
All three completed 600 callbacks and shut down cleanly. Beacon, ATP and ATO behavior on full routes remains unverified.
Limitations include synchronous page refresh, 1 GiB grouped texture budget, opaque inline cutout shadows, and two unsupported TranslateYDamping keys on the R-Train.
Workspace fmt check, all-target/all-feature check, strict Clippy and tests exited 0. **303 passed, 0 failed, 0 ignored.**

## Phase 6, Step 2 — Classic launcher and active train trials (checkpoint complete)

- Branch `overnight-auto`, safety checkpoint `87be148`. No arguments opens the classic light launcher. Route, train, headless and dump switches bypass it. Local settings stay in `Settings/`.
- Layout, editor and controls follow `OpenBVE/UserInterface/formMain.*`, `System/Options.cs`, `System/Input/{Controls,ProcessControls.*}.cs`, `OpenBveApi/Interface/Translations` and `RouteManager2/Illustrations/RouteMap.cs`.
- HUD, loading and menu map to `OpenBVE/Graphics/HUD/HUD.cs`, `Graphics/Renderers/Overlays.*`, `Game/Menu/Menu.SingleMenu.cs` and `LibRender2/Loading/Loading.cs`.
- Embedded 2D and animated 3D timetables, weather and wiper sweeps follow `Plugins/Train.OpenBve/Panel/Panel2CfgParser.cs`, `OpenBVE/Game/Timetable.cs` and `TrainManager/Car/Windscreen/`. R-Train translation damping follows `Object.Animated/Plugin.Parser.cs` and `OpenBveApi/Objects/Damping.cs`.
- Options editor checks cover the reference serializer's scalar fields. Injected XInput tests cover capture, axes, buttons, hats, dead zones and disconnect. Physical controller and pixel-exact WinForms comparisons remain unverified. Some legacy settings and specialist commands (uncoupling, independent locomotive brakes, switch menu) lack runtime equivalents.
- Jump, scoring and callbacks follow `TrainBase.TrainMovement.cs`, `OpenBVE/Game/Score`, `TrainManager/SafetySystems/Plugin` and `Plugins/Win32PluginProxy`.
- Per-car speeds, motor mass compensation, slack and braking checked against `TrainDatParser`, `TrainBase.UpdateSpeeds`, `CarBase.UpdateSpeed`, `BVEMotorCar`, `ElectricCommandBrake` and `ConstantSpeedDevice`. Compiled C# 4M4T P2 start and service stop on 30‰ in `crates/openbve-parity/tests/fixtures/physics/consist.txt`.
- `consist.md` records baseline pressures, handles and beacon offsets. First miss was 8.826 m short at ETS. DetailManager fed SelTrac its own brake output via 12 identical entries. The private session retains OS_Ats1 and loads SelTrac once. No forced traction or altered stop windows.
- The x86 worker links at 0x00400000, reserves the preferred base when available and acknowledges unload before bounded process cleanup. TML `kcrwr_seltrac.dll preferred=0x6C900000 actual=0x6C900000 reserved=True`. EAL bridge also loaded it at 0x6C900000.
- Separate 120 Hz trials (`OPENBVE_LEGACY_TEST=1 OPENBVE_LEGACY_EXTENDED=1`) in `target/phase6/ats-check/{EAL,TML,TML2022}-telemetry.log` ran without rendering every frame. RTX 5070 Ti UI captures used Vulkan 621.40 and DXGI 32.0.16.2140.
- EAL2024 TGMT-EX R-Train ATO 15/15, 374,818 calls, 334 moving beacons, 374,817 panel changes, 241 sound changes, terminal 42,100.120 m.
- TMLDN 20144 SP1900 ATO 27/27, 545,813 calls, 303 moving beacons, 48,127 panel changes, 272 sound changes, terminal 57,150.106 m. Crossed 41,833.024 m at 22.411 m/s P2 B0, minimum run speed 0 m/s.
- DX12 RT uses reusable staging, batched BLAS work and fence polling. 5,331 MiB texture budget with pinned cab textures. `TML-sequenced.log` recorded 8 swaps through 2,949.6 m, 225.4 m peak offset inside 250 m overlap, p99 2.192 ms and max 14.500 ms (previous 19.537 / 134.979 ms). No validation errors or unload timeout. Rapid switch/cancel and worker teardown tests passed.
- Vulkan and DX12 inline cutout tests passed 49,152 rays each. Both `*-cutout.png` SHA-256 values are `8613D758FC16CBBB69CBCD1AE490C2CEB4C2BCF033DFD3644931CEB526D5916B`.
- 20 PNGs in `target/phase6-step2/` cover EAL-map, TML-gradient, EAL-timetable and TML-jump across Vulkan and DX12 RT on/off and DX11 raster. Each zh-HK chart matches across the five configurations. Swapchain, CJK, scissor, instrument and resize tests passed.
- UserData SHA-256 and UTC write timestamps matched all 109,069 files before and after trials. No additions or deletions. See `target/phase6-step2/integrity-{pre,post}.log`.
- `cargo fmt --all -- --check`, `cargo check --workspace --all-targets --all-features`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `cargo test --workspace` passed without compiler warnings. **356 passed, 0 failed, 0 ignored**. Managed fixtures used workspace-local TEMP and TMP.

### Cab and native DPI checkpoint (`78e36c3`, 366 tests)
- Compared isolated OpenBVE 1.14.1.4 and Rust maximized at Lo Wu. Rust DX12 used 2560×1369 physical pixels. Launcher and HUD follow Windows DPI with a 75–300% override. Notification references include GameWindow.cs, Overlays.GameMessages.cs and TrainManager/Train/Station.cs.
- FunctionScripts.cs speedometer queries use per-car perceived speed. Standalone captures reset temporal history and force cab update with settled damping per CarBase.UpdateCarSectionElement. Interactive animation retains its refresh interval and damping.
- RTX 5070 Ti DX12 validation, private EAL2024 TGMT-EX at tick 11937. TGMT and TMS showed 18 km/h at 18.001 perceived. Plugin target 0 km/h, distance 1520 m, authority 1580 m and dock state 2 matched submitted objects and UVs. Full EAL regression 15/15 stops, 334 beacons.
- TMLDN 20144 SP1900 EMU ver2022 used the supplied two-module manifest. SelTrac preferred and actual 0x6C900000. Semi-automatic boarding now prevents the test driver from reopening doors. 27/27 stops, 303 beacons, 545693 callbacks, 22.413 m/s at 41833 m, minimum 0 m/s. Original SP1900 regression also 27/27.
- At tick 18206 the SelTrac speedometer and TIMS showed 18 km/h with the target needle at 70 km/h. See `target/phase6/ats-check/hmi-trials/{tgmt-synced,rtrain-tms,sp-synced,sp-tims}.{png,log}` and `TML2022-telemetry.log` in the parent directory.
- All four workspace checks passed without compiler warnings, 366 passed, 0 failed or ignored. Native swapchains and 20 UI captures passed. Logs in `target/classic-observation/final-*.log`. All 109,069 original UserData SHA-256 hashes and UTC write timestamps matched, with no new or missing files (`target/phase6-step2/integrity-ui-post.log`).
- Startup audit (`OPENBVE_LOAD_LOG=1`, `target/content-audit/diagnostics.csv`). Route.CsvRw/CsvRwRouteParser.cs skips the lone period at NSL2023.csv:1564. PreprocessSortByTrackPosition and ParseSignalCommand leave 22 bare TMLDN labels such as `40050;;KAT` inert. Both cases now match C# without moving beacons.
- DX12 release loads with active plugins gave zero route, CSV/B3D or animated-object warnings. Each train still lacks `sound\Flange1.wav` at sound.cfg lines 78/52/56 (R-Train/original SP1900/ver2022). Train.OpenBve/SoundCfg.Bve4.cs and Formats.OpenBve/Block.GetIndexedPath also report it. Neither SP1900's Flange01.wav nor the R-Train's flange0.wav is the configured file.
- Two route parity tests brought the workspace to **368 passed, 0 failed, 0 ignored**. Formatting, check, Clippy, x86 worker with full API dependencies and optimized app build passed. All three ATO reruns produced byte-identical telemetry to the 366-test checkpoint.

## ModernBVE v1.14.1.4rs beta 1

- Tag `v1.14.1.4rs-beta.1`, Cargo `1.14.1-rs.4.beta.1`. Public history starts at a sanitized snapshot. Earlier milestone hashes refer to private development history. No community packages, developer settings, automation logs or private paths are shipped.
- Executable-relative UI assets, Settings, x86 worker/API and DXC validator/compiler pair. Use `MODERNBVE_CONTENT` for nonstandard read-only content roots. Run `scripts/package-release.ps1 -Api <OpenBveApi.dll>` to stage the x64 ZIP and checksum.
- The orange launcher icon and empty-install browser regression are covered by the Windows build. Format, check, Clippy and tests passed with **370 passed, 0 failed, 0 ignored**.
- DX12 smoke passed with SDK fallback disabled. Extracted ZIP on RTX 5070 Ti rendered the DX11 launcher, DX12 RT EAL HUD with TGMT, and Vulkan RT TML HUD with SelTrac at 0x6C900000 on private copies. The Vulkan validation layer was unavailable.

## Experimental desktop ports after beta 1

- Linux Wayland/X11 Vulkan and macOS MoltenVK share the launcher, driving window, SDL2 audio and controller input. The Windows ATS worker is unavailable on these platforms.
- Windows format, check, Clippy and workspace tests passed with **374 passed, 0 failed, 0 ignored**. Linux x64 and Apple Silicon cross-target Clippy passed. Native macOS and Linux gameplay, drivers and packaging remain untested.

## ModernBVE v1.14.1.4rs beta 2

- Editable formMain folder navigation and logo alpha, preserved cab damping on page changes, paced DX12 streaming and RouteManager2/Events/Sound.cs track announcements.
- Experimental Vulkan/DX12 hybrid path tracing. Optional Windows DX12 reconstruction and frame generation via the temporal bridge. The ZIP includes install-temporal.ps1 for pinned vendor runtimes.
- Windows format, check, strict Clippy and workspace tests passed (418 passed, 0 failed, 0 ignored). Linux x64 and Apple Silicon cross-target Clippy passed. Unix gameplay remains untested.
- RTX 5070 Ti DX12 validation exercised DLSS Quality Ray Reconstruction and resizing. TMLDN SP1900 ver2022 test reached 5,348 m with SelTrac at 0x6C900000, the 2,200 m PA cue and no reported scenery waits. See docs/beta2 and RELEASE_NOTES.md for captures and limits.
- Windows portable package passed version and DX12 offscreen smoke tests.
- DLSS-G uses the same SDR colour conversion as the displayed scene after Ray Reconstruction. The focused DX12 validation test and maximised TML run both recorded 240 presentations per 120 rendered frames.

## ModernBVE v1.14.1.4rs beta 3 development

- Classic follows LibRender2/Lighting/Lighting.cs and assets/Shaders/default.vert ambient and diffuse lighting. Enhanced and Ray Traced add runtime material hints, rain response, local lighting, train low beam and Track.Brightness exposure with SDR output.
- Fixed protected translucent cab panes overriding scenery normals and depth. Verified the windscreen regression on DX11, DX12 and Vulkan. No changes to route/train parsers, physics or ATS protocol.
- RTX 5070 Ti DX12 validation, 1440 × 810, 600 m, 24-frame captures in all three modes with ATS enabled. Ray Traced used path tracing. TMLDN SP1900 ver2022 at 1,080 and 1,450 m and EAL2024 TGMT-EX at 4,543 m. Lower cab crops matched pixel for pixel. Additional Vulkan inline RT captures on both routes without validation.
- Separate extended ATO fixture runs completed 27/27 TML stops (303 beacons, SelTrac at 0x6C900000) and 15/15 EAL stops (334 beacons). SHA-256 and UTC timestamps unchanged on 108,369 original content files.
- Format, check, strict Clippy and workspace tests passed (421 tests). Local comparison in target/beta3/ModernBVE-Beta3.html. Unusual material names and baked lighting still need content-specific checks. No universal or pixel-exact C# parity claim.

### Beta 3 train views and driving follow-up

- Matched Train.OpenBve/Plugin.cs car sections and CarBase axle placement. Cab and exterior share a page when they fit. Under memory pressure the previous camera stays active until its replacement is ready.
- Matched LibRender2/NewRenderer.cs full-alpha depth handling and default.vert authored normals. Fixed SP1900 transparent bodywork and the R-Train eye-level lighting seam. Retained mixed-axis texture detail and corrected TAA reprojection of stationary lettering.
- SP1900 yellow door warnings are baked into the 2884 × 207 blue panel tinted 152/255. Verified native DX12 RT first-switch frames and 20-frame lettering captures under target/beta3-test. No replacement art. The source still references a missing DRM/DIH/null.b3d.
- TrainManager/Handles/CabHandles.cs and ProcessControls.Digital.cs informed Z/A/Q, locomotive brakes, camera controls and timed notices. Ctrl+C toggles the clock. Ctrl+J honors Expert and managed ATS inhibition. The hold notch on other combined controllers and six unmapped default commands remain outside verified parity.
- Door clips set nominal timings. SP1900 3.82/6.19 s, R-Train 4.14/4.65 s. Verified 6,528 SP1900 door transforms with SelTrac at 0x6C900000. No randomized per-car timing. Route destinations feed animated over-door displays.
- Extended ATO tests recorded TML 27/27 (303 beacons) and EAL 15/15 (334). Matched 108,369 LegacyContent SHA-256 hashes and UTC timestamps. Workspace format, check, strict Clippy and tests passed (449), plus optimized x64 build and x86 worker.

### Beta 3 · R-Train lighting, doors and dynamic route map · 2026-12-18

- EAL2024 TGMT-EX, RTX 5070 Ti, DX12 validation, 2560 × 1440, 600 m. Local comparison and native captures are in `target/beta3-test/R-Train.html`.
- BVE compatibility preserves baked lighting on paired day/night CSV and B3D textures, including identical images. Route overrides take precedence. Matched `Object.CsvB3d/Plugin.NewParser.cs` and `OpenBveApi/Objects/Helpers/MeshBuilder.cs`. In Classic and inline RT, Sheung Shui wall luma rose from 135 to 211 and door luma from 131 to 203 on a 0–255 scale. Platform luma was unchanged.
- F2 refreshes the overhead display on the first exterior frame, following `CarBase.UpdateCarSectionElement`. In `--preview drm`, live TGMT changed `panel[90]` from 1 to 3 after two beacons. The Lo Wu sign switched to the line map with Sheung Shui next at 4,743.1 m and 37.2 km/h. See `proof-drm-rt.png`.
- At Sheung Shui (7,915.2 m), the left door state reached 48.1% at 2 s and 100% at 5 s. Right doors stayed closed. The 20-frame lettering check reported one missing audio file, `sound/Flange1.wav`. Texture detail remains limited by source images.
- Optimized x64 build and all four workspace checks passed with 451 tests. SHA-256 hashes and UTC write times matched for all 108,369 original LegacyContent files. These targeted captures supplement the earlier full-line ATO runs.

### Beta 3 · Stage 1 · Cab, signals, motion and classic launcher · 2026-12-18

- Matched LibRender2 cab compositing with ordered alpha, declaration ties, RGBA8 level-zero filtering and no temporal blur. DX12 RT on RTX 5070 Ti at Lo Wu 4,543 m shows both 10:32:28 clocks, zero speed, authority and all nine unit codes. The original Sta2 image reads `LOW | 3-4`.
- CsvRwRouteParser signal placement uses each section's aspect. The southbound parent route places `.SigF 23;1` at 4,628 m. Its blue head is visible from the cab and changes to red on occupation. Packaged compatibility assets and tested thin-mast visibility.
- Matched DriverBody, Damping and Track.GetInaccuracies. Live TGMT acceleration to B7 braking changed head pitch from +3.116 to −3.049 mrad. Heave ranged from −2.67 to +2.93 mm.
- Localized the four-column live Controls editor, version panel, project links and About. See `target/beta3-test/Stage1.html` for DX12 validation captures, zh-HK UI and motion samples. All four workspace checks passed with 468 tests.
- Of 108,369 files, only the TGMT plugin debug log differed from the 02:19 baseline. Its last write at 05:12 predates the 06:09 capture series. Preserved that baseline and verified a second snapshot for the next pass.

### Beta 3 · Stage 2 · Default controls and hold brake · 2026-12-18

- After Stage 1 commit `b599233`, matched ProcessControls.Digital, CommandInfo and all 114 keyboard assignments (110 distinct commands) in the installed `Controls/Default.controls`. New handlers cover `CYLINDER_COCKS`, `DRIVER_SUPERVISION`, `PLAY_MIC_SOUNDS`, `SWITCH_MENU`, `UNCOUPLE_FRONT` and `UNCOUPLE_REAR`.
- SwitchChangeDialog and RouteManager2 switch events now select per-axle paths. CarBase uncoupling preserves car models, brakes, release sounds and occupancy. Collision recoupling and detached rolling sounds remain outside this pass.
- Supervision uses train.xml and sound.xml. Optional `--msts-engine` reads steam cylinder-cock metadata alongside a BVE train, without importing MSTS consists. Track.MicSound monitoring is off by default. Microphone and controller tests used injected inputs.
- Replayed 48 steps from compiled CabHandles.cs. N ↔ HLD ↔ B1, axis input, HUD, panel scripting and Plugin.GetHandles use a separate hold state. Both `HOLD_BRAKE` and `BRAKE_HOLD` are accepted. Compiled CarHoldBrake and CarBase matched at 10 checkpoints on a 30‰ descent, settling at 5.317813 m/s with zero cylinder pressure.
- RTX 5070 Ti DX12 validation captures in `target/beta3-test/` include `s2-hold.png` and `s2-switches.png` on a test junction. Live EAL2024 TGMT-EX HMI and motion PNG hashes matched Stage 1. TGMT/TMS matched 18 km/h, target 0, distance 1,520 m and authority 1,580 m.
- Optimized Windows build, format, check, strict Clippy and all 504 tests passed. Linux x64 and macOS arm64 RHI cross-checks passed without desktop trials. SHA-256 and UTC write times matched all 108,369 files against `target/beta3/pre-stage2.tsv`. The older snapshot discrepancy above remains recorded.

### Beta 3 · Runtime profiling, streaming, lamps and sound · 2026-12-18

Runtime commit `366bf75` follows the cab and controls work in `b599233` and `81bda29`. F10 and `--profile-log` report CPU and delayed DX12 GPU timings. The final logger separates streamed BLAS builds from the visible TLAS and reports asynchronous texture transfers separately.

- DX12 keeps two frames in flight and reuses resident texture arrays. Driving uploads receive 8 MiB per frame. Prefetch scales with speed. Page swaps preserve temporal history, and scenery visibility includes projected object bounds. Shadow cascades distribute raster work across GPU threads. Cutout queries limit candidate tests.
- The 250 m twin-wall test returned walkway values of 152, 150, 147, 143 and 140 before TAA at 15, 45, 90, 150 and 200 m in both Enhanced and inline RT. The WASAPI worker recovered from injected faults. All 25 simulated-rate and 25 default-device reloads submitted nonzero PCM.
- All four workspace checks passed with 510 tests. SHA-256, timestamps and attributes matched all 108,369 original LegacyContent files.

#### Desktop benchmark against instrumented `81bda29`

RTX 5070 Ti, DX12, 2560 × 1440, TMLDN 20144 / SP1900 ver2022, 600 m viewing distance. The sweeps prescribed 130 km/h and moved the cab viewpoint forward 0.615 m to clear the seat. GPU validation and frame generation were off. WKS → TSH ran in reverse and TUM → TIS ran forward.

| Corridor and mode | Average FPS | 1% low FPS | Maximum frame time (ms) |
| --- | ---: | ---: | ---: |
| WKS → TSH Classic | 108.9 → 113.5 | 54.4 → 73.3 | 37.9 → 44.9 |
| WKS → TSH Enhanced | 52.4 → 81.1 | 15.9 → 44.1 | 87.6 → 44.0 |
| WKS → TSH Ray Traced | 78.3 → 80.7 | 30.7 → 50.3 | 639.3 → 49.7 |
| TUM → TIS Ray Traced with DLAA Ray Reconstruction | 40.3 → 65.1 | 7.5 → 43.9 | 2557.8 → 55.6 |

Warmup now precedes driving. Excluding the first two intervals, TUM → TIS maximum frame time fell from 354.9 to 55.6 ms. All 35 revised page swaps stayed within reserve. Classic's maximum increased, and the 1.5 ms streamed BLAS target remains a timing goal. In an isolated 1,030 m check, 134 of 135 batches met it, with a 2.63 ms peak. Local profiles, PNGs and per-pass results are in `target/runtime/benchmark.html`.

### Beta 3 station audio and scenery shadows

- Station PA follows boarding and decoded clip duration on initial spawn, stops and jumps. Scalar XML departure sounds now keep their own slot despite the C# overwrite. Track.Doppler and animated speakers use world coordinates. ATS replies queue at 120 Hz.
- Isolated F1 mixer probes measured TUM/SIH departure RMS 0.03756 and LOW/SHS 0.00866. The initial stations declare no arrival clip. TMLDN ends at WKS without a departure clip. Fixtures cover arrival, XML, Doppler, animated chimes and single-tick ATS.
- DX12 and Vulkan now test cutouts through the first covered sun hit. Geometric bias, blended cascade splits, a 150 m caster reserve and tighter SVGF rejection address moving shadows. Classic now renders four cascades. Tests exercise 48 layers, two-sided sheets, 2 mm decals and page replacement on DX12, Vulkan and DX11 WARP.
- Native DX12 WKS to TSH, RTX 5070 Ti, 2560 × 1440, compared with the preserved `366bf75` profiles. Classic lighting rose from 0.29 to 3.02 ms. Classic and Ray Traced remain below baseline average FPS.

| Mode | Average FPS | 1% low FPS | Maximum ms |
| --- | ---: | ---: | ---: |
| Classic | 113.5 to 92.2 | 73.3 to 50.6 | 44.88 to 26.47 |
| Enhanced | 81.1 to 81.7 | 44.1 to 44.6 | 43.96 to 41.63 |
| Ray Traced | 80.7 to 79.3 | 50.3 to 49.6 | 49.69 to 34.16 |

All four checks and release build passed with 518 tests. All 108,369 LegacyContent hashes, timestamps and attributes matched. Local `target/runtime/pa-and-shadows-report.html` includes the PA waveforms, timing and 12 matched crop pairs. The probes measure PCM before the audio endpoint. Still images cannot rule out every moving shadow artifact.

### Beta 3 Windows portable release

- [ModernBVE v1.14.1.4rs beta 3](https://github.com/EFour4/ModernBVE/releases/tag/v1.14.1.4rs-beta.3) uses the unchanged runtime from `2797f41`. Release changes cover documentation and ignore rules.
- `ModernBVE-v1.14.1.4rs-beta3-win64.zip` contains 20,571,755 bytes. SHA-256 `764d9ccc7d3b8aa9e729e289faf297fb422ffabb41a5f55439086969398182c2`.
- Verified the x64 executable, x86 ATS worker and assemblies, DXC pair, 638 runtime assets including 501 compatibility files, four licenses and dependency notices. An isolated extraction passed `--version`, About and hardware DX12 HUD checks with Windows SDK fallback disabled. All 108,369 original content hashes, timestamps and attributes matched.

### Stage A – Observability and live MCP debugging

- Added structured UTC logs, the PowerShell and Backquote/F12 consoles, live rendering overrides and [six local MCP tools](docs/DEBUGGING_MCP.md). `--mcp-bridge` or startup debug logging enables the token-protected loopback endpoint. Use `--debug-hold` for paused offscreen inspection. Ctrl+F12 provides CPU mode when free.
- Exercised all six tools at Tuen Mun, TMLDN 20144 / SP1900, 999.5 m on DX12. Native 1080p and 1440p showed 8× filtering with no conflict, a resident mip-0 façade with estimated sampling LOD 4.43 and 4.02 respectively, and a mip-2 saloon floor. The BC7 comparison encodes and decodes into RGBA8. The default did not use BC7.
- Traced the rectangular halo to a translucent glow sheet in `tum_o1.b3d` and the walkway pools to point fixtures spaced 5 m apart. Glow and capsule experiments remain opt-in. Private captures and measurements stay in `target/runtime/mcp-diagnosis.md`.
- Both release binaries built. Desktop WASAPI and ATS ran, and lighting tests passed on DX11, DX12 and Vulkan. All four workspace checks passed with 527 tests. All 108,369 LegacyContent hashes, modification times and attributes matched.

### Stage B – Texture filtering, luminaires and Options

- Added the four localized launcher pages, native work-area defaults, one 1–16× anisotropy key (default 16×), temporal bridge tuning and an isolated input device configuration dialog. The x86 fixture completed Load → Config → Unload. RailDriver opens the Windows controller panel. The installed Streamline SDK does not offer the old CNN preset family.
- Added perspective UV gradients, temporal LOD bias, budgeted decal priority, normal-variance specular filtering and YCoCg history clipping. Soft light sheets no longer supply a surface normal in automatic mode. Elongated fixtures use a finite strip with a housing cutoff.
- On DX12 at Tuen Mun, MCP confirmed mip 2 → 0 for both SP1900 door decals, including the live two-page budget. Six 1 m fixtures switched to capsules. The walkway retains bright patches baked into `6.png`. A fixed window crop across 12 matched frames measured 14.84 → 12.83 mean absolute luma change including train motion. Local comparisons and all 16 page previews are in `target/runtime/stage-b-verification.html`.
- RTX 5070 Ti runs exercised DLSS J/K, 3×/4× generation, Ray Reconstruction, FSR, raw output and four-bounce path tracing. Format, check, strict Clippy and all 530 tests passed. The 108,369-file LegacyContent manifest matched.

### Live TMLDN follow-up — frame time, textures and opposite-platform traffic

- Prevented DLAA, DLSS and FSR from stacking classic coverage passes. At 999.5 m in the SP1900 cab, RTX 5070 Ti DX12 RT with DLAA at 2560 × 1369 measured 5.8 → 60.1 rendered FPS across 503 stationary frames per build. Median sampled primary raster time fell from 163.7 to 9.3 ms. This is a terminal measurement, excluding frame generation.
- Rank nearby material references before array packing and reserve detail for station stops and local trains. On the 16 GiB card the active page grew from 2,661 to 3,818 MiB. All 20 platform, saloon and door probes retained mip 0, including the Tuen Mun pillar (formerly mip 3). Distant and alternate-state images still scale down under pressure.
- Connected `Route.TfoXML` through timed travel, secondary rails, animated exteriors and independent doors. MCP verified eight cars of service 36 stopped on rail 1 with the left doors open at 07:42:21. The route controls the platform doors independently. Local evidence is in `target/runtime/live-fps-textures.html`.
- Format, workspace check, strict Clippy and 537 tests passed, including the installed TMLDN service check. All 108,369 original LegacyContent files matched the manifest. The release build was refreshed.

## Stage C1 · Hardware policy, jump gate and fault reports

- Probed native memory budgets, CPU topology, subgroup widths, RT and temporal support. Staging avoids small BAR heaps. The 55% residency target also scales with available RAM. All 11 CLI profiles rendered on the RTX 5070 Ti, exercising policy only. The WGSL shadow kernel dispatches 32 independent local invocations and performs no warp reduction.
- Window and headless jumps retire obsolete pages and hold presentation until destination uploads and BLAS preparation finish. The first draw builds the scene TLAS before presentation. Release tests covered TMLDN 20144 and EAL2024. DX12 RT track-camera captures measured first-frame depth of 4.430 m at TWW and 4.431 m at FAN with the timetable enabled. The reference binds F3 to Track and Ctrl+T to the timetable.
- Added 15 documented MBVE codes, redacted crash reports, Windows exception handling and issue templates. Isolated panic, RHI and ATS subprocesses wrote reports without dialogs. All 108,369 original content files matched their hashes, timestamps and attributes.

## Stage C2 · Start screen, presets and in-game Options

- Restored permanent route and train details, editable folder history, independent encoding previews, XML signal selection and reversed consists. Added shared hardware presets, localized impact guidance and **Esc → Options** with Apply and Cancel.
- Verified form controls across 11 simulated adapters. On the physical RTX 5070 Ti, a single DX12 demo session presented 13 configurations at tick 8 with unchanged camera position. This covered Classic, Enhanced, RT, PT, DLSS Quality and Balanced, RR, DLSS FG 2× to 4× and FSR 3 with and without FG. The hidden window verifies mode switching. Displayed frame rates remain unmeasured. Vendor reconstruction and generation require the Windows DX12 bridge. Vulkan and DX11 use native rendering.
- Repeated TMLDN and EAL2024 jumps on the release build. Both first frames contained platform geometry with the timetable enabled. Formatting, workspace check, strict Clippy and 545 tests passed. All 108,369 original content files matched the manifest. The private 18-image report is in `target/runtime/stage-c-merged-report.html`.

## Stage D1 · Moving block, launch and reversal

- Shared scripted traffic, PreTrain and RunInterval occupancy with the 120 Hz simulation, signal and plugin paths. Added physical contact correction, managed door interlocks and preceding telemetry. The installed TGMT-EX replay stopped 61.816 m behind the same-track PRETRAIN_LOW_ADM (nine-car R-Train) at SHS with zero contacts. The MLR is a separate service.
- Preserved the DX12 swapchain on jumps and Streamline binding across live switches. Ten jumps across three sessions and 13 live mode changes passed. Missing runtime files fell back to native TAA. Both DX11 Start Game tests reached driving with saved DLSS options after reducing generated material shader compilation cost.
- Reverse Consist now belongs to the train selection alone. Reversal retains the leading cab and swaps model-local doors. Deploy the rebuilt x86 worker and temporal bridge alongside the executable. All four gates passed with 551 tests.

## Stage D2 · Route settings, glass and Classic rendering

- Default Signals starts blank and can be cleared per route. Launcher capabilities follow the backend and adapter. Vulkan and DX12 use WGSL temporal upscaling and sharpening for FSR without frame generation. Verified mouse selection and wheel navigation through Esc → Jump. Jumping to SHS now finds the first clear second in the scheduled dwell, 13 s later on the CBTC route.
- Pinned cab and nearby animated station states at mip 0. MCP verified the radio, panel, warning, TMS, PIDS and 16-pixel-wide clock strip on Low. Vehicle glass now composites in per-pixel depth order. Vulkan AA 10 and 16 matched with zero static frame changes when TAA was off.
- Classic uses single-sample coverage and distributes large shadow casters across workgroups. At 2560 × 1440 on the RTX 5070 Ti, Ultra + Classic averaged 64.21 FPS on DX12 and 52.14 on Vulkan, up from 9.60 and 7.35 on D1. This was a 120 m Lo Wu profile at 72 km/h without plugins. The High CSM comparison matched the unsplit render pixel for pixel.
- All four gates passed with 554 tests. Rebuilt release, repeated both DX11 launches and completed ten consecutive PT + DLSS jumps with one device registration. All 108,369 original files matched the manifest. Private evidence stays in `target/runtime/stage-d-verification.html`.

## Stage D3 · Motor sound, wayside signals and rendering

- Matched BVE4 motor table rounding and reserved the strongest audible voice per motor track under contention. With 32 competing loops and a 32-voice limit, isolated R-Train and SP1900 motor PCM peaked at 0.159 and 0.104.
- The x86 worker now mirrors route sections for managed controllers and returns authored aspects independently of occupancy. Deploy it with the updated executable. The TGMT-EX replay changed Lo Wu from red to blue at 10:33:08. Forced RM restored red for the occupied block and green ahead. Verified yellow separately with the installed signal model.
- Split shadow work by triangle, batched ordered glass and reconstructed temporal samples at display resolution. Cab instruments render at output resolution over the upscaled scene. Stationary RTX 5070 Ti tests at 2560 × 1369 without plugins averaged 36.18 → 98.60 FPS in the DX11 Enhanced Lo Wu cab and 8.61 → 28.74 FPS looking back through SP1900 at Tuen Mun on Vulkan RT with FSR Quality. Dense glass remains costly.
- Rebuilt release and passed all four workspace gates with 558 tests. All 108,369 original files matched the manifest. Local comparisons are in `target/runtime/motor-signals-rendering.html`.

## Stage D4 · SP1900 traction audio

- Measured the full TMLDN F1 departure with both SP1900 editions. Quiet clips now receive a fixed, peak-limited lift in unpowered cabs. The first four seconds of movement gained 12.0 dB on the original and 9.6 dB on ver2022. The R-Train launch level was unchanged.
- Legacy compatibility now resolves omitted motor slots from matching numbered files beside the declared bank. This restores the original SP1900’s brake clips 5–7 and preserves explicit silence above about 55 km/h under power. Debug logs separate motor and full-mix RMS.
- Verified powered and electric braking PCM on all three trains with 32 competing loops. WASAPI accepted 120/120 nonzero launch blocks. Release and all four gates passed with 560 tests. All 108,369 original content files matched. Local listening comparison is in `target/runtime/vvvf-comparison.html`.

## OpenBVE parity audit · audio, controls and fog

- Supersedes the D4 gain boost and guessed motor filenames. Follow explicit BVE4 motor slots, use the reference acceleration limits and mix the powered-car equipment loop, brake rub, switches, branch announcements, automatic horns, cab controls, pilot lamp and pass alarm.
- Compared 12,135 motor states from both SP1900 editions and the R-Train against compiled C# code. All matched. Release departures produced nonzero traction PCM on TMLDN and EAL2024. The older SP1900 has silent high-speed rows and no explicit electric-brake slots. Endpoint loudness was not measured.
- Connected absolute power, brake and reverser bindings, panel-free interior view and both CSV/RW linear fog timelines. Verified cab fog exclusion on DX11, DX12 and Vulkan and replayed Lo Wu CBTC and RM signal changes.
- Release built and all four workspace checks passed with 575 tests. All 108,369 original files matched the manifest. See the [comparison and remaining differences](docs/OPENBVE_PARITY.md) and run `python scripts/compare-reference.py`.

## ModernBVE v1.14.1.4rs beta 4 · Windows x64 prerelease

- Prepared tag `v1.14.1.4rs-beta.4` from runtime `99c6ffe`. Updated version strings, launcher branding, release notes and packaging. Included the x86 ATS worker, MCP adapter and three offline guides.
- All four workspace checks passed with 575 tests. Verified 947 ZIP entries and all six MCP tools. The extracted build reported Beta 4 and rendered the DX12 Harbour smoke frame on the RTX 5070 Ti with SDK fallback disabled. All 108,369 original content files matched the manifest.
- `ModernBVE-v1.14.1.4rs-beta4-win64.zip` SHA-256 `0b70c72c076be1ad0e9217e4eba90b3b1009d832a0236ee72446e8939e688073`. See the [release notes](RELEASE_NOTES.md) and [compatibility audit](docs/OPENBVE_PARITY.md).

## Post-Beta 4 · East Rail compatibility

- Resolved train.xml car objects and animated driver views relative to each inline or linked car, including reversal, driver position and view direction. F9 flags missing exteriors. The launcher copies the selected path and description with Copy details or Ctrl+C.
- Windows playback can continue audible loops for up to one second across a stalled frame. Tests cover a 750 ms gap, single-play cues, backpressure and pause. Non-animated XML cab formats still need separate support.
- Reproduced the striped placeholder and missing cab with an XML-only fixture and verified both views after the fix. The local JR 225-100 includes a 2D panel and loaded its exterior on both releases. Signal 2510 was clearer in Beta 4.
- EAL2024 Lo Wu, 4543–4610 m, 1080p DX12 Enhanced, RT and plugins off, averaged 116.44 FPS in Beta 3 and 116.49 in the patched build on an RTX 5070 Ti. The latter used the simulated 3070 policy. The tester’s 1–3 FPS, exact consist and cab motion remain unconfirmed.
- Release build and four workspace gates passed with 580 tests. All 108,369 manifest files and the 134 additional JR files matched their pre-test checks.

## Post-Beta 4 · Runtime comparison against OpenBVE 1.14.1.4

- Audited main at `6f1b1b9`. The [runtime report](docs/RUNTIME_AUDIT.md) records 17 mismatches in 25 reference-derived checks plus three DX12 differences with synthetic trains. XML panel includes, configuration precedence, traction and sound assignments, scheduled jumps and track-end handling remain open.
- Added repeatable probes, four synthetic captures and two passing parser controls. All four workspace gates passed with 582 tests. Matched all 108,369 original manifest entries and 134 additional JR files. No runtime changes. The tester’s RTX 3070 slowdown remains unconfirmed.

## Post-Beta 4 · Runtime audit fixes and 8 GiB frame pacing

- All 20 mismatches from `6f1b1b9` now pass. The [runtime audit](docs/RUNTIME_AUDIT.md) records 25 parser and simulation checks plus three DX12 comparisons. Fixed XML cab includes, train and sound precedence, car properties, consist drawing, station transitions and track ends.
- Added cab selection and movement bounds, route startup and jump handling, request stops, side-level door retries, kiosk and motion blur handling, and playback recovery for stalls up to one second. Independent door leaves and untested XML gauges remain outside the verified cases.
- Parallelized 512-pixel shadow maps and limited compute coverage to 1× on ≤8 GiB budgets without changing saved preferences. DX12 Enhanced Lo Wu at 1440p, 1500 m, RT and plugins off improved from 25.37 to 116.68 FPS on an RTX 5070 Ti with the 8 GiB policy. The tester’s actual RTX 3070 slowdown and exact train remain unverified.
- Release build and all four gates passed with 591 tests. All 108,369 original manifest entries and 134 additional JR files matched their pre-test checks.

## Beta 4 Hotfix 1 · Windows x64

- Packaged runtime `966d5a1` as `v1.14.1.4rs-beta.4.hotfix.1`. The [prerelease](https://github.com/EFour4/ModernBVE/releases/tag/v1.14.1.4rs-beta.4.hotfix.1) includes a portable ZIP and SHA-256 file. Beta 4 remains available separately.
- All four workspace gates passed with 591 tests and no warnings. The 25 reference-derived checks and three DX12 view comparisons passed. The extracted ZIP reported Hotfix 1 and rendered via DX12 outside the checkout with SDK fallback disabled. All 108,369 manifest entries and 134 additional JR files matched.

## After Beta 4 Hotfix 1 · Launcher updates

- The localized sidebar now checks public ModernBVE releases, including betas and hotfixes. Windows x64 portable builds support manual download and restart. The first Options page adds `[interface] autoUpdate` (off by default) for background checks and installation on normal exit. Other builds link to the release page for installation.
- The installer verifies GitHub asset digests and the published checksum, restricts extraction to application files, and rolls back replacement errors. A live download of the 21,789,264-byte Hotfix 1 ZIP upgraded a disposable folder while preserving its settings. Tests cover a running executable, unsafe paths, rollback and version ordering.
- `scripts/package-release.ps1 -Preview` keeps test archives separate. Existing Hotfix 1 downloads are unchanged and require a manual upgrade to get the updater.
- All four gates passed with 599 tests. The Windows preview passed standalone DX12 rendering and layout inspection in four locales. All 108,503 content files matched.

## After Beta 4 Hotfix 1 · VRAM residency diagnostics

- A TMLDN 20144 / SP1900 ver2022 DX12 inline RT session at 2560 × 1369 with DLSS Quality fell from about 50 to 1.5–3.3 FPS after the third page swap (2,874.5 m) and stayed there after stopping. Every GPU pass slowed together, including Denoiser/TAA at about 220 ms. An earlier RT run showed the same pattern after each swap but recovered within 10 s. The log contained only a startup VRAM sample.
- DX12 now tallies engine-owned placed allocations, including loader queues, and samples the DXGI local and non-local budgets. Render statistics carry a `vram` field. Slow-frame warnings include a summary. Crossing the local budget logs a warning and the recovery. Page swaps log peak residency and the retiring BLAS count, then the memory released once the old page is gone.
- Retirement normally frees 256 BLAS per redraw. When DXGI reports the local budget exceeded, the whole retired page and its material arrays are released at once, so slow redraws cannot prolong oversubscription. Vulkan reports no residency yet.
- New tests return to the starting tally after releasing shared and unshared texture arrays on WARP, and after three cycles of BLAS and atlas retirement on the RTX 5070 Ti. The oversubscription cause in the original session remains unconfirmed until a run with the new log.
- All four gates passed with 603 tests. The 11 plugin-host and one station test need Visual Studio Build Tools and passed in that environment.

## After Beta 4 Hotfix 1 · Ping-pong buffer reuse, high-priority DX12 storage and VRAM headroom

- A follow-up TMLDN 20144 / SP1900 ver2022 run with the new residency log (`modernbve-20261219-200135.log`) confirmed that page swaps freed cleanly (`3,159 MiB` and `3,704 MiB`, ~11,720 BLAS each) and DXGI never flagged `over_budget` (`10,478 / 15,227 MiB` peak). Other desktop applications occupied ~4.9 GiB of the 16 GiB RTX 5070 Ti, so switching F2↔F1 while two pages were resident dropped and reallocated both ~375–396 MiB ping-pong frame buffers, spilling one buffer to system RAM (~12.8 GB/s PCIe) and producing alternating ~627 ms and ~10 ms stationary frames.
- `Renderer::reset()` now invalidates temporal history (`invalidate_history()`) without dropping the ping-pong frame storage buffers; `release_storage()` frees them only on page unload (`LitRenderer::release_page()`). Desktop buffers reserve optional `cab_plane` capacity plus 16 MiB of headroom, and undersized spares are dropped before allocating replacements.
- DX12 `zeroed_storage` frame buffers now allocate as committed `DEFAULT` resources pinned at `D3D12_RESIDENCY_PRIORITY_HIGH` via `ID3D12Device1::SetResidencyPriority`, keeping active frame ping-pong buffers resident in dedicated VRAM ahead of background desktop allocations.
- `HardwareCapabilities::pool()` trims the automatic residency target from 55% to 45% of `local_budget` to leave headroom for two-page overlap and desktop applications. While stationary well inside the active page (`offset_from_active <= 0.75 * margin`), an idle prefetched page that cannot activate is now released after 10 s (or immediately when over budget).
- New regression tests cover F2↔F1 ping-pong reuse with `vendor_output`/`cab_plane`, committed DX12 `zeroed_storage` tallying on WARP and the RTX 5070 Ti, and stationary idle-prefetch release. All four gates passed with 605 tests (0 failed, 0 ignored) and zero warnings.

## After Beta 4 Hotfix 1 · Scripted TFO train audio

- `ScriptedService::rolling_stock()` now resolves `train.ai`/`train.dat` alongside `train.xml`/`extensions.cfg`, and `TrafficState` carries signed travel-direction `acceleration` (matching `TrackFollowingObjectAI.Trigger` and wired into both exterior animations and audio).
- `Soundscape` now loads deduplicated per-consist sound banks (`sound.xml`, `sound.cfg` including sibling `..\` paths, and BVE2 filenames) for `Route.TfoXML` services and updates 3D spatial `CarAudio` (`Motor` power/brake tables on motor cars, `Run`, powered-car `Noise` loop) plus door open/close cues per tick with interior cab radius halving, Doppler, 500 m culling, and full cleanup on leave or jump/reset.
- Verified with synthetic forward and reversed-direction (`Direction = -1`) TFO tests plus the installed `TMLDN 20144.csv` departure check (`36/36` services, 0 warnings, audible motor RMS inside cab at 32 voices). All four gates passed with 608 tests (0 failed, 0 ignored) and zero warnings.

## After Beta 4 Hotfix 1 · DX11 material shader caching, non-blocking streaming, 5x upload pacing and full-res train textures

- Diagnosed three regressions from a `TMLDN 20144.csv` + `MTR TML SP1900 EMU ver2022` DX11 Classic (`viewing=400m`) session (`modernbve-20261221-094419.log`):
  1. **20–37 s "(Not Responding)" freezes between stations:** `Dx11Device::compile_material` recompiled the identical 16-array material shader on every page (~19.3–21.7 s each in FXC), and crossing `hold_distance` while that page was in flight triggered `reposition()` in `stream_frame` / `needs_loading`, discarding the nearly-finished page and blocking the Win32 UI thread inside `rx.recv()` for 32.5–37.5 s.
  2. **1×–5× speed-up stalling:** While the 20 s FXC compile plus fixed 8 MiB/frame DX11 texture uploads (~6 s/page) delayed the incoming page past `stride_margin` (250 m), `PageCoverage::time_factor` clamped 5× back to 1× even while the HUD showed `5x`.
  3. **Blurry train exterior textures (`carfrontA.png` 2048×2048 downscaled to 512×512):** `Assets::pinned_images` pinned every `.animated` scenery block (958 textures including `1098×12037` LRT ground, buildings and PSD sheets), starving the player's own train exterior under the 45% VRAM pool (`3,114 MiB` page target).
- Unified `material.wgsl::lookup()` to a single `sample_array()` call site (cutting cold 16-array FXC compile from ~20.5 s to ~11.8–14.2 s), added thread-safe in-memory caches in `translate_sampled`, `fxc::compile_sm5`, `dxc::compile_dxil`, and `Dx11Device::bind_material`, plus an exact-verified on-disk SM5 material shader cache under `%LOCALAPPDATA%\ModernBVE\shader-cache` (`0.43–0.57 ms` on page 2+ and subsequent launches).
- Preserved covering in-flight pages across `hold_distance` in `needs_loading` and `stream_frame`, prevented interactive window frames from blocking in `rx.recv()`, paused 1× simulation cleanly (`Loading scenery…`) via `PageCoverage::leaving` if a late page ever reaches the reserve boundary, passed effective accelerated speed to `prefetch()`, and ramped `PagePace::upload_bytes` smoothly from `8 MiB` up to `64 MiB/frame` as overlap frames tighten.
- Restricted scenery pinning in `Assets::pinned_images` to animated display blocks (`state_function` / `texture_shift`, excluding destination banks) capped at `1 Mpx` (preserving PIDS `1264×711` and clock strips), and added a 3-tier `focus` priority (`Assets::train_images` -> `PreparedTextures::prioritized_with_focus` -> `groups::allocate_ranked`) so player train exterior and active station DRM textures stay full resolution before surrounding scenery downscales. Verified at Tuen Mun (`999.5 m`, `--vram-budget 3114`): `carfrontA.png` (`2048×2048`), `carfront2A.png`, `doorsin.png`, `D5D.png` (`2048×1024`), `doors.png`, `TUM1L.png`, `D-front-Head.png`, `driver_place3.png`, `pids1.png`, and `pids2.png` all load at mip 0 (`3,082 MiB`, shader `0.43 ms`).
- All four workspace gates passed with 612 tests (0 failed, 0 ignored) and zero warnings; rebuilt Windows x64 release `ModernBVE.exe` and `modernbve-mcp.exe`.

## After Beta 4 Hotfix 1 · Custom route loading screen, parallel mip preparation, 5× streaming throughput, DRM and building residency

- Diagnosed three follow-up issues from DX11 Classic (`viewing=400m`, `modernbve-20261221-103532.log`) and DX12 Inline RT (`viewing=2000m`, `modernbve-20261221-104707.log`) TMLDN 20144 / SP1900 runs:
  1. **Custom route loading background ignored:** `Graphics::loading()` always drew `In-game/loadingbkg_0.png` and the default ModernBVE brand logo even when a route declared `Route.LoadingScreen` (e.g. `TMLDN 20144.csv` `.LoadingScreen TML2025L1.png`). Now resolves `route.settings.loading_screen` relative to the route directory via `openbve_formats::vfs::combine_file` (matching `Route.CsvRw/Namespaces/NonTrack/Route.cs:196-218`) and hides the default logo when a custom loading image loads (matching `LibRender2/Loading/Loading.cs:76-136`).
  2. **1×–5× speed-up throttling between pages:** Single-array worker assignment in `openbve-render/src/material.rs` serialized giant texture arrays onto one core (`2.8–4.4 s` mip prep), `PageCoverage::time_factor` dropped `5× → 1×` immediately at `stride_margin` instead of using the first half of the reserve zone, and DX12 RT BLAS builds clamped `dx12_batch` down to `build_limit()` (`32–64/frame`) even on urgent 5×/late pages (`15–30 s`). Replaced per-array mip workers with LPT per-layer parallel slices across all workers (dropping 4,485-image mip prep from `2.9–3.2 s` to `1.81 s`), kept `5×` active through the first half of the reserve zone, and uncapped urgent (`frames_left <= 120`) DX12 BLAS batches up to `MAX_BATCH = 256`.
  3. **Pixelated DRM (`CIO1L.png` at 64×64) and trackside buildings on long viewing distances (`viewing=2000m`):** `train_images`/`detail_images` only retained 2 stations near `center` (dropping `CIO` when `page 50504.9 m` activated at City One), `detail_images` only covered `±250 m` around `center` instead of the page's `travel_margin` (`750 m` at `2000 m`), and mega-strips (`16296×466`) in `focus` bloated `8148×256` arrays (`212 MiB`). Expanded the active DRM station window to `travel_margin` ± 1 adjacent station, aligned trackside detail and local traffic priority to `travel_margin`, capped `focus` at `4 Mpx`, refined the `allocate_ranked` ladder to preserve `edge >= 192–256` and `near >= 512–1024`, and raised `HardwareCapabilities::pool()` from `45%` to `52%` (leaving 4.5+ GiB headroom on the 16 GiB RTX 5070 Ti where DX12 RT peaked at `9,748 / 15,227 MiB`).
- Verified on `TMLDN 20144.csv` + `SP1900` (`--vram-budget 3599`): at `50504.9 m` (City One `CIO`), `CIO1L.png`, `toCIO1L.png`, `SHM1L.png`, `toSHM1L.png`, `TSH1L.png`, `carfrontA.png`, and `doorsin.png` all load at mip 0 (`1,629` reduced vs `2,361`, mip prep `1,813 ms`, shader `0.50 ms`); at `47504.9 m` (`CKT`/`HIK`, `4,766` images), `hik4.png`, `hik7.png`, `road.png`, and `ttup.png` upgraded from `64×64`/`258×256` to mip 0.
- All four workspace gates passed with 614 tests (0 failed, 0 ignored) and zero warnings; rebuilt Windows x64 release `ModernBVE.exe` and `modernbve-mcp.exe`.

## After Beta 4 Hotfix 1 · HUD stopping zone parity, selectable launcher text, and native OS About window

- **HUD stopping zone bar (`crates/openbve-app/src/overlay.rs`):** Replaced the hardcoded `d < 100.` trigger with `active_station()` matching OpenBVE C# (`RouteManager2/Events/Station.cs:7-80`, `CsvRwRouteParser.ApplyRouteData.cs:479,1096`, `TrainManager/Train/Station.cs:19-91`, `Overlays.HUD.cs:184-267`). The stopping indicator now appears the moment the train front crosses `Event::StationStart` (the `.Sta`/`.Station` platform entry edge, e.g. `27875 m` on `MEF` at `d = +224.5 m` rather than halfway down the platform) and hides upon `Boarding`, `Completed`, `Expert` mode, dummy stations, or once the rear of the train clears `Event::StationEnd`.
- **Launcher folder path and route/train info selection (`crates/openbve-app/src/launcher/form/{text,location,start,form}.rs`):** Removed the header `Copy details` (`複製詳細資料`) buttons and added reusable `SelectableText` + `ContextMenu` components with cached per-line UTF-8 glyph stops (`Ui::text_stops`), classic vertical scrollbars, mouse press-and-drag character selection (ASCII and CJK/Unicode, including immediate first-drag character selection on unfocused folder paths), double-click word selection, `Shift`+click extension, `Ctrl+C`/`Ctrl+A`, and right-click context menus (`Cut`, `Copy`, `Paste`, `Select all` on folder paths; `Copy`, `Select all` on route/train info, errors, and encoding previews) without clearing existing selections on right-click.
- **Native OS `About` window (`crates/openbve-app/src/launcher.rs`, `crates/openbve-app/src/launcher/form/about.rs`):** Replaced the flat in-canvas `about_dialog` overlay with a real independent `winit` top-level OS window (`AboutWindow` with its own swapchain/presenter, native OS titlebar, icon, minimize/maximize/close controls, and free desktop movement outside the main launcher), featuring `AboutView` modeled on OpenBVE `formAbout.Designer.cs` / `formAbout.cs` with selectable description, scrollable/selectable **Open Source Licenses** viewer (embedding `LICENSE`, `LICENSE-OpenBVE-BSD`, `LICENSE-Studio-MIT`, `LICENSE-Fidelity-MIT`, and core dependency notices), right-click context menu, `Close` button, and `Escape` dismissal.
- All four workspace gates passed with 615 tests (0 failed, 0 ignored) and zero warnings; rebuilt Windows x64 release `ModernBVE.exe` and `modernbve-mcp.exe`.

## After Beta 4 Hotfix 1 · Input device plugin discovery, editable installation directories, native Explorer picker, and OpenBVE Package Management page

- **Input device plugin discovery (`crates/openbve-rhi/src/desktop.rs`, `crates/openbve-app/src/launcher/form/pages/devices.rs`, `scripts/package-release.ps1`):** Replaced synchronous per-DLL PowerShell calls with direct Win32 `GetFileVersionInfoW`/`VerQueryValueW` PE metadata reads (`FileDescription`, `FileVersion`, `LegalCopyright` matching `formMain.Options.cs:157`, fallback `CompanyName`) without loading untrusted DLL code, expanded search roots to cover portable `InputDevicePlugins`, `Data/InputDevicePlugins`, `Settings`, `%APPDATA%\openBVE`, and installed OpenBVE directories (`%ProgramFiles(x86)%\openBVE\Data\InputDevicePlugins` etc.), ran `--input-config` off the UI thread with `.dll.config` sidecars, and updated `package-release.ps1` to bundle `InputDevicePlugins` when present beside `-Api`.
- **Native Explorer folder/file picker & editable Installation Directory inputs (`crates/openbve-rhi/src/desktop.rs`, `crates/openbve-app/src/launcher/form/{pages,form,location}.rs`):** Replaced the blocking PowerShell `FolderBrowserDialog` (which froze the winit UI thread behind `CREATE_NO_WINDOW`) with native Vista+ Explorer `IFileOpenDialog` (`FOS_PICKFOLDERS`) / `IFileSaveDialog` running on a dedicated STA background thread polled via `mpsc::Receiver<DialogResult>` so the launcher never stops responding. Turned all four Installation Directory fields (`routeDirectory`, `trainDirectory`, `otherDirectory`, `mstsDirectory`) into full single-line editable text boxes supporting typing, IME, mouse press-and-drag letter selection, double-click word selection, `Ctrl+C`/`Ctrl+V`/`Ctrl+X`/`Ctrl+A`, right-click context menus (`Cut`/`Copy`/`Paste`/`Select all`), and Enter/blur commit with normalized native path separators.
- **OpenBVE Package Management page (`crates/openbve-app/src/launcher/form/packages.rs`):** Rebuilt `packages_page` to match OpenBVE `formMain.Designer.cs` / `formMain.Packages.cs` / `OpenBveApi/Packages`: `Installed Packages` header, `Route` / `Train` / `Other` type filter dropdown, 4-column `Name` / `Version` / `Author` / `Website` table backed by OpenBVE-compatible `PackageDatabase/packages.xml`, and bottom `Install Package`, `Create Package`, and `Uninstall Package` workflows with native Explorer file/folder pickers, safe zip extraction/creation (`Package.xml`, `Package.png`, zip-slip guard), installed file manifests (`Installed/<GUID>.xml`), and selectable result logs.
- All four workspace gates passed with 620 tests (0 failed, 0 ignored) and zero warnings; rebuilt Windows x64 release `ModernBVE.exe` and `modernbve-mcp.exe`.

## After Beta 4 Hotfix 1 · Native OS image preview popup window

- **Native OS image viewer window (`crates/openbve-app/src/launcher.rs`, `crates/openbve-app/src/launcher/form.rs`, `crates/openbve-app/src/launcher/form/{browser,start,packages,tests}.rs`):** Replaced the in-place Route/Train image expansion (which hid the description panel) with a real independent `winit` top-level OS window (`ImageWindow` / `ImagePopup` / `draw_image_popup`) matching OpenBVE `FormImage` (`formImage.cs:165-186`, `formImage.Designer.cs`):
  - Clicking a Route, Train, or Install Package preview image opens a movable, resizable native window (`960 × 600` logical default, `320 × 240` minimum, centered over the main launcher) with native titlebar, icon, minimize/maximize/close controls, vertical `0xf0f0f0 → 0xa0a0a0` gradient background, and centered aspect-ratio-preserving image rendered at physical pixel resolution (re-decoded up to `2560 × 1600` via `load_full_image` without bloating the main launcher preview atlas), while keeping the main launcher's description visible beside the thumbnail.
  - Clicking another preview updates and refocuses the popup window; pressing `Escape` or closing the window (`X`) dismisses only the popup and refocuses the main launcher; closing or starting the main launcher drops the popup swapchain before its OS window handle.
- All four workspace gates passed with 621 tests (0 failed, 0 ignored) and zero warnings; rebuilt Windows x64 release `ModernBVE.exe` (`modernbve-mcp.exe` unchanged).

## After Beta 4 Hotfix 1 · Fast F3/F4 & station-jump loading, standby GPU page swap, and simultaneous camera rotate + move

- **Simultaneous camera rotate + move (`crates/openbve-app/src/desktop/input.rs`):** Fixed a Windows Virtual-Key repeat collision where holding an arrow key (`ArrowLeft`/`ArrowRight`/`ArrowUp`/`ArrowDown`) and pressing the corresponding NumLock-off numpad key (`Numpad4`/`Numpad6`/`Numpad8`/`Numpad2`, plus `Home`/`End`/`PageUp`/`PageDown`/`Insert`/`Delete`/`Enter` pairs) delivered the second physical key with `WM_KEYDOWN` `KF_REPEAT` (`event.repeat == true`), causing `if !repeat` to drop the second camera binding. `Bindings` now tracks physically pressed `KeyCode`s across all 11 Win32 shared-VK pairs and keeps `camera_keys.insert(code, action)` idempotent so camera rotation and translation work simultaneously.
- **Session-persistent source cache & foreground loading throughput (`crates/openbve-app/src/assets.rs`, `assets/{cab,signals,traffic}.rs`, `crates/openbve-rhi/src/hardware.rs`, `crates/openbve-render/src/{material,lighting/scene}.rs`, `crates/openbve-app/src/desktop/window.rs`):**
  - Preserved `PageCache` across `Graphics::reposition()` and cancelled prefetches by upgrading it to a thread-safe session-scoped `Arc<Mutex<SessionCache>>` holding `Arc<ExteriorCache>` (keyed with `legacy_lighting`), LRU-bounded `Arc<StaticMesh32>` and `Arc<AnimatedCollection>` caches (reusing cab/interior/PSD/signal/TFO `.animated` collections via `load_animated_cached` without re-parsing), and an LRU-bounded `RawImageRgba8` cache.
  - Replaced single-threaded `array.rgba.resize(total, 0)` with demand-zeroed `vec![0; total]` for parallel worker page faults, added `HardwareCapabilities::loading_workers()` (up to 16 physical cores at normal priority during foreground loading gates), added `TextureUpload::prewarm_budgeted` (`12 ms` CPU budget for foreground gates vs `1 ms` background), ran 25 ms time-sliced foreground upload/BLAS bursts (`64 MiB` DX12 staging chunks, `256` BLAS/batch) with 2 ms redraw polling in `window.rs`, and enabled F3/F4 camera flight velocity look-ahead streaming (`PagePace::observe_anchor`) without discarding forward prefetches.
- **Instant in-page jumps & VRAM-bounded 1-slot standby GPU page (`crates/openbve-render/src/{lib,material,lighting/mod}.rs`, `crates/openbve-app/src/{engine,scene,scene/stream,scene/inspect,main,desktop/smoke}.rs`):**
  - Added `Display::reposition_for(z)` and `Playback::reset_for_jump()` so station jumps inside the active resident page (`TUM -> SIH`) complete in `0 ms` with reset animations and TFO schedules.
  - Added `ParkedMaterials<D>` and a 1-slot `Graphics::standby` GPU page bounded strictly to the existing two-page interactive VRAM ceiling (`page_target < budget`, `!over_budget()`, dropped immediately before any 3rd-page upload, under VRAM pressure, or on graphics/lighting setting changes). Distant jumps (`KSR <-> TUM`), F3/F4 far-away-and-back snaps (`30,474.5 <-> 28,099.5 m`), and F3 flight leaving the train's page park the previous page so returning snaps back in `<1 ms` with zero loading screen.
- **Verification (`TMLDN 20144.csv` + `MTR TML SP1900 EMU ver2022`, DX12 Inline RT, DLSS Quality, `viewing=2000m`, RTX 5070 Ti):**
  - Cold-corridor distant jumps dropped from `14–17 s` to `1.62–2.87 s` CPU + mip preparation (`725–828 ms` mip prep, `1.48–1.69 ms` shader) and `~3.5–4 s` to first rendered frame (`115–117 FPS` at `2560×1369`); return jumps (`KSR <-> TUM`, `30,474.5 -> 28,099.5 m`) hit `instant standby swap` in `<1 ms`; peak two-page VRAM remained `9,107–9,927 / 15,227 MiB` (`over_budget: false`) with standby auto-released before 3rd-page uploads and background prefetches.
  - All four workspace gates passed with 625 tests (0 failed, 0 ignored) and zero warnings; rebuilt Windows x64 release `ModernBVE.exe` (`modernbve-mcp.exe` unchanged).

## After Beta 4 Hotfix 1 · Stage F: Offline precompiled shaders, driver PSO cache, ReBAR/`GPU_UPLOAD`, and out-of-tree derived asset & LOD cache

- **Offline precompiled shaders & local driver PSO cache (`crates/openbve-rhi/src/{cache,pso,shader/precompiled,dx12/pso,vulkan/pso}.rs`, `crates/openbve-app/src/bin/shader_bake.rs`, `scripts/package-{release.ps1,linux.sh,macos.sh}`):**
  - Added deterministic parallel `modernbve-shader-bake` generating BLAKE3-manifested `assets/shaders-bin/` (`42/42` shaders: `spv=42`, `dxil=41`, `cso=35`, manifest `9293a104366375ec`) across Vulkan 1.3, DX12 SM 6.6 (DXC), and DX11 SM 5.0 (FXC), with automatic runtime source-compile fallback (`--shader-from-source` or modified WGSL).
  - Added atomic out-of-tree `<cache_root>/pso/` persistence via `ID3D12Device1::CreatePipelineLibrary` (`ID3D12PipelineLibrary1` + `D3D12_CACHED_PIPELINE_STATE` fallback and driver-version mismatch invalidation) and Vulkan `VkPipelineCache` (Khronos header UUID validation) with `F10` / `logs/latest.log` / `get_engine_state` telemetry.
- **Resizable BAR (ReBAR) & DX12 `GPU_UPLOAD` linear buffer fast-path (`crates/openbve-rhi/src/{hardware,dxgi,dx12/rebar,vulkan/rebar}.rs`):**
  - Enabled committed `D3D12_HEAP_TYPE_GPU_UPLOAD` (`D3D12_FEATURE_D3D12_OPTIONS16`, `dedicated > 4 GiB`, `!over_budget`) and Vulkan `DEVICE_LOCAL | HOST_VISIBLE | HOST_COHERENT` (`> 1 GiB`) write-combine-safe ring buffers (`32 MiB` on `6–8 GiB`, `64 MiB` on `>= 12 GiB`, `--rebar auto|on|off`) strictly for linear GPU buffers, keeping 2D texture arrays on linear staging + hardware-tiled copies and deducting ring size from `HardwareCapabilities::pool()`.
- **Out-of-tree read-only derived asset & LOD cache (`crates/openbve-formats/src/derived_cache.rs`, `crates/openbve-render/src/{geometry/derived,geometry/mod,material}.rs`, `crates/openbve-app/src/{assets,scene/stream,engine,engine/terminal,launcher/form/pages}.rs`):**
  - Added `MBVEDRV1` LZ4-compressed, BLAKE3-verified atomic binary cache under `<cache_root>/derived/` paired with a read-only metadata fast-index (`index.bin`: `(canonical_path_hash, byte_len, mtime_utc_ns -> asset_content_blake3)`), corrupt/truncated entry self-healing, and startup/shutdown LRU disk quota pruning (`default 4096 MiB`, `[cache]` in `Settings/options.cfg`).
  - Cached 64-vertex / 126-triangle meshlets with bounding spheres & AABBs and up to 3 safe edge-collapse LOD tiers enforcing a Railway Geometry Protection Whitelist (exempting 3D cab interiors, primary/secondary rails, signal heads/masts, thin `<= 3 cm` catenary wires/droppers/poles, and coplanar `< 15 mm` station decals/lettering), plus cached color-key-resolved RGBA8 mip chains, reflection tiles, and alpha-coverage cutout masks.
  - Added localized (`en-US`, `zh-HK`, `zh-TW`, `ja-JP`) Options Page 4 controls (`Shader & derived asset cache`, `Max cache size (MiB)`, live cache size readout, and `Clear Cache` / `清除快取` button) plus terminal/MCP commands `cache.status` and `cache.clear`.
- **Verification (`TMLDN 20144.csv` + `MTR TML SP1900 EMU ver2022`, `2,639` RGBA8 images / `5,934 MiB`, RTX 5070 Ti):**
  - **DX12 (`dx12_gpu_upload`, `64 MiB` ring):** Lighting graph PSO/shaders `55.21 ms` cold (`pso_hits=0/17`, `precompiled_shaders=17`, `source_compiles=0`) -> `50.67 ms` warm (`pso_hits=17/17`); material shader `0.33 -> 0.15 ms`; mip preparation `2,621.11 ms` cold -> `1,001.34 ms` warm (`hits=2,639/2,639`, `2.62×` faster); total wall `15.68 -> 12.65 s`; on-disk cache `1,096.7 MiB` (`5.4×` LZ4 compression).
  - **Vulkan 1.3 (`vulkan_rebar`, `64 MiB` ring):** Lighting graph PSO/shaders `703.68 ms` cold (`pso_hits=0/17`, `precompiled_shaders=17`) -> `14.09 ms` warm (`pso_hits=17/17`, `50.0×` faster); material shader `0.00 ms`; mip preparation `2,387.70 ms` cold -> `1,003.01 ms` warm (`hits=2,639/2,639`, `2.38×` faster); total wall `18.50 -> 14.54 s`; on-disk cache `1,097.0 MiB`.
  - **Read-only `LegacyContent` audit:** All `108,503` files under `F:\openBVE UserData\LegacyContent` verified byte-for-byte unchanged before and after both cold/warm runs (count, lengths, UTC timestamps, attributes `SHA-256 = DA536640FF26A1D15D96D36AFC12D8C8363A6B273E02D3FCD5AE9F24CCAD57CF`).
  - All four workspace gates passed with 645 tests (0 failed, 0 ignored) and zero warnings; rebuilt Windows x64 release `ModernBVE.exe` and `modernbve-mcp.exe`.

## After Beta 4 Hotfix 1 · Stage E: Native Rust/WGSL Environmental Realism (Solar Ephemeris, Physical Atmosphere, Tunnel Sky-Cut, Auto-Exposure, Far Fade-In, 7-Stage Weather, Wiper-Cleared Windscreen Rain, Dual-Beam Headlights & External Lighting Rules)

- **Dynamic solar ephemeris, track-bearing rotation & out-of-tree compass config (`crates/openbve-math/src/solar.rs`, `crates/openbve-app/src/env_config.rs`, `crates/openbve-app/src/launcher/form/{start,form,pages}.rs`):**
  - Added pure-Rust NOAA solar ephemeris (`SolarDate`, `SeasonPreset`, `RegionPreset`, `solar_position`, `world_sun_direction`, `track_tangent_yaw`, `solar_direction_in_track_frame`, `solar_tint_and_intensity`) coupling directional sun and shadows across curved exterior tracks and the 3D cab interior while keeping `Classic` and `Use Route Light` faithful to OpenBVE v1.14.1.4.
  - Persisted per-route departure heading & region preferences atomically in `Settings/route-environment.toml` (keyed by BLAKE3 of normalized route path; `LegacyContent` untouched), editable non-blockingly in `Start new game -> Route -> Details -> Settings`.
- **Look styles, physical atmosphere/clouds, tunnel sky-cut, GPU auto-exposure & smooth far fade-in (`crates/openbve-render/src/{lighting/atmosphere,lighting/exposure.wgsl,lighting/common.wgsl,lighting/inline.wgsl,lighting/mod,raster.wgsl}`):**
  - Added `LookStyle` (`BveBrightnessShadows` vs `Photorealistic`), Rayleigh/Mie + 4-octave FBM animated clouds (`SkyMode::PhysicalAtmosphere`) with dynamic sunset horizon fog tinting preserving CSV/RW linear fog distance, and dark-background/enclosure `Tunnel Sky-Cut` (`sky_cut_factor`).
  - Added lock-free 2-pass GPU log-luminance histogram temporal auto-exposure (`light_exposure_hist` + `light_exposure_adapt`, asymmetric `0.85 s / 1.45 s` adaptation, safe EV clamp, 3D cab `finish == 7u` displays excluded/protected) and smooth ~1.8 s far-horizon scenery fade-in (`draw_dissolve` IGN dither + outer-horizon atmospheric melt, opaque immediately on Frame 1 / station jumps).
- **7-stage weather, wet rail/platform/window reflections & wiper-cleared 3D windscreen raindrops (`crates/openbve-sim/src/windscreen.rs`, `crates/openbve-render/src/{raster.wgsl,lighting/common.wgsl,lighting/inline.wgsl}`, `crates/openbve-app/src/{scene,assets/instruments,assets/environment}.rs`):**
  - Implemented `WeatherStage` (`RouteDefault` + `Clear`, `Sunny`, `PartlyCloudy`, `Cloudy`, `LightRain`, `Rain`, `HeavyRain`) driving sky transmittance, clouds, haze, organic wet puddle/sheen roughness & Fresnel specular on steel rails, sleepers/ballast, masonry platforms, and car windows (gated by `outdoor_factor`).
  - Added `WiperSweepState` tracking 32 angular windscreen sectors packed into 4 `u32` header words driven by the actual animated wiper blade (`panel2.cfg` `[Windscreen]` `Glass::position()` or synchronized `wiper_speed` oscillator) plus `DriverBody` cab sway and train speed airflow coupling; swept arcs clear cleanly while unswept corners stay wet and 3D cab instruments (`finish == 7u`) stay untouched.
- **Asymmetric dual-beam headlights & external `Settings/lighting-rules.toml` (`crates/openbve-app/src/{lighting_rules,ui,desktop/input,engine,assets}.rs`, `crates/openbve-render/src/{material,lighting/environment,lighting/common.wgsl}`):**
  - Replaced the single circular cone with twin-lamp railway headlights (`Low Beam` dipped `-3.2°` with wide near-track spread and sharp asymmetric upper cutoff vs `High Beam` tight long-reach core up to `260 m`), bound to non-conflicting `Shift+L` (`HEADLIGHT_TOGGLE`) and `Shift+K` (`HEADLIGHT_BEAM`, keeping OpenBVE's `K = BLOWERS` intact) and exposed in the 4-column Controls editor.
  - Added auto-created out-of-tree `Settings/lighting-rules.toml` supporting wildcard glob rules for `emitter_strip`, `emitter_point`, `signal_glow`, `suppress_legacy_glow`, and `material_hint` (`rail_steel`, `wet_platform`, `glass_windscreen`, `emissive_display`), wired directly into `MaterialState` and `LocalLight` clustering.
- **Localized UI, live CVars & verification:**
  - Added localized (`en-US`, `zh-HK`, `zh-TW`, `ja-JP`) Options Tab 5 (`Environment & realism` / `環境與擬真光影` / `環境・リアル表現`) with live-apply Performance Impact Inspector badges and terminal/MCP CVars (`env.sun_date`, `env.heading`, `env.look`, `env.sky`, `env.weather`, `env.auto_exposure`, `env.tunnel_sky_cut`, `env.far_fade`, `env.headlight`).
  - Re-baked `assets/shaders-bin/` (`44/44` shaders verified: `spv=44`, `dxil=43`, `cso=37`, manifest `7736dc3c7107786e`), confirmed all `108,503` `LegacyContent` files strictly read-only/untouched, passed all four workspace gates with **658 tests** (`0` failed, `0` ignored, `0` warnings), and rebuilt Windows x64 release `ModernBVE.exe`.

## ModernBVE v1.14.1.4rs beta 5 · Windows x64

- Packaged runtime `1088678` as `v1.14.1.4rs-beta.5` (Cargo `1.14.1-rs.4.beta.5`). The [prerelease](https://github.com/EFour4/ModernBVE/releases/tag/v1.14.1.4rs-beta.5) bundles `ModernBVE.exe`, `modernbve-mcp.exe`, the x86 ATS worker, `ModernBVETemporal.dll` + vendor installer, `dxcompiler.dll` / `dxil.dll`, `44/44` offline precompiled shaders (`assets/shaders-bin/`), `InputDevicePlugins`, UI resources, guides, licenses, and SHA-256 checksum.
- All four workspace gates passed with **659 tests** (`0` failed, `0` ignored, `0` warnings). The extracted portable ZIP reported `ModernBVE v1.14.1.4rs beta 5 (x86_64-windows)` and rendered a verified DX12 smoke frame outside the checkout with SDK fallback disabled. All `108,503` `LegacyContent` files remained untouched.
