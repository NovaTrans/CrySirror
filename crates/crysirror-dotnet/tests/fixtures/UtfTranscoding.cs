// SPDX-License-Identifier: MPL-2.0
using System;
using System.Text.Unicode;

public static class UtfTranscoding
{
    static long Add(long h,int n) => unchecked(h*1099511628211L+n);
    static long Read(long h,byte[] data)
    {
        h=Add(h,Utf8.IsValid(data)?1:0);
        for(int flags=0;flags<4;flags++)
            for(int cap=0;cap<=6;cap++) {
                var dest=new char[8];
                for(int i=0;i<dest.Length;i++) dest[i]='!';
                var status=Utf8.ToUtf16(data,dest.AsSpan(1,cap),out int read,out int written,(flags&1)!=0,(flags&2)!=0);
                h=Add(Add(Add(h,(int)status), read), written);
                for(int i=0;i<dest.Length;i++) h=Add(h,dest[i]);
            }
        return h;
    }
    static long Write(long h,char[] data)
    {
        for(int flags=0;flags<4;flags++)
            for(int cap=0;cap<=12;cap++) {
                var dest=new byte[14];
                for(int i=0;i<dest.Length;i++) dest[i]=0xCC;
                var status=Utf8.FromUtf16(data,dest.AsSpan(1,cap),out int read,out int written,(flags&1)!=0,(flags&2)!=0);
                h=Add(Add(Add(h,(int)status),read),written);
                for(int i=0;i<dest.Length;i++) h=Add(h,dest[i]);
            }
        return h;
    }
    public static long Run()
    {
        long h=1;
        foreach(var bytes in new byte[][] {
            new byte[0], new byte[]{65,0,127}, new byte[]{0xC2,0x80,0xDF,0xBF},
            new byte[]{0xE0,0xA0,0x80,0xEF,0xBF,0xBF},new byte[]{0xF0,0x90,0x80,0x80,0xF4,0x8F,0xBF,0xBF},
            new byte[]{65,0xE2},new byte[]{0xE2,0x82},new byte[]{0xE2,0x82,65},
            new byte[]{0xED,0xA0,0x80},new byte[]{0xE0,0x9F,0xBF},new byte[]{0xF4,0x90,0x80,0x80},
            new byte[]{0xF0,0x80},new byte[]{0x80,65,0xFF},new byte[]{65,0xF0,0x9F,0x98,0x80,0xC0,0xAF} })
            h=Read(h,bytes);
        for(int i=0;i<256;i++){
            h=Add(h,Utf8.IsValid(new byte[]{(byte)i})?1:0);
            h=Add(h,Utf8.IsValid(new byte[]{(byte)i,0x90,0x80,0x80})?1:0);
        }
        foreach(var chars in new string[]{"","\0A\u007F","\u0080\u07FF\u0800","\uD7FF\uE000\uFFFF",
            "\uD800\uDC00","\uDBFF\uDFFF","A\uD800","\uDC00\uD800A","\uD800\uD800\uDC00","A😀Z" })
            h=Write(h,chars.ToCharArray());
        return h;
    }
    public static void Main()=>Console.WriteLine(Run());
}
