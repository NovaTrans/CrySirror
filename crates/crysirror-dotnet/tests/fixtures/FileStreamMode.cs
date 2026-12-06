// SPDX-License-Identifier: MPL-2.0
using System;
using System.IO;

public static class FileStreamMode {
    public static int Probe(string path, bool mono) {
        foreach (bool async in new[]{false,true}) {
            foreach(int buffer in new[]{-1,0,1,64}) {
                bool invalid=buffer<0 || (mono && buffer==0);
                File.WriteAllBytes(path,new byte[]{3,4,5});
                try {
                    using(var s=new FileStream(path,FileMode.Create,FileAccess.Write,FileShare.Read,buffer,async)) {
                        if(invalid || s.IsAsync!=async || s.Length!=0) return 1;
                        s.WriteByte(93); s.Flush();
                        s.Close();
                        if(s.IsAsync!=async) return 2;
                    }
                } catch(ArgumentOutOfRangeException e) {
                    if(!invalid || e.ParamName!="bufferSize") return 3;
                }
                var read=File.ReadAllBytes(path);
                if(invalid ? (read.Length!=3 || read[0]!=3) : (read.Length!=1 || read[0]!=93)) return 4;
            }
        }
        return 0;
    }
    public static int AsyncRoundTrip(string path) {
        byte[] dst = {11,12,13,14,15};
        using(var s=new FileStream(path,FileMode.Create,FileAccess.ReadWrite,FileShare.Read,64,true)) {
            byte[] src = { 12, 16, 32, 64, 128 };
            s.WriteAsync(src,1,3).GetAwaiter().GetResult();
            if(s.Position!=3) return 1;
            s.FlushAsync().GetAwaiter().GetResult();
            s.Position=0;
            if(s.ReadAsync(dst,1,2).GetAwaiter().GetResult()!=2 || s.Position!=2) return 2;
            if(s.ReadByte()!=64 || s.ReadAsync(dst,0,1).GetAwaiter().GetResult()!=0) return 3;
        }
        byte[] saved=File.ReadAllBytes(path);
        return dst[0]==11 && dst[1]==16 && dst[2]==32 && dst[3]==14 && saved.Length==3 && saved[2]==64 ? 0 : 4;
    }
    public static int ReadAssembly(string path) {
        byte[] header = { 17, 0, 0, 23 };
        using (var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read, 128, true)) {
            if (stream.ReadAsync(header, 1, 2).GetAwaiter().GetResult() != 2 || stream.Position != 2) return 1;
            if (header[0] != 17 || header[1] != 'M' || header[2] != 'Z' || header[3] != 23) return 2;
            long last = stream.Seek(-1, SeekOrigin.End);
            int tail = stream.ReadByte();
            stream.Position = last;
            if (stream.ReadAsync(header, 1, 2).GetAwaiter().GetResult() != 1 || header[1] != tail) return 3;
            if (stream.ReadAsync(header, 1, 2).GetAwaiter().GetResult() != 0) return 4;
            stream.Position = 0;
            return stream.ReadByte() == 'M' && stream.Position == 1 ? 0 : 5;
        }
    }
    public static int Main(string[] args) {int n=Probe(args[0],args[1]=="mono");return n==0 ? AsyncRoundTrip(args[0]) : n;}
}
