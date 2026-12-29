# CrySirror YU-RIS / ERIS adapter

Mode: **adopt**. This is a CrySirror source adapter, not a copy or loader of
Firstia's original executable. The loose profiles read unprotected ERIS
authoring directories. The β4 profile has stock witnesses for β4.5,
β4.7 and β4.8; the separate ERIS 0.92 profile is selected by the β3
stock bootstrap. The normal player looks for `system/ysconfig.txt`,
the configured loose project root, the shipped ERIS-directed
`script/system_start.yst` bootstrap, the corresponding title design,
and `.txt` scenarios under `script/UserScript/`. CP932 decoding is strict.

The adapter maintains the script counter, branch targets, title state and
wait policy. CrySirror owns scoped file access, image decode, layer effects,
text, input delivery, audio preparation/mixing, windowing and save storage.
No proprietary assets or third-party executable are included or required
by this adapter.

The `yuris-yst` adapter also runs compiled `ysbin` projects from loose
files or YPF packages. It lowers YSTB instructions to the same YST runtime.
The 0.220 trial of *Kaketa Tsuki wa Modoranai* reaches dialogue, the
four-way selection and the save menu. The 0.238 release of *Inakoi! Fan
Disc* reaches the title, story selection and opening dialogue through the
regular player. The 0.225 profile is experimental.
Only constructed inputs have exercised its long labels and window queries.
See the [compiled script contract](../../docs/native-api/yuris.md#compiled-ysbin-projects).

The `yuris-ys119` adapter runs the 2003 generation (`pac/*.ypf` version
118 with `ysbin/yst.dat` script version 119), whose fixed command set and
built-in menus predate the `ybn` layout. Its VM keeps the original program
counter, IF/GOSUB stacks, text queue, kidoku and backlog ring, the engine's
native screens (title, side menu, options, choices, save/load, backlog and
the extras screens) and byte-compatible `save/NNN.dat`, `save/pk.dat`,
`save/save000.dat` and `yu-ris.dat` files. Layers, masks, rules, glyphs,
image edits, audio, movies and storage are CrySirror's
([contract](../../docs/native-api/yuris.md#script-version-119-2003-sydxmmexe),
evidence).

```sh
./target/release/crysirror play '/path/to/system-folder' --detect-only
./target/release/crysirror play '/path/to/system-folder'
```

Keyboard: Enter/Space to activate, arrows to move within the supported title
and choice lists. Clickable regions follow the loose title design and
selection positions. F5/F9 are **CrySirror** desktop quick-save/load at a
stable input wait, not the original game's save UI or slot format.
Snapshots retain a bounded logical scenario/design bundle and validate its
content fingerprint and state before publication; the restricted restore
host does not reopen source files. Audio uses CrySirror's snapshot policy.

## Scope

- β4 witnesses: stock logo, title and Start, textual selection branches,
  visible dialogue, loose BGM and SE, and focused continuation.
- β3 witness: original title layout and BGM, initial introduction choice
  with its fresh-profile visibility masks, return to title, and entry to
  the selected original dialogue. Raw non-ERIS YST, mini-game execution,
  old alternate title pages and arbitrary ERIS scripts remain unsupported.
- β4 sound directories are read from literal supported folder slots;
  distinct BGM/SE banks submit scoped CrySirror channels. Voice banks,
  track tables, native end waits and exact audio fades remain unverified.
- The stock title's load, settings, galleries, replay and web actions are
  displayed using their assets but explicitly reject execution.
- Original title-loading/initialization and arbitrary YST/ERIS library
  execution do not follow merely from the loose-source entry. Unknown
  scenario operations stop at the source filename and line.
- Custom layouts, speaker boxes, text styling/reveal, backlog, native
  saves, richer sprite/audio effects, movie and E-mote are not equivalent.
- Title-specific YPF name-length tables are recovered from the archive
  index. Earlier retail and trial samples cover versions 119, 220 and
  238. Other releases need a compatible table. A YPF appended to an
  executable is read as data; no Windows executable is launched.

| Target | Verification |
| --- | --- |
| macOS arm64 | See the release matrix. |
| Windows, Linux | No exercised run yet. |
| Web, iOS, Android, Switch, PS Vita | No exercised integration; the source worker needs a platform-specific task admission decision. |

[Native source contracts and gaps](../../docs/native-api/yuris.md)
