// SPDX-License-Identifier: MPL-2.0
// The authored Linux Mono smoke scene already references InputLifecycleProbe.
// Compile this probe alone as Assembly-CSharp.dll for the canvas smoke test.
using UnityEngine;

public sealed class InputLifecycleProbe : MonoBehaviour {
    private static void Report(string message) {
        Debug.Log("CRYS-CANVASRENDERER:" + message);
    }

    public static void Before() { Report("before"); }
    public static void After() { Report("after"); }
    private void Awake() { Report("awake"); }
    private void OnEnable() { Report("enable"); }

    private void Start() {
        Report("start");
        var parent = new GameObject("canvas parent");
        var canvas = parent.AddComponent<Canvas>();
        if (!(parent.transform is RectTransform) || !(canvas.transform is RectTransform)) return;
        parent.AddComponent<CanvasGroup>().alpha = 0.5f;
        var child = new GameObject("canvas child");
        child.transform.SetParent(parent.transform, false);
        child.AddComponent<CanvasGroup>().alpha = 0.25f;
        var renderer = child.AddComponent<CanvasRenderer>();
        var control = new GameObject("control").AddComponent<CanvasRenderer>();
        var c = renderer.GetColor();
        if (c.r != 1 || c.g != 1 || c.b != 1 || c.a != 1 ||
            renderer.GetInheritedAlpha() != 0.125f || control.GetInheritedAlpha() != 1 ||
            renderer.cull || renderer.hasRectClipping) return;
        Report("original-defaults-and-ancestry");
        renderer.SetColor(new Color(0.25f, 0.5f, 0.75f, 0.25f));
        if (renderer.GetAlpha() != 0.25f) return;
        renderer.SetAlpha(0.5f);
        c = renderer.GetColor();
        if (c.r != 0.25f || c.g != 0.5f || c.b != 0.75f || c.a != 0.5f ||
            renderer.GetInheritedAlpha() != 0.125f || control.GetAlpha() != 1) return;
        Report("single-rgba-and-own-alpha-excluded");
        renderer.EnableRectClipping(new Rect(25, 30, 80, 40));
        renderer.cull = true;
        if (!renderer.cull || !renderer.hasRectClipping || control.cull || control.hasRectClipping) return;
        Report("independent-cull-and-clip");
        renderer.cull = false;
        renderer.DisableRectClipping();
        if (renderer.hasRectClipping || renderer.cull || renderer.GetAlpha() != 0.5f ||
            renderer.GetInheritedAlpha() != 0.125f) return;
        Report("clip-disabled-owner-tint-retained");
    }
}
