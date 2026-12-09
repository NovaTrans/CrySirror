// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections;
using System.Collections.Generic;
using System.Text;

public static class RuneEnumerator
{
    static long Add(long h, int x) => unchecked(h * 131 + x);
    static long Step(long h, IEnumerator it)
    {
        h = Add(h, it.MoveNext() ? 1 : 0);
        return Add(h, ((Rune)it.Current).Value);
    }
    public static long Run()
    {
        long h = 17;
        foreach (string s in new[] { "", "A", "A😀B", "\ud800X\udc00", "\ud800\ud800\udc00" })
        {
            var it = s.EnumerateRunes();
            h = Add(h, it.Current.Value);
            h = Add(h, it.MoveNext() ? 1 : 0);
            var copy = it.GetEnumerator();
            h = Add(h, copy.Current.Value);
            for (int i = 0; i < s.Length + 2; ++i)
            {
                h = Add(h, copy.MoveNext() ? 1 : 0);
                h = Add(h, copy.Current.Value);
            }
            object boxed = it;
            var plain = ((IEnumerable)boxed).GetEnumerator();
            var typed = ((IEnumerable<Rune>)boxed).GetEnumerator();
            h = Add(h, ((Rune)plain.Current).Value);
            h = Add(h, typed.Current.Value);
            h = Step(h, plain);
            h = Step(h, typed);
            plain.Reset();
            h = Add(h, ((Rune)plain.Current).Value);
            h = Step(h, plain);
            typed.Dispose();
            h = Add(h, typed.Current.Value);
            h = Step(h, typed);
            h = Add(h, it.Current.Value);
        }
        var empty = default(StringRuneEnumerator);
        try { h = Add(h, empty.MoveNext() ? 1 : 0); }
        catch (NullReferenceException) { h = Add(h, -1); }
        return h;
    }
    public static void Main() => Console.WriteLine(Run());
}
