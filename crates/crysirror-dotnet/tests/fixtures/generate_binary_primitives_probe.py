"""Emit C# that calls every .NET 8 BinaryPrimitives overload by exact type."""
# SPDX-License-Identifier: MPL-2.0
from string import Template

types = {
    "Int16": ("short", "2"), "UInt16": ("ushort", "2"),
    "Int32": ("int", "4"), "UInt32": ("uint", "4"),
    "Int64": ("long", "8"), "UInt64": ("ulong", "8"),
    "Int128": ("Int128", "16"), "UInt128": ("UInt128", "16"),
    "IntPtr": ("nint", "IntPtr.Size"), "UIntPtr": ("nuint", "IntPtr.Size"),
    "Half": ("Half", "2"), "Single": ("float", "4"), "Double": ("double", "8")
}
print("""// SPDX-License-Identifier: MPL-2.0
using System;
using B = System.Buffers.Binary.BinaryPrimitives;
public static class BinaryPrimitivesProbe {
    static byte[] Buffer(int n, int salt) {
        var a = new byte[n];
        for (int i = 0; i < n; ++i) a[i] = unchecked((byte)(0xfd + i * 61 + salt));
        return a;
    }
    static void Require(bool ok, string label) {
        if (!ok) throw new Exception(label);
    }
""")
io = Template("""
    public static void Test${name}${endian}() {
        int n = $width;
        var from = Buffer(n+4,3);
        var dst = Buffer(n+4,7);
        var src = new ReadOnlySpan<byte>(from,1,n);
        var target = new Span<byte>(dst,2,n);
        $ty v = B.Read${name}${endian}(src);
        B.Write${name}${opposite}(target,v);
        for (int i = 0; i < n; ++i) Require(dst[2+i] == from[n-i],"opposite endian");
        Require(B.TryRead${name}${endian}(src,out v),"try read");
        Require(B.TryWrite${name}${endian}(target,v),"try write");
        for (int i = 0; i < n; ++i) Require(dst[2+i] == from[1+i],"payload");
        for (int k = 0; k < n; ++k) {
            var small = new Span<byte>(dst,2,k);
            Require(!B.TryWrite${name}${endian}(small,v),"short write");
            try { B.Write${name}${endian}(small,v); throw new Exception("write succeeded"); }
            catch (ArgumentOutOfRangeException ex) { Require(ex.ParamName == "length","write exception parameter"); }
            try { B.Read${name}${endian}(src.Slice(0,k)); throw new Exception("read succeeded"); }
            catch (ArgumentOutOfRangeException ex) { Require(ex.ParamName == "length","read exception parameter"); }
            Require(!B.TryRead${name}${endian}(src.Slice(0,k),out $ty zero),"short read");
            byte[] cleared=Buffer(n,17);
            B.Write${name}${endian}(cleared,zero);
            for (int i=0;i<n;++i) Require(cleared[i]==0 && dst[2+i]==from[1+i],"short buffer mutation");
        }
        byte[] guards=Buffer(n+4,7);
        Require(dst[0]==guards[0] && dst[1]==guards[1] && dst[n+2]==guards[n+2] && dst[n+3]==guards[n+3],"write guard");
    }""")
reverse = Template("""
    public static void Reverse$name() {
        int n = $width;
        for (int shift=-1;shift<=1;++shift) {
            var values=new ${ty}[6];
            var original=new byte[6][];
            for(int i=0;i<6;++i) {
                original[i]=Buffer(n,27*i);
                values[i]=B.Read${name}LittleEndian(original[i]);
            }
            var source=new ReadOnlySpan<$ty>(values,1,4);
            var dest=new Span<$ty>(values,1+shift,4);
            for(int i=0;i<4;++i) {
                $ty reversed=B.ReverseEndianness(values[1+i]);
                var raw=new byte[n];
                B.Write${name}BigEndian(raw,reversed);
                for(int j=0;j<n;++j) Require(raw[j]==original[1+i][j],"scalar reverse");
            }
            try { B.ReverseEndianness(source,dest.Slice(0,3)); throw new Exception("short reverse succeeded"); }
            catch(ArgumentException ex) { Require(ex.ParamName=="destination","reverse exception parameter"); }
            B.ReverseEndianness(source,dest);
            for(int i=0;i<6;++i) {
                var raw=new byte[n]; B.Write${name}LittleEndian(raw,values[i]);
                bool changed=i>=1+shift && i<5+shift;
                for(int j=0;j<n;++j) Require(raw[j]==(changed?original[i-shift][n-1-j]:original[i][j]),"overlap or guard");
            }
        }
    }""")
methods = []
for name, (ty, width) in types.items():
    for endian, opposite in [("BigEndian","LittleEndian"),("LittleEndian","BigEndian")]:
        print(io.substitute(**locals()))
        methods.append("Test" + name + endian)
    if name not in ("Half","Single","Double"):
        print(reverse.substitute(**locals()))
        methods.append("Reverse" + name)
print("    public static int Main() {")
print('        Require(B.ReverseEndianness((byte)245)==245 && B.ReverseEndianness((sbyte)-12)==-12,"byte identity");')
for method in methods:
    print("        " + method + "();")
print("        return 0;\n    }\n}")
