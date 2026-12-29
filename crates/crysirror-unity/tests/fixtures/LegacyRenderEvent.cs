// SPDX-License-Identifier: MPL-2.0
using System;
using System.Runtime.InteropServices;
using UnityEngine;

public static class LegacyRenderEvent
{
    delegate void RenderEvent(int id);
    delegate void WrongEvent(float id);
    static int recorded;
    static readonly RenderEvent callback = OnRender;
    static readonly WrongEvent wrong = OnWrong;

    static void OnRender(int id) { recorded = recorded * 10 + id; }
    static void OnWrong(float id) { recorded = -1; }
    public static int Result() { return recorded; }
    public static void Queue() {
        IntPtr p = Marshal.GetFunctionPointerForDelegate(callback);
        GL.IssuePluginEvent(p, 7);
        GL.IssuePluginEvent(p, 2);
    }
    public static void Wrong() { GL.IssuePluginEvent(Marshal.GetFunctionPointerForDelegate(wrong), 3); }
    public static void Unknown() { GL.IssuePluginEvent(new IntPtr(123456), 4); }
}
