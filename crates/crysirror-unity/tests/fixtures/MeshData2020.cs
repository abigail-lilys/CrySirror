// SPDX-License-Identifier: MPL-2.0
using System;
using Unity.Collections;
using UnityEngine;
using UnityEngine.Rendering;

public static class Probe {
    struct Vertex { public Vector3 position; public Vector2 uv; }

    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    public static int Run() {
        var source = new Mesh();
        source.vertices = new[] { new Vector3(0, 0, 0), new Vector3(2, 0, 0), new Vector3(0, 4, 0) };
        source.normals = new[] { Vector3.up, Vector3.up, Vector3.up };
        source.triangles = new[] { 0, 1, 2 };

        using (var array = Mesh.AcquireReadOnlyMeshData(source)) {
            Check(array.Length == 1, "length");
            var data = array[0];
            Check(data.vertexCount == 3 && data.subMeshCount == 1, "counts");
            Check(data.HasVertexAttribute(VertexAttribute.Normal), "normal");
            Check(!data.HasVertexAttribute(VertexAttribute.Color), "color");
            var positions = new NativeArray<Vector3>(3, Allocator.Temp);
            data.GetVertices(positions);
            Check(positions[1].x == 2 && positions[2].y == 4, "vertices");
            var indices = new NativeArray<int>(3, Allocator.Temp);
            data.GetIndices(indices, 0);
            Check(indices[0] == 0 && indices[2] == 2, "indices");
            Check(data.GetIndexData<ushort>()[1] == 1, "index data");
            var submesh = data.GetSubMesh(0);
            Check(submesh.indexCount == 3 && submesh.vertexCount == 3, "submesh");
            positions.Dispose();
            indices.Dispose();
        }

        var made = Mesh.AllocateWritableMeshData(1);
        var target = made[0];
        target.SetVertexBufferParams(4,
            new VertexAttributeDescriptor(VertexAttribute.Position, VertexAttributeFormat.Float32, 3),
            new VertexAttributeDescriptor(VertexAttribute.TexCoord0, VertexAttributeFormat.Float32, 2));
        var vertices = target.GetVertexData<Vertex>();
        Check(vertices.Length == 4, "vertex data");
        for (int i = 0; i < 4; i++)
            vertices[i] = new Vertex { position = new Vector3(i & 1, i >> 1, 5), uv = new Vector2(i * 0.25f, 1) };
        target.SetIndexBufferParams(6, IndexFormat.UInt32);
        var triangles = target.GetIndexData<uint>();
        uint[] order = { 0, 1, 2, 2, 1, 3 };
        for (int i = 0; i < 6; i++) triangles[i] = order[i];
        target.subMeshCount = 1;
        target.SetSubMesh(0, new SubMeshDescriptor(0, 6));
        Check(target.GetSubMesh(0).bounds.center.z == 5, "submesh bounds");

        var result = new Mesh();
        Mesh.ApplyAndDisposeWritableMeshData(made, result);
        Check(result.vertexCount == 4 && result.vertices[3] == new Vector3(1, 1, 5), "applied vertices");
        Check(result.uv[2].x == 0.5f && result.uv[2].y == 1, "applied uv");
        Check(result.indexFormat == IndexFormat.UInt32 && result.triangles[5] == 3, "applied triangles");
        Check(result.GetSubMesh(0).vertexCount == 4, "applied submesh");

        var bad = Mesh.AllocateWritableMeshData(1);
        var wrong = bad[0];
        wrong.SetVertexBufferParams(1, new VertexAttributeDescriptor(VertexAttribute.Position));
        wrong.SetIndexBufferParams(3, IndexFormat.UInt16);
        var ids = wrong.GetIndexData<ushort>();
        ids[2] = 9;
        wrong.subMeshCount = 1;
        bool thrown = false;
        try { wrong.SetSubMesh(0, new SubMeshDescriptor(0, 3)); } catch (Exception) { thrown = true; }
        Check(thrown, "out-of-range index accepted");
        bad.Dispose();
        return 1;
    }
}
