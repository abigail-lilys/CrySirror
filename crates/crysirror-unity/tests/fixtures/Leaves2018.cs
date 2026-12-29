// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    static bool Near(Vector3 a, Vector3 b) { return (a - b).magnitude < 1e-4f; }

    static void Placement() {
        var parent = new GameObject("parent").transform;
        parent.position = new Vector3(10, 0, 0);
        parent.localScale = Vector3.one * 2;
        var source = new GameObject("source");
        source.transform.position = new Vector3(1, 2, 3);
        var stays = UnityEngine.Object.Instantiate(source, parent, true);
        Check(Near(stays.transform.position, new Vector3(1, 2, 3)), "world placement " + stays.transform.position);
        Check(Near(stays.transform.lossyScale, Vector3.one), "world scale " + stays.transform.lossyScale);
        var local = UnityEngine.Object.Instantiate(source, parent, false);
        Check(Near(local.transform.localPosition, new Vector3(1, 2, 3)), "local placement");
        var placed = UnityEngine.Object.Instantiate(source, Vector3.up, Quaternion.identity, parent);
        Check(Near(placed.transform.position, Vector3.up), "given placement");
#if R2022_3 && (!R2023_1 || R6000_0)
        var other = SceneManager.CreateScene("other");
        var moved = (GameObject)UnityEngine.Object.Instantiate(source, other);
        Check(moved.scene == other, "clone scene");
        Check(moved.transform.GetComponentIndex() == 0, "component index");
        var given = UnityEngine.Object.Instantiate(source, new InstantiateParameters { parent = parent, worldSpace = true });
        Check(Near(given.transform.position, new Vector3(1, 2, 3)), "parameter placement " + given.transform.position);
#endif
    }

    static void Values() {
        Check(Mathf.Abs(Mathf.PerlinNoise(0, 0) - 0.4652731f) < 1e-6f, "noise " + Mathf.PerlinNoise(0, 0));
        Check(("" + new Bounds(Vector3.zero, Vector3.one)).Contains("0.5"), "struct text " + new Bounds(Vector3.zero, Vector3.one));
        var curve = AnimationCurve.Linear(0, 0, 1, 1);
#if R2022_3
        var copy = new AnimationCurve();
        copy.CopyFrom(curve);
        Check(copy.length == 2, "curve copy");
        copy.ClearKeys();
        Check(copy.length == 0, "curve clear");
#endif
        Check(curve.Evaluate(0.5f) == 0.5f, "curve");
    }

    static void Services() {
#if R2020_1
        var request = UnityEngine.Networking.UnityWebRequest.Get("file:///nowhere");
        Check(request.result == UnityEngine.Networking.UnityWebRequest.Result.InProgress, "request result");
        request.Dispose();
#endif
#if R2020_2
        var marker = new Unity.Profiling.ProfilerMarker("probe");
        using (marker.Auto()) { }
        var recorder = Unity.Profiling.ProfilerRecorder.StartNew(Unity.Profiling.ProfilerCategory.Memory, "Total Used Memory");
        Check(!recorder.Valid && recorder.LastValue == 0, "recorder");
        recorder.Dispose();
#endif
#if R2021_2
        var info = new List<DisplayInfo>();
        Screen.GetDisplayLayout(info);
        Check(info.Count == 1 && info[0].width == Screen.width, "display " + info.Count);
#endif
    }

    static void Sorting() {
        var group = new GameObject("group", typeof(SortingGroup)).GetComponent<SortingGroup>();
        group.sortingOrder = 4;
        Check(group.sortingOrder == 4, "group order");
#if R2022_2
        group.sortAtRoot = true;
        Check(group.sortAtRoot, "sort at root");
#endif
        var edge = new GameObject("edge", typeof(EdgeCollider2D)).GetComponent<EdgeCollider2D>();
#if R2020_1
        Check(edge.SetPoints(new List<Vector2> { Vector2.zero, Vector2.right, Vector2.one }) && edge.pointCount == 3, "edge points");
#endif
    }

    public static int Run() {
        Placement();
        Values();
        Services();
        Sorting();
        return 1;
    }
}
