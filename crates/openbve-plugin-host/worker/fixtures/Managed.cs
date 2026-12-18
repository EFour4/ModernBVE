using OpenBveApi.Runtime;
using System;
using System.Threading;

public sealed class Managed : IRuntime
{
    private readonly int[] panel = new int[256];
    private PlaySoundDelegate play;

    public bool Load(LoadProperties properties)
    {
        Console.WriteLine("A plugin log must not corrupt the protocol.");
        if (IntPtr.Size != 4) return false;
        panel[0] = 1;
        properties.Panel = panel;
        play = properties.PlaySound;
        return true;
    }

    public void SetVehicleSpecs(VehicleSpecs specs)
    {
        panel[1] = specs.BrakeNotches;
        panel[2] = specs.PowerNotches;
        panel[3] = specs.AtsNotch;
        panel[4] = specs.B67Notch;
        panel[5] = specs.Cars;
    }

    public void Initialize(InitializationModes mode) { panel[6] = (int)mode; }
    public void SetPower(int value) { panel[7] = value; }
    public void SetBrake(int value) { panel[8] = value; }
    public void SetReverser(int value) { panel[9] = value; }

    public void KeyDown(VirtualKeys key)
    {
        if ((int)key == 99) Thread.Sleep(30000);
        if ((int)key == 98) Environment.Exit(42);
        panel[10] = (int)key;
    }

    public void KeyUp(VirtualKeys key) { panel[11] = (int)key; }
    public void HornBlow(HornTypes horn) { panel[12] = (int)horn; }
    public void DoorChange(DoorStates oldState, DoorStates newState)
    {
        if (oldState == DoorStates.None && newState != DoorStates.None) panel[13]++;
        if (oldState != DoorStates.None && newState == DoorStates.None) panel[14]++;
    }

    public void SetSignal(SignalData[] signals) { panel[15] = signals[0].Aspect; }
    public void SetBeacon(BeaconData beacon)
    {
        panel[16] = beacon.Type;
        panel[17] = beacon.Optional;
        panel[18] = beacon.Signal.Aspect;
        panel[19] = (int)beacon.Signal.Distance;
    }

    public void Elapse(ElapseData data)
    {
#if PASS
        panel[0]++;
#else
        panel[20] = (int)data.Vehicle.Location;
        panel[21] = (int)data.Vehicle.Speed.KilometersPerHour;
        panel[22] = (int)(data.TotalTime.Milliseconds % 2073600000);
        panel[23] = (int)data.Vehicle.BcPressure;
        if (data.PrecedingVehicle.Location < int.MaxValue) {
            panel[30] = (int)data.PrecedingVehicle.Location;
            panel[31] = (int)data.PrecedingVehicle.Distance;
            panel[32] = (int)data.PrecedingVehicle.Speed.KilometersPerHour;
            panel[33] = (int)data.DoorInterlockState;
            data.DoorInterlockState = DoorInterlockStates.Locked;
        }
        panel[25] = data.Stations.Count;
        if (data.Stations.Count > 0)
        {
            Station s = data.Stations[0];
            panel[26] = s.Name.Length;
            panel[27] = (int)s.StopPosition;
            panel[28] = s.OpenRightDoors ? 1 : 0;
            panel[29] = (int)s.DepartureTime;
        }
        if (++panel[24] == 1) play(7, 1, 1, false);
        data.Handles.Reverser = 1;
        data.Handles.BrakeNotch = 3;
        data.Handles.PowerNotch = 0;
        data.Handles.ConstSpeed = true;
#endif
    }

    public void PerformAI(AIData data) { }
    public void Unload() { }
}
