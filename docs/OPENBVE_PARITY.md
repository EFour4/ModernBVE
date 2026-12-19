# OpenBVE compatibility audit

This comparison uses the sibling OpenBVE v1.14.1.4 C# source tree. The motor test runs upstream code. The route, rendering and control checks use reference-derived examples. A name match in the inventory cannot establish identical behaviour.

See the [post-Beta 4 runtime audit](RUNTIME_AUDIT.md) for the cab and exterior reproductions, audio configuration, simulation and plugin findings, and repeatable checks.

## Motor audio

The earlier D4 change guessed motor filenames and raised the level of quiet clips. This pass removes both overrides. A train with a BVE4 `sound.cfg` uses its explicit motor slots. The BVE2 loader still uses its conventional filenames when the configuration is absent. No train files need editing.

| Reference in `source/` | ModernBVE change |
| --- | --- |
| `Plugins/Train.OpenBve/Sound/SoundCfg.Bve4.cs` and `TrainManager/Train/TrainBase.Physics.cs` | Play the continuous `[Others] Noise` loop on powered cars, even at rest or coasting. Play `Shoe` according to brake pressure, speed and derailment. |
| `Plugins/Train.OpenBve/Train/BVE/TrainDatParser.cs` and `TrainManager/Motor/BVE4/MotorSound.cs` | Use the acceleration curve maximum for traction and service deceleration for braking. Restart the motor voice on a power/brake bank change even when both rows share an index. |
| `OpenBVE/Audio/Sounds.Update.cs` | Rank voices by attenuated gain and a changing distance penalty, apply interior distance scaling and orient stereo relative to the camera. The Rust mixer retains virtual voice cursors and uses its own stereo output. |
| `Plugins/Route.CsvRw/CsvRwRouteParser.ApplyRouteData.cs`, `RouteManager2/Events`, `TrainManager/Handles`, `TrainManager/SafetySystems` | Trigger switch sounds on front axles, follow the selected rail for announcements and play automatic horn events. Connect handle, reverser, emergency, breaker, pilot lamp and pass alarm sounds, including jump cleanup. |

### Results on Windows

The isolated C# harness compiles the original train.dat motor cases and BVE4 update code with a recording host. It assigns dummy buffers to all nonnegative indices, uses fixed acceleration limits in both implementations, tests alternating speed signs and half steps through the end of the tables, and compares both layers under power, braking and coast. All 12,135 installed-train states matched in index, pitch and gain (absolute tolerance 0.000001 for pitch and gain).

The separate departure check used the release executable with the real train sound banks, isolated ATS workers, 32 voices and the headless 120 Hz motion preview. RMS measures the traction channel before master volume. Counts include stationary and coasting time. The equipment loop and other sounds belong to the full mix.

| Route and train | C# states | Nonzero one-second traction blocks / total | Highest one-second RMS |
| --- | ---: | ---: | ---: |
| TMLDN 20144 · SP1900 | 1,815 | 23 / 244 | 0.02623 |
| TMLDN 20144 · SP1900 ver2022 | 4,203 | 80 / 244 | 0.03156 |
| EAL2024 CBTC · R-Train | 6,117 | 50 / 178 | 0.05047 |

In the older SP1900 the final P2 and P1 rows select silence around 40 and 55 km/h respectively. The brake rows refer to slots 5–7 while the explicit bank defines 0–4. The specific motor layer can therefore be silent while the train remains audible. This observation applies to that edition only. Neither test measures Windows endpoint output, perceived loudness or the full OpenAL mix.

## Other verified changes

* `CabHandles.cs`, `PowerHandle.cs`, `Reverser.cs` and `ProcessControls.Analog.cs` govern absolute power, brake and reverser input. Tests cover signed keyboard options, joystick buttons, driver limits, air brakes, combined handles, interlocks and reversed routes. The controls editor accepts reverse as −1.
* `ProcessControls.Digital.cs` hides player car sections in the panel-free interior view. The command now keeps the cab viewpoint and suppresses 2D instruments and 3D cab geometry. The input test verifies switching back. Visual inspection of every cab type remains open.
* `CsvRwRouteParser.ApplyRouteData.cs`, `OpenBVE/Graphics/NewRenderer.cs` and `assets/Shaders/default.frag` define two fog timelines. Legacy changes ramp across the defining block. Transition mode interpolates between explicit block starts. Camera lookup works in either direction without replay. DX11, DX12 and Vulkan golden tests cover a fully fogged receiver and an unaffected cab. The Rust composite uses one visible depth, and uses the viewing distance for the enable check. Background-specific distances, layered glass and exponential fog require further comparison.
* The installed EAL checks exercised the Lo Wu starter model selection for red, yellow, green and blue. The CBTC worker replay observed 0 → 4 → 0, then RM aspects 0 and 3. The test also jumped to Sheung Shui. This validates a specific run and controller.

## Remaining differences and review targets

Run `python scripts/compare-reference.py` from the repository root with the sibling source checkout present. It scans literal identifiers, including some tests. Aliases, indirect calls, scripts and partial handlers need manual review. Counts below describe this pass.

| Area | Findings |
| --- | --- |
| CSV/RW commands | 165 of 168 enum names have a matching literal. `Train.Acceleration` has no matching reference dispatch arm in the inspected namespace. The C# track handler warns on `CurveTransition` and `PitchTransition`. Matching the other names does not verify every argument or default. |
| Route event handling | 10 of 25 event names have no direct consumer match. Stations, sections and fog are also read from derived tables. Review the seven remaining events below. |
| Station requests | `openbve-sim/src/service.rs` treats `PlayerRequest` as a player stop. The probability, time window, consist limit, skip and request-specific feedback from `RouteManager2/Events/RequestStop.cs` need parity work. |
| Track events and scenery | Marker start/end display and the player, AI and camera branches of `TrackEnd.cs` lack matching direct dispatch. Hmmsim `PatternObj`, `PatternEnd` and `RailSound` are parsed but full placement and audio playback are missing. Ordinary CSV/RW run and flange changes use the separate `RailSounds` event. |
| Controls | All 134 reference commands are in the editor. Eight lack a matching desktop binding handler. These cover brake-system debug, normals, renderer mode, touch debug, wireframe, opening and closing the firebox door, and RailDriver speed units. |
| Audio | Six of 20 BVE4 section names lack direct sound-module matches. These are buzzer, compressor, request stop, suspension, touch and windscreen. Other groups may be partial. There are specific XML coupler and supervision paths, but general `sound.xml` priority and BVE5 motor support remain incomplete. |
| Content loaders | The inspected Rust loaders lack counterparts for the full BVE5 and Mechanik route plugins, MSTS trains and shapes, Wavefront OBJ, MP3, DDS and TGA. Parser preferences in the launcher do not prove runtime support. |
| Graphics and performance | ModernBVE uses a different renderer. Dense overlapping carriage glass remains expensive. This pass did not remeasure DX11 or Vulkan FPS, compare every mip or validate signal colours for every route and plugin. |

## Reproduce the comparison

The default Rust test uses only synthetic files. With a .NET SDK, .NET Framework 4.x and the sibling reference tree, the PowerShell generator can refresh the committed synthetic trace. Installed train inputs and generated traces must stay outside Git.

```powershell
$generator = 'crates/openbve-audio/tests/fixtures/motor-reference.ps1'
& $generator
cargo test -p openbve-audio --test motor_reference

# For a local train, set $trainFolder to its existing directory.
$env:MBVE_MOTOR_DAT = Join-Path $trainFolder 'train.dat'
& $generator $env:MBVE_MOTOR_DAT local
$env:MBVE_MOTOR_TRACE = (Resolve-Path 'target/motor-reference/local.txt').Path
cargo test -p openbve-audio --test motor_reference -- --nocapture
$env:MBVE_MOTOR_TRAIN = $trainFolder
cargo test -p openbve-app --bin ModernBVE installed_powered_consist_motor_pcm -- --nocapture
```
