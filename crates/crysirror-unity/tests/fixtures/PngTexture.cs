// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
public static class PngTexture
{
    public static byte[] Encode(bool alpha)
    {
        var format = alpha ? TextureFormat.RGBA32 : TextureFormat.RGB24;
        var tex = new Texture2D(1, 2, format, false);
        tex.SetPixel(0, 0, new Color32(23, 38, 47, 50));
        tex.SetPixel(0, 1, new Color32(85, 98, 123, 16));
        return ImageConversion.EncodeToPNG(tex);
    }
}
