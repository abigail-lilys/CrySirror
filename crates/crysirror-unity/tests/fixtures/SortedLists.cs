// SPDX-License-Identifier: MPL-2.0
// SortedList<K, V>: order, positions, views and enumeration.
using System;
using System.Collections.Generic;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }
    static bool Throws<T>(Action action) where T : Exception {
        try { action(); } catch (T) { return true; }
        return false;
    }
    sealed class Down : IComparer<int> {
        public int Compare(int a, int b) { return b.CompareTo(a); }
    }

    public static int Run() {
        var list = new SortedList<int, string>(4);
        foreach (var k in new[] { 5, 1, 9, 3, 7 }) list.Add(k, "v" + k);
        Check(list.Count == 5 && list.Keys[0] == 1 && list.Keys[4] == 9, "key order");
        Check(list.Values[1] == "v3" && list.Values[3] == "v7", "value order");
        Check(list.IndexOfKey(7) == 3 && list.IndexOfKey(4) == -1, "key index");
        Check(list.IndexOfValue("v9") == 4 && list.Values.IndexOf("none") == -1, "value index");
        list.RemoveAt(0);
        Check(list.Remove(9) && !list.Remove(9) && list.Count == 3, "removal");
        list[5] = "five";
        list[4] = "four";
        string text = "";
        foreach (var pair in list) text += pair.Key + pair.Value + ";";
        Check(text == "3v3;4four;5five;7v7;", "enumeration " + text);
        int sum = 0;
        foreach (var k in list.Keys) sum += k;
        foreach (var v in list.Values) sum += v.Length;
        Check(sum == 19 + 12, "views " + sum);
        Check(list.TryGetValue(4, out var four) && four == "four" && !list.TryGetValue(1, out _), "lookup");
        Check(Throws<ArgumentException>(() => list.Add(4, "again")), "duplicate");
        Check(Throws<ArgumentOutOfRangeException>(() => list.RemoveAt(4)), "range");
        Check(Throws<NotSupportedException>(() => list.Keys.Add(1)), "read-only view");
        Check(Throws<InvalidOperationException>(() => { foreach (var pair in list) list.Remove(pair.Key); }), "changed while enumerated");
        var down = new SortedList<int, (string name, int frame)>(new Down()) { { 1, ("a", 1) }, { 2, ("b", 2) } };
        Check(down.Keys[0] == 2 && down.Values[1].name == "a", "comparer");
        IDictionary<int, string> copy = new SortedList<int, string>(new Dictionary<int, string> { { 2, "b" }, { 1, "a" } });
        var pairs = new KeyValuePair<int, string>[2];
        copy.CopyTo(pairs, 0);
        Check(pairs[0].Value == "a" && copy.Keys.Contains(2), "copy");
        list.Clear();
        Check(list.Count == 0 && list.IndexOfKey(3) == -1, "clear");
        return 1;
    }
}
