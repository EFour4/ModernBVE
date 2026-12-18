using System;
using System.IO;
using System.Reflection;
using OpenBveApi.Hosts;
using OpenBveApi.Interface;
using OpenBveApi.Trains;

// This worker handles one explicit configuration dialog, never a driving session.
internal sealed class InputConfig : HostInterface
{
    private InputConfig() : base(HostApplication.OpenBve) { }
    public override AbstractTrain ParseTrackFollowingObject(string objectPath, string file)
    {
        throw new NotSupportedException("No train simulation in the device configuration dialog");
    }

    internal static void Run(string plugin, string settings)
    {
        // Avoid inheriting the user's upstream FileSystem.cfg or writing its folders.
        string root = Path.GetDirectoryName(plugin);
        string config = Path.Combine(root, "input-filesystem.cfg");
        File.WriteAllText(config, "Settings=" + settings);
        var fs = OpenBveApi.FileSystem.FileSystem.FromCommandLineArgs(
            new[] { "/filesystem=" + config }, new InputConfig());
        fs.SettingsFolder = settings;
        fs.DataFolder = root;
        fs.InitialRouteFolder = fs.InitialTrainFolder = root;
        fs.RouteInstallationDirectory = fs.TrainInstallationDirectory = root;
        fs.OtherInstallationDirectory = fs.LoksimPackageInstallationDirectory = root;
        fs.LoksimDataDirectory = fs.MSTSDirectory = root;
        foreach (var type in Assembly.LoadFrom(plugin).GetTypes())
        {
            if (type.IsAbstract || !typeof(IInputDevice).IsAssignableFrom(type)) continue;
            var device = (IInputDevice)Activator.CreateInstance(type);
            if (!device.Load(fs)) throw new InvalidOperationException("Input device unavailable");
            try { device.Config(null); }
            finally { device.Unload(); }
            return;
        }
        throw new InvalidDataException("No IInputDevice in " + Path.GetFileName(plugin));
    }
}
