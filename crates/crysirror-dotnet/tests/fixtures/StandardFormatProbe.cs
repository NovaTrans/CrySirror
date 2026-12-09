// SPDX-License-Identifier: MPL-2.0
using System;
using System.Buffers;
public static class StandardFormatProbe {
    static void Check(bool v,string label) { if(!v) throw new Exception(label); }
    public static int Main() {
        StandardFormat empty=default;
        Check(empty.IsDefault && empty.HasPrecision && empty.Precision==0 && empty.Symbol==0 && empty.ToString()=="","default");
        Check(StandardFormat.Parse((string)null)==empty && StandardFormat.Parse("")==empty,"empty parse");
        foreach(char ch in new char[]{'\0','G','x',' ','é','ÿ'}) {
            foreach(byte p in new byte[]{0,1,9,10,42,99,255}) {
                var a=new StandardFormat(ch,p);
                Check(a.Symbol==ch && a.Precision==p && a.HasPrecision==(p!=255) && a.IsDefault==(ch==0 && p==0),"fields");
                string symbol=ch.ToString();
                string printed=ch==0?"":symbol+(p==255?"":p.ToString());
                Check(a.ToString()==printed,"format");
                string encoded=symbol+(p==255?"":(p<10?"00":"0")+p.ToString());
                var chars=encoded.ToCharArray();
                var typed=StandardFormat.Parse((ReadOnlySpan<char>)chars);
                Check(StandardFormat.TryParse((ReadOnlySpan<char>)chars,out var parsed),"parse success");
                Check(typed==a && StandardFormat.Parse(encoded)==a && parsed.Equals(a) && a.Equals((object)parsed),"equality");
                Check(!a.Equals(null) && !a.Equals((object)encoded) && a.GetHashCode()==(ch^p),"identity");
                StandardFormat implicitSymbol=ch;
                Check(implicitSymbol.Precision==255 && (implicitSymbol!=a)==(p!=255),"implicit");
            }
        }
        foreach(string invalid in new string[]{"G+0","G-1","G١","G100","G999999","G2 ","AA","Āx"}) {
            var text=invalid.ToCharArray();
            Check(!StandardFormat.TryParse(text,out var bad) && bad==default,"parse invalid");
            try { StandardFormat.Parse(invalid); return 2; } catch(FormatException) {}
        }
        try { new StandardFormat('G',100); return 3; } catch(ArgumentOutOfRangeException err) {Check(err.ParamName=="precision","precision");}
        try { new StandardFormat('Ā',100); return 4; } catch(ArgumentOutOfRangeException err) {Check(err.ParamName=="precision","argument order");}
        try { new StandardFormat('Ā'); return 5; } catch(ArgumentOutOfRangeException err) {Check(err.ParamName=="symbol","symbol");}
        try { StandardFormat.TryParse("Ā7".ToCharArray(),out var bad); return 6; } catch(ArgumentOutOfRangeException err) {Check(err.ParamName=="symbol","TryParse symbol");}
        return 0;
    }
}
