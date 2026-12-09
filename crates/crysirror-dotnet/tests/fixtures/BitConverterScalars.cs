// SPDX-License-Identifier: MPL-2.0
using System;

public static class BitConverterScalars
{
    // All three forms see the same unaligned bytes. TryWriteBytes must leave
    // neighbouring bytes intact and the undersized span completely untouched.
    delegate bool Writer<T>(Span<byte> span, T value);
    delegate T Reader<T>(ReadOnlySpan<byte> span);
    static bool Check<T>(T value, byte[] data, Writer<T> write, Reader<T> read,
        Func<byte[], int, T> readArray, Func<T, ulong> bits)
    {
        byte[] dest = new byte[data.Length + 3];
        for (int i = 0; i < dest.Length; i++) dest[i] = 0xa5;
        if (write(new Span<byte>(dest, 1, data.Length - 1), value)) return false;
        for (int i = 0; i < dest.Length; i++) if (dest[i] != 0xa5) return false;
        if (!write(new Span<byte>(dest, 1, data.Length), value)) return false;
        for (int i = 0; i < data.Length; i++) if (dest[1+i] != data[i]) return false;
        if (dest[0] != 0xa5 || dest[data.Length+1] != 0xa5 || dest[data.Length+2] != 0xa5) return false;
        return bits(readArray(dest, 1)) == bits(value) && bits(read(new ReadOnlySpan<byte>(dest, 1, data.Length))) == bits(value);
    }

    public static int Main()
    {
        bool vBoolean = true;
        if (!Check<bool>(vBoolean, BitConverter.GetBytes(vBoolean), (s,x) => BitConverter.TryWriteBytes(s,x),
            s => BitConverter.ToBoolean(s), (a,i) => BitConverter.ToBoolean(a,i), x => x ? 1UL : 0UL)) return 1;
        char vChar = '\ud800';
        if (!Check<char>(vChar, BitConverter.GetBytes(vChar), (s,x) => BitConverter.TryWriteBytes(s,x),
            s => BitConverter.ToChar(s), (a,i) => BitConverter.ToChar(a,i), x => x)) return 2;
        short vInt16 = -12345;
        if (!Check<short>(vInt16, BitConverter.GetBytes(vInt16), (s,x) => BitConverter.TryWriteBytes(s,x),
            s => BitConverter.ToInt16(s), (a,i) => BitConverter.ToInt16(a,i), x => (ushort)x)) return 3;
        ushort vUInt16 = 0xf001;
        if (!Check<ushort>(vUInt16, BitConverter.GetBytes(vUInt16), (s,x) => BitConverter.TryWriteBytes(s,x),
            s => BitConverter.ToUInt16(s), (a,i) => BitConverter.ToUInt16(a,i), x => x)) return 4;
        int vInt32 = unchecked((int)0x81234567);
        if (!Check<int>(vInt32, BitConverter.GetBytes(vInt32), (s,x) => BitConverter.TryWriteBytes(s,x),
            s => BitConverter.ToInt32(s), (a,i) => BitConverter.ToInt32(a,i), x => (uint)x)) return 5;
        uint vUInt32 = 0xf1234567U;
        if (!Check<uint>(vUInt32, BitConverter.GetBytes(vUInt32), (s,x) => BitConverter.TryWriteBytes(s,x),
            s => BitConverter.ToUInt32(s), (a,i) => BitConverter.ToUInt32(a,i), x => x)) return 6;
        long vInt64 = -91827364554637281L;
        if (!Check<long>(vInt64, BitConverter.GetBytes(vInt64), (s,x) => BitConverter.TryWriteBytes(s,x),
            s => BitConverter.ToInt64(s), (a,i) => BitConverter.ToInt64(a,i), x => (ulong)x)) return 7;
        ulong vUInt64 = 0x8877665544332211UL;
        if (!Check<ulong>(vUInt64, BitConverter.GetBytes(vUInt64), (s,x) => BitConverter.TryWriteBytes(s,x),
            s => BitConverter.ToUInt64(s), (a,i) => BitConverter.ToUInt64(a,i), x => x)) return 8;
        float vSingle = BitConverter.UInt32BitsToSingle(0xffc12345U);
        if (!Check<float>(vSingle, BitConverter.GetBytes(vSingle), (s,x) => BitConverter.TryWriteBytes(s,x),
            s => BitConverter.ToSingle(s), (a,i) => BitConverter.ToSingle(a,i), x => BitConverter.SingleToUInt32Bits(x))) return 9;
        double vDouble = BitConverter.UInt64BitsToDouble(0xfff8123456789abcUL);
        if (!Check<double>(vDouble, BitConverter.GetBytes(vDouble), (s,x) => BitConverter.TryWriteBytes(s,x),
            s => BitConverter.ToDouble(s), (a,i) => BitConverter.ToDouble(a,i), x => BitConverter.DoubleToUInt64Bits(x))) return 10;
        if (BitConverter.SingleToInt32Bits(BitConverter.Int32BitsToSingle(int.MinValue)) != int.MinValue) return 11;
        if (BitConverter.DoubleToInt64Bits(BitConverter.Int64BitsToDouble(long.MinValue)) != long.MinValue) return 12;
        byte[] values = { 0, 0x0f, 0xa0, 0xff };
        if (BitConverter.ToString(values) != "00-0F-A0-FF" || BitConverter.ToString(values, 2) != "A0-FF"
            || BitConverter.ToString(values, 1, 2) != "0F-A0" || BitConverter.ToString(values, 1, 0) != "") return 13;
        if (!BitConverter.ToBoolean(values, 3)) return 14;
        try { BitConverter.ToString(values, -1, -1); return 15; }
        catch (ArgumentOutOfRangeException e) { if (e.ParamName != "startIndex") return 16; }
        try { BitConverter.ToString(values, 1, -1); return 17; }
        catch (ArgumentOutOfRangeException e) { if (e.ParamName != "length") return 18; }
        try { BitConverter.ToString(values, 2, 3); return 19; }
        catch (ArgumentException e) { if (e.ParamName != "value") return 20; }
        return 0;
    }
}
