// SPDX-License-Identifier: MPL-2.0
using System;
public static class IntegralMath {
    static long Mix(long h,long v) => unchecked(h*16777619+v);
    static long Probe(sbyte[] values) {
        long h=7;
        foreach(sbyte x in values) foreach(sbyte y in values) {
            try {
                var pair=Math.DivRem(x,y);
                h=Mix(Mix(h,unchecked((long)pair.Item1)),unchecked((long)pair.Item2));
            } catch(DivideByZeroException) {h=Mix(h,81);} catch(OverflowException) {h=Mix(h,71);}
            foreach(sbyte z in values) {
                try {h=Mix(h,unchecked((long)Math.Clamp(x,y,z)));}
                catch(ArgumentException e) {h=Mix(h,e.ParamName==null ? 101 : 102);}
            }
        }
        return h;
    }
    static long Probe(byte[] values) {
        long h=7;
        foreach(byte x in values) foreach(byte y in values) {
            try {
                var pair=Math.DivRem(x,y);
                h=Mix(Mix(h,unchecked((long)pair.Item1)),unchecked((long)pair.Item2));
            } catch(DivideByZeroException) {h=Mix(h,81);} catch(OverflowException) {h=Mix(h,71);}
            foreach(byte z in values) {
                try {h=Mix(h,unchecked((long)Math.Clamp(x,y,z)));}
                catch(ArgumentException e) {h=Mix(h,e.ParamName==null ? 101 : 102);}
            }
        }
        return h;
    }
    static long Probe(short[] values) {
        long h=7;
        foreach(short x in values) foreach(short y in values) {
            try {
                var pair=Math.DivRem(x,y);
                h=Mix(Mix(h,unchecked((long)pair.Item1)),unchecked((long)pair.Item2));
            } catch(DivideByZeroException) {h=Mix(h,81);} catch(OverflowException) {h=Mix(h,71);}
            foreach(short z in values) {
                try {h=Mix(h,unchecked((long)Math.Clamp(x,y,z)));}
                catch(ArgumentException e) {h=Mix(h,e.ParamName==null ? 101 : 102);}
            }
        }
        return h;
    }
    static long Probe(ushort[] values) {
        long h=7;
        foreach(ushort x in values) foreach(ushort y in values) {
            try {
                var pair=Math.DivRem(x,y);
                h=Mix(Mix(h,unchecked((long)pair.Item1)),unchecked((long)pair.Item2));
            } catch(DivideByZeroException) {h=Mix(h,81);} catch(OverflowException) {h=Mix(h,71);}
            foreach(ushort z in values) {
                try {h=Mix(h,unchecked((long)Math.Clamp(x,y,z)));}
                catch(ArgumentException e) {h=Mix(h,e.ParamName==null ? 101 : 102);}
            }
        }
        return h;
    }
    static long Probe(int[] values) {
        long h=7;
        foreach(int x in values) foreach(int y in values) {
            try {
                var pair=Math.DivRem(x,y);
                h=Mix(Mix(h,unchecked((long)pair.Item1)),unchecked((long)pair.Item2));
            } catch(DivideByZeroException) {h=Mix(h,81);} catch(OverflowException) {h=Mix(h,71);}
            foreach(int z in values) {
                try {h=Mix(h,unchecked((long)Math.Clamp(x,y,z)));}
                catch(ArgumentException e) {h=Mix(h,e.ParamName==null ? 101 : 102);}
            }
        }
        return h;
    }
    static long Probe(uint[] values) {
        long h=7;
        foreach(uint x in values) foreach(uint y in values) {
            try {
                var pair=Math.DivRem(x,y);
                h=Mix(Mix(h,unchecked((long)pair.Item1)),unchecked((long)pair.Item2));
            } catch(DivideByZeroException) {h=Mix(h,81);} catch(OverflowException) {h=Mix(h,71);}
            foreach(uint z in values) {
                try {h=Mix(h,unchecked((long)Math.Clamp(x,y,z)));}
                catch(ArgumentException e) {h=Mix(h,e.ParamName==null ? 101 : 102);}
            }
        }
        return h;
    }
    static long Probe(long[] values) {
        long h=7;
        foreach(long x in values) foreach(long y in values) {
            try {
                var pair=Math.DivRem(x,y);
                h=Mix(Mix(h,unchecked((long)pair.Item1)),unchecked((long)pair.Item2));
            } catch(DivideByZeroException) {h=Mix(h,81);} catch(OverflowException) {h=Mix(h,71);}
            foreach(long z in values) {
                try {h=Mix(h,unchecked((long)Math.Clamp(x,y,z)));}
                catch(ArgumentException e) {h=Mix(h,e.ParamName==null ? 101 : 102);}
            }
        }
        return h;
    }
    static long Probe(ulong[] values) {
        long h=7;
        foreach(ulong x in values) foreach(ulong y in values) {
            try {
                var pair=Math.DivRem(x,y);
                h=Mix(Mix(h,unchecked((long)pair.Item1)),unchecked((long)pair.Item2));
            } catch(DivideByZeroException) {h=Mix(h,81);} catch(OverflowException) {h=Mix(h,71);}
            foreach(ulong z in values) {
                try {h=Mix(h,unchecked((long)Math.Clamp(x,y,z)));}
                catch(ArgumentException e) {h=Mix(h,e.ParamName==null ? 101 : 102);}
            }
        }
        return h;
    }
    static long Probe(nint[] values) {
        long h=7;
        foreach(nint x in values) foreach(nint y in values) {
            try {
                var pair=Math.DivRem(x,y);
                h=Mix(Mix(h,unchecked((long)pair.Item1)),unchecked((long)pair.Item2));
            } catch(DivideByZeroException) {h=Mix(h,81);} catch(OverflowException) {h=Mix(h,71);}
            foreach(nint z in values) {
                try {h=Mix(h,unchecked((long)Math.Clamp(x,y,z)));}
                catch(ArgumentException e) {h=Mix(h,e.ParamName==null ? 101 : 102);}
            }
        }
        return h;
    }
    static long Probe(nuint[] values) {
        long h=7;
        foreach(nuint x in values) foreach(nuint y in values) {
            try {
                var pair=Math.DivRem(x,y);
                h=Mix(Mix(h,unchecked((long)pair.Item1)),unchecked((long)pair.Item2));
            } catch(DivideByZeroException) {h=Mix(h,81);} catch(OverflowException) {h=Mix(h,71);}
            foreach(nuint z in values) {
                try {h=Mix(h,unchecked((long)Math.Clamp(x,y,z)));}
                catch(ArgumentException e) {h=Mix(h,e.ParamName==null ? 101 : 102);}
            }
        }
        return h;
    }
    static long FixedWidths() { long h=11;
        h=Mix(h,Probe(new sbyte[]{sbyte.MinValue, unchecked((sbyte)(-1)), (sbyte)0, (sbyte)1, (sbyte)19, sbyte.MaxValue}));
        h=Mix(h,Probe(new byte[]{byte.MinValue, unchecked((byte)(-1)), (byte)0, (byte)1, (byte)19, byte.MaxValue}));
        h=Mix(h,Probe(new short[]{short.MinValue, unchecked((short)(-1)), (short)0, (short)1, (short)19, short.MaxValue}));
        h=Mix(h,Probe(new ushort[]{ushort.MinValue, unchecked((ushort)(-1)), (ushort)0, (ushort)1, (ushort)19, ushort.MaxValue}));
        h=Mix(h,Probe(new int[]{int.MinValue, unchecked((int)(-1)), (int)0, (int)1, (int)19, int.MaxValue}));
        h=Mix(h,Probe(new uint[]{uint.MinValue, unchecked((uint)(-1)), (uint)0, (uint)1, (uint)19, uint.MaxValue}));
        h=Mix(h,Probe(new long[]{long.MinValue, unchecked((long)(-1)), (long)0, (long)1, (long)19, long.MaxValue}));
        h=Mix(h,Probe(new ulong[]{ulong.MinValue, unchecked((ulong)(-1)), (ulong)0, (ulong)1, (ulong)19, ulong.MaxValue}));
        return h;
    }
    public static long All32Oracle() {
        long h = FixedWidths();
        h = Mix(h, Probe(new int[]{int.MinValue, -1, 0, 1, 19, int.MaxValue}));
        return Mix(h, Probe(new uint[]{0, uint.MaxValue, 0, 1, 19, uint.MaxValue}));
    }
    public static long All() {
        long h = FixedWidths();
        h=Mix(h,Probe(new nint[]{unchecked((nint)(IntPtr.Size==8 ? long.MinValue : int.MinValue)), unchecked((nint)(-1)), (nint)0, (nint)1, (nint)19, unchecked((nint)(IntPtr.Size==8 ? long.MaxValue : int.MaxValue))}));
        h=Mix(h,Probe(new nuint[]{(nuint)0, unchecked((nuint)(-1)), (nuint)0, (nuint)1, (nuint)19, unchecked((nuint)(-1))}));
        return h;
    }
    public static long Wide() {
        long h=17;
        foreach(long a in new[]{long.MinValue,-1L,0L,1L,0x1100000099L,long.MaxValue})
          foreach(long b in new[]{long.MinValue,-1L,0L,1L,0xffe000113L,long.MaxValue}) {
            h=Mix(h,Math.BigMul((int)a,(int)b));
            long high=Math.BigMul(a,b,out long lo); h=Mix(Mix(h,high),lo);
            ulong u=Math.BigMul(unchecked((ulong)a),unchecked((ulong)b),out ulong ul);h=Mix(Mix(h,unchecked((long)u)),unchecked((long)ul));
            long r=3587;int r32=997;
            try {h=Mix(h,Math.DivRem(a,b,out r));} catch(DivideByZeroException){h=Mix(h,3);} catch(OverflowException){h=Mix(h,5);}
            h=Mix(h,r);
            try {h=Mix(h,Math.DivRem((int)a,(int)b,out r32));} catch(DivideByZeroException){h=Mix(h,3);} catch(OverflowException){h=Mix(h,5);}
            h=Mix(h,r32);
        }
        return h;
    }
    public static int Main(){Console.WriteLine(All());Console.WriteLine(Wide());Console.WriteLine(All32Oracle());return 0;}
}
