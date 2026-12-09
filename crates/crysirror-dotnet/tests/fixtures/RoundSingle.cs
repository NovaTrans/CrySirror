// SPDX-License-Identifier: MPL-2.0
using System;
public static class RoundSingle {
    static long Mix(long h, long v) => unchecked(h*16777619+v);
    public static long Run() {
        long h=13;
        foreach(float x in new float[]{0, -0.0f, 0.49999997f, -0.5f, 1.5f, 2.5f, -1.98765f, 0.123456789f, 38.845f, 9999999f, 1e19f, float.NegativeInfinity, float.NaN}) {
            h=Mix(h,BitConverter.SingleToInt32Bits(MathF.Round(x)));
            foreach(int mode in new[]{-1,0,1,2,3,4,5}) {
                try {h=Mix(h,BitConverter.SingleToInt32Bits(MathF.Round(x,(MidpointRounding)mode)));}
                catch(ArgumentException e) {h=Mix(h, Err(e));}
                foreach(int digits in new[]{-1,0,1,2,3,5,6,7,14,15,16}) {
                    try {h=Mix(h,BitConverter.SingleToInt32Bits(MathF.Round(x,digits,(MidpointRounding)mode)));}
                    catch(ArgumentException e) {h=Mix(h,Err(e));}
                    if(mode!=0) continue;
                    try {h=Mix(h,BitConverter.SingleToInt32Bits(MathF.Round(x,digits)));}
                    catch(ArgumentException e) {h=Mix(h,Err(e));}
                }
            }
        }
        return h;
    }
    static int Err(ArgumentException e) {
        int param=e.ParamName==null ? 0 : e.ParamName=="digits" ? 1 : e.ParamName=="mode" ? 2 : 3;
        return 128+(((object)e is ArgumentOutOfRangeException)?16:0)+param;
    }
    public static int Main() {Console.WriteLine(Run());return 0;}
}
