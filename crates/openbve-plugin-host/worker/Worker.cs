using OpenBveApi.Runtime;
using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;

// One DLL per process. The simulator owns the watchdog and the process lifetime.
internal sealed class Worker
{
    private const int Limit = 1024 * 1024;
    private readonly string path, trainFolder;
    private readonly int[] sounds = new int[256];
    private readonly Playback[] playing = new Playback[256];
    private readonly List<Station> stations = new List<Station>();
    private int[] panel;
    private IRuntime plugin;
    private int next = 0;

    [DllImport("kernel32")]
    private static extern IntPtr GetStdHandle(int id);
    [DllImport("kernel32")]
    private static extern bool SetStdHandle(int id, IntPtr handle);
    [DllImport("kernel32")]
    private static extern uint SetErrorMode(uint mode);

    [STAThread]
    private static int Main(string[] args)
    {
#if INPUT_CONFIG
        if (args.Length == 3 && args[0] == "--input-config")
        {
            try { InputConfig.Run(FrameworkPath(args[1]), FrameworkPath(args[2])); return 0; }
            catch (Exception ex) { Console.Error.WriteLine(ex); return 1; }
        }
#endif
        if (args.Length < 1 || args.Length > 2 || IntPtr.Size != 4) return 2;
        SetErrorMode(0x0001 | 0x0002 | 0x8000); // Avoid interactive crash / missing DLL dialogs
        var input = new BinaryReader(Console.OpenStandardInput());
        var output = new BinaryWriter(Console.OpenStandardOutput());
        Console.SetOut(Console.Error);
        SetStdHandle(-11, GetStdHandle(-12)); // Keep native printf off the protocol pipe.
        if (Environment.GetEnvironmentVariable("OPENBVE_ATS_DIAGNOSTICS") == "1")
            AppDomain.CurrentDomain.FirstChanceException += (sender, args2) =>
                Console.Error.WriteLine("ATS managed exception: " + args2.Exception);
        try
        {
            return new Worker(args).Run(input, output);
        }
        catch (EndOfStreamException) { return 1; }
        catch (Exception ex) { Console.Error.WriteLine(ex); return 1; }
    }

    private Worker(string[] args)
    {
        for (int i = 0; i < sounds.Length; ++i) sounds[i] = -10000;
        path = FrameworkPath(args[0]);
        trainFolder = args.Length == 2 ? FrameworkPath(args[1]) : Path.GetDirectoryName(path);
    }

    // Rust canonicalization yields verbatim Win32 paths. Framework's legacy
    // Path.GetFullPath rejects the '?' before it attempts to load the assembly.
    private static string FrameworkPath(string value)
    {
        if (value.StartsWith(@"\\?\UNC\", StringComparison.OrdinalIgnoreCase))
            value = @"\\" + value.Substring(8);
        else if (value.StartsWith(@"\\?\", StringComparison.Ordinal) && value.Length >= 7 && value[5] == ':')
            value = value.Substring(4);
        return Path.GetFullPath(value);
    }

    private int Run(BinaryReader input, BinaryWriter output)
    {
        while (true)
        {
            int length = input.ReadInt32();
            if (length < 5 || length > Limit) return 1;
            byte[] frame = input.ReadBytes(length);
            if (frame.Length != length) return 1;
            using (var r = new BinaryReader(new MemoryStream(frame)))
            using (var body = new MemoryStream())
            using (var w = new BinaryWriter(body))
            {
                uint sequence = r.ReadUInt32();
                byte op = r.ReadByte();
                w.Write(sequence);
                w.Write((byte)0);
                try
                {
                    Dispatch(op, r, w);
                    if (r.BaseStream.Position != length) throw new InvalidDataException("Trailing request bytes");
                }
                catch (Exception ex)
                {
                    body.Position = 4;
                    w.Write((byte)1);
                    string reason = ex.GetBaseException().Message;
                    w.Write(Encoding.UTF8.GetBytes(reason.Substring(0, Math.Min(4096, reason.Length))));
                    Send(output, body);
                    return 1;
                }
                Send(output, body);
                if (op == 13)
                {
                    // The managed callback has returned. Native Release is a
                    // process teardown operation, not an ATS callback. Flush the
                    // final response before entering arbitrary DLL detach code.
                    if (plugin is Native native) native.Release();
                    return 0;
                }
            }
        }
    }

    private static void Send(BinaryWriter output, MemoryStream body)
    {
        int size = (int)body.Position;
        output.Write(size);
        output.Write(body.GetBuffer(), 0, size);
        output.Flush();
    }

    private IRuntime Resolve()
    {
        using (var image = new PreferredImage(path))
        {
            try { AssemblyName.GetAssemblyName(path); }
            catch (BadImageFormatException) { return new Native(path, sounds, image); }
        }
        foreach (Type type in Assembly.LoadFrom(path).GetTypes())
            if (!type.IsAbstract && typeof(IRuntime).IsAssignableFrom(type))
                return (IRuntime)Activator.CreateInstance(type);
        throw new TypeLoadException("No concrete OpenBveApi.Runtime.IRuntime implementation");
    }

    private void Load()
    {
        // DetailManager loads SelTrac in this process. A managed bridge
        // running TGMTWin32Host.exe has a separate address space.
        string alias = Path.Combine(Path.GetDirectoryName(path), "kcrwr_seltrac.dll");
        using (var nested = String.Equals(Path.GetFileName(path), "DetailManager.dll", StringComparison.OrdinalIgnoreCase)
            ? new PreferredImage(alias) : null)
        {
            plugin = Resolve();
            LoadPlugin(nested);
        }
    }

    private void LoadPlugin(PreferredImage nested)
    {
        var props = new LoadProperties(Path.GetDirectoryName(path), trainFolder, Play,
            (i, v, p, loop, car) => Play(i, v, p, loop),
            (i, v, p, loop, cars) => Array.ConvertAll(cars, car => Play(i, v, p, loop)),
            (message, color, time) => Console.Error.WriteLine(message),
            (score, message, color, time) => Console.Error.WriteLine(message),
            (left, right) => Console.Error.WriteLine("Plugin requested door opening"),
            (left, right) => Console.Error.WriteLine("Plugin requested door closing"));
        nested?.Dispose();
        try
        {
            if (!plugin.Load(props)) throw new InvalidOperationException(props.FailureReason ?? "Plugin rejected Load");
        }
        finally { nested?.Report(); }
        panel = props.Panel ?? new int[0];
        if (panel.Length > (Limit - 5 - 29 - sounds.Length * 4) / 4)
            throw new InvalidDataException("Panel exceeds frame limit");
    }

    private void Dispatch(byte op, BinaryReader r, BinaryWriter w)
    {
        if (next < 3 ? op != next : op < 2) throw new InvalidDataException("Invalid plugin lifecycle");
        switch (op)
        {
            case 0: Load(); next = 1; break;
            case 1:
                plugin.SetVehicleSpecs(new VehicleSpecs(r.ReadInt32(), (BrakeTypes)r.ReadInt32(),
                    r.ReadInt32(), r.ReadInt32() != 0, r.ReadInt32() != 0, r.ReadInt32(), r.ReadInt32()));
                next = 2;
                break;
            case 2: plugin.Initialize((InitializationModes)r.ReadInt32()); next = 3; break;
            case 3: plugin.SetPower(r.ReadInt32()); break;
            case 4: plugin.SetBrake(r.ReadInt32()); break;
            case 5: plugin.SetReverser(r.ReadInt32()); break;
            case 6: plugin.KeyDown((VirtualKeys)r.ReadInt32()); break;
            case 7: plugin.KeyUp((VirtualKeys)r.ReadInt32()); break;
            case 8: plugin.HornBlow((HornTypes)r.ReadInt32()); break;
            case 9: plugin.DoorChange((DoorStates)r.ReadInt32(), (DoorStates)r.ReadInt32()); break;
            case 10:
                int count = r.ReadInt32();
                if (count <= 0 || count > (Limit - 9) / 12) throw new InvalidDataException("Invalid signal count");
                var signals = new SignalData[count];
                for (int i = 0; i < count; i++) signals[i] = new SignalData(r.ReadInt32(), r.ReadDouble());
                plugin.SetSignal(signals);
                break;
            case 11:
                plugin.SetBeacon(new BeaconData(r.ReadInt32(), r.ReadInt32(), new SignalData(r.ReadInt32(), r.ReadDouble())));
                break;
            case 12: Elapse(r, w); break;
            case 13: plugin.Unload(); break;
            case 15:
            case 16:
#if ROUTE_SECTIONS
                if (!(plugin is Native))
                {
                    if (op == 15) Wayside.Create(r);
                    else Wayside.Refresh(r);
                    break;
                }
#endif
                r.BaseStream.Position = r.BaseStream.Length;
                break;
            case 14:
                int stationCount = r.ReadInt32();
                if (stationCount < 0 || stationCount > Limit / 80)
                    throw new InvalidDataException("Invalid station count");
                stations.Clear();
                for (int i = 0; i < stationCount; ++i)
                {
                    int length = r.ReadInt32();
                    if (length < 0 || length > r.BaseStream.Length - r.BaseStream.Position)
                        throw new InvalidDataException("Invalid station name");
                    stations.Add(new Station {
                        Name = Encoding.UTF8.GetString(r.ReadBytes(length)),
                        ArrivalTime = r.ReadDouble(), DepartureTime = r.ReadDouble(),
                        StopTime = r.ReadDouble(), DefaultTrackPosition = r.ReadDouble(),
                        StopPosition = r.ReadDouble(), ForwardTolerance = r.ReadDouble(),
                        BackwardTolerance = r.ReadDouble(), ForceStopSignal = r.ReadInt32() != 0,
                        OpenLeftDoors = r.ReadInt32() != 0, OpenRightDoors = r.ReadInt32() != 0,
                        StopMode = (StationStopMode)r.ReadInt32(), Type = (StationType)r.ReadInt32()
                    });
                }
                break;
            default: throw new InvalidDataException("Unknown plugin opcode");
        }
    }

    private void Elapse(BinaryReader r, BinaryWriter w)
    {
        var vehicle = new VehicleState(r.ReadDouble(), new Speed(r.ReadDouble()),
            r.ReadDouble(), r.ReadDouble(), r.ReadDouble(), r.ReadDouble(), r.ReadDouble(),
            r.ReadDouble(), r.ReadDouble(), r.ReadDouble());
        var total = new Time(r.ReadDouble());
        var elapsed = new Time(r.ReadDouble());
        double rear = r.ReadDouble();
        var preceding = new PrecedingVehicleState(rear, rear - vehicle.Location, new Speed(r.ReadDouble()));
        var interlock = (DoorInterlockStates)r.ReadInt32();
        var handles = new Handles(r.ReadInt32(), r.ReadInt32(), r.ReadInt32(), r.ReadInt32(),
            r.ReadInt32() != 0, r.ReadInt32() != 0);
        var data = new ElapseData(vehicle, preceding, handles, interlock, 0,
            total, elapsed, stations, CameraViewMode.NotDefined, "en-US", 0);
#if ROUTE_SECTIONS
        Wayside.Begin(total.Seconds);
#endif
        plugin.Elapse(data);
        var h = data.Handles;
        w.Write(h.Reverser);
        w.Write(h.PowerNotch);
        w.Write(h.BrakeNotch);
        w.Write(h.LocoBrakeNotch);
        w.Write(h.ConstSpeed ? 1 : 0);
        w.Write(h.HoldBrake ? 1 : 0);
        w.Write(panel.Length);
        foreach (int lamp in panel) w.Write(lamp);
        for (int i = 0; i < sounds.Length; i++)
        {
            var handle = playing[i];
            if (handle != null)
            {
                sounds[i] = handle.Instruction;
                if (handle.Stopped || !handle.Looping)
                {
                    handle.Stop();
                    playing[i] = null;
                }
            }
            w.Write(sounds[i]);
            if (sounds[i] == 1) sounds[i] = 2;
        }
        w.Write(data.DisableTimeAcceleration);
        w.Write((byte)data.DoorInterlockState);
#if ROUTE_SECTIONS
        Wayside.Finish(w);
#endif
    }

    private SoundHandle Play(int index, double volume, double pitch, bool looped)
    {
        if (index < 0 || index >= sounds.Length) return null;
        playing[index]?.Stop();
        return playing[index] = new Playback(volume, pitch, looped);
    }

    // TrainManager/SafetySystems/Plugin/Plugin.SoundInstructions.cs
    private sealed class Playback : SoundHandle
    {
        internal readonly bool Looping;
        internal Playback(double volume, double pitch, bool looped)
        {
            MyValid = true;
            Volume = volume;
            Pitch = pitch;
            Looping = looped;
        }
        internal int Instruction
        {
            get
            {
                if (Stopped) return -10000;
                if (!Looping) return 1;
                return (int)(Math.Max(0, Math.Min(1, Volume)) * 10000) - 10000;
            }
        }
    }
}
