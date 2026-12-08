// SPDX-License-Identifier: MPL-2.0
using System;
using System.Globalization;
using System.Text;
public static class RuneProbe
{
    static long Add(long h,int v)=>unchecked(h*131+v);
    static long Add(long h,string text) {
        if(text==null)return Add(h,-1);
        foreach(char c in text) h=Add(h,c);
        return Add(h,65536);
    }
    static long Bit(long h,bool b)=>Add(h,b?1:0);
    static int[] Points()=>new int[]{0,9,31,32,65,97,127,128,0xA0,0xBC,0x130,0x131,
        0x3A3,0x3C2,0x660,0x2003,0x20AC,0x3042,0x4E00,0xD7FF,0xE000,0xFFFF,0x10000,0x10428,0x1F600,0x10FFFF};
    public static long Identity() {
        long h=3;
        foreach(int point in Points()){
            Rune r=new Rune(point),u=new Rune((uint)point);
            object box=u;
            h=Bit(h,r.Equals(box));h=Bit(h,r.Equals(u));h=Bit(h,r.Equals(null));h=Bit(h,r.Equals("x"));
            h=Add(h,r.GetHashCode());h=Add(h,r.Value);
            h=Add(h,r.Plane);h=Bit(h,r.IsAscii);h=Bit(h,r.IsBmp);
            h=Add(h,r.Utf8SequenceLength);h=Add(h,r.Utf16SequenceLength); h=Add(h,r.ToString());
            Rune t = new Rune('A');
            h=Add(h,r.CompareTo(t));h=Bit(h,r==t);h=Bit(h,r!=t);h=Bit(h,r<t);h=Bit(h,r<=t);h=Bit(h,r>t);h=Bit(h,r>=t);
            h=Add(h,((Rune)(int)point).Value);h=Add(h,((Rune)(uint)point).Value);
            if(point<=65535)h=Add(h,((Rune)(char)point).Value);
        }
        return Add(h,Rune.ReplacementChar.Value);
    }
    public static long Properties() {
        long h=5;
        foreach(int point in Points()){
            var r=new Rune(point);
            h=Add(h,(int)Rune.GetUnicodeCategory(r));h=Add(h,(int)(Rune.GetNumericValue(r)*100));
            h=Bit(h,Rune.IsControl(r));h=Bit(h,Rune.IsDigit(r));h=Bit(h,Rune.IsLetter(r));
            h=Bit(h,Rune.IsLetterOrDigit(r));h=Bit(h,Rune.IsLower(r));h=Bit(h,Rune.IsUpper(r));
            h=Bit(h,Rune.IsNumber(r));h=Bit(h,Rune.IsPunctuation(r));h=Bit(h,Rune.IsSeparator(r));
            h=Bit(h,Rune.IsSymbol(r));h=Bit(h,Rune.IsWhiteSpace(r));
            h=Add(h,Rune.ToUpperInvariant(r).Value);h=Add(h,Rune.ToLowerInvariant(r).Value);
            var culture=CultureInfo.GetCultureInfo("tr-TR");
            h=Add(h,Rune.ToUpper(r,culture).Value);h=Add(h,Rune.ToLower(r,culture).Value);
        }
        return h;
    }
    public static long Creation(){
        long h=7;
        foreach(int value in new[]{-1,0,0xD800,0xDC00,0x10FFFF,0x110000,int.MaxValue}){
            h=Bit(h,Rune.IsValid(value));h=Bit(h,Rune.IsValid((uint)value));
            h=Bit(h,Rune.TryCreate(value,out var r));h=Add(h,r.Value);
            h=Bit(h,Rune.TryCreate((uint)value,out r));h=Add(h,r.Value);
            h=Bit(h,Rune.TryCreate((char)value,out r));h=Add(h,r.Value);
            try{h=Add(h,new Rune(value).Value);}catch(ArgumentException e){h=Add(h,e.ParamName);}
            try{h=Add(h,new Rune((uint)value).Value);}catch(ArgumentException e){h=Add(h,e.ParamName);}
            try{h=Add(h,new Rune((char)value).Value);}catch(ArgumentException e){h=Add(h,e.ParamName);}
        }
        foreach(var pair in new[]{"ab","a\uDC00","\uD800a","😀","\uDBFF\uDFFF"}){
            h=Bit(h,Rune.TryCreate(pair[0],pair[1],out var r));h=Add(h,r.Value);
            try{h=Add(h,new Rune(pair[0],pair[1]).Value);}catch(ArgumentException e){h=Add(h,e.ParamName);}
        }
        const string s="A😀\uD800Z";
        for(int i=-1;i<=s.Length;i++){
            try{h=Add(h,Rune.GetRuneAt(s,i).Value);}catch(ArgumentException e){h=Add(Add(h,e.GetType().Name),e.ParamName);}
            try{h=Bit(h,Rune.TryGetRuneAt(s,i,out var r));h=Add(h,r.Value);}catch(ArgumentException e){h=Add(Add(h,e.GetType().Name),e.ParamName);}
        }
        return h;
    }
    public static long Encoding(){
        long h=11;
        foreach(int point in Points()){
            Rune r=new Rune(point);
            for(int n=0;n<=4;n++){
                byte[] b={99,99,99,99,99,99};char[] c={'!','!','!','!','!','!'};
                h=Bit(h,r.TryEncodeToUtf8(b.AsSpan(1,n),out int k)); h=Add(h,k);
                h=Bit(h,r.TryEncodeToUtf16(c.AsSpan(1,n),out k));h=Add(h,k);
                try{h=Add(h,r.EncodeToUtf8(b.AsSpan(1,n)));}catch(ArgumentException e){h=Add(h,e.ParamName);}
                try{h=Add(h,r.EncodeToUtf16(c.AsSpan(1,n)));}catch(ArgumentException e){h=Add(h,e.ParamName);}
                foreach(byte x in b)h=Add(h,x);foreach(char x in c)h=Add(h,x);
                h=Add(h,(int)Rune.DecodeFromUtf8(b.AsSpan(1,n),out var t,out k)); h=Add(Add(h,t.Value),k);
                h=Add(h,(int)Rune.DecodeLastFromUtf8(b.AsSpan(1,n),out t,out k)); h=Add(Add(h,t.Value),k);
                h=Add(h,(int)Rune.DecodeFromUtf16(c.AsSpan(1,n),out t,out k)); h=Add(Add(h,t.Value),k);
                h=Add(h,(int)Rune.DecodeLastFromUtf16(c.AsSpan(1,n),out t,out k)); h=Add(Add(h,t.Value),k);
            }
        }
        return h;
    }
    public static long Interfaces() {
        long h=13;
        foreach(int point in Points()){
            var rune=new Rune(point); object box=rune;
            h=Add(h,((IComparable)box).CompareTo(null));
            h=Add(h,((IComparable)box).CompareTo((object)new Rune(32)));
            h=Add(h,((IFormattable)box).ToString("X",null));
            for(int n=0;n<5;n++){
                byte[] b=new byte[4];char[] c=new char[4];
                h=Bit(h,((ISpanFormattable)box).TryFormat(c.AsSpan(0,n),out int w,"X",null));h=Add(h,w);
                h=Bit(h,((IUtf8SpanFormattable)box).TryFormat(b.AsSpan(0,n),out w,"G",null));h=Add(h,w);
                foreach(char x in c)h=Add(h,x);foreach(byte x in b)h=Add(h,x);
            }
        }
        return h;
    }
    public static void Main(){Console.WriteLine(Identity());Console.WriteLine(Properties());Console.WriteLine(Creation());Console.WriteLine(Encoding());Console.WriteLine(Interfaces());}
}
