// SPDX-License-Identifier: MPL-2.0
using System;
using System.IO;

public static class DirectoryMutation
{
    // Caller supplies a disposable directory under the guest's writable root.
    public static int Run(string parent)
    {
        Directory.CreateDirectory(parent);
        string nested = Path.Combine(parent, "nested");
        string file = Path.Combine(nested, "payload.bin");
        if (Directory.Exists(nested) || Directory.GetDirectories(parent).Length != 0) return 1;
        DirectoryInfo info = Directory.CreateDirectory(nested);
        if (!info.Exists || !Directory.Exists(nested) || Directory.GetFiles(nested).Length != 0) return 2;
        Directory.CreateDirectory(nested);
        if (Directory.GetDirectories(parent).Length != 1 || File.Exists(file)) return 3;
        File.WriteAllBytes(file, new byte[] {17, 71});
        if (!File.Exists(file) || Directory.GetFiles(nested, "*.bin").Length != 1) return 4;
        if (File.ReadAllBytes(file)[1] != 71) return 5;
        try { Directory.CreateDirectory(file); return 6; } catch (IOException) {}
        File.Delete(file);
        if (File.Exists(file) || Directory.GetFiles(nested).Length != 0) return 7;
        Directory.Delete(nested);
        if (Directory.Exists(nested) || Directory.GetDirectories(parent).Length != 0) return 8;
        Directory.Delete(parent);
        return Directory.Exists(parent) ? 9 : 0;
    }

    public static int Main(string[] args) { return Run(args[0]); }
}
