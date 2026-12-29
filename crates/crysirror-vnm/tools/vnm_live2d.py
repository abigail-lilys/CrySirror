"""Write a synthetic Visual Novel Maker page drawing a Live2D model.

Usage: vnm_live2d.py <installed VNM game with Live2D objects> <model3.json | model.json> <output dir> [motion]

The page uses the game's own `data/ENGINE.js` and `data/lib/` scripts
(glMatrix, linq, jQuery, JSZip; copied into the output directory, never into
the repository) and loads the Live2D libraries the way Visual Novel Maker
pages do (`live2dcubismcore.min.js`, `live2dframework.js`; CrySirror replaces
them). A Cubism 4 model directory is packed as
`resources/fixture.model3.live2d`; a Cubism 2 one (`*.model.json`) as
`resources/fixture.live2d` with its settings as `settings.json` and its moc
as `model.moc`, the names Visual Novel Maker's 2.1 loader reads (the
samples are under the Live2D Free Material License and stay local).

The driver builds ENGINE objects only: `gs.Live2DModel_40`/`_21` from the zip
and a `gs.Live2DObject_40`/`_21` on the main viewport over a red/blue backdrop sprite,
with the object's default render-texture path, the default idle breath and
eye blink, and the given motion (`<group>_<index>`, default `Idle_0`) once
the textures are loaded (Cubism 2 motions are named by their file, as
ENGINE keys them). Expected: the model drawn upright and fitted to the
screen height over the backdrop.
"""
import json, os, shutil, sys, zipfile

PAGE = """<!DOCTYPE html>
<html><head><meta charset="utf-8">
<script type="text/javascript" src="data/lib/glMatrix.js"></script>
<script type="text/javascript" src="data/lib/linq.min.js"></script>
<script type="text/javascript" src="data/lib/jQuery.js"></script>
<script type="text/javascript" src="data/lib/jszip.min.js"></script>
<script type="text/javascript" src="data/lib/live2d_21.min.js"></script>
<script type="text/javascript" src="data/lib/Live2DFramework_21.js"></script>
<script type="text/javascript" src="data/lib/live2dcubismcore.min.js"></script>
<script type="text/javascript" src="data/lib/live2dframework.js"></script>
<script type="text/javascript" src="data/ENGINE.js"></script>
<script type="text/javascript" src="data/SCRIPTS.js"></script>
</head><body style="background-color: black;"></body></html>
"""

DRIVER = """// Synthetic driver: ENGINE's Live2D 4 objects over a backdrop sprite.
window.Graphics = new Graphics_OpenGL(); gs.Graphics = Graphics; window.Renderer = Renderer_OpenGL; Texture2D.filter = 1;
Graphics.initialize(1280, 720);
live2dframework.framework.CubismFramework.startUp(new Option());
live2dframework.framework.CubismFramework.initialize();
var bg = new Bitmap(1280, 720);
bg.fillRect(0, 0, 640, 720, new Color(160, 40, 40, 1));
bg.fillRect(640, 0, 640, 720, new Color(40, 60, 160, 1));
var sp = new Sprite(Graphics.viewport); sp.bitmap = bg; sp.srcRect = new Rect(0, 0, 1280, 720); sp.z = 0;
var xhr = new XMLHttpRequest();
xhr.open('GET', MODEL_FILE, false);
xhr.responseType = 'arraybuffer';
xhr.send();
var model = VERSION === 40 ? new gs.Live2DModel_40(xhr.response, 0, 0) : new gs.Live2DModel_21(xhr.response, 0, 0);
var obj = gs.Live2DObject.create({ version: VERSION }, Graphics.viewport);
obj.model = model; obj.x = 0; obj.y = 0; obj.z = 5;
if (!obj.anchor) obj.anchor = { x: 0, y: 0 };
Graphics.viewport.addGraphicObject(obj);
var started = false;
Graphics.onEachFrame(function () {
    if (!started && model.loaded) { started = true; obj.playMotion(MOTION, 0.5); }
    Graphics.update();
});
"""

def main():
    game, settings, out = sys.argv[1], sys.argv[2], sys.argv[3]
    motion = sys.argv[4] if len(sys.argv) > 4 else "Idle_0"
    os.makedirs(os.path.join(out, "data", "lib"), exist_ok=True)
    os.makedirs(os.path.join(out, "resources"), exist_ok=True)
    for rel in ("data/ENGINE.js", "data/lib/glMatrix.js", "data/lib/linq.min.js", "data/lib/jQuery.js", "data/lib/jszip.min.js"):
        shutil.copyfile(os.path.join(game, rel), os.path.join(out, rel))
    for rel in ("data/lib/live2d_21.min.js", "data/lib/Live2DFramework_21.js", "data/lib/live2dcubismcore.min.js", "data/lib/live2dframework.js"):
        open(os.path.join(out, rel), "w").write("throw new Error('replaced by CrySirror');\n")
    with open(os.path.join(out, "index.html"), "w") as f:
        f.write(PAGE)
    root = os.path.dirname(os.path.abspath(settings))
    cubism2 = settings.endswith(".model.json")
    model_file = "resources/fixture.live2d" if cubism2 else "resources/fixture.model3.live2d"
    with zipfile.ZipFile(os.path.join(out, model_file), "w") as z:
        for dirpath, _, files in os.walk(root):
            for name in files:
                full = os.path.join(dirpath, name)
                z.write(full, os.path.relpath(full, root))
        if cubism2:
            doc = json.load(open(settings))
            z.writestr("settings.json", json.dumps(doc))
            z.write(os.path.join(root, doc["model"]), "model.moc")
    with open(os.path.join(out, "data", "SCRIPTS.js"), "w") as f:
        f.write("var MOTION = %s, VERSION = %d, MODEL_FILE = %s;\n" % (json.dumps(motion), 21 if cubism2 else 40, json.dumps(model_file)) + DRIVER)

if __name__ == "__main__":
    main()
