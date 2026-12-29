# EntisGLS

[Engine Wiki](../README.md) · Adapter IDs `entisgls` and `entisgds`

The [Cotopha adapter](../../../crates/crysirror-entisgls/README.md) reads
`Script.csx` in the selected folder or its `System` directory. If neither file
is present, the launcher looks for the same paths inside plain `.noa` files
in the selected folder. Multiple matching images in archives are ambiguous.

Use `crysirror play <folder>`. Detection checks the container signature.
The Shiravune release of *PRIMAL×HEARTS* contains `script.csx`
in `script.noa`. Keep the sibling system archives beside it for input maps
and form resources. This edition supports language selection, the title,
New Game and early dialogue with mouse and keyboard input. MIO streams
use the shared audio decoder. Later routes remain unverified.

## Entis GDS 1

The 1998 two-CD edition of *luv wave* uses the CLW dialect. Keep the original
`luvwave.gde` and `Egld1.exe` beside the merged `graphics/`, `wavs/` and
`streams/` folders. Use lower-case asset paths. The `entisgds` adapter uses
a 640×480 canvas. Select Start 01 or Start 02 with the arrows and Enter,
or click a row. Start 01 runs the initialization section before the story.
Start 02 enters the alternate scenario. Enter, Space and left-click advance
dialogue. Escape or right-click during a pause opens Hide text, Load and
Return to title. DisableExit hides only the last choice. Scroll up during
dialogue to open message history. On the map, Left and Right cycle through
visible locations and Up and Down adjust the camera height. Moving the mouse
works in the same directions. Enter or a left-click confirms.
The plate points to the destination on the projected map. Masked locations
are skipped without renumbering the remaining destinations.

The 16 regular slots and the separate game-clear record live under
`save:/csware/luvwave/lwNNNN.sav`, numbered from zero. CLW saves contain
the flag banks and two history rings. Loading resumes at a section boundary
and clears local flags. The original installation remains read-only.

The adapter reads GDE resources, Shift-JIS text, byte-offset labels, flag
expressions, subroutines and choice lists. It presents event backgrounds,
portraits, map plates and item layers using the shared SVRAC Image-24,
Image-08, Alpha-08 and Alpha-01 decoder. Voice templates address mono
Sound-1 clips, decoded on a worker into the shared PCM voice bus.
The installation supplies the scalar codec guest. The host owns
movie playback, WAV effects and MIDI synthesis. The adapter selects the
SC-88 resource variants, with pause, resume and palette-linked fades. The shared
synthesizer includes a GM bank. Override it with `CRYSIRROR_MIDI_SOUNDFONT`
or the client asset `__midi/GeneralMidi.sf2`.

## Cotopha supported subset

- Object-mode control flow, function calls, local scopes, scalar operations,
  global and tagged data, serialized arrays and UTF-16 string operations.
  String cursors support tokenization, seeking, splitting and quoted strings.
  `String.Calculate` handles scalar arithmetic and global constants.
  `String.Execute` searches globals before shared data. Expressions support
  member and subscript access, scalar and container methods, assignment,
  increment, bitwise operations and short-circuit conditionals. Failed
  expressions leave the original data unchanged.
  Boolean and narrow integer variables preserve their masks on assignment.
- Forward class declarations, instance fields, typed arrays and hashes,
  indexed calls, scoped script throws and a subset of Sakura2 initializers.
- Asset and memory files, atomic writes to client save storage, binary reads, per-file character encodings,
  length, position, seek and end checks.
  `File.SaveThumbnailImage` stages a resized BMP, flushed with the context or on close.
  `File.SaveContext` stores the title, globals, call stack, arguments,
  catch scopes and resume point in an uncompressed EMC record. Arrays,
  hashes, declared structures and path references can share objects.
  Named worker threads can resume with their pending sleeps, events and joins.
  `LoadContextTitle` reads a detached title without resuming the script.
  `LoadContext` validates the replacement before publication, accepting
  both uncompressed and ERISA-N contexts.
- XML keyboard and mouse mappings feed InputFilter queues. Window commands
  support ordering, replacement, timeouts and retrieval. ResourceManager
  loads images, labels, buttons and sliders from nested NOA skins. Page
  offsets are included in named controls' rectangles. Optional controls
  report empty bounds when absent. The `input` command independently gates
  keyboard navigation and slider wheel events. Arrow keys focus
  dialogue toolbar buttons. Enter advances dialogue when the toolbar has
  no focus. Input can also reach scripted mouse
  movement and left/right button callbacks.
- Cooperative script threads, joins and manual events with timeouts.
  Sound resources support loading, play, pause, stop, release, volume
  groups and single cubic stereo volume envelopes via the host mixer.
- Sleep, GetCurrentTime, GetLocalTime, Trace, Exit and Window.MessageBox. The shared UI
  presents dialogs on the current logical canvas.
- The launcher starts with an 800 × 600 fallback. The first open window's
  `CreateDisplay` and `ChangeDisplaySize` requests set the host canvas and
  window size. A centered camera or a top-level form with a matching
  full-page backdrop can supply omitted display dimensions. Pointer
  callbacks and form buttons use the same coordinates as the published scene.
  `GetDisplaySize`, `Refresh`, `UpdateWindow` and `CloseDisplay` act on the
  corresponding logical window.
- Sprite and Resource support LoadImage, AttachImage and Release. ERI images
  retain their signed origins. Lossless keyframes and difference frames
  decode into a strip. Playback supports fixed frames, sequence
  order, timed loops, rewind ranges, stopping and playback queries.
  Child sprites support movement, visibility, transparency, priority changes,
  reparenting and detachment. Camera projection handles fixed-point positions
  and depth. Chained cubic curves support motion, scale, opacity, rotation,
  camera position and roll. SuperSprite supports alpha masks and approximate
  shading on retained images. Points, sizes and rectangles expose integer fields.
- MessageSprite plain text, position, visibility, timed reveal, flush,
  clear, character count, font selection, color, outline and shadow.
  `MoveCursorPos` positions subsequent runs without moving earlier text.
  `GetCursorPos` and `GetMessageRect` use approximate logical cell metrics.
  Shared text layers present each visible sprite. Inline controls adjust
  color, size and reveal speed. Ruby annotations display the base text.
- `Sprite.DrawImage` composites an image frame or the visible children of a
  window onto a writable sprite through the shared layer service. Image
  sources support a source rectangle, scaling, rotation and transparency.
- `MovieSprite` uses the shared video decoder for open, playback, looping,
  stop, close, seeking and queries. Frame queries use the reported timing.

## Known gaps

- GDS 1 support targets the CLW scenario dialect and the original EGLD1
  codec build. The portable menus omit the Windows configuration utility
  and opening scenario files in an external editor. Indirect calls accept
  known CLW exports and a script receiver. Raw host object pointers cannot
  be used as destinations. Some layer transitions approximate the original.
  Chip animation needs the optional numbered BMP frames.
  Missing voice clips, unfinished instructions and missing labels in the
  original scripts are diagnosed. Other GDE programs
  and arbitrary Windows imports are unsupported.

- Other packaging and game-specific launch conventions remain unsupported.
- Native contexts cannot restore live display and media objects, active
  host callbacks, custom worker exception handlers, worker-local references
  or nonempty Sakura2 object heaps. Original game save interchange has not
  been established.
- General pointer operations, arbitrary multiple-inheritance layouts and
  arbitrary Rosetta method calls remain unsupported.
- Form pages support a subset of widgets and input callbacks. Arbitrary camera
  transforms, mixed styles within one text run, per-glyph fades and variable
  frame timing remain open. DrawImage supports normal blending. Video depends
  on the host codecs and does not implement native player selection.
- The host uses a logical canvas. Separate native windows and physical
  display-mode changes are outside this adapter.
