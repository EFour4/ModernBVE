<p align="center">
  <img src="crates/openbve-app/branding/ModernBVE.png" alt="ModernBVE logo" width="176" height="176">
</p>

# ModernBVE

ModernBVE is an independent, native 64-bit Rust re-implementation of OpenBVE. It is not affiliated with or endorsed by the OpenBVE project. Drive existing routes with the classic launcher, a 120 Hz simulation and a choice of Vulkan 1.3, DirectX 12 or DirectX 11 on Windows.

> [!IMPORTANT]
> **macOS and Linux are experimental. Gameplay is untested on both platforms.** The automated builds check packaging and the version command. Graphics, audio, controllers and route driving still need testing on real hardware. Windows ATS plugins are unavailable on both ports.

> [!WARNING]
> **Public beta.** Expect bugs, parser edge cases and hardware or driver quirks. Please [report bugs and add-on compatibility problems here](https://github.com/EFour4/ModernBVE/issues/new/choose). Send ModernBVE reports to this project and keep them out of the upstream C# OpenBVE issue tracker.
>
> ModernBVE reads installed `UserData` and `LegacyContent` as read-only input. Keep the program, settings and captures outside those folders. ATS plugins run in a separate x86 process against temporary copies of the train. The process has your Windows account’s file permissions. Only run plugins you trust. Use `--no-plugins` to inspect an unfamiliar train.

[Download beta 2](https://github.com/EFour4/ModernBVE/releases/tag/v1.14.1.4rs-beta.2) · [Release notes](RELEASE_NOTES.md) · [Changelog](CHANGELOG.md)

| Platform | Archive | Getting started |
|---|---|---|
| Windows x64 | [Windows ZIP](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.2/ModernBVE-v1.14.1.4rs-beta2-win64.zip) | [Start driving](#start-driving-on-windows) |
| macOS Apple Silicon | [macOS ZIP](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.2/ModernBVE-v1.14.1.4rs-beta2-macos-arm64.zip) | Experimental. Install SDL2 and MoltenVK first. |
| Linux x86_64 | [Linux tar.gz](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.2/ModernBVE-v1.14.1.4rs-beta2-linux-x86_64.tar.gz) | Experimental. Requires SDL2 and a Vulkan 1.3 driver. |

![Tuen Ma Line view from an SP1900 with path tracing and DLSS Ray Reconstruction](https://raw.githubusercontent.com/EFour4/ModernBVE/v1.14.1.4rs-beta.2/docs/beta2/viaduct.jpg)

*Beta 2 on the Tuen Ma Line, SP1900 ver2022. DX12, path tracing, DLSS Quality Ray Reconstruction and frame generation off. [More screenshots and fixes](RELEASE_NOTES.md). Community add-ons are separate downloads.*

## Start driving on Windows

1. Download `ModernBVE-v1.14.1.4rs-beta2-win64.zip` and its `.sha256` file. Compare the checksum with `Get-FileHash .\ModernBVE-v1.14.1.4rs-beta2-win64.zip -Algorithm SHA256`. Extract the whole ZIP into a writable folder. Keep the DLLs, `worker` and `assets` beside `ModernBVE.exe`.
2. Use your own add-ons. ModernBVE looks for `Railway\Route`, `Railway\Object`, `Railway\Sound` and `Train` under `%APPDATA%\openBVE\LegacyContent`, then under `LegacyContent` beside the executable. To use another location, run the following in PowerShell from the extracted folder. Replace the example path with your existing content root.

   ```powershell
   $env:MODERNBVE_CONTENT = 'D:\Rail simulator\LegacyContent'
   .\ModernBVE.exe
   ```

3. Choose **Start new game**, browse to the route and select **Use default** or choose a train folder. Check the route map, gradient and encoding, then select **Start**. **Packages** shows the active folders. **Options** includes graphics, language and Windows DPI or a 75–300% scale override. Local preferences and controls live in `Settings\` beside the program.
4. Use **F9** for load messages, **F10** for diagnostics and **Esc** for the game menu. Check **Customize controls** for the current assignments. Save a screenshot and the track position if reporting a problem.

## Driving shortcuts

The shipped keyboard profile uses **Z** to step a combined handle from emergency through the brake notches, neutral and into power. **Q** steps the other way. **A** moves one notch toward neutral. With separate handles, **Z/A** control power and **period/comma** apply and release the brake. F10 shows both the driver request and the effective notches after safety intervention.

Use **F1** for the cab, **F2** for the exterior, **F3** for the track camera and **F4** for fly-by. Right-click to capture the mouse for looking around, then right-click again to release it. Use **Ctrl+C** for the clock, **Ctrl+T** for the timetable, **Ctrl+X** for FPS and **Ctrl+J** for accelerated time when the driving mode and safety plugin permit it. **F8** cycles the map and profile, **F9** displays loading messages and **Ctrl+F10** displays ATS panel data.

On equipped trains, **HLD** sits between neutral and B1. It uses motor braking to limit downhill acceleration. You can also assign `HOLD_BRAKE` in Controls. **1** selects emergency on a combined handle.

| Default key | Action |
| --- | --- |
| Ctrl+F9 | Open the switch map. Click a movable point to change its route. Use the wheel to zoom and Esc to close. |
| Ctrl+Shift+semicolon / Ctrl+semicolon | Uncouple ahead of or behind the selected car in F2. Fixed couplers stay locked. |
| Plus (the equals key) | Operate the driver supervision device if fitted. |
| C | Operate steam cylinder cocks. With a BVE train, `--msts-engine <steam.eng>` reads the equipment setting from a text SIMISA engine. The train still uses BVE models, sounds and physics. |
| W | Toggle local microphone monitoring on routes with `Track.MicSound` sources. Monitoring starts off. Use headphones to avoid feedback. Audio stays local and is never saved. |

## Windows system requirements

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

- Select `--backend vulkan|dx12|dx11` and `--rt auto|on|off|path`. Use `auto` for hardware detection. DX11 always uses raster lighting. The last example uses the built-in Harbour test scene.
- Use `--require-hardware-gpu` to reject software adapters and `--gpu-validation` to request installed debug layers. Set `$env:OPENBVE_LOAD_LOG='1'` to echo F9 messages to stderr. Redact personal paths before sharing logs.

## Beta 3 graphics modes

Select **Options → Quality → Graphics mode** or supply one of these switches when launching a route.

| Mode | Command | Effect |
| --- | --- | --- |
| Classic | `--graphics classic` | Uses the route's ambient and directional colours, original day/night textures and cascaded sun shadows. Bypasses material inference, reflections and exposure. |
| Enhanced | `--graphics enhanced` | Raster shadows, contact shading, screen-space reflections, material highlights, local lights and exposure on all three backends. |
| Ray Traced | `--graphics ray-traced` | Adds hardware visibility and indirect and glossy rays on DX12 or Vulkan. Add `--rt path` for experimental multi-bounce lighting. |

Auto keeps existing `--rt` preferences and hardware fallback. Explicit Ray Traced mode requires ray-query support. Classic aims for the original lighting response and still uses ModernBVE's geometry, filtering and antialiasing.

The two modern modes infer surface finishes from texture names and authored material properties in memory. They use the route's rain and brightness events, a train-relative low beam and a clustered grid of visible fixtures. Local lights fade near the end of the viewing distance, with at least 400 m of grid coverage. Exposure and highlight compression feed SDR output. Material detection is approximate, especially for baked textures or unusual filenames. Use Classic if an add-on looks wrong. The simulation, ATS interface and content files are shared across modes.

## What the beta renders

- Native swapchains, 32-bit mesh indices, double-precision world positions and camera-relative rendering tested at 150 km. Meshlets and two-phase reverse-Z Hi-Z culling reduce work along the corridor. Background RoutePage preparation, BC texture streaming and paced acceleration-structure builds keep nearby scenery resident.
- On supported Vulkan and DX12 devices, inline RayQuery provides alpha-tested cutout shadows, ray-traced ambient occlusion, one-bounce diffuse global illumination (RTGI) and glossy reflections. SVGF denoises these signals. The deterministic raster path uses four shadow cascades, GTAO, screen-space reflections and tunnel probes.
- Experimental `--rt path` uses hardware ray queries on Vulkan or DX12. It keeps rasterized primary visibility, traces up to three diffuse segments with sunlight and emissive surfaces over the configured viewing distance (at least 400 m per segment), and uses a single glossy reflection ray. Bounce textures are coarse proxies. Expect higher GPU cost, especially indoors.
- Sixteen-phase jittered temporal anti-aliasing and weighted blended order-independent transparency for glass. Windows DX12 also supports optional reconstruction and frame generation.
- Classic formMain layout, XLIFF language packs including en-US, zh-HK, zh-TW and ja-JP, interface.cfg HUD skins, Ctrl+T timetable views, embedded timetables and [Windscreen] weather and wipers. Localization and add-on compatibility are still evolving.

### Experimental DX12 reconstruction and frame generation

Native rendering and path tracing work offline with frame generation off. **Windows ZIP users** can close the simulator, review the licenses in `temporal`, then run the optional installer from the extracted directory. It downloads hash-checked NVIDIA Streamline and AMD FidelityFX files from the vendors' GitHub repositories. No compiler is needed.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\install-temporal.ps1
.\ModernBVE.exe --backend dx12 --rt path --upscaler dlss-rr --frame-generation off
```

Choose `dlaa-rr` for native resolution or `dlss-rr` for DLSS Quality. Both require a supported NVIDIA RTX GPU and an interactive DX12 driving window. [Ray Reconstruction](https://github.com/NVIDIA-RTX/Streamline/blob/main/docs/ProgrammingGuideDLSS_RR.md) replaces the built-in lighting denoiser and TAA. It works with either `--rt on` or `--rt path`. To return to the ordinary renderer, select `--upscaler native --frame-generation off --rt auto`.

**Source builds** require MSVC x64 and the Windows SDK with DXC for the optional components. Review the [NVIDIA Streamline](https://github.com/NVIDIA-RTX/Streamline) and [AMD FidelityFX](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK) licenses. Run these commands at the repository root.

```powershell
cargo build --release -p openbve-app
.\scripts\fetch-temporal.ps1
.\scripts\build-temporal.ps1
.\target\release\ModernBVE.exe --backend dx12 --rt on --upscaler dlss4 --frame-generation dlss
```

The fetch script verifies pinned SHA-256 hashes. The build script puts the optional DLLs and notices in `temporal\` beside the executable. Keep that folder together. The options apply to interactive driving. Choose a route and train in the launcher or pass them on the command line.

| Option | Values |
| --- | --- |
| `--upscaler` | `native`, `dlss4` (also `dlss`, Quality preset K), `dlaa`, `dlss-rr`, `dlaa-rr`, `fsr3` (Quality), `fsr3-native` |
| `--ray-reconstruction` | `on` with native/DLAA or DLSS, or `off` |
| `--frame-generation` | `off`, `dlss`, `fsr3` |

Open **Options → Quality and shadows** to select DX12 reconstruction and frame generation when the optional DLLs are installed. Quality modes render the scene at about two-thirds of the output width and height. DLAA and FSR native AA keep the original resolution. The HUD is composited at display resolution. Frame generation requests one intermediate frame per rendered frame and requires a compatible GPU and driver. Use the same vendor for both options, or pair generation with native rendering. Settings are stored as `upscaler` and `frameGeneration` under `[quality]` in `Settings/options.cfg`. An explicit reconstruction or generation switch overrides the saved pair.

For performance measurements, enable `frameLog = true` under `[quality]` and `maximized = true` under `[display]`. F10 and `Settings/frames.csv` measure application frames. Additional generated frames do not advance train physics. The CSV records client pixels, frame intervals, track position, speed and scenery waits. The `vendor_presents` column reports DLSS-G's present count per frame, or zero when unavailable. Save a copy before starting another drive.

### Diagnosing a Windows driving session

Use <kbd>F10</kbd> to inspect CPU timings and, on DX12, GPU timings. Pass `--profile-log drive.csv` to record the desktop session in a file outside the content tree. The logger overwrites that file at session start. `interval_ms` measures the interval between redraw starts. CPU columns refer to `frame` and delayed GPU results refer to `gpu_frame`. Empty GPU fields mean no completed sample. Texture worker times are totals since the previous poll and overlap the direct queue. The TLAS column covers visible instance construction separately from background BLAS batches. GPU validation is opt-in with `--gpu-validation`.

For a repeatable scenery run, append `--start-position 990 --profile-run 7850 130 --capture-size 2560 1440 --profile-log drive.csv` to a route and train command. This holds a target velocity in km/h between two track positions in metres and exits at the second position. A lower end position runs in reverse. Use `--cab-offset 0.615` for the SP1900 ver2022 windscreen comparison. It moves the viewpoint forward in metres for this session.

On Windows, WASAPI reconnects automatically after an endpoint error. <kbd>F9</kbd> shows the current failure while retries continue. <kbd>Ctrl</kbd>+<kbd>M</kbd> toggles mute. For a hardware reload check, set `OPENBVE_WASAPI_STRESS=1` and run `cargo test -p openbve-app --bin ModernBVE workstation_wasapi_reload -- --nocapture` on a machine with a default audio endpoint.

## Experimental macOS and Linux ports

Download the matching archive and its `.sha256` file into one folder. Run the following commands there. Replace the example content path with your own folder containing `Railway` and `Train`.

**Apple Silicon Macs** require Homebrew. The app is ad hoc signed and has not been notarized by Apple. macOS may block downloaded apps. You can also build from source below.

```sh
brew install sdl2 molten-vk
shasum -a 256 -c ModernBVE-v1.14.1.4rs-beta2-macos-arm64.zip.sha256
ditto -x -k ModernBVE-v1.14.1.4rs-beta2-macos-arm64.zip .
MODERNBVE_CONTENT="$HOME/LegacyContent" ./ModernBVE.app/Contents/MacOS/ModernBVE --backend vulkan --rt off
```

**Linux x86_64** requires a Vulkan driver and a Wayland or X11 session. On Ubuntu, use the following commands.

```sh
sudo apt install libsdl2-2.0-0 libvulkan1 fontconfig fonts-dejavu-core fonts-noto-cjk
sha256sum -c ModernBVE-v1.14.1.4rs-beta2-linux-x86_64.tar.gz.sha256
tar -xzf ModernBVE-v1.14.1.4rs-beta2-linux-x86_64.tar.gz
MODERNBVE_CONTENT="$HOME/LegacyContent" ./ModernBVE-v1.14.1.4rs-beta2-linux-x86_64/ModernBVE --backend vulkan --rt off
```

### Build the experimental ports from source

Use a recent stable Rust toolchain, Python 3 and Git. Start in a directory with room for both repositories. These scripts read UI assets from the reference tree and stage a local build in `dist/`. Set `OPENBVE_REFERENCE` if the OpenBVE checkout is elsewhere.

```sh
git clone --depth 1 --branch 1.14.1.4 https://github.com/leezer3/OpenBVE.git reference/OpenBVE-master
git clone https://github.com/EFour4/ModernBVE.git
cd ModernBVE
export MODERNBVE_CONTENT="$HOME/LegacyContent"
```

**macOS** uses MoltenVK over Metal. Install Xcode Command Line Tools and Homebrew first. The package script builds for the current Mac, signs the bundle locally and attempts a headless Vulkan frame before archiving. The app still requires the Homebrew libraries. Run the binary from Terminal to inherit the content path.

```sh
brew install sdl2 molten-vk
bash scripts/package-macos.sh
./dist/ModernBVE.app/Contents/MacOS/ModernBVE --backend vulkan --rt off
```

**Linux** uses Vulkan 1.3 with Wayland or X11. Install your GPU's Vulkan driver. On Debian or Ubuntu, install the SDL2 development files, loader and fonts as follows.

```sh
sudo apt install libsdl2-dev libvulkan1 fontconfig fonts-dejavu-core fonts-noto-cjk
bash scripts/package-linux.sh
tar -xzf "dist/ModernBVE-v1.14.1.4rs-beta2-linux-$(uname -m).tar.gz" -C dist
"./dist/ModernBVE-v1.14.1.4rs-beta3-linux-$(uname -m)/ModernBVE" --backend vulkan --rt off
```

Both ports use SDL2 audio and gamepads. Start with a train that works without plugins. The Windows x86 worker, managed ATS plugins and DirectX backends are unavailable. A train that depends on a Windows plugin can lose its cab displays, train protection or automatic driving. Check F9 for warnings.

Settings live in `~/Library/Application Support/ModernBVE/Settings` on macOS and `$XDG_CONFIG_HOME/ModernBVE/Settings` on Linux (default `~/.config/ModernBVE/Settings`). To select a font, set `MODERNBVE_FONT` to an absolute TrueType file path. For bug reports include the OS, CPU architecture, GPU, driver or MoltenVK version, and whether you used Wayland or X11.

## Windows build from source

Use Windows x64, stable Rust (2024 edition, MSVC), Visual Studio Build Tools with C++, x86 tools, MSBuild/Roslyn, .NET Framework 4.8 and a recent Windows SDK with DXC. From a common parent directory, prepare the read-only reference used by development builds and parity tests.

```powershell
git clone --depth 1 --branch 1.14.1.4 https://github.com/leezer3/OpenBVE.git reference/OpenBVE-master
git clone https://github.com/EFour4/ModernBVE.git
Set-Location ModernBVE
cargo build --release -p openbve-app
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\crates\openbve-plugin-host\worker\build.ps1 -Output target/release/worker -Api 'D:\OpenBVE\OpenBveApi.dll'
.\target\release\ModernBVE.exe
```

Use the full OpenBVE 1.14.1.4 API distribution with RouteManager2, TrainManager, LibRender2 and OpenTK beside the API. Omitting the entire `-Api` option builds a limited reference API for development. For the portable ZIP, first run `scripts/fetch-temporal.ps1` to obtain the pinned DX12 SDK files. Then run `powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-release.ps1 -Api 'D:\OpenBVE\OpenBveApi.dll'`. Packaging runs an offscreen DX12 smoke test.

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
```

## Credits and licenses

ModernBVE takes [OpenBVE v1.14.1.4](https://github.com/leezer3/OpenBVE/tree/1.14.1.4) as its primary C# specification for simulator behavior, file formats, physics and user interface. Credit goes to Michelle Boucquemont, Anthony Bowden, Jens Rügenhagen, Christopher Lees (`leezer3`) and all [OpenBVE contributors](https://github.com/leezer3/OpenBVE). The portable build includes upstream UI resources and managed assemblies. See [LICENSE-OpenBVE-BSD](LICENSE-OpenBVE-BSD).

Pure Rust utilities adapted from `openbve-route-studio` retain the [Studio MIT license](LICENSE-Studio-MIT). The motion conventions also reference the [Studio Fidelity module](LICENSE-Fidelity-MIT). See [LICENSE](LICENSE) for ModernBVE and the bundled notices for third-party components. No community routes, trains or proprietary ATS plugins are included.
