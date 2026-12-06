// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
public static class ComponentLookup
{
    public static int Get()
    {
        var first = new GameObject("first");
        var second = new GameObject("second");
        var camera = (Camera)first.AddComponent(typeof(Camera));
        camera.enabled = false;
        if (!object.ReferenceEquals(first.transform, first.GetComponent<Transform>())) return 1;
        if (!object.ReferenceEquals(camera, first.transform.GetComponent<Camera>())) return 2;
        if (!object.ReferenceEquals(camera.transform.GetComponent(typeof(Camera)), camera)) return 3;
        if (second.GetComponent<Camera>() != null || second.transform.GetComponent<Camera>() != null) return 4;
        first.SetActive(false);
        if (!object.ReferenceEquals(camera, first.GetComponent<Camera>())) return 5;
        return 0;
    }
    public static int Try()
    {
        var first = new GameObject("first");
        var second = new GameObject("second");
        var camera = (Camera)first.AddComponent(typeof(Camera));
        Camera result = null;
        if (!first.TryGetComponent<Camera>(out result) || !object.ReferenceEquals(result, camera)) return 1;
        if (second.TryGetComponent<Camera>(out result) || result != null) return 2;
        if (!first.transform.TryGetComponent<Camera>(out result) || !object.ReferenceEquals(result, camera)) return 3;
        if (second.transform.TryGetComponent<Camera>(out result) || result != null) return 4;
        return 0;
    }
}
