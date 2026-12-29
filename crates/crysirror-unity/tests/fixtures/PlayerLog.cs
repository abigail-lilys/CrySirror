// SPDX-License-Identifier: MPL-2.0
using UnityEngine;

// Compile against the exact player's CoreModule. No mock event dispatch.
public static class PlayerLog {
    static int main, threaded, level;
    static string message, stack;
    static void MainHandler(string text, string trace, LogType type) {
        main++;
        level = (int)type;
        message = text;
        stack = trace;
    }
    static void AnyHandler(string text, string trace, LogType type) { threaded++; }
    public static void Subscribe() {
        Application.logMessageReceived += MainHandler;
        Application.logMessageReceivedThreaded += AnyHandler;
    }
    public static void RemoveMain() { Application.logMessageReceived -= MainHandler; }
    public static void RemoveThreaded() { Application.logMessageReceivedThreaded -= AnyHandler; }
    public static int MainCount() { return main; }
    public static int ThreadCount() { return threaded; }
    public static int Level() { return level; }
    public static string Message() { return message; }
    public static string Trace() { return stack; }
    public static void Emit() { Debug.LogWarning("warning \u6771\u4eac"); }
}
