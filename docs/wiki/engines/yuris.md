# YU-RIS / ERIS

[Engine Wiki](../README.md) · Adapter IDs: `yuris` (ERIS), `yuris-yst` (standalone loose YST), `yuris-ys119` (2003 script version 119) · Mode: `adopt`

Loose-source support covers five ERIS releases and the separate 0.276
standalone YST demo bundle. Compiled `ysbin` projects (loose or in YPF)
have been played headless with retail and free titles: the 0.220 trial
of *Kaketa Tsuki wa Modoranai* and the 0.238 *Inakoi! Fan Disc* to
dialogue, choices and saves; the 0.480 *Justice* through both endings,
including its E-mote stand sprite (secondary motion through the shared
[puppet physics crate](../../../crates/crysirror-puppet-physics/README.md)); and the 0.555 *Nekonin Exheart SPIN*
titles into their stories with quick save and load.
The 2003 generation (YPF 118, script version 119) has its own VM and has
been played headless with one retail title, including saves and the
built-in menus.
The original runtime is not embedded or called.

Known gaps: 0.225 and releases between the witnessed ones have no real
sample; the native PSV/Switch shader catalogues predate the byte-table
layer blends and need an SDK rebuild; layer blends treat every image as
having alpha.

- [adapter setup and limitations](../../../crates/crysirror-yuris/README.md)
- [native source contracts](../../native-api/yuris.md)
