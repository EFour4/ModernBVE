<p align="center">
  <img src="crates/openbve-app/branding/ModernBVE.png" alt="ModernBVE logo" width="176" height="176">
</p>

# ModernBVE

ModernBVE is an independent 64-bit Rust train simulator for OpenBVE routes and trains. It combines the classic launcher and a 120 Hz simulation with Vulkan 1.3, DirectX 12 or DirectX 11 on Windows. The OpenBVE project has no affiliation with ModernBVE.

> [!WARNING]
> **Public Beta Notice**
>
> ModernBVE v1.14.1.4rs beta 5 is beta software. Expect bugs, add-on edge cases and driver differences. Please report problems only to [ModernBVE issues](https://github.com/EFour4/ModernBVE/issues). Never file ModernBVE reports with upstream OpenBVE.
>
> ModernBVE treats installed `LegacyContent` and `UserData` as strictly read-only. Install it outside those folders. The x86 ATS worker uses isolated temporary train copies. Plugins still have your account permissions. Only run trusted plugins, or start with `--no-plugins`.

**Windows x64** · [Download Beta 5](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.5/ModernBVE-v1.14.1.4rs-beta5-win64.zip) · [SHA-256](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.5/ModernBVE-v1.14.1.4rs-beta5-win64.zip.sha256) · [Release notes](RELEASE_NOTES.md) · [Changelog](CHANGELOG.md)

## Report a problem

1. Copy the MBVE error code and any OS or driver error. Save `logs/crash-*.log` or copy `logs/latest.log` before relaunching.
2. Record the build, route, train, location, settings and steps. Check the same scene in OpenBVE 1.14.1.4 if possible.
3. Remove private details and attach the reviewed evidence to a [ModernBVE issue](https://github.com/EFour4/ModernBVE/issues/new/choose). See the [error code guide](docs/REPORTING_ISSUES.md).

## What changed in beta 5

- **Environmental realism.** Added dynamic NOAA solar ephemeris with per-route departure compass heading (`Settings/route-environment.toml`), `Photorealistic` vs `BVE brightness + shadows` look styles, physical Rayleigh/Mie sky & clouds with sunset-tinted fog, tunnel daylight sky-cut, GPU luminance-histogram auto-exposure (protecting 3D cab displays), ~1.8 s smooth far-scenery fade-in, 7-stage weather with wet rail/sleeper/platform/window reflections, wiper-cleared 3D cab windscreen raindrops, asymmetric twin-lamp Low/High beam headlights (`Shift+L` / `Shift+K`), auto-created `Settings/lighting-rules.toml`, and a dedicated localized **Environment & realism** Options page.
- **Shaders, ReBAR & out-of-tree derived asset cache.** Bundled `44/44` precompiled static WGSL shaders (`assets/shaders-bin/`), atomic native GPU PSO caches (`ID3D12PipelineLibrary1` / `VkPipelineCache`), write-combine-safe ReBAR / DX12 `GPU_UPLOAD` linear buffers (`--rebar auto|on|off`), and an LZ4+BLAKE3 derived meshlet, railway-safe LOD, and color-keyed mipmap cache outside `LegacyContent` (`default 4096 MiB` LRU quota, Options Page 4 cache controls).
- **Streaming, standby swaps & texture priority.** Added instant `<1 ms` in-page station jumps, VRAM-bounded 1-slot standby GPU page swaps for distant jumps and F3/F4 look-aways, parallel mip preparation, 3-tier `focus` texture priority (`52%` VRAM residency pool) keeping trains, DRMs, PIDS and trackside buildings sharp, `5×` accelerated streaming, `Route.LoadingScreen`, and cached DX11/DX12 material shaders.
- **Launcher, updater, controls, HUD & audio.** Added verified GitHub self-updater, Input Device Plugin discovery, editable installation directories with native Explorer pickers, OpenBVE-compatible Package Management, independent native OS windows for **About** and clicked preview images, mouse-selectable launcher paths/descriptions, `Event::StationStart` HUD stopping-zone bar parity, simultaneous Windows camera rotate + move keys, and spatial motor/run/loop/door audio for scripted TFO trains.

The [Beta 5 release](https://github.com/EFour4/ModernBVE/releases/tag/v1.14.1.4rs-beta.5) packages Windows x64. [Experimental macOS and Linux ports](#experimental-macos-and-linux-ports) have separate build instructions. Gameplay on those ports remains untested.

## Start driving on Windows

1. Download `ModernBVE-v1.14.1.4rs-beta5-win64.zip` and its `.sha256` file. Compare the checksum with `Get-FileHash .\ModernBVE-v1.14.1.4rs-beta5-win64.zip -Algorithm SHA256`. Extract the whole ZIP into a new writable folder outside your content tree. Keep the included worker and executable together when upgrading. Keep the DLLs, `worker` and `assets` beside `ModernBVE.exe`.
2. Use your own add-ons. ModernBVE looks for `Railway\Route`, `Railway\Object`, `Railway\Sound` and `Train` under `%APPDATA%\openBVE\LegacyContent`, then under `LegacyContent` beside the executable. To use another location, run the following in PowerShell from the extracted folder. Replace the example path with your existing content root.

   ```powershell
   $env:MODERNBVE_CONTENT = 'D:\Rail simulator\LegacyContent'
   .\ModernBVE.exe
   ```

3. Choose **Start new game**, browse to the route and select **Use default** or choose a train folder. Check the route map, gradient and encoding, then select **Start**. **Packages** shows the active folders. **Options** includes graphics, language and Windows DPI or a 75–300% scale override. Local preferences and controls live in `Settings\` beside the program.
4. Use **F9** for load messages, **F10** for diagnostics and **Esc** for the game menu. Check **Customize controls** for the current assignments. Save a screenshot and the track position if reporting a problem.

## Check for updates

In builds after Beta 4 Hotfix 1, choose **Check for updates** in the launcher sidebar. The launcher compares your version with [ModernBVE releases](https://github.com/EFour4/ModernBVE/releases), including public betas and hotfixes. On Windows x64 portable builds, choose **Download**, then **Install and restart**. Other installations can open the release page to download manually.

For automatic updates, open **Options** and enable **Automatically update ModernBVE** under **Updates** on the first page. This is off by default. The next launcher session checks GitHub in the background. A verified download installs when you exit normally. Turning the option off before exiting cancels automatic installation. If you quit before the download finishes, the next launch checks again.

The updater checks GitHub’s SHA-256 digests and the accompanying checksum file, then stages the ZIP in the application folder. These checks rely on the project’s GitHub account. Use a writable portable folder outside your content directories. Settings, logs and add-ons stay in place. If installation fails, close other copies and retry, or extract the full release into a fresh folder.

The original Hotfix 1 ZIP predates the updater. Its sidebar link opens GitHub for a manual upgrade.

## Driving shortcuts

The shipped keyboard profile uses **Z** to step a combined handle from emergency through the brake notches, neutral and into power. **Q** steps the other way. **A** moves one notch toward neutral. With separate handles, **Z/A** control power and **period/comma** apply and release the brake. F10 shows both the driver request and the effective notches after safety intervention.

Use **F1** for the cab, **F2** for the exterior, **F3** for the track camera and **F4** for fly-by. Right-click to capture the mouse for looking around, then right-click again to release it. Use **Ctrl+C** for the clock, **Ctrl+T** for the timetable, **Ctrl+X** for FPS and **Ctrl+J** for accelerated time when the driving mode and safety plugin permit it. **F8** cycles the map and profile, **F9** displays loading messages and **Ctrl+F10** displays ATS panel data.

On equipped trains, **Hold Brake** (**HLD** / **抑速檔**) sits between neutral and B1. It uses motor braking to limit downhill acceleration. You can also assign `HOLD_BRAKE` in Controls. **1** selects emergency on a combined handle.

| Default key | Action |
| --- | --- |
| Ctrl+F9 | Open the switch map. Click a movable point to change its route. Use the wheel to zoom and Esc to close. |
| Ctrl+Shift+semicolon / Ctrl+semicolon | Uncouple ahead of or behind the selected car in F2. Fixed couplers stay locked. |
| Plus (the equals key) | Operate the driver supervision device if fitted. |
| C | Operate steam cylinder cocks. With a BVE train, `--msts-engine <steam.eng>` reads the equipment setting from a text SIMISA engine. The train still uses BVE models, sounds and physics. |
| W | Toggle local microphone monitoring on routes with `Track.MicSound` sources. Monitoring starts off. Use headphones to avoid feedback. Audio stays local and is never saved. |
| Shift+L / Shift+K | Toggle train headlights (On/Off) and switch between asymmetric Low Beam and High Beam without conflicting with OpenBVE `K` (`BLOWERS`). |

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
- **Windows Beta 5** includes a [developer console and local MCP tools](docs/DEBUGGING_MCP.md) for inspecting pixels, lighting, caches, environment CVars and frame timings.
- Use `--require-hardware-gpu` to reject software adapters and `--gpu-validation` to request installed debug layers. Set `$env:OPENBVE_LOAD_LOG='1'` to echo F9 messages to stderr. Redact personal paths before sharing logs.

## Options

The first three pages cover display and controls, image quality and shadows, and package paths and input devices. The fourth page, **Modern graphics & RT**, covers the backend, adapter, memory budget, upscaling, lighting, shader/derived asset cache and debugging. The fifth page, **Environment & realism**, controls visual style, physical sky & clouds, solar season, tunnel sky-cut, auto-exposure, far scenery fade-in, 7-stage weather and headlight beams. English, Traditional Chinese (Hong Kong and Taiwan) and Japanese are supported.

- **Start new game** keeps the two Details panes visible. Select a file or train to preview it. Double-click a folder or press Enter to enter it. Use Backspace in the list to go up, Ctrl+L to edit a path, or the arrow beside a path to open folder history. Under Route → Settings choose a default signal pack for routes without custom models. The Train → Settings page can reverse the consist at spawn. Both pages have independent encoding previews.
- **Auto-detect** picks a preset on the first launch. Switch between Low, Medium, High, Ultra or Custom at any time. Overdrive also appears on hardware RT adapters with at least 12 GB of dedicated memory. Manual edits select Custom. Hover a field for its relative GPU, CPU and memory cost and when the change takes effect. Costs are estimates.
- **Esc → Options** pauses driving. Choose **Apply** or press **Ctrl+Enter** to save settings and control changes. Esc cancels the draft. Lighting, reconstruction, shadows, viewing distance, sound levels, HUD size and cab sway can change in the current drive. A change in viewing distance or memory budget can briefly bring back the loading screen. The train and its timetable stay in place. Change the backend, GPU and consist direction in the launcher.
- **Hardware support** determines which choices appear. The vendor bridge currently requires Windows DX12 and the optional runtime files. Native rendering is available on Vulkan and DX11. DX11 uses raster lighting.

- **Display** uses the monitor work area on a new windowed installation and the desktop resolution for borderless fullscreen. A saved window size takes precedence. Select Automatic for both dimensions to restore automatic sizing.
- **Quality** uses one `anisotropicFilteringLevel` in `[quality]`. The last valid value from 1 through 16 wins. Missing levels and the legacy zero value default to 16. The old maximum is removed when saving. The edge slider adjusts the automatic temporal mip bias. Cab glyphs keep the base level. The renderer uses the surfaces on nearby scenery, platforms and trains to choose which textures retain their full resolution. It also prioritizes route display artwork for nearby stops. Distant objects and alternate animation states can still use smaller mips to stay within budget. The automatic allowance targets 45% of the local memory budget, scaled down under system memory pressure, leaving headroom for two-page overlap and desktop applications. Explicit texture budgets are capped to leave headroom for geometry and acceleration structures.
- **Anti-aliasing** shows the classic sample control as off when DLAA, DLSS or FSR handles reconstruction. These modes use one raster sample per pixel. Switching back to native rendering restores the saved classic sample setting.
- **Lighting** offers Classic, Enhanced, hybrid ray tracing and path tracing. The legacy glow filter can preserve the original sheets, attenuate them automatically, or suppress them. Capsule fitting affects elongated emitters. Baked highlights in route photographs remain visible.
- **Scripted traffic** loads rolling stock from `Route.TfoXML` for scheduled stops and passing points. These trains use their assigned rails, exteriors, door animations and spatial motor, run, loop and door audio. Platform screen doors keep their route-authored timing. Only the player train starts an ATS worker.
- **Input devices** lists DLLs in `InputDevicePlugins`. Config runs the selected plugin in a separate x86 worker built with the full OpenBveApi distribution. Only configure plugins you trust. The checkbox saves the enabled list. Live driving callbacks for these device plugins are pending. RailDriver calibration opens the Windows controller panel.

## Graphics modes

Select **Options → Modern graphics, upscaling and RT → Lighting pipeline**. These switches are also available when launching a route.

| Mode | Command | Effect |
| --- | --- | --- |
| Classic | `--graphics classic` | Uses the route's ambient and directional colours, original day/night textures and four cascaded sun-shadow maps. Bypasses material inference, reflections and exposure. |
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

Select DX12 reconstruction and frame generation in **Modern graphics, upscaling and RT**. Quality modes render the scene at about two-thirds of the output width and height. DLAA and FSR native AA keep the original resolution. The HUD is composited at display resolution. Frame generation defaults to 2× and requires a compatible GPU and driver. The included temporal bridge supports model and quality presets, sharpness, Reflex and 3× or 4× DLSS generation on compatible RTX 50-series hardware with the optional vendor runtimes. Streamline checks the device limit. The current SDK leaves the legacy CNN family unavailable. Use the same vendor for both options, or pair generation with native rendering. Settings are stored as `upscaler` and `frameGeneration` under `[quality]` in `Settings/options.cfg`. An explicit reconstruction or generation switch overrides the saved pair.

For a log in the settings folder, enable `frameLog = true` under `[quality]` and `maximized = true` under `[display]`. F10 and `Settings/frames.csv` measure application frames. Additional generated frames do not advance train physics. The CSV records client pixels, frame intervals, track position, speed and scenery waits. The `vendor_presents` column reports DLSS-G's present count per frame, or zero when unavailable. Save a copy before starting another drive.

### Diagnosing a Windows driving session

Use <kbd>F10</kbd> to inspect CPU timings and, on DX12, GPU timings. Pass `--profile-log drive.csv` to record the desktop session in a file outside the content tree. The logger overwrites that file at session start. `interval_ms` measures the interval between redraw starts. CPU columns refer to `frame` and delayed GPU results refer to `gpu_frame`. Empty GPU fields mean no completed sample. Texture worker times are totals since the previous poll and overlap the direct queue. The TLAS column covers visible instance construction separately from background BLAS batches. GPU validation is opt-in with `--gpu-validation`. On DX12 the session log in `logs/` also records VRAM usage against the Windows local budget. If every pass slows down together, check it for `VRAM over budget` and the page swap entries.

For a repeatable scenery run, append `--start-position 990 --profile-run 7850 130 --capture-size 2560 1440 --profile-log drive.csv` to a route and train command. This holds a target velocity in km/h between two track positions in metres and exits at the second position. A lower end position runs in reverse. Use `--cab-offset 0.615` for the SP1900 ver2022 windscreen comparison. It moves the viewpoint forward in metres for this session.

On Windows, WASAPI reconnects automatically after an endpoint error. <kbd>F9</kbd> shows the current failure while retries continue. <kbd>Ctrl</kbd>+<kbd>M</kbd> toggles mute. For a hardware reload check, set `OPENBVE_WASAPI_STRESS=1` and run `cargo test -p openbve-app --bin ModernBVE workstation_wasapi_reload -- --nocapture` on a machine with a default audio endpoint.

## Experimental macOS and Linux ports

The following download commands use the [previous beta 2 archives](https://github.com/EFour4/ModernBVE/releases/tag/v1.14.1.4rs-beta.2). Download the matching archive and its `.sha256` file into one folder. Run the following commands there. Replace the example content path with your own folder containing `Railway` and `Train`.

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
sudo apt install libsdl2-dev libssl-dev pkg-config libvulkan1 fontconfig fonts-dejavu-core fonts-noto-cjk
bash scripts/package-linux.sh
tar -xzf "dist/ModernBVE-v1.14.1.4rs-beta5-linux-$(uname -m).tar.gz" -C dist
"./dist/ModernBVE-v1.14.1.4rs-beta5-linux-$(uname -m)/ModernBVE" --backend vulkan --rt off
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

## Architecture highlights in Beta 5 (Stages E & F)

- **Offline precompiled shaders & local driver PSO cache:** Static WGSL shaders and material variants are precompiled ahead of time (`assets/shaders-bin/` via `modernbve-shader-bake`, with automatic source-compile fallback via `--shader-from-source`), and native GPU driver pipelines are cached atomically under `%LOCALAPPDATA%\ModernBVE\cache\pso` (`ID3D12PipelineLibrary1` on DX12, `VkPipelineCache` on Vulkan 1.3). On RTX 5070 Ti (`TMLDN 20144` / `SP1900 ver2022`), Vulkan lighting PSO init drops from `703.7 ms` cold to `14.1 ms` warm (`17/17` hits), and DX12 stays at `50.7 ms` (`17/17` hits, `0.15 ms` material shader).
- **Out-of-tree read-only derived asset & LOD cache:** Derived 64-vertex / 126-triangle meshlets, bounding spheres/AABBs, safe edge-collapse LODs (with a Railway Geometry Protection Whitelist exempting 3D cab interiors, rails, signals, `<= 3 cm` catenary wires/poles, and `< 15 mm` coplanar station decals), and color-key-resolved RGBA8 mip chains are cached outside `LegacyContent` in LZ4-compressed, BLAKE3-verified `MBVEDRV1` containers with bounded LRU disk quota (`default 4096 MiB`), localized Options Page 4 cache controls, and `cache.status` / `cache.clear` commands (`TMLDN 20144` mip preparation `2.62 s -> 1.00 s` on DX12 and `2.39 s -> 1.00 s` on Vulkan with `2,639/2,639` warm hits).
- **Resizable BAR (ReBAR) & DX12 `GPU_UPLOAD` fast-path:** Supported GPUs (`> 4 GiB` VRAM on DX12 with `D3D12_FEATURE_D3D12_OPTIONS16`, `> 1 GiB` host-visible device-local heap on Vulkan 1.3) route linear GPU buffers through write-combine-safe ring buffers (`--rebar auto|on|off`) deducted from the active VRAM residency budget while keeping 2D texture arrays on hardware-tiled staging copies and falling back transparently on smaller-BAR systems.

## Reference Codebase Attribution

ModernBVE uses the original [OpenBVE v1.14.1.4](https://github.com/leezer3/OpenBVE) C# source code as its primary specification for behavior, file formats, physics and the user interface. Credit goes to Michelle Boucquemont, Anthony Bowden, Jens Rügenhagen, Christopher Lees (`leezer3`) and all [OpenBVE contributors](https://github.com/leezer3/OpenBVE). The portable build includes upstream UI resources and managed assemblies. See [LICENSE-OpenBVE-BSD](LICENSE-OpenBVE-BSD).

Pure Rust utilities adapted from `openbve-route-studio` retain the [Studio MIT license](LICENSE-Studio-MIT). Cab motion also draws on the MIT-licensed [`bve-fidelity` component](LICENSE-Fidelity-MIT). See [LICENSE](LICENSE) for ModernBVE and the bundled notices for third-party components. No community routes, trains or proprietary ATS plugins are included.
