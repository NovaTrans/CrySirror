// SPDX-License-Identifier: MPL-2.0
using System;
public static class ModuleIdentity {
    public static int Read(int i) {
        var module = typeof(ModuleIdentity).Module;
        var mvid = module.ModuleVersionId;
        if (mvid != typeof(ModuleIdentity).Assembly.ManifestModule.ModuleVersionId)
            return -1;
        return mvid.ToByteArray()[i];
    }
    public static int Main() {
        for (int i=0;i<16;i++) Console.WriteLine(Read(i));
        return 0;
    }
}
