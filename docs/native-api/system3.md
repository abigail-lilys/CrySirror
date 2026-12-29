# AliceSoft System 1 to 3.0 developer reference

[All engines](README.md)

Mode: `adopt`.

## ABI and host contract

A volume `ADISK.DAT` starts with two words, the sectors of the link table and of its end, counted from
one in units of 256 bytes. The table has two bytes for each page: the volume (1 for `A`, 0 or 26 for none) and
a word index into the head of that volume, where the page's first and last sector stand. Pictures, tunes and
sounds are kept the same way in `ACG.DAT`, `AMUS.DAT`, `AWAV.DAT`, `AMSE.DAT` and `AMAP.DAT`.

A scenario page starts with a word, the address of its default label, then commands. A command is one
letter. Everything from `80` to `FF`, and a space, begins text. Operands follow in place:

| Operand | Form |
| --- | --- |
| value | an expression in reverse Polish order that ends with `7F`: `40` to `76` a small number, `00` to `3F` a number of 14 bits, `80` to `BF` a variable, `C0` to `FF` a variable of 14 bits, `77` to `7E` operators. The three versions differ in some operators |
| variable | one of the two variable forms, without `7F` |
| byte | one byte, not an expression |
| address | 16-bit little-endian offset in the page |
| string | bytes up to `:`, or in quotes in translated games |

Values are 16-bit and unsigned. `RND`, variable 0, holds results. The versions differ in their
operands: `{` has an address of its end only in System 3, and many commands take bytes in System 1 and
expressions later. `operands` in `script.rs` is the table for all of them, and `read_through` judges with
it which version a page belongs to.

| Native area | CrySirror implementation | Return / completion |
| --- | --- | --- |
| Jumps, calls, blocks | `script.rs`, `commands.rs` | The next page and offset. |
| Commands that wait | futures in `engine.rs`, polled once for each host step | The step ends; the command goes on in the next one. |
| Busy loops | 800 commands in one step | The step ends. |
| Pictures | `crysirror-indexed::alice` and the shared BMP decoder, selected by `engine.rs` | The surface at once, shown by `present_surface`. |
| Letters | `FontLibrary` cells through `Io::glyph_wants` | The message goes on when the cells are there. |
| Tunes | `music.rs` writes a register score with a loop, played by the shared OPNA synthesizer | Marks and repeats are counted from the clock. |
| Saves | `SaveStore` over the save mount | `RND` holds the original's result code. |

An unknown letter stops with page and place. A command below as a gap reads its operands, is
logged once and changes nothing.

Source: [SOURCE.json](../../crates/crysirror-system3/SOURCE.json). Behavior: constructed files.

## Commands

| Command | Purpose | Source implementation | Gap |
| --- | --- | --- | --- |
| `!`, `{`, `}`, `@`, `\`, `&`, `%`, `F` | assignment, condition, jump, call, page jump, page call, back to the start | `commands.rs` | |
| `$`, `]` | menu lines | `window.rs` | |
| `[`, `:` | verbs and objects, with a condition for `:` | `window.rs` | |
| `A`, `R`, `H`, `X`, text | wait for a page, new line, number, string, message | `window.rs` | |
| `B` | windows for text and menus | `commands.rs` | other forms than 1 to 4; *Rance 4*, *Toushin Toshi II* |
| `E`, `I`, `T`, `W`, `J`, `V`, `O`, `N` | boxes, copies, text place, paint, picture place, variable sets, bits | `commands.rs` | System 2 but for `W`; `N`, `D` |
| `G`, `U` | picture, picture without one colour | `engine.rs` | |
| `K`, `L`, `Q`, `M`, `P`, `S`, `Z` | keys, load, save, strings, colours, music, styles and disc tracks | `commands.rs`, `save.rs`, `audio.rs` | `U` colour keys on direct-colour BMP pages |
| `Y` | the many functions of each version | `y1`, `y2`, `y3` in `commands.rs` | numbers that the reference does not know |

*Nise Naguri* and *Gakuen King* give `B`, `I`, `J`, `K`, `N`, `P`, `T`, `W`, `Z` and most of `Y` other meanings: a map of
100 by 100 cells with two layers of things, a figure that walks, screens of icons, numbers, battles.
See `field/`. Digits and pointers come from the game's own `ADVT2.COM` or `GAKUEN.COM`.

## Bitmap pages

In System 3, `Y 8,32` selects the picture source string. The exact names
`CGA000.BMP` and `CGB000.BMP` switch to loose files. Page 7 of the first
source is `CGA007.BMP`. A different string switches back to volume lookup.
The historical [loader](https://github.com/kichikuou/system3-sdl2/tree/13dbdfc4c1b4811aaee99800b5ebf11b986358e3/src/sys)
consumes the next `J` position before checking extraction.

CrySirror keeps uncompressed 8-bit indices for `U` and palette edits. Opaque
RGB pixels retain their colours across palette changes. A direct-colour
key, missing file or invalid image reports the requested file and leaves
the surface unchanged. The reference loader provides no pixel implementation
for comparing these choices.

## Titles

| Title | What it does alone | Source implementation |
| --- | --- | --- |
| *Gakuen Senki*, *Intruder*, *Little Vampire*, *Crescent Moon Girl* | openings before the script, own functions | `titles.rs` |
| *Abunai Tengu Densetsu* | an ending in the program | `titles.rs` |
| *Rance 2* and its hint disk | places painted on a map | `titles.rs` |
| D.P.S. games | names of the player, a box of their own | `titles.rs`, `engine.rs` |
| *ALICE no Yakata 3*, *Only You* | the pointer on menus that the script draws | `titles.rs` |
