// SPDX-License-Identifier: MPL-2.0
// Value types whose native calls were renamed or reshaped between releases:
// rotations, matrices, curves, gradients, transform handles, and Lazy<T>.
using System;
using System.Threading;
using UnityEngine;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    static bool Near(Vector3 a, Vector3 b) { return (a - b).magnitude < 1e-3f; }

    static void Math() {
        var turn = Quaternion.AngleAxis(90, Vector3.up);
        Check(Near(turn * Vector3.forward, Vector3.right), "AngleAxis");
        Check(Near(Quaternion.Inverse(turn) * Vector3.right, Vector3.forward), "Inverse");
        Check(Near(Quaternion.Slerp(Quaternion.identity, turn, 0.5f) * Vector3.forward, new Vector3(0.70711f, 0, 0.70711f)), "Slerp");
        Check(Near(Quaternion.Lerp(Quaternion.identity, turn, 1) * Vector3.forward, Vector3.right), "Lerp");
        Check(Near(Quaternion.LookRotation(Vector3.right) * Vector3.forward, Vector3.right), "LookRotation");
        Check(Near(Quaternion.FromToRotation(Vector3.up, Vector3.right) * Vector3.up, Vector3.right), "FromToRotation");
        Check(Near(Quaternion.Euler(0, 90, 0) * Vector3.forward, Vector3.right), "Euler");
        Check(Near(turn.eulerAngles, new Vector3(0, 90, 0)), "eulerAngles");
        Check(Near(Vector3.Slerp(Vector3.forward, Vector3.right, 1), Vector3.right), "Vector3.Slerp");
        Check(Near(Vector3.RotateTowards(Vector3.forward, Vector3.right, 10, 0), Vector3.right), "RotateTowards");
        var m = Matrix4x4.TRS(new Vector3(1, 2, 3), turn, new Vector3(2, 2, 2));
        Check(Near(m.MultiplyPoint3x4(Vector3.forward), new Vector3(3, 2, 3)), "TRS");
        Check(Near(m.inverse.MultiplyPoint3x4(new Vector3(3, 2, 3)), Vector3.forward), "inverse");
        Check(m.transpose[3, 0] == 1, "transpose");
        var set = new Matrix4x4();
        set.SetTRS(new Vector3(1, 2, 3), turn, new Vector3(2, 2, 2));
        Check(set == m, "SetTRS");
        var bounds = new Bounds(Vector3.zero, Vector3.one * 2);
        Check(Near(bounds.ClosestPoint(new Vector3(5, 0, 0)), Vector3.right), "ClosestPoint");
    }

    static void Keys() {
        var curve = new AnimationCurve(new Keyframe(0, 1), new Keyframe(2, 5));
        Check(curve.length == 2 && curve.keys.Length == 2 && curve.keys[1].value == 5, "curve keys");
        curve.keys = new[] { new Keyframe(0, 3), new Keyframe(1, 3), new Keyframe(4, 3) };
        Check(curve.length == 3 && Mathf.Abs(curve.Evaluate(2) - 3) < 1e-4f, "set curve keys");
        var gradient = new Gradient();
        gradient.SetKeys(new[] { new GradientColorKey(Color.red, 0), new GradientColorKey(Color.blue, 1) },
            new[] { new GradientAlphaKey(1, 0), new GradientAlphaKey(0, 1) });
        Check(gradient.colorKeys.Length == 2 && gradient.alphaKeys[1].alpha == 0, "gradient keys");
        gradient.colorKeys = new[] { new GradientColorKey(Color.green, 0), new GradientColorKey(Color.green, 1) };
        Check(gradient.Evaluate(0.5f).g == 1, "gradient colour");
    }

    static void Transforms() {
        var parent = new GameObject("parent").transform;
        var child = new GameObject("child").transform;
        child.SetParent(parent, false);
        parent.position = new Vector3(1, 0, 0);
        child.localPosition = new Vector3(0, 2, 0);
#if R6000_3
        var handle = child.transformHandle;
        Check(handle.IsValid() && Near(handle.position, new Vector3(1, 2, 0)), "handle position");
        handle.localPosition = new Vector3(0, 3, 0);
        Check(Near(child.position, new Vector3(1, 3, 0)), "handle write");
        Check(handle.parent == parent.transformHandle && handle.root == parent.transformHandle, "handle parent");
        Check(parent.transformHandle.childCount == 1 && parent.transformHandle.GetChild(0) == handle, "handle child");
        Check(handle.IsChildOf(parent.transformHandle), "handle ancestry");
        Check(Near(handle.TransformPoint(Vector3.one), new Vector3(2, 4, 1)), "handle point");
#endif
        UnityEngine.Object.DestroyImmediate(parent.gameObject);
    }

    static void Lazies() {
        int calls = 0;
        var lazy = new Lazy<string>(() => { calls++; return "made"; });
        Check(!lazy.IsValueCreated && lazy.Value == "made" && lazy.Value == "made" && calls == 1 && lazy.IsValueCreated, "Lazy value");
        var failing = new Lazy<int>(() => { calls++; throw new InvalidOperationException("factory"); }, true);
        for (int i = 0; i < 2; i++) {
            bool thrown = false;
            try { Check(failing.Value == 0, "unreachable"); } catch (InvalidOperationException) { thrown = true; }
            Check(thrown, "Lazy failure");
        }
        Check(calls == 2, "Lazy failure is remembered");
        Check(new Lazy<System.Text.StringBuilder>().Value.Length == 0, "Lazy constructor");
        Check(new Lazy<int>(() => 7, LazyThreadSafetyMode.PublicationOnly).Value == 7, "Lazy mode");
        Check(new Lazy<Uri>(false).IsValueCreated == false, "Lazy flag");
    }

    static void Objects() {
        var named = new GameObject("named");
        Check(named.ToString() == "named (UnityEngine.GameObject)", "ToString " + named);
        var texture = new Texture2D(2, 2, TextureFormat.RGBA32, false);
        texture.SetPixels32(new[] { new Color32(1, 2, 3, 4), new Color32(), new Color32(), new Color32(5, 6, 7, 8) });
        texture.Apply();
#if R2018_3
        var texels = texture.GetRawTextureData<Color32>();
        Check(texels.Length == 4 && texels[0].g == 2 && texels[3].a == 8, "GetRawTextureData<T>");
#endif
        Check(texture.GetRawTextureData().Length == 16, "GetRawTextureData");
        object key = named;
        Check(System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(key) == System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(named), "identity hash");
        Check(System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(null) == 0, "identity hash of null");
    }

    public static int Run() {
        Objects();
        Math();
        Keys();
        Transforms();
        Lazies();
        return 1;
    }
}
