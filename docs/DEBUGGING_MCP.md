# ModernBVE developer console and local MCP

The Windows Beta 4 ZIP includes both ModernBVE.exe and modernbve-mcp.exe. The simulator and the stdio adapter are two separate executables. A client can discover tools before the train loads. Calls that need the simulation are serviced in a driving session.

## Start a session

From the extracted Windows folder, run `.\ModernBVE.exe --console --mcp-bridge`. Point your MCP client at the adjacent `modernbve-mcp.exe`. Keep the local endpoint token private.

For a source build, run the following from the workspace root on Windows. For real ATS trains, use the same worker and managed assemblies as a normal development launch.

~~~powershell
cargo build --release -p openbve-app -p openbve-mcp
.\target\release\ModernBVE.exe --console --mcp-bridge
~~~

Choose a route and train. For an unattended demo with no content or window, run this instead.

~~~powershell
.\target\release\ModernBVE.exe --backend dx12 --rt off --mcp-bridge --console --debug-hold --capture-size 1280 720
~~~

`--debug-hold` warms up one frame by default or the number given by `--headless-frames`, then waits paused. Use `step 1`, `pause` to toggle continuous running, or `quit` to end the hold. A normal finite headless run exits at its frame count. Hardware timings in readback runs include diagnostic overhead.

## Connect Codex

Add a project entry to the local `.codex/config.toml` in a trusted checkout. Use the absolute path of the packaged or locally built adapter. This configuration is intentionally ignored by Git. See the [Codex MCP configuration guide](https://developers.openai.com/codex/mcp/).

~~~toml
[mcp_servers.modernbve]
command = 'C:\path to checkout\target\release\modernbve-mcp.exe'
tool_timeout_sec = 70
~~~

Start a fresh Codex session to load the server. An optional single argument to the adapter overrides the path to the endpoint file when the binaries live in different directories. No token belongs in Codex configuration. The adapter reads the endpoint on every call, including after simulator restarts.

The simulator opens an ephemeral IPv4 loopback port only with `--mcp-bridge` or the saved **Debug logging** preference at startup. The latter reads `[verbosity]` with `debugLog = true` or `Debug logging = true`. Restart after changing that preference. Keep the installation directory private. A process that can read `logs/mcp-endpoint.json` can inspect paths, move the train, change rendering and save new PNG files. The endpoint has a random per-process token. Normal shutdown removes its own file. Use one debugging process per installation. Never publish the endpoint, raw logs or private route captures without reviewing them.

The adapter speaks newline-delimited JSON-RPC 2.0 over stdio. It negotiates the [MCP initialization protocol](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle), answers ping and supports [tool discovery and calls](https://modelcontextprotocol.io/specification/2025-11-25/server/tools). Only a fixed set of engine operations reaches the simulation thread. Commands cannot run a system shell.

| Tool | Arguments | Result |
| --- | --- | --- |
| `get_engine_state` | none | Route, train, track metres, ticks, pose, resolution, DPI, adapter, rendering mode, effective raster sample count (`coverage_samples`), route clock (`time_seconds`), active page services (`traffic` with rail, position, speed, car count and door fractions), vendor features, CVars, FPS and CPU/GPU pass arrays with frame IDs |
| `tail_logs` | Optional `filter` and `count` from 1 to 2048 | Matching JSON lines from latest.log in chronological order, plus F9, audio and ATS diagnostics |
| `capture_aov` | Optional `aov` and `path` | New PNG path, AOV, dimensions, processing stage and reconstruction flag |
| `inspect_pixel` | Integer `x`, `y` in physical pixels from top left | Visible draw and nearest translucent layer, source mesh, material and GPU flags, textures, residency, world hit and up to six closest active lights |
| `inspect_lights_near` | `m` along the track, optional `radius` in metres, default 30 | All current clustered emitters inside a sphere about that track point, with mesh, world bounds, axis, radius and RGB intensity |
| `exec_command` | String `command` | The same operations as the terminal |

## Controls and logs

`--console` or `OPENBVE_CONSOLE=1` reads one command per stdin line and streams JSON records on stderr alongside existing native diagnostics. In the driving window, press **Backquote** or **F12**. **Ctrl+F12** provides the previous CPU-mode action if free. Type a command and press Enter. Tab cycles channels, Page Up, Page Down and the wheel scroll, End returns to the latest messages, and Escape closes the terminal. Opening it releases held controls. Use `pause` to stop the simulation.

The UTF-8 JSON Lines files are `logs/modernbve-YYYYMMDD-HHMMSS.log` and `logs/latest.log` beside the executable. Times are UTC. `--log-file <path>` adds a destination in an existing directory. `--log-level trace|debug|info|warn|error` overrides the default info level or debug when enabled in settings. Debug records include per-image residency. Trace adds per-frame time. On DX12, the five-second render statistics include a `vram` object with local usage and budget, shared usage and engine-owned allocations in MiB. Slow-frame warnings append the same summary. The `rhi` channel reports when usage exceeds or returns within the local budget and records peak and released memory at each page swap. F10 and `--profile-log` remain available. CPU and delayed DX12 GPU samples can refer to different frames.

| Command | Effect |
| --- | --- |
| `help`, `status`, `where`, `fps` | Show supported commands, current state, position and frame rate |
| `filter all` | Choose all, render, rhi, texture, light, sim, ats or audio |
| `jump Harbour`, `jump 999.5` | Use a station name or a track coordinate in metres. A coordinate seek preserves simulation time |
| `pause`, `step 120` | Toggle pause or execute 1 to 1200 fixed ticks and stay paused |
| `view cab`, `view saloon`, `view stickers`, `view 12 -6 1` | Switch camera or set cab yaw, downward pitch in degrees and zoom |
| `view world x y z yaw pitch` | Replay a world-space eye position in metres at 45° vertical FOV. Yaw turns from +Z toward +X and positive pitch looks down, both in degrees. The exterior camera then follows the current car. |
| `dump_frame [aov] [path]` | Save a new PNG, by default a uniquely named final view under logs. Paths with spaces take the remainder of the line |
| `r.anisotropy 1..16` | Override static hardware filtering with bounded explicit major-axis taps for comparison |
| `r.mip_bias -2..2`, `r.force_mip0 on|off` | Adjust the world mip bias or use resident level zero. With temporal AA the bias includes `log2(render width / output width) − 0.5`. Cab glyphs stay at base level |
| `r.scenery_bc7 on|off` | Reload with a BC7 mode-6 encode/decode experiment for unpinned images. GPU arrays remain RGBA8 |
| `r.taa on|off` | Toggle internal TAA and projection jitter. Vendor reconstruction remains separate |
| `light.mode classic|enhanced|rt|pt` | Rebuild the lighting graph and page. Hardware ray queries are required for rt and pt. Ray Reconstruction requires an inline mode |
| `light.legacy_glow_fix on|off` | Compare translucent glow sheets using additive emission with the surface behind them supplying the lighting normal |
| `light.capsule_fit on|off` | Compare nearest-point lighting along the longest fixture axis with a central point emitter |
| `debug.aov final|albedo|normal|roughness|mip|clusters|gi` | Change the live scene view. One-shot captures also accept these names |

Overrides last for the driving session. Page and pipeline rebuilds, synchronous readbacks and PNG encoding can pause rendering. Avoid them during timing runs. AOVs exclude the HUD. The final desktop capture uses vendor output when active. The other views are internal resolution. Mip colors run from green at zero to red at six. This is a gradient-based estimate, independent of the first source level retained by the array allocator. Cluster colors count in-range fixtures in red and accumulate distance weights in green. GI displays the indirect sample or raster probes, which may be black on scenes without probes. Classic has no clustered fixtures. A sky miss or generated geometry may have no source file.

## Hardware policy and first-frame checks

Use `--simulate-hw-profile ID` to exercise policy on one development machine. The profiles cover
`intel_uhd_2g`, `rx580_4g`, `rx5700xt_8g`, `rx6700xt_12g`, `rx7900xtx_24g`, `rx9070xt_16g`,
`gtx1060_6g`, `rtx2060_6g`, `rtx3070_8g`, `rtx4070_12g` and `rtx5070ti_16g`. A profile models an installed SDK. Physical device limits still apply when rendering. Use a separate copy of the executable and Settings for experiments.

The RHI log prints local budget and dedicated memory in bytes, system memory, wave bounds, capabilities, worker count and residency target. The target is 45% of the local budget, subject to RAM limits. Textures can use ten elevenths of that allowance. The remainder is planning headroom for geometry, acceleration structures, two-page overlap and other desktop applications. It is not a driver allocation quota. A zero BAR size means unknown. DX12 uses ordinary upload heaps, and Vulkan steers uploads to coherent system memory when the local window is small. Architecture labels are inferred from device names. API support, driver and installed DLLs determine usable features.

The classic bindings use **F3** for the track camera and **Ctrl+T** for the timetable. In a paused console or MCP session use `timetable`, then `jump_frame STATION path.png`. The latter performs a jump and queues a track-camera capture in the same command. The response contains the draw count, timetable flag and the G-buffer distance along the view axis at half width and two thirds height. The saved PNG precedes HUD composition. Inspect it as well as the numbers. An authored wall can sit between the track camera and the platform.

The `jump` integration test always checks the bundled scene. Set the four environment variables `MBVE_TML_ROUTE`, `MBVE_TML_TRAIN`, `MBVE_EAL_ROUTE`, `MBVE_EAL_TRAIN` to local TMLDN 20144 and East Rail 2024 southbound paths to check Tsuen Wan West and Fanling too. Run `cargo test --release -p openbve-app --test jump`.

## Checking the launcher and live settings

Use `--preview options4 --dump-frame options.png` to capture the modern graphics page. For an isolated preview set `MODERNBVE_PREVIEW_LANGUAGE=zh-TW` and `MODERNBVE_PREVIEW_AUTO=1` to apply the hardware preset to the preview. With a route and train supplied, `--preview start-settings`, `start-history` and `start-signals` demonstrate the two browser panes using Big5, KCR and Reverse Consist. These captures can show personal paths.

For a live drive, query `get_engine_state` before opening **Esc → Options** and again after **Apply**. Compare `physical`, `render`, `upscaler`, `temporal_profile`, `ray_reconstruction`, `frame_generation`, `multiplier`, `viewing_distance`, `budget_mib` and `cvars`. A configured multiplier alone cannot establish the number of frames presented. Check the render log for “Applied live” and hardware adjustments. Use the launcher for backend, adapter and consist direction.

The optional DX12 presentation test uses a demo route and an isolated copy of the release unit-test executable. Build it with `cargo test --release -p openbve-app --bin ModernBVE --no-run`. Put that test executable beside the normal runtime DLLs, assets and optional `temporal` folder. Run just `--exact desktop::smoke::simulator_presents_without_cpu_pixels --nocapture` with `OPENBVE_TEST_SWAPCHAINS=1`, `MODERNBVE_TEST_UPSCALER=native`, `MODERNBVE_TEST_RT=off` and `MODERNBVE_TEST_LIVE=1`. Set `MODERNBVE_TEST_CAPTURE=1` for PNGs under the workspace’s `target/runtime`. The test skips unsupported vendor modes, changes controls in the paused form and verifies camera position, simulation ticks and renderer state. The hidden window exercises session creation, resizing and presentation without measuring interpolated frame rates.
