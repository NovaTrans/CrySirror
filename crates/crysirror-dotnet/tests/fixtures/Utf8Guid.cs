// SPDX-License-Identifier: MPL-2.0
using System;
using System.Buffers;
using System.Buffers.Text;

public static class Utf8Guid {
    static long Mix(long hash, int n) => unchecked(hash * 16777619 + n);

    public static long Formats() {
        long h = 17;
        var value = new Guid("01456789-abcd-ef01-2345-6789abcdef01");
        foreach (char f in "\0DdBbPpNnXx!")
        foreach (byte precision in new byte[]{0, 4, 255})
        foreach (int cap in new int[]{0, 31, 32, 35, 36, 37, 38, 39}) {
            var dst = new byte[cap + 2];
            for (int j=0; j<dst.Length; j++) dst[j]=(byte)(200+j);
            int count=71, status;
            try { status=Utf8Formatter.TryFormat(value,new Span<byte>(dst,1,cap),out count,new StandardFormat(f,precision))?1:0; }
            catch (FormatException) { status=-1; }
            h=Mix(Mix(h,count),status);
            foreach (byte b in dst) h=Mix(h,b);
        }
        return h;
    }

    static long Parse(long h, byte[] data, int n, char f) {
        var value = new Guid("01456789-abcd-ef01-2345-6789abcdef01");
        int count=71, status;
        try { status=Utf8Parser.TryParse(new ReadOnlySpan<byte>(data,1,n),out value,out count,f)?1:0; }
        catch (FormatException) { status=-1; }
        h=Mix(Mix(h,count),status);
        foreach (byte b in value.ToByteArray()) h=Mix(h,b);
        return h;
    }

    public static long Parses() {
        long h=19;
        var value = new Guid("01456789-abcd-ef01-2345-6789abcdef01");
        foreach (string form in new string[]{"D","B","P","N"}) {
            string s=value.ToString(form);
            byte[] src=new byte[s.Length+3];
            for (int j=0; j<s.Length; j++) src[j+1]=(byte)s[j];
            foreach (char f in "\0DdBbPpNnXx!") {
                for (int n=0; n<=s.Length; n++) h=Parse(h,src,n,f);
                foreach(byte suffix in new byte[]{0, 32, 33, 48, 65, 70, 71, 97, 102, 127, 255}) {
                    src[s.Length+1]=suffix;
                    h=Parse(h,src,s.Length+1,f);
                }
            }
            for(int j=0;j<s.Length;j++) {
                byte orig=src[j+1];
                foreach(byte repl in new byte[]{32, 43, 45, 65, 120, 255}) {
                    src[j+1]=repl;
                    h=Parse(h,src,s.Length,form[0]);
                }
                src[j+1]=orig;
            }
        }
        return h;
    }

    public static int Main() {
        Console.WriteLine(Formats());
        Console.WriteLine(Parses());
        return 0;
    }
}
