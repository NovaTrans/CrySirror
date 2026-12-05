// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections;
using System.Runtime.CompilerServices;

public static class ManagedFoundation {
    private static int callbackCount;
    public static void RunUnsupportedCallback() {
        callbackCount = 0;
        Action callback = () => {
            ++callbackCount;
            System.Diagnostics.Process.GetProcesses();
        };
        callback();
    }
    public static int CallbackCount() { return callbackCount; }

    public static int CanceledCallbackToken() {
        using (var source = new System.Threading.CancellationTokenSource()) {
            var token = source.Token;
            Exception inner = new Exception("cause");
            OperationCanceledException captured = null;
            using (token.Register(() => captured = new OperationCanceledException("stopped", inner, token))) {
                source.Cancel();
                if (captured == null || captured.CancellationToken != token) return 1;
                if (captured.InnerException != inner || captured.Message != "stopped") return 2;
                var plain = new OperationCanceledException(token);
                return plain.CancellationToken.IsCancellationRequested ? 0 : 3;
            }
        }
    }

    private sealed class AppError : Exception {
        public AppError(int code) : base("keep me") { HResult = code; }
    }
    public static int ExceptionAndCustomNumbers() {
        var ex = new AppError(-35);
        if (ex.HResult != -35 || ex.Message != "keep me") return 1;
        if (12.5f.ToString("000.00") != "012.50") return 2;
        if ((-0.125).ToString("0.0%;(0.0%)") != "(12.5%)") return 3;
        if (3.25f.ToString("'数'0.0") != "数3.3") return 4;
        return 0;
    }

    private sealed class ReflectListener {
        public int Value;
        private void OnValue(float number) { Value += (int)number; }
        private void OnValue(string text) { Value += 1000; }
    }
    public static int SerializedListener() {
        var receiver = new ReflectListener();
        var expected = Type.GetType("System.Single, mscorlib", false);
        var method = receiver.GetType().GetMethod("OnValue", (System.Reflection.BindingFlags)52,
            null, new[] { expected }, null);
        if (method == null || method.GetParameters()[0].ParameterType != typeof(float)) return 1;
        var action = (Action<float>)Delegate.CreateDelegate(typeof(Action<float>), receiver, method);
        action(21.5f);
        action(12.0f);
        return receiver.Value == 33 ? 0 : 2;
    }

    public static int NamedTypeResolution() {
        var byName = Type.GetType("ManagedFoundation+AppError, ManagedFoundation", true);
        if (byName != typeof(AppError) || Type.GetType("ManagedFoundation") != typeof(ManagedFoundation)) return 1;
        if (Type.GetType("System.Int32[]", true) != typeof(int[])) return 2;
        if (Type.GetType("Missing.Namespace.Nothing", false) != null) return 3;
        try { Type.GetType("Missing.Namespace.Nothing", true); return 4; } catch (TypeLoadException) {}
        try { Type.GetType(null, false); return 5; } catch (ArgumentNullException error) {
            return error.ParamName == "typeName" ? 0 : 6;
        }
    }

    public static int FormatCapture() {
        var match = System.Text.RegularExpressions.Regex.Match("pref_07", "^pref_([0-9]+)$");
        return String.Format("pref_{0:00}", match.Groups[1]) == "pref_07" ? 0 : 1;
    }

    public static int RoundedDigits() {
        if (Math.Round(1.25, 1) != 1.2 || Math.Round(-1.25, 1) != -1.2) return 1;
        if (Math.Round(1.25, 1, MidpointRounding.AwayFromZero) != 1.3) return 2;
        if (Math.Round(Double.MaxValue, 15) != Double.MaxValue) return 3;
        try { Math.Round(0.0, 16); return 4; } catch (ArgumentOutOfRangeException) {}
        return 0;
    }

    public static int WeakTargets() {
        object first = new object(), second = new object();
        var weak = new WeakReference(first, true);
        if (!weak.TrackResurrection || !weak.IsAlive || weak.Target != first) return 1;
        weak.Target = second;
        if (weak.Target != second) return 2;
        weak.Target = null;
        if (weak.IsAlive || weak.Target != null) return 3;
        var typed = new WeakReference<object>(first);
        object actual;
        if (!typed.TryGetTarget(out actual) || actual != first) return 4;
        typed.SetTarget(null);
        GC.KeepAlive(first);
        return !typed.TryGetTarget(out actual) && actual == null ? 0 : 5;
    }

    public static WeakReference UnrootedTarget() { return new WeakReference(new object()); }
    public static bool Alive(WeakReference weak) { return weak.IsAlive; }

    public static int WeakTable() {
        var table = new ConditionalWeakTable<object,object>();
        object key = new object(), item = new object(), found;
        table.Add(key, item);
        if (!table.TryGetValue(key, out found) || found != item) return 1;
        try { table.Add(key, item); return 2; } catch (ArgumentException) {}
        if (!table.Remove(key) || table.Remove(key)) return 3;
        return table.TryGetValue(key, out found) ? 4 : 0;
    }
    public static int Bits() {
        var a = new BitArray(35);
        a[34] = true;
        var b = new BitArray(a);
        b.Not();
        if (!a[34] || b[34] || !b[33]) return 1;
        var words = new int[2];
        a.CopyTo(words,0);
        if (words[0] != 0 || words[1] != 4) return 2;
        try { a[35] = true; return 3; } catch (ArgumentOutOfRangeException) { return 0; }
    }
    public static int Binary() {
        var bytes = BitConverter.GetBytes(0x12345678);
        if (bytes[0] != (BitConverter.IsLittleEndian ? 0x78 : 0x12)) return 1;
        if (BitConverter.ToInt32(bytes, 0) != 0x12345678) return 2;
        var text = Convert.ToBase64String(new byte[]{255, 0, 33});
        if (text != "/wAh") return 3;
        if (Convert.FromBase64String("/w A\nh")[2] != 33) return 4;
        try { Convert.FromBase64String("!"); return 5; } catch (FormatException) { return 0; }
    }
    public static int TextTuple() {
        if (!"\u00e9".IsNormalized() || "e\u0301".Normalize() != "\u00e9") return 1;
        var t = Tuple.Create(7, "two");
        return t.Item1 == 7 && t.Item2 == "two" ? 0 : 2;
    }
    public static int Values(int input) {
        var d = new decimal(input);
        if (decimal.Add(d, 0.25m) != 7.25m) return 1;
        try { decimal.Add(decimal.MaxValue, d); return 2; } catch (OverflowException) {}
        if (TimeSpan.Zero.Ticks != 0 || TimeSpan.FromTicks(input).Add(TimeSpan.FromTicks(3)).Ticks != 10) return 3;
        try { TimeSpan.MaxValue.Add(TimeSpan.FromTicks(input)); return 4; } catch (OverflowException) { return 0; }
    }
    public static int Encodings() {
        var utf8 = new System.Text.UTF8Encoding(false, true);
        string source = "a\u4e2d\ud83d\ude00";
        byte[] bytes = utf8.GetBytes(source);
        if (bytes.Length != 8 || utf8.GetString(bytes) != source) return 1;
        try { utf8.GetString(new byte[] {0xff}); return 2; }
        catch (System.Text.DecoderFallbackException) { return 0; }
    }
    public static int Ordered() {
        var set = new System.Collections.Generic.SortedSet<int>();
        set.Add(5); set.Add(1);
        if (set.Add(5) || set.Min != 1 || set.Max != 5) return 1;
        var dict = new System.Collections.Generic.SortedDictionary<int,string>();
        dict.Add(5, "last"); dict.Add(1, "first");
        if (dict[1] != "first" || !dict.Remove(5) || dict.ContainsKey(5)) return 2;
        try { dict.Add(1, "duplicate"); return 3; } catch (ArgumentException) { return 0; }
    }
    public static int Arrays() {
        int[] data = {3, 1, 2, 4};
        Array.Copy(data, 0, data, 1, 3);
        if (data[1] != 3 || data[2] != 1 || data[3] != 2) return 1;
        Array.Reverse(data);
        if (data[0] != 2 || data[1] != 1) return 2;
        Array.Clear(data, 1, 2);
        return data[0] == 2 && data[1] == 0 && data[2] == 0 && data[3] == 3 ? 0 : 3;
    }
    public static System.IO.MemoryStream Buffer(int capacity) { return new System.IO.MemoryStream(capacity); }
    public static void Resize(System.IO.MemoryStream stream, int size) { stream.Capacity = size; }
    public static int Capacity(System.IO.MemoryStream stream) { return stream.Capacity; }

    public static int Streams() {
        var memory = new System.IO.MemoryStream();
        System.IO.Stream stream = memory;
        stream.WriteByte(0x42);
        stream.Position = 4;
        stream.WriteByte(0xff);
        var copy = new System.IO.MemoryStream();
        stream.Position = 1;
        stream.CopyTo(copy);
        byte[] data = copy.ToArray();
        if (data.Length != 4 || data[0] != 0 || data[3] != 0xff || stream.Position != 5) return 1;
        stream.Dispose();
        if (stream.CanRead || memory.ToArray()[0] != 0x42) return 2;
        try { stream.ReadByte(); return 3; } catch (ObjectDisposedException) {}
        var source = new byte[]{0, 1, 2, 3};
        var slice = new System.IO.MemoryStream(source, 1, 2, false);
        if (slice.ReadByte() != 1 || slice.Seek(0, System.IO.SeekOrigin.Begin) != 1) return 4;
        try { slice.WriteByte(0); return 5; } catch (NotSupportedException) { return 0; }
    }
    private struct Ranked : IEquatable<Ranked>, IComparable<Ranked> {
        public int Rank;
        public int CompareTo(Ranked other) { return (Rank % 10) - (other.Rank % 10); }
        public bool Equals(Ranked other) { return Rank % 10 == other.Rank % 10; }
    }
    public static int NullableValues() {
        Ranked? first = new Ranked {Rank = 18}, second = new Ranked {Rank = 28}, third = new Ranked {Rank = 3};
        if (!Nullable.Equals(first,second) || Nullable.Compare(first,third) != 5) return 10;
        int? empty = null, zero = 0, number = 7;
        if (empty.HasValue || !zero.HasValue || number.Value != 7) return 1;
        if (empty.GetValueOrDefault(12) != 12 || zero.GetValueOrDefault(12) != 0) return 2;
        object boxed = number;
        if (!(boxed is int) || (int?)boxed != number || (object)empty != null) return 3;
        if (!Nullable.Equals<int>(empty, null) || Nullable.Equals<int>(empty, zero)) return 4;
        if (Nullable.Compare(empty, zero) >= 0 || Nullable.Compare(number, empty) <= 0 || Nullable.Compare(number, zero) <= 0) return 5;
        if (Nullable.GetUnderlyingType(typeof(int?)) != typeof(int) || Nullable.GetUnderlyingType(typeof(int)) != null ||
            Nullable.GetUnderlyingType(typeof(Nullable<>)) != null || Nullable.GetUnderlyingType(typeof(Tuple<int>)) != null) return 6;
        try { return empty.Value + 7; } catch (InvalidOperationException) {}
        try { Nullable.GetUnderlyingType(null); return 8; } catch (ArgumentNullException err) { return err.ParamName == "nullableType" ? 0 : 9; }
    }

    public static int Collection() {
        int initial = GC.CollectionCount(0);
        GC.Collect(0);
        return GC.CollectionCount(0) > initial ? 0 : 1;
    }
}
