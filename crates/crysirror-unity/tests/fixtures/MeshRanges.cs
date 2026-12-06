// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
using UnityEngine.Rendering;
public static class MeshRanges {
    public static int Run(Mesh m) {
        if(m.indexFormat!=IndexFormat.UInt16) return 1;
        m.vertices=new[]{new Vector3(1,1,1),new Vector3(2,1,1),new Vector3(1,3,1),new Vector3(3,3,2),new Vector3(1,2,2)};
        var custom=new Bounds(new Vector3(8,9,10),new Vector3(4,6,8));
        m.bounds=custom;
        m.subMeshCount=2;
        m.SetIndices(new[]{0,1,2}, MeshTopology.Triangles,0,false,0);
        m.SetIndices(new[]{0,1,2}, MeshTopology.Triangles,1,false,2);
        if(m.bounds.center!=custom.center || m.bounds.extents!=custom.extents) return 2;
        if(m.GetIndexStart(0)!=0 || m.GetIndexStart(1)!=3 || m.GetIndexCount(1)!=3 || m.GetBaseVertex(1)!=2) return 3;
        var raw=m.GetIndices(1,false);var indexed=m.GetIndices(1,true);
        if(raw.Length!=3 || raw[2]!=2 || indexed.Length!=3 || indexed[0]!=2 || indexed[2]!=4) return 4;
        m.RecalculateBounds();
        if(m.bounds.center!=new Vector3(2,2,1.5f) || m.bounds.extents!=new Vector3(1,1,0.5f)) return 5;
        m.indexFormat=IndexFormat.UInt32;
        if(m.indexFormat!=IndexFormat.UInt32 || m.subMeshCount!=1 || m.GetIndexCount(0)!=0 || m.vertexCount!=5) return 6;
        return 0;
    }
}
