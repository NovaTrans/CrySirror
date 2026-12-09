// SPDX-License-Identifier: MPL-2.0
using System;
using System.Numerics;

#if REFERENCE32
using NativeUnsigned = System.UInt32;
using NativeSigned = System.Int32;
#else
using NativeUnsigned = nuint;
using NativeSigned = nint;
#endif

public static class BitOperationsProbe
{
    // Mix the raw public results. The underlying bits, including negative shift
    // counts and signed minimum values, reach CoreCLR and both host policies.
    private static ulong Mix(ulong hash, ulong value) => unchecked((hash ^ value) * 1099511628211UL);
    private static ulong Flag(bool value) => value ? 1UL : 0UL;

    public static long Sample()
    {
        ulong h = 14695981039346656037UL;
        ulong[] edges = { 0, 1, 2, 3, 0x7fffffff, 0x80000000, 0xffffffff, 0x100000000,
                          0x0123456789abcdef, 0x7fffffffffffffff, 0x8000000000000000, ulong.MaxValue };
        foreach (ulong y in edges)
        {
            uint x = (uint)y;
            NativeUnsigned n = (NativeUnsigned)y;
            h = Mix(h, Flag(BitOperations.IsPow2((int)x)));
            h = Mix(h, Flag(BitOperations.IsPow2(x)));
            h = Mix(h, Flag(BitOperations.IsPow2((long)y)));
            h = Mix(h, Flag(BitOperations.IsPow2(y)));
            h = Mix(h, Flag(BitOperations.IsPow2((NativeSigned)n)));
            h = Mix(h, Flag(BitOperations.IsPow2(n)));
            h = Mix(h, (uint)BitOperations.LeadingZeroCount(x));
            h = Mix(h, (uint)BitOperations.LeadingZeroCount(y));
            h = Mix(h, (uint)BitOperations.LeadingZeroCount(n));
            h = Mix(h, (uint)BitOperations.TrailingZeroCount((int)x));
            h = Mix(h, (uint)BitOperations.TrailingZeroCount(x));
            h = Mix(h, (uint)BitOperations.TrailingZeroCount((long)y));
            h = Mix(h, (uint)BitOperations.TrailingZeroCount(y));
            h = Mix(h, (uint)BitOperations.TrailingZeroCount((NativeSigned)n));
            h = Mix(h, (uint)BitOperations.TrailingZeroCount(n));
            h = Mix(h, (uint)BitOperations.PopCount(x));
            h = Mix(h, (uint)BitOperations.PopCount(y));
            h = Mix(h, (uint)BitOperations.PopCount(n));
            h = Mix(h, (uint)BitOperations.Log2(x));
            h = Mix(h, (uint)BitOperations.Log2(y));
            h = Mix(h, (uint)BitOperations.Log2(n));
            h = Mix(h, BitOperations.RoundUpToPowerOf2(x));
            h = Mix(h, BitOperations.RoundUpToPowerOf2(y));
            h = Mix(h, BitOperations.RoundUpToPowerOf2(n));
            foreach (int shift in new int[] { int.MinValue, -65, -1, 0, 1, 31, 32, 63, 64, int.MaxValue })
            {
                h = Mix(h, BitOperations.RotateLeft(x, shift));
                h = Mix(h, BitOperations.RotateRight(x, shift));
                h = Mix(h, BitOperations.RotateLeft(y, shift));
                h = Mix(h, BitOperations.RotateRight(y, shift));
                h = Mix(h, BitOperations.RotateLeft(n, shift));
                h = Mix(h, BitOperations.RotateRight(n, shift));
            }
            uint seed = (uint)h;
            h = Mix(h, BitOperations.Crc32C(seed, (byte)x));
            h = Mix(h, BitOperations.Crc32C(seed, (ushort)x));
            h = Mix(h, BitOperations.Crc32C(seed, x));
            h = Mix(h, BitOperations.Crc32C(seed, y));
        }
        return (long)h;
    }

    public static void Main() => Console.WriteLine(Sample());
}
