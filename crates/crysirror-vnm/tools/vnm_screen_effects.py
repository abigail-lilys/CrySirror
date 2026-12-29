"""Write a synthetic Visual Novel Maker page exercising ENGINE screen paths.

Usage: vnm_screen_effects.py <installed VNM game> <output dir>

The page uses the game's own `data/ENGINE.js`, `data/lib/glMatrix.js`,
`data/lib/linq.min.js` and `data/lib/jQuery.js` (copied into the output directory, never into the
repository) and a driver script built from ENGINE objects only:
- a 1280×720 sprite: red/blue top halves, a green→yellow gradient below;
- a TilemapLayer (40×23 tiles of 32 px over a 4-tile tileset: white,
  magenta, cyan, black) whose rows 9..12 cycle tiles 0..3, the rest invisible;
- a Viewport (0, 0, 640, 360) with Tone(0, 0, 0, 255) (grey);
- a Viewport (640, 360, 640, 360) with the pixelate effect at 64×64;
- a Viewport (0, 360, 640, 360) with lod_blur at power 1 (mip bias
  5 + 5·sin 0 = 5: 32 px levels of the 2048×1024 copy);
- when the game has `resources/Movies/*.webm`, the first one (copied as
  `resources/Movies/fixture.webm`) as a looping gs.Video sprite over the
  top-right quarter.
Expected: top-left grey (red → 85, magenta/cyan → 170), the tile band in
32 px columns, 64 px pixelate blocks aligned to the screen grid in the
bottom-right quarter, the bottom-left quarter blurred over about 32 px
(the tile band's colours run together; no 1 px edges remain), and the
video's pictures over the blue quarter.
"""
import os, shutil, sys

PAGE = """<!DOCTYPE html>
<html><head><meta charset="utf-8">
<script type="text/javascript" src="data/lib/glMatrix.js"></script>
<script type="text/javascript" src="data/lib/linq.min.js"></script>
<script type="text/javascript" src="data/lib/jQuery.js"></script>
<script type="text/javascript" src="data/ENGINE.js"></script>
<script type="text/javascript" src="data/SCRIPTS.js"></script>
</head><body style="background-color: black;"></body></html>
"""

DRIVER = """// Synthetic driver: ENGINE objects only (viewport tone/effects, tilemap layer).
gs.Effect.registerEffect(gs.Effect.fragmentShaderInfos.lod_blur);
gs.Effect.registerEffect(gs.Effect.fragmentShaderInfos.pixelate);
window.Graphics = new Graphics_OpenGL(); gs.Graphics = Graphics; window.Renderer = Renderer_OpenGL; Texture2D.filter = 1;
Graphics.initialize(1280, 720);
var bg = new Bitmap(1280, 720);
bg.fillRect(0, 0, 640, 360, new Color(255, 0, 0, 1));
bg.fillRect(640, 0, 640, 360, new Color(0, 0, 255, 1));
bg.gradientFillRect(0, 360, 1280, 360, new Color(0, 255, 0, 1), new Color(255, 255, 0, 1));
var sp = new Sprite(Graphics.viewport); sp.bitmap = bg; sp.srcRect = new Rect(0, 0, 1280, 720); sp.z = 0;
var ts = new Bitmap(128, 32);
[[255, 255, 255], [255, 0, 255], [0, 255, 255], [0, 0, 0]].forEach(function (c, i) { ts.fillRect(i * 32, 0, 32, 32, new Color(c[0], c[1], c[2], 1)); });
var mw = 40, mh = 23, data = [];
for (var y = 0; y < mh; y++) for (var x = 0; x < mw; x++) data.push(y >= 9 && y < 13 ? (x % 4) : -1);
var tmStub = { tilesetConfig: { invisibleTileId: -1, animationFrames: 1, specialTileSize: { width: 0, height: 0 }, specialTiles: { x: 9999, y: 9999 } } };
var layer = new gs.TilemapLayer(Graphics.viewport, tmStub, mw, mh, data, 32, ts, 16); layer.z = 1;
Graphics.viewport.addGraphicObject(layer);
var va = new Viewport(0, 0, 640, 360, Graphics.viewport); va.tone = new Tone(0, 0, 0, 255); va.z = 10;
var vb = new Viewport(640, 360, 640, 360, Graphics.viewport); vb.effects.pixelate.enabled = true; vb.effects.pixelate.width = 64; vb.effects.pixelate.height = 64; vb.z = 10;
var vc = new Viewport(0, 360, 640, 360, Graphics.viewport); vc.effects.blur.enabled = true; vc.effects.blur.power = 1; vc.z = 10;
Graphics.viewport.addGraphicObject(va); Graphics.viewport.addGraphicObject(vb); Graphics.viewport.addGraphicObject(vc);
var video = null;
if (window.FIXTURE_VIDEO) {
    // The page-level path hooks SCRIPTS.js would provide.
    gs.Application = { getPlatformSpecificVideoFilePath: function (p) { return 'resources/' + p + '.webm'; } };
    gs.Platform = {};
    video = new gs.Video('Movies/fixture', null);
    video.loop = true;
    video.onCanPlay = function () {
        var vs = new Sprite(Graphics.viewport); vs.video = video; vs.srcRect = new Rect(0, 0, video.width, video.height);
        vs.x = 640; vs.y = 0; vs.zoomX = 640 / video.width; vs.zoomY = 360 / video.height; vs.z = 5;
        video.play();
    };
}
Graphics.onEachFrame(function () { if (video) video.update(); Graphics.update(); });
"""

def main():
    game, out = sys.argv[1], sys.argv[2]
    os.makedirs(os.path.join(out, "data", "lib"), exist_ok=True)
    for rel in ("data/ENGINE.js", "data/lib/glMatrix.js", "data/lib/linq.min.js", "data/lib/jQuery.js"):
        shutil.copyfile(os.path.join(game, rel), os.path.join(out, rel))
    with open(os.path.join(out, "index.html"), "w") as f:
        f.write(PAGE)
    movies = os.path.join(game, "resources", "Movies")
    webms = sorted(n for n in os.listdir(movies) if n.lower().endswith(".webm")) if os.path.isdir(movies) else []
    prefix = ""
    if webms:
        os.makedirs(os.path.join(out, "resources", "Movies"), exist_ok=True)
        shutil.copyfile(os.path.join(movies, webms[0]), os.path.join(out, "resources", "Movies", "fixture.webm"))
        prefix = "window.FIXTURE_VIDEO = true;\n"
    with open(os.path.join(out, "data", "SCRIPTS.js"), "w") as f:
        f.write(prefix + DRIVER)

if __name__ == "__main__":
    main()
