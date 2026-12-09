// SPDX-License-Identifier: MPL-2.0
using System;

public static class HalfBitConverter
{
    public static int AllPatterns()
    {
        for (int i = 0; i <= ushort.MaxValue; i++)
        {
            ushort bits = (ushort)i;
            short signed = unchecked((short)i);
            if (BitConverter.HalfToUInt16Bits(BitConverter.Int16BitsToHalf(signed)) != bits) return 1;
            if (BitConverter.HalfToInt16Bits(BitConverter.UInt16BitsToHalf(bits)) != signed) return 2;
        }
        return 0;
    }

    public static int Buffers()
    {
        ushort[] cases = { 0, 0x8000, 1, 0x3c00, 0x7c00, 0xfc00, 0x7e57, 0xfd23 };
        foreach (ushort bits in cases)
        {
            Half value = BitConverter.UInt16BitsToHalf(bits);
            byte[] bytes = BitConverter.GetBytes(value);
            if (bytes.Length != 2 || BitConverter.ToUInt16(bytes, 0) != bits) return 3;
            byte[] dest = { 11, 22, 33, 44 };
            if (BitConverter.TryWriteBytes(new Span<byte>(dest, 1, 1), value)) return 4;
            if (dest[0] != 11 || dest[1] != 22 || dest[2] != 33 || dest[3] != 44) return 5;
            if (!BitConverter.TryWriteBytes(new Span<byte>(dest, 1, 2), value)) return 6;
            if (dest[0] != 11 || dest[3] != 44 || dest[1] != bytes[0] || dest[2] != bytes[1]) return 7;
            if (BitConverter.HalfToUInt16Bits(BitConverter.ToHalf(dest, 1)) != bits) return 8;
            if (BitConverter.HalfToUInt16Bits(BitConverter.ToHalf(new ReadOnlySpan<byte>(dest, 1, 2))) != bits) return 9;
        }
        return 0;
    }

    public static int Exceptions()
    {
        try { BitConverter.ToHalf(null, -1); return 10; }
        catch (ArgumentNullException e) { if (e.ParamName != "value") return 11; }
        byte[] data = { 1, 2 };
        try { BitConverter.ToHalf(data, -1); return 12; }
        catch (ArgumentOutOfRangeException e) { if (e.ParamName != "startIndex") return 13; }
        try { BitConverter.ToHalf(data, 2); return 14; }
        catch (ArgumentOutOfRangeException e) { if (e.ParamName != "startIndex") return 15; }
        try { BitConverter.ToHalf(data, 1); return 16; }
        catch (ArgumentException e) { if (e.GetType() != typeof(ArgumentException) || e.ParamName != "value") return 17; }
        try { BitConverter.ToHalf(new ReadOnlySpan<byte>(data, 1, 1)); return 18; }
        catch (ArgumentOutOfRangeException e) { if (e.ParamName != "value") return 19; }
        return 0;
    }

    public static int Main()
    {
        int result = AllPatterns();
        if (result == 0) result = Buffers();
        return result == 0 ? Exceptions() : result;
    }
}
