// SPDX-License-Identifier: MPL-2.0
using System;
using Unity.Collections;
using Unity.Jobs;
using UnityEngine;
using UnityEngine.Jobs;

struct Sum : IJob {
    [ReadOnly] public NativeArray<int> source;
    public NativeArray<int> total;
    public void Execute() { for (int i = 0; i < source.Length; i++) total[0] += source[i]; }
}

struct Doubled : IJobParallelFor {
    public NativeArray<int> data;
    public void Execute(int i) { data[i] = data[i] * 2 + i; }
}

struct Lift : IJobParallelForTransform {
    public float by;
    public void Execute(int i, TransformAccess t) { t.position += new Vector3(i, by, 0); }
}

#if R2021_3
struct Pose : IJobParallelForTransform {
    public NativeArray<Vector3> at;
    public void Execute(int i, TransformAccess t) {
        Vector3 p; Quaternion q;
        // 2022.1 predates the backported call.
#if R2022_1 && !R2022_2
        p = t.position; q = t.rotation;
#else
        t.GetPositionAndRotation(out p, out q);
#endif
        at[i] = p;
    }
}
#endif

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

#if R6000_5
    static bool NoHit(ColliderHit hit) { return hit.entityId == default(EntityId); }
#elif R2022_2
    static bool NoHit(ColliderHit hit) { return hit.instanceID == 0; }
#endif

    static void Plain() {
        var data = new NativeArray<int>(5, Allocator.TempJob);
        var total = new NativeArray<int>(1, Allocator.TempJob);
        for (int i = 0; i < 5; i++) data[i] = i + 1;
        JobHandle first = IJobParallelForExtensions.Schedule(new Doubled { data = data }, 5, 2);
        JobHandle second = new Sum { source = data, total = total }.Schedule(first);
        second.Complete();
        Check(first.IsCompleted && second.IsCompleted, "completed");
        // 2,5,8,11,14
        Check(data[4] == 14 && total[0] == 40, "chained jobs " + total[0]);
        new Sum { source = data, total = total }.Run();
        Check(total[0] == 80, "run " + total[0]);
        JobHandle both = JobHandle.CombineDependencies(
            IJobParallelForExtensions.Schedule(new Doubled { data = data }, 5, 1), new Sum { source = data, total = total }.Schedule());
        both.Complete();
        data.Dispose();
        total.Dispose();
    }

    static void Transforms() {
        var a = new GameObject("a").transform;
        var b = new GameObject("b").transform;
        b.position = new Vector3(0, 2, 0);
        var access = new TransformAccessArray(new[] { a, b });
        new Lift { by = 3 }.Schedule(access).Complete();
        Check(a.position == new Vector3(0, 3, 0) && b.position == new Vector3(1, 5, 0), "transform job " + b.position);
#if R2021_3
        var at = new NativeArray<Vector3>(2, Allocator.TempJob);
        new Pose { at = at }.ScheduleReadOnly(access, 1).Complete();
        Check(at[1] == b.position, "read-only transform job " + at[1]);
        at.Dispose();
#endif
        access.Dispose();
    }

    static void Batches() {
        var wall = new GameObject("wall", typeof(BoxCollider));
        wall.transform.position = new Vector3(0, 0, 5);
        var hits = new NativeArray<RaycastHit>(2, Allocator.TempJob);
        var rays = new NativeArray<RaycastCommand>(2, Allocator.TempJob);
#if R2022_2
        rays[0] = new RaycastCommand(Vector3.zero, Vector3.forward, QueryParameters.Default);
        rays[1] = new RaycastCommand(Vector3.zero, Vector3.up, QueryParameters.Default);
#else
        rays[0] = new RaycastCommand(Vector3.zero, Vector3.forward);
        rays[1] = new RaycastCommand(Vector3.zero, Vector3.up);
#endif
        RaycastCommand.ScheduleBatch(rays, hits, 1).Complete();
        Check(hits[0].collider == wall.GetComponent<Collider>() && Mathf.Abs(hits[0].distance - 4.5f) < 1e-3f, "ray batch " + hits[0].distance);
        Check(hits[1].collider == null, "ray miss");
#if R2018_3
        var balls = new NativeArray<SpherecastCommand>(1, Allocator.TempJob);
#if R2022_2
        balls[0] = new SpherecastCommand(Vector3.zero, 0.5f, Vector3.forward, QueryParameters.Default);
#else
        balls[0] = new SpherecastCommand(Vector3.zero, 0.5f, Vector3.forward);
#endif
        SpherecastCommand.ScheduleBatch(balls, hits, 1).Complete();
        Check(Mathf.Abs(hits[0].distance - 4f) < 1e-2f, "sphere batch " + hits[0].distance);
        balls.Dispose();
#endif
#if R2022_2
        var found = new NativeArray<ColliderHit>(2, Allocator.TempJob);
        var near = new NativeArray<OverlapSphereCommand>(1, Allocator.TempJob);
        near[0] = new OverlapSphereCommand(new Vector3(0, 0, 4), 1, QueryParameters.Default);
        OverlapSphereCommand.ScheduleBatch(near, found, 1, 2).Complete();
        Check(found[0].collider == wall.GetComponent<Collider>() && NoHit(found[1]), "overlap batch");
        var asks = new NativeArray<ClosestPointCommand>(1, Allocator.TempJob);
        var points = new NativeArray<Vector3>(1, Allocator.TempJob);
        asks[0] = new ClosestPointCommand(Vector3.zero, wall.GetComponent<Collider>(), wall.transform.position, Quaternion.identity, Vector3.one);
        ClosestPointCommand.ScheduleBatch(asks, points, 1).Complete();
        Check((points[0] - new Vector3(0, 0, 4.5f)).magnitude < 1e-3f, "closest point " + points[0]);
        found.Dispose(); near.Dispose(); asks.Dispose(); points.Dispose();
#endif
        hits.Dispose(); rays.Dispose();
    }

    static void Hashes() {
#if R2018_3
        var h = Hash128.Compute("CrySirror");
        Check(h.isValid && Hash128.Parse(h.ToString()) == h, "hash text " + h);
        Check(h != Hash128.Compute("crySirror"), "hash value");
#if R2020_1
        var seeded = new Hash128();
        seeded.Append("CrySirror");
        Check(seeded == h, "append from zero");
        seeded.Append(new[] { 1, 2, 3 });
        Check(seeded != h, "append array");
#endif
#endif
    }

    static void Sprites() {
        var texture = new Texture2D(8, 8);
#if R2022_2
        var normals = new Texture2D(8, 8);
        var extra = new[] { new SecondarySpriteTexture { name = "_NormalMap", texture = normals } };
        var sprite = Sprite.Create(texture, new Rect(0, 0, 8, 8), Vector2.zero, 8, 0, SpriteMeshType.FullRect, Vector4.zero, false, extra);
        var read = new SecondarySpriteTexture[2];
        Check(sprite.GetSecondaryTextureCount() == 1 && sprite.GetSecondaryTextures(read) == 1, "secondary count");
        Check(read[0].name == "_NormalMap" && read[0].texture == normals, "secondary texture");
#else
        var sprite = Sprite.Create(texture, new Rect(0, 0, 8, 8), Vector2.zero, 8);
#endif
        Check(sprite.bounds.size.x == 1, "sprite bounds " + sprite.bounds);
#if R2019_3
        Check(UnityEngine.U2D.SpriteDataAccessExtensions.GetVertexCount(sprite) == 4, "sprite vertices");
        Check(UnityEngine.U2D.SpriteDataAccessExtensions.GetBones(sprite).Length == 0, "sprite bones");
        var positions = UnityEngine.U2D.SpriteDataAccessExtensions.GetVertexAttribute<Vector3>(sprite, UnityEngine.Rendering.VertexAttribute.Position);
        Check(positions.Length == 4, "sprite positions");
#endif
    }

    public static int Run() {
        Plain();
        Transforms();
        Batches();
        Hashes();
        Sprites();
        return 1;
    }
}
