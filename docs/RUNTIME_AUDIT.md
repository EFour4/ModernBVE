# ModernBVE runtime audit against OpenBVE 1.14.1.4

## Verification after the fixes

**28 of 28 checks passed, including all 20 previous failures.** The 25 parser and simulation checks now run with `cargo test --workspace`. The three DX12 comparisons still require the executable and the [view probe](../scripts/probe-train-views.py). The expectations come from the C# source. The image comparisons use the same ModernBVE executable for both inputs.

- Direct `panel.animated`, `panel.xml` and `panel.animated.xml` includes rendered the same blue console (PNG hash prefix `fcc4a8b0f400ce39`). The empty cab control differed. Valid `train.xml` with and without `extensions.cfg` matched (`e6f42eb442d4d618`). The extensions-only control differed.
- XML now supplies independent axles, motor assignment, mass, visibility, loading sway, bogies, couplers, cab and plugin paths. The renderer draws the consist parts and supports secondary interiors, 3D limits, projected 2D limits and fallback panels. Missing bodies use the compatibility shape and still generate a warning.
- The sound loader gives valid `sound.xml` mappings priority. Windows playback continues loops and active single plays through gaps up to one second and reconciles playback cursors. The desktop clock can catch up a second of ticks per frame.
- Scheduled jumps, change of ends, plain track ends, request stops, door retries and automatic terminal departure now have runtime handling. Route startup and jump modes feed train protection. The desktop also applies initial view, display units, kiosk timeout and motion blur. Pixel inspection records which images actually went through BC7.
- **Correction to the original sound range finding.** `OpenBVE/Audio/Sounds.Update.cs:321,383` passes `false` for linear microphone attenuation in the inverse-distance path. The range factor applies in the linear branch. Applying that factor to ordinary motor playback would change the reference behavior.

### Lo Wu performance with ray tracing off

The low shadow preset left a single GPU lane scanning up to 512 × 512 texels for one large projected triangle. The renderer now divides that work into strips at 512 as well as larger shadow resolutions. Separately, repeated compute coverage passes were expensive at 8×. A known local memory budget or dedicated capacity of 8 GiB or less now limits compute coverage to 1×. This can reduce edge smoothing. It preserves the saved setting, output size and texture filtering.

DX12 Enhanced on an **RTX 5070 Ti**, driver 32.0.16.2140, using `--simulate-hw-profile rtx3070_8g`. This selects the 8 GiB policy only. Both builds used EAL2024 southbound with JR 225-100 at 72 km/h from 4543 to 4610 m, with RT and plugins off. The baseline is `6f1b1b9`, after Beta 4. The tester used Beta 3.

| Output / view distance / shadow map | Coverage before → after | Average FPS | 1% low FPS | Worst interval (ms) | GPU lighting (ms) |
|---|---|---:|---:|---:|---:|
| 2560 × 1440 / 1500 m / 512 | 1× → 1× | 25.37 → 116.68 | 14.30 → 107.42 | 69.94 → 9.46 | 33.80 → 1.89 |
| 1920 × 1080 / 1500 m / 512 | 8× → 1× | 10.06 → 116.50 | 8.23 → 108.14 | 121.48 → 9.45 | 32.14 → 1.15 |
| 1920 × 1080 / 800 m / 1024 | 1× → 1× | 116.49 → 116.45 | 102.96 → 108.00 | 10.72 → 9.37 | 1.41 → 1.43 |

For the first two rows, use an isolated `Settings/options.cfg` with `[quality]`, `Graphics Mode = Enhanced`, `viewingDistance = 1500`, `anisotropicFilteringLevel = 16` and `antiAliasingLevel = 0` or `8` respectively. Check the effective shadow size and sample count in the log. Repeat on both builds with the same assets.

```powershell
& $exe "/route=$route" "/train=$train" --backend dx12 --rt off --no-plugins --simulate-hw-profile rtx3070_8g --start-position 4543 --capture-size 2560 1440 --profile-log $csv --profile-run 4610 72
```

FPS uses the reciprocal of mean frame interval. The 1% low uses the slowest 1% of intervals rounded up. GPU means omit missing or zero timestamp samples. These are short runs (85, 34 and 391 baseline frames respectively, 391 per patched run). The first two baseline lows represent a single interval. An earlier provisional lighting average included unavailable timestamps as zero.

**Limits.** The tester’s 1–3 FPS on an actual RTX 3070, exact train, login display and camera movement remain unverified. The local JR 225-100 showed its exterior and authored 2D cab. Signal plate 2510 was readable in the Lo Wu capture. The local package lacks a referenced `led1_2.csv`. No replacement content was added. The checks do not cover every XML gauge or plugin. Door obstructions use one actuator per side, so independent door leaves may differ.

## Historical findings before the fixes

The remainder preserves the original observations, file locations and screenshots at `6f1b1b9`. Use the results above for current status.

**Baseline** [ModernBVE 6f1b1b9](https://github.com/EFour4/ModernBVE/tree/6f1b1b9) on Windows, after Beta 4. The East Rail tester ran Beta 3. This investigation records remaining differences on main. It makes no changes to gameplay or user content.

**20 mismatched checks out of 28.** The Rust probe found 17 differences and 8 matches. Three additional DX12 comparisons differed. Several failures share a cause. Two XML filenames, for example, exercise the same missing panel loader. These results measure specific cases, never a percentage of overall compatibility.

The expected behavior comes from reading the [OpenBVE](https://github.com/leezer3/OpenBVE) C# snapshot in `../reference/OpenBVE-master/source/`. The probes execute Rust. The images below are all ModernBVE captures. There was no second OpenBVE process rendering these fixtures. The [earlier parity report](OPENBVE_PARITY.md) covers the separate C# motor trace and the broader format inventory.

## What the tester saw

| Symptom | Evidence and limits |
|---|---|
| F1 has no 3D controls | Reproduced with XML panel includes. A direct `panel.animated` and a linked `InteriorView` ending in `.animated` both work in the controls. The local JR 225-100 has a 2D panel. Its folder name alone does not identify the other user's version. |
| F2 shows a blue stripe on a plain car | The screenshot matches the fallback body and window strip at `app/scene.rs:734–738`. That means a usable body was absent from that draw. Missing files, unsupported formats and a train with no authored model can all lead here. The earlier fix for XML car objects already landed after Beta 4. |
| Camera flies or moves in unexpected directions | The base forward/back and left/right signs agree in `LibRender2/Camera/Camera.cs:496–540` and `app/desktop/input.rs:68–73`. The selection, transition and movement limits differ as described below. Reversed input on the tester's consist remains unconfirmed. |
| Sound cuts in and out | The simulation clock loses time below 4 FPS. Longer one-shots can stall, even with the current loop continuation. Separately, the ordinary audio loader misses XML sound mappings. The latter can explain an absent sound on affected trains, independently of FPS. |
| Signal or login text appears blank | The prior Lo Wu comparison showed a clearer signal plate in Beta 4. There is no close-up identifying which material or plugin display failed on the tester's PC. A mip number alone cannot establish the displayed resolution. |
| 1–3 FPS with RT off | Unresolved on the i5-14600K and RTX 3070. The previous 1080p DX12 Enhanced Lo Wu run with RT and plugins off averaged 116.44 FPS on Beta 3 and 116.49 on patched main with the 3070 policy. Both used an RTX 5070 Ti. Simulating a memory policy does not reproduce 3070 execution time or driver behavior. |

## Reproduced on the executable

The synthetic train has five cars, a blue console and a red exterior model. The test uses the public demo route at 960 × 540, DX12 Classic, RT and plugins off. The sparse demo's unrelated file warnings are visible in the controls. The same direct cab rendered twice produced identical PNG bytes. Hash prefixes are local evidence and can vary across builds or drivers.

| Direct `panel.animated` | Same model through `panel.xml` |
|---|---|
| ![Blue console visible](runtime-audit/direct.png) | ![Console missing through the XML include](runtime-audit/panel.xml.png) |

1. **F1 ignores `panel.xml` with `PanelAnimated/Include`.** Its hash `cbd4f2f4c2ae9d34` matched the empty cab. Direct loading produced `fcc4a8b0f400ce39`.
2. **F1 also ignores `panel.animated.xml`.** The same include again matched the empty cab. OpenBVE looks for both filenames, then processes the included animated collection. See `Plugins/Train.OpenBve/Plugin.cs:531–569` and `Panel/PanelAnimatedXmlParser.cs:43–48,138–156`. ModernBVE defaults to `panel.animated` in `app/assets/cab.rs:51–68`. Explicit train XML interior paths accept only `.animated` in `formats/train/train_xml.rs:145–166`.

| Valid `train.xml` without a body | Same XML with `extensions.cfg` present |
|---|---|
| ![Striped fallback car](runtime-audit/xml-only.png) | ![Red body inherited from the secondary file](runtime-audit/both.png) |

3. **A secondary file changes the exterior despite valid XML.** OpenBVE uses `extensions.cfg` only if XML is absent or throws. The two XML cases should agree. Instead, the combined result `aea197d2be1e616b` matched the extensions-only control. The XML-only image was `05f064f8a6ce6649`. ModernBVE reads extensions before applying XML over a clone, so undeclared fields can survive. See `Plugin.cs:307–326` and `app/main.rs:370–393`. Correcting priority alone will not supply an absent model.

OpenBVE loads and scales `Compatibility/exterior.csv` per car when a body is missing (`Plugin.cs:347–365`). ModernBVE constructs shared boxes using train.dat dimensions (`app/scene.rs:202–210`). Keep the missing-body warning and record the attempted file, car index and failure reason before changing fallback behavior.

## Reproduced in the parser and simulation

Rust paths below abbreviate `crates/openbve-<name>/src/`. XML reference names are relative to `Plugins/Train.OpenBve/Train/XML/`. The [train fixture](../crates/openbve-parity/tests/fixtures/train/audit.xml) mixes inline and linked cars. The [audio fixture](../crates/openbve-parity/tests/fixtures/train/audio-priority) deliberately supplies both configuration formats.

| Failing checks | C# expectation | Observed on main | Source |
|---|---|---|---|
| 2 axle declarations | Front only 7.25 m. With no body, rear/front −6 and 8 m. | 8.4 m and −8.4/8.4 m. Both fields and a body are required by the Rust branch. | `TrainXmlParser.CarNode.cs:89–97`, `formats/train/train_xml.rs:128–143` |
| 2 traction and mass checks | First two cars powered/trailer. First empty mass 32,001 kg. | Trailer/powered and 30,000 kg from train.dat. This also affects motor eligibility at `app/sound.rs:665`. | `TrainXmlParser.CarNode.cs:66–70,341–384`, `formats/train/extensions.rs:163–176` |
| 2 car flags | Visible from interior, loading sway disabled | Invisible, sway enabled | `TrainXmlParser.CarNode.cs:96–98`, `formats/train/train_xml.rs:124–169` |
| 3 bogie checks | Load both bogies. Front bogie front and rear bogie rear axle offsets 1.25 and −1.25 m. | Neither model present, offsets 1 and −1 m | `TrainXmlParser.CarNode.cs:115–138`, `formats/train/extensions.rs:178–179` |
| 1 coupler check | Load the coupler model between the first two cars | Distances parsed, object absent | `TrainXmlParser.cs:85–98`, `formats/train/train_xml.rs:172–196` |
| 4 audio mappings | Valid `sound.xml` supplies Run 5, Motor 3 and ATS 4. Ignore Run 7 from CFG. | Run 5 and Motor 3 missing. ATS 4 still names default `toatc.wav`. Run 7 leaks through. | `Plugins/Train.OpenBve/Sound/SoundCfg.Base.cs:20–41`, `SoundCfg.Xml.cs:61–70,263–273,330–331`, `formats/cab/mod.rs:136–147`, `app/sound.rs:263–318` |
| 2 station transitions | At the second stop, `C:0.0015` moves to 300 m and `J:3:0.0015` to 500 m after dwell. | Both commands parsed, boarding ended, both trains stayed at 100 m. Ordinary stop correctly stayed at 100 m. | `TrainManager/Train/Station.cs:472–502`, `sim/service.rs:176–191`, `sim/world.rs:219–226` |
| 1 end-of-track event | Derail a running player when the front axle crosses a plain track end, without a switch. | Event present and axle crossed, car remained on track. | `RouteManager2/Events/TrackEnd.cs:28–45`, `formats/route/events.rs:235`, `sim/world.rs:752–776` |

The eight matches cover the body, coupler spacing, linked body and cab, reversed axles, length and beacon offset, ordinary departure, and no derailment before the event. The audio comparison checks the selected clip before decoding. XML coupler and supervision paths exist separately. Ordinary BVE4 `sound.cfg` and BVE2 behavior should remain covered when adding XML support.

## Additional differences found in source

These are code-path findings. They were not independently reproduced on the tester's PC. Fixing the configuration handoff first would also make later performance and controller comparisons more reliable.

### Driving and train protection

- **Brake and ATS initialization.** `Route.Change` specifies service/ATS (−1), emergency/ATS (0) or emergency without ATS (1). OpenBVE passes the selected mode to loading and jump initialization. Rust parses it but initializes a manual train with the service brake limit and always sends `OnService`. This can change a plugin's first state. Test all three modes at load and jump with a recording plugin. See `Plugins/Route.CsvRw/Namespaces/NonTrack/Route.cs:70–85`, `TrainManager/SafetySystems/Plugin/Plugin.Functions.cs:175`, `TrainManager/Train/TrainBase.TrainMovement.cs:113`, `formats/route/settings.rs:176`, `app/engine.rs:229–233` and `app/safety.rs:185,218`.
- **XML-only safety plugin.** `TrainXmlParser.cs:179–184` resolves a train-level `Plugin` path. The normal host branch in `app/main.rs:407–410` requires `ats.cfg`. An XML-only plugin can therefore be absent, including its cab data and sounds. Preserve the isolated plugin worker and explicit `--no-plugins` behavior in any fix.
- **Request stops.** OpenBVE selects a time window, checks car count and evaluates the request. ModernBVE selects the stop by player/AI mode without that decision. Test an overlength consist to avoid random outcomes. See `RouteManager2/Events/RequestStop.cs:41–66`, `TrainManager/Train/RequestStop.cs:12–65`, `formats/route/xml.rs:215–232` and `sim/service.rs:137–152`.
- **Door behavior and terminals.** The C# station code models door interference and reopening. Its terminal completion guard exempts non-player trains. Rust stores those door parameters but the service loop omits those decisions and gives terminal boarding infinite departure time even for an automatic train in this path. Compare `TrainManager/Train/Station.cs:292–445,472–501` with `formats/route/stations.rs:54–58` and `sim/service.rs:155–218`. Scripted timetable traffic follows a separate path.
- **Initial view and speed messages.** The parser retains `Route.InitialViewPoint` and `Route.DisplaySpeed`. The desktop engine starts in the cab and its accessibility readout uses km/h. See `Namespaces/NonTrack/Route.cs:221–242,438–477`, `OpenBVE/System/GameWindow.cs:1062–1111`, `OpenBVE/Game/MessageManager.TextualMessages.cs:61–94`, `app/engine.rs:292` and `app/overlay/readout.rs:64–76,165–190`.

### Camera and assets

- **Cab switching.** C# tests for a cab before animating F2 to F1, tries the selected car's interior and resets the camera car when falling back to the driver. Rust checks the car index and easing preference, anchors the interior to the driver and leaves the selected exterior index in place. This can return F2 to another carriage. See `OpenBVE/System/Input/ProcessControls.Digital.cs:80–128`, `app/engine/camera.rs:311–351`, `app/scene.rs:141–153,684–691`.
- **Restricted motion.** C# reads a 3D box and tests all movement axes. Its 2D mode projects panel bounds. The Rust movement guard clamps only lateral movement to half the train width. Driver shoulder and head heights are fixed even when XML supplies overrides. See `TrainXmlParser.CarNode.cs:105–112`, `TrainXmlParser.cs:109–115`, `LibRender2/Camera/Camera.cs:134–235` and `app/engine/camera.rs:50–52,260–292`.
- **2D fallback.** C# can try the 2D panel if the animated collection comes back null. ModernBVE rejects the 2D path when `panel.animated` exists or an explicit animated path was selected, independent of usable geometry. See `Plugin.cs:596–639`, `app/assets/instruments.rs:165–176`, `app/overlay.rs:369–381`. An empty animated collection and a load exception should be tested separately.
- **Drawing the consist.** Even for `extensions.cfg`, where bogies, couplers and visibility can parse, the player asset list collects bodies only. The cab branch draws the driver interior and skips the exterior pass. Fixing XML parsing alone leaves this gap. Compare `Plugin.cs:369–386` with `formats/train/extensions.rs:248–309`, `app/assets.rs:503–519` and `app/scene.rs:684–738`.

### Frame pacing, audio and text

OpenBVE advances the release clock in chunks (`OpenBVE/System/GameWindow.cs:351–396`). ModernBVE clamps each desktop delta to 250 ms (`app/desktop/window.rs:259–267`). At normal speed with no other pause, 1, 2 and 3 uniformly spaced frames per second advance at most **0.25, 0.50 and 0.75 simulation seconds per real second**, respectively. This is a consequence of slow rendering. It does not identify the slow pass.

The simulator generates PCM on its ticks (`app/engine.rs:736–786`, `app/sound.rs:725–738`). OpenBVE submits individual OpenAL sources (`OpenBVE/Audio/Sounds.Update.cs:304–315`). Current ModernBVE continues audible loops on the device clock for up to a second. A long one-shot gets no continuation while the queue is empty, and the producer's loop cursor does not advance with the device's copy. Crossfading the first 96 samples on resume cannot guarantee phase continuity. See `audio/mixer.rs:387–427` and `audio/stream.rs:69–101,148–160`. Verify with a long spoken clip and a motor tone during controlled stalls. No sound from the tester was available to measure.

**Two pitfalls when diagnosing blurry text**

1. `resident_mip = 0` can coexist with a smaller dimension. The renderer can refit a layer along one axis without selecting a lower full mip. Compare both native and resident dimensions and the output resolution (`render/material.rs:739–753,848–866`). Residency also cannot tell which mip a particular fragment sampled.
2. `inspect_pixel` infers `bc7_roundtrip` from the final pinned set. The encoder skips both pinned and detail images, then the set loses detail images that were shrunk. With the experiment enabled, a shrunk detail image can consequently be reported as BC7-processed despite bypassing the encoder. Track actual processing by image ID. See `app/scene/stream.rs:275–287,323–328,363` and `app/scene/inspect.rs:398–406`. The experiment decodes back to RGBA8 (`render/texture/mod.rs:11–18`).

To isolate the RTX 3070 case, match the exact train and route revision, position, view and settings. Record the selected adapter, driver, render and output sizes, F9 asset errors, F10, and `--profile-log` with and without plugins. Compare F1 and F2 separately and match delayed GPU timings by frame ID. See [diagnostics](DEBUGGING_MCP.md) and [privacy guidance](REPORTING_ISSUES.md).

### Menu settings and remaining coverage

The launcher exposes kiosk timeout, motion blur and sound range. The corresponding driving consumers were absent from the Rust paths reviewed. OpenBVE starts AI after idle timeout, renders the selected blur and passes the chosen range to audio initialization. See `OpenBVE/System/Input/ProcessControls.cs:53–60`, `OpenBVE/Graphics/NewRenderer.cs:254–257`, `OpenBVE/System/MainLoop.cs:36`, `app/launcher/form/options.txt` and `app/sound.rs:402–417`.

The expanded inventory flags 87 of 108 XML key names, 27 of 31 XML section names, 11 of 46 route-setting fields and 19 of 92 launcher keys for review. A spelling mismatch, alias, parser-only use or UI-only setting can explain a miss. For example, the HUD slider writes a skin selection. Conversely, `Route.Change` parses but stays disconnected. The earlier inventory also flags 10 event names, 8 desktop controls and 6 sound groups. Never add these counts to the reproduced failures.

Some differences are deliberate. For example, the scalar station departure sound in `Plugins/Route.CsvRw/XML/StationXml.cs:100–109` overwrites the arrival buffer. ModernBVE deliberately preserves separate sound slots (`formats/route/xml.rs:233–236`). Keep this correction.

## Repeat the checks

```powershell
python scripts/compare-reference.py
cargo run -p openbve-parity --example runtime_audit
python scripts/probe-train-views.py --exe target/release/ModernBVE.exe
```

The inventory requires the sibling C# tree. The [Rust probe](../crates/openbve-parity/examples/runtime_audit.rs) uses only repository fixtures. The [view probe](../scripts/probe-train-views.py) needs a working Windows DX12 build and writes new fixtures, logs and captures under `target/runtime/view-audit-*`. It compares PNG bytes within a run. Check the images when a comparison differs, as the HUD can also change.

Use `cargo run -p openbve-parity --example runtime_audit -- --strict` or add `--strict` to the Python view command to return a failing exit status on differences. Fixture or process errors always fail. The workspace suite now checks all 25 parser and simulation outcomes. Run the view probe separately for rendered equivalence.
