# Changelog

## ModernBVE v1.14.1.4rs beta 5

Git tag `v1.14.1.4rs-beta.5`, Cargo version `1.14.1-rs.4.beta.5`. Windows x64 prerelease based on runtime commit `1088678`.

### Environmental realism (Stage E)

- **Solar ephemeris & compass config.** Added NOAA astronomical sun solver with season/region presets and per-route departure heading persisted out-of-tree in `Settings/route-environment.toml` (`Start new game → Route → Details → Settings`), rotating sunlight and shadows across curved tracks and the 3D cab interior while keeping `Classic` and `Use Route Light` faithful to OpenBVE v1.14.1.4.
- **Physical atmosphere, look styles, tunnel sky-cut, auto-exposure & far fade-in.** Added `Photorealistic` vs `BVE brightness + shadows` visual styles, Rayleigh/Mie sky with animated clouds and sunset-tinted fog, dark-background/enclosure `Tunnel daylight sky-cut`, lock-free GPU log-luminance histogram auto-exposure (protecting 3D cab instrument displays), and ~1.8 s smooth far-horizon scenery fade-in.
- **7-stage weather & wiper-cleared 3D windscreen raindrops.** Added `Route default` plus 7 weather stages (`Clear` through `Heavy rain`) driving wet steel rail, sleeper/ballast, masonry platform, and car window reflections, plus 3D cab windscreen raindrops coupled to train speed and `DriverBody` sway and cleared along the animated wiper blade's swept arc.
- **Dual-beam headlights & external lighting rules.** Replaced single-cone headlamps with asymmetric twin-lamp Low Beam / High Beam headlights (`Shift+L` toggle, `Shift+K` beam switch, preserving `K = BLOWERS`, editable in Controls) and auto-created `Settings/lighting-rules.toml` for luminaire strips/points, signal glow, legacy halo suppression, and material hints. Added localized Options Page 5 (`Environment & realism`) and live `env.*` CVars.

### Shaders, ReBAR & out-of-tree derived asset cache (Stage F)

- **Offline precompiled shaders & driver PSO cache.** Bundled `44/44` precompiled static WGSL shaders in `assets/shaders-bin/` (SPIR-V, DXIL, SM 5.0 CSO) with BLAKE3 verification and `--shader-from-source` fallback, plus out-of-tree native driver PSO persistence (`ID3D12PipelineLibrary1` / `VkPipelineCache`) under `%LOCALAPPDATA%\ModernBVE\cache\pso`.
- **ReBAR / DX12 `GPU_UPLOAD` fast-path.** Routed linear GPU buffers through write-combine-safe ring buffers on supported GPUs (`--rebar auto|on|off`) deducted from the active VRAM residency budget with automatic small-BAR fallback.
- **Read-only derived meshlet, LOD & mip cache.** Cached LZ4-compressed, BLAKE3-verified 64-vertex/126-triangle meshlets, railway-whitelist-protected LODs, and color-keyed RGBA8 mip chains outside `LegacyContent` under `<cache_root>/derived/` with bounded LRU quota (`default 4096 MiB`), localized Options Page 4 cache controls, and `cache.status` / `cache.clear` commands.

### Streaming, launcher, controls, HUD & audio

- **Fast jumps & streaming.** Added instant `<1 ms` in-page station jumps, VRAM-bounded 1-slot standby GPU page swaps for distant jumps and F3/F4 look-aways, LPT parallel mip preparation, 3-tier `focus` texture priority (`52%` VRAM residency pool) keeping train exteriors, DRMs, PIDS, and trackside buildings sharp, `5×` accelerated streaming through reserve margins, `Route.LoadingScreen` support, and disk caching for DX11/DX12 material shaders.
- **Launcher, updater, HUD & audio.** Added built-in GitHub updater (**Check for updates** and opt-in auto-updates with SHA-256 verification), restored Input Device Plugin discovery and OpenBVE-compatible Package Management with editable paths and native Explorer pickers, opened **About** and clicked preview images in independent native OS windows, added mouse-selectable launcher paths/descriptions, fixed HUD stopping-zone bar timing (`Event::StationStart`), fixed simultaneous Windows camera rotate + move keys, and added spatial motor, run, loop, and door audio for scripted TFO trains.

## ModernBVE v1.14.1.4rs beta 4 Hotfix 1

Git tag `v1.14.1.4rs-beta.4.hotfix.1`, Cargo version `1.14.1-rs.4.beta.4.hotfix.1`. Windows x64 prerelease based on runtime commit `966d5a1`.

- **Cab and exterior views.** Restored animated cab includes from both XML panel filenames, car-specific interiors, bogies and couplers. Corrected train file priority, camera movement limits and the fallback for a missing exterior. Use **Copy details** or **Ctrl+C** in the launcher to identify your train.
- **Audio.** Corrected XML motor, running and ATS sound selection. Active sounds can continue through frame stalls of up to one second on Windows.
- **Driving.** Fixed scheduled station jumps, changes of ends and track-end events. Improved request stops, door reopening, startup modes and XML safety plugin loading.
- **Graphics.** Spread large shadow triangles across the GPU at the 512-pixel setting. When dedicated memory or the available local budget is 8 GiB or less, the renderer limits compute coverage to 1×. Edges may look less smooth. Output resolution, texture filtering and saved settings are preserved.

## ModernBVE v1.14.1.4rs beta 4

Git tag `v1.14.1.4rs-beta.4`, Cargo version `1.14.1-rs.4.beta.4`. Windows x64 prerelease based on runtime commit `99c6ffe`.

### Simulation and sound

- Restored scheduled TFO traffic, rail and door animations, and moving-block controller input. Updated the x86 worker to relay authored signal aspects independently of occupancy.
- Restored BVE4 motor levels and table selection, powered-car loops, brake rub, point sounds, rail-specific announcements, automatic horns, breaker and handle sounds, pilot lamps and station pass alarms. Trains with explicit motor banks use their configured slots.
- Added absolute power, brake and reverser controls and a panel-free cab command. Fixed consist reversal and added a loading screen while station jumps prepare destination scenery.

### Graphics, launcher and diagnostics

- Improved texture residency for nearby scenery, platform displays and train artwork. Rendered cab instruments at output resolution and corrected ordering of layered glass. Added both linear route fog timelines and improved fluorescent strip lighting.
- Spread large shadow casters across GPU workgroups. Reduced redundant raster samples during reconstruction and improved fallback when optional graphics features fail.
- Added hardware presets, memory budgets, localized options pages, in-drive edits, folder history and route-specific compatibility signals.
- Added structured logs, crash diagnostics, a console and optional local MCP tools. The Windows ZIP includes the adapter and debugging guides.

Read the [OpenBVE comparison](docs/OPENBVE_PARITY.md) for the tested cases and known gaps.

## ModernBVE v1.14.1.4rs beta 3

Git tag `v1.14.1.4rs-beta.3`, Cargo version `1.14.1-rs.4.beta.3`. Windows x64 release based on runtime commit `2797f41`.

> [!WARNING]
> **Public Beta Notice**
>
> Expect bugs and edge cases. Use [ModernBVE issues](https://github.com/EFour4/ModernBVE/issues) for reports, never upstream OpenBVE. ModernBVE treats installed `LegacyContent` and `UserData` as strictly read-only. Plugins run against isolated temporary copies with your account permissions.

### Graphics and streaming

- Added Classic with four cascaded shadow maps, Enhanced and Ray Traced modes. Clustered local lighting passed a 250 m twin-wall tunnel test in Enhanced and Ray Traced.
- Overlapped two DX12 frames in flight, scaled prefetch with train speed and paced scenery uploads. Added per-pass CPU and DX12 GPU profiling to F10 and `--profile-log`.
- Removed the 32-candidate alpha cutoff and tested 48 overlapping cutout layers. Applied geometric normal bias, blended cascade transitions and tighter shadow history checks. Retained two-sided `AddFace2` casters and a 150 m reserve across page swaps.
- Preserved uncompressed mip 0 RGBA8 for HMI/TMS panels and baked luma for paired day/night CSV and B3D textures. Updated animated dynamic route maps (DRM) on view changes and restored section-aware `.SigF` and compatibility signals.

### Audio, physics and controls

- Primed shared-mode WASAPI, added automatic conversion for USB DAC sample rates and recovered from endpoint errors across reloads. F9 shows connection failures.
- Added boarding and pre-departure announcements for `Track.Sta` and `Station.xml`, including initial stops and jumps. Kept scalar XML departure clips independent of arrivals. Added world-space `Track.Doppler`, animated speakers and state-change chimes. Queued 120 Hz ATS commands to preserve single-tick sounds.
- Matched F1 cab motion to `DriverBody` and `Track.Accuracy`. Restored combined-handle Hold Brake (**HLD** / **抑速檔**) between neutral and B1.
- Restored the four-column `formMain` Controls editor, About and Report Problem. Covered 114 default keyboard assignments across 110 commands, including the Ctrl+F9 switch map, uncoupling, driver supervision, cylinder cocks and microphone sound.

### Verification and limits

518 workspace tests passed. Four-cascade shadows increased Classic GPU time. The [release notes](RELEASE_NOTES.md) include the measured frame rates, installation instructions and [Beta 4+ roadmap](README.md#planned-roadmap-beta-4).

### Reference Codebase Attribution

The original [OpenBVE v1.14.1.4](https://github.com/leezer3/OpenBVE) C# source is the primary specification for behavior, file formats, physics and UI. ModernBVE also uses MIT-licensed components from `openbve-route-studio` and `bve-fidelity`.

## ModernBVE v1.14.1.4rs beta 2

Git tag `v1.14.1.4rs-beta.2`, Cargo version `1.14.1-rs.4.beta.2`.

### Added

- Experimental multi-bounce diffuse path tracing on Vulkan and DX12.
- Optional DX12 DLSS 4, DLAA, NVIDIA Ray Reconstruction, FSR 3 and frame generation. The Windows ZIP includes an installer for the vendor runtimes.
- F10 graphics mode reporting, frame timing logs and adjustable scenery streaming rates.

### Fixed

- Route and train address editing, drive navigation, folder history, logo corners and scaled menu hit testing.
- Missing track announcements, stale announcement state after jumps and needle resets at scenery boundaries.
- Late background changes, excessive ray tracing preparation work and loss of ambient lighting inside path-traced tunnels.

See the [beta 2 release](https://github.com/EFour4/ModernBVE/releases/tag/v1.14.1.4rs-beta.2) for screenshots, measurements and limitations.

## ModernBVE v1.14.1.4rs beta 1

First public beta. Git tag `v1.14.1.4rs-beta.1`, Cargo version `1.14.1-rs.4.beta.1`.

### Added

- Updated orange ModernBVE icon and README artwork.
- Experimental macOS Apple Silicon and Linux x86_64 builds using Vulkan and SDL2. Gameplay on these platforms remains untested. ATS plugins require Windows.

- Classic route and train browser, localized menus, controls, review, route illustrations and HUD.
- Native Vulkan 1.3, DX12 and DX11 rendering with optional hardware ray queries and raster lighting.
- Streaming scenery, animated cabs, weather, 120 Hz train simulation and an out-of-process x86 ATS worker.
- Portable UI resources, executable-relative plugin and DXC discovery, and headless PNG captures.

### Fixed during testing

- Corrected overlapping cab digits, perceived speed, high-DPI rendering and station notifications.
- Matched the reference handling of stray periods and numeric station annotations without changing beacon placement.
- Corrected duplicate plugin initialization for the tested SP1900 manifest in the private session copy.

### Known limits

Some settings, specialist controls, plugin combinations and content formats remain incomplete. See the [beta 1 release](https://github.com/EFour4/ModernBVE/releases/tag/v1.14.1.4rs-beta.1).
