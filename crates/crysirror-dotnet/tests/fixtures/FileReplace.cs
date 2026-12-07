// SPDX-License-Identifier: MPL-2.0
using System;
using System.IO;

public static class FileReplace
{
    public static int Run(string dir)
    {
        Directory.CreateDirectory(dir);
        var src = Path.Combine(dir,"src");
        var dst = Path.Combine(dir,"dst");
        File.WriteAllBytes(src,new byte[]{3,4});
        File.WriteAllBytes(dst,new byte[]{7,8,9});
        File.Move(src,dst,true);
        if (File.Exists(src) || File.ReadAllBytes(dst).Length!=2 || File.ReadAllBytes(dst)[0]!=3) return 1;
        try { File.Move(src,dst,true); return 2; } catch (FileNotFoundException) { }
        if (File.ReadAllBytes(dst)[1]!=4) return 3;
        File.Move(dst,dst,true);
        var info = new FileInfo(dst);
        info.MoveTo(src,true);
        if (File.Exists(dst) || info.Name!="src" || File.ReadAllBytes(src)[1]!=4) return 4;
        File.Delete(src); Directory.Delete(dir);
        return 0;
    }
    public static int Main(string[] args) => Run(args[0]);
}
