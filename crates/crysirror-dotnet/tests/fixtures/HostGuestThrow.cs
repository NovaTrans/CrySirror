// SPDX-License-Identifier: MPL-2.0
using System;
using System.Runtime.CompilerServices;
namespace HostGuestThrow
{
    public sealed class AssetException : Exception
    {
        public int Tag;
        public AssetException(string context) : base("asset/" + context) { Tag = 41; }
    }
    public static class Probe
    {
        [MethodImpl(MethodImplOptions.InternalCall)] public static extern void Raise(string context);
        // Keep the runtime-provided call out of the reference-runtime method's IL.
        [MethodImpl(MethodImplOptions.NoInlining)] static void FromHost() { Raise("texture"); }

        public static int Run(bool native)
        {
            AssetException caught = null;
            int finalizers = 0;
            try {
                try {
                    if (native) FromHost(); else throw new AssetException("texture");
                } catch (AssetException ex) { caught = ex; throw; }
                finally { finalizers++; }
            } catch (Exception ex) {
                if (caught == null || !Object.ReferenceEquals(caught, ex)) return 1;
                if (caught.Tag != 41 || ex.Message != "asset/texture") return 2;
                return finalizers == 1 ? 0 : 3;
            }
            return 4;
        }
        public static int Main() { return Run(false); }
    }
}
