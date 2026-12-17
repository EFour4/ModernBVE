using System;
using System.IO;
using System.Runtime.InteropServices;

// Best effort only. The OS loader decides the final address, including ASLR.
internal sealed class PreferredImage : IDisposable
{
    [DllImport("kernel32")]
    private static extern IntPtr VirtualAlloc(IntPtr address, UIntPtr bytes, uint type, uint protection);
    [DllImport("kernel32", SetLastError = true)]
    private static extern bool VirtualFree(IntPtr address, UIntPtr bytes, uint type);
    [DllImport("kernel32", CharSet = CharSet.Unicode)]
    private static extern IntPtr GetModuleHandle(string path);

    private readonly string path;
    private readonly uint preferred;
    private readonly bool reserved;
    private IntPtr allocation;

    internal PreferredImage(string file)
    {
        path = file;
        if (!File.Exists(file)) return;
        using (var reader = new BinaryReader(File.OpenRead(file)))
        {
            // winnt.h IMAGE_DOS_HEADER and IMAGE_NT_HEADERS32. Do not
            // reserve for managed assemblies, non-x86 or truncated files.
            var stream = reader.BaseStream;
            if (stream.Length < 64 || reader.ReadUInt16() != 0x5A4D) return;
            stream.Position = 60;
            long nt = reader.ReadUInt32();
            if (nt < 64 || nt + 24 > stream.Length) return;
            stream.Position = nt;
            if (reader.ReadUInt32() != 0x4550 || reader.ReadUInt16() != 0x14c) return;
            stream.Position = nt + 20;
            int length = reader.ReadUInt16();
            long optional = nt + 24;
            if (length < 96 || optional + length > stream.Length ||
                (reader.ReadUInt16() & 0x2000) == 0 || reader.ReadUInt16() != 0x10b) return;
            if (length >= 216)
            {
                stream.Position = optional + 208;
                if (reader.ReadUInt32() != 0) return;
            }
            stream.Position = optional + 28;
            preferred = reader.ReadUInt32();
            stream.Position = optional + 56;
            uint size = reader.ReadUInt32();
            if (preferred == 0 || (preferred & 0xffff) != 0 || size == 0 ||
                size > 0x10000000 || preferred + (long)size > 0x7fff0000) return;
            // MEM_RESERVE, PAGE_NOACCESS. Fails atomically if occupied.
            allocation = VirtualAlloc((IntPtr)(int)preferred, (UIntPtr)size, 0x2000, 1);
            reserved = allocation != IntPtr.Zero;
        }
    }

    public void Dispose()
    {
        if (allocation == IntPtr.Zero) return;
        if (!VirtualFree(allocation, UIntPtr.Zero, 0x8000)) // MEM_RELEASE
            throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        allocation = IntPtr.Zero;
    }

    internal void Report()
    {
        if (preferred == 0) return;
        var actual = GetModuleHandle(path);
        Console.Error.WriteLine("ATS {0} preferred=0x{1:X8} actual={2} reserved={3}",
            Path.GetFileName(path), preferred, actual == IntPtr.Zero ? "unloaded" :
            "0x" + actual.ToInt32().ToString("X8"), reserved);
    }
}
