// SPDX-License-Identifier: MPL-2.0
using System;
using System.Buffers.Text;

// Include all destination bytes in the oracle, even when bytesWritten is zero.
public static class Base64Buffers {
    static long Mix(long hash, int v) => unchecked((hash ^ (uint)v) * 1099511628211L);
    static long Result(long h, int status, int consumed, int written, byte[] destination) {
        h = Mix(Mix(Mix(h, status), consumed), written);
        for (int i = 0; i < destination.Length; ++i) h = Mix(h, destination[i]);
        return h;
    }
    static byte[] Buffer(int length) {
        var bytes = new byte[length];
        for (int i = 0; i < length; ++i) bytes[i] = (byte)(0xe3 - i);
        return bytes;
    }
    public static long Encode() {
        long h = 17;
        for (int n = 0; n <= 19; ++n) {
            var src = Buffer(n);
            for (int cap = 0; cap <= 32; ++cap) {
                for (int final = 0; final <= 1; ++final) {
                    var dst = Buffer(cap + 2);
                    int s = (int)Base64.EncodeToUtf8(src, new Span<byte>(dst, 1, cap), out int c, out int w, final != 0);
                    h = Result(h, s, c, w, dst);
                }
                var inplace = Buffer(cap + 2);
                int ip = (int)Base64.EncodeToUtf8InPlace(new Span<byte>(inplace, 1, cap), n, out int count);
                h = Result(h, ip, n, count, inplace);
            }
        }
        return h;
    }
    static string[] Corpus() => new string[] {
        "", " ", "\r\n\t ", "A", "AA", "AAA", "AQ==", "AZ==", "AXY=", "AA=A", "=AAA", "ABCD",
        "AA==A", "AA=\t= ", " Z m 8= ", "Zm9vYmFy", "Zm9v\n\t YmFy", "ABCDEF", "====",
        " \tAAAA A===  ", "AA== AAAA", "ZZ==    AA", "AAAAAA==!!", "????", "AAAA\u00a0",
        "AAAA\u0100BBB", "AAAA/+/+A", "A\fA==", "AA= \r x", "AAAA\r", "YWJjZA==\r\n",
        " YWJjZA== \t\n AA==", "AAAA AAAA\t\t\t\t AAAA", "  ABC", "A AA", " a = = "
    };
    public static long Validate() {
        long h = 23;
        foreach (string text in Corpus()) {
            char[] chars = text.ToCharArray();
            byte[] bytes = new byte[chars.Length];
            for (int i = 0; i < chars.Length; ++i) bytes[i] = (byte)chars[i];
            bool a = Base64.IsValid((ReadOnlySpan<char>)chars, out int ca);
            bool b = Base64.IsValid((ReadOnlySpan<byte>)bytes, out int cb);
            if (a != Base64.IsValid((ReadOnlySpan<char>)chars) || b != Base64.IsValid((ReadOnlySpan<byte>)bytes)) return -1;
            h = Mix(Mix(Mix(Mix(h, a ? 1 : 0), ca), b ? 1 : 0), cb);
        }
        return h;
    }
    public static long Decode() {
        long h = 29;
        foreach (string text in Corpus()) {
            var src = new byte[text.Length];
            for (int i = 0; i < src.Length; ++i) src[i] = (byte)text[i];
            for (int cap = 0; cap <= 12; ++cap) {
                for (int final = 0; final <= 1; ++final) {
                    var dst = Buffer(cap + 2);
                    int s = (int)Base64.DecodeFromUtf8(src, new Span<byte>(dst, 1, cap), out int c, out int w, final != 0);
                    h = Result(h, s, c, w, dst);
                }
            }
            int ip = (int)Base64.DecodeFromUtf8InPlace(src, out int count);
            h = Result(h, ip, 0, count, src);
        }
        return h;
    }
    // A fixed corpus generator mixes whitespace, padding, invalid symbols and
    // SIMD-sized runs, with independent final-block and destination limits.
    static uint Next(ref uint state) { state = unchecked(state * 1664525 + 1013904223); return state; }
    public static long RandomDecode(int seed, bool fullDestination) {
        uint state = (uint)seed;
        long h = 37;
        for (int t = 0; t < 256; ++t) {
            int length = (int)(Next(ref state) >> 24) % 100;
            var src = new byte[length];
            for (int i = 0; i < src.Length; ++i) {
                int digit = (int)(Next(ref state) >> 24);
                src[i] = (byte)(digit < 220 ? 'A' + digit % 26 : "=\t +/=?\r\n"[digit % 9]);
            }
            int cap = (int)(Next(ref state) >> 24) % 78;
            var dest = Buffer(cap);
            bool final = (Next(ref state) >> 31) != 0;
            int status = (int)Base64.DecodeFromUtf8(src, dest, out int consumed, out int written, final);
            // Hardware vector widths can change bytes beyond the returned prefix.
            if (!fullDestination) for (int k=written; k<dest.Length; ++k) dest[k]=0;
            h = Result(h,status,consumed,written,dest);
            int inplace = (int)Base64.DecodeFromUtf8InPlace(src, out int count);
            h = Result(h,inplace,0,count,src);
        }
        return h;
    }
    static long RandomCases(bool fullDestination) {
        long h = 0;
        for (int seed = 0; seed < 4; ++seed) h = unchecked(h * 397 + RandomDecode(seed,fullDestination));
        return h;
    }
    public static long Random() => RandomCases(true);
    public static long RandomPrefix() => RandomCases(false);
    public static long Lengths() {
        long h = 31;
        foreach (int n in new int[] { -1, int.MinValue, 0, 1, 2, 3, 4, 1610612732, 1610612733, 1610612734, int.MaxValue }) {
            try { h = Mix(h, Base64.GetMaxEncodedToUtf8Length(n)); }
            catch (ArgumentOutOfRangeException ex) { h = Mix(h, ex.ParamName == "length" ? -1 : -2); }
            try { h = Mix(h, Base64.GetMaxDecodedFromUtf8Length(n)); }
            catch (ArgumentOutOfRangeException ex) { h = Mix(h, ex.ParamName == "length" ? -1 : -2); }
        }
        return h;
    }
    public static int Main(string[] args) {
        return Encode() == 2072399074072055894L && Validate() == 8944492138152317279L
            && Decode() == -4810369745115305011L && Lengths() == -7986214596292477094L
            && RandomPrefix() == -5593355946825053681L
            && (args.Length == 0 || Random() == 408235053017087972L) ? 0 : 1;
    }
}
