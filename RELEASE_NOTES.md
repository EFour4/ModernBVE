# ModernBVE v1.14.1.4rs beta 2

Beta 2 adds experimental **multi-bounce path tracing** on Vulkan and DX12, **NVIDIA Ray Reconstruction** on Windows DX12 and route announcements. It also fixes the launcher’s folder navigation and the speedometer needle dropping when scenery changes.

![Tuen Ma Line viaduct from the SP1900 ver2022](https://raw.githubusercontent.com/EFour4/ModernBVE/v1.14.1.4rs-beta.2/docs/beta2/viaduct.jpg)

*Captured in ModernBVE on TMLDN 20144 with SP1900 ver2022. DX12, 2,000 m viewing distance, path tracing, DLSS Quality Ray Reconstruction, 2560 × 1369 output and frame generation off. Community routes and trains are separate downloads.*

## Try the new graphics modes

- Choose **Path** under Ray Tracing on a supported Vulkan or DX12 GPU. The renderer rasterizes primary surfaces, then traces up to three diffuse segments with direct sunlight, emissive surfaces and a separate glossy ray. This costs more than standard RT. Use **Auto** to restore the default.
- On Windows, native rendering works offline. To enable the optional DX12 features, close the simulator, review the notices in `temporal` and run the following in the extracted folder. The installer downloads NVIDIA and AMD components from their GitHub repositories and verifies their SHA-256 hashes.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\install-temporal.ps1
.\ModernBVE.exe --backend dx12 --rt path --upscaler dlss-rr --frame-generation off
```

Choose **dlaa-rr** for native-resolution reconstruction on supported RTX cards. **dlss-rr** uses DLSS Quality. Other choices include DLSS 4, DLAA, FSR 3 Quality and FSR native AA. DLSS or FSR frame generation is optional and depends on driver and hardware support. **F10** shows the selected mode. See the [graphics guide](https://github.com/EFour4/ModernBVE/blob/v1.14.1.4rs-beta.2/README.md#experimental-dx12-reconstruction-and-frame-generation).

![Tunnel lights and supports visible in the enclosed section outside Tuen Mun](https://raw.githubusercontent.com/EFour4/ModernBVE/v1.14.1.4rs-beta.2/docs/beta2/tunnel.jpg)

*Enclosed tracks now retain the route’s ambient lighting, including lamps painted into the scenery.*

## Fixes since beta 1

- **Route and train selection** — type or paste a path, press Enter to navigate, or Esc to cancel. Move up beyond the default folders, switch drives and keep separate route and train locations.
- **Launcher** — removed black corners from the rounded logo, rounded buttons and corrected click positions in the scaled display menu.
- **Cab instruments** — kept speed and target needle animation state across scenery page changes to prevent sudden drops.
- **Sound** — restored supported track-triggered announcements. Jumping to another location resets the cues.
- **Scenery** — adjusted background prefetch, texture residency and DX12 ray tracing preparation to train movement. This reduces late scenery loads during fast travel.

![F10 showing DX12 Path, DLSS Ray Reconstruction, frame generation off and active ATS](https://raw.githubusercontent.com/EFour4/ModernBVE/v1.14.1.4rs-beta.2/docs/beta2/diagnostics.jpg)

*F10 during accelerated driving. The displayed FPS is an instantaneous reading.*

**Frame generation tip** — keep the game window in focus. In a separate RTX 5070 Ti test with DLSS-G on, NVIDIA reported 240 presentations for 120 rendered frames in the foreground and only 120 in the background. The extra presentations do not advance train physics.

## Install and test

Download the archive for your system and verify its matching SHA-256 file. Extract into a writable directory outside your content folders. Bring your own routes and trains.

- **Windows x64** — run `ModernBVE.exe`. The x86 ATS worker needs .NET Framework 4.8. Plugins run against temporary copies with your account permissions. Only load trusted plugins.
- **macOS Apple Silicon** — install SDL2 and MoltenVK. The app is ad hoc signed and has not been notarized.
- **Linux x86_64** — install SDL2 and a Vulkan 1.3 driver. Both Unix ports are experimental, with gameplay untested and no Windows ATS worker.

All 418 local workspace tests passed. A short RTX 5070 Ti run covered Tuen Mun through Siu Hong and beyond, including the announcement at 2,200 m. It logged zero scenery waits across 7,286 frames. The 4,948 moving frames at normal simulation speed and full window size had a median interval of 17.68 ms and a 99th percentile of 31.84 ms. This was a functional test during other verification work. Frame rates vary, and thin wires can still soften in motion.

[Compare the changes with beta 1](https://github.com/EFour4/ModernBVE/compare/v1.14.1.4rs-beta.1...v1.14.1.4rs-beta.2) · [Report a problem](https://github.com/EFour4/ModernBVE/issues/new/choose). Please include F9 messages, F10 diagnostics and the track position. Remove private paths. ModernBVE is an independent project.
