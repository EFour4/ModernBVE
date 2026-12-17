# ModernBVE v1.14.1.4rs beta 1

**Beta 1 refresh.** This release includes the new orange ModernBVE logo, a Windows x64 build and experimental builds for Apple Silicon Macs and Linux x86_64. If you downloaded the first Windows ZIP, download its updated checksum as well.

**macOS and Linux gameplay is untested.** The builds check startup with `--version`. Rendering, audio, gamepads and driving have not been verified on either platform. Windows ATS plugins are unavailable, so plugin-dependent cab displays, train protection and automatic driving may be missing.

ModernBVE is an independent project unaffiliated with the OpenBVE team. Expect bugs, parser edge cases and driver-specific rendering issues. Please [report problems to ModernBVE](https://github.com/EFour4/ModernBVE/issues/new/choose), separately from upstream OpenBVE.

### Install

Download the matching archive and its SHA-256 file. Verify the hash and extract the whole archive outside UserData. The GitHub source archives do not contain builds.

- **Windows x64** — extract the `win64.zip` archive to a writable folder and run `ModernBVE.exe`.
- **macOS Apple Silicon** — install `brew install sdl2 molten-vk` and extract `macos-arm64.zip`. The app is ad hoc signed and has not been notarized.
- **Linux x86_64** — extract `linux-x86_64.tar.gz`. Install SDL2 and a Vulkan 1.3 driver for Wayland or X11.

See [installation commands](https://github.com/EFour4/ModernBVE#experimental-macos-and-linux-ports) for macOS and Linux.

Bring your own route and train. Set `MODERNBVE_CONTENT` to the folder containing Railway and Train if the launcher cannot find your installation. ModernBVE reads installed add-ons without modifying them. The Windows x86 worker needs .NET Framework 4.8. Plugins receive temporary train copies and run with your permissions. Use trusted plugins only.

### Try in this build

- The classic launcher, route maps and profiles, 75–300% DPI scaling, localized HUD, cab timetables and wipers.
- Vulkan 1.3, DirectX 12 SM 6.6 and DirectX 11. Hardware ray queries include cutout shadows and one-bounce RTGI. Try `--backend dx11 --rt off` if you encounter a driver issue.
- Native 64-bit simulation with a 32-bit helper for compatible Win32 and managed ATS plugins.

### Validation and limits

Local tests on an RTX 5070 Ti included cab display comparisons at 18 km/h and separate active-plugin simulations covering 15/15 EAL2024 stops and 27/27 TMLDN stops with each tested SP1900. These community trains and routes are not bundled. The simulator still reports genuinely missing sounds.

This beta has no DLSS, FSR, NVIDIA Ray Reconstruction or frame generation. Some specialist controls, UI translations and add-on behaviors remain incomplete. Full-line simulations did not render every frame. Include F9 messages, F10 diagnostics and reproduction steps in reports. Remove personal paths and avoid uploading private content.
