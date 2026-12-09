// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
public static class LoadImageFormats
{
    public static int Read(byte[] png, byte[] jpeg)
    {
        var target = new Texture2D(4, 4, TextureFormat.RGB24, true);
        if (!ImageConversion.LoadImage(target, png)) return 1;
        if (target.width != 2 || target.height != 2 || target.mipmapCount != 2 || target.format != TextureFormat.ARGB32) return 2;
        var raw = target.GetRawTextureData();
        if (raw.Length != 20 || raw[0] != 80 || raw[1] != 50 || raw[2] != 60 || raw[3] != 70) return 3;
        var pix = target.GetPixels32();
        if (pix[0].a!=80 || pix[0].r!=50 || pix[2].a!=4 || pix[2].b!=3) return 4;
        if (!ImageConversion.LoadImage(target, jpeg)) return 5;
        if (target.format != TextureFormat.RGB24 || target.width != 4 || target.height != 2 || target.mipmapCount != 3) return 6;
        raw=target.GetRawTextureData();
        if (raw.Length!=33 || raw[0]<125 || raw[0]>131 || raw[1]<29 || raw[1]>35 || raw[2]<61 || raw[2]>67) return 7;
        if (!ImageConversion.LoadImage(target,png,true)) return 8;
        try { target.GetPixels32(); return 10; } catch (UnityException ex) { if (!ex.Message.Contains("not readable")) return 11; }
        var dxt = new Texture2D(4,4,TextureFormat.DXT1,false);
        if (ImageConversion.LoadImage(dxt, jpeg) || ImageConversion.LoadImage(dxt,png)) return 9;
        return 0;
    }
}
