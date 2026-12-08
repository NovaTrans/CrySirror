// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
using UnityEngine.Experimental.Rendering;
public static class ArrayImage
{
    public static byte[] Rgba(bool padded)
    {
        byte[] source = padded
            ? new byte[] {1, 2, 3, 4, 111, 112, 113, 114, 50, 60, 70, 80}
            : new byte[] {1, 2, 3, 4, 50, 60, 70, 80};
        return ImageConversion.EncodeArrayToPNG(source, GraphicsFormat.R8G8B8A8_UNorm, 1, 2, padded ? 8u : 0u);
    }
    public static byte[] Gray()
    {
        return ImageConversion.EncodeArrayToPNG(new byte[] {5, 19, 31, 79}, GraphicsFormat.R8_UNorm, 2, 2);
    }
    public static byte[] Rgb()
    {
        return ImageConversion.EncodeArrayToPNG(new byte[] {1, 2, 3, 4, 5, 6}, GraphicsFormat.R8G8B8_UNorm, 1, 2);
    }
}
