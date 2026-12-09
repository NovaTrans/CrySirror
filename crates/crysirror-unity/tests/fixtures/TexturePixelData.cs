// SPDX-License-Identifier: MPL-2.0
using Unity.Collections;
using UnityEngine;

public static class TexturePixelData {
    public static int Run() {
        var tex = new Texture2D(4, 4, TextureFormat.DXT1, true);
        tex.LoadRawTextureData(new byte[24]);
        tex.Apply(false, false);
        // DXT1 solid red and green blocks; skip one 16-bit source element.
        ushort[] enc = { 0xbeef, 0xf800, 0, 0, 0 };
        tex.SetPixelData(enc, 1, 1);
        var raw = tex.GetRawTextureData();
        if (raw.Length != 24 || raw[8]!=0 || raw[9]!=248 || raw[0]!=0 || raw[17]!=0) return 1;
        var red=tex.GetPixels32(1)[0];
        if (red.r!=255 || red.g!=0 || red.a!=255) return 2;
        tex.Apply(false,false);
        var fill = new NativeArray<byte>(9, Allocator.Persistent);
        try {
            for(int j=0; j<9; j++) fill[j]=0;
            fill[0]=128; fill[1]=224; fill[2]=7;
            tex.SetPixelData(fill,2,1);
        } finally { fill.Dispose(); }
        tex.Apply(false,false);
        raw=tex.GetRawTextureData();
        var green=tex.GetPixels32(2)[0];
        if (raw[9]!=248 || raw[16]!=224 || raw[17]!=7 || green.r!=0 || green.g!=255) return 3;
        try { tex.SetPixelData(enc,1,-1); return 4; }
        catch(UnityException) {}
        return tex.GetRawTextureData()[9]==248 ? 0 : 5;
    }
}
