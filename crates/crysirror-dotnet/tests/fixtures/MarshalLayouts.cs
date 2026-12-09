// SPDX-License-Identifier: MPL-2.0
using System;
using System.Runtime.InteropServices;

public static class MarshalLayouts {
    [StructLayout(LayoutKind.Sequential, Pack=2)]
    struct Pair { public byte B; public bool Flag; public char C; public short S; }
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
    struct Wide { public byte B; public char C; public Guid Id; public long L; }
    [StructLayout(LayoutKind.Explicit, Size=17)]
    struct Union { [FieldOffset(0)] public int Number; [FieldOffset(0)] public float Alias; [FieldOffset(6)] public Pair Nested; }
    [StructLayout(LayoutKind.Sequential)]
    struct Marshaled { [MarshalAs(UnmanagedType.I1)] public bool Small; public bool Large; public byte Tail; }
    static long Mix(long h,int n) => unchecked(h*16777619+n);

    public static long Sizes() {
        long h=17;
        foreach (Type t in new Type[]{typeof(void),typeof(byte),typeof(sbyte),typeof(short),typeof(char),typeof(bool),typeof(float),
                    typeof(IntPtr),typeof(Guid),typeof(decimal),typeof(Pair),typeof(Wide),typeof(Union),typeof(Marshaled)})
            h=Mix(h,Marshal.SizeOf(t));
        foreach(object o in new object[]{(byte)5,(sbyte)-1,(short)-2,'字',true,2.0f,new Pair(),new Wide(),new Union(),new Marshaled()})
            h=Mix(h,Marshal.SizeOf(o));
        return Mix(Mix(Mix(Mix(h,Marshal.SizeOf<Wide>()),Marshal.SizeOf<Pair>(new Pair())),Marshal.SizeOf<char>('X')),Marshal.SizeOf<short>());
    }

    public static long Offsets() {
        long h=19;
        foreach(string f in new string[]{"B","Flag","C","S"}) h=Mix(h,Marshal.OffsetOf(typeof(Pair),f).ToInt32());
        foreach(string f in new string[]{"B","C","Id","L"}) h=Mix(h,Marshal.OffsetOf<Wide>(f).ToInt32());
        foreach(string f in new string[]{"Number","Alias","Nested"}) h=Mix(h,Marshal.OffsetOf<Union>(f).ToInt32());
        foreach(string f in new string[]{"Small","Large","Tail"}) h=Mix(h,Marshal.OffsetOf<Marshaled>(f).ToInt32());
        return h;
    }

    public static int Errors() {
        int ok=0;
        try {Marshal.SizeOf((Type)null);} catch(ArgumentNullException e) { if(e.ParamName=="t") ok|=1; }
        try {Marshal.SizeOf((object)null);} catch(ArgumentNullException e) { if(e.ParamName=="structure") ok|=2; }
        try {Marshal.OffsetOf<Pair>("missing");} catch(ArgumentException e) { if(e.ParamName=="fieldName") ok|=4; }
        try {Marshal.OffsetOf<Pair>(null);} catch(ArgumentNullException e) { if(e.ParamName=="name") ok|=8; }
        try {Marshal.SizeOf(typeof(string));} catch(ArgumentException e) {if(e.ParamName==null) ok|=16;}
        return ok;
    }
    public static int Main() {
        Console.WriteLine(Sizes());Console.WriteLine(Offsets());Console.WriteLine(Errors());return 0;
    }
}
