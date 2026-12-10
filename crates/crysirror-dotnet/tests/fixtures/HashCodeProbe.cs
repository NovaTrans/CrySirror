// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections.Generic;
public static class HashCodeProbe
{
    sealed class Key {
        public int Value;
        public override int GetHashCode() { return Value; }
    }
    sealed class Comparer : IEqualityComparer<Key> {
        public int Calls;
        public bool Equals(Key a, Key b) { return a == b; }
        public int GetHashCode(Key a) {
            Calls++;
            if (a == null) throw new InvalidOperationException();
            if (a.Value < 0) throw new ArgumentException();
            return a.Value + 19;
        }
    }
    static int Combine(int count) {
        switch(count) {
        case 1: return HashCode.Combine(10);
        case 2: return HashCode.Combine(10,11);
        case 3: return HashCode.Combine(10,11,12);
        case 4: return HashCode.Combine(10,11,12,13);
        case 5: return HashCode.Combine(10,11,12,13,14);
        case 6: return HashCode.Combine(10,11,12,13,14,15);
        case 7: return HashCode.Combine(10,11,12,13,14,15,16);
        default: return HashCode.Combine(10,11,12,13,14,15,16,17);
        }
    }

    public static int Run() {
        HashCode a = default, b = default;
        for (int i=0; i<8; i++) {
            a.Add(10+i);
            if (a.ToHashCode()!=Combine(i+1)) return 1+i;
        }
        var key = new Key {Value=10};
        if (HashCode.Combine(key, (Key)null)!=HashCode.Combine(10, 0)) return 9;
        var cmp = new Comparer();
        b.Add(key,cmp); b.Add((Key)null,cmp); b.Add(key,null);
        if (cmp.Calls!=1 || b.ToHashCode()!=HashCode.Combine(29,0,10)) return 10;
        int before=b.ToHashCode();
        try {b.Add(new Key{Value=-1},cmp);return 11;} catch(ArgumentException) {}
        if(cmp.Calls!=2 || b.ToHashCode()!=before) return 12;
        var copy=b; copy.Add(4);
        if (copy.ToHashCode()!=HashCode.Combine(29,0,10,4) || b.ToHashCode()!=before) return 13;
        if((10,11,12,13,14,15,16).GetHashCode()!=Combine(7)) return 14;
        byte[] bytes=new byte[42];
        for(int i=0;i<bytes.Length;i++) bytes[i]=(byte)(i*89+51);
        for(int prefix=0;prefix<4;prefix++) for(int n=0;n<40;n++) {
            a=default; b=default;
            for(int k=0;k<prefix;k++){a.Add(k+81); b.Add(k+81);}
            a.AddBytes(new ReadOnlySpan<byte>(bytes,1,n));
            int i=0;
            for(;i+4<=n;i+=4) b.Add(BitConverter.ToInt32(bytes,i+1));
            for(;i<n;i++) b.Add((int)bytes[1+i]);
            if(a.ToHashCode()!=b.ToHashCode()) return 15;
        }
        a=default; b=default;
        a.AddBytes(default);
        if(a.ToHashCode()!=b.ToHashCode()) return 16;
        object box=a;
        try {box.GetHashCode();return 17;} catch(NotSupportedException) {}
        try {box.Equals(box);return 18;} catch(NotSupportedException) {}
        return 0;
    }
    public static int Main(){return Run();}
}
