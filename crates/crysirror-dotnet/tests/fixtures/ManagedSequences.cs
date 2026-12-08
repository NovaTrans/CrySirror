// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;

public static class ManagedSequences {
    public static int Generation() {
        if (Enumerable.Range(int.MaxValue, 1).Single() != int.MaxValue) return 1;
        if (Enumerable.Empty<int>().Any() || !object.ReferenceEquals(Enumerable.Empty<int>(), Enumerable.Empty<int>())) return 2;
        if (Enumerable.Repeat("k", 3).LongCount() != 3) return 3;
        try { Enumerable.Range(int.MaxValue, 2); return 4; } catch (ArgumentOutOfRangeException) {}
        try { Enumerable.Repeat(1,-1); return 5; } catch (ArgumentOutOfRangeException) {}
        return 0;
    }

    public static int Terminals() {
        var seq = Enumerable.Repeat(3,2).Concat(new int[]{8,2});
        if (seq.Skip(1).Take(2).Sum() != 11 || seq.Count(x => x == 3) != 2) return 1;
        if (!seq.Contains(8) || !seq.All(x => x > 0) || seq.ElementAt(3) != 2) return 2;
        if (seq.Single(x => x == 8) != 8 || seq.Last(x => x == 3) != 3) return 3;
        if (seq.Skip(20).DefaultIfEmpty(42).First() != 42 || seq.ElementAtOrDefault(7) != 0) return 4;
        try { seq.Single(); return 5; } catch (InvalidOperationException) {}
        try { Enumerable.Sum(new int[]{int.MaxValue,1}); return 6; } catch (OverflowException) {}
        return 0;
    }

    public static int Atomics() {
        int n = int.MaxValue;
        if (System.Threading.Interlocked.Increment(ref n) != int.MinValue) return 1;
        if (System.Threading.Interlocked.CompareExchange(ref n, 4, 0) != int.MinValue || n != int.MinValue) return 2;
        if (System.Threading.Interlocked.Exchange(ref n, 6) != int.MinValue) return 3;
        long total = 5;
        if (System.Threading.Interlocked.Add(ref total, 9L) != 14 || System.Threading.Interlocked.Read(ref total) != 14) return 4;
        double f = -0.0;
        System.Threading.Interlocked.CompareExchange(ref f, 42.0, +0.0);
        if (BitConverter.DoubleToInt64Bits(f) != long.MinValue) return 5;
        object a = new object(), b = new object(), location = a;
        if (System.Threading.Interlocked.CompareExchange<object>(ref location, b, a) != a || location != b) return 6;
        IntPtr address = new IntPtr(7);
        if (System.Threading.Interlocked.CompareExchange(ref address, new IntPtr(9), new IntPtr(7)) != new IntPtr(7)
            || System.Threading.Interlocked.Exchange(ref address, IntPtr.Zero) != new IntPtr(9)) return 8;
        float single = 2.5f;
        if (System.Threading.Interlocked.Exchange(ref single, 3f) != 2.5f
            || System.Threading.Interlocked.CompareExchange(ref single, 4f, 3f) != 3f || single != 4f) return 9;
        if (System.Threading.Interlocked.Exchange(ref location, a) != b || location != a) return 10;
        System.Threading.Interlocked.MemoryBarrier();
        System.Threading.Volatile.Write(ref total, 99L);
        return System.Threading.Volatile.Read(ref total) == 99L ? 0 : 7;
    }
    public static int Exceptions() {
        var range = new ArgumentOutOfRangeException("index", 17, "bad index");
        if (range.ParamName != "index" || (int)range.ActualValue != 17) return 1;
        var top = new InvalidOperationException("top", new ArgumentException("invalid", "arg", range));
        try { throw top; } catch (SystemException err) {
            if (err.Message != "top" || err.InnerException.Message.IndexOf("invalid") < 0) return 2;
            if (err.GetBaseException() != range || err.InnerException.InnerException != range) return 3;
        } finally { disposed++; }
        return 0;
    }
    static int disposed;
    static IEnumerable<int> Counted() {
        try { yield return 8; yield return 5; yield return 2; }
        finally { disposed++; }
    }
    public static int Lazy() {
        disposed = 0;
        int calls = 0;
        var q = Counted().Where((v,i) => { calls++; return i != 1; })
            .Select((v,i) => v + i);
        if (calls != 0 || disposed != 0) return 1;
        if (q.First() != 8 || calls != 1 || disposed != 1) return 2;
        if (!q.SequenceEqual(new[]{8,3}) || calls != 4 || disposed != 2) return 3;
        try { Counted().Select<int,int>(v => { throw new ArgumentException(); }).First(); return 4; }
        catch (ArgumentException) {}
        return disposed == 3 ? 0 : 5;
    }
    public static int SetsAndZip() {
        int[] a = {4,3,2,3};
        if (!a.Distinct().Reverse().SequenceEqual(new[]{2,3,4})) return 1;
        if (!a.Union(new[]{2,8}).Except(new[]{3}).SequenceEqual(new[]{4,2,8})) return 2;
        if (!a.Intersect(new[]{2,3}).SequenceEqual(new[]{3,2})) return 3;
        if (!a.Zip(new[]{3,5}, (x,y)=>x*y).SequenceEqual(new[]{12,15})) return 4;
        if (!new object[]{1,"s",2}.OfType<int>().SequenceEqual(new[]{1,2})) return 5;
        return 0;
    }
    public static int Comparison() {
        if (Comparer<int>.Default.Compare(-2,1) >= 0 || Comparer<int>.Default.Compare(8,8) != 0) return 1;
        if (!StringComparer.OrdinalIgnoreCase.Equals("File","FILE") || StringComparer.Ordinal.Equals("File","FILE")) return 2;
        int[] a = {7,4,2};
        if (a.Aggregate((x,y)=>x-y) != 1 || a.Aggregate(20L,(x,y)=>x-y) != 7L) return 3;
        return 0;
    }
    public static int JoinsAndSelectors() {
        int[] left = {3,1,2}, right = {2,3,3};
        if (!left.Join(right, x=>x, y=>y, (x,y)=>x+y).SequenceEqual(new[]{6,6,4})) return 1;
        if (!left.GroupJoin(right, x=>x, y=>y, (x,items)=>items.Count()).SequenceEqual(new[]{2,0,1})) return 2;
        var group = right.GroupBy(v=>v, v=>v*2, (k,values)=>k + values.Sum());
        if (!group.SequenceEqual(new[]{6,15})) return 3;
        var flat = left.SelectMany((v,i)=>Enumerable.Repeat(i,2), (v,n)=>v+n);
        if (!flat.SequenceEqual(new[]{3,3,2,2,4,4})) return 4;
        return left.Aggregate(0L, (s,v)=>s+v, s=>(int)s*2) == 12 ? 0 : 5;
    }
    public static int Grouping() {
        var values = new[]{"ax","ay","bz"};
        var grouped = values.ToLookup(v => v[0]);
        if (grouped.Count != 2 || grouped['a'].Count() != 2 || grouped.Contains('z')) return 1;
        if (grouped['z'].Any()) return 2;
        var items = (IList<string>)grouped['a'];
        if (!items.IsReadOnly || items[1] != "ay" || items.IndexOf("ay") != 1) return 3;
        var copy = new string[3];
        items.CopyTo(copy,1);
        if (copy[0] != null || copy[1] != "ax" || copy[2] != "ay") return 4;
        try { items.Add("forbidden"); return 5; } catch (NotSupportedException) { return 0; }
    }
}
