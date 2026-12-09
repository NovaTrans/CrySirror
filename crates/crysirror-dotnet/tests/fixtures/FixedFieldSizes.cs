// SPDX-License-Identifier: MPL-2.0
using System;
using System.Runtime.InteropServices;

public static class FixedFieldSizes {
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Ansi)]
    struct Narrow { public byte Head; [MarshalAs(UnmanagedType.ByValTStr, SizeConst=130)] public string Data; public short Tail; }
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
    struct Wide { public byte Head; [MarshalAs(UnmanagedType.ByValTStr, SizeConst=3)] public string Data; public byte Tail; }
    [StructLayout(LayoutKind.Sequential, Pack=2)]
    struct Item { public byte Tag; public int Id; }
    [StructLayout(LayoutKind.Sequential)]
    struct Items { public byte Head; [MarshalAs(UnmanagedType.ByValArray, SizeConst=3)] public Item[] Data; public byte Tail; }
    [StructLayout(LayoutKind.Sequential)]
    struct Bools { public byte Head; [MarshalAs(UnmanagedType.ByValArray,SizeConst=3)] public bool[] Data; public byte Tail; }
    [StructLayout(LayoutKind.Sequential)]
    struct Shorts { public byte Head; [MarshalAs(UnmanagedType.ByValArray,SizeConst=130,ArraySubType=UnmanagedType.U2)] public ushort[] Data; public byte Tail; }
    [StructLayout(LayoutKind.Sequential)]
    struct Empty { public byte Head; [MarshalAs(UnmanagedType.ByValArray,SizeConst=0)] public int[] Data; public byte Tail; }
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
    struct EmptyText { public byte Head; [MarshalAs(UnmanagedType.ByValTStr,SizeConst=0)] public string Data; public byte Tail; }
    public static int Check(Type type) {
        try {
            return Marshal.SizeOf(type)*1000000 + Marshal.OffsetOf(type,"Data").ToInt32()*1000 + Marshal.OffsetOf(type,"Tail").ToInt32();
        } catch (ArgumentException e) {
            return e.ParamName == null ? -1 : -2;
        }
    }
    public static int[] Run() {
        return new[]{Check(typeof(Narrow)),Check(typeof(Wide)),Check(typeof(Items)),Check(typeof(Bools)),Check(typeof(Shorts)),Check(typeof(Empty)),Check(typeof(EmptyText))};
    }
    public static int Main() {foreach(int n in Run()) Console.WriteLine(n);return 0;}
}
