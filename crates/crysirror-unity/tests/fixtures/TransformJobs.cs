// SPDX-License-Identifier: MPL-2.0
using System.Collections.Generic;
using Unity.Collections;
using Unity.Jobs;
using UnityEngine;
using UnityEngine.Jobs;

public static class TransformJobs {
    private struct Move : IJobParallelForTransform {
        public NativeArray<float> Seen;
        public bool Second;

        public void Execute(int index, TransformAccess transform) {
            if (Second) {
                if (index == 0) transform.localPosition = new Vector3(3, 0, 0);
            } else if (index == 1) {
                transform.position = new Vector3(10, 0, 0);
            } else {
                Seen[index] = transform.position.x;
            }
        }
    }

    public static int Run(Transform parent, Transform child) {
        parent.position = Vector3.zero;
        child.localPosition = new Vector3(2, 0, 0);
        var transforms = new TransformAccessArray(new Transform[] { child, parent });
        var seen = new NativeArray<float>(2, Allocator.Persistent);
        try {
            var first = new Move { Seen = seen }.Schedule(transforms);
            var second = new Move { Seen = seen, Second = true }.Schedule(transforms, first);
            second.Complete();
            first.Complete();
            return (int)seen[0] * 100 + (int)child.position.x;
        } finally {
            seen.Dispose();
            transforms.Dispose();
        }
    }
}

public static class TextureEdits {
    public static void Paint(Texture2D texture) {
        texture.SetPixels(new Color[] { Color.red, Color.blue });
    }

    public static int RedAtBottom(Texture2D texture) {
        return Mathf.RoundToInt(255f * texture.GetPixel(0, 0).r);
    }
}

public static class UIVertexStreams {
    public static int Check() {
        UIVertex vertex = new UIVertex();
        var values = new List<UIVertex>();
        for (int i = 0; i != 3; i++) {
            vertex.position = new Vector3(2 + i, 0f, 0f);
            vertex.color = new Color32((byte)(101 + i), 33, 44, 255);
            values.Add(vertex);
        }
        var positions = new List<Vector3> { new Vector3(-1, 0, 0) };
        var normals = new List<Vector3>();
        var tangents = new List<Vector4>();
        var uv0 = new List<Vector2>();
        var uv1 = new List<Vector2>();
        var colors = new List<Color32>();
        var indices = new List<int> { 44, 42, 55, 78 };
        CanvasRenderer.SplitUIVertexStreams(values, positions, colors, uv0, uv1, normals, tangents, indices);
        if (positions.Count != 3 || indices.Count != 3 || indices[0] != 0 || indices[1] != 1 || indices[2] != 2) return 1;
        indices[0] = 2;
        CanvasRenderer.CreateUIVertexStream(values, positions, colors, uv0, uv1, normals, tangents, indices);
        if (values.Count != 3 || values[0].position.x != 4 || values[0].color.r != 103) return 2;
        values.Clear();
        CanvasRenderer.SplitUIVertexStreams(values, positions, colors, uv0, uv1, normals, tangents, indices);
        return positions.Count == 0 && colors.Count == 0 && indices.Count == 0 ? 0 : 3;
    }
}

public static class MonotonicClock {
    public static long Now() { return System.Diagnostics.Stopwatch.GetTimestamp(); }
    public static long Frequency() { return System.Diagnostics.Stopwatch.Frequency; }
}
