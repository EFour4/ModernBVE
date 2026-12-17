<img src="crates/openbve-app/branding/ModernBVE-128.png" alt="ModernBVE" width="96" align="right">

# ModernBVE · v1.14.1.4rs beta 1

ModernBVE is an independent, native 64-bit Rust re-implementation of OpenBVE for Windows. It is not affiliated with or endorsed by the OpenBVE project. Drive existing routes with the classic launcher, a 120 Hz simulation and a choice of Vulkan 1.3, DirectX 12 or DirectX 11.

> [!WARNING]
> **Public beta.** Expect bugs, parser edge cases and hardware or driver quirks. Please [report bugs and add-on compatibility problems here](https://github.com/EFour4/ModernBVE/issues/new/choose). Send ModernBVE reports to this project and keep them out of the upstream C# OpenBVE issue tracker.
>
> ModernBVE reads installed `UserData` and `LegacyContent` as read-only input. Keep the program, settings and captures outside those folders. ATS plugins run in a separate x86 process against temporary copies of the train. The process has your Windows account’s file permissions. Only run plugins you trust. Use `--no-plugins` to inspect an unfamiliar train.

[Download the Windows x64 beta](https://github.com/EFour4/ModernBVE/releases/tag/v1.14.1.4rs-beta.1) · [Release notes](RELEASE_NOTES.md) · [Changelog](CHANGELOG.md)

## Start driving

1. Download `ModernBVE-v1.14.1.4rs-beta1-win64.zip` and its `.sha256` file. Compare the checksum with `Get-FileHash .\ModernBVE-v1.14.1.4rs-beta1-win64.zip -Algorithm SHA256`. Extract the whole ZIP into a writable folder. Keep the DLLs, `worker` and `assets` beside `ModernBVE.exe`.
2. Use your own add-ons. ModernBVE looks for `Railway\Route`, `Railway\Object`, `Railway\Sound` and `Train` under `%APPDATA%\openBVE\LegacyContent`, then under `LegacyContent` beside the executable. To use another location, run the following in PowerShell from the extracted folder. Replace the example path with your existing content root.

   ```powershell
   $env:MODERNBVE_CONTENT = 'D:\Rail simulator\LegacyContent'
   .\ModernBVE.exe
   ```

3. Choose **Start new game**, browse to the route and select **Use default** or choose a train folder. Check the route map, gradient and encoding, then select **Start**. **Packages** shows the active folders. **Options** includes graphics, language and Windows DPI or a 75–300% scale override. Local preferences and controls live in `Settings\` beside the program.
4. Use **F9** for load messages, **F10** for diagnostics and **Esc** for the game menu. Check **Customize controls** for the current assignments. Save a screenshot and the track position if reporting a problem.

## System requirements

These are planning targets. Large routes, high resolutions and temporary train copies can need more memory and disk space.

| | Minimum | Recommended |
|---|---|---|
| OS | Windows 10 x64 | Windows 11 x64 |
| CPU | 4 cores | 6–8+ cores |
| Memory | 8 GB | 16 GB or more |
| Graphics | DirectX 11 feature level 11_0, 2 GB VRAM | Vulkan 1.3 or DX12 Ultimate with hardware ray tracing, 8–16 GB VRAM |
| Storage | SSD recommended | NVMe SSD |

Use a current GPU driver. DX11 supports feature levels 11_0 and 11_1. DX12 needs Shader Model 6.6. The ZIP includes the DXC compiler and validator. No Windows SDK, Rust installation or upstream source checkout is needed to play.

The simulator runs natively. This beta’s **x86 ATS worker uses .NET Framework 4.8** for both native Win32 plugins and managed OpenBveApi plugins. Plugin-specific dependencies may also be required. You can run without the worker using `--no-plugins`.

## Command line

Quote the complete route and train arguments, including paths with spaces. Supply both to bypass the launcher.

```powershell
.\ModernBVE.exe --version
.\ModernBVE.exe "/route=D:\Railway\Route\Local run.csv" "/train=D:\Train\Local set" --backend vulkan --rt auto
.\ModernBVE.exe --backend dx12 --rt on
.\ModernBVE.exe --backend dx11 --rt off --headless-frames 1 --dump-frame harbour.png
```

- Select `--backend vulkan|dx12|dx11` and `--rt auto|on|off`. Use `auto` for hardware detection. DX11 always uses raster lighting. The last example uses the built-in Harbour test scene.
- Use `--require-hardware-gpu` to reject software adapters and `--gpu-validation` to request installed debug layers. Set `$env:OPENBVE_LOAD_LOG='1'` to echo F9 messages to stderr. Redact personal paths before sharing logs.

## What the beta renders

- Native swapchains, 32-bit mesh indices, double-precision world positions and camera-relative rendering tested at 150 km. Meshlets and two-phase reverse-Z Hi-Z culling reduce work along the corridor. Background RoutePage preparation, BC texture streaming and paced acceleration-structure builds keep nearby scenery resident.
- On supported Vulkan and DX12 devices, inline RayQuery provides alpha-tested cutout shadows, ray-traced ambient occlusion, one-bounce diffuse global illumination (RTGI) and glossy reflections. SVGF denoises these signals. The deterministic raster path uses four shadow cascades, GTAO, screen-space reflections and tunnel probes.
- Sixteen-phase jittered temporal anti-aliasing and weighted blended order-independent transparency for glass. This beta has no DLSS 4, NVIDIA Ray Reconstruction, FSR 3 or DLSS/FSR frame generation.
- Classic formMain layout, XLIFF language packs including en-US, zh-HK, zh-TW and ja-JP, interface.cfg HUD skins, F3 timetable views, embedded timetables and [Windscreen] weather and wipers. Localization and add-on compatibility are still evolving.

## Build from source

Use Windows x64, stable Rust (2024 edition, MSVC), Visual Studio Build Tools with C++, x86 tools, MSBuild/Roslyn, .NET Framework 4.8 and a recent Windows SDK with DXC. From a common parent directory, prepare the read-only reference used by development builds and parity tests.

```powershell
git clone --depth 1 --branch 1.14.1.4 https://github.com/leezer3/OpenBVE.git reference/OpenBVE-master
git clone https://github.com/EFour4/ModernBVE.git
Set-Location ModernBVE
cargo build --release -p openbve-app
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\crates\openbve-plugin-host\worker\build.ps1 -Output target/release/worker -Api 'D:\OpenBVE\OpenBveApi.dll'
.\target\release\ModernBVE.exe
```

Use the full OpenBVE 1.14.1.4 API distribution with RouteManager2, TrainManager, LibRender2 and OpenTK beside the API. Omitting the entire `-Api` option builds a limited reference API for development. For the portable ZIP, run `powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-release.ps1 -Api 'D:\OpenBVE\OpenBveApi.dll'`. Packaging runs an offscreen DX12 smoke test.

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
```

## Credits and licenses

ModernBVE takes [OpenBVE v1.14.1.4](https://github.com/leezer3/OpenBVE/tree/1.14.1.4) as its primary C# specification for simulator behavior, file formats, physics and user interface. Credit goes to Michelle Boucquemont, Anthony Bowden, Jens Rügenhagen, Christopher Lees (`leezer3`) and all [OpenBVE contributors](https://github.com/leezer3/OpenBVE). The portable build includes upstream UI resources and managed assemblies. See [LICENSE-OpenBVE-BSD](LICENSE-OpenBVE-BSD).

Pure Rust utilities adapted from `openbve-route-studio` retain the [Studio MIT license](LICENSE-Studio-MIT). The motion conventions also reference the [Studio Fidelity module](LICENSE-Fidelity-MIT). See [LICENSE](LICENSE) for ModernBVE and the bundled notices for third-party components. No community routes, trains or proprietary ATS plugins are included.
