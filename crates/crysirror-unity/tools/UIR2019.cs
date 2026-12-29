// SPDX-License-Identifier: MPL-2.0
// Use the test assembly name exposed by both unmodified UIElements modules.
// Compile as Unity.RuntimeTests.dll, with UIR_2019_1 for the earlier layout.
using System;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using UnityEngine;
using UnityEngine.UIElements.UIR;

public static class UIR2019
{
    static int updates, flushes, resets;
    static void OnReset(bool recreate) { resets = resets * 10 + (recreate ? 2 : 1); }
    public static int Resets() { return resets; }
    static void OnUpdate() { updates++; }
    static void OnFlush() { Utility.SyncRenderThread(); flushes++; }
    public static void Subscribe()
    {
        Utility.GraphicsResourcesRecreate += OnReset;
        Utility.EngineUpdate += OnUpdate;
        Utility.FlushPendingResources += OnFlush;
        Utility.NotifyOfUIREvents(true);
    }
    public static void Unsubscribe() { Utility.NotifyOfUIREvents(false); }
    public static int Events() { return updates + 100 * flushes; }

    static void Check(bool ok, string message)
    {
        if (!ok) throw new Exception(message);
    }
    static unsafe void Upload<T>(Utility.GPUBuffer<T> buffer, NativeArray<T> data, int first) where T:struct
    {
        int stride = buffer.ElementStride;
        var ranges = new NativeArray<GfxUpdateBufferRange>(2, Allocator.Persistent);
        var address = (byte*)NativeArrayUnsafeUtility.GetUnsafeReadOnlyPtr(data);
        ranges[0] = new GfxUpdateBufferRange { offsetFromWriteStart = 0, size = (uint)stride, source = (UIntPtr)address };
        ranges[1] = new GfxUpdateBufferRange {
            offsetFromWriteStart = (uint)stride,
            size = (uint)((data.Length - 1) * stride),
            source = (UIntPtr)(address + stride)
        };
        buffer.UpdateRanges(new NativeSlice<GfxUpdateBufferRange>(ranges), first * stride, (first + data.Length) * stride);
        ranges.Dispose();
    }
    static void Wait(uint fence)
    {
#if UIR_2019_1
        Utility.WaitOnCPUFence(fence);
#else
        Utility.WaitForCPUFencePassed(fence);
#endif
    }

    public static int Draw(Material material, int transformID, int flags, int clipped)
    {
#if UIR_2019_1
        var viewport = Utility.GetViewport();
#else
        var viewport = Utility.GetActiveViewport();
#endif
        Check(viewport.x == 11 && viewport.y == 7 && viewport.width == 64 && viewport.height == 40, "viewport");
        var rows = new NativeArray<Vector4>(6, Allocator.Persistent);
        for (int i = 0; i < 2; i++) {
            rows[i*3] = new Vector4(1, 0, 0, i * 0.5f);
            rows[i*3+1] = new Vector4(0, 1, 0, 0);
            rows[i*3+2] = new Vector4(0, 0, 1, 0);
        }
        Utility.SetVectorArray(material, Shader.PropertyToID("_Transforms"), new NativeSlice<Vector4>(rows));
        rows.Dispose();
        Check(material.SetPass(0), "material pass");
        var ib = new Utility.GPUBuffer<ushort>(5, Utility.GPUBufferType.Index);
        var vb = new Utility.GPUBuffer<Vertex>(4, Utility.GPUBufferType.Vertex);
        Check(ib.ElementStride == 2 && vb.ElementStride == 36, "stride");
        var indices = new NativeArray<ushort>(3, Allocator.Persistent);
        var vertices = new NativeArray<Vertex>(3, Allocator.Persistent);
        for (int i=0; i<3; ++i) {
            indices[i] = (ushort)(1+i);
            vertices[i] = new Vertex {
                position = new Vector3(i == 2 ? 0 : -1, i == 1 ? 1 : -1, 0),
                tint = new Color32(255, 128, 32, 255),
                uv = new Vector2(i == 2 ? 1 : 0, i == 1 ? 1 : 0),
                transformID = transformID,
#if UIR_2019_1
                clippingID = 1,
#else
                clipRectID = 1,
#endif
                flags = flags
            };
        }
        Upload(ib, indices, 2);
        indices.Dispose();
        var a = Utility.InsertCPUFence();
        Upload(vb, vertices, 1);
        vertices.Dispose();
        var b = Utility.InsertCPUFence();
        Check(a != 0 && b != a, "fence sequence");
        Wait(a);
        Check(Utility.CPUFencePassed(a), "fence wait");
        Utility.SyncRenderThread();
        Check(Utility.CPUFencePassed(b), "fence sync");
        var ranges = new NativeArray<DrawBufferRange>(1, Allocator.Persistent);
        ranges[0] = new DrawBufferRange { firstIndex=2, indexCount=3, minIndexVal=1, vertsReferenced=3 };
        if (clipped != 0) {
#if UIR_2019_1
            Utility.SetScissorRect(new RectInt(35, 12, 12, 8));
#else
            Utility.SetScissorRect(new RectInt(24, 5, 12, 8));
            Check(Utility.IsScissorEnabled(), "scissor enable");
#endif
        }
        Utility.DrawRanges(ib, vb, new NativeSlice<DrawBufferRange>(ranges));
        Utility.DisableScissor();
#if !UIR_2019_1
        Check(!Utility.IsScissorEnabled(), "scissor disable");
#endif
        ranges.Dispose();
        vb.Dispose();
        ib.Dispose();
        return (int)b;
    }
}
