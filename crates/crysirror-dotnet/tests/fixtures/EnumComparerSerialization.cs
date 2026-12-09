// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.Serialization;

public static class EnumComparerSerialization
{
    public enum Word { Zero, One }
    public enum Small : byte { Zero, One }

    static int Check<T>(T zero, T one, bool changeType) where T : struct
    {
        Type type = Type.GetType("System.Collections.Generic.EnumEqualityComparer`1, mscorlib", true).MakeGenericType(typeof(T));
        if (!typeof(ISerializable).IsAssignableFrom(type)) return 1;
        ConstructorInfo ctor = type.GetConstructor(BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public,
            null, new[] { typeof(SerializationInfo), typeof(StreamingContext) }, null);
        if (ctor == null) return 2;
        var context = new StreamingContext();
        object instance = ctor.Invoke(new object[] { null, context });
        var comparer = (IEqualityComparer<T>)instance;
        if (!comparer.Equals(one, one) || comparer.Equals(zero, one)) return 3;
        var info = new SerializationInfo(type, new FormatterConverter());
        ((ISerializable)instance).GetObjectData(info, context);
        Type expected = changeType ? Type.GetType("System.Collections.Generic.ObjectEqualityComparer`1, mscorlib", true).MakeGenericType(typeof(T)) : type;
        if (info.ObjectType != expected || info.MemberCount != 0) return 4;
        try {
            ((ISerializable)instance).GetObjectData(null, context);
            if (changeType) return 5;
        } catch (NullReferenceException) {
            if (!changeType) return 6;
        }
        return 0;
    }

    public static int Main()
    {
        int word = Check(Word.Zero, Word.One, false);
        if (word != 0) return word;
        int small = Check(Small.Zero, Small.One, true);
        return small == 0 ? 0 : 10 + small;
    }
}
