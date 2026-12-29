// SPDX-License-Identifier: MPL-2.0
using System;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using Unity.Jobs;
using UnityEngine;
using UnityEngine.Rendering;

public static unsafe class BatchRendererLifecycle {
    private static BatchID batch;
    private static BatchMeshID mesh;
    private static BatchMaterialID material;
    private static int calls;
    private static int finished;
    public static int Finished() { return finished; }
    public static int Calls() { return calls; }
    private static void Finish(IntPtr result) {
        if (result.ToInt64() == 300 + calls) ++finished;
    }
    public static void Register(BatchRendererGroup group, Mesh geometry, Material surface) {
        mesh = group.RegisterMesh(geometry);
        material = group.RegisterMaterial(surface);
#if BRG_INSTANCE_ID
        BatchMeshID otherMesh = group.RegisterMesh(geometry.GetInstanceID());
        BatchMaterialID otherMaterial = group.RegisterMaterial(surface.GetInstanceID());
        if (mesh.value != otherMesh.value || material.value != otherMaterial.value)
            throw new InvalidOperationException("resource registered twice with different IDs");
        group.UnregisterMesh(otherMesh);
        group.UnregisterMaterial(otherMaterial);
#endif
    }
    public static BatchID Add(BatchRendererGroup group, IntPtr data, GraphicsBufferHandle buffer, uint window) {
        var metadata = NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<MetadataValue>(
            data.ToPointer(), 2, Allocator.None);
        batch = group.GetThreadedBatchContext().AddBatch(metadata, buffer, 16, window);
        return batch;
    }
    public static void Replace(BatchRendererGroup group, GraphicsBufferHandle buffer) {
        group.GetThreadedBatchContext().SetBatchBuffer(batch, buffer);
    }
    public static void Remove(BatchRendererGroup group) {
        group.GetThreadedBatchContext().RemoveBatch(batch);
    }
    public static void Release(BatchRendererGroup group) {
        group.UnregisterMesh(mesh);
        group.UnregisterMaterial(material);
        if (group.GetRegisteredMesh(mesh) != null || group.GetRegisteredMaterial(material) != null)
            throw new InvalidOperationException("resource retained after final unregister");
    }
    public static BatchRendererGroup Create(BatchID b, BatchMeshID m, BatchMaterialID mat) {
        batch = b;
        mesh = m;
        material = mat;
#if BRG_LEGACY_CALLBACK
        return new BatchRendererGroup(Cull, new IntPtr(73));
#else
        return new BatchRendererGroup(new BatchRendererGroupCreateInfo {
            cullingCallback = Cull, finishedCullingCallback = Finish, userContext = new IntPtr(73)
        });
#endif
    }
    private static JobHandle Cull(BatchRendererGroup owner, BatchCullingContext context,
        BatchCullingOutput output, IntPtr userContext) {
        if (userContext.ToInt64() != 73 || context.viewType != BatchCullingViewType.Camera ||
            context.cullingPlanes.Length != 6 || context.cullingSplits.Length != 1 ||
            context.cullingSplits[0].cullingPlaneCount != 6)
            throw new InvalidOperationException("wrong camera culling context");
#if BRG_LEGACY_CALLBACK
        ++calls;
#else
        output.customCullingResult[0] = new IntPtr(300 + ++calls);
#endif
        var draw = default(BatchCullingOutputDrawCommands);
        draw.visibleInstanceCount = 3;
        draw.drawCommandCount = 1;
        draw.drawRangeCount = 1;
        draw.drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(sizeof(BatchDrawCommand),16,Allocator.TempJob);
        draw.visibleInstances = (int*)UnsafeUtility.Malloc(12,16,Allocator.TempJob);
        draw.drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(sizeof(BatchDrawRange),16,Allocator.TempJob);
        draw.visibleInstances[0] = 99; // ignored prefix
        draw.visibleInstances[1] = 2;
        draw.visibleInstances[2] = 0;
        draw.drawCommands[0] = new BatchDrawCommand {
            batchID = batch, meshID = mesh, materialID = material, submeshIndex = 2,
            splitVisibilityMask = 1, visibleOffset = 1, visibleCount = 2
        };
        var filter = new BatchFilterSettings { renderingLayerMask = 1, layer = 3, receiveShadows = true };
        draw.drawRanges[0] = new BatchDrawRange { drawCommandsBegin = 0, drawCommandsCount = 1, filterSettings = filter };
        output.drawCommands[0] = draw;
        return default(JobHandle);
    }
}
