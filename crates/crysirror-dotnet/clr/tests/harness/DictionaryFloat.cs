// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections;
using System.Collections.Generic;

public static class DictionaryFloat {
    public static int Run(float x) {
        float ratio = x / 3f;
        if (ratio.ToString("F2", System.Globalization.CultureInfo.InvariantCulture) != "0.67") return 6;
        var points = new List<float>();
        points.Add(x / 3f);
        points.Insert(0, x / 5f);
        points[0] = x / 7f;
        if (points[1] != (float)(2.0 / 3) || !points.Contains(x / 3f)
            || points.IndexOf(x / 7f) != 0 || !points.Remove(x / 3f)) return 7;
        try { ((IList)points).Add((object)(2.0 / 3)); return 8; }
        catch (ArgumentException) { }
        var weights = new Dictionary<int, float>();
        weights[12] = x;
        weights[12] += weights[12] * (100 - 75) * 0.25f;
        if (weights[12] != 14.5f || !weights.ContainsValue(x * 7.25f)) return 1;
        var byWeight = new Dictionary<float, int>();
        byWeight.Add(x / 3f, 9);
        if (!byWeight.ContainsKey(x / 3f) || byWeight[(float)(2.0 / 3)] != 9) return 2;
        if (!byWeight.Remove(x / 3f)) return 3;
        IDictionary boxed = weights;
        try { boxed[12] = (object)14.5; return 4; }
        catch (ArgumentException) { }
        return weights[12] == 14.5f ? 0 : 5;
    }
    public static int Main() { return Run(2f); }
}
