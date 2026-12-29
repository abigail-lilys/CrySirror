// SPDX-License-Identifier: MPL-2.0
// Bind poses as a native array, build settings kept by a navigation mesh and
// sub-emitters removed by object.
using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEngine;
using UnityEngine.AI;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    public static int Run() {
        var mesh = new Mesh { vertices = new[] { Vector3.zero, Vector3.up, Vector3.right }, triangles = new[] { 0, 1, 2 } };
        mesh.boneWeights = new[] { new BoneWeight { weight0 = 1 }, new BoneWeight { weight0 = 1 }, new BoneWeight { weight0 = 1 } };
        mesh.bindposes = new[] { Matrix4x4.identity, Matrix4x4.Translate(new Vector3(1, 2, 3)) };
#if R2022_2 || R2022_3 || R2023_1 || R2023_2 || R6000_0 || R6000_1 || R6000_2 || R6000_3 || R6000_4 || R6000_5 || R6000_6 || R6000_7
        var poses = mesh.GetBindposes();
        Check(poses.Length == 2 && poses[1].m03 == 1 && poses[1].m23 == 3 && poses[0] == Matrix4x4.identity, "bind poses");
        mesh.bindposes = new[] { Matrix4x4.Scale(Vector3.one * 2), Matrix4x4.identity };
        Check(mesh.GetBindposes()[0].m11 == 2, "changed bind poses");
#endif

        var settings = NavMesh.GetSettingsByIndex(0);
        settings.agentRadius = 0.75f;
        settings.agentSlope = 30;
        var data = NavMeshBuilder.BuildNavMeshData(settings, new List<NavMeshBuildSource> {
            new NavMeshBuildSource { shape = NavMeshBuildSourceShape.Box, size = new Vector3(10, 1, 10), transform = Matrix4x4.identity },
        }, new Bounds(Vector3.zero, Vector3.one * 20), Vector3.zero, Quaternion.identity);
        Check(data != null, "built mesh");
#if R2022_2 || R2022_3 || R2023_1 || R2023_2 || R6000_0 || R6000_1 || R6000_2 || R6000_3 || R6000_4 || R6000_5 || R6000_6 || R6000_7
        var property = typeof(NavMeshData).GetProperty("buildSettings", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
        var built = (NavMeshBuildSettings)property.GetValue(data);
        Check(built.agentRadius == 0.75f && built.agentSlope == 30, "build settings " + built.agentRadius);
#endif

        var system = new GameObject("system").AddComponent<ParticleSystem>();
        var first = new GameObject("first").AddComponent<ParticleSystem>();
        var second = new GameObject("second").AddComponent<ParticleSystem>();
        first.transform.SetParent(system.transform);
        second.transform.SetParent(system.transform);
        var main = system.main;
        main.duration = 7;
        main.maxParticles = 42;
        main.startSpeed = 3;
        main.loop = false;
        var emission = system.emission;
        emission.rateOverTime = 12;
        emission.SetBursts(new[] { new ParticleSystem.Burst(1, 5) });
        var shape = system.shape;
        shape.shapeType = ParticleSystemShapeType.Box;
        shape.scale = new Vector3(1, 2, 3);
        Check(shape.radius == 1 && shape.arc == 360, "default shape " + shape.radius);
        shape.radius = 2.5f;
        var noise = system.noise;
        noise.enabled = true;
        noise.strength = 0.5f;
        main = system.main;
        Check(main.duration == 7 && main.maxParticles == 42 && main.startSpeed.constant == 3 && !main.loop, "main " + main.duration + " " + main.maxParticles + " " + main.startSpeed.constant);
        Check(system.emission.rateOverTime.constant == 12 && system.emission.burstCount == 1 && system.emission.enabled, "emission " + system.emission.rateOverTime.constant + " " + system.emission.burstCount);
        Check(system.shape.shapeType == ParticleSystemShapeType.Box && system.shape.scale == new Vector3(1, 2, 3), "shape " + system.shape.shapeType);
        var bursts = new ParticleSystem.Burst[1];
        Check(system.shape.radius == 2.5f && system.emission.GetBursts(bursts) == 1 && bursts[0].time == 1, "burst " + system.shape.radius);
        // Every curve and gradient read back is its own object.
        var line = new GameObject("line").AddComponent<LineRenderer>();
        line.widthCurve = new AnimationCurve(new Keyframe(0, 1), new Keyframe(1, 6));
        var gradient = new Gradient();
        gradient.SetKeys(new[] { new GradientColorKey(Color.red, 0), new GradientColorKey(Color.blue, 1) }, new[] { new GradientAlphaKey(1, 0), new GradientAlphaKey(1, 1) });
        line.colorGradient = gradient;
        var width = line.widthCurve;
        var colors = line.colorGradient;
        Check(width.length == 2 && width[1].value == 6 && colors.colorKeys.Length == 2 && colors.colorKeys[1].color == Color.blue, "line curves " + width.length);
        // The system keeps its own copy of a burst's curves.
        var curved = new GameObject("curved").AddComponent<ParticleSystem>();
        var keys = new AnimationCurve(new Keyframe(0, 1), new Keyframe(1, 3));
        var curvedEmission = curved.emission;
        curvedEmission.SetBursts(new[] { new ParticleSystem.Burst(2, new ParticleSystem.MinMaxCurve(4, keys)) });
        keys.MoveKey(1, new Keyframe(1, 9));
        curved.emission.GetBursts(bursts);
        var count = bursts[0].count;
        Check(bursts[0].time == 2 && count.mode == ParticleSystemCurveMode.Curve && count.curveMultiplier == 4 && count.curve.length == 2 && count.curve[1].value == 3, "curved burst " + count.mode + " " + count.curveMultiplier);
        Check(system.noise.enabled && system.noise.strength.constant == 0.5f && !system.trails.enabled, "noise");

        var emitters = system.subEmitters;
        emitters.enabled = true;
        emitters.AddSubEmitter(first, ParticleSystemSubEmitterType.Birth, ParticleSystemSubEmitterProperties.InheritNothing);
        emitters.AddSubEmitter(second, ParticleSystemSubEmitterType.Death, ParticleSystemSubEmitterProperties.InheritNothing);
        Check(emitters.subEmittersCount == 2 && emitters.GetSubEmitterSystem(0) == first, "added sub-emitters " + emitters.subEmittersCount);
#if R2022_3 || R2023_1 || R2023_2 || R6000_0 || R6000_1 || R6000_2 || R6000_3 || R6000_4 || R6000_5 || R6000_6 || R6000_7
        emitters.RemoveSubEmitter(first);
#else
        emitters.RemoveSubEmitter(0);
#endif
        Check(emitters.subEmittersCount == 1 && emitters.GetSubEmitterSystem(0) == second, "removed sub-emitter: " + emitters.subEmittersCount + " " + emitters.GetSubEmitterSystem(0));
        return 1;
    }
}
