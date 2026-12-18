# ModernBVE v1.14.1.4rs beta 3

> [!WARNING]
> **Public Beta Notice**
>
> This is beta software. Expect bugs and edge cases, especially with older add-ons and different graphics drivers. Report issues only to [EFour4/ModernBVE](https://github.com/EFour4/ModernBVE/issues), never to upstream OpenBVE.
>
> ModernBVE accesses installed `LegacyContent` and `UserData` strictly read-only. The separate x86 ATS worker runs plugins against isolated temporary train copies. Plugins have your account permissions. Use trusted plugins or pass `--no-plugins`.

## Install on Windows x64

1. Download `ModernBVE-v1.14.1.4rs-beta3-win64.zip` and the matching `.sha256` file. Compare the published checksum with the output of the PowerShell command below.
2. Extract the entire archive into a writable folder outside your content folders. Start `ModernBVE.exe` and select your own route and train. Keep the DLLs, `assets`, `worker` and `temporal` together.
3. The ATS worker requires .NET Framework 4.8. Native rendering works offline with the included DXC files. The optional `install-temporal.ps1` downloads verified vendor runtimes for DX12 reconstruction and frame generation. See the [graphics guide](https://github.com/EFour4/ModernBVE/blob/v1.14.1.4rs-beta.3/README.md#experimental-dx12-reconstruction-and-frame-generation).

```powershell
Get-FileHash .\ModernBVE-v1.14.1.4rs-beta3-win64.zip -Algorithm SHA256
```

## What to try

### Follow the light through a tunnel

Choose **Classic**, **Enhanced** or **Ray Traced** in the Quality settings. Classic keeps the route’s authored colours and adds four cascaded sun-shadow maps. Enhanced adds local lighting, contact shading and screen-space reflections. Ray Traced uses hardware ray queries on supported DX12 and Vulkan GPUs. DX11 supports the two raster modes.

- Enhanced and Ray Traced use clustered lights. Tests in a 250 m tunnel measured illumination under both rows of lamps out to 200 m.
- Sun rays now continue through transparent texels. Tests cover 48 overlapping cutout layers. Geometric normal bias reduces stripes on close overlays, and two-sided `AddFace2` roofs and barriers cast in either direction. A 150 m reserve keeps shadow casters active across scenery page changes.
- DX12 keeps two frames in flight and increases prefetch with train speed. **F10** shows CPU and DX12 GPU timings. Use `--profile-log drive.csv` to record the passes.

### Read the cab displays and listen at the platform

- Uncompressed RGBA8 mip 0 keeps HMI and TMS text sharp. Paired day/night CSV and B3D textures retain baked luminance. Animated dynamic route maps (DRM) update with train state. `.SigF` and built-in compatibility signals show the current section aspect.
- `Track.Sta` and `Station.xml` announcements follow boarding and the scheduled departure countdown, including initial departures and station jumps. Scalar XML departure clips keep their own slot. World-space `Track.Doppler` emitters and animated speakers play alongside 120 Hz ATS sounds, including one-tick triggers.
- Shared-mode WASAPI converts sample rates for external USB DACs, primes the output buffer and retries after device errors. **F9** reports endpoint failures. Reload tests covered simulated device rates from 44.1 to 384 kHz and 25 cycles on the default Windows endpoint.

### Drive with the classic controls

The **F1** cab follows `DriverBody` motion and `Track.Accuracy` sway. The classic four-column `formMain` Controls editor covers all 114 default keyboard assignments. Try **Ctrl+F9** for the switch map, **Ctrl+Shift+semicolon** or **Ctrl+semicolon** for uncoupling, **+** for driver supervision, **C** for cylinder cocks and **W** for local mic monitoring. Equipment and route support vary. On equipped combined handles, Hold Brake (**HLD** / **抑速檔**) sits between neutral and B1. The launcher includes **About** and **Report Problem**.

## Verification and known limits

All 518 workspace tests passed on Windows. The F1 mixer produced nonzero departure audio at Tuen Mun, Siu Hong, Lo Wu and Sheung Shui. Routes must supply the announcement clips. The shadow checks covered DX12, Vulkan and DX11 WARP. Some add-ons can still show shadow shimmer or missing source textures.

In a 2560 × 1440 DX12 run on an RTX 5070 Ti from Wu Kai Sha to Tai Shui Hang, Classic averaged 92.2 FPS, Enhanced 81.7 and Ray Traced 79.3. Compared with the earlier beta 3 build `366bf75`, Classic fell from 113.5 FPS after enabling cascaded shadows and Ray Traced fell from 80.7. Maximum frame times improved in all three modes. These figures describe one route, GPU and viewing distance of 600 m.

For a [bug report](https://github.com/EFour4/ModernBVE/issues), include the backend, GPU and driver, route and train versions, track position, F9 messages and F10 readings. Remove private paths.

## Planned Roadmap (Beta 4+)

- Precompile shaders offline and cache pipeline state objects (PSOs) locally for the active GPU driver.
- Cache derived assets and levels of detail (LODs) outside the content tree, keeping the originals read-only.
- Use Resizable BAR (ReBAR) and DX12 `GPU_UPLOAD` buffers on supported systems to reduce transfer overhead.

## Reference Codebase Attribution

ModernBVE is an independent project. The original [OpenBVE v1.14.1.4](https://github.com/leezer3/OpenBVE) C# source code is the primary specification for behavior, formats, physics and UI. ModernBVE also uses MIT-licensed components from `openbve-route-studio` and `bve-fidelity`. The archive includes all four project license files and dependency notices.

[Changes since beta 2](https://github.com/EFour4/ModernBVE/compare/v1.14.1.4rs-beta.2...v1.14.1.4rs-beta.3)
