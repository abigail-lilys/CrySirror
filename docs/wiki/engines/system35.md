# AliceSoft System 3.5 to 3.9

[Engine Wiki](../README.md) · Adapter ID: `system35`

The engine of AliceSoft's Windows games before System 4, from *Kichikuou Rance* on. System 1 to 3.0
are different engines with [a page of their own](system3.md).

The game folder has `*SA.ALD` (scenario), `*GA.ALD` (pictures) and as a rule `*WA.ALD`
(sounds). System 3.9 adds `System39.ain`. Disc music needs `playlist.txt` or the game's
own `*BA.ALD`. Use `--nls gbk` or `utf8` when a translated release shows wrong letters.

Keep the `.bgi` music table next to the archives for games that query track
lengths or repeat counts. When a looping track contains a WAVE sampler loop,
the player uses its start and end points. The scenario clock continues
across repeats. S3xMusic supports two simultaneous tracks with
independent volume fades, elapsed time, waits and stop controls.

System 3.9 can ship initial values in a loose file such as `DATA`.
Numeric updates preserve the remainder of the file in the player's
`system35/` save directory. The installed file stays unchanged.

Keep the numbered `.alk` files in the game directory for `tDemo`,
`NightDemonDemo` and `dDemo`. Timed films can skip frames when the host
falls behind. Empty frame slots preserve the duration of the film.

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| All games of the engine | Unverified | Only constructed files were tested. |

SACT music position markers (`MusicWaitPos`) and S3xMusic sample
positions and repeat edits remain unsupported. The second channel's
timing and fades still need comparison with an original game, as does
the first-pass rule for `WaitEnd` on endless tracks. The player skips the opening
films of six modules. Other movies, network play and printing are
unavailable. Some commands missing from the reference implementation
are logged once and ignored. The reference implementation lists *Yoru ga Kuru!*, *Nor*,
*Hisui no Hitomi* and *Child Assassin* as games that it cannot play, so expect the same here.

## Implementation and references

- [Adapter guide](../../../crates/crysirror-system35/README.md)
- [Developer reference](../../native-api/system35.md)
- [Implementation](../../../crates/crysirror-system35/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/system35.rs)
