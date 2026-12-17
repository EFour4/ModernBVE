# Windows plugin worker

Run this from the workspace root for a debug desktop build.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File crates/openbve-plugin-host/worker/build.ps1 -Output target/debug
```

Distribute `openbve-plugin-worker.exe` together with its `OpenBveApi.dll`. The worker targets x86 .NET Framework 4.8. Build with Visual Studio MSBuild and Roslyn. The default offline build uses the checked-out OpenBVE runtime sources, API assembly attributes, key, command and message enums and path utilities. The small TrackFollower declaration only satisfies two unused overloads of VehicleState. For plugins using additional API namespaces, pass `-Api <path-to-full-OpenBveApi.dll>` and supply its dependencies alongside the worker.

With `-Fixtures`, the script also builds the reference OpenBveAts plugin, a managed callback recorder, a pass-through managed plugin and a native x86 recorder. This requires MSVC x86 tools and Windows SDK libraries. Run `cargo test -p openbve-plugin-host` on Windows to exercise the pipe and watchdog.

TGMTNetBridge uses simulator assemblies beyond IRuntime. Pass `-Api` pointing at a full OpenBVE distribution's OpenBveApi.dll. The build also copies RouteManager2, TrainManager, LibRender2 and OpenTK when present beside that API. The default build never searches installed applications. A bridge can catch an assembly-load exception and silently return unchanged handles. Set `OPENBVE_ATS_DIAGNOSTICS=1` to see first-chance managed exceptions while troubleshooting.

## Process and ABI

The Rust host starts one worker per plugin with the absolute DLL path and optional train directory. Only run trusted plugins. The process boundary isolates crashes and ABI mismatches. The child still has the user's filesystem permissions.

The desktop launcher supplies a private per-session copy of the train to the worker. The working directory follows the supplied train directory. Absolute paths hard-coded into a plugin remain subject to OS permissions. This separates normal plugin writes. It does not sandbox the process.

On normal shutdown the native worker follows Win32PluginProxy.cs 175–188 and AtsPluginProxy.cpp 186–205 and releases the module directly. It calls the native Dispose export on version rejection. Managed IRuntime.Unload remains unchanged.

### Diagnosing a native startup failure

The x86 worker requests a preferred base of `0x00400000` with ASLR enabled. For native PE32 plugins the worker attempts a no-access reservation at the preferred image address during assembly probing and releases it immediately before loading the image. For DetailManager's `kcrwr_seltrac.dll` it releases the reservation before the manager's Load callback. The worker logs the requested and observed address in its own process. A separate child loader such as TGMTWin32Host controls its own address space.

A Win32 1114 report during LoadLibraryExW means the native library failed before the ATS Load callback. The worker reports whether Windows forced image relocation. The tested 2005 SelTrac library contains duplicate base relocation entries. Forcing its image away from the preferred base can cause startup to fail before the first call to its allocator. The worker leaves Windows mitigation policy and DLL bytes unchanged. Successful callbacks from a manager alone cannot confirm that each of its submodules loaded.

The child reads and writes little-endian packets as defined in `../src/wire.rs`. A four-byte length counts the sequence number, opcode or status, and body. Frames are limited to 1 MiB. Standard output is reserved for protocol data. Loader failures and managed exceptions produce a failure reply and terminate the session.

## Optional live departure verification

The app's `legacy_driving` test uses private copies under `target/phase6/ats-check`. It expects both route CSVs with their relative includes, train directories containing `ats.cfg`, `train.dat`, `extensions.cfg` and the corresponding plugin folders, and a full-API build under `worker`. No third-party DLLs are shipped. Enable the test only with trusted copies.

```powershell
$env:OPENBVE_LEGACY_TEST = '1'
cargo test -p openbve-app --test legacy -- --exact legacy_driving --nocapture
```

Set `OPENBVE_LEGACY_EXTENDED=1` for longer route trials. The test operates doors at stops and re-arms the ATO start request while stationary. It never supplies traction directly. It verifies powered departures, braking, in-motion beacon delivery, panel and sound changes. Inspect the final position and stop count in the telemetry logs to distinguish a terminal arrival from an interrupted run or a time limit.

The native adapter uses the stdcall structs in `Plugins/AtsPluginProxy/AtsPluginProxy/AtsPluginProxy.cpp` and callback conventions in `Plugins/Win32PluginProxy/Win32PluginProxy.cs`. It looks up Elapse first and accepts Elve as a fallback. Native ATS clocks wrap every 24 days and native speed is km/h. Managed plugins receive seconds and m/s through `OpenBveApi.Runtime.IRuntime` as in `TrainManager/SafetySystems/Plugin/NetPlugin.cs`.

The current wire format carries vehicle state, handles, signals, beacons, driver events, panel values and 256 ATS sound commands. Managed sounds share channels by index. Their pitch and per-car targeting do not cross the pipe. One-shots retire after dispatch. Score, message and door requests go to stderr. Managed Elapse receives an empty station list, no preceding vehicle, an unspecified camera and unlocked door interlocks. Raw input extensions and plugin AI are outside this protocol.

The protocol flushes the final unload response before native module detach.
The host closes its pipe pair, permits 250 ms of process teardown and reaps a
stuck worker. On TML, multiple identical SelTrac entries in the original
DetailManager manifest caused native unload failures. The app deduplicates
the private session copy and preserves the original file. On the deduplicated
copy ordinary FreeLibrary succeeds. Managed IRuntime.Unload and all ordinary
callback failures are still checked.
