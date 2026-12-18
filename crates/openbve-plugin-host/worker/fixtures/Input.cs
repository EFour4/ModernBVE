using System;
using System.IO;
using System.Windows.Forms;
using OpenBveApi.Interface;
using OpenBveApi.Runtime;

[assembly: System.Reflection.AssemblyTitle("Test input")]
[assembly: System.Reflection.AssemblyCompany("ModernBVE")]
[assembly: System.Reflection.AssemblyFileVersion("1.0.0.0")]

public sealed class TestInput : IInputDevice
{
    private string log;
    public event EventHandler<InputEventArgs> KeyDown { add { } remove { } }
    public event EventHandler<InputEventArgs> KeyUp { add { } remove { } }
    public InputControl[] Controls { get { return new InputControl[0]; } }
    public bool Load(OpenBveApi.FileSystem.FileSystem fs)
    {
        log = Path.Combine(fs.SettingsFolder, "input-test.txt");
        File.WriteAllText(log, "Load");
        return true;
    }
    public void Config(IWin32Window owner) { File.AppendAllText(log, " Config"); }
    public void Unload() { File.AppendAllText(log, " Unload"); }
    public void SetMaxNotch(int power, int brake) { }
    public void SetElapseData(ElapseData data) { }
    public void OnUpdateFrame() { }
}
