// SPDX-License-Identifier: MPL-2.0
using System;
using UnityEngine;

[Serializable] public class Inner { public float amount; public bool ready; }
public struct Pair { public float left, right; }

public class Driven : MonoBehaviour {
    public float speed = 1;
    public int count = 1;
    public bool open;
    public Color tint = Color.white;
    [SerializeField] Vector3 offset = Vector3.one;
    public Inner inner = new Inner();
    public int applied;
    public Vector3 Offset { get { return offset; } }
    void OnDidApplyAnimationProperties() { applied++; }
}

/// Curves of every kind of component property reach the component.
public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }
    static bool Near(float a, float b) { return Mathf.Abs(a - b) < 1e-4f; }

    public static int Run() {
        var go = new GameObject("root");
        var child = new GameObject("child", typeof(RectTransform));
        child.transform.SetParent(go.transform, false);
        var driven = go.AddComponent<Driven>();
        var sprite = go.AddComponent<SpriteRenderer>();
        var light = child.AddComponent<Light>();
        var clip = new AnimationClip { legacy = true };
        Action<string, Type, string, float> curve = (path, type, name, end) =>
            clip.SetCurve(path, type, name, AnimationCurve.Linear(0, 0, 1, end));
        curve("", typeof(Driven), "speed", 8);
        curve("", typeof(Driven), "count", 6);
        curve("", typeof(Driven), "open", 2);
        curve("", typeof(Driven), "tint.g", 0.5f);
        curve("", typeof(Driven), "offset.y", 4);
        curve("", typeof(Driven), "inner.amount", 10);
        curve("", typeof(SpriteRenderer), "m_Color.b", 0.5f);
        curve("child", typeof(Light), "m_Intensity", 3);
        curve("child", typeof(RectTransform), "m_AnchorMin.x", 0.5f);
        curve("child", typeof(RectTransform), "m_AnchoredPosition.y", 20);
        clip.SampleAnimation(go, 0.5f);
        Check(Near(driven.speed, 4), "float " + driven.speed);
        Check(driven.count == 3, "int " + driven.count);
        Check(driven.open, "bool");
        Check(Near(driven.tint.g, 0.25f) && driven.tint.r == 1 && driven.tint.a == 1, "color " + driven.tint);
        Check(Near(driven.Offset.y, 2) && driven.Offset.x == 1, "private vector " + driven.Offset);
        Check(Near(driven.inner.amount, 5), "nested " + driven.inner.amount);
        Check(driven.applied > 0, "notification");
        Check(Near(sprite.color.b, 0.25f) && sprite.color.r == 1, "sprite color " + sprite.color);
        Check(Near(light.intensity, 1.5f), "light " + light.intensity);
        var rect = (RectTransform)child.transform;
        Check(Near(rect.anchorMin.x, 0.25f) && Near(rect.anchoredPosition.y, 10), "rect " + rect.anchorMin + rect.anchoredPosition);
        // The binding follows the object, not its name.
        child.name = "renamed";
        clip.SampleAnimation(go, 1);
        Check(Near(light.intensity, 3), "renamed " + light.intensity);
        // A new object under the path takes over once the old one is gone.
        UnityEngine.Object.DestroyImmediate(child);
        var next = new GameObject("child").AddComponent<Light>();
        next.transform.SetParent(go.transform, false);
        clip.SampleAnimation(go, 0.5f);
        Check(Near(next.intensity, 1.5f), "replaced " + next.intensity);
        return 1;
    }
}
