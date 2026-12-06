// SPDX-License-Identifier: MPL-2.0
using System;
public static class IeeeMath {
    static long Mix(long h,long x) => unchecked(h*16777619+x);

    public static long Double() {
        long h=13;
        var data=new[]{0,1,-1,long.MaxValue,long.MinValue,0x0010000000000000L,0x3ff0000000000000L,0x3fe0000000000001L,0x7fefffffffffffffL,0x7ff0000000000000L,0x7ff8000000001234L,unchecked((long)0xfff0000000000000UL),unchecked((long)0xfff8000000004321UL)};
        foreach(var u in data) {
            double x=BitConverter.Int64BitsToDouble(u);
            h=Mix(h,BitConverter.DoubleToInt64Bits(Math.BitIncrement(x)));
            h=Mix(h,BitConverter.DoubleToInt64Bits(Math.BitDecrement(x)));
            h=Mix(h,Math.ILogB(x));
            foreach(int n in new[]{int.MinValue,-2048,-1074,-1022,-150,-127,-126,-53,-1,0,1,53,126,127,1023,2048,int.MaxValue}) {
                h=Mix(h,BitConverter.DoubleToInt64Bits(Math.ScaleB(x,n)));
            }
            foreach(var v in data) {
                double y=BitConverter.Int64BitsToDouble(v);
                h=Mix(h,BitConverter.DoubleToInt64Bits(Math.CopySign(x,y)));
                h=Mix(h,BitConverter.DoubleToInt64Bits(Math.MinMagnitude(x,y)));
                h=Mix(h,BitConverter.DoubleToInt64Bits(Math.MaxMagnitude(x,y)));
                if (!double.IsNaN(x) && !double.IsNaN(y)) {
                    double z=Math.FusedMultiplyAdd(x,y,(double)(-1));
                    h=Mix(h,double.IsNaN(z)?97:BitConverter.DoubleToInt64Bits(z));
                }
            }
        }
        return h;
    }

    public static long Single() {
        long h=13;
        var data=new[]{0,1,-1,int.MaxValue,int.MinValue,0x00800000,0x3f800000,0x3f000001,0x7f7fffff,0x7f800000,0x7fc01234,unchecked((int)0xff800000u),unchecked((int)0xffc04321u)};
        foreach(var u in data) {
            float x=BitConverter.Int32BitsToSingle(u);
            h=Mix(h,BitConverter.SingleToInt32Bits(MathF.BitIncrement(x)));
            h=Mix(h,BitConverter.SingleToInt32Bits(MathF.BitDecrement(x)));
            h=Mix(h,MathF.ILogB(x));
            foreach(int n in new[]{int.MinValue,-2048,-1074,-1022,-150,-127,-126,-53,-1,0,1,53,126,127,1023,2048,int.MaxValue}) {
                h=Mix(h,BitConverter.SingleToInt32Bits(MathF.ScaleB(x,n)));
            }
            foreach(var v in data) {
                float y=BitConverter.Int32BitsToSingle(v);
                h=Mix(h,BitConverter.SingleToInt32Bits(MathF.CopySign(x,y)));
                h=Mix(h,BitConverter.SingleToInt32Bits(MathF.MinMagnitude(x,y)));
                h=Mix(h,BitConverter.SingleToInt32Bits(MathF.MaxMagnitude(x,y)));
                if (!float.IsNaN(x) && !float.IsNaN(y)) {
                    float z=MathF.FusedMultiplyAdd(x,y,(float)(-1));
                    h=Mix(h,float.IsNaN(z)?97:BitConverter.SingleToInt32Bits(z));
                }
            }
        }
        return h;
    }
    public static int Main(){Console.WriteLine(Double()); Console.WriteLine(Single());return 0;}
}
