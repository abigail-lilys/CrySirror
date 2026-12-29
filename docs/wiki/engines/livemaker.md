# LiveMaker

[Engine Wiki](../README.md) · Adapter ID: `livemaker`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| [102 Processing](https://vndb.org/v28691) | Ending | Version 1.02 reached the staff roll and returned to the title. |
| [Shigatsu Youka](https://vndb.org/v27916) | Save / load | Restarting from the saved slot resumed the story chart. |

<!-- vndb:begin -->

## Unverified games (1,446)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · LiveMaker

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

| Browse by title | Games |
| --- | ---: |
| [------ – Hakuyou Matsuri -Taiiku](../games/livemaker/01.md) | 400 |
| [Hallo! Happy Merry Cri☆ – MiniLuchi-chan Ikusei Ni](../games/livemaker/02.md) | 400 |
| [Minna no Dorei – Special! Takeout -Bangai](../games/livemaker/03.md) | 400 |
| [Special! Takeout -Comple – Zurou no Sumika](../games/livemaker/04.md) | 246 |

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-livemaker/README.md)
- [Technical reference](../../native-api/livemaker.md)
- [Implementation](../../../crates/crysirror-livemaker/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/livemaker.rs)

## Known gaps

Coverage: all 64 command types, all 171 functions and all 51 system
variables have handlers; all component types are created and drawn.

| # | Item | Evidence / current behaviour | Retire when |
| --- | --- | --- | --- |
| 1 | Game slot format | `save.dat` (VF archive version 102, writer 0x19F770, rewritten through `save.dat.$$$`) is read and written by `native_save` with the shared `livemaker` archive writer; `STATUSSAVEDATA` (version 103: variables, read marks, pending mark, `@CGDither`, persistent tables; 0x1965CC/0x110DD0) is native and re-encodes the pylivemaker sample byte for byte. Game slots use CrySirror's own binary format by owner decision (2026-12-10): `slotNNNNN.sav` = `CSLMSAV2` + bincode 1.3 of the VM state (`crysirror-livemaker-save-2`); native `GAMESAVEDATA%d` slots (version 202, writer 0x196824 / reader 0x196AC8) are neither imported nor exported, so slots made by the original runtime do not load and CrySirror slots do not load in it | — (owner decision; reopen only if native slot interchange is requested) |
| 3 | Flip wipe details | every wipe follows its decoded draw routine: static rules (Blind, Curtain, Dither, Clockhand, Fan, WFan, Circle, BlockCoil, BlockRandom), per-frame masks (Grid 0x166E04, Spot 0x168578, Shadow 0x168F6C, ShadowWhite/Black 0x1693C0/0x169AC0, with the source tiled at 1:1), layer programs (Ripple 0x16AB4C, TwistH/V 0x16C008/0x16C424), scene images captured when the wipe starts (Crack 0x16CC88; BlurWhite/Black 0x16BDD8 with the clipped box `Blur` 0x6911C) and piece geometry for the rest. Inferred, not traced: stretch-draw sampling (nearest; Twist, Mosaic cell sampling), the alpha-draw weight (alpha/255; Blur, Fade), the source gray conversion (RGB mean) and the Crack +12 mask flag (unset). Differences: f32 trigonometry in the programs at rounding boundaries; one undrawn TwistV line when span − c is odd is black, not the previous frame; Crack/Blur (Flip and LiveCinema tracks) show the outgoing screen for the frames until the capture arrives, and a cinema nested in a particle has no captures (outgoing screen); programs run on the wgpu presenter only | the stretch/alpha draw methods (0xB8/0x98) and the 8-bit source blit are traced |
| 4 | Generated orders | TLiveFire noise and particle randomness use the VM generator, not the RTL `Random` sequence | not required for behaviour; recorded for exact replays |
| 5 | Message layout details | colour, ruby, font override, inline images, `<DIV>` alignment, indent/undent and the native per-glyph speed (0x15E958) are applied; kinsoku is not (no native evidence located); the unnamed TDecorate fields (+12, +16, +20, +24, +32, +40, +44; −1/defaults in the corpus) are not applied; font overrides use the configured font (original fonts are not distributed) | the glyph builder (TWdReal methods 0x15D0CC..) is decoded |
| 6 | Synthetic styles | italic is a synthetic oblique (shared `PositionedGlyphStyle.italic`, tan 12°), not a designed italic face | — |
| 7 | Image geometry | box positions follow 0x17451C/0x1747CC for every control (parent box + LEFT, z·LEFT/256 with POSZOOMED, − zoomed OFFSET, flipped as WIDTH − 1 − z·OFFSET/256, + PLUS; the parent-picture grid case with POSZOOMED under a pictured parent of equal integer zoom; tiles 0x12EC10); hit tests use that box (bounds rect 0x1729B0), ToScreen/ToClient add/subtract it (0x17620C/0x17623C); images draw from the 0x12AB9C anchor (Round(LEFT·zoom) with POSZOOMED). Not applied: the matching width rule of 0x12A248/0x12A4F8, whose condition compares the parent's integer ZOOMX (zoom·256) with the image's own float zoom, so ordinary zooms never reach it; rotated pictures (native: rotated-buffer bounds +144/+148, not traced) keep an inferred test that turns the pointer back about the anchor | the rotated-buffer bounds are traced |
| 8 | Window menu placement | the menu bar (終了 with the Yes/No exit prompt, 画面切替 toggling full screen; 0x1BDBB8/0x1C0674/0x1C061C) is the shared retained menu inside the canvas, shown while the pointer is at the top edge in both window modes (native: a window menu bar outside the client area when windowed) | — (host mapping) |
| 9 | Platforms | only macOS desktop is run; Windows/Linux compile untested here; iOS/Android/browser/console hosts are not connected | each host runs a scripted boot |
| 10 | `tools/native_api_inventory.py` has no `livemaker` profile | docs/native-api/livemaker.md is maintained by hand | the generator gains a profile |
