// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections.Generic;

[AttributeUsage(AttributeTargets.Class)]
public sealed class FrameworkTypeAttribute : Attribute {
    public readonly Type Target;
    public FrameworkTypeAttribute(Type target) { Target = target; }
}

[FrameworkType(typeof(HashSet<>))]
public static class SerializedFrameworkType {
    public static bool Matches() {
        var attrs = typeof(SerializedFrameworkType).GetCustomAttributes(typeof(FrameworkTypeAttribute), false);
        return ((FrameworkTypeAttribute)attrs[0]).Target == typeof(HashSet<>);
    }
}
