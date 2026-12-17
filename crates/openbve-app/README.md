# ModernBVE desktop

From the workspace root on Windows, build the simulator and the companion process for trains with `ats.cfg`.

```powershell
cargo build -p openbve-app
powershell.exe -NoProfile -ExecutionPolicy Bypass -File crates/openbve-plugin-host/worker/build.ps1 -Output target/debug
target/debug/ModernBVE.exe --backend dx12 --rt auto
```

Pass the installed route and train paths directly. With ATS enabled the desktop app creates a separate temporary copy of the train for each session. The worker receives that copy as both its train path and working directory. Relative plugin logs and edits are discarded on exit. Allow free space for one train folder. Symlinks and Windows reparse points in the train package are rejected to avoid linking back to installed content. The renderer and audio system continue reading the original assets. Save captures outside LegacyContent and the train package.

Run only trusted trains. The x86 child runs with the same filesystem permissions as the simulator. To use a separately installed worker, set `OPENBVE_PLUGIN_WORKER` to its path. See the [worker build and compatibility notes](../openbve-plugin-host/worker/README.md).

Without a route, train or capture argument, the desktop opens the classic launcher. The launcher writes options, controls, content indexes and the last game review to `Settings/` beside the executable. Route and train encoding overrides use the indexed `[routeEncodings]` and `[trainEncodings]` sections. Headless runs without content arguments use the bundled Harbour route and one-car train. Both slash options accept `=` or `:`. Backend choices are `dx11`, `dx12` and `vulkan`. Lighting accepts `auto`, `on`, `off` and `path`. On Windows DX12, use `--rt path --upscaler dlss-rr` or `--rt on --upscaler dlaa-rr` with the optional temporal runtime. Running with only `--rt <mode>` probes lighting and exits.

```powershell
target/debug/ModernBVE.exe "/route=D:\Railway\Route\Local run.csv" "/train:D:\Train\Local set" --backend vulkan --rt auto
target/debug/ModernBVE.exe --backend dx11 --headless-frames 45 --headless-hz 1
```

Desktop starts in manual mode with the service brake applied. Release with comma, then press Z. Ctrl+A toggles automatic driving. A manual handle command takes over from the AI.

Select a route or train to reveal its Details pane. Click its picture to enlarge it and click again to restore the description. Open Settings in that pane to change the encoding. On the Route default tab, the checkbox includes the suggested train name when the route supplies one.

At startup the HUD groups missing files, errors and warnings in magenta for ten seconds. Press F9 to review the initial load log after those messages disappear. Set `OPENBVE_LOAD_LOG=1` to also print the initial F9 entries to stderr, including in HUD previews. During boarding, the station name, arrival timing, stop offset and departure countdown use the current language pack. The countdown follows simulation time. Boarding completion stays visible for five seconds before fading.

| Action | Keyboard | XInput |
| --- | --- | --- |
| Power up / down | Z / A | D-pad up / down |
| Brake up / down | Period / comma | RB / LB |
| Emergency | Slash or 1 | B |
| Reverser forward / back | F / V | D-pad right / left |
| Cab / exterior / track | F1 / F2 / Ctrl+F3 | Y cycles |
| Left / right doors | F5 / F6 | Left / right stick click |
| Horn | Enter | X |
| ATS acknowledgement | Space | A |
| Other ATS keys | Insert, Delete, Home, End, Page Up, Page Down, 2 through 0 | |
| Cycle timetable / scroll | Ctrl+T or cab F3 / F4 or Shift+F4 | |
| Increase / decrease wiper speed | Y / Ctrl+Y | |
| AI / diagnostics | Ctrl+A / F10 | Start / Back |
| Game menu / route messages | Esc / F9 | |

Controls can capture a button, stick, trigger or D-pad on the first connected XInput controller. Joystick bindings for device 0 replace the gamepad defaults. Stick axes 0–3 correspond to LX, LY, RX and RY. Axes 4 and 5 are the left and right triggers.

For TML, DetailManager forwards one module's commands to the next as driver inputs. When its manifest repeats the same SelTrac DLL, the private session uses a single entry to prevent the plugin from processing its own brake requests. OS_Ats1 stays enabled. From Off, move the selector five detents with Delete to reach Auto, then press Space to request departure. The simulator leaves the installed train files untouched.

Headless mode drives automatically, advances physics at 120 Hz and renders each requested frame. The default output rate is 60 Hz. `--headless-hz` accepts 1 through 240 so tests can cover longer journeys with fewer GPU submissions. The second example covers 45 seconds and ends boarding at Harbour. Audio is mixed at 48 kHz in both modes. Only desktop mode opens WASAPI.

## Graphics and verification

Windows presents directly from renderer storage using a Vulkan 1.3 Win32 swapchain or DXGI flip discard. The scene uses the current client area in physical pixels and updates its projection on resize. The launcher and HUD follow per-monitor Windows DPI by default. Options → Display and controls → UI scale selects a fixed percentage instead. The scale fits the available window and is stored as `[display] uiScalePercent` in the local options.cfg. Only explicit headless runs and captures read pixels back. Use a release build for large routes.

- `--require-hardware-gpu` excludes software devices. Startup reports the selected model, driver, backend, validation state and ray-query support.
- `--gpu-validation` requests the installed Khronos or Direct3D debug layer. Check for `validation=true` in the startup log. DX12 requires native SM 6.6 and DXC in the Windows SDK, on PATH or at the file named by `DXC`. DX11 uses SM 5 raster lighting. Hardware ray queries require DXR 1.1 or Vulkan ray query support.
- `--dump-frame PATH.png` saves the last scene frame without the HUD. Without an explicit frame count it renders one frame. `--start-position` takes metres along the main track. `--no-plugins` skips train safety DLLs and makes their panel variables read zero.
- `OPENBVE_TEST_SWAPCHAINS=1` runs the hidden winit presentation and resize test on all three devices. `OPENBVE_GPU_VALIDATION=1` requires physical devices for the material readback tests and requests validation.

```powershell
target/debug/ModernBVE.exe "/route=D:\Railway\Route\Local run.csv" "/train=D:\Train\Local set" --backend vulkan --gpu-validation --require-hardware-gpu --start-position 1000 --no-plugins --headless-frames 2 --dump-frame target/station.png
```

The cab uses the train.dat eye position. It supports panel.animated timetable overrides and panel2.cfg instruments, embedded timetables, rain, snow and wipers. Route pages include rail models, ground, walls, dikes, poles, free objects and static sky textures. Routes without rail definitions use procedural track, platforms and signals. Interactive rendering prefetches overlapping pages in the direction of travel. The texture budget scales with adapter memory and keeps active cab textures at full resolution. The Windows DX12 backend polls transfer and ray-tracing fences before activating a prepared page. A worker failure latches emergency braking and reports the error. Headless runs fail on that error.

For a plugin-driven EAL or TML departure comparison, use `--preview hmi --capture-size 1920 1080 --dump-frame hmi.png` with the route and train. Each half uses the requested dimensions (default 640×360). The two snapshots use independent temporal history. The right snapshot waits for both consist and driver speedometer to reach 18 km/h. The log includes both speeds, plugin callback count and nonzero panel slots at each snapshot. Use `--cab-view -20 17 2.65` for an R-Train TGMT close-up (yaw, downward pitch in degrees, zoom).

The HMI preview checks the R-Train TGMT and TMS speed digits, target, authority, station and indicator selections against the panel and driver speed at each capture. For the TML SP1900 EMU ver2022, it checks both needles, target and dwell cells, TIMS speed and Auto, docking and platform door lamps. Try `--cab-view 0 21 1.35` for the SelTrac gauge or `--cab-view 39 21 2.1` for TIMS. These are snapshots with forced cab refresh and settled needles. Normal driving keeps the model's refresh intervals and damping.

To replay the 2022 consist separately, stage private copies of `TMLDN 20144.csv`, `TMLTFO2025`, `MTR TML SP1900 EMU ver2022` and the built `worker` directory in `target/phase6/ats-check`. Set `OPENBVE_LEGACY_TEST=1`, `OPENBVE_LEGACY_EXTENDED=1` and `OPENBVE_SP1900_2022=1` for `cargo test -p openbve-app --test legacy -- --nocapture`. This selects the 2022 train alone and writes `TUM2022-driving.csv` and `TML2022-telemetry.log` separately from the default fixtures.

### Desktop TML endurance test

Use a separate release installation with its own Settings folder. Enable `frameLog = true` under `[quality]` and set the viewing distance to 2000 m. In a fresh PowerShell session set `$env:MODERNBVE_TML_TRIAL = '1'` and `$env:OPENBVE_PAGE_PROFILE = '1'`. Launch TMLDN 20144 with the SP1900 ver2022 train, its ATS plugins and `--backend dx12 --rt on --require-hardware-gpu --upscaler native --frame-generation off --cab-view 0 -10 1`. The test operates the driver controls and doors, logs stops, beacons, page transitions and route announcements, and exits at Wu Kai Sha. Close that PowerShell session after the trial.

The trial accelerates station dwell. Values from 2 to 32 also accelerate travel beyond the opening section, subject to scenery availability. For a performance comparison, keep the same client resolution and separate normal-speed frames (`trial_rate = 1`) from accelerated frames and scenery holds (`waiting = 1`). Calculate FPS as 1000 times the frame count divided by the sum of `interval_ms`. Save `Settings/frames.csv` before launching another session.
