# ModernBVE v1.14.1.4rs beta 5

**Windows x64 prerelease** · [Download the portable ZIP](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.5/ModernBVE-v1.14.1.4rs-beta5-win64.zip) · [SHA-256 checksum](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.5/ModernBVE-v1.14.1.4rs-beta5-win64.zip.sha256)

> [!WARNING]
> **Public Beta Notice**
>
> Expect bugs, add-on edge cases and hardware differences. Report problems to [ModernBVE issues](https://github.com/EFour4/ModernBVE/issues). Please keep these reports off the upstream OpenBVE tracker.
>
> ModernBVE treats installed `LegacyContent` and `UserData` as strictly read-only. All caches, per-route compass preferences and lighting rules live outside your content tree. The ATS worker uses isolated temporary copies. Plugins run with your account permissions, so load only trusted plugins or use `--no-plugins`.

## Installing or upgrading

1. Download both files above. Compare the PowerShell hash below with the value in the checksum file.
2. Extract the whole ZIP into a fresh writable folder outside your route and train directories. **Keep the new executable, `assets\shaders-bin`, and the included x86 worker together.**
3. Run `ModernBVE.exe` and select your existing content. The worker requires .NET Framework 4.8. No routes, trains or proprietary ATS plugins are bundled.
4. Native rendering works offline. For supported DX12 upscaling and frame generation, see the [optional runtime installation guide](https://github.com/EFour4/ModernBVE/blob/v1.14.1.4rs-beta.5/README.md#experimental-dx12-reconstruction-and-frame-generation).
5. Starting with Beta 5, use **Check for updates** in the launcher sidebar (or enable **Automatically update ModernBVE** in Options) for SHA-256-verified in-place portable upgrades.

~~~powershell
Get-FileHash .\ModernBVE-v1.14.1.4rs-beta5-win64.zip -Algorithm SHA256
~~~

## What changed since Beta 4 Hotfix 1

- **Environmental realism (Stage E).** Added dynamic NOAA solar ephemeris with per-route departure compass heading (`Settings/route-environment.toml`), `Photorealistic` vs `BVE brightness + shadows` look styles, physical Rayleigh/Mie sky & clouds with sunset-tinted fog, tunnel daylight sky-cut, GPU luminance-histogram auto-exposure (protecting 3D cab displays), ~1.8 s smooth far-scenery fade-in, 7-stage weather with wet rail/sleeper/platform/window reflections, wiper-cleared 3D cab windscreen raindrops coupled to speed and cab sway, asymmetric twin-lamp Low/High beam headlights (`Shift+L` / `Shift+K`), auto-created `Settings/lighting-rules.toml`, and a dedicated localized **Environment & realism** Options page plus `env.*` CVars.
- **Offline shaders, driver PSO cache, ReBAR & derived asset cache (Stage F).** Bundled `44/44` precompiled static WGSL shaders (`assets/shaders-bin/` for SPIR-V, DXIL and SM 5.0 FXC), atomic native driver PSO caches (`ID3D12PipelineLibrary1` / `VkPipelineCache`), write-combine-safe ReBAR / DX12 `GPU_UPLOAD` linear buffer routing, and an out-of-tree LZ4+BLAKE3 derived meshlet, railway-safe LOD, and color-keyed mipmap cache (`default 4096 MiB` LRU quota, Options Page 4 cache controls, `cache.status` / `cache.clear`).
- **Faster loading, F3/F4 standby swaps & sharper textures.** Added instant `<1 ms` in-page station jumps, 1-slot VRAM-bounded standby GPU page swap for distant jumps and F3/F4 look-aways, parallel mip preparation (`2.62 s → 1.00 s` warm on `TMLDN 20144`), 3-tier `focus` texture priority (`52%` VRAM pool) keeping train exteriors, station DRMs, PIDS, and trackside buildings at full resolution, `5×` accelerated streaming, `Route.LoadingScreen` support, and cached DX11/DX12 material shaders eliminating streaming UI freezes.
- **Launcher, updater, controls, HUD & TFO audio.** Added verified GitHub self-updater, Input Device Plugin discovery, editable installation directories with native Explorer pickers, OpenBVE-compatible Package Management, independent native OS windows for **About** and clicked preview images, mouse-selectable launcher paths/descriptions, accurate `Event::StationStart` HUD stopping-zone bar timing, simultaneous Windows camera rotate + move keys, and spatial motor/run/loop/door audio for scripted TFO trains.

## Verification and limits

- All four workspace gates passed with **659 tests** (`0` failed, `0` ignored) and zero warnings, including DX11 SM 5.0 FXC, DX12 DXC SM 6.6 (validated), and Vulkan 1.3 tests covering solar ephemeris, physical sky/tunnel sky-cut, GPU auto-exposure, far fade-in, wiper clear mask, dual-beam headlights, wet reflections, lighting rules, ReBAR profiles, derived cache round-trips, and 5-tab 4-locale Options UI layout.
- All `108,503` test `LegacyContent` files were verified strictly read-only (`0` modified). On RTX 5070 Ti (`TMLDN 20144` / `SP1900 ver2022`), warm Vulkan PSO init dropped from `703.7 ms` to `14.1 ms` (`50×` faster) and warm mip prep dropped from `2.62 s` to `1.00 s` (`2,639/2,639` cache hits).
- Some XML instruments, input device driving callbacks, and non-Windows ports remain experimental. Press **F9** for load messages and **F10** for frame/cache/ReBAR diagnostics.

When reporting a problem, include the build, route, train, location, backend and GPU driver. Remove personal paths and endpoint tokens before sharing logs.

## Reference Codebase Attribution

ModernBVE is an independent project. The original [OpenBVE v1.14.1.4](https://github.com/leezer3/OpenBVE) C# source code is the primary specification for behavior, formats, physics and UI. ModernBVE also uses MIT-licensed components from `openbve-route-studio` and `bve-fidelity`. The archive includes all four project license files and dependency notices.

[Changes since Beta 4 Hotfix 1](https://github.com/EFour4/ModernBVE/compare/v1.14.1.4rs-beta.4.hotfix.1...v1.14.1.4rs-beta.5)
