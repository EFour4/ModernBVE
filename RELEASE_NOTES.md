# ModernBVE v1.14.1.4rs beta 4 Hotfix 1

**Windows x64 prerelease** · [Download the portable ZIP](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.4.hotfix.1/ModernBVE-v1.14.1.4rs-beta4-hotfix1-win64.zip) · [SHA-256 checksum](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.4.hotfix.1/ModernBVE-v1.14.1.4rs-beta4-hotfix1-win64.zip.sha256)

> [!WARNING]
> **Public Beta Notice**
>
> Expect bugs, add-on edge cases and hardware differences. Report problems to [ModernBVE issues](https://github.com/EFour4/ModernBVE/issues). Please keep these reports off the upstream OpenBVE tracker.
>
> ModernBVE treats installed `LegacyContent` and `UserData` as read-only. The ATS worker uses isolated temporary copies. Plugins run with your account permissions, so load only trusted plugins or use `--no-plugins`.

## Installing or upgrading

1. Download both files above. Compare the PowerShell hash below with the value in the checksum file.
2. Extract the whole ZIP into a fresh writable folder outside your route and train directories. **Keep the new executable and the included x86 worker together.** Older workers lack the new signal interface.
3. Run `ModernBVE.exe` and select your existing content. The worker requires .NET Framework 4.8. No routes, trains or proprietary ATS plugins are bundled.
4. Native rendering works offline. For supported DX12 upscaling and frame generation, see the [optional runtime installation guide](https://github.com/EFour4/ModernBVE/blob/v1.14.1.4rs-beta.4.hotfix.1/README.md#experimental-dx12-reconstruction-and-frame-generation).

~~~powershell
Get-FileHash .\ModernBVE-v1.14.1.4rs-beta4-hotfix1-win64.zip -Algorithm SHA256
~~~

## What changed since Beta 4

- **Cab and exterior views.** Restored animated cab includes from both XML panel filenames, car-specific interiors, bogies and couplers. Corrected train file priority, camera movement limits and the fallback for a missing exterior. Use **Copy details** or **Ctrl+C** in the launcher to identify your train.
- **Audio.** Corrected XML motor, running and ATS sound selection. Active sounds can continue through frame stalls of up to one second on Windows.
- **Driving.** Fixed scheduled station jumps, changes of ends and track-end events. Improved request stops, door reopening, startup modes and XML safety plugin loading.
- **Graphics.** Spread large shadow triangles across the GPU at the 512-pixel setting. When dedicated memory or the available local budget is 8 GiB or less, the renderer limits compute coverage to 1×. Edges may look less smooth. Output resolution, texture filtering and saved settings are preserved.

## Verification and limits

All 28 [runtime comparisons](https://github.com/EFour4/ModernBVE/blob/v1.14.1.4rs-beta.4.hotfix.1/docs/RUNTIME_AUDIT.md) passed, including the 20 that previously failed. In a short Lo Wu test at 1440p with DX12 Enhanced, 1500 m visibility, 512-pixel shadows, RT and plugins off, average FPS increased from 25.37 to 116.68 compared with the earlier post-Beta 4 build. This was measured on an RTX 5070 Ti using the 8 GiB policy. Performance on a physical RTX 3070 is still unverified.

Some XML instruments and plugins remain untested. Door obstructions are modeled per side. A train with only a 2D panel will still show a 2D cab. F9 shows missing assets and F10 shows frame timings.

When reporting a problem, include the build, route, train, location, backend and GPU driver. Remove personal paths and endpoint tokens before sharing logs.

## Reference Codebase Attribution

ModernBVE is an independent project. The original [OpenBVE v1.14.1.4](https://github.com/leezer3/OpenBVE) C# source code is the primary specification for behavior, formats, physics and UI. ModernBVE also uses MIT-licensed components from `openbve-route-studio` and `bve-fidelity`. The archive includes all four project license files and dependency notices.

[Changes since Beta 4](https://github.com/EFour4/ModernBVE/compare/v1.14.1.4rs-beta.4...v1.14.1.4rs-beta.4.hotfix.1)
