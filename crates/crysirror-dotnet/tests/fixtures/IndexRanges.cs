// SPDX-License-Identifier: MPL-2.0
using System;
public static class IndexRanges
{
    public static int Identity()
    {
        Index first = 3;
        var end = Index.FromEnd(3);
        if (!first.Equals(Index.FromStart(3)) || !end.Equals((object)new Index(3, true))) return 1;
        if (first.Equals((object)3) || first.Equals((object)null) || end.Equals(first)) return 2;
        if (end.Value != 3 || !end.IsFromEnd || first.IsFromEnd || first.GetHashCode() != 3 || end.GetHashCode() != ~3) return 3;
        if (Index.Start.ToString() != "0" || Index.End.ToString() != "^0" || end.ToString() != "^3") return 4;
        if (first.GetOffset(-7) != 3 || end.GetOffset(int.MinValue) != int.MaxValue-2) return 5;
        Range r = new Range(first, end);
        if (!r.Equals(new Range(3, ^3)) || !r.Equals((object)new Range(3, ^3))) return 6;
        if (r.Equals((object)null) || r.Equals((object)first) || r.Equals(Range.All)) return 7;
        if (!r.Start.Equals(first) || !r.End.Equals(end) || r.ToString() != "3..^3") return 8;
        if (Range.EndAt(end).ToString() != "0..^3" || Range.StartAt(first).ToString() != "3..^0") return 9;
        if (r.GetHashCode() != HashCode.Combine(first.GetHashCode(),end.GetHashCode())) return 10;
        return 0;
    }
    public static int Boundaries()
    {
        for (int i = 0; i < 4; i++) {
            try {
                Index index;
                if (i == 0) index = new Index(-1, true);
                else if (i == 1) index = Index.FromStart(-1);
                else if (i == 2) index = Index.FromEnd(-1);
                else index = -1;
                return 1 + index.Value;
            } catch (ArgumentOutOfRangeException ex) {
                if (ex.ParamName != "value") return 2 + i;
            }
        }
        var indices = new[] {Index.Start, new Index(1), new Index(int.MaxValue), Index.End, ^1, ^int.MaxValue};
        foreach (int length in new[] {int.MinValue, -1, 0, 1, 2, int.MaxValue}) {
            foreach (Index start in indices) foreach (Index end in indices) {
                int a = start.GetOffset(length), b = end.GetOffset(length);
                bool valid = (uint)b <= (uint)length && (uint)a <= (uint)b;
                try {
                    var pair = new Range(start, end).GetOffsetAndLength(length);
                    if (!valid || a != pair.Offset || unchecked(b-a) != pair.Length) return 6;
                } catch (ArgumentOutOfRangeException ex) {
                    if (valid || ex.ParamName != "length") return 7;
                }
            }
        }
        return 0;
    }
    public static int Main() {
        int a = Identity(), b = Boundaries();
        Console.WriteLine(a); Console.WriteLine(b);
        return a | b;
    }
}
