// SPDX-License-Identifier: MPL-2.0
using System;
using UnityEngine;
using UnityEngine.Rendering;
#if R2021_2
using UnityEngine.Rendering.RendererUtils;
#endif

public class ProbeAsset : RenderPipelineAsset {
    protected override RenderPipeline CreatePipeline() { return new ProbePipeline(); }
}

public class ProbePipeline : RenderPipeline {
    protected override void Render(ScriptableRenderContext context, Camera[] cameras) {
        Probe.Check(cameras.Length == 1, "camera count");
        var camera = cameras[0];
        ScriptableCullingParameters parameters;
        Probe.Check(camera.TryGetCullingParameters(out parameters), "culling parameters");
        Probe.Check(parameters.cullingPlaneCount == 6, "plane count");
        var results = context.Cull(ref parameters);
        Probe.Check(results.visibleLights.Length == 1, "visible lights");
        Probe.Check(results.visibleLights[0].range == 12.5f, "light range");
        Matrix4x4 view, projection;
        ShadowSplitData split;
        results.ComputeSpotShadowMatricesAndCullingPrimitives(0, out view, out projection, out split);
        context.SetupCameraProperties(camera);
        var sorting = new SortingSettings(camera) { criteria = SortingCriteria.CommonOpaque };
        var drawing = new DrawingSettings(new ShaderTagId("ForwardBase"), sorting);
        var filtering = new FilteringSettings(RenderQueueRange.opaque);
        context.DrawRenderers(results, ref drawing, ref filtering);
        var block = new RenderStateBlock(RenderStateMask.Depth) { depthState = new DepthState(false, CompareFunction.Always) };
        context.DrawSkybox(camera);
        var commands = new CommandBuffer { name = "probe" };
        commands.SetGlobalFloat("_PipelineProbe", 4.5f);
#if R2021_2
        var desc = new RendererListDesc(new ShaderTagId("ForwardBase"), results, camera) {
            renderQueueRange = RenderQueueRange.all,
            sortingCriteria = SortingCriteria.CommonOpaque,
        };
        var list = context.CreateRendererList(desc);
        Probe.Check(list.isValid, "renderer list");
        Probe.Check(context.QueryRendererListStatus(list) == RendererListStatus.kRendererListEmpty, "empty list");
        commands.DrawRendererList(list);
#endif
        context.ExecuteCommandBuffer(commands);
        commands.Release();
        context.Submit();
        Probe.Rendered++;
    }
}

public static class Probe {
    public static int Rendered;

    public static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    public static int Run() {
        new GameObject("camera").AddComponent<Camera>();
        var light = new GameObject("light").AddComponent<Light>();
        light.type = LightType.Point;
        light.range = 12.5f;
        return 1;
    }

    public static object Pipeline() { return ScriptableObject.CreateInstance<ProbeAsset>(); }

    public static int Finish() {
        Check(Rendered == 1, "pipeline did not render");
        Check(Shader.GetGlobalFloat("_PipelineProbe") == 4.5f, "submitted command buffer");
        return 1;
    }
}
