// SPDX-License-Identifier: MPL-2.0
using System;

public static class ArrayBufferProfiles
{
    enum First : ushort { One = 1 }
    enum Second : byte { Two = 2 }
    struct Pair { public int X, Y; }

    public static int Transfers()
    {
        Array src = Array.CreateInstance(typeof(ushort), new[] {2, 3}, new[] {-4, 5});
        src.SetValue((ushort)0x1234, -4, 5);
        src.SetValue((ushort)0x5678, -4, 6);
        int[,] dst = {{ -1, -1 }, { -1, -1 }};
        Buffer.BlockCopy(src, 1, dst, 2, 3);
        if (Buffer.ByteLength(src) != 12 || dst[0,0] != unchecked((int)0x7812ffff) ||
            dst[0,1] != unchecked((int)0xffffff56)) return 1;
        Buffer.SetByte(src, 1, 0xad);
        if ((ushort)src.GetValue(-4,5) != 0xad34 || Buffer.GetByte(src, 1) != 0xad) return 2;
        byte[] overlap = new byte[1536], expected = new byte[1536];
        for (int i=0; i<overlap.Length; i++) expected[i] = overlap[i] = (byte)(i * 37);
        Buffer.BlockCopy(overlap, 9, overlap, 23, 1201);
        for (int i=0; i<1201; i++) if (overlap[23+i] != expected[9+i]) return 3;
        Buffer.BlockCopy(overlap, 23, overlap, 1, 1201);
        for (int i=0; i<1201; i++) if (overlap[1+i] != expected[9+i]) return 4;
        Buffer.BlockCopy(overlap, overlap.Length, overlap, 4, 0);
        Array p = new Pair[2,1]; p.SetValue(new Pair {X=23,Y=9},1,0);
        Pair local = (Pair)p.GetValue(1,0); local.X = 0;
        if (((Pair)p.GetValue(1,0)).X != 23) return 5;
        Array.Clear(p, 1, 1);
        if (((Pair)p.GetValue(1,0)).Y != 0) return 6;
        return 0;
    }

    static int Profiles(bool mono)
    {
        Type pointer = typeof(int).MakePointerType();
        Array pointers = Array.CreateInstance(pointer, new[] { 2 });
        if (pointers.Length != 2 || pointers.GetType().GetElementType() != pointer) return 35;
        try { pointers.GetValue(0); return 36; } catch (NotSupportedException) {}
        try { pointers.SetValue(null, 0); return 37; } catch (NotSupportedException) {}
        try {
            Array last = Array.CreateInstance(typeof(int), new[] { 1 }, new[] { int.MaxValue });
            if (mono || last.GetUpperBound(0) != int.MaxValue) return 38;
        } catch (ArgumentOutOfRangeException e) { if (!mono || e.ParamName != "lengths") return 39; }
        try { Array.CreateInstance(typeof(int), new int[0]); return 40; }
        catch (ArgumentException e) { if (e.ParamName != (mono ? "lengths" : null)) return 41; }
        Array ranked = Array.CreateInstance(typeof(int), new int[32]);
        if (ranked.Rank != 32 || ranked.Length != 0) return 42;
        try { Array.CreateInstance(typeof(int), new int[33]); return 43; }
        catch (TypeLoadException) {}
        Array ar = new First[1,1];
        try {
            ar.SetValue(Second.Two,0,0);
            if (!mono || (ushort)(First)ar.GetValue(0,0)!=2) return 10;
            ar.SetValue((ushort)7,new int[]{0,0});
            if ((ushort)(First)ar.GetValue(0,0)!=7) return 11;
        } catch(InvalidCastException) { if(mono) return 12; }
        try {new short[1].SetValue(0x10001,0);return 13;} catch(ArgumentException ex) {
            if(ex.ParamName!=(mono?"value":null)) return 14;
        }
        try {new short[1].SetValue(new IntPtr(1),0);return 15;}
        catch(InvalidCastException) { if(!mono)return 16; }
        catch(ArgumentException) { if(mono)return 17; }
        try {Buffer.ByteLength(null);return 18;}catch(ArgumentNullException ex){if(ex.ParamName!="array")return 19;}
        try {Buffer.GetByte(new object[1],-1);return 20;}
        catch(ArgumentOutOfRangeException ex){if(!mono||ex.ParamName!="index")return 21;}
        catch(ArgumentException ex){if(mono||ex.ParamName!="array")return 22;}
        try {Buffer.BlockCopy(new object[1],-1,null,-1,0);return 23;}
        catch(ArgumentNullException ex){if(ex.ParamName!="dst")return 24;}
        try {Buffer.BlockCopy(new object[1],-1,new byte[1],0,0);return 25;}
        catch(ArgumentOutOfRangeException ex){if(!mono||ex.ParamName!="srcOffset")return 26;}
        catch(ArgumentException ex){if(mono||ex.ParamName!="src")return 27;}
        try {Buffer.BlockCopy(new byte[1],0,new byte[1],-1,-1);return 28;}
        catch(ArgumentOutOfRangeException ex){if(ex.ParamName!="dstOffset")return 29;}
        try {Buffer.GetByte(new byte[0],0);return 30;}
        catch(ArgumentOutOfRangeException ex){if(ex.ParamName!="index")return 31;}
        First[] en = { First.One };
        try {
            if(Buffer.ByteLength(en)!=2 || mono) return 32;
            Buffer.SetByte(en,1,0x20);
            if((ushort)en[0]!=0x2001) return 33;
        } catch(ArgumentException ex){if(!mono||ex.ParamName!=null)return 34;}
        return 0;
    }

    public static int MonoSemantics(){return Profiles(true);}
    public static int CoreSemantics(){return Profiles(false);}
    public static int Main(string[] args){
        int t=Transfers();
        return t!=0?t:(args.Length==0?MonoSemantics():CoreSemantics());
    }
}
