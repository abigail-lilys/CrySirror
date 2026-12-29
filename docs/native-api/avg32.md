# AVG32 developer reference

[All engines](README.md)

Mode: `adopt`.

## ABI and host contract

AVG32 scenarios use byte commands and command-specific subcommands, not the
RealLive module ABI. Native values, flags, strings, Seen transitions and return
stack live in `vm/scenario.rs`. The decoder's boolean result controls whether
the current interpreter pass yields; `self.cmd` retains an unfinished command.
Some unrecognized subcommands warn and continue: those branches are shown as
partial rather than original no-ops.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| Scenario control, flags and native windows | `vm/scenario.rs`, `vm/meswin.rs` | Native command/subcommand and wait state. |
| PDT buffers and graphics operations | `crysirror_image::avg32` / PDT decoder | Shared CPU raster resources; presented dynamic surface becomes an engine Layer. |
| Text, choices, menus and backlog | Engine GlyphRun / solid Layers | Native message grid, reveal and selection policy. |
| `0x66` work-buffer text | Glyph-image job and PDT coverage blending | Coverage completes before scenario continuation. |
| Sound and movies | Shared Audio; Cinepak AVI and MPEG through shared Video | Playback follows engine clock and native waits. |
| Files and `SAVE.INI` | Scoped Storage and original slot layout | Framework snapshots are unsupported. |

Graphics composition here uses shared CPU PDT raster operations. It is not a
claim of native GPU composition. Original external bitmap glyphs remain image
resources. Project font metrics differ from native GDI; buffer-0 glyph damage
and copy timing have their recorded limitations. AVI video outside Cinepak
fails; compressed AVI audio is not decoded by this path.

Source/provenance: [AVG32 implementation](../../crates/crysirror-avg32/src/vm/),
[scenario executor](../../crates/crysirror-avg32/src/vm/scenario.rs).
See the 1613 behavior tests and original script replay
for the scoped native comparison. The tables below also include other profiles and internal branches.

<!-- BEGIN GENERATED DISPATCH TABLES -->

## Opcode and API implementation tables

`Handled` means an executable source branch exists. It is not a claim that every argument/subselector or a complete game has been audited. Explicit gaps are shown per row.

| Status | Entries |
| --- | ---: |
| Handled | 317 |
| Partial | 11 |
| Unsupported | 1 |

These tables cover the checked-in catalogues and explicit dispatch branches. An engine-wide upstream denominator is not inferred from these rows.

## Scenario opcodes

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Click wait | Handled | — | [scenario.rs:765](../../crates/crysirror-avg32/src/vm/scenario.rs#L765) |
| `0x02` | Insert message line break | Handled | — | [scenario.rs:766](../../crates/crysirror-avg32/src/vm/scenario.rs#L766) |
| `0x03` | Click wait | Handled | — | [scenario.rs:773](../../crates/crysirror-avg32/src/vm/scenario.rs#L773) |
| `0x04` | Text window | Handled | — | [scenario.rs:774](../../crates/crysirror-avg32/src/vm/scenario.rs#L774) |
| `0x05` | Set message font size | Partial | Unknown subselectors warn and continue | [scenario.rs:775](../../crates/crysirror-avg32/src/vm/scenario.rs#L775) |
| `0x06` | Read and discard a compact value | Handled | — | [scenario.rs:785](../../crates/crysirror-avg32/src/vm/scenario.rs#L785) |
| `0x08` | Sample keyboard state after an input pump | Handled | — | [scenario.rs:805](../../crates/crysirror-avg32/src/vm/scenario.rs#L805) |
| `0x0B` | Graphics load | Handled | — | [scenario.rs:806](../../crates/crysirror-avg32/src/vm/scenario.rs#L806) |
| `0x0C` | Animation | Handled | — | [scenario.rs:807](../../crates/crysirror-avg32/src/vm/scenario.rs#L807) |
| `0x0E` | Sound | Handled | — | [scenario.rs:808](../../crates/crysirror-avg32/src/vm/scenario.rs#L808) |
| `0x10` | Value text | Handled | — | [scenario.rs:809](../../crates/crysirror-avg32/src/vm/scenario.rs#L809) |
| `0x13` | Fade | Handled | — | [scenario.rs:810](../../crates/crysirror-avg32/src/vm/scenario.rs#L810) |
| `0x15` | Branch when condition is false | Handled | — | [scenario.rs:811](../../crates/crysirror-avg32/src/vm/scenario.rs#L811) |
| `0x16` | Call or transfer to another Seen scenario | Handled | — | [scenario.rs:820](../../crates/crysirror-avg32/src/vm/scenario.rs#L820) |
| `0x17` | Start/wait for screen shake | Handled | — | [scenario.rs:844](../../crates/crysirror-avg32/src/vm/scenario.rs#L844) |
| `0x18` | Set font colour | Handled | — | [scenario.rs:859](../../crates/crysirror-avg32/src/vm/scenario.rs#L859) |
| `0x19` | Wait | Handled | — | [scenario.rs:867](../../crates/crysirror-avg32/src/vm/scenario.rs#L867) |
| `0x1A` | Toggle secondary message window | Handled | — | [scenario.rs:794](../../crates/crysirror-avg32/src/vm/scenario.rs#L794) |
| `0x1B` | Call local subroutine | Handled | — | [scenario.rs:868](../../crates/crysirror-avg32/src/vm/scenario.rs#L868) |
| `0x1C` | Jump | Handled | — | [scenario.rs:877](../../crates/crysirror-avg32/src/vm/scenario.rs#L877) |
| `0x1D` | Call selected jump-table entry | Handled | — | [scenario.rs:883](../../crates/crysirror-avg32/src/vm/scenario.rs#L883) |
| `0x1E` | Jump to selected jump-table entry | Handled | — | [scenario.rs:883](../../crates/crysirror-avg32/src/vm/scenario.rs#L883) |
| `0x20` | Return or change call stack | Partial | Unknown subselectors warn and continue | [scenario.rs:905](../../crates/crysirror-avg32/src/vm/scenario.rs#L905) |
| `0x22` | Resume decoding (AVG3216M VA 426BA5) | Handled | — | [scenario.rs:790](../../crates/crysirror-avg32/src/vm/scenario.rs#L790) |
| `0x23` | Resume decoding (AVG3216M VA 426BA5) | Handled | — | [scenario.rs:790](../../crates/crysirror-avg32/src/vm/scenario.rs#L790) |
| `0x24` | Resume decoding (AVG3216M VA 426BA5) | Handled | — | [scenario.rs:790](../../crates/crysirror-avg32/src/vm/scenario.rs#L790) |
| `0x25` | Resume decoding (AVG3216M VA 426BA5) | Handled | — | [scenario.rs:790](../../crates/crysirror-avg32/src/vm/scenario.rs#L790) |
| `0x26` | Resume decoding (AVG3216M VA 426BA5) | Handled | — | [scenario.rs:790](../../crates/crysirror-avg32/src/vm/scenario.rs#L790) |
| `0x27` | Resume decoding (AVG3216M VA 426BA5) | Handled | — | [scenario.rs:790](../../crates/crysirror-avg32/src/vm/scenario.rs#L790) |
| `0x28` | Resume decoding (AVG3216M VA 426BA5) | Handled | — | [scenario.rs:790](../../crates/crysirror-avg32/src/vm/scenario.rs#L790) |
| `0x29` | Resume decoding (AVG3216M VA 426BA5) | Handled | — | [scenario.rs:790](../../crates/crysirror-avg32/src/vm/scenario.rs#L790) |
| `0x2C` | Menu command | Handled | — | [scenario.rs:943](../../crates/crysirror-avg32/src/vm/scenario.rs#L943) |
| `0x2D` | Menu command | Handled | — | [scenario.rs:943](../../crates/crysirror-avg32/src/vm/scenario.rs#L943) |
| `0x2E` | Menu command | Handled | — | [scenario.rs:943](../../crates/crysirror-avg32/src/vm/scenario.rs#L943) |
| `0x2F` | Menu command | Handled | — | [scenario.rs:943](../../crates/crysirror-avg32/src/vm/scenario.rs#L943) |
| `0x30` | Menu command | Handled | — | [scenario.rs:943](../../crates/crysirror-avg32/src/vm/scenario.rs#L943) |
| `0x31` | Menu command | Handled | — | [scenario.rs:943](../../crates/crysirror-avg32/src/vm/scenario.rs#L943) |
| `0x37` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x39` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x3B` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x3C` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x3D` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x3E` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x3F` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x40` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x41` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x42` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x43` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x49` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x4A` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x4B` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x4C` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x4D` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x4E` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x4F` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x50` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x51` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x56` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x57` | Variable | Handled | — | [scenario.rs:948](../../crates/crysirror-avg32/src/vm/scenario.rs#L948) |
| `0x58` | Present choices | Handled | — | [scenario.rs:953](../../crates/crysirror-avg32/src/vm/scenario.rs#L953) |
| `0x59` | String operations | Handled | — | [scenario.rs:954](../../crates/crysirror-avg32/src/vm/scenario.rs#L954) |
| `0x5B` | Write variable/flag sequence | Handled | — | [scenario.rs:959](../../crates/crysirror-avg32/src/vm/scenario.rs#L959) |
| `0x5C` | Fill variable/flag range | Handled | — | [scenario.rs:975](../../crates/crysirror-avg32/src/vm/scenario.rs#L975) |
| `0x5D` | Copy variable/flag range | Handled | — | [scenario.rs:990](../../crates/crysirror-avg32/src/vm/scenario.rs#L990) |
| `0x5E` | Query date/time or current Seen | Handled | — | [scenario.rs:1007](../../crates/crysirror-avg32/src/vm/scenario.rs#L1007) |
| `0x5F` | Add to variable ranges | Handled | — | [scenario.rs:1019](../../crates/crysirror-avg32/src/vm/scenario.rs#L1019) |
| `0x60` | System command dispatcher | Handled | — | [scenario.rs:1024](../../crates/crysirror-avg32/src/vm/scenario.rs#L1024) |
| `0x61` | Name-entry control | Handled | — | [scenario.rs:1025](../../crates/crysirror-avg32/src/vm/scenario.rs#L1025) |
| `0x63` | Copy graphics regions | Partial | Unknown subselectors warn and continue | [scenario.rs:1026](../../crates/crysirror-avg32/src/vm/scenario.rs#L1026) |
| `0x64` | Graphics | Handled | — | [scenario.rs:1055](../../crates/crysirror-avg32/src/vm/scenario.rs#L1055) |
| `0x65` | Draw a tile grid selected by values or bits | Handled | — | [scenario.rs:799](../../crates/crysirror-avg32/src/vm/scenario.rs#L799) |
| `0x66` | Write graphics pixel | Handled | — | [scenario.rs:1056](../../crates/crysirror-avg32/src/vm/scenario.rs#L1056) |
| `0x67` | Graphics | Handled | — | [scenario.rs:1055](../../crates/crysirror-avg32/src/vm/scenario.rs#L1055) |
| `0x68` | Graphics | Handled | — | [scenario.rs:1055](../../crates/crysirror-avg32/src/vm/scenario.rs#L1055) |
| `0x69` | Graphics | Handled | — | [scenario.rs:1055](../../crates/crysirror-avg32/src/vm/scenario.rs#L1055) |
| `0x6A` | Graphics | Handled | — | [scenario.rs:1055](../../crates/crysirror-avg32/src/vm/scenario.rs#L1055) |
| `0x6C` | Area control | Handled | — | [scenario.rs:1066](../../crates/crysirror-avg32/src/vm/scenario.rs#L1066) |
| `0x6D` | Mouse control | Handled | — | [scenario.rs:1067](../../crates/crysirror-avg32/src/vm/scenario.rs#L1067) |
| `0x6E` | Cg mode | Handled | — | [scenario.rs:1068](../../crates/crysirror-avg32/src/vm/scenario.rs#L1068) |
| `0x6F` | Update cmd | Handled | — | [scenario.rs:1069](../../crates/crysirror-avg32/src/vm/scenario.rs#L1069) |
| `0x70` | Window config | Handled | — | [scenario.rs:1076](../../crates/crysirror-avg32/src/vm/scenario.rs#L1076) |
| `0x72` | Window position | Handled | — | [scenario.rs:1077](../../crates/crysirror-avg32/src/vm/scenario.rs#L1077) |
| `0x73` | System values | Handled | — | [scenario.rs:1078](../../crates/crysirror-avg32/src/vm/scenario.rs#L1078) |
| `0x74` | Update cmd | Partial | Unknown subselectors warn and continue | [scenario.rs:1079](../../crates/crysirror-avg32/src/vm/scenario.rs#L1079) |
| `0x75` | Update cmd | Partial | Unknown subselectors warn and continue | [scenario.rs:1104](../../crates/crysirror-avg32/src/vm/scenario.rs#L1104) |
| `0x76` | Update cmd | Partial | Unknown subselectors warn and continue | [scenario.rs:1117](../../crates/crysirror-avg32/src/vm/scenario.rs#L1117) |
| `0x7F` | Update cmd | Handled | — | [scenario.rs:1132](../../crates/crysirror-avg32/src/vm/scenario.rs#L1132) |
| `0xFE` | Text packet | Handled | — | [scenario.rs:1137](../../crates/crysirror-avg32/src/vm/scenario.rs#L1137) |
| `0xFF` | Text packet | Handled | — | [scenario.rs:1137](../../crates/crysirror-avg32/src/vm/scenario.rs#L1137) |

## Subcommands / animation / subcommand

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x10` | Name | Handled | — | [scenario.rs:1404](../../crates/crysirror-avg32/src/vm/scenario.rs#L1404) |
| `0x11` | Name | Handled | — | [scenario.rs:1422](../../crates/crysirror-avg32/src/vm/scenario.rs#L1422) |
| `0x12` | Name | Handled | — | [scenario.rs:1422](../../crates/crysirror-avg32/src/vm/scenario.rs#L1422) |
| `0x13` | Name | Handled | — | [scenario.rs:1404](../../crates/crysirror-avg32/src/vm/scenario.rs#L1404) |
| `0x16` | Name | Handled | — | [scenario.rs:1404](../../crates/crysirror-avg32/src/vm/scenario.rs#L1404) |
| `0x17` | Name | Handled | — | [scenario.rs:1422](../../crates/crysirror-avg32/src/vm/scenario.rs#L1422) |
| `0x18` | Name | Handled | — | [scenario.rs:1422](../../crates/crysirror-avg32/src/vm/scenario.rs#L1422) |
| `0x19` | Name | Handled | — | [scenario.rs:1404](../../crates/crysirror-avg32/src/vm/scenario.rs#L1404) |
| `0x1A` | Name | Handled | — | [scenario.rs:1422](../../crates/crysirror-avg32/src/vm/scenario.rs#L1422) |
| `0x20` | Name | Handled | — | [scenario.rs:1422](../../crates/crysirror-avg32/src/vm/scenario.rs#L1422) |
| `0x21` | Execute animation branch | Handled | — | [scenario.rs:1403](../../crates/crysirror-avg32/src/vm/scenario.rs#L1403) |
| `0x24` | Name | Handled | — | [scenario.rs:1422](../../crates/crysirror-avg32/src/vm/scenario.rs#L1422) |
| `0x25` | Execute animation branch | Handled | — | [scenario.rs:1403](../../crates/crysirror-avg32/src/vm/scenario.rs#L1403) |
| `0x30` | Name | Handled | — | [scenario.rs:1422](../../crates/crysirror-avg32/src/vm/scenario.rs#L1422) |

## Subcommands / area_control / self.byte()

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Control flow (area_control) | Handled | — | [scenario.rs:3029](../../crates/crysirror-avg32/src/vm/scenario.rs#L3029) |
| `0x02` | Control flow (area_control) | Handled | — | [scenario.rs:3032](../../crates/crysirror-avg32/src/vm/scenario.rs#L3032) |
| `0x03` | Control flow (area_control) | Handled | — | [scenario.rs:3055](../../crates/crysirror-avg32/src/vm/scenario.rs#L3055) |
| `0x04` | Control flow (area_control) | Handled | — | [scenario.rs:3060](../../crates/crysirror-avg32/src/vm/scenario.rs#L3060) |
| `0x05` | Control flow (area_control) | Handled | — | [scenario.rs:3060](../../crates/crysirror-avg32/src/vm/scenario.rs#L3060) |
| `0x10` | Control flow (area_control) | Handled | — | [scenario.rs:3075](../../crates/crysirror-avg32/src/vm/scenario.rs#L3075) |
| `0x11` | Control flow (area_control) | Handled | — | [scenario.rs:3084](../../crates/crysirror-avg32/src/vm/scenario.rs#L3084) |
| `0x15` | Control flow (area_control) | Handled | — | [scenario.rs:3093](../../crates/crysirror-avg32/src/vm/scenario.rs#L3093) |
| `0x20` | Control flow (area_control) | Handled | — | [scenario.rs:3099](../../crates/crysirror-avg32/src/vm/scenario.rs#L3099) |

## Subcommands / cg_mode / self.byte()

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Execute cg mode branch | Handled | — | [scenario.rs:3157](../../crates/crysirror-avg32/src/vm/scenario.rs#L3157) |
| `0x02` | Execute cg mode branch | Handled | — | [scenario.rs:3161](../../crates/crysirror-avg32/src/vm/scenario.rs#L3161) |
| `0x03` | Execute cg mode branch | Handled | — | [scenario.rs:3166](../../crates/crysirror-avg32/src/vm/scenario.rs#L3166) |
| `0x04` | Auto cg mode | Handled | — | [scenario.rs:3171](../../crates/crysirror-avg32/src/vm/scenario.rs#L3171) |
| `0x05` | Execute cg mode branch | Handled | — | [scenario.rs:3179](../../crates/crysirror-avg32/src/vm/scenario.rs#L3179) |

## Subcommands / fade / subcommand

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Update fade step, fade colour | Handled | — | [scenario.rs:1820](../../crates/crysirror-avg32/src/vm/scenario.rs#L1820) |
| `0x02` | Update fade step, fade colour | Handled | — | [scenario.rs:1820](../../crates/crysirror-avg32/src/vm/scenario.rs#L1820) |
| `0x03` | Colour | Handled | — | [scenario.rs:1830](../../crates/crysirror-avg32/src/vm/scenario.rs#L1830) |
| `0x04` | Colour | Handled | — | [scenario.rs:1830](../../crates/crysirror-avg32/src/vm/scenario.rs#L1830) |
| `0x10` | Update fade step, fade colour, fade count | Handled | — | [scenario.rs:1839](../../crates/crysirror-avg32/src/vm/scenario.rs#L1839) |
| `0x11` | Colour | Handled | — | [scenario.rs:1845](../../crates/crysirror-avg32/src/vm/scenario.rs#L1845) |

## Subcommands / formatted_text / self.byte()

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Text and message windows (formatted_text) | Handled | — | [scenario.rs:397](../../crates/crysirror-avg32/src/vm/scenario.rs#L397) |
| `0x02` | Text and message windows (formatted_text) | Handled | — | [scenario.rs:401](../../crates/crysirror-avg32/src/vm/scenario.rs#L401) |
| `0x03` | Text and message windows (formatted_text) | Handled | — | [scenario.rs:406](../../crates/crysirror-avg32/src/vm/scenario.rs#L406) |
| `0x11` | Text and message windows (formatted_text) | Handled | — | [scenario.rs:410](../../crates/crysirror-avg32/src/vm/scenario.rs#L410) |

## Subcommands / graphics / self.byte()

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Colour | Handled | — | [scenario.rs:2811](../../crates/crysirror-avg32/src/vm/scenario.rs#L2811) |
| `0x10` | Colour | Handled | — | [scenario.rs:2817](../../crates/crysirror-avg32/src/vm/scenario.rs#L2817) |

## Subcommands / graphics / subcommand

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x00` | Rect | Handled | — | [scenario.rs:2690](../../crates/crysirror-avg32/src/vm/scenario.rs#L2690) |
| `0x01` | Execute graphics branch | Handled | — | [scenario.rs:2702](../../crates/crysirror-avg32/src/vm/scenario.rs#L2702) |
| `0x02` | Execute graphics branch | Handled | — | [scenario.rs:2627](../../crates/crysirror-avg32/src/vm/scenario.rs#L2627) |
| `0x03` | Rect | Handled | — | [scenario.rs:2715](../../crates/crysirror-avg32/src/vm/scenario.rs#L2715) |
| `0x04` | Execute graphics branch | Handled | — | [scenario.rs:2628](../../crates/crysirror-avg32/src/vm/scenario.rs#L2628) |
| `0x05` | Rect | Handled | — | [scenario.rs:2723](../../crates/crysirror-avg32/src/vm/scenario.rs#L2723) |
| `0x07` | Execute graphics branch | Handled | — | [scenario.rs:2640](../../crates/crysirror-avg32/src/vm/scenario.rs#L2640) |
| `0x08` | Rect | Handled | — | [scenario.rs:2696](../../crates/crysirror-avg32/src/vm/scenario.rs#L2696) |
| `0x10` | Execute graphics branch | Handled | — | [scenario.rs:2629](../../crates/crysirror-avg32/src/vm/scenario.rs#L2629) |
| `0x11` | Execute graphics branch | Handled | — | [scenario.rs:2641](../../crates/crysirror-avg32/src/vm/scenario.rs#L2641) |
| `0x12` | Execute graphics branch | Handled | — | [scenario.rs:2642](../../crates/crysirror-avg32/src/vm/scenario.rs#L2642) |
| `0x15` | Rect | Handled | — | [scenario.rs:2622](../../crates/crysirror-avg32/src/vm/scenario.rs#L2622) |
| `0x20` | Rect | Handled | — | [scenario.rs:2636](../../crates/crysirror-avg32/src/vm/scenario.rs#L2636) |
| `0x21` | Execute graphics branch | Handled | — | [scenario.rs:2758](../../crates/crysirror-avg32/src/vm/scenario.rs#L2758) |
| `0x22` | Colour | Handled | — | [scenario.rs:2759](../../crates/crysirror-avg32/src/vm/scenario.rs#L2759) |
| `0x30` | Rect | Handled | — | [scenario.rs:2646](../../crates/crysirror-avg32/src/vm/scenario.rs#L2646) |
| `0x32` | Start effect | Handled | — | [scenario.rs:2654](../../crates/crysirror-avg32/src/vm/scenario.rs#L2654) |

## Subcommands / graphics_load / subcommand

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Text | Handled | — | [scenario.rs:1238](../../crates/crysirror-avg32/src/vm/scenario.rs#L1238) |
| `0x02` | Text | Handled | — | [scenario.rs:1249](../../crates/crysirror-avg32/src/vm/scenario.rs#L1249) |
| `0x03` | Text | Handled | — | [scenario.rs:1238](../../crates/crysirror-avg32/src/vm/scenario.rs#L1238) |
| `0x04` | Text | Handled | — | [scenario.rs:1249](../../crates/crysirror-avg32/src/vm/scenario.rs#L1249) |
| `0x05` | Text | Handled | — | [scenario.rs:1238](../../crates/crysirror-avg32/src/vm/scenario.rs#L1238) |
| `0x06` | Text | Handled | — | [scenario.rs:1249](../../crates/crysirror-avg32/src/vm/scenario.rs#L1249) |
| `0x09` | Text | Handled | Guard: native | [scenario.rs:1282](../../crates/crysirror-avg32/src/vm/scenario.rs#L1282) |
| `0x10` | Text | Handled | — | [scenario.rs:1294](../../crates/crysirror-avg32/src/vm/scenario.rs#L1294) |
| `0x11` | Text | Handled | Guard: native | [scenario.rs:1282](../../crates/crysirror-avg32/src/vm/scenario.rs#L1282) |
| `0x13` | Text | Handled | Guard: native | [scenario.rs:1282](../../crates/crysirror-avg32/src/vm/scenario.rs#L1282) |
| `0x22` | Text | Partial | Unknown subselectors warn and continue | [scenario.rs:1303](../../crates/crysirror-avg32/src/vm/scenario.rs#L1303) |
| `0x24` | Text | Partial | Unknown subselectors warn and continue | [scenario.rs:1303](../../crates/crysirror-avg32/src/vm/scenario.rs#L1303) |
| `0x30` | Execute graphics load branch | Handled | — | [scenario.rs:1354](../../crates/crysirror-avg32/src/vm/scenario.rs#L1354) |
| `0x31` | Execute graphics load branch | Handled | — | [scenario.rs:1355](../../crates/crysirror-avg32/src/vm/scenario.rs#L1355) |
| `0x32` | Execute graphics load branch | Handled | — | [scenario.rs:1355](../../crates/crysirror-avg32/src/vm/scenario.rs#L1355) |
| `0x33` | Execute graphics load branch | Handled | — | [scenario.rs:1359](../../crates/crysirror-avg32/src/vm/scenario.rs#L1359) |
| `0x50` | Execute graphics load branch | Handled | Guard: native | [scenario.rs:1364](../../crates/crysirror-avg32/src/vm/scenario.rs#L1364) |
| `0x52` | Start effect | Handled | Guard: native | [scenario.rs:1365](../../crates/crysirror-avg32/src/vm/scenario.rs#L1365) |
| `0x54` | Text | Handled | Guard: native | [scenario.rs:1287](../../crates/crysirror-avg32/src/vm/scenario.rs#L1287) |

## Subcommands / mouse_control / self.byte()

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Control flow (mouse_control) | Handled | — | [scenario.rs:3125](../../crates/crysirror-avg32/src/vm/scenario.rs#L3125) |
| `0x02` | Control flow (mouse_control) | Handled | — | [scenario.rs:3138](../../crates/crysirror-avg32/src/vm/scenario.rs#L3138) |
| `0x03` | Control flow (mouse_control) | Handled | — | [scenario.rs:3145](../../crates/crysirror-avg32/src/vm/scenario.rs#L3145) |
| `0x20` | Control flow (mouse_control) | Handled | — | [scenario.rs:3146](../../crates/crysirror-avg32/src/vm/scenario.rs#L3146) |
| `0x21` | Control flow (mouse_control) | Handled | — | [scenario.rs:3147](../../crates/crysirror-avg32/src/vm/scenario.rs#L3147) |

## Subcommands / multi_add / self.byte()

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Peek | Handled | — | [scenario.rs:2351](../../crates/crysirror-avg32/src/vm/scenario.rs#L2351) |
| `0x10` | Execute multi add branch | Handled | — | [scenario.rs:2390](../../crates/crysirror-avg32/src/vm/scenario.rs#L2390) |
| `0x20` | Execute multi add branch | Handled | — | [scenario.rs:2401](../../crates/crysirror-avg32/src/vm/scenario.rs#L2401) |

## Subcommands / name_control / self.byte()

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Control flow (name_control) | Handled | — | [scenario.rs:2532](../../crates/crysirror-avg32/src/vm/scenario.rs#L2532) |
| `0x02` | Control flow (name_control) | Handled | — | [scenario.rs:2546](../../crates/crysirror-avg32/src/vm/scenario.rs#L2546) |
| `0x03` | Control flow (name_control) | Handled | — | [scenario.rs:2555](../../crates/crysirror-avg32/src/vm/scenario.rs#L2555) |
| `0x04` | Control flow (name_control) | Handled | — | [scenario.rs:2565](../../crates/crysirror-avg32/src/vm/scenario.rs#L2565) |
| `0x10` | Control flow (name_control) | Handled | — | [scenario.rs:2566](../../crates/crysirror-avg32/src/vm/scenario.rs#L2566) |
| `0x11` | Control flow (name_control) | Handled | — | [scenario.rs:2572](../../crates/crysirror-avg32/src/vm/scenario.rs#L2572) |
| `0x12` | Control flow (name_control) | Handled | — | [scenario.rs:2566](../../crates/crysirror-avg32/src/vm/scenario.rs#L2566) |
| `0x20` | Control flow (name_control) | Handled | — | [scenario.rs:2578](../../crates/crysirror-avg32/src/vm/scenario.rs#L2578) |
| `0x21` | Control flow (name_control) | Handled | — | [scenario.rs:2584](../../crates/crysirror-avg32/src/vm/scenario.rs#L2584) |
| `0x24` | Control flow (name_control) | Handled | — | [scenario.rs:2591](../../crates/crysirror-avg32/src/vm/scenario.rs#L2591) |
| `0x30` | Control flow (name_control) | Handled | — | [scenario.rs:2607](../../crates/crysirror-avg32/src/vm/scenario.rs#L2607) |
| `0x31` | Control flow (name_control) | Handled | — | [scenario.rs:2607](../../crates/crysirror-avg32/src/vm/scenario.rs#L2607) |

## Subcommands / sound / subcommand

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Audio playback/control (sound) | Handled | — | [scenario.rs:1512](../../crates/crysirror-avg32/src/vm/scenario.rs#L1512) |
| `0x02` | Audio playback/control (sound) | Handled | — | [scenario.rs:1512](../../crates/crysirror-avg32/src/vm/scenario.rs#L1512) |
| `0x03` | Audio playback/control (sound) | Handled | — | [scenario.rs:1512](../../crates/crysirror-avg32/src/vm/scenario.rs#L1512) |
| `0x05` | Audio playback/control (sound) | Handled | — | [scenario.rs:1520](../../crates/crysirror-avg32/src/vm/scenario.rs#L1520) |
| `0x06` | Audio playback/control (sound) | Handled | — | [scenario.rs:1520](../../crates/crysirror-avg32/src/vm/scenario.rs#L1520) |
| `0x07` | Audio playback/control (sound) | Handled | — | [scenario.rs:1520](../../crates/crysirror-avg32/src/vm/scenario.rs#L1520) |
| `0x10` | Audio playback/control (sound) | Handled | — | [scenario.rs:1529](../../crates/crysirror-avg32/src/vm/scenario.rs#L1529) |
| `0x11` | Audio playback/control (sound) | Handled | — | [scenario.rs:1533](../../crates/crysirror-avg32/src/vm/scenario.rs#L1533) |
| `0x12` | Audio playback/control (sound) | Handled | — | [scenario.rs:1533](../../crates/crysirror-avg32/src/vm/scenario.rs#L1533) |
| `0x13` | Audio playback/control (sound) | Handled | — | [scenario.rs:1534](../../crates/crysirror-avg32/src/vm/scenario.rs#L1534) |
| `0x14` | Audio playback/control (sound) | Handled | — | [scenario.rs:1534](../../crates/crysirror-avg32/src/vm/scenario.rs#L1534) |
| `0x16` | Audio playback/control (sound) | Handled | — | [scenario.rs:1533](../../crates/crysirror-avg32/src/vm/scenario.rs#L1533) |
| `0x20` | Audio playback/control (sound) | Handled | — | [scenario.rs:1540](../../crates/crysirror-avg32/src/vm/scenario.rs#L1540) |
| `0x21` | Audio playback/control (sound) | Handled | — | [scenario.rs:1540](../../crates/crysirror-avg32/src/vm/scenario.rs#L1540) |
| `0x22` | Audio playback/control (sound) | Handled | — | [scenario.rs:1540](../../crates/crysirror-avg32/src/vm/scenario.rs#L1540) |
| `0x30` | Audio playback/control (sound) | Handled | — | [scenario.rs:1567](../../crates/crysirror-avg32/src/vm/scenario.rs#L1567) |
| `0x31` | Audio playback/control (sound) | Handled | — | [scenario.rs:1567](../../crates/crysirror-avg32/src/vm/scenario.rs#L1567) |
| `0x32` | Audio playback/control (sound) | Handled | — | [scenario.rs:1567](../../crates/crysirror-avg32/src/vm/scenario.rs#L1567) |
| `0x33` | Audio playback/control (sound) | Handled | — | [scenario.rs:1567](../../crates/crysirror-avg32/src/vm/scenario.rs#L1567) |
| `0x34` | Audio playback/control (sound) | Handled | — | [scenario.rs:1567](../../crates/crysirror-avg32/src/vm/scenario.rs#L1567) |
| `0x35` | Audio playback/control (sound) | Handled | — | [scenario.rs:1567](../../crates/crysirror-avg32/src/vm/scenario.rs#L1567) |
| `0x36` | Audio playback/control (sound) | Handled | — | [scenario.rs:1580](../../crates/crysirror-avg32/src/vm/scenario.rs#L1580) |
| `0x37` | Audio playback/control (sound) | Handled | — | [scenario.rs:1591](../../crates/crysirror-avg32/src/vm/scenario.rs#L1591) |
| `0x38` | Audio playback/control (sound) | Handled | — | [scenario.rs:1581](../../crates/crysirror-avg32/src/vm/scenario.rs#L1581) |
| `0x39` | AVG3216M selects PCM primary format, but the only callee () is xor eax,eax / ret. No channel is stopped | Handled | — | [scenario.rs:1586](../../crates/crysirror-avg32/src/vm/scenario.rs#L1586) |
| `0x3A` | AVG3216M selects PCM primary format, but the only callee () is xor eax,eax / ret. No channel is stopped | Handled | — | [scenario.rs:1586](../../crates/crysirror-avg32/src/vm/scenario.rs#L1586) |
| `0x40` | Audio playback/control (sound) | Handled | — | [scenario.rs:1595](../../crates/crysirror-avg32/src/vm/scenario.rs#L1595) |
| `0x44` | Audio playback/control (sound) | Handled | — | [scenario.rs:1595](../../crates/crysirror-avg32/src/vm/scenario.rs#L1595) |
| `0x50` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x51` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x52` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x53` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x54` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x55` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x56` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x57` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x60` | Audio playback/control (sound) | Handled | — | [scenario.rs:1650](../../crates/crysirror-avg32/src/vm/scenario.rs#L1650) |
| `0x61` | Audio playback/control (sound) | Handled | — | [scenario.rs:1651](../../crates/crysirror-avg32/src/vm/scenario.rs#L1651) |
| `0x62` | Audio playback/control (sound) | Handled | — | [scenario.rs:1651](../../crates/crysirror-avg32/src/vm/scenario.rs#L1651) |
| `0x70` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x71` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x72` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x73` | Audio playback/control (sound) | Handled | — | [scenario.rs:1599](../../crates/crysirror-avg32/src/vm/scenario.rs#L1599) |
| `0x78` | Audio playback/control (sound) | Handled | — | [scenario.rs:1661](../../crates/crysirror-avg32/src/vm/scenario.rs#L1661) |

## Subcommands / strings / subcommand

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | String operations (strings) | Handled | — | [scenario.rs:2286](../../crates/crysirror-avg32/src/vm/scenario.rs#L2286) |
| `0x02` | String operations (strings) | Handled | — | [scenario.rs:2290](../../crates/crysirror-avg32/src/vm/scenario.rs#L2290) |
| `0x03` | String operations (strings) | Handled | — | [scenario.rs:2295](../../crates/crysirror-avg32/src/vm/scenario.rs#L2295) |
| `0x04` | String operations (strings) | Handled | — | [scenario.rs:2301](../../crates/crysirror-avg32/src/vm/scenario.rs#L2301) |
| `0x05` | String operations (strings) | Handled | — | [scenario.rs:2307](../../crates/crysirror-avg32/src/vm/scenario.rs#L2307) |
| `0x06` | String operations (strings) | Handled | — | [scenario.rs:2312](../../crates/crysirror-avg32/src/vm/scenario.rs#L2312) |
| `0x07` | String operations (strings) | Handled | — | [scenario.rs:2325](../../crates/crysirror-avg32/src/vm/scenario.rs#L2325) |
| `0x08` | String operations (strings) | Handled | — | [scenario.rs:2329](../../crates/crysirror-avg32/src/vm/scenario.rs#L2329) |

## Subcommands / system_command / self.byte()

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | System commands (system_command) | Handled | — | [scenario.rs:2426](../../crates/crysirror-avg32/src/vm/scenario.rs#L2426) |
| `0x02` | System commands (system_command) | Handled | — | [scenario.rs:2427](../../crates/crysirror-avg32/src/vm/scenario.rs#L2427) |
| `0x03` | System commands (system_command) | Handled | — | [scenario.rs:2437](../../crates/crysirror-avg32/src/vm/scenario.rs#L2437) |
| `0x04` | System commands (system_command) | Handled | — | [scenario.rs:2447](../../crates/crysirror-avg32/src/vm/scenario.rs#L2447) |
| `0x05` | System commands (system_command) | Handled | — | [scenario.rs:2451](../../crates/crysirror-avg32/src/vm/scenario.rs#L2451) |
| `0x10` | Read BGM volume serial | Unsupported | ClientStorage exposes no volume serial | [scenario.rs:2452](../../crates/crysirror-avg32/src/vm/scenario.rs#L2452) |
| `0x11` | Read CD drive letter | Partial | SETUP.INI only, no Windows directory fallback | [scenario.rs:2457](../../crates/crysirror-avg32/src/vm/scenario.rs#L2457) |
| `0x14` | Count disc tracks | Partial | CCD/IMG only | [scenario.rs:2465](../../crates/crysirror-avg32/src/vm/scenario.rs#L2465) |
| `0x15` | Read track length in MMSSFF | Partial | CCD/IMG only | [scenario.rs:2465](../../crates/crysirror-avg32/src/vm/scenario.rs#L2465) |
| `0x20` | System commands (system_command) | Handled | — | [scenario.rs:2470](../../crates/crysirror-avg32/src/vm/scenario.rs#L2470) |
| `0x30` | System commands (system_command) | Handled | — | [scenario.rs:2471](../../crates/crysirror-avg32/src/vm/scenario.rs#L2471) |
| `0x31` | System commands (system_command) | Handled | — | [scenario.rs:2497](../../crates/crysirror-avg32/src/vm/scenario.rs#L2497) |
| `0x35` | System commands (system_command) | Handled | — | [scenario.rs:2471](../../crates/crysirror-avg32/src/vm/scenario.rs#L2471) |
| `0x36` | System commands (system_command) | Handled | — | [scenario.rs:2497](../../crates/crysirror-avg32/src/vm/scenario.rs#L2497) |
| `0x37` | System commands (system_command) | Handled | — | [scenario.rs:2497](../../crates/crysirror-avg32/src/vm/scenario.rs#L2497) |

## Subcommands / system_values / subcommand

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Variables and values (system_values) | Handled | — | [scenario.rs:3332](../../crates/crysirror-avg32/src/vm/scenario.rs#L3332) |
| `0x02` | Variables and values (system_values) | Handled | — | [scenario.rs:3343](../../crates/crysirror-avg32/src/vm/scenario.rs#L3343) |
| `0x05` | Variables and values (system_values) | Handled | — | [scenario.rs:3332](../../crates/crysirror-avg32/src/vm/scenario.rs#L3332) |
| `0x06` | Variables and values (system_values) | Handled | — | [scenario.rs:3347](../../crates/crysirror-avg32/src/vm/scenario.rs#L3347) |
| `0x10` | Variables and values (system_values) | Handled | — | [scenario.rs:3371](../../crates/crysirror-avg32/src/vm/scenario.rs#L3371) |
| `0x11` | Variables and values (system_values) | Handled | — | [scenario.rs:3371](../../crates/crysirror-avg32/src/vm/scenario.rs#L3371) |
| `0x12` | Variables and values (system_values) | Handled | — | [scenario.rs:3372](../../crates/crysirror-avg32/src/vm/scenario.rs#L3372) |
| `0x13` | Variables and values (system_values) | Handled | — | [scenario.rs:3372](../../crates/crysirror-avg32/src/vm/scenario.rs#L3372) |
| `0x14` | Variables and values (system_values) | Handled | — | [scenario.rs:3368](../../crates/crysirror-avg32/src/vm/scenario.rs#L3368) |
| `0x15` | Variables and values (system_values) | Handled | — | [scenario.rs:3368](../../crates/crysirror-avg32/src/vm/scenario.rs#L3368) |
| `0x16` | Variables and values (system_values) | Handled | — | [scenario.rs:3373](../../crates/crysirror-avg32/src/vm/scenario.rs#L3373) |
| `0x17` | Variables and values (system_values) | Handled | — | [scenario.rs:3373](../../crates/crysirror-avg32/src/vm/scenario.rs#L3373) |
| `0x18` | Variables and values (system_values) | Handled | — | [scenario.rs:3374](../../crates/crysirror-avg32/src/vm/scenario.rs#L3374) |
| `0x19` | Variables and values (system_values) | Handled | — | [scenario.rs:3374](../../crates/crysirror-avg32/src/vm/scenario.rs#L3374) |
| `0x1A` | Variables and values (system_values) | Handled | — | [scenario.rs:3375](../../crates/crysirror-avg32/src/vm/scenario.rs#L3375) |
| `0x1B` | Variables and values (system_values) | Handled | — | [scenario.rs:3375](../../crates/crysirror-avg32/src/vm/scenario.rs#L3375) |
| `0x1C` | Variables and values (system_values) | Handled | — | [scenario.rs:3376](../../crates/crysirror-avg32/src/vm/scenario.rs#L3376) |
| `0x1D` | Variables and values (system_values) | Handled | — | [scenario.rs:3376](../../crates/crysirror-avg32/src/vm/scenario.rs#L3376) |
| `0x1E` | Variables and values (system_values) | Handled | — | [scenario.rs:3377](../../crates/crysirror-avg32/src/vm/scenario.rs#L3377) |
| `0x1F` | Variables and values (system_values) | Handled | — | [scenario.rs:3377](../../crates/crysirror-avg32/src/vm/scenario.rs#L3377) |
| `0x20` | Variables and values (system_values) | Handled | — | [scenario.rs:3378](../../crates/crysirror-avg32/src/vm/scenario.rs#L3378) |
| `0x21` | Variables and values (system_values) | Handled | — | [scenario.rs:3378](../../crates/crysirror-avg32/src/vm/scenario.rs#L3378) |
| `0x22` | Variables and values (system_values) | Handled | — | [scenario.rs:3379](../../crates/crysirror-avg32/src/vm/scenario.rs#L3379) |
| `0x23` | Variables and values (system_values) | Handled | — | [scenario.rs:3379](../../crates/crysirror-avg32/src/vm/scenario.rs#L3379) |
| `0x24` | Variables and values (system_values) | Handled | — | [scenario.rs:3380](../../crates/crysirror-avg32/src/vm/scenario.rs#L3380) |
| `0x25` | Variables and values (system_values) | Handled | — | [scenario.rs:3380](../../crates/crysirror-avg32/src/vm/scenario.rs#L3380) |
| `0x26` | Variables and values (system_values) | Handled | — | [scenario.rs:3381](../../crates/crysirror-avg32/src/vm/scenario.rs#L3381) |
| `0x27` | Variables and values (system_values) | Handled | — | [scenario.rs:3381](../../crates/crysirror-avg32/src/vm/scenario.rs#L3381) |
| `0x28` | Variables and values (system_values) | Handled | — | [scenario.rs:3351](../../crates/crysirror-avg32/src/vm/scenario.rs#L3351) |
| `0x29` | Variables and values (system_values) | Handled | — | [scenario.rs:3357](../../crates/crysirror-avg32/src/vm/scenario.rs#L3357) |
| `0x2A` | Variables and values (system_values) | Handled | — | [scenario.rs:3351](../../crates/crysirror-avg32/src/vm/scenario.rs#L3351) |
| `0x2B` | Variables and values (system_values) | Handled | — | [scenario.rs:3357](../../crates/crysirror-avg32/src/vm/scenario.rs#L3357) |
| `0x2C` | Variables and values (system_values) | Handled | — | [scenario.rs:3382](../../crates/crysirror-avg32/src/vm/scenario.rs#L3382) |
| `0x2D` | Variables and values (system_values) | Handled | — | [scenario.rs:3382](../../crates/crysirror-avg32/src/vm/scenario.rs#L3382) |
| `0x2E` | Variables and values (system_values) | Handled | — | [scenario.rs:3383](../../crates/crysirror-avg32/src/vm/scenario.rs#L3383) |
| `0x2F` | Variables and values (system_values) | Handled | — | [scenario.rs:3383](../../crates/crysirror-avg32/src/vm/scenario.rs#L3383) |
| `0x30` | Variables and values (system_values) | Handled | — | [scenario.rs:3368](../../crates/crysirror-avg32/src/vm/scenario.rs#L3368) |
| `0x31` | Variables and values (system_values) | Handled | — | [scenario.rs:3361](../../crates/crysirror-avg32/src/vm/scenario.rs#L3361) |
| `0x32` | Variables and values (system_values) | Handled | — | [scenario.rs:3365](../../crates/crysirror-avg32/src/vm/scenario.rs#L3365) |
| `0x33` | Variables and values (system_values) | Handled | — | [scenario.rs:3368](../../crates/crysirror-avg32/src/vm/scenario.rs#L3368) |
| `0x34` | Variables and values (system_values) | Handled | — | [scenario.rs:3365](../../crates/crysirror-avg32/src/vm/scenario.rs#L3365) |

## Subcommands / text_window / subcommand

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Text and message windows (text_window) | Handled | — | [scenario.rs:1171](../../crates/crysirror-avg32/src/vm/scenario.rs#L1171) |
| `0x02` | Text and message windows (text_window) | Handled | — | [scenario.rs:1171](../../crates/crysirror-avg32/src/vm/scenario.rs#L1171) |
| `0x03` | Text and message windows (text_window) | Handled | — | [scenario.rs:1177](../../crates/crysirror-avg32/src/vm/scenario.rs#L1177) |
| `0x04` | Text and message windows (text_window) | Handled | — | [scenario.rs:1182](../../crates/crysirror-avg32/src/vm/scenario.rs#L1182) |
| `0x05` | Text and message windows (text_window) | Handled | — | [scenario.rs:1177](../../crates/crysirror-avg32/src/vm/scenario.rs#L1177) |

## Subcommands / value_text / self.byte()

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Text and message windows (value_text) | Handled | — | [scenario.rs:1766](../../crates/crysirror-avg32/src/vm/scenario.rs#L1766) |
| `0x02` | Text and message windows (value_text) | Handled | — | [scenario.rs:1770](../../crates/crysirror-avg32/src/vm/scenario.rs#L1770) |
| `0x03` | Text and message windows (value_text) | Handled | — | [scenario.rs:1775](../../crates/crysirror-avg32/src/vm/scenario.rs#L1775) |

## Subcommands / wait / self.wait_cmd

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Execute wait branch | Handled | — | [scenario.rs:1870](../../crates/crysirror-avg32/src/vm/scenario.rs#L1870) |
| `0x02` | Execute wait branch | Handled | — | [scenario.rs:1872](../../crates/crysirror-avg32/src/vm/scenario.rs#L1872) |
| `0x03` | Update wait cmd, cmd | Handled | — | [scenario.rs:1911](../../crates/crysirror-avg32/src/vm/scenario.rs#L1911) |
| `0x04` | Execute wait branch | Handled | — | [scenario.rs:1871](../../crates/crysirror-avg32/src/vm/scenario.rs#L1871) |
| `0x05` | Execute wait branch | Handled | — | [scenario.rs:1872](../../crates/crysirror-avg32/src/vm/scenario.rs#L1872) |
| `0x06` | Update wait cmd, cmd | Handled | — | [scenario.rs:1916](../../crates/crysirror-avg32/src/vm/scenario.rs#L1916) |
| `0x10` | Update skip mode, wait cmd, cmd | Handled | — | [scenario.rs:1923](../../crates/crysirror-avg32/src/vm/scenario.rs#L1923) |
| `0x11` | Update skip mode, wait cmd, cmd | Handled | — | [scenario.rs:1923](../../crates/crysirror-avg32/src/vm/scenario.rs#L1923) |
| `0x12` | Update skip mode, wait cmd, cmd | Handled | — | [scenario.rs:1923](../../crates/crysirror-avg32/src/vm/scenario.rs#L1923) |
| `0x13` | Update skip mode, wait cmd, cmd | Handled | — | [scenario.rs:1923](../../crates/crysirror-avg32/src/vm/scenario.rs#L1923) |

## Subcommands / window_config / self.byte()

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Execute window config branch | Handled | — | [scenario.rs:3228](../../crates/crysirror-avg32/src/vm/scenario.rs#L3228) |
| `0x02` | Colour | Handled | — | [scenario.rs:3246](../../crates/crysirror-avg32/src/vm/scenario.rs#L3246) |
| `0x03` | Execute window config branch | Handled | — | [scenario.rs:3251](../../crates/crysirror-avg32/src/vm/scenario.rs#L3251) |
| `0x04` | Execute window config branch | Handled | — | [scenario.rs:3261](../../crates/crysirror-avg32/src/vm/scenario.rs#L3261) |
| `0x05` | Execute window config branch | Handled | — | [scenario.rs:3251](../../crates/crysirror-avg32/src/vm/scenario.rs#L3251) |
| `0x06` | Execute window config branch | Handled | — | [scenario.rs:3261](../../crates/crysirror-avg32/src/vm/scenario.rs#L3261) |
| `0x10` | Execute window config branch | Handled | — | [scenario.rs:3270](../../crates/crysirror-avg32/src/vm/scenario.rs#L3270) |
| `0x11` | Execute window config branch | Handled | — | [scenario.rs:3279](../../crates/crysirror-avg32/src/vm/scenario.rs#L3279) |

## Subcommands / window_position / subcommand

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Execute window position branch | Handled | — | [scenario.rs:3297](../../crates/crysirror-avg32/src/vm/scenario.rs#L3297) |
| `0x02` | Execute window position branch | Handled | — | [scenario.rs:3298](../../crates/crysirror-avg32/src/vm/scenario.rs#L3298) |
| `0x03` | Execute window position branch | Handled | — | [scenario.rs:3299](../../crates/crysirror-avg32/src/vm/scenario.rs#L3299) |
| `0x04` | Execute window position branch | Handled | — | [scenario.rs:3300](../../crates/crysirror-avg32/src/vm/scenario.rs#L3300) |
| `0x05` | Execute window position branch | Handled | — | [scenario.rs:3293](../../crates/crysirror-avg32/src/vm/scenario.rs#L3293) |
| `0x11` | Execute window position branch | Handled | — | [scenario.rs:3309](../../crates/crysirror-avg32/src/vm/scenario.rs#L3309) |
| `0x12` | Execute window position branch | Handled | — | [scenario.rs:3310](../../crates/crysirror-avg32/src/vm/scenario.rs#L3310) |
| `0x13` | Execute window position branch | Handled | — | [scenario.rs:3314](../../crates/crysirror-avg32/src/vm/scenario.rs#L3314) |
| `0x14` | Execute window position branch | Handled | — | [scenario.rs:3315](../../crates/crysirror-avg32/src/vm/scenario.rs#L3315) |
| `0x15` | Execute window position branch | Handled | — | [scenario.rs:3306](../../crates/crysirror-avg32/src/vm/scenario.rs#L3306) |

## Subselectors and conditional dispatch

Patterns retain their source namespace and guards. `_` is the fallback of that table. Boolean/optional results follow the function's return contract. Call-site names identify the implementation to inspect, including indirect service calls.

### Vm/ini.rs / Ini::item

```rust
fn item(&mut self, text: &str, sel_number: &mut usize) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(kind) = text.strip_prefix("#DIRC.")` | String::new, self.directories.insert | Handled | [318](../../crates/crysirror-avg32/src/vm/ini.rs#L318) |

### Vm/meswin.rs / System::mes_set

```rust
fn mes_set(&mut self, packet: &[u8]) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `0xfe` | self.mes.buf.extend_from_slice | Handled | [546](../../crates/crysirror-avg32/src/vm/meswin.rs#L546) |
| `kind` | `0xff` | nls::char_at, self.mes.buf.extend_from_slice, self.mes.buf.push, self.name | Handled | [547](../../crates/crysirror-avg32/src/vm/meswin.rs#L547) |
| `kind` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [580](../../crates/crysirror-avg32/src/vm/meswin.rs#L580) |

### Vm/nls.rs / Nls::from_str

```rust
fn from_str(text: &str) -> anyhow::Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key.as_str()` | `"sjis" \| "shiftjis" \| "cp932" \| "ms932" \| "jis" \| "ja"` | Local state/value operations | Handled | [108](../../crates/crysirror-avg32/src/vm/nls.rs#L108) |
| `key.as_str()` | `"gbk" \| "gb2312" \| "gb18030" \| "cp936" \| "chs" \| "zhcn"` | Local state/value operations | Handled | [109](../../crates/crysirror-avg32/src/vm/nls.rs#L109) |
| `key.as_str()` | `"big5" \| "cp950" \| "cht" \| "zhtw"` | Local state/value operations | Handled | [110](../../crates/crysirror-avg32/src/vm/nls.rs#L110) |
| `key.as_str()` | `"utf8" \| "utf" \| "unicode"` | Local state/value operations | Handled | [111](../../crates/crysirror-avg32/src/vm/nls.rs#L111) |
| `key.as_str()` | `_` | Local state/value operations | Handled | [112](../../crates/crysirror-avg32/src/vm/nls.rs#L112) |

### Vm/resource.rs / with_extension

```rust
fn with_extension(name: &str, extension: &str) -> String
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `extension == "***" \|\| Path::new(name).extension().is_some()` | Local state/value operations | Handled | [138](../../crates/crysirror-avg32/src/vm/resource.rs#L138) |

### Vm/scenario.rs / Scenario::animation

```rust
fn animation(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under subcommand=0x10 \| 0x16 \| 0x13 \| 0x19` | `matches!(subcommand, 0x16 \| 0x19)` | self.value | Handled | [1408](../../crates/crysirror-avg32/src/vm/scenario.rs#L1408) |
| `condition; under subcommand=0x11 \| 0x12 \| 0x17 \| 0x18 \| 0x1a \| 0x30 \| 0x20 \| 0x24` | `matches!(subcommand, 0x17 \| 0x18 \| 0x1a)` | Local state/value operations | Handled | [1424](../../crates/crysirror-avg32/src/vm/scenario.rs#L1424) |
| `condition; under subcommand=0x11 \| 0x12 \| 0x17 \| 0x18 \| 0x1a \| 0x30 \| 0x20 \| 0x24` | `matches!(subcommand, 0x20 \| 0x24)` | Local state/value operations | Handled | [1444](../../crates/crysirror-avg32/src/vm/scenario.rs#L1444) |
| `condition; under subcommand=0x11 \| 0x12 \| 0x17 \| 0x18 \| 0x1a \| 0x30 \| 0x20 \| 0x24` | `sys.animation_track(&name, p[0], offset, subcommand, None)` | Local state/value operations | Handled | [1448](../../crates/crysirror-avg32/src/vm/scenario.rs#L1448) |
| `subcommand` | `_` | Local state/value operations | Handled | [1454](../../crates/crysirror-avg32/src/vm/scenario.rs#L1454) |

### Vm/scenario.rs / Scenario::area_control

```rust
fn area_control(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under self.byte()=sub @ (0x04 \| 0x05)` | `sub == 0x04` | i32::from, self.area_find | Handled | [3065](../../crates/crysirror-avg32/src/vm/scenario.rs#L3065) |

### Vm/scenario.rs / Scenario::choice

```rust
fn choice(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under self.select_flag=0x01 \| 0x02` | `self.peek() == 0x23 \|\| self.pos as usize >= self.code().len()` | Local state/value operations | Handled | [2256](../../crates/crysirror-avg32/src/vm/scenario.rs#L2256) |

### Vm/scenario.rs / Scenario::conditions

```rust
fn conditions(&mut self, sys: &System) -> i32
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind; under c=ATTR` | `0x20 \| 0x22` | self.value | Handled | [450](../../crates/crysirror-avg32/src/vm/scenario.rs#L450) |
| `kind; under c=ATTR` | `_` | Local state/value operations | Handled | [451](../../crates/crysirror-avg32/src/vm/scenario.rs#L451) |

### Vm/scenario.rs / Scenario::decode

```rust
fn decode(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under self.cmd=0x16` | `subcommand != 1` | self.push_return | Handled | [828](../../crates/crysirror-avg32/src/vm/scenario.rs#L828) |
| `condition; under self.cmd=0x1d \| 0x1e` | `self.cmd == 0x1d` | self.push_return | Handled | [895](../../crates/crysirror-avg32/src/vm/scenario.rs#L895) |
| `condition; under self.cmd=0x20 / self.byte()=mode @ (1 \| 2)` | `mode == 2 \|\| seen != self.seen` | self.change_seen, self.select_block | Handled | [909](../../crates/crysirror-avg32/src/vm/scenario.rs#L909) |
| `condition; under self.cmd=0x20 / self.byte()=mode @ (1 \| 2)` | `mode == 2` | self.save_point | Handled | [925](../../crates/crysirror-avg32/src/vm/scenario.rs#L925) |
| `condition; under self.cmd=0x5b` | `subcommand == 1` | Local state/value operations | Handled | [964](../../crates/crysirror-avg32/src/vm/scenario.rs#L964) |
| `condition; under self.cmd=0x5b` | `subcommand == 2` | Local state/value operations | Handled | [966](../../crates/crysirror-avg32/src/vm/scenario.rs#L966) |
| `condition; under self.cmd=0x5c` | `subcommand == 1` | Local state/value operations | Handled | [981](../../crates/crysirror-avg32/src/vm/scenario.rs#L981) |
| `condition; under self.cmd=0x5c` | `subcommand == 2` | Local state/value operations | Handled | [983](../../crates/crysirror-avg32/src/vm/scenario.rs#L983) |
| `condition; under self.cmd=0x5d` | `subcommand == 1` | Local state/value operations | Handled | [996](../../crates/crysirror-avg32/src/vm/scenario.rs#L996) |
| `condition; under self.cmd=0x5d` | `subcommand == 2` | Local state/value operations | Handled | [999](../../crates/crysirror-avg32/src/vm/scenario.rs#L999) |
| `subcommand; under self.cmd=0x5e` | `1..=4` | i32::from | Handled | [1011](../../crates/crysirror-avg32/src/vm/scenario.rs#L1011) |
| `subcommand; under self.cmd=0x5e` | `0x10` | Local state/value operations | Handled | [1012](../../crates/crysirror-avg32/src/vm/scenario.rs#L1012) |
| `subcommand; under self.cmd=0x5e` | `_` | Local state/value operations | Handled | [1013](../../crates/crysirror-avg32/src/vm/scenario.rs#L1013) |
| `subcommand; under self.cmd=0x75` | `1..=4` | Local state/value operations | Handled | [1109](../../crates/crysirror-avg32/src/vm/scenario.rs#L1109) |
| `subcommand; under self.cmd=0x75` | `0x11..=0x14` | Local state/value operations | Handled | [1110](../../crates/crysirror-avg32/src/vm/scenario.rs#L1110) |
| `subcommand; under self.cmd=0x75` | `0x21..=0x24` | Local state/value operations | Handled | [1111](../../crates/crysirror-avg32/src/vm/scenario.rs#L1111) |
| `subcommand; under self.cmd=0x75` | `_` | Local state/value operations | Handled | [1112](../../crates/crysirror-avg32/src/vm/scenario.rs#L1112) |
| `self.cmd` | `_` | self.unknown | Handled | [1138](../../crates/crysirror-avg32/src/vm/scenario.rs#L1138) |

### Vm/scenario.rs / Scenario::draw_grid

```rust
fn draw_grid(&mut self, sys: &mut System) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `(1..=7).contains(&id)` | Local state/value operations | Handled | [2014](../../crates/crysirror-avg32/src/vm/scenario.rs#L2014) |

### Vm/scenario.rs / Scenario::ending

```rust
fn ending(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under mode=0x10 \| 0x20 \| 0x30` | `mode == 0x30` | self.value | Handled | [2882](../../crates/crysirror-avg32/src/vm/scenario.rs#L2882) |
| `mode` | `0x10 \| 0x20 \| 0x30` | self.byte, self.value, self.text, nls::decode, self.ending.offsets.push | Handled | [2876](../../crates/crysirror-avg32/src/vm/scenario.rs#L2876) |
| `mode` | `0x03 \| 0x04` | self.byte, self.value, self.text, self.ending.files.push, self.ending.offsets.push | Handled | [2907](../../crates/crysirror-avg32/src/vm/scenario.rs#L2907) |
| `mode` | `0x05` | Local state/value operations | Handled | [2925](../../crates/crysirror-avg32/src/vm/scenario.rs#L2925) |
| `mode` | `other` | Local state/value operations | Handled | [2929](../../crates/crysirror-avg32/src/vm/scenario.rs#L2929) |
| `condition; under self.ending.cmd=0x10 \| 0x20 \| 0x30` | `self.ending.cmd == 0x30 && (sys.mouse.button(now) \|\| sys.check_skip())` | Ending::default | Handled | [2940](../../crates/crysirror-avg32/src/vm/scenario.rs#L2940) |
| `self.ending.cmd` | `0x10 \| 0x20 \| 0x30` | Ending::default, self.ending.wait.max, self.ending.files.len, nls::decode, crysirror_image::avg32::buffer::PdtBuffer::from_image | Handled | [2939](../../crates/crysirror-avg32/src/vm/scenario.rs#L2939) |
| `self.ending.cmd` | `_` | self.ending.wait.max, self.ending.files.len, Ending::default, self.show_immediately | Handled | [2991](../../crates/crysirror-avg32/src/vm/scenario.rs#L2991) |

### Vm/scenario.rs / Scenario::fade

```rust
fn fade(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under subcommand=0x01 \| 0x02` | `subcommand == 0x02` | self.value | Handled | [1822](../../crates/crysirror-avg32/src/vm/scenario.rs#L1822) |
| `condition; under subcommand=0x03 \| 0x04` | `subcommand == 0x04` | self.value | Handled | [1832](../../crates/crysirror-avg32/src/vm/scenario.rs#L1832) |
| `subcommand` | `other` | Local state/value operations | Handled | [1850](../../crates/crysirror-avg32/src/vm/scenario.rs#L1850) |

### Vm/scenario.rs / Scenario::graphics

```rust
fn graphics(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `subcommand; under self.cmd=0x64 / subcommand=0x02 \| 0x04 \| 0x10 \| 0x15` | `_` | self.value | Handled | [2630](../../crates/crysirror-avg32/src/vm/scenario.rs#L2630) |
| `subcommand; under self.cmd=0x64 / subcommand=0x07 \| 0x11 \| 0x12 \| 0x20` | `_` | Local state/value operations | Handled | [2643](../../crates/crysirror-avg32/src/vm/scenario.rs#L2643) |
| `subcommand; under self.cmd=0x64` | `other` | Local state/value operations | Handled | [2682](../../crates/crysirror-avg32/src/vm/scenario.rs#L2682) |
| `subcommand; under self.cmd=0x67 / subcommand=0x01 \| 0x02 \| 0x08` | `_` | Local state/value operations | Handled | [2704](../../crates/crysirror-avg32/src/vm/scenario.rs#L2704) |
| `subcommand; under self.cmd=0x67 / subcommand=0x01 \| 0x02 \| 0x08` | `_` | Local state/value operations | Handled | [2710](../../crates/crysirror-avg32/src/vm/scenario.rs#L2710) |
| `condition; under self.cmd=0x67 / subcommand=0x11 \| 0x12` | `subcommand == 0x11` | Local state/value operations | Handled | [2733](../../crates/crysirror-avg32/src/vm/scenario.rs#L2733) |
| `condition; under self.cmd=0x67 / subcommand=0x11 \| 0x12` | `subcommand == 0x11` | Local state/value operations | Handled | [2739](../../crates/crysirror-avg32/src/vm/scenario.rs#L2739) |
| `subcommand; under self.cmd=0x67 / subcommand=0x20..=0x22` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [2760](../../crates/crysirror-avg32/src/vm/scenario.rs#L2760) |
| `(subcommand, extra); under self.cmd=0x67 / subcommand=0x20..=0x22` | `(0x21, Some([flag, _, _]))` | Local state/value operations | Handled | [2772](../../crates/crysirror-avg32/src/vm/scenario.rs#L2772) |
| `(subcommand, extra); under self.cmd=0x67 / subcommand=0x20..=0x22` | `(0x22, Some(key))` | Local state/value operations | Handled | [2775](../../crates/crysirror-avg32/src/vm/scenario.rs#L2775) |
| `(subcommand, extra); under self.cmd=0x67 / subcommand=0x20..=0x22` | `_` | Local state/value operations | Handled | [2778](../../crates/crysirror-avg32/src/vm/scenario.rs#L2778) |
| `subcommand; under self.cmd=0x67` | `other` | Local state/value operations | Handled | [2786](../../crates/crysirror-avg32/src/vm/scenario.rs#L2786) |
| `self.cmd` | `0x64` | self.byte, self.rect, self.value, self.colour, Effect::default | Partial: Unknown subselectors warn and continue | [2619](../../crates/crysirror-avg32/src/vm/scenario.rs#L2619) |
| `self.cmd` | `0x67` | self.byte, self.rect, self.value, self.colour, Rect::full | Partial: Unknown subselectors warn and continue | [2687](../../crates/crysirror-avg32/src/vm/scenario.rs#L2687) |
| `self.cmd` | `0x68` | Rect::full, self.byte, self.value, self.colour | Partial: Unknown subselectors warn and continue | [2791](../../crates/crysirror-avg32/src/vm/scenario.rs#L2791) |
| `self.cmd` | `0x69` | self.byte, i32::from, self.rect, self.value, Effect::default | Handled | [2838](../../crates/crysirror-avg32/src/vm/scenario.rs#L2838) |
| `self.cmd` | `_` | self.ending | Handled | [2863](../../crates/crysirror-avg32/src/vm/scenario.rs#L2863) |

### Vm/scenario.rs / Scenario::graphics_load

```rust
fn graphics_load(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `native && matches!(mode, 5 \| 6 \| 0x22 \| 0x24)` | Local state/value operations | Handled | [1225](../../crates/crysirror-avg32/src/vm/scenario.rs#L1225) |
| `condition` | `mode != 0x24` | Local state/value operations | Handled | [1231](../../crates/crysirror-avg32/src/vm/scenario.rs#L1231) |
| `condition; under subcommand=0x01 \| 0x03 \| 0x05` | `native && subcommand <= 2` | Local state/value operations | Handled | [1242](../../crates/crysirror-avg32/src/vm/scenario.rs#L1242) |
| `condition; under subcommand=0x02 \| 0x04 \| 0x06` | `native && subcommand <= 2` | Local state/value operations | Handled | [1275](../../crates/crysirror-avg32/src/vm/scenario.rs#L1275) |
| `condition; under subcommand=0x22 \| 0x24` | `subcommand == 0x22` | self.text | Handled | [1305](../../crates/crysirror-avg32/src/vm/scenario.rs#L1305) |
| `condition; under subcommand=0x22 \| 0x24 / method=0x03 \| 0x04` | `method == 0x04` | self.value | Handled | [1339](../../crates/crysirror-avg32/src/vm/scenario.rs#L1339) |
| `method; under subcommand=0x22 \| 0x24` | `0x01` | Rect::full | Handled | [1323](../../crates/crysirror-avg32/src/vm/scenario.rs#L1323) |
| `method; under subcommand=0x22 \| 0x24` | `0x02` | self.value, Rect::new | Handled | [1324](../../crates/crysirror-avg32/src/vm/scenario.rs#L1324) |
| `method; under subcommand=0x22 \| 0x24` | `0x03 \| 0x04` | self.rect, self.value | Handled | [1336](../../crates/crysirror-avg32/src/vm/scenario.rs#L1336) |
| `method; under subcommand=0x22 \| 0x24` | `other` | Local state/value operations | Handled | [1346](../../crates/crysirror-avg32/src/vm/scenario.rs#L1346) |
| `subcommand` | `0x09 \| 0x11 \| 0x13 if native` | self.text | Handled | [1282](../../crates/crysirror-avg32/src/vm/scenario.rs#L1282) |
| `subcommand` | `0x54 if native` | self.text, self.value, self.start_effect | Handled | [1287](../../crates/crysirror-avg32/src/vm/scenario.rs#L1287) |
| `subcommand` | `0x50 if native` | Local state/value operations | Handled | [1364](../../crates/crysirror-avg32/src/vm/scenario.rs#L1364) |
| `subcommand` | `0x52 if native` | self.value, self.start_effect | Handled | [1365](../../crates/crysirror-avg32/src/vm/scenario.rs#L1365) |
| `subcommand` | `other` | Local state/value operations | Handled | [1380](../../crates/crysirror-avg32/src/vm/scenario.rs#L1380) |
| `condition` | `native && matches!(mode, 1..=6 \| 9 \| 0x10 \| 0x11 \| 0x13)` | Local state/value operations | Handled | [1384](../../crates/crysirror-avg32/src/vm/scenario.rs#L1384) |

### Vm/scenario.rs / Scenario::input_snapshot

```rust
fn input_snapshot(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `sub == 0x10` | Local state/value operations | Handled | [1955](../../crates/crysirror-avg32/src/vm/scenario.rs#L1955) |
| `sub` | `1` | Local state/value operations | Empty handler: Original no-op status not established | [1965](../../crates/crysirror-avg32/src/vm/scenario.rs#L1965) |
| `sub` | `0x10 \| 0x11` | self.value | Handled | [1966](../../crates/crysirror-avg32/src/vm/scenario.rs#L1966) |
| `sub` | `_` | Local state/value operations | Handled | [1971](../../crates/crysirror-avg32/src/vm/scenario.rs#L1971) |

### Vm/scenario.rs / Scenario::menu_command

```rust
fn menu_command(&mut self, sys: &mut System) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under (self.cmd, sub)=(0x2d, 1..=4)` | `sub & 1 == 0` | Local state/value operations | Handled | [2075](../../crates/crysirror-avg32/src/vm/scenario.rs#L2075) |
| `(self.cmd, sub)` | `(0x2c, 1)` | self.value | Handled | [2062](../../crates/crysirror-avg32/src/vm/scenario.rs#L2062) |
| `(self.cmd, sub)` | `(0x2d, 1..=4)` | self.value, h.menus.get_mut | Handled | [2063](../../crates/crysirror-avg32/src/vm/scenario.rs#L2063) |
| `(self.cmd, sub)` | `(0x2e, 1)` | self.value | Handled | [2080](../../crates/crysirror-avg32/src/vm/scenario.rs#L2080) |
| `(self.cmd, sub)` | `(0x2e, 2)` | self.value | Handled | [2081](../../crates/crysirror-avg32/src/vm/scenario.rs#L2081) |
| `(self.cmd, sub)` | `(0x2f, 1)` | self.value | Handled | [2090](../../crates/crysirror-avg32/src/vm/scenario.rs#L2090) |
| `(self.cmd, sub)` | `(0x30, 1)` | self.value, i32::from | Handled | [2106](../../crates/crysirror-avg32/src/vm/scenario.rs#L2106) |
| `(self.cmd, sub)` | `(0x31, 1)` | self.peek, self.value, self.byte | Handled | [2114](../../crates/crysirror-avg32/src/vm/scenario.rs#L2114) |
| `(self.cmd, sub)` | `(0x31, 2)` | Local state/value operations | Handled | [2121](../../crates/crysirror-avg32/src/vm/scenario.rs#L2121) |
| `(self.cmd, sub)` | `(op, sub)` | Local state/value operations | Handled | [2122](../../crates/crysirror-avg32/src/vm/scenario.rs#L2122) |

### Vm/scenario.rs / Scenario::multi_add

```rust
fn multi_add(&mut self, sys: &mut System) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code; under self.byte()=0x01` | `0x01` | self.value | Handled | [2357](../../crates/crysirror-avg32/src/vm/scenario.rs#L2357) |
| `code; under self.byte()=0x01` | `0x02` | self.value | Handled | [2361](../../crates/crysirror-avg32/src/vm/scenario.rs#L2361) |
| `code; under self.byte()=0x01` | `0x11` | self.value, i32::from | Handled | [2368](../../crates/crysirror-avg32/src/vm/scenario.rs#L2368) |
| `code; under self.byte()=0x01` | `0x12` | self.value, i32::from | Handled | [2372](../../crates/crysirror-avg32/src/vm/scenario.rs#L2372) |
| `code; under self.byte()=0x01` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [2379](../../crates/crysirror-avg32/src/vm/scenario.rs#L2379) |
| `condition; under self.byte()=0x01` | `code == 0 \|\| self.peek() == 0` | Local state/value operations | Handled | [2381](../../crates/crysirror-avg32/src/vm/scenario.rs#L2381) |
| `condition; under self.byte()=0x01` | `code != 0` | Local state/value operations | Handled | [2382](../../crates/crysirror-avg32/src/vm/scenario.rs#L2382) |

### Vm/scenario.rs / Scenario::run

```rust
fn run(&mut self, sys: &mut System) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.cmd == 0` | self.code, self.byte | Handled | [716](../../crates/crysirror-avg32/src/vm/scenario.rs#L716) |
| `condition` | `self.pos < 0 \|\| self.pos as usize >= self.code().len()` | Local state/value operations | Handled | [717](../../crates/crysirror-avg32/src/vm/scenario.rs#L717) |

### Vm/scenario.rs / Scenario::scenario_menu

```rust
fn scenario_menu(&mut self, sys: &mut System) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `menu.id & mask != 0` | Local state/value operations | Handled | [3566](../../crates/crysirror-avg32/src/vm/scenario.rs#L3566) |
| `condition` | `submenu.id & mask != 0` | Local state/value operations | Handled | [3591](../../crates/crysirror-avg32/src/vm/scenario.rs#L3591) |

### Vm/scenario.rs / Scenario::sound

```rust
fn sound(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under subcommand=0x01..=0x03` | `subcommand == 0x02` | Local state/value operations | Handled | [1515](../../crates/crysirror-avg32/src/vm/scenario.rs#L1515) |
| `condition; under subcommand=0x05..=0x07` | `subcommand == 0x06` | Local state/value operations | Handled | [1524](../../crates/crysirror-avg32/src/vm/scenario.rs#L1524) |
| `condition; under subcommand=0x20..=0x22` | `subcommand == 0x22` | self.value | Handled | [1542](../../crates/crysirror-avg32/src/vm/scenario.rs#L1542) |
| `condition; under subcommand=0x20..=0x22` | `subcommand == 0x20` | Local state/value operations | Handled | [1562](../../crates/crysirror-avg32/src/vm/scenario.rs#L1562) |
| `condition; under subcommand=0x30..=0x35` | `matches!(subcommand, 0x31 \| 0x33 \| 0x35)` | self.value | Handled | [1569](../../crates/crysirror-avg32/src/vm/scenario.rs#L1569) |
| `condition; under subcommand=0x30..=0x35` | `matches!(subcommand, 0x34 \| 0x35)` | Local state/value operations | Handled | [1575](../../crates/crysirror-avg32/src/vm/scenario.rs#L1575) |
| `condition; under subcommand=0x39 \| 0x3a` | `subcommand == 0x39` | self.value | Handled | [1587](../../crates/crysirror-avg32/src/vm/scenario.rs#L1587) |
| `condition; under subcommand=0x50..=0x57 \| 0x70..=0x73` | `subcommand >= 0x70` | self.close_mpeg, Self::movie_bytes, crate::vm::mpeg::MpegPlayer::start, self.mpeg.is_some | Handled | [1619](../../crates/crysirror-avg32/src/vm/scenario.rs#L1619) |
| `condition; under subcommand=0x50..=0x57 \| 0x70..=0x73` | `subcommand >= 0x72 && self.mpeg.is_some()` | Local state/value operations | Handled | [1635](../../crates/crysirror-avg32/src/vm/scenario.rs#L1635) |
| `condition; under subcommand=0x50..=0x57 \| 0x70..=0x73` | `subcommand >= 0x52` | Local state/value operations | Handled | [1644](../../crates/crysirror-avg32/src/vm/scenario.rs#L1644) |
| `subcommand` | `other` | Local state/value operations | Handled | [1662](../../crates/crysirror-avg32/src/vm/scenario.rs#L1662) |

### Vm/scenario.rs / Scenario::strings

```rust
fn strings(&mut self, sys: &mut System) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `subcommand` | `other` | Local state/value operations | Handled | [2344](../../crates/crysirror-avg32/src/vm/scenario.rs#L2344) |

### Vm/scenario.rs / Scenario::system_command

```rust
fn system_command(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under self.byte()=sub @ (0x30 \| 0x35)` | `sub == 0x30` | Local state/value operations | Handled | [2480](../../crates/crysirror-avg32/src/vm/scenario.rs#L2480) |
| `sub; under self.byte()=sub @ (0x31 \| 0x36 \| 0x37)` | `0x31` | i32::from | Handled | [2506](../../crates/crysirror-avg32/src/vm/scenario.rs#L2506) |
| `sub; under self.byte()=sub @ (0x31 \| 0x36 \| 0x37)` | `0x36` | Local state/value operations | Handled | [2507](../../crates/crysirror-avg32/src/vm/scenario.rs#L2507) |
| `sub; under self.byte()=sub @ (0x31 \| 0x36 \| 0x37)` | `_` | Local state/value operations | Handled | [2508](../../crates/crysirror-avg32/src/vm/scenario.rs#L2508) |

### Vm/scenario.rs / Scenario::system_values

```rust
fn system_values(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under subcommand=0x01 \| 0x05` | `subcommand == 0x01` | Local state/value operations | Handled | [3335](../../crates/crysirror-avg32/src/vm/scenario.rs#L3335) |
| `subcommand; under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33` | `_` | Local state/value operations | Handled | [3384](../../crates/crysirror-avg32/src/vm/scenario.rs#L3384) |
| `sys.ini().value(key); under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33 / key="GAME_SPECK_INIT"` | `v @ (1 \| 2)` | Local state/value operations | Handled | [3393](../../crates/crysirror-avg32/src/vm/scenario.rs#L3393) |
| `sys.ini().value(key); under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33 / key="GAME_SPECK_INIT"` | `_` | Local state/value operations | Handled | [3394](../../crates/crysirror-avg32/src/vm/scenario.rs#L3394) |
| `key; under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33` | `"MOJI_COLOR"` | Local state/value operations | Handled | [3389](../../crates/crysirror-avg32/src/vm/scenario.rs#L3389) |
| `key; under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33` | `"FADE_TIME"` | Local state/value operations | Handled | [3390](../../crates/crysirror-avg32/src/vm/scenario.rs#L3390) |
| `key; under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33` | `"CTRL_KEY"` | i32::from | Handled | [3391](../../crates/crysirror-avg32/src/vm/scenario.rs#L3391) |
| `key; under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33` | `"GAME_SPECK_INIT"` | Local state/value operations | Handled | [3392](../../crates/crysirror-avg32/src/vm/scenario.rs#L3392) |
| `key; under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33` | `_` | Local state/value operations | Handled | [3396](../../crates/crysirror-avg32/src/vm/scenario.rs#L3396) |
| `key; under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33` | `"MOJI_COLOR"` | Local state/value operations | Handled | [3402](../../crates/crysirror-avg32/src/vm/scenario.rs#L3402) |
| `key; under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33` | `"FADE_TIME"` | Local state/value operations | Handled | [3403](../../crates/crysirror-avg32/src/vm/scenario.rs#L3403) |
| `key; under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33` | `"CTRL_KEY"` | Local state/value operations | Handled | [3404](../../crates/crysirror-avg32/src/vm/scenario.rs#L3404) |
| `key; under subcommand=0x10..=0x27 \| 0x2c..=0x30 \| 0x33` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [3405](../../crates/crysirror-avg32/src/vm/scenario.rs#L3405) |
| `subcommand` | `other` | Local state/value operations | Handled | [3410](../../crates/crysirror-avg32/src/vm/scenario.rs#L3410) |

### Vm/scenario.rs / Scenario::text_window

```rust
fn text_window(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `subcommand` | `other` | Local state/value operations | Handled | [1200](../../crates/crysirror-avg32/src/vm/scenario.rs#L1200) |

### Vm/scenario.rs / Scenario::unknown

```rust
fn unknown(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.cmd == 0` | self.suspended.take, self.header.as_ref, self.finish_hook, self.menu.active.is_some, self.menu.active.take | Handled | [3454](../../crates/crysirror-avg32/src/vm/scenario.rs#L3454) |
| `condition` | `self.pos as usize >= self.code().len().saturating_sub(1)` | Local state/value operations | Handled | [3489](../../crates/crysirror-avg32/src/vm/scenario.rs#L3489) |

### Vm/scenario.rs / Scenario::variable

```rust
fn variable(&mut self, sys: &mut System) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.cmd == 0x56` | Local state/value operations | Handled | [2152](../../crates/crysirror-avg32/src/vm/scenario.rs#L2152) |
| `self.cmd` | `0x37` | Local state/value operations | Handled | [2162](../../crates/crysirror-avg32/src/vm/scenario.rs#L2162) |
| `self.cmd` | `0x39` | Local state/value operations | Handled | [2166](../../crates/crysirror-avg32/src/vm/scenario.rs#L2166) |
| `self.cmd` | `0x3b` | Local state/value operations | Handled | [2171](../../crates/crysirror-avg32/src/vm/scenario.rs#L2171) |
| `self.cmd` | `0x3c` | Local state/value operations | Handled | [2172](../../crates/crysirror-avg32/src/vm/scenario.rs#L2172) |
| `self.cmd` | `0x3d` | Local state/value operations | Handled | [2173](../../crates/crysirror-avg32/src/vm/scenario.rs#L2173) |
| `self.cmd` | `0x3e` | Local state/value operations | Handled | [2174](../../crates/crysirror-avg32/src/vm/scenario.rs#L2174) |
| `self.cmd` | `0x3f` | Local state/value operations | Handled | [2175](../../crates/crysirror-avg32/src/vm/scenario.rs#L2175) |
| `self.cmd` | `0x40` | Local state/value operations | Handled | [2176](../../crates/crysirror-avg32/src/vm/scenario.rs#L2176) |
| `self.cmd` | `0x41` | Local state/value operations | Handled | [2177](../../crates/crysirror-avg32/src/vm/scenario.rs#L2177) |
| `self.cmd` | `0x42` | Local state/value operations | Handled | [2178](../../crates/crysirror-avg32/src/vm/scenario.rs#L2178) |
| `self.cmd` | `0x43` | Local state/value operations | Handled | [2179](../../crates/crysirror-avg32/src/vm/scenario.rs#L2179) |
| `self.cmd` | `0x49` | Local state/value operations | Handled | [2180](../../crates/crysirror-avg32/src/vm/scenario.rs#L2180) |
| `self.cmd` | `0x4a` | Local state/value operations | Handled | [2181](../../crates/crysirror-avg32/src/vm/scenario.rs#L2181) |
| `self.cmd` | `0x4b` | Local state/value operations | Handled | [2182](../../crates/crysirror-avg32/src/vm/scenario.rs#L2182) |
| `self.cmd` | `0x4c` | Local state/value operations | Handled | [2183](../../crates/crysirror-avg32/src/vm/scenario.rs#L2183) |
| `self.cmd` | `0x4d` | Local state/value operations | Handled | [2184](../../crates/crysirror-avg32/src/vm/scenario.rs#L2184) |
| `self.cmd` | `0x4e` | Local state/value operations | Handled | [2185](../../crates/crysirror-avg32/src/vm/scenario.rs#L2185) |
| `self.cmd` | `0x4f` | Local state/value operations | Handled | [2186](../../crates/crysirror-avg32/src/vm/scenario.rs#L2186) |
| `self.cmd` | `0x50` | Local state/value operations | Handled | [2187](../../crates/crysirror-avg32/src/vm/scenario.rs#L2187) |
| `self.cmd` | `0x51` | Local state/value operations | Handled | [2188](../../crates/crysirror-avg32/src/vm/scenario.rs#L2188) |
| `self.cmd` | `0x57` | self.value | Handled | [2189](../../crates/crysirror-avg32/src/vm/scenario.rs#L2189) |
| `self.cmd` | `_` | Local state/value operations | Handled | [2195](../../crates/crysirror-avg32/src/vm/scenario.rs#L2195) |

### Vm/scenario.rs / Scenario::window_config

```rust
fn window_config(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under self.byte()=sub @ (0x03 \| 0x05)` | `sub == 0x03` | Local state/value operations | Handled | [3253](../../crates/crysirror-avg32/src/vm/scenario.rs#L3253) |
| `condition; under self.byte()=sub @ (0x04 \| 0x06)` | `sub == 0x04` | Local state/value operations | Handled | [3263](../../crates/crysirror-avg32/src/vm/scenario.rs#L3263) |

### Vm/scenario.rs / Scenario::window_position

```rust
fn window_position(&mut self, sys: &mut System) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `subcommand; under subcommand=0x01..=0x05` | `_` | Local state/value operations | Handled | [3301](../../crates/crysirror-avg32/src/vm/scenario.rs#L3301) |
| `subcommand; under subcommand=0x11..=0x15` | `_` | Local state/value operations | Handled | [3316](../../crates/crysirror-avg32/src/vm/scenario.rs#L3316) |
| `subcommand` | `other` | Local state/value operations | Handled | [3322](../../crates/crysirror-avg32/src/vm/scenario.rs#L3322) |

### Vm/sound.rs / decode_koe_entry

```rust
fn decode_koe_entry(bytes: &[u8], entry: KoeEntry) -> Result<Vec<i16>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `code & 1 != 0` | Local state/value operations | Handled | [710](../../crates/crysirror-avg32/src/vm/sound.rs#L710) |
| `condition; under size=_` | `code == 15` | Local state/value operations | Handled | [736](../../crates/crysirror-avg32/src/vm/sound.rs#L736) |

### Vm/sound.rs / wav_clip

```rust
fn wav_clip(bytes: &[u8], linear: bool) -> Result<Clip>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `id == b"fmt " && end - body >= 16` | u16::from_le_bytes, u32::from_le_bytes | Handled | [588](../../crates/crysirror-avg32/src/vm/sound.rs#L588) |
| `condition` | `id == b"data"` | Local state/value operations | Handled | [594](../../crates/crysirror-avg32/src/vm/sound.rs#L594) |

### Vm/sound.rs / Sound::bgm_clip

```rust
fn bgm_clip(&mut self, ini: &Ini, resources: &Avg32Resources, name: &str) -> Option<Clip>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Ok(bytes) = resources.read("BGM", name)` | Local state/value operations | Handled | [335](../../crates/crysirror-avg32/src/vm/sound.rs#L335) |

### Vm/system.rs / System::animation_track

```rust
fn animation_track(
        &mut self,
        name: &str,
        scene: i32,
        offset: [i32; 2],
        mode: u8,
        follow: Option<i32>,
    ) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `mode != 0x10 && mode != 0x16 && self.anim.multi.len() >= 16` | self.warn | Handled | [1274](../../crates/crysirror-avg32/src/vm/system.rs#L1274) |
| `condition` | `matches!(mode, 0x10 \| 0x16)` | Local state/value operations | Handled | [1317](../../crates/crysirror-avg32/src/vm/system.rs#L1317) |

### Vm/system.rs / System::date_time

```rust
fn date_time(&self, kind: i32) -> i32
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `1` | Local state/value operations | Handled | [476](../../crates/crysirror-avg32/src/vm/system.rs#L476) |
| `kind` | `2` | Local state/value operations | Handled | [477](../../crates/crysirror-avg32/src/vm/system.rs#L477) |
| `kind` | `3` | Local state/value operations | Handled | [478](../../crates/crysirror-avg32/src/vm/system.rs#L478) |
| `kind` | `4` | Local state/value operations | Handled | [479](../../crates/crysirror-avg32/src/vm/system.rs#L479) |
| `kind` | `_` | Local state/value operations | Handled | [480](../../crates/crysirror-avg32/src/vm/system.rs#L480) |

### Vm/system.rs / System::edit_macros

```rust
fn edit_macros(&mut self, op: u8, count: i32) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `0x30` | self.macros.clear | Handled | [721](../../crates/crysirror-avg32/src/vm/system.rs#L721) |
| `op` | `0x31` | self.macros.truncate, self.macros.len | Handled | [722](../../crates/crysirror-avg32/src/vm/system.rs#L722) |
| `op` | `0x32` | self.stack_macro, MacroItem::new | Handled | [723](../../crates/crysirror-avg32/src/vm/system.rs#L723) |
| `op` | `_` | Local state/value operations | Handled | [728](../../crates/crysirror-avg32/src/vm/system.rs#L728) |

### Vm/system.rs / System::redraw_macros

```rust
fn redraw_macros(&mut self) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under item.cmd=0x96 \| 0x97` | `item.cmd == 0x96` | self.load_named, self.gfx.load_base_file | Handled | [849](../../crates/crysirror-avg32/src/vm/system.rs#L849) |
| `item.cmd` | `0xaa` | self.gfx.display | Handled | [782](../../crates/crysirror-avg32/src/vm/system.rs#L782) |
| `item.cmd` | `0xac` | self.composite_picture, Rect::new | Handled | [786](../../crates/crysirror-avg32/src/vm/system.rs#L786) |
| `item.cmd` | `0x00` | self.load_named, self.gfx.load_file, Rect::new | Handled | [793](../../crates/crysirror-avg32/src/vm/system.rs#L793) |
| `item.cmd` | `0x02` | self.load_named, self.gfx.load_file | Handled | [799](../../crates/crysirror-avg32/src/vm/system.rs#L799) |
| `item.cmd` | `0x32` | Rect::new | Handled | [803](../../crates/crysirror-avg32/src/vm/system.rs#L803) |
| `item.cmd` | `0x4c` | self.gfx.fade_color, Rect::new | Handled | [808](../../crates/crysirror-avg32/src/vm/system.rs#L808) |
| `item.cmd` | `0x64` | self.gfx.copy, Rect::new | Handled | [814](../../crates/crysirror-avg32/src/vm/system.rs#L814) |
| `item.cmd` | `0x66` | self.gfx.mask_copy, Rect::new | Handled | [822](../../crates/crysirror-avg32/src/vm/system.rs#L822) |
| `item.cmd` | `0x68` | self.gfx.color_key_copy, Rect::new | Handled | [830](../../crates/crysirror-avg32/src/vm/system.rs#L830) |
| `item.cmd` | `0x6a` | self.gfx.swap, Rect::new | Handled | [841](../../crates/crysirror-avg32/src/vm/system.rs#L841) |
| `item.cmd` | `0x96 \| 0x97` | self.load_named, self.gfx.load_base_file, self.gfx.all_copy, self.load_image, self.gfx.load_copy | Handled | [848](../../crates/crysirror-avg32/src/vm/system.rs#L848) |
| `item.cmd` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [876](../../crates/crysirror-avg32/src/vm/system.rs#L876) |

### Vm/system.rs / System::screen_fade

```rust
fn screen_fade(&mut self, cmd: u8, count: i32, colour: [i32; 3]) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(cmd, 0x10 \| 0x11)` | Local state/value operations | Handled | [909](../../crates/crysirror-avg32/src/vm/system.rs#L909) |

### Vm/system.rs / System::snr_load_copy

```rust
fn snr_load_copy(
        &mut self,
        name: &[u8],
        rect: Rect,
        dx: i32,
        dy: i32,
        destination: i32,
        method: u8,
    ) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `method == 1` | Local state/value operations | Handled | [1016](../../crates/crysirror-avg32/src/vm/system.rs#L1016) |

### Vm/system.rs / System::step_animation

```rust
fn step_animation(&mut self, item: &mut AnimItem, single: bool) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `item.once && cmd != 0` | self.gfx.set, self.gfx.copy_with_mask, Rect::new, Effect::from_sel, u64::from | Handled | [1409](../../crates/crysirror-avg32/src/vm/system.rs#L1409) |
| `condition` | `cmd == 2` | self.gfx.copy_with_mask, Rect::new | Handled | [1411](../../crates/crysirror-avg32/src/vm/system.rs#L1411) |

### Vm/voicepatch.rs / VoicePatch::discover

```rust
fn discover(game: &Avg32Game) -> Option<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!(name.starts_with("voicepat") && name.ends_with(".txt"))` | Local state/value operations | Handled | [59](../../crates/crysirror-avg32/src/vm/voicepatch.rs#L59) |
