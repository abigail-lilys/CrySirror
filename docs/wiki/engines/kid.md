# KID

[Engine Wiki](../README.md) · Adapter ID: `kid`

## Windows editions

| Game | Example Windows release | Required files | Compatibility |
| --- | --- | --- | --- |
| [Never 7 - The End of Infinity](https://vndb.org/v248) | [Windows, 2001](https://vndb.org/r631) and the 2008 Windows reissue | `script.dat` containing `op.scr`, plus `wave.dat` | Supports dialogue, choices, AVI movies and CD audio from local tracks. |
| [Ever17 -out of infinity-](https://vndb.org/v17) | [Premium Edition DVD, 2005](https://vndb.org/r4500) or [Download Edition, 2014](https://vndb.org/r34387) | `script.dat` containing `op00.scr`, plus `voice.dat` | Supports dialogue, choices, map overlays and MPEG movies. The original title sequence is optional. |

The KID adapter reads the original PC `LNK` archive layout. The
[2025 remasters](https://game.mages.co.jp/infinity/) are separate
releases with unverified compatibility. The adapter can read some PS2
and PSP formats but cannot play those editions.

## Opening a game

Pass the folder containing `script.dat` to `crysirror play`. Keep
`bg.dat`, `chara.dat`, `se.dat`, `system.dat` and the voice archive
together. Keep movies under `movie/`.

- **Never 7 - The End of Infinity** reads CD tracks as
  `cdda/track02.pcm`, `cdda/track03.pcm` and so on. Use raw stereo
  signed 16-bit little-endian PCM at 44,100 Hz. Track 1 is the data track.
- **Ever17 -out of infinity-** uses `bgm.dat`. Keep `Ever17PC.exe`
  alongside the archives for the original music titles and credits.
  CrySirror reads the string tables without executing the program.

Use `--nls gbk` for Simplified Chinese,
`--nls big5` for Traditional Chinese or `--nls western` for English.

Click or press Enter or Space to advance. Right-click or press Esc for
the menu. Ctrl skips, F1 toggles automatic play and F2 hides the text.
Use the mouse wheel or arrow keys to navigate menus.

For **Never 7 - The End of Infinity**, keep the optional Shift-JIS scenarios
in `append/` or `append/<folder>/`. The title menu lists `.snr` files with
a `SCRIP-400` header. Keep their continuation files in the same directory.

## Known limitations

The default player provides its own title screen, menus, album and saves.
Effects driven by system threads can require assets absent from some
editions. Text positioning, transitions and sound fades can differ from
the original.
Unknown instructions stop playback and report their number and location.

For **Ever17 -out of infinity-**, `CRYSIRROR_KID_NATIVE=1` starts
`startup.scr` and the original menu threads. The two modes keep separate
CrySirror saves. Original Windows save files are incompatible. Text layout,
album effects and bonus menus can differ from the Windows program.

## Implementation and references

- [Adapter guide](../../../crates/crysirror-kid/README.md)
- [Implementation](../../../crates/crysirror-kid/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/kid.rs)
