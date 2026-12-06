// SPDX-License-Identifier: MPL-2.0
using System;
using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;

public static class AsciiProbe
{
    static bool RangeIs(Range r, int a, int b) =>
        !r.Start.IsFromEnd && !r.End.IsFromEnd && r.Start.Value == a && r.End.Value == b;

    public static int Run()
    {
        byte[] bytes = { 9, 65, 122, 13 };
        char[] chars = { '\t', 'A', 'z', '\r' };
        byte[] lower = { 9, 97, 122, 13 };
        char[] upper = { '\t', 'A', 'Z', '\r' };
        if (!Ascii.IsValid(bytes) || !Ascii.IsValid(chars)) return 1;
        for (int i = 0; i < 256; i++)
            if (Ascii.IsValid((byte)i) != (i < 128) || Ascii.IsValid((char)i) != (i < 128)) return 2;
        if (Ascii.IsValid((char)0xD800) || !Ascii.IsValid(ReadOnlySpan<char>.Empty)) return 3;
        if (!Ascii.Equals(bytes, bytes) || !Ascii.Equals(bytes, chars) ||
            !Ascii.Equals(chars, bytes) || !Ascii.Equals(chars, chars)) return 4;
        if (!Ascii.EqualsIgnoreCase(bytes, lower) || !Ascii.EqualsIgnoreCase(lower, upper) ||
            !Ascii.EqualsIgnoreCase(upper, lower) || !Ascii.EqualsIgnoreCase(chars, upper)) return 5;
        if (Ascii.Equals(bytes, lower) || Ascii.EqualsIgnoreCase(new byte[]{91},new char[]{'{'}) ||
            Ascii.EqualsIgnoreCase(new byte[]{128},new byte[]{128}) ||
            Ascii.Equals(new char[]{'é'},new char[]{'é'}) || Ascii.Equals(bytes,chars.AsSpan(1))) return 6;
        if (!RangeIs(Ascii.Trim(bytes),1,3) || !RangeIs(Ascii.TrimStart(bytes),1,4) ||
            !RangeIs(Ascii.TrimEnd(bytes),0,3) || !RangeIs(Ascii.Trim(chars),1,3) ||
            !RangeIs(Ascii.TrimStart(chars),1,4) || !RangeIs(Ascii.TrimEnd(chars),0,3)) return 7;
        if (!RangeIs(Ascii.Trim(" \t\v\f\r\n"),6,6) || !RangeIs(Ascii.TrimEnd(" "),0,0) ||
            !RangeIs(Ascii.Trim(" \u00A0 "),1,2) || !RangeIs(Ascii.Trim(ReadOnlySpan<byte>.Empty),0,0)) return 8;

        byte[] b = new byte[6]; char[] c = new char[6]; b[5]=201; c[5]='!';
        var db=b.AsSpan(1,4); var dc=c.AsSpan(1,4);
        if (Ascii.ToLower(chars, db, out int n)!=OperationStatus.Done || n!=4 || !Ascii.Equals(db,lower)) return 9;
        if (Ascii.ToUpper(bytes,dc,out n)!=OperationStatus.Done || n!=4 || !Ascii.Equals(dc,upper)) return 10;
        if (Ascii.ToUpper(chars,db,out n)!=OperationStatus.Done || !Ascii.Equals(db,upper) ||
            Ascii.ToLower(bytes,dc,out n)!=OperationStatus.Done || !Ascii.Equals(dc,lower)) return 11;
        if (Ascii.ToUpper(bytes,db,out n)!=OperationStatus.Done || !Ascii.Equals(db,upper) ||
            Ascii.ToLower(bytes,db,out n)!=OperationStatus.Done || !Ascii.Equals(db,lower)) return 12;
        if (Ascii.ToLower(chars,dc,out n)!=OperationStatus.Done || !Ascii.Equals(dc,lower) ||
            Ascii.ToUpper(chars,dc,out n)!=OperationStatus.Done || !Ascii.Equals(dc,upper)) return 13;
        if (Ascii.ToUpperInPlace(db,out n)!=OperationStatus.Done || !Ascii.Equals(db,upper) ||
            Ascii.ToLowerInPlace(db,out n)!=OperationStatus.Done || !Ascii.Equals(db,lower) ||
            Ascii.ToLowerInPlace(dc,out n)!=OperationStatus.Done || !Ascii.Equals(dc,lower) ||
            Ascii.ToUpperInPlace(dc,out n)!=OperationStatus.Done || !Ascii.Equals(dc,upper)) return 14;
        if (Ascii.ToUtf16(bytes,dc,out n)!=OperationStatus.Done || n!=4 || !Ascii.Equals(dc,chars) ||
            Ascii.FromUtf16(chars,db,out n)!=OperationStatus.Done || n!=4 || !Ascii.Equals(db,bytes)) return 15;
        if (b[0]!=0 || b[5]!=201 || c[0]!=0 || c[5]!='!') return 16;

        byte[] invalid={97,128,98}; char[] dest={'?','?','?'};
        if (Ascii.ToUpper(invalid,dest,out n)!=OperationStatus.InvalidData || n!=1 ||
            dest[0]!='A' || dest[1]!='?' || dest[2]!='?') return 17;
        if (Ascii.ToUtf16(invalid,dest.AsSpan(0,1),out n)!=OperationStatus.DestinationTooSmall || n!=1 ||
            Ascii.ToUtf16(invalid,Span<char>.Empty,out n)!=OperationStatus.DestinationTooSmall || n!=0) return 18;
        if (Ascii.ToUpperInPlace(invalid,out n)!=OperationStatus.InvalidData || n!=1 ||
            invalid[0]!=65 || invalid[1]!=128 || invalid[2]!=98) return 19;
        n=99;
        try { Ascii.ToLower(bytes.AsSpan(1,2),bytes.AsSpan(2,2),out n); return 20; }
        catch (InvalidOperationException) { if (n!=99 || bytes[2]!=122) return 21; }
        try { Ascii.ToUpper(bytes,MemoryMarshal.Cast<byte,char>(bytes),out n); return 22; }
        catch (InvalidOperationException) { if (n!=99) return 23; }
        if (Ascii.ToUpper(bytes.AsSpan(0,2),bytes.AsSpan(2,2),out n)!=OperationStatus.Done ||
            n!=2 || bytes[2]!=9 || bytes[3]!=65) return 24;
        return 0;
    }
    public static int Main() => Run();
}
