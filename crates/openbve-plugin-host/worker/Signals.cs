using System;
using System.Collections.Generic;
using System.IO;
using RouteManager2;
using RouteManager2.SignalManager;
using TrainManager;

// Managed wayside controllers use the simulator section array directly.
// Keep the mirror in the isolated worker. Only return authored aspect numbers.
internal static class Wayside
{
    private static Section[] sections;
    private static int[] initial;

    public static void Create(BinaryReader r)
    {
        var list = new List<Section>();
        var previous = new Section(0, new[] { new SectionAspect(0, 0), new SectionAspect(4, double.PositiveInfinity) }, SectionType.IndexBased);
        list.Add(previous);
        while (r.BaseStream.Position < r.BaseStream.Length)
        {
            double position = r.ReadDouble();
            var type = (SectionType)r.ReadInt32();
            int count = r.ReadInt32();
            if (count <= 0 || count > (r.BaseStream.Length - r.BaseStream.Position) / 12)
                throw new InvalidDataException("Invalid section");
            var aspects = new SectionAspect[count];
            for (int i = 0; i < count; i++) aspects[i] = new SectionAspect(r.ReadInt32(), r.ReadDouble());
            var current = new Section(position, aspects, type, previous);
            previous.NextSection = current;
            previous = current;
            list.Add(current);
        }
        sections = list.ToArray();
        initial = new int[sections.Length];
        TrainManagerBase.CurrentRoute = new CurrentRoute(null, null) { Sections = sections };
    }

    public static void Refresh(BinaryReader r)
    {
        for (int i = 1; i < sections.Length; i++)
        {
            int number = r.ReadInt32();
            initial[i] = Array.FindIndex(sections[i].Aspects, a => a.Number == number);
        }
    }

    public static void Begin(double seconds)
    {
        if (sections == null) return;
        TrainManagerBase.CurrentRoute.SecondsSinceMidnight = seconds;
        for (int i = 0; i < sections.Length; i++) sections[i].CurrentAspect = initial[i];
    }

    public static void Finish(BinaryWriter w)
    {
        if (sections == null) return;
        for (int i = 1; i < sections.Length; i++)
        {
            int index = sections[i].CurrentAspect;
            if (index == initial[i]) continue;
            if (index < 0 || index >= sections[i].Aspects.Length)
                throw new InvalidDataException("Plugin returned invalid aspect");
            w.Write(i - 1);
            w.Write(sections[i].Aspects[index].Number);
        }
    }
}
