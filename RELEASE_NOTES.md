# ModernBVE v1.14.1.4rs beta 1

**Windows x64 public pre-release.** ModernBVE is an independent project unaffiliated with the OpenBVE team. Expect bugs, parser edge cases and driver-specific rendering issues. Please [report problems to ModernBVE](https://github.com/EFour4/ModernBVE/issues/new/choose), separately from upstream OpenBVE.

### Install

Download `ModernBVE-v1.14.1.4rs-beta1-win64.zip` and its SHA-256 file. Verify the hash, extract the whole archive into a writable directory outside UserData and run `ModernBVE.exe`. The GitHub source archives do not contain the Windows build.

Bring your own route and train. Set `MODERNBVE_CONTENT` to the folder containing Railway and Train if the launcher cannot find your installation. ModernBVE reads installed add-ons without modifying them. The x86 worker needs .NET Framework 4.8. Plugins receive temporary train copies and run with your permissions. Use trusted plugins only.

### Try in this build

- The classic launcher, route maps and profiles, 75–300% DPI scaling, localized HUD, cab timetables and wipers.
- Vulkan 1.3, DirectX 12 SM 6.6 and DirectX 11. Hardware ray queries include cutout shadows and one-bounce RTGI. Try `--backend dx11 --rt off` if you encounter a driver issue.
- Native 64-bit simulation with a 32-bit helper for compatible Win32 and managed ATS plugins.

### Validation and limits

Local tests on an RTX 5070 Ti included cab display comparisons at 18 km/h and separate active-plugin simulations covering 15/15 EAL2024 stops and 27/27 TMLDN stops with each tested SP1900. These community trains and routes are not bundled. The simulator still reports genuinely missing sounds.

This beta has no DLSS, FSR, NVIDIA Ray Reconstruction or frame generation. Some specialist controls, UI translations and add-on behaviors remain incomplete. Full-line simulations did not render every frame. Include F9 messages, F10 diagnostics and reproduction steps in reports. Remove personal paths and avoid uploading private content.
