# crysirror-richtext

Shared rich text capability: registered fonts and fallback collections over
the engine font library, single-line and paragraph layout, the rich text tag
language (styles, ruby, links, graphics, reveal timing), vertical writing,
glyph rasterisation into ARGB canvases or shared vector scenes, glyph
atlases, and the TextRender escape notation with its accumulate/done flow.

Mode: **`adopt`** capability. Engines call it through thin adapters; the
first is krkr's `krkr_richtext.dll`
([`richtext_plugin.rs`](../crysirror-krkr/src/richtext_plugin.rs)). Nothing
here depends on a VM, window, GPU or audio device.

Written for CrySirror; wamsoft/richtext f5264691, wamsoft/krkr_richtext
fea1dbd6 and wamsoft/minikin 1b608f3 are the behaviour references.

## Contracts

- Faces are font-library aliases. `Fonts` never reads font files; callers
  register published faces (`register`, `register_variable`).
- Pixels are straight-alpha `0xAARRGGBB`, composited source-over as the
  original renderer does; fake bold strokes at size/24, fake italic skews
  by -0.25.
- Timing follows the original: without a `<start>` tag every character
  appears at once.

## Known gaps

Colour bitmap and COLR glyphs, locale-specific fallback scoring and line
breaking, email/URL break penalties, shaping across run boundaries, PDF
output and the multi-column block flow are not ported.
