// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
public static class MeshSurface
{
    public static int Run(Mesh mesh)
    {
        mesh.Clear(false);
        // Two triangles share the origin and X edge. A third has the same
        // positions as the first but split indices and reversed UVs.
        mesh.vertices = new[]{Vector3.zero, Vector3.right, Vector3.up, Vector3.forward,
            Vector3.zero, Vector3.right, Vector3.up};
        mesh.uv = new[]{Vector2.zero, Vector2.right, Vector2.up, Vector2.up,
            Vector2.zero, Vector2.left, Vector2.up};
        mesh.subMeshCount = 2;
        mesh.SetIndices(new[]{0,1,2, 0,3,1},MeshTopology.Triangles,0);
        mesh.SetIndices(new[]{0,1,2},MeshTopology.Triangles,1,true,4);
        mesh.RecalculateNormals();
        var n = mesh.normals;
        if (n.Length != 7 || mesh.tangents.Length != 0) return 1;
        if (n[0] != (Vector3.up+Vector3.forward).normalized || n[1] != n[0]) return 2;
        if (n[2] != Vector3.forward || n[3] != Vector3.up || n[4] != Vector3.forward) return 3;
        mesh.RecalculateTangents();
        var t = mesh.tangents;
        if (t.Length != 7 || t[2] != new Vector4(1,0,0,1) || t[4] != new Vector4(-1,0,0,-1)) return 4;
        mesh.SetIndices(new[]{0,2,1},MeshTopology.Triangles,1,true,4);
        mesh.RecalculateNormals();
        return mesh.normals[4] == Vector3.back && mesh.tangents[4] == t[4] ? 0 : 5;
    }
}
