// SPDX-License-Identifier: MPL-2.0
using UnityEngine;

public sealed class FirstScript : MonoBehaviour
{
    private static int trace;
    public static int Snapshot() { return trace; }
    private static int last = -1;
    public static int Loaded() { return last; }
    public static int Current() { return Application.loadedLevel; }
    public static int Platform() { return (int)Application.platform; }
    public static void Next() { Application.LoadLevel(1); }
    public static void Back() { Application.LoadLevel("First"); }
    void OnLevelWasLoaded(int index) { last = index; }
    private static FirstScript self;
    private static int ticks;
    public static int Ticks() { return ticks; }
    private System.Collections.IEnumerator TickA() { yield return null; ticks += 10; }
    private System.Collections.IEnumerator TickB() { yield return null; ticks++; }
    public static Coroutine Begin() {
        self.StartCoroutine("TickA");
        Coroutine other = self.StartCoroutine("TickB");
        self.StopCoroutine("TickA");
        return other;
    }
    void Awake() { self = this; trace = 1; }
    void OnEnable() { trace = trace * 10 + 2; }
    void Start() { trace = trace * 10 + 3; }
    void Update() { trace = trace * 10 + 4; }
}
