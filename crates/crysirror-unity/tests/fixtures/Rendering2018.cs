// SPDX-License-Identifier: MPL-2.0
using System;
using Unity.Collections;
using UnityEngine;
using UnityEngine.Rendering;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    static Mesh Quad() {
        var mesh = new Mesh();
        mesh.vertices = new[] { Vector3.zero, Vector3.up, Vector3.one, Vector3.right };
        mesh.uv = new[] { Vector2.zero, Vector2.up, Vector2.one, Vector2.right };
        mesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        return mesh;
    }

    static void Meshes() {
        var mesh = Quad();
        Check(mesh.vertexCount == 4 && mesh.GetIndexCount(0) == 6, "quad");
#if R2020_2
        mesh.SetSubMeshes(new[] { new SubMeshDescriptor(0, 3), new SubMeshDescriptor(3, 3) });
        Check(mesh.subMeshCount == 2 && mesh.GetSubMesh(1).indexStart == 3, "submeshes " + mesh.subMeshCount);
        Check(mesh.GetTriangles(1)[2] == 3, "second submesh");
        var list = new NativeArray<SubMeshDescriptor>(1, Allocator.Temp);
        list[0] = new SubMeshDescriptor(0, 6);
        mesh.SetSubMeshes(list);
        Check(mesh.subMeshCount == 1 && mesh.GetIndexCount(0) == 6, "native submeshes");
        mesh.RecalculateUVDistributionMetrics();
        Check(mesh.GetUVDistributionMetric(0) > 0, "uv metric");
#endif
#if R2020_1
        var layout = new NativeArray<VertexAttributeDescriptor>(1, Allocator.Temp);
        layout[0] = new VertexAttributeDescriptor(VertexAttribute.Position, VertexAttributeFormat.Float32, 3);
        var raw = new Mesh();
        raw.SetVertexBufferParams(3, layout);
        Check(raw.vertexCount == 3 && raw.HasVertexAttribute(VertexAttribute.Position), "native layout");
#endif
#if R2021_2
        mesh.vertexBufferTarget |= GraphicsBuffer.Target.Raw;
        Check((mesh.vertexBufferTarget & GraphicsBuffer.Target.Raw) != 0, "buffer target");
#endif
    }

    static void Draws() {
#if R2021_2
        var material = new Material(Shader.Find("UI/Default"));
        var parameters = new RenderParams(material) { layer = 3, matProps = new MaterialPropertyBlock() };
        Graphics.RenderMesh(ref parameters, Quad(), 0, Matrix4x4.identity);
        var at = new[] { Matrix4x4.identity, Matrix4x4.Translate(Vector3.up) };
        material.enableInstancing = true;
        Graphics.RenderMeshInstanced(ref parameters, Quad(), 0, at);
        Graphics.RenderPrimitives(ref parameters, MeshTopology.Triangles, 3, 1);
#endif
    }

    static void Interface() {
        var canvas = new GameObject("canvas", typeof(Canvas)).GetComponent<Canvas>();
        var renderer = new GameObject("image", typeof(CanvasRenderer)).GetComponent<CanvasRenderer>();
#if R2020_1
        renderer.clippingSoftness = new Vector2(3, 4);
        Check(renderer.clippingSoftness == new Vector2(3, 4), "softness " + renderer.clippingSoftness);
#endif
#if R2022_1
        Check(canvas.updateRectTransformForStandalone == StandaloneRenderResize.Enabled, "standalone resize");
#endif
#if R2022_2
        canvas.vertexColorAlwaysGammaSpace = true;
        Check(canvas.vertexColorAlwaysGammaSpace, "gamma colours");
#endif
        Check(canvas.isRootCanvas, "root canvas");
    }

    static void Textures() {
        var texture = new CustomRenderTexture(8, 8);
#if R2020_2
        texture.updatePeriod = 0.5f;
        Check(texture.updatePeriod == 0.5f, "update period");
        texture.EnsureDoubleBufferConsistency();
        Check(texture.GetDoubleBufferRenderTexture() == null, "single buffer");
#endif
        texture.Initialize();
        texture.Release();
    }

    public static int Run() {
        Meshes();
        Draws();
        Interface();
        Textures();
        return 1;
    }
}
