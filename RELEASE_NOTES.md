# ModernBVE v1.14.1.4rs beta 4

**Windows x64 prerelease** · [Download the portable ZIP](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.4/ModernBVE-v1.14.1.4rs-beta4-win64.zip) · [SHA-256 checksum](https://github.com/EFour4/ModernBVE/releases/download/v1.14.1.4rs-beta.4/ModernBVE-v1.14.1.4rs-beta4-win64.zip.sha256)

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
4. Native rendering works offline. For supported DX12 upscaling and frame generation, see the [optional runtime installation guide](https://github.com/EFour4/ModernBVE/blob/v1.14.1.4rs-beta.4/README.md#experimental-dx12-reconstruction-and-frame-generation).

~~~powershell
Get-FileHash .\ModernBVE-v1.14.1.4rs-beta4-win64.zip -Algorithm SHA256
~~~

## What changed since Beta 3

- **Traffic and signals.** Scheduled TFO trains use their assigned rails and door animations. Managed controllers can set wayside signal aspects independently of track occupancy. The Lo Wu test exercised blue movement authority and a return to conventional signalling.
- **Audio.** The mixer follows OpenBVE’s BVE4 motor tables and plays powered-car equipment loops, brake rub, switch crossings, branch announcements, automatic horns, handle sounds, pilot lamps and pass alarms. Tests compared 12,135 motor states with compiled OpenBVE code across the two SP1900 editions and the R-Train.
- **Graphics.** Cab displays render at output resolution. Nearby station signs and train artwork receive texture priority. Changes also cover glass ordering, large shadows, linear route fog and strip lighting.
- **Launcher and driving.** Four localized options pages include hardware-aware presets and live settings. Station jumps prepare the destination before driving resumes. Custom bindings include absolute handle positions and a panel-free interior view.
- **Diagnostics.** Press F9 for loading messages and F10 for timings. The ZIP includes an optional console and local MCP adapter. See the [debugging guide](https://github.com/EFour4/ModernBVE/blob/v1.14.1.4rs-beta.4/docs/DEBUGGING_MCP.md).

## Known limitations

Dense carriage glass can still reduce frame rates, especially with ray tracing. Some request stops, route markers, audio groups and input-device callbacks remain incomplete. Audio levels depend on the train’s configured samples. See the [OpenBVE comparison](https://github.com/EFour4/ModernBVE/blob/v1.14.1.4rs-beta.4/docs/OPENBVE_PARITY.md) for verification details and remaining differences.

When reporting a problem, include the build, route, train, location, backend and GPU driver. Remove personal paths and endpoint tokens before sharing logs.

## Reference Codebase Attribution

ModernBVE is an independent project. The original [OpenBVE v1.14.1.4](https://github.com/leezer3/OpenBVE) C# source code is the primary specification for behavior, formats, physics and UI. ModernBVE also uses MIT-licensed components from `openbve-route-studio` and `bve-fidelity`. The archive includes all four project license files and dependency notices.

[Changes since Beta 3](https://github.com/EFour4/ModernBVE/compare/v1.14.1.4rs-beta.3...v1.14.1.4rs-beta.4)
