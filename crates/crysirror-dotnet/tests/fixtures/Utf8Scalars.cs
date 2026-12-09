// SPDX-License-Identifier: MPL-2.0
using System;
using System.Buffers;
using System.Buffers.Text;

// Each overload runs against the same spans and guarded destination arrays.
public static class Utf8Scalars {
    static long Mix(long h, long x) => unchecked((h ^ x) * 1099511628211L);
    static bool Format(int kind, ulong x, Span<byte> dest, out int count, StandardFormat format) {
        switch (kind) {
            case 0: return Utf8Formatter.TryFormat(x != 0, dest, out count, format);
            case 1: return Utf8Formatter.TryFormat((byte)x, dest, out count, format);
            case 2: return Utf8Formatter.TryFormat((sbyte)x, dest, out count, format);
            case 3: return Utf8Formatter.TryFormat((short)x, dest, out count, format);
            case 4: return Utf8Formatter.TryFormat((ushort)x, dest, out count, format);
            case 5: return Utf8Formatter.TryFormat((int)x, dest, out count, format);
            case 6: return Utf8Formatter.TryFormat((uint)x, dest, out count, format);
            case 7: return Utf8Formatter.TryFormat((long)x, dest, out count, format);
            case 8: return Utf8Formatter.TryFormat((ulong)x, dest, out count, format);
            default: throw new ArgumentException();
        }
    }
    static bool Parse(int kind, ReadOnlySpan<byte> src, ref ulong x, ref int count, char format) {
        switch (kind) {
            case 0: { bool ok = Utf8Parser.TryParse(src, out bool value, out count, format); x = value ? 1UL : 0UL; return ok; }
            case 1: { bool ok = Utf8Parser.TryParse(src, out byte value, out count, format); x = (ulong)value; return ok; }
            case 2: { bool ok = Utf8Parser.TryParse(src, out sbyte value, out count, format); x = (ulong)value; return ok; }
            case 3: { bool ok = Utf8Parser.TryParse(src, out short value, out count, format); x = (ulong)value; return ok; }
            case 4: { bool ok = Utf8Parser.TryParse(src, out ushort value, out count, format); x = (ulong)value; return ok; }
            case 5: { bool ok = Utf8Parser.TryParse(src, out int value, out count, format); x = (ulong)value; return ok; }
            case 6: { bool ok = Utf8Parser.TryParse(src, out uint value, out count, format); x = (ulong)value; return ok; }
            case 7: { bool ok = Utf8Parser.TryParse(src, out long value, out count, format); x = (ulong)value; return ok; }
            case 8: { bool ok = Utf8Parser.TryParse(src, out ulong value, out count, format); x = (ulong)value; return ok; }
            default: throw new ArgumentException();
        }
    }
    public static long Formats(int kind) {
        long h = 17;
        foreach (ulong bits in new ulong[]{0,1,127,32768,0x80000000UL,0x8000000000000000UL,12345678,ulong.MaxValue})
        foreach (char s in "\0DdGgNnXxRrlB")
        foreach (byte p in new byte[]{255,0,3,99})
        foreach (int cap in new int[]{0,5,124}) {
            var dst = new byte[cap+2];
            for(int j=0;j<dst.Length;++j) dst[j]=(byte)(195+j);
            int count = 81, status;
            try {status = Format(kind,bits,new Span<byte>(dst,1,cap),out count,new StandardFormat(s,p)) ? 1 : 0;}
            catch (FormatException) {status = -1;}
            catch (NotSupportedException) {status = -2;}
            h=Mix(Mix(h,count),status);
            foreach (byte b in dst) h=Mix(h,b);
        }
        return h;
    }
    public static long Parses(int kind) {
        long h=19;
        foreach (char f in "\0DdGgNnXxRrlB")
        foreach (string s in new string[]{"", " ", "7","-0","-1","+1","001q","0xff","+.0","-.",".","000.","1.1","1.000x","1,.0",",1","1,,23,","1.,","1,000","+000,000,","-1,234.00","T","true!","FalSE"," fAlSe","truf","255","256","-128","-129","65536","2147483648","-2147483649","4294967295","18446744073709551615","18446744073709551616","-9223372036854775808","-9223372036854775809","ffffffffffffffff","00000000000000000001","001ff"}) {
            byte[] bytes = new byte[s.Length+2];
            for(int j=0;j<s.Length;++j) bytes[j+1]=(byte)s[j];
            int count=88, status;
            ulong x=71;
            try {status=Parse(kind,new ReadOnlySpan<byte>(bytes,1,s.Length),ref x,ref count,f)?1:0;}
            catch (FormatException) {status=-1;}
            h=Mix(Mix(Mix(h,count),(long)x),status);
        }
        return h;
    }
    public static int Main() {
        for(int i=0;i<9;++i) {Console.WriteLine(Formats(i));Console.WriteLine(Parses(i));}
        return 0;
    }
}
