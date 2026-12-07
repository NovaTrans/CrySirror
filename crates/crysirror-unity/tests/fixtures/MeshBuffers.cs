// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
using UnityEngine.Rendering;
public static class MeshBuffers {
    public static int Run(Mesh m) {
        var attrs=new[]{new VertexAttributeDescriptor(VertexAttribute.Position,VertexAttributeFormat.Float32,3,0),
            new VertexAttributeDescriptor(VertexAttribute.TexCoord0,VertexAttributeFormat.Float32,2,1)};
        m.SetVertexBufferParams(7,attrs);
        var got=m.GetVertexAttributes();
        if(m.vertexBufferCount!=2 || got.Length!=2 || got[1].stream!=1 || got[1].attribute!=VertexAttribute.TexCoord0) return 1;
        m.vertices = new[]{Vector3.zero, new Vector3(2,4,5), new Vector3(4,6,7), new Vector3(5,6,11),
            new Vector3(6,8,13), new Vector3(7,9,14), Vector3.zero};
        m.SetIndexBufferParams(8,IndexFormat.UInt16);
        m.SetIndexBufferData(new ushort[]{0,0,1,2,0,1,2,0}, 0,0,8,MeshUpdateFlags.Default);
        m.subMeshCount=2;
        m.SetSubMesh(0,new SubMeshDescriptor(1,3,MeshTopology.Triangles){baseVertex=1});
        m.SetSubMesh(1,new SubMeshDescriptor(4,3,MeshTopology.Triangles){baseVertex=3});
        if(m.GetIndexStart(0)!=1 || m.GetIndexStart(1)!=4 || m.GetBaseVertex(1)!=3 || m.GetSubMesh(1).indexStart!=4) return 2;
        m.SetIndexBufferData(new ushort[]{2,1,0},0,4,3,MeshUpdateFlags.Default);
        var v=m.GetIndices(1,true);
        if(v.Length!=3 || v[0]!=5 || v[1]!=4 || v[2]!=3) return 3;
        var auto = m.GetSubMesh(0);
        if (auto.firstVertex != 1 || auto.vertexCount != 3 || auto.bounds.min != new Vector3(2,4,5)
            || auto.bounds.max != new Vector3(5,6,11)) return 4;
        var explicitBounds = new Bounds(new Vector3(19,21,23), new Vector3(2,4,8));
        var fixedRange = new SubMeshDescriptor(4,3,MeshTopology.Triangles) {
            baseVertex=3, firstVertex=1, vertexCount=6, bounds=explicitBounds
        };
        m.SetSubMesh(1, fixedRange, MeshUpdateFlags.DontRecalculateBounds);
        var gotRange = m.GetSubMesh(1);
        if (gotRange.bounds != explicitBounds || gotRange.firstVertex != 1 || gotRange.vertexCount != 6) return 5;
        return 0;
    }
    public static int ClearRanges(Mesh m) {
        m.subMeshCount = 1;
        m.subMeshCount = 2;
        if (m.GetSubMesh(1).indexCount != 0 || m.GetSubMesh(1).vertexCount != 0) return 1;
        m.Clear(true);
        if (m.vertexCount != 0 || m.GetVertexAttributes().Length != 2) return 2;
        m.Clear(false);
        return m.vertexCount == 0 && m.GetVertexAttributes().Length == 0 ? 0 : 3;
    }
}
