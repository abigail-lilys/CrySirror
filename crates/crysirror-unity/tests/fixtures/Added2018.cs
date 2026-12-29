// SPDX-License-Identifier: MPL-2.0
using System;
using UnityEngine;

/// Components added by a script start from the engine's reset values.
public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }
    static bool Near(float a, float b) { return Mathf.Abs(a - b) < 1e-3f; }
    static T Add<T>() where T : Component { return new GameObject(typeof(T).Name).AddComponent<T>(); }

    public static int Run() {
        var light = Add<Light>();
        Check(light.type == LightType.Point && light.intensity == 1 && light.range == 10 && light.color == Color.white, "light");
        Check(light.spotAngle == 30 && light.cullingMask == -1 && Near(light.shadowStrength, 1) && Near(light.shadowBias, 0.05f), "light shadows");
        light.shadows = LightShadows.Soft;
        Check(light.shadows == LightShadows.Soft && Near(light.shadowNormalBias, 0.4f), "one shadow setting leaves the others");

        var mesh = Add<MeshRenderer>();
        Check(mesh.enabled && mesh.receiveShadows && mesh.shadowCastingMode == UnityEngine.Rendering.ShadowCastingMode.On, "mesh renderer");
        Check(mesh.allowOcclusionWhenDynamic && mesh.lightProbeUsage == UnityEngine.Rendering.LightProbeUsage.BlendProbes, "mesh renderer probes");
        mesh.enabled = false;
        Check(!mesh.enabled, "disabled renderer");
        var sprite = Add<SpriteRenderer>();
        Check(sprite.enabled && sprite.color == Color.white && sprite.size == Vector2.one, "sprite");
        Check(sprite.shadowCastingMode == UnityEngine.Rendering.ShadowCastingMode.Off, "sprite shadows");

        var line = Add<LineRenderer>();
        Check(line.enabled && line.useWorldSpace && line.widthMultiplier == 1 && line.startWidth == 1 && line.endWidth == 1, "line " + line.enabled + line.useWorldSpace + line.widthMultiplier + line.startWidth + line.endWidth);
        line.startWidth = 0.5f;
        line.endWidth = 0.25f;
        line.startColor = Color.red;
        Check(Near(line.startWidth, 0.5f) && Near(line.endWidth, 0.25f) && Near(line.widthCurve.Evaluate(1), 0.25f), "line widths " + line.startWidth + " " + line.endWidth);
        Check(line.startColor == Color.red && line.endColor == Color.white, "line colors " + line.startColor + line.endColor);
        line.widthMultiplier = 2;
        Check(Near(line.startWidth, 1) && line.widthMultiplier == 2, "line multiplier");
        var trail = Add<TrailRenderer>();
        Check(trail.time == 5 && Near(trail.minVertexDistance, 0.1f), "trail");

#if R2018_2
        Check(trail.emitting, "emitting");
#endif

        var box = Add<BoxCollider>();
        Check(box.enabled && box.size == Vector3.one && box.center == Vector3.zero && Near(box.contactOffset, 0.01f), "box");
        Check(Near(Add<SphereCollider>().radius, 0.5f), "sphere");
        Check(Add<MeshCollider>().enabled, "mesh collider");
        var character = Add<CharacterController>();
        Check(character.enabled && Near(character.height, 2) && Near(character.slopeLimit, 45) && Near(character.stepOffset, 0.3f), "character");
        var body = Add<Rigidbody>();
        Check(body.mass == 1 && body.useGravity && Near(body.maxAngularVelocity, 7), "body");
        body.constraints = RigidbodyConstraints.FreezePositionX;
        body.freezeRotation = true;
        Check(body.constraints == (RigidbodyConstraints.FreezePositionX | RigidbodyConstraints.FreezeRotation), "frozen " + body.constraints);
        body.freezeRotation = false;
        Check(!body.freezeRotation && body.constraints == RigidbodyConstraints.FreezePositionX, "free " + body.constraints);

        Check(Add<BoxCollider2D>().size == Vector2.one && Near(Add<CircleCollider2D>().radius, 0.5f), "2D shapes");
        var body2D = Add<Rigidbody2D>();
        Check(body2D.mass == 1 && body2D.gravityScale == 1 && body2D.simulated, "2D body");
        body2D.bodyType = RigidbodyType2D.Kinematic;
        body2D.freezeRotation = true;
        Check(body2D.constraints == RigidbodyConstraints2D.FreezeRotation, "2D frozen");
        body2D.bodyType = RigidbodyType2D.Dynamic;
        Check(body2D.bodyType == RigidbodyType2D.Dynamic, "2D type");

        Check(Add<ReflectionProbe>().size == Vector3.one * 10 && Add<ReflectionProbe>().resolution == 128, "probe");
        Check(Near(Add<AudioLowPassFilter>().cutoffFrequency, 5000) && Near(Add<AudioEchoFilter>().decayRatio, 0.5f), "filters");
        return 1;
    }
}
