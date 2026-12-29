// SPDX-License-Identifier: MPL-2.0
// Compile against the player's UnityEngine.CoreModule. Define CAMERA_ARRAY
// for Unity 6000.0 through 6000.3.
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Rendering;

public sealed class RequestAsset : RenderPipelineAsset {
    protected override RenderPipeline CreatePipeline() { return new RequestPipeline(); }
}

public sealed class RequestPipeline : RenderPipeline {
    sealed class Payload {
        public Camera Camera;
        public RenderTexture Target;
        public int Count;
    }
    struct Packed { public int Token; }
    static int token;
    static int regular;
    static StandardRequest standard;
    static int standardCalls;
#if CAMERA_ARRAY
    protected override void Render(ScriptableRenderContext context, Camera[] cameras) {
#else
    protected override void Render(ScriptableRenderContext context, List<Camera> cameras) {
#endif
        regular++;
        context.Submit();
    }
    protected override void ProcessRenderRequests<T>(ScriptableRenderContext context, Camera camera, T data) {
        if ((object)data is Packed) {
            token = ((Packed)(object)data).Token;
            context.Submit();
            return;
        }
        if ((object)data is StandardRequest) {
            if (!object.ReferenceEquals(standard, data) || standard.mipLevel != 2 ||
                standard.slice != 3 || standard.face != CubemapFace.NegativeX)
                throw new System.InvalidOperationException("standard payload changed");
            standardCalls++;
            context.Submit();
            return;
        }
        var request = (object)data as Payload;
        if (request == null || camera != request.Camera || camera.targetTexture == request.Target)
            throw new System.InvalidOperationException("unexpected camera or payload");
        request.Count++;
        var commands = new CommandBuffer();
        commands.SetRenderTarget(request.Target);
        commands.ClearRenderTarget(false, true, Color.green);
        context.ExecuteCommandBuffer(commands);
        context.Submit();
        commands.Release();
    }
    public static int Run() {
        GraphicsSettings.defaultRenderPipeline = ScriptableObject.CreateInstance<RequestAsset>();
        var preview = new GameObject("preview").AddComponent<Camera>();
        preview.enabled = false;
        var own = new RenderTexture(4, 4, 0);
        preview.targetTexture = own;
        var request = new Payload { Camera = preview, Target = new RenderTexture(8, 8, 0) };
        preview.SubmitRenderRequest(request);
        if (request.Count != 1 || regular != 0 || preview.targetTexture != own) return -1;
        var read = new Texture2D(8, 8);
        RenderTexture.active = request.Target;
        read.ReadPixels(new Rect(0, 0, 8, 8), 0, 0);
        RenderTexture.active = null;
        if (read.GetPixel(4, 4) != Color.green) return -2;
        standard = new StandardRequest {
            destination = request.Target, mipLevel = 2, slice = 3, face = CubemapFace.NegativeX
        };
        preview.SubmitRenderRequest(standard);
        if (standardCalls != 1 || regular != 0 || preview.targetTexture != own) return -3;
        try {
            preview.SubmitRenderRequest(new object());
            return -4;
        } catch (System.InvalidOperationException) {
            // The pipeline rejected the request. The next render must still work.
        }
        if (preview.targetTexture != own || standardCalls != 1 || regular != 0) return -5;
        try {
            preview.SubmitRenderRequest<Payload>(null);
            return -6;
        } catch (System.ArgumentException) {
            // The public Camera wrapper rejects a null request before dispatch.
        }
        preview.SubmitRenderRequest(new Packed { Token = 107 });
        if (token != 107 || regular != 0) return -7;
        preview.Render();
        return regular;
    }
}
