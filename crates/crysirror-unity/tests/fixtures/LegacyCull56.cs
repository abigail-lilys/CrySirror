// SPDX-License-Identifier: MPL-2.0
using System;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Experimental.Rendering;

// Compiled against each 5.6 UnityEngine.dll. No direct host calls.
public class CryCull56Asset : RenderPipelineAsset {
    protected override IRenderPipeline InternalCreatePipeline() { return new CryCull56(); }
}

public class CryCull56 : IRenderPipeline {
    public bool disposed { get; private set; }
    public void Dispose() { disposed = true; }
    static int observed;
    static ScriptableRenderContext previous;

    public static int Run(Camera cam) {
        observed = -1;
        GraphicsSettings.renderPipelineAsset = ScriptableObject.CreateInstance<CryCull56Asset>();
        cam.Render();
        return observed;
    }

    public static Renderer MakeTriangle() {
        var go = new GameObject("TestTriangle");
        go.transform.position = new Vector3(2,1,1);
        var mesh = new Mesh();
        mesh.vertices = new[] { Vector3.left, Vector3.up, Vector3.right };
        mesh.triangles = new[] { 0, 1, 2 };
        mesh.RecalculateBounds();
        go.AddComponent<MeshFilter>().sharedMesh = mesh;
        var renderer = go.AddComponent<MeshRenderer>();
        renderer.sharedMaterial = new Material(Shader.Find("Unlit/Color"));
        hasGeometry = true;
        return renderer;
    }

    static bool exclude;
    static bool hasGeometry;
    public static void Exclude() { exclude = true; }
    public static void Clear() { GraphicsSettings.renderPipelineAsset = null; }
    public static void Expired() { previous.Submit(); }

    public void Render(ScriptableRenderContext context, Camera[] cameras) {
        previous = context;
        Camera camera = cameras[0];
        CullingParameters p;
        if (!CullResults.GetCullingParameters(camera, out p)) return;
        if (p.cullingPlaneCount != 6 || p.cullingMask != camera.cullingMask)
            throw new Exception("Incorrect culling parameters");
        CullResults result = CullResults.Cull(ref p, context);
        if (result.visibleReflectionProbes.Length != 0 || result.GetLightIndicesCount() != (hasGeometry ? 1 : 0))
            throw new Exception("Unexpected probe or index");
        DrawRendererSettings settings = new DrawRendererSettings(result, camera, new ShaderPassName("SRPDefaultUnlit"));
        if (settings.sorting.cameraPosition.x != camera.transform.position.x)
            throw new Exception("Wrong sorting camera");
        context.SetupCameraProperties(camera);
        if (exclude) settings.inputFilter.layerMask = 0;
        context.DrawRenderers(ref settings);
        context.Submit();
        observed = result.visibleLights.Length;
    }
}
