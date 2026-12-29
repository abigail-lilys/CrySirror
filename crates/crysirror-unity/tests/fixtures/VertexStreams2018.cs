// SPDX-License-Identifier: MPL-2.0
// Splitting UI vertices into streams and joining them again.
using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using UnityEngine;

public static class Probe {
    static void Check(bool ok, string what) { if (!ok) throw new Exception(what); }

    // Unity 6000.6 adds an overload with previous positions.
    static MethodInfo Find(string name) {
        return typeof(CanvasRenderer).GetMethods(BindingFlags.Public | BindingFlags.Static)
            .Where(m => m.Name == name).OrderBy(m => m.GetParameters().Length).Last();
    }

    public static int Run() {
        var verts = new List<UIVertex>();
        for (var i = 0; i < 5; i++) {
            var v = UIVertex.simpleVert;
            v.position = new Vector3(i, i + .5f, -i);
            v.color = new Color32((byte)i, 20, 30, (byte)(200 + i));
            v.uv0 = new Vector2(i * .25f, 1);
            v.uv3 = new Vector2(7, i);
            v.normal = new Vector3(0, i, 0);
            v.tangent = new Vector4(i, 0, 0, -1);
            verts.Add(v);
        }
        var split = Find("SplitUIVertexStreams");
        var args = split.GetParameters().Select(p => Activator.CreateInstance(p.ParameterType)).ToArray();
        args[0] = verts;
        // Longer contents are replaced.
        for (var i = 0; i < 9; i++) ((List<Vector3>)args[1]).Add(Vector3.one);
        split.Invoke(null, args);
        var positions = (List<Vector3>)args[1];
        var colors = (List<Color32>)args[2];
        Check(positions.Count == 5 && positions[3] == new Vector3(3, 3.5f, -3), "positions");
        Check(colors.Count == 5 && colors[4].r == 4 && colors[4].a == 204, "colors");
        var indices = (List<int>)args[args.Length - 1];
        Check(indices.SequenceEqual(new[] { 0, 1, 2, 3, 4 }), "indices");
        indices.Clear();
        indices.AddRange(new[] { 4, 0, 4 });
        var join = Find("CreateUIVertexStream");
        var joined = new List<UIVertex> { UIVertex.simpleVert };
        args[0] = joined;
        join.Invoke(null, args);
        Check(joined.Count == 3 && joined[1].position == new Vector3(0, .5f, 0), "joined");
        var last = joined[2];
        Check(last.position == verts[4].position && last.color.a == 204 && last.uv0.x == 1 && last.uv3.y == 4
            && last.normal.y == 4 && last.tangent == new Vector4(4, 0, 0, -1), "joined fields");
        return 1;
    }
}
