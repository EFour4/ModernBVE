# Mixed consist and TMLDN 20144 diagnosis

The baseline is the 120 Hz replay at checkpoint 87be148, retained in
`target/phase6-step2/TML-original.csv` and `TML-original.log`. The older
`target/phase6/ats-check/TML-telemetry.log` records the same stop and terminal
positions but omits pressures and individual ticks. EAL reached station 14
(15/15) at 42100.1371599272 m. TML recorded 11 of 27.

|Tick|Front m|Speed m/s|Acceleration m/s²|BC / BP / SAP kPa|Raw ATS P / B / constant speed|Last beacon m|Stop post m|
|---|---|---|---|---|---|---|---|
|361071|34915.673961921595|0|-0.1365872456938191|391.55965580922674 / 630 / 400|0 / 8 / false|34900|34924.5 ±5|
|363051|34929.52476412575|4.664889576716251|0.8478816948961665|0 / 630 / 0|4 / 0 / false|34900|34924.5 ±5|
|663840|41832.89464038087|-0.08273890189565589|-0.07806877818253066|56.747986361169126 / 630 / 400|0 / 8 / false|41725|45725 ±5|
|664636|41832.79621739439|0|0|325.7976352478589 / 630 / 350|2 / 8 / false|41725|45725 ±5|
|664637|41832.79621739439|0|0|325.8832641487569 / 630 / 350|2 / 0 / false|41725|45725 ±5|

At the first miss, the front stopped 15.674 m past beacons 12/13/14,
8.826 m short of ETS. It accelerated through the end of the stop window
at tick 363051. At the hill the last beacon was type 17 (data 1), 107.796 m
behind the stationary front. Neither beacon group had a section distance.
The 41325 m post was already missed. TML P2 at zero gives 1 km/h/s across
the train. Even without resistance, 0.27778 m/s² cannot overcome gravity
on a uniform 30‰ uphill (0.29407 m/s²). C# `Plugin.SetHandles` cancels
power on concurrent single-handle brake requests.

Run `generate.ps1` to regenerate `consist.txt` with upstream
`TrainBase.UpdateSpeeds`, `CarBase.UpdateSpeed`, `BVEMotorCar.TargetAcceleration`
and `ElectricCommandBrake`. This synthetic grade case uses four 40 t motors
and four 30 t trailers with 0.27–0.33 m coupler clearances and a stronger P2
than TML. It tests jerk, initial rollback, subsequent acceleration,
regenerative cutoff at 1 km/h, cylinder filling and the final stop at
1099.8127742968049 m at tick 2437. The separate constant-speed trace runs
the upstream `CarConstSpeed.Update` while switching the controller on and off.
The brake and power handles have zero delay. The simple host supplies the
actual notches, including the single intermediate P1 tick on either edge.
`TrainDatParser` clones the curves with a 1.75 multiplier and sets cargo
mass to zero. `Passengers.UpdateLoading` updates its own passenger mass
without assigning `AbstractCar.CargoMass`. `ExtensionsCfgParser` overrides
car length, axle spacing, beacon receiver position and coupler ranges,
but has no mass override.

## SelTrac feedback

The supplied decompilation alongside R-Train TGMT-EX explains two effects.
The TML DetailManager binary matches the R-Train plugin copy (SHA-256
prefix `207D7ED3`). TML SelTrac matches the DLL in the R-Train root
(`AB63B500`). The original TML manifest lists OS_Ats1 once followed by
12 entries for that same SelTrac DLL.

- `detailmanager_plugin.c` lines 560–608 forward changed output notches
  to the next module as driver inputs. Repeated loads of the same image
  share its state. In Auto, `kcrwr_seltrac.c` lines 1664–1693 and 1224–1250
  latch a service stop for brake inputs below B8 until standstill.
  The baseline first hit 71 km/h near 1321.85 m and returned B8.
  With one entry per module the same crossing returned B4 at 1321.73 m.
- Repeated type 12 calls can overwrite the first call's dwell time in
  `SetMaxSpeed`. That allows the new speed target to appear before the
  stop. Type 14 encodes both nominal posts in 25 m units. The opt-in
  `tml_seltrac_beacons_and_stop_posts` test verifies all 27 pairs, including
  the change from 5 m lead to 25 m lead at ETS. The offsets are in the route.

The first staged-manifest replay with five Delete pulses for the five
selector detents retained OS_Ats1 and SelTrac and reached 27/27, including
ETS at 34924.768 m and WKS at 57150.108 m. See
`target/phase6-step2/unique.log`. Neither the installed manifest nor any
brake or power command was rewritten.
