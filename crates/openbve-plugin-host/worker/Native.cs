using OpenBveApi.Runtime;
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

// Plugins/AtsPluginProxy/AtsPluginProxy.cpp: stdcall, by-value structures
// (including the return value). No native pointers cross the pipe.
internal sealed class Native : IRuntime
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Spec { public int Brake, Power, Ats, B67, Cars; }
    [StructLayout(LayoutKind.Sequential)]
    private struct Beacon { public int Type, Signal; public float Distance; public int Optional; }
    [StructLayout(LayoutKind.Sequential)]
    private struct State
    {
        public double Location;
        public float Speed;
        public int Time;
        public float Bc, Mr, Er, Bp, Sap, Current;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct Result { public int Brake, Power, Reverser, ConstantSpeed; }

    [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr LoadLibraryEx(string path, IntPtr file, uint flags);
    [DllImport("kernel32")]
    private static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32", SetLastError = true)]
    private static extern bool GetProcessMitigationPolicy(IntPtr process, int policy, out uint value, UIntPtr size);
    [DllImport("kernel32", ExactSpelling = true)]
    private static extern IntPtr GetProcAddress(IntPtr module, string symbol);
    [DllImport("kernel32", SetLastError = true)]
    private static extern bool FreeLibrary(IntPtr module);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate void Notify();
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int Version();
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate void SetInt(int value);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate void SetSpec(Spec spec);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate void SetData(Beacon data);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate Result Tick(State state, [In, Out] int[] panel, [In, Out] int[] sound);

    private readonly IntPtr module;
    private readonly Tick elapse;
    private readonly int[] panel = new int[256];
    private readonly int[] sound;
    private GCHandle panelPin, soundPin;

    internal Native(string path, int[] sounds, PreferredImage image)
    {
        image.Dispose();
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS
        module = LoadLibraryEx(path, IntPtr.Zero, 0x1100);
        int error = Marshal.GetLastWin32Error();
        image.Report();
        if (module == IntPtr.Zero)
        {
            string message = "LoadLibraryExW failed before ATS Load (Win32 " + error + "): "
                + new Win32Exception(error).Message;
            // PROCESS_MITIGATION_ASLR_POLICY.EnableForceRelocateImages.
            // Report the process policy only. Never adjust OS mitigations.
            const int ProcessASLRPolicy = 1;
            const uint ForceRelocateImages = 2;
            if (error == 1114 && Environment.OSVersion.Version >= new System.Version(6, 2)
                && GetProcessMitigationPolicy(GetCurrentProcess(), ProcessASLRPolicy, out uint flags, (UIntPtr)4)
                && (flags & ForceRelocateImages) != 0)
                message += ". Forced image relocation is active in this worker. Legacy DLLs with invalid relocation tables can fail during startup.";
            throw new Win32Exception(error, message);
        }
        sound = sounds;
        elapse = Bind<Tick>("Elapse") ?? Bind<Tick>("Elve");
        if (elapse == null) throw new MissingMethodException("Missing ATS Elapse export");
    }

    private T Bind<T>(string name) where T : class
    {
        var ptr = GetProcAddress(module, name);
        return ptr == IntPtr.Zero ? null : Marshal.GetDelegateForFunctionPointer(ptr, typeof(T)) as T;
    }

    public bool Load(LoadProperties props)
    {
        Bind<Notify>("Load")?.Invoke();
        var version = Bind<Version>("GetPluginVersion");
        if (version == null || version() != 131072)
        {
            Bind<Notify>("Dispose")?.Invoke();
            throw new NotSupportedException("Expected ATS plugin version 0x20000");
        }
        // Some plugins retain the addresses between callbacks.
        panelPin = GCHandle.Alloc(panel, GCHandleType.Pinned);
        soundPin = GCHandle.Alloc(sound, GCHandleType.Pinned);
        props.Panel = panel;
        return true;
    }

    public void Unload()
    {
        // Win32PluginProxy.cs:175-188 and AtsPluginProxy.cpp:186-205
        // release the module directly on normal shutdown. Dispose is
        // reserved for version rejection. Calling it here can unload
        // DetailManager's shared SelTrac instances while still in use.
    }

    internal void Release()
    {
        if (!FreeLibrary(module)) throw new Win32Exception(Marshal.GetLastWin32Error());
        panelPin.Free();
        soundPin.Free();
    }

    public void SetVehicleSpecs(VehicleSpecs s)
    {
        Bind<SetSpec>("SetVehicleSpec")?.Invoke(new Spec {
            Brake = s.BrakeNotches, Power = s.PowerNotches, Ats = s.AtsNotch,
            B67 = s.B67Notch, Cars = s.Cars
        });
    }

    public void Initialize(InitializationModes mode) { Bind<SetInt>("Initialize")?.Invoke((int)mode); }
    public void SetReverser(int value) { Bind<SetInt>("SetReverser")?.Invoke(value); }
    public void SetPower(int value) { Bind<SetInt>("SetPower")?.Invoke(value); }
    public void SetBrake(int value) { Bind<SetInt>("SetBrake")?.Invoke(value); }
    public void KeyDown(VirtualKeys key) { Bind<SetInt>("KeyDown")?.Invoke((int)key); }
    public void KeyUp(VirtualKeys key) { Bind<SetInt>("KeyUp")?.Invoke((int)key); }
    public void HornBlow(HornTypes type) { Bind<SetInt>("HornBlow")?.Invoke((int)type); }
    public void PerformAI(AIData data) { }

    public void DoorChange(DoorStates oldState, DoorStates newState)
    {
        if (oldState == DoorStates.None && newState != DoorStates.None) Bind<Notify>("DoorOpen")?.Invoke();
        if (oldState != DoorStates.None && newState == DoorStates.None) Bind<Notify>("DoorClose")?.Invoke();
    }

    public void SetSignal(SignalData[] signals) { Bind<SetInt>("SetSignal")?.Invoke(signals[0].Aspect); }
    public void SetBeacon(BeaconData b)
    {
        Bind<SetData>("SetBeaconData")?.Invoke(new Beacon {
            Type = b.Type, Signal = b.Signal.Aspect, Distance = (float)b.Signal.Distance, Optional = b.Optional
        });
    }

    public void Elapse(ElapseData data)
    {
        // Win32PluginProxy.cs, Elapse: wrap the ATS millisecond clock every 24 days.
        const double period = 2073600000.0;
        var time = data.TotalTime.Milliseconds;
        var v = data.Vehicle;
        var r = elapse(new State {
            Location = v.Location, Speed = (float)v.Speed.KilometersPerHour,
            Time = (int)Math.Floor(time - period * Math.Floor(time / period)),
            Bc = (float)v.BcPressure, Mr = (float)v.MrPressure, Er = (float)v.ErPressure,
            Bp = (float)v.BpPressure, Sap = (float)v.SapPressure, Current = 0
        }, panel, sound);
        data.Handles.PowerNotch = r.Power;
        data.Handles.BrakeNotch = r.Brake;
        data.Handles.Reverser = r.Reverser;
        if (r.ConstantSpeed == 1 || r.ConstantSpeed == 2) data.Handles.ConstSpeed = r.ConstantSpeed == 1;
    }
}
