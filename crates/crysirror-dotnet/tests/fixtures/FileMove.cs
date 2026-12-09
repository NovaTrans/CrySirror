// SPDX-License-Identifier: MPL-2.0
using System;
using System.IO;

public static class FileMove
{
    public static int Run(string dir)
    {
        Directory.CreateDirectory(dir);
        var src = Path.Combine(dir, "original.bin");
        var dst = Path.Combine(dir, "occupied.bin");
        var moved = Path.Combine(dir, "moved.bin");
        File.WriteAllBytes(src,new byte[]{17,71});
        File.WriteAllBytes(dst,new byte[]{90});
        File.Move(src,src);
        try { File.Move(src,dst); return 1; } catch (IOException) { }
        if (File.ReadAllBytes(src)[1]!=71 || File.ReadAllBytes(dst)[0]!=90) return 2;
        try { File.Move(src,Path.Combine(dir,"missing-parent/leaf")); return 3; } catch (DirectoryNotFoundException) { }
        if (!File.Exists(src)) return 4;
        try { File.Move(moved,dst); return 5; } catch (FileNotFoundException) { }
        var info = new FileInfo(src);
        try { info.MoveTo(dst); return 6; } catch (IOException) { }
        if (info.Name!="original.bin") return 7;
        info.MoveTo(moved);
        if (info.Name!="moved.bin" || File.Exists(src) || File.ReadAllBytes(moved)[0]!=17) return 8;
        File.Move(moved,src);
        if (File.Exists(moved) || File.ReadAllBytes(src)[1]!=71) return 9;
        File.Delete(src); File.Delete(dst); Directory.Delete(dir);
        return 0;
    }
    public static int Main(string[] args) { return Run(args[0]); }
}
