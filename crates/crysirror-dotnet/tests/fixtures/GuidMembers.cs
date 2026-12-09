// SPDX-License-Identifier: MPL-2.0
using System;

public static class GuidMembers {
    static long Mix(long a,int b) => unchecked(a * 16777619 + b);
    public static long Order() {
        byte[] a=new byte[16], b=new byte[16];
        long h=37;
        for(int n=0;n<16;n++) foreach(byte v in new byte[]{0,1,127,128,255}) {
            a[n]=v;
            b[n]=unchecked((byte)(255-v));
            Guid x=new Guid(a), y=new Guid(b);
            foreach(Guid z in new[]{x,y}) {
                h=Mix(h,x==z?1:0); h=Mix(h,x!=z?1:0);
                h=Mix(h,x<z?1:0); h=Mix(h,x<=z?1:0);
                h=Mix(h,x>z?1:0); h=Mix(h,x>=z?1:0);
                h=Mix(h,x.CompareTo(z)); h=Mix(h,x.CompareTo((object)z));
                h=Mix(h,x.Equals(z)?1:0); h=Mix(h,x.Equals((object)z)?1:0);
                h=Mix(h,x.GetHashCode());
            }
            a[n]=b[n]=0;
        }
        Guid empty=default;
        try { empty.CompareTo((object)""); } catch(ArgumentException e) {h=Mix(h,e.ParamName=="value"?31:13);}
        return Mix(h,empty.CompareTo(null));
    }

    public static long Bytes() {
        var data=new byte[16];
        for(int i=0;i<16;i++) data[i]=(byte)(i*17);
        long h=13;
        foreach(bool big in new[]{false,true}) {
            var x=new Guid(new ReadOnlySpan<byte>(data),big);
            foreach(byte b in x.ToByteArray(big)) h=Mix(h,b);
            foreach(byte b in x.ToByteArray()) h=Mix(h,b);
            for(int len=0;len<=17;len++) {
                var dst=new byte[19]; for(int i=0;i<dst.Length;i++) dst[i]=0xfa;
                var span=new Span<byte>(dst,1,len);
                h=Mix(h,x.TryWriteBytes(span,big,out int written)?1:0);h=Mix(h,written);
                foreach(byte b in dst) h=Mix(h,b);
                h=Mix(h,x.TryWriteBytes(span)?1:0);foreach(byte b in dst) h=Mix(h,b);
            }
        }
        var tail=new byte[]{8,9,10,11,12,13,14,15};
        foreach(Guid x in new[]{new Guid(-7,-8,-9,tail),new Guid(-7,-8,-9,8,9,10,11,12,13,14,15),
                                new Guid(0xffffffffu,(ushort)0xffee,(ushort)0xbbaa,8,9,10,11,12,13,14,15),
                                new Guid(new ReadOnlySpan<byte>(data))}) foreach(byte b in x.ToByteArray()) h=Mix(h,b);
        foreach(int len in new[]{0,7,15,17}) {
            try { new Guid(new byte[len]); } catch(ArgumentException e) {h=Mix(h,e.ParamName=="b"?1:-1);}
            try { new Guid(new ReadOnlySpan<byte>(new byte[len]),true); } catch(ArgumentException e) {h=Mix(h,e.ParamName=="b"?3:-3);}
        }
        return h;
    }

    public static long Text() {
        long h=53;
        Guid x=new Guid("00112233-4455-6677-8899-aabbccddeeff");
        foreach(string format in new[]{"D","N","X","B","P"}) {
            string s=x.ToString(format,null);
            foreach(string t in new[]{s," "+s+" ","bad"}) {
                var chars=new ReadOnlySpan<char>(t.ToCharArray());
                var spec=new ReadOnlySpan<char>(format.ToCharArray());
                Guid g;
                h=Mix(h,Guid.TryParse(t,out g)?1:0);h=Mix(h,g.GetHashCode());
                h=Mix(h,Guid.TryParse(t,null,out g)?1:0);h=Mix(h,g.GetHashCode());
                h=Mix(h,Guid.TryParse(chars,out g)?1:0);h=Mix(h,g.GetHashCode());
                h=Mix(h,Guid.TryParse(chars,null,out g)?1:0);h=Mix(h,g.GetHashCode());
                h=Mix(h,Guid.TryParseExact(t,format,out g)?1:0);h=Mix(h,g.GetHashCode());
                h=Mix(h,Guid.TryParseExact(chars,spec,out g)?1:0);h=Mix(h,g.GetHashCode());
                if(t!="bad") foreach(Guid parsed in new[]{Guid.Parse(t),Guid.Parse(t,null),Guid.Parse(chars),Guid.Parse(chars,null),
                                                            Guid.ParseExact(t,format),Guid.ParseExact(chars,spec)}) h=Mix(h,parsed.GetHashCode());
                foreach(int length in new[]{0,1,s.Length-1,s.Length,s.Length+1}) {
                    var ch=new char[length+2];var bytes=new byte[length+2];
                    ch[0]=ch[length+1]='!';bytes[0]=bytes[length+1]=199;
                    var charSpan=new Span<char>(ch,1,length);var byteSpan=new Span<byte>(bytes,1,length);
                    h=Mix(h,x.TryFormat(charSpan,out int n,spec)?1:0);h=Mix(h,n);
                    foreach(char c in ch) h=Mix(h,c);
                    h=Mix(h,x.TryFormat(byteSpan,out n,spec)?1:0);h=Mix(h,n);
                    foreach(byte b in bytes) h=Mix(h,b);
                }
            }
        }
        return h;
    }
    public static int Main() {Console.WriteLine(Order());Console.WriteLine(Bytes());Console.WriteLine(Text());return 0;}
}
