// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections.Generic;

public static class SerializedArrayTypes
{
    public static int Main()
    {
        Type strings = Type.GetType("System.String[], mscorlib");
        if (strings != typeof(string[])) return 1;
        Type ranked = Type.GetType("System.String[*], mscorlib");
        if (ranked != typeof(string).MakeArrayType(1) || ranked == strings) return 2;
        Type dictionary = Type.GetType("System.Collections.Generic.Dictionary`2[[System.Int32, mscorlib],[System.String[], mscorlib]], mscorlib", true);
        if (dictionary != typeof(Dictionary<int, string[]>)) return 3;
        Type[] args = dictionary.GetGenericArguments();
        if (args.Length != 2 || args[1] != strings) return 4;
        if (Type.GetType("System.Int32[,], mscorlib") != typeof(int[,])) return 5;
        if (Type.GetType("Missing.Type[], mscorlib") != null) return 6;
        try { Type.GetType("Missing.Type[], mscorlib", true); return 7; }
        catch (TypeLoadException) { return 0; }
    }
}
