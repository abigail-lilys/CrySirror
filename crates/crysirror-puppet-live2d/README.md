# crysirror-puppet-live2d

Live2D Cubism models as CrySirror puppets: the model files are
parsed and evaluated here, no vendor core or framework is loaded. A model is
a [`crysirror_puppet::PuppetSource`](../crysirror-puppet/src/source.rs)
whose `PuppetFrame`s the shared renderer draws, the same interface the
E-mote bridge (`crysirror-puppet-eluna`) implements. Live2D and E-mote are
different products (Live2D Inc. `.moc`/`.moc3`, M2 `.psb`).

Mode: **adopt** (ADR 0102). The crate holds the reusable puppet runtime;
engines keep only their own glue (Visual Novel Maker: `crysirror-vnm`'s
`live2d.rs` and `shim/live2d.js`).

## Sources

Reverse-implemented from the runtimes Visual Novel Maker ships and, for
moc3 4.02/5.00/5.3, from the Cubism SDK for Web's cores (the original
programs' behaviour; no official specification exists):

| Part | Original | Module |
| --- | --- | --- |
| moc3 reading | Cubism Core 4.0.0 (`live2dcubismcore.min.js`, wasm2js), `csmReviveMocInPlace`; cross-checked with the OpenL2D MOC3 description 2.1b | `moc3.rs` |
| moc3 evaluation | Cubism Core 4.0.0 `csmUpdateModel` and its table functions (keyform blends, warp/rotation transforms and hierarchy, glue, render orders) | `cubism4.rs` |
| moc3 4.02/5.00 additions | Cubism Core 5.1.0 (`live2dcubismcore.min.js` served with the Cubism SDK for Web, wasm2js): keyform colours and their hierarchy, blend shape bindings, constraints and their keyforms on parts, warps, rotations, art meshes and glue | `moc3.rs`, `cubism4.rs` |
| moc3 5.3 (version 6) additions | Cubism Core 6.0.1 (SDK for Web 5-r.5, wasm2js): the 0x7c0 header and its 15 new table entries, part offscreens (owner, flags, packed blend mode, masks; opacity and colours per owner keyform, blend shapes), packed drawable blend modes, render orders over drawables and offscreens, part opacity stopping at offscreen owners | `moc3.rs`, `cubism4.rs` |
| Cubism 5.3 drawing | SDK for Web 5-r.5 framework renderer (Live2D Open Software License): `drawObjectLoop`, `addOffscreen`, `submitDrawToParentOffscreen`, the blend shader sets and `fragshadersrc{color,alpha}blend.frag` | `frame.rs`; `crysirror-puppet`'s `cubism_blend.rs` |
| Cubism 4 framework | Cubism Web Framework build in `live2dframework.js` (2019, Live2D Open Software License): `CubismModel`, motions/expressions/queue, physics, pose, eye blink, breath, target point, `model3.json` | `framework.rs`, `motion.rs`, `physics.rs`, `effects.rs`, `user_model.rs` |
| `.moc` reading and evaluation | Cubism 2.1 core `live2d.min.js` 2.1.00_1 (object reader, pivots, `aG` blends, `transformPoints_sdk2`, rotation probing, mesh update/draw) | `moc2.rs`, `cubism2.rs` |
| Cubism 2 runtime | the 2.1 core's `AMotion`, `MotionQueueManager`, `Live2DMotion` (`.mtn`), `PhysicsHair` and `Live2DFramework_21.js` (`L2DExpressionMotion`, `L2DEyeBlink`, `L2DPose`, `L2DPhysics`) | `framework2.rs`, `user_model2.rs` |
| Drawing | the WebGL renderers of both runtimes (order, opacity, blend, masks, culling, texture orientation) | `frame.rs` |

Physics solvers (Cubism 4 strands, Cubism 2 `PhysicsHair`) live in the shared
[`crysirror-puppet-physics`](../crysirror-puppet-physics/README.md) crate;
`physics.rs` and `framework2.rs` adapt them to the models.

Each module's header states the original's rules it keeps, including its
quirks (listed under Known gaps).

## Contracts

- `moc3::Moc3::parse` reads versions 1–6 (3.00–5.3, Core 6.0.1's latest)
  with every section bounds- and cross-reference-checked, and
  `cubism4::Model` evaluates all of them, blend shapes, keyform colours and
  5.3 offscreens included (`Model::offscreens`, `Drawable::blend`, packed
  as the core reports them; before 5.3 the blend comes from the flags). `moc2::Moc2::parse`
  reads formats up to 11 (2.1) with its 0x8888 trailer.
- Evaluation follows the cores' arithmetic: Cubism 4 in f32 in the core's
  operation order, Cubism 2 in doubles with f32/i16 stores where the core
  uses typed arrays.
- `user_model::UserModel` (model3.json) and `user_model2::UserModel2`
  (model.json / Visual Novel Maker's settings.json) load a model with its
  motions (`<group>_<index>`), expressions, physics and pose;
  `puppet::Live2dPuppet` and `user_model2::Live2dPuppet2` are the
  `PuppetSource`s (overrides tween over their duration and hold until
  released; only stopping all motions is supported).
- `frame::frame` / `frame2` give a model on its canvas;
  `frame_mapped` / `frame2_mapped` take a mapping and the triangle filters
  of a host's transform (GL culling in window space; masks through their
  own matrix).
- Frames are premultiplied in stored channels (`stored_rgb`) with
  continuous mask coverage; 4.02+ multiply and screen colours are vertex
  colours (`FramePart::colors`, `FramePart::screen`).
- 5.3 offscreens are `PuppetFrame::layers`, each composited by a part over
  the whole target at the offscreen's opacity, multiply colour, blend and
  masks; the 5.3 colour/alpha blends other than normal/over and the two
  compatible modes are `PartBlend::Cubism`.

## Validation tools

- `examples/moc3_dump.rs`, `moc2_dump.rs`, `fw2_dump.rs`: evaluations as
  JSON, for comparison with the original runtimes run locally (not part of
  the repository).
- `crysirror-wgpu/examples/live2d_trace.rs`: a model through the desktop
  renderer to PNG (optionally with held parameter values).
- `crates/crysirror-vnm/tools/vnm_live2d.py`: a Visual Novel Maker page
  driving a model through ENGINE.js.
- Sample models (Live2D Free Material License) stay in
  `local/reference`; tests needing them are ignored.

Tests: `cargo test --release -p crysirror-puppet-live2d` (plus
`-- --ignored` with the local samples).

## Platforms

| Platform | Status |
| --- | --- |
| macOS desktop (wgpu/Metal) | Rendered and evaluated |
| Windows, Linux, mobile, browser | Not run |
| PS Vita, Switch | Not run (the crate has no GPU or platform code; the console renderers' puppet path is untested with it) |

## Known gaps

| # | Item | Current behaviour | Done when |
| --- | --- | --- | --- |
| 1 | Inference: 5.3 offscreen blend shapes | evaluated from Core 6.0.1's code (opacity clamped, then multiply and screen colours, as glue blend shapes); no sample model has one (Ren's count is 0) | a model with offscreen blend shapes is compared with the core |
| 1b | Inference: offscreen composite precision | a layer resolves to straight alpha in the premultiplied target's format (half float where renderable) and is resampled at its own pixels; the framework composites its premultiplied RGBA8 offscreen directly | compared per pixel with the framework |
| 1a | Kept: 5.3 blend-shader screen | parts with a 5.3 shader blend screen their colour as the framework's blend shader does, without scaling the screen colour by the texel alpha (straight `rgb + s/a − rgb·s`); other parts use the normal shader's `rgb + s − rgb·s` | — |
| 2 | Random eye blink | the blink interval uses a seeded xorshift instead of the browser's `Math.random` (not reproducible) | — |
| 3 | Inference: culling under mirroring | `frame`/`frame2` cull for an unmirrored presentation; hosts pass their own filters (`frame_mapped`) | — |
| 4 | Inference: Cubism 2 blend alpha | the 2.1 core's additive and multiplicative modes keep destination alpha (ZERO, ONE); frames use the shared `Add`/`Multiply` blends | checked against the renderer's alpha handling |
| 5 | Inference: trigonometry | Cubism 4 rotation uses the host's f32 `sin`/`cos`/`atan2` (the core links musl's); positions agree with the cores within 1.6e-5 units on the samples | — |
| 6 | Kept: Cubism 4.0 framework physics | X/Y outputs scale by a translation scale the 2019 framework never sets (0); inputs normalise around the middle of the range and use the first input's `Reflect`; vectors rotate in place | — |
| 7 | Kept: Cubism 4.0 framework motions | `PartOpacity` curves write the parameter with that id; curve runs end at the first curve of another target type | — |
| 8 | Kept: Cubism 2 quirks | five or more moving parameters make mesh points NaN (the mesh is not drawn); the rotation probe's fallback direction keeps its sign; total scale is scale X only; `$` lines of `.mtn` files swallow following lines up to an empty line; the saved parameters start as 32 zeros | — |
| 9 | Not implemented | motion sounds, hit areas, user data callbacks, `.mtn` values the core cannot read (logged; the original never returns) | a host needs them |
| 10 | Platforms | macOS desktop only | each host renders a model |
| 11 | Texture sampling | textures are sampled at level 0 with straight-alpha bilinear filtering; the framework premultiplies textures at upload and mipmaps them, so minified models here show aliased edges and dark fringes along transparent texels (all moc3 versions; Mao and Ren at 1280×720 against the SDK 5-r.5 demo) | frames can ask for premultiplied, mipmapped texture sampling |
