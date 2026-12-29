// SPDX-License-Identifier: MPL-2.0
// Build against the original IMGUIModule and CoreModule of each player.
using UnityEngine;

public static class GuiWindowProbe {
    static int calls;
    static Rect first, second;
    static void Body(int id) {
        calls = calls * 10 + id;
        Rect box = GUILayoutUtility.GetRect(32f, 14f);
        if (id == 1) first = box; else second = box;
        GUI.DrawTexture(new Rect(3, 5, 11, 7), Texture2D.whiteTexture);
    }

    public static GUISkin MakeSkin() { return ScriptableObject.CreateInstance<GUISkin>(); }

    public static int Paint() {
        Event mouse = new Event();
        mouse.type = EventType.MouseDown;
        GUIUtility.hotControl = 61;
        if (mouse.GetTypeForControl(61) != EventType.MouseDown ||
            mouse.GetTypeForControl(62) != EventType.Ignore) return -4;
        GUIUtility.hotControl = 0;
        if (mouse.GetTypeForControl(62) != EventType.MouseDown) return -5;
        Rect a = GUI.Window(1, new Rect(10, 40, 110, 90), Body, GUIContent.none, GUIStyle.none);
        Rect b = GUI.Window(2, new Rect(170, 60, 150, 70), Body, GUIContent.none, GUIStyle.none);
        if (a.x != 10 || b.x != 170 || a.width != 110 || b.width != 150) return -1;
        if (Event.current.type == EventType.Repaint) {
            if (first.x != second.x || first.y != second.y) return -2;
            if (first.width != 32 || first.height != 14 || second.height != 14) return -3;
        }
        return calls;
    }
}

