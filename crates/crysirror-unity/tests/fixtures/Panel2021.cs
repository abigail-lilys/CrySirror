// SPDX-License-Identifier: MPL-2.0
// A runtime UI Toolkit panel: `Run` builds it, the harness updates and
// repaints the panels as the player loop does, `Drawn` checks the screen
// parts (one line each: shading, left, top, right, bottom, colour).
using System;
using System.Globalization;
using System.Linq;
using UnityEngine;
using UnityEngine.UIElements;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

#if R2021_2
    static VisualElement Box(VisualElement parent, float x, float y, float w, float h, Color color) {
        var box = new VisualElement();
        box.style.position = Position.Absolute;
        box.style.left = x; box.style.top = y; box.style.width = w; box.style.height = h;
        box.style.backgroundColor = color;
        parent.Add(box);
        return box;
    }
#endif

    public static int Run() {
#if R2021_2
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        var holder = new GameObject("ui");
        holder.SetActive(false);
        var document = holder.AddComponent<UIDocument>();
        document.panelSettings = settings;
        holder.SetActive(true);
        var root = document.rootVisualElement;
        Check(root != null && root.panel != null, "panel");
        Box(root, 10, 20, 100, 50, Color.red);
        var round = Box(root, 200, 20, 60, 40, Color.green);
        round.style.borderTopLeftRadius = round.style.borderBottomRightRadius = 10;
        round.style.borderLeftWidth = round.style.borderTopWidth = 2;
        round.style.borderLeftColor = round.style.borderTopColor = Color.white;
        var clip = Box(root, 300, 100, 50, 50, Color.clear);
        clip.style.overflow = Overflow.Hidden;
        Box(clip, 25, 25, 100, 100, Color.blue);
        var texture = new Texture2D(8, 8);
        texture.SetPixels32(Enumerable.Repeat(new Color32(255, 255, 0, 255), 64).ToArray());
        texture.Apply();
        var image = Box(root, 10, 200, 32, 32, Color.clear);
        image.style.backgroundImage = new StyleBackground(texture);
        var faded = Box(root, 100, 200, 10, 10, Color.magenta);
        faded.style.opacity = 0.5f;
#if R2022_1
        var painted = Box(root, 400, 200, 100, 100, Color.clear);
        painted.generateVisualContent += context => {
            var painter = context.painter2D;
            painter.fillColor = Color.cyan;
            painter.BeginPath();
            painter.MoveTo(new Vector2(0, 0));
            painter.LineTo(new Vector2(40, 0));
            painter.LineTo(new Vector2(0, 30));
            painter.ClosePath();
            painter.Fill();
        };
#endif
#endif
        return 1;
    }

#if R2021_2
    public static int Drawn(string report) {
        var parts = report.Split(new[] { '\n' }, StringSplitOptions.RemoveEmptyEntries);
        Func<string, float[]> find = color => {
            float[] all = null;
            foreach (var part in parts) {
                var fields = part.Split(' ');
                if (fields[5] != color) continue;
                var b = fields.Skip(1).Take(4).Select(f => float.Parse(f, CultureInfo.InvariantCulture)).ToArray();
                all = all == null ? b : new[] { Math.Min(all[0], b[0]), Math.Min(all[1], b[1]), Math.Max(all[2], b[2]), Math.Max(all[3], b[3]) };
            }
            return all;
        };
        Action<string, float, float, float, float> at = (color, l, t, r, b) => {
            var got = find(color);
            Check(got != null, "nothing drawn in " + color + ":\n" + report);
            var want = new[] { l, t, r, b };
            for (var i = 0; i < 4; i++)
                Check(Math.Abs(got[i] - want[i]) < 2.2f, color + " at " + string.Join(",", got.Select(f => f.ToString()).ToArray()) + "\n" + report);
        };
        at("ff0000ff", 10, 20, 110, 70);
        at("00ff00ff", 200, 20, 260, 60);
        at("0000ffff", 325, 125, 350, 150);
        at("ff00ff80", 100, 200, 110, 210);
        Check(parts.Any(p => p.StartsWith("Arc")), "rounded corners\n" + report);
        // 2022.1 widens images by its antialiasing fringe too.
        var image = new[] { 10f, 200f, 42f, 232f };
        Check(parts.Any(p => p.StartsWith("Textured") && p.Split(' ').Skip(1).Take(4)
            .Select((f, i) => Math.Abs(float.Parse(f, CultureInfo.InvariantCulture) - image[i])).All(d => d < 2.2f)), "image\n" + report);
#if R2022_1
        at("00ffffff", 400, 200, 440, 230);
#endif
        return 1;
    }
#endif
}
