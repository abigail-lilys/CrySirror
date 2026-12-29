// SPDX-License-Identifier: MPL-2.0
// One frame of the Universal Render Pipeline package. Needs its assemblies
// (UNITY_PROBE_PACKAGES); its shaders are blank.
using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;

public static class Probe {
    public static int Rendered;

    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    static void Set(object target, string name, object value) {
        for (var type = target.GetType(); type != null; type = type.BaseType) {
            var field = type.GetField(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
            if (field == null) continue;
            field.SetValue(target, value);
            return;
        }
        throw new MissingFieldException(target.GetType().Name, name);
    }

    static RenderTexture Kept;

    // A project's own pass: a named temporary, copied into its texture.
    static void Commands(ScriptableRenderContext context) {
        var cmd = new CommandBuffer { name = "probe" };
        int mask = Shader.PropertyToID("_ProbeMask");
        cmd.GetTemporaryRT(mask, 4, 4, 0);
        cmd.SetRenderTarget(mask);
        cmd.ClearRenderTarget(true, true, new Color(1, 0, 0, 1));
        cmd.Blit(mask, Kept);
        cmd.ReleaseTemporaryRT(mask);
        var rows = new[] { new Vector4(1, 2, 3, 4), new Vector4(5, 6, 7, 8) };
        cmd.SetGlobalVectorArray("_ProbeRows", rows);
        rows[1] = Vector4.zero;
        cmd.SetGlobalMatrix("_ProbeMatrix", Matrix4x4.Translate(new Vector3(1, 2, 3)));
        cmd.EnableShaderKeyword("_PROBE_KEYWORD");
        context.ExecuteCommandBuffer(cmd);
        cmd.Release();
    }

    public static int Run() {
        var camera = new GameObject("camera").AddComponent<Camera>();
        camera.gameObject.AddComponent<UniversalAdditionalCameraData>().renderPostProcessing = true;
        var volume = new GameObject("volume").AddComponent<Volume>();
        volume.isGlobal = true;
        volume.profile = ScriptableObject.CreateInstance<VolumeProfile>();
        volume.profile.Add<Bloom>().intensity.Override(2);
        volume.profile.Add<Tonemapping>().mode.Override(TonemappingMode.ACES);
        volume.profile.Add<ColorAdjustments>().postExposure.Override(1.5f);
        camera.transform.position = new Vector3(0, 0, -5);
        var light = new GameObject("light").AddComponent<Light>();
        light.type = LightType.Directional;
        light.intensity = 2;
        var point = new GameObject("point").AddComponent<Light>();
        point.type = LightType.Point;
        point.range = 10;
        var body = new GameObject("body");
        var mesh = new Mesh { vertices = new[] { Vector3.zero, Vector3.up, Vector3.right }, triangles = new[] { 0, 1, 2 } };
        body.AddComponent<MeshFilter>().sharedMesh = mesh;
        body.AddComponent<MeshRenderer>();
        Kept = new RenderTexture(4, 4, 0);
        RenderPipelineManager.beginCameraRendering += (context, c) => Commands(context);
        RenderPipelineManager.endCameraRendering += (context, c) => Rendered++;
        return 1;
    }

    // The build stores these references; the harness answers `Probe/*` with
    // shaders whose passes have no programs.
    static void Fill(object resources) {
        foreach (var field in resources.GetType().GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic)) {
            if (field.FieldType == typeof(Shader)) field.SetValue(resources, Shader.Find("Probe/" + field.Name));
            else if (field.FieldType == typeof(Texture2D)) field.SetValue(resources, Texture2D.whiteTexture);
            else if (field.FieldType.Name.EndsWith("Resources") || field.Name == "stateData") {
                if (field.GetValue(resources) == null) field.SetValue(resources, Activator.CreateInstance(field.FieldType));
                Fill(field.GetValue(resources));
            }
        }
    }

#if R6000_0 || R6000_1 || R6000_2 || R6000_3 || R6000_4 || R6000_5 || R6000_6 || R6000_7
    static VolumeProfile Defaults() {
        var profile = ScriptableObject.CreateInstance<VolumeProfile>();
        foreach (var type in typeof(UniversalRenderPipelineAsset).Assembly.GetTypes())
            if (!type.IsAbstract && typeof(VolumeComponent).IsAssignableFrom(type)) profile.Add(type);
        return profile;
    }

    // Unity 6 keeps the pipeline's resources in one settings asset.
    static void Settings() {
        const BindingFlags Any = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
        var owner = typeof(UniversalRenderPipelineAsset).Assembly.GetType("UnityEngine.Rendering.Universal.UniversalRenderPipelineGlobalSettings");
        var settings = ScriptableObject.CreateInstance(owner);
        var list = (List<IRenderPipelineGraphicsSettings>)owner.GetProperty("settingsList", Any).GetValue(settings);
        foreach (var assembly in new[] { typeof(UniversalRenderPipelineAsset).Assembly, typeof(VolumeProfile).Assembly }) {
            foreach (var type in assembly.GetTypes()) {
                if (type.IsAbstract || type.IsGenericTypeDefinition || !typeof(IRenderPipelineGraphicsSettings).IsAssignableFrom(type)) continue;
                var row = (IRenderPipelineGraphicsSettings)Activator.CreateInstance(type, true);
                Fill(row);
                // A build's default profile holds every volume component.
                foreach (var field in type.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic))
                    if (field.FieldType == typeof(VolumeProfile)) field.SetValue(row, Defaults());
                list.Add(row);
            }
        }
        ((ISerializationCallbackReceiver)settings).OnAfterDeserialize();
        // 6000.1 and 6000.2 find them by the pipeline's name only.
        var set = typeof(GraphicsSettings).GetMethod("TrySetCurrentRenderPipelineGlobalSettings", Any);
        if (set != null) Check((bool)set.Invoke(null, new object[] { settings }), "global settings");
        else typeof(GraphicsSettings).GetMethod("Internal_RegisterRenderPipeline", Any).Invoke(null, new object[] { typeof(UniversalRenderPipeline).FullName, settings });
    }
#endif

    public static object Pipeline() {
#if R2021_2
        var data = ScriptableObject.CreateInstance<UniversalRendererData>();
#else
        var data = ScriptableObject.CreateInstance<ForwardRendererData>();
#endif
        var post = ScriptableObject.CreateInstance<PostProcessData>();
        Fill(post);
        Fill(data);
        data.postProcessData = post;
#if R2021_2
        data.xrSystemData = ScriptableObject.CreateInstance<XRSystemData>();
        Fill(data.xrSystemData);
#endif
        var asset = ScriptableObject.CreateInstance<UniversalRenderPipelineAsset>();
        Fill(asset);
        Set(asset, "m_RendererDataList", new ScriptableRendererData[] { data });
#if R6000_0 || R6000_1 || R6000_2 || R6000_3 || R6000_4 || R6000_5 || R6000_6 || R6000_7
        Settings();
#endif
        GraphicsSettings.renderPipelineAsset = asset;
        return asset;
    }

    public static int Finish() {
        Check(Rendered == 1, "cameras rendered: " + Rendered);
        var color = Shader.GetGlobalVector("_MainLightColor");
        Check(color.x > 0, "main light colour " + color);
        var read = new Texture2D(4, 4);
        RenderTexture.active = Kept;
        read.ReadPixels(new Rect(0, 0, 4, 4), 0, 0);
        RenderTexture.active = null;
        Check(read.GetPixel(2, 2) == Color.red, "copied mask " + read.GetPixel(2, 2));
        var rows = Shader.GetGlobalVectorArray("_ProbeRows");
        Check(rows != null && rows.Length == 2 && rows[1].w == 8, "global rows");
        Check(Shader.GetGlobalMatrix("_ProbeMatrix").m13 == 2, "global matrix");
        Check(Shader.IsKeywordEnabled("_PROBE_KEYWORD"), "keyword");

        // A disabled camera renders through the pipeline when asked.
        GraphicsSettings.renderPipelineAsset = (RenderPipelineAsset)Pipeline();
        var preview = new GameObject("preview").AddComponent<Camera>();
        preview.enabled = false;
        preview.targetTexture = new RenderTexture(8, 8, 16);
        preview.Render();
        Check(Rendered == 2, "Camera.Render: " + Rendered);
#if R2022_3 || R2023_1 || R2023_2 || R6000_0 || R6000_1 || R6000_2 || R6000_3 || R6000_4 || R6000_5 || R6000_6 || R6000_7
        var own = preview.targetTexture;
        preview.SubmitRenderRequest(new RenderPipeline.StandardRequest { destination = new RenderTexture(16, 16, 16) });
        Check(Rendered == 3 && preview.targetTexture == own, "render request: " + Rendered);
#endif
        return 1;
    }
}
