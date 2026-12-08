// SPDX-License-Identifier: MPL-2.0
// Build with mcs -target:library -out:StartupQueries.dll.bytes StartupQueries.cs.
using System;
using System.Linq;
using System.Collections.Generic;
using System.Threading;

[AttributeUsage(AttributeTargets.Class)]
public sealed class LevelAttribute : Attribute {
    public readonly int Level;
    public LevelAttribute(int level) { Level = level; }
}

[Level(27)]
public static class StartupQueries {
    public static T[] EmptyFor<T>() { return Array.Empty<T>(); }
    public static string[] EmptyStrings() { return EmptyFor<string>(); }
    public static int[] EmptyInts() { return EmptyFor<int>(); }
    public static Type ListType() { return typeof(List<int>); }
    public static Type OrdinalType() { return typeof(int); }
    public static Type EnumerableDefinition() { return typeof(IEnumerable<>); }
    public static object ReadDomainValue(string key) { return AppDomain.CurrentDomain.GetData(key); }
    public static void WriteDomainValue(string key, object value) { AppDomain.CurrentDomain.SetData(key, value); }
    public static object CurrentDomain() { return AppDomain.CurrentDomain; }
    public static int OriginalStringHash(string text) { return text.GetHashCode(); }
    public static int OriginalComparerHash(string text) { return EqualityComparer<string>.Default.GetHashCode(text); }
    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.InternalCall)]
    private static extern void TranslatedFault(int kind);
    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.InternalCall)]
    private static extern void Reenter(int kind);
    public static void InnerFault(int kind) { TranslatedFault(kind); }
    public static string CatchReentered(int kind) {
        try { Reenter(kind); return null; }
        catch (ArgumentOutOfRangeException e) { return e.ParamName; }
        catch (InvalidCastException e) { return e.Message; }
    }
    private sealed class TextPiece {
        public override string ToString() { return "piece"; }
    }
    public static bool CompositeStrings() {
        var piece = new TextPiece();
        try { string.Concat((string[]) null); return false; } catch (ArgumentNullException) {}
        return string.Concat(new object[] { null, piece, 27 }) == "piece27"
            && string.Concat(new string[] { "a", null, "/", "b" }) == "a/b"
            && string.Concat(piece, (object)true, null) == "pieceTrue";
    }
    public static bool RectangularTable() {
        var table = new string[4,3];
        table[1,2] = "Free";
        int outside = -1;
        try { table[0,outside] = "outside"; return false; } catch (IndexOutOfRangeException) {}
        try { return new string[outside,2].Length == 0; } catch (OverflowException) {}
        return table.Rank == 2 && table.GetLength(0) == 4 && table.GetLength(1) == 3
            && table[1,2] == "Free" && table[0,2] == null;
    }
    public static bool OrderedFormattersAndSearch() {
        int calls = 0;
        var source = new string[] { "z", "a1", "b1", "c" };
        var deferred = source.OrderByDescending(s => { ++calls; return s.Length; });
        if (calls != 0) return false;
        var sorted = deferred.ToArray();
        if (calls != 4 || sorted[0] != "a1" || sorted[1] != "b1" || sorted[2] != "z") return false;
        var ties = deferred.ThenByDescending(s => s[0], null).ToArray();
        return ties[0] == "b1" && ties[1] == "a1" && ties[2] == "z"
            && "abcad".IndexOf('a', 1) == 3 && "abcad".IndexOf("bc") == 1
            && "abcad".LastIndexOfAny(new char[] { 'a', 'b' }) == 3;
    }
    public static bool GenericDescriptors() {
        var args = typeof(Dictionary<string,int>).GetGenericArguments();
        var open = typeof(MapConstraint<,,>).GetGenericArguments();
        return typeof(int).GetGenericArguments().Length == 0 && args.Length == 2
            && args[0].Equals(typeof(string)) && args[1].Equals(typeof(int))
            && open.Length == 3 && open[1].IsGenericParameter && open[1].GenericParameterPosition == 1
            && open[2].GetGenericParameterConstraints()[0].GetGenericTypeDefinition().Equals(typeof(IDictionary<,>));
    }
    private enum SmallKey : sbyte { First = -1, Alias = -1, Other = 0 }
    private enum DifferentKey : sbyte { First = -1 }
    private enum WideKey : ulong { Low = 1, High = (1UL << 55) + 1 }
    public static bool BoxedEnumKeys() {
        Enum x = SmallKey.First;
        object y = SmallKey.Alias;
        object high = WideKey.High;
        return x.Equals(y) && y.Equals(x) && x.GetHashCode() == y.GetHashCode()
            && !x.Equals(SmallKey.Other) && !x.Equals(DifferentKey.First)
            && !x.Equals((sbyte)-1) && !x.Equals(null)
            && high.Equals(WideKey.High) && !high.Equals(WideKey.Low);
    }
    public static bool GameSystemVersion() {
        var version = new Version(1, 0, 0);
        try { new Version(1, -1); return false; } catch (ArgumentOutOfRangeException) {}
        return version.Major == 1 && version.Minor == 0 && version.Build == 0 && version.Revision == -1
            && version > new Version(1, 0) && version.Equals(new Version("1.0.0"))
            && version.ToString() == "1.0.0";
    }
    private sealed class MapConstraint<TKey,TValue,TMap> where TMap : IDictionary<TKey,TValue> {}
    public static bool SortedDictionaryContracts() {
        Type map = typeof(SortedList<string,int>);
        return typeof(IDictionary<string,int>).IsAssignableFrom(map)
            && !typeof(IDictionary<int,string>).IsAssignableFrom(map)
            && !typeof(IList<int>).IsAssignableFrom(map)
            && typeof(MapConstraint<string,int,SortedList<string,int>>).IsGenericType;
    }

    private sealed class Sequence : IEnumerable<int>, IEnumerator<int> {
        public int Moves, Reads, Disposals;
        public bool MoveNext() { return ++Moves <= 3; }
        public int Current { get { ++Reads; return Moves; } }
        object System.Collections.IEnumerator.Current { get { return Current; } }
        public IEnumerator<int> GetEnumerator() { return this; }
        System.Collections.IEnumerator System.Collections.IEnumerable.GetEnumerator() { return this; }
        public void Reset() { Moves = 0; }
        public void Dispose() { ++Disposals; }
    }

    public static bool PredicateAny() {
        var match = new Sequence();
        if (match.First(n => n == 2) != 2 || match.Moves != 2 || match.Disposals != 1) return false;
        try { Array.Empty<int>().First(); return false; } catch (InvalidOperationException) {}
        var one = new Sequence();
        if (!one.Any() || one.Moves != 1 || one.Reads != 0 || one.Disposals != 1) return false;
        var early = new Sequence();
        if (!early.Any(n => n == 2) || early.Moves != 2 || early.Reads != 2 || early.Disposals != 1) return false;
        var all = new Sequence();
        if (all.Any(n => n < 0) || all.Moves != 4 || all.Reads != 3 || all.Disposals != 1) return false;
        var fault = new Sequence();
        try { fault.Any(n => 1 / (n - 1) == 0); return false; }
        catch (DivideByZeroException) { if (fault.Disposals != 1) return false; }
        int predicates = 0;
        if (Array.Empty<int>().Any(n => ++predicates != 0) || predicates != 0) return false;
        try { Enumerable.Any((IEnumerable<int>)null); return false; } catch (ArgumentNullException) {}
        try { Enumerable.Any(new Sequence(), null); return false; } catch (ArgumentNullException) {}
        return true;
    }
    public static int ReadAttribute() {
        object[] matches = typeof(StartupQueries).GetCustomAttributes(typeof(LevelAttribute), false);
        LevelAttribute[] typed = matches.Cast<LevelAttribute>().ToArray();
        return ((ICollection<LevelAttribute>)typed).Count == 1 ? typed[0].Level : -1;
    }

    public static int ResourceSegment() {
        string logical = "  //a/RESOURCES/root\\  ".Trim()
            .TrimStart(new char[] { '/' }).TrimEnd(new char[] { '\\' }).Replace('a', 'b');
        return logical.IndexOf("/resources/", StringComparison.OrdinalIgnoreCase);
    }

    private class Nested<T> {}
    private interface IRoot {}
    private interface ILeaf : IRoot {}
    private class ImplementsLeaf : ILeaf {}
    public static bool RegisteredTypeNames() {
        var name = typeof(StartupQueries).Assembly.GetName();
        string display = ((object)name).ToString();
        bool leaf = false, root = false;
        foreach (var iface in typeof(ImplementsLeaf).GetInterfaces()) {
            if (iface.Equals(typeof(IRoot))) root = true;
            if (iface.Equals(typeof(ILeaf))) leaf = true;
        }
        return leaf && root && display == name.FullName && display.Length > name.Name.Length;
    }
    public static int CompareHandles(IntPtr a, IntPtr b) {
        return (a == b ? 1 : 0) + (a != b ? 2 : 0) + (a != IntPtr.Zero ? 4 : 0);
    }
    public static bool StartupManifest() {
        var strings = new string[] { "root", "abdata" };
        IList<string> indexed = strings;
        var culture = System.Globalization.CultureInfo.InvariantCulture;
        string virtualPath = string.Concat((object)strings[1], (object)'/');
        return indexed[1] == "abdata" && typeof(string).Equals(typeof(string)) && !typeof(string).Equals(typeof(int))
            && strings.FirstOrDefault(s => s == "abdata") == "abdata"
            && strings.FirstOrDefault(s => s == "missing") == null && virtualPath == "abdata/"
            && virtualPath.EndsWith("A/", true, culture)
            && typeof(StartupQueries).IsAbstract && !object.ReferenceEquals(typeof(Nested<int>).GetConstructor(Type.EmptyTypes), null)
            && typeof(StartupQueries).IsDefined(typeof(LevelAttribute), false);
    }
    public static bool FormatComposite() {
        if (string.Format("{{{0,4:D2}}}:{1}", 7, null) != "{  07}:") return false;
        try { string.Format("{1}", "only"); } catch (FormatException) { return true; }
        return false;
    }
    public static bool FormatterQueries() {
        string[][] assemblies = { new string[] { "aa", "bb" }, new string[] { "cc", "bb" } };
        string[] types = assemblies.SelectMany(row => row).Where(name => name.EndsWith("b", StringComparison.Ordinal))
            .Select(name => name.Substring(1)).ToArray();
        var groups = types.GroupBy(name => name).ToArray();
        var lookup = assemblies[0].ToDictionary(name => name, name => name.Length);
        var path = new System.Text.StringBuilder();
        path.Append("root").Append('/').Append(types[0]);
        return types.Length == 2 && groups.Length == 1 && lookup["aa"] == 2
            && path.Length == 6 && path.ToString() == "root/b" && "root".StartsWith("ro");
    }
    public static bool StartupStrings() {
        char[] dot = { '.' };
        string[] version = "2018.4.11f1".Split(dot);
        int major, minor, invalid;
        bool parsed = int.TryParse(version[0], out major) && major == 2018;
        parsed &= int.TryParse(version[1], out minor) && minor == 4;
        parsed &= !int.TryParse(version[2], out invalid) && invalid == 0;
        string[] emptyParts = ".x..".Split(dot);
        string[] whitespace = "a\tb".Split((char[])null);
        var components = new Stack<string>();
        if (components.Any()) return false;
        components.Push(version[0]);
        if (!components.Any() || components.Pop() != version[0] || components.Any()) return false;
        return parsed && version.Length == 3 && emptyParts.Length == 4
            && string.IsNullOrEmpty(emptyParts[0]) && string.IsNullOrEmpty(null)
            && !string.IsNullOrEmpty(" ") && whitespace[1] == "b"
            && !version[0].Equals((object)37) && !version[0].Equals((string)null)
            && string.Equals(null, null) && !string.Equals("X", "x")
            && "X".Equals("x", StringComparison.OrdinalIgnoreCase)
            && !string.Equals("X", "x", StringComparison.Ordinal)
            && "aaa".Replace("aa", "bb") == "bba" && "aaa".Replace("a", null) == ""
            && object.ReferenceEquals(version[0], version[0].Replace("absent", "other"));
    }
    public static bool ReadTypeShape() {
        Type type = typeof(Nested<int>);
        return typeof(int).MakePointerType().IsPointer && typeof(int).MakePointerType().GetElementType() == typeof(int)
            && type.IsNested && type.IsGenericType && !type.IsGenericParameter && !type.IsByRef
            && type.GetGenericTypeDefinition().IsGenericTypeDefinition
            && type.DeclaringType == typeof(StartupQueries) && typeof(int[]).GetElementType() == typeof(int);
    }

    public static bool LockAndRelease() {
        object gate = new object();
        bool entered = false;
        Monitor.Enter(gate);
        try {
            Monitor.Enter(gate, ref entered);
            if (!entered || !Monitor.IsEntered(gate)) return false;
            Monitor.Exit(gate);
            if (!Monitor.IsEntered(gate) || !Monitor.TryEnter(gate)) return false;
            Monitor.Exit(gate);
        } finally {
            Monitor.Exit(gate);
        }
        if (Monitor.IsEntered(gate)) return false;
        try {
            Monitor.Exit(gate);
            return false;
        } catch (SynchronizationLockException) {
            return true;
        }
    }
}
