// SPDX-License-Identifier: MPL-2.0
using System;
public static class FloatingFunctions
{
    public static double Double(int op, double x, double y, double z)
    {
        switch (op) {
            case 0: return Math.Asinh(x);
            case 1: return Math.Acosh(x);
            case 2: return Math.Atanh(x);
            case 3: return Math.Cbrt(x);
            case 4: return Math.Log2(x);
            case 5: return Math.IEEERemainder(x,y);
            case 6: try { return Math.Clamp(x,y,z); }
                    catch (ArgumentException e) { return e.ParamName == null ? 931 : 932; }
            default: return Math.Log(x,y);
        }
    }
    public static float Single(int op, float x, float y, float z)
    {
        switch (op) {
            case 0: return MathF.Asinh(x);
            case 1: return MathF.Acosh(x);
            case 2: return MathF.Atanh(x);
            case 3: return MathF.Cbrt(x);
            case 4: return MathF.Log2(x);
            case 5: return MathF.IEEERemainder(x,y);
            case 6: try { return Math.Clamp(x,y,z); }
                    catch (ArgumentException e) { return e.ParamName == null ? 931 : 932; }
            default: return MathF.Log(x,y);
        }
    }
    public static void Main()
    {
        double[] values = {0,-0.0,1,-1,1.5,2,3,5,7,9,-7,11,0.5,0.999,1.001,-0.1,
            double.PositiveInfinity,double.NegativeInfinity,
            BitConverter.Int64BitsToDouble(unchecked((long)0xfff8000000001234)),double.Epsilon, double.MaxValue};
        float[] singles = Array.ConvertAll(values, x => (float)x);
        singles[18] = BitConverter.Int32BitsToSingle(unchecked((int)0xffc01234));
        singles[19] = float.Epsilon;
        singles[20] = float.MaxValue;
        for (int op = 0; op < 8; op++)
            for (int i = 0; i < values.Length; i++)
                for (int j = 0; j < (op < 5 ? 1 : values.Length); j++) {
                    int k = (i + j + 2) % values.Length;
                    long dbl = BitConverter.DoubleToInt64Bits(Double(op,values[i],values[j],values[k]));
                    int single = BitConverter.SingleToInt32Bits(Single(op,singles[i],singles[j],singles[k]));
                    Console.WriteLine($"{op} {i} {j} {dbl:x16} {single:x8}");
                }
    }
}
