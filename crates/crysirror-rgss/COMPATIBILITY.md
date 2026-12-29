# RGSS desktop compatibility inventory

The edition columns count distinct named entries in the linked manual index for 11 built-in classes and three modules. An accessor is one entry, overloads share an entry, and the two Table index operations are separate. An empty M column means each indexed name has some implementation. The totals exclude Ruby, RPG data classes, global functions, native DLLs and undocumented extensions. These totals measure inventory, not compatibility percentages.

**T** means an asserted behavior or observed original result. **I** means the adapter has an implementation without an independent check of that member. **P** means a known semantic or platform limitation remains, even if some cases pass. **M** means missing. T applies to the exercised case only. Grouped editions have identical classifications for that row.

| Family | Edition | T | I | P | M |
| --- | --- | --- | --- | --- | --- |
| Bitmap | XP | `blt`, `clear`, `dispose`, `disposed?`, `fill_rect`, `get_pixel`, `height`, `hue_change`, `new`, `rect`, `set_pixel`, `stretch_blt`, `width` | `font` | `draw_text`, `text_size` | — |
| Bitmap | VX / Ace | `blt`, `blur`, `clear`, `clear_rect`, `dispose`, `disposed?`, `fill_rect`, `get_pixel`, `gradient_fill_rect`, `height`, `hue_change`, `new`, `rect`, `set_pixel`, `stretch_blt`, `width` | `font` | `draw_text`, `radial_blur`, `text_size` | — |
| Color | XP / VX / Ace | `alpha`, `blue`, `green`, `new`, `red`, `set` | — | — | — |
| Font | XP | `color`, `exist?`, `new`, `size` | `bold`, `default_bold`, `default_color`, `default_italic`, `default_size`, `italic` | `default_name`, `name` | — |
| Font | VX | `color`, `exist?`, `new`, `size` | `bold`, `default_bold`, `default_color`, `default_italic`, `default_shadow`, `default_size`, `italic`, `shadow` | `default_name`, `name` | — |
| Font | Ace | `color`, `exist?`, `new`, `out_color`, `outline`, `size` | `bold`, `default_bold`, `default_color`, `default_italic`, `default_out_color`, `default_outline`, `default_shadow`, `default_size`, `italic`, `shadow` | `default_name`, `name` | — |
| Plane | XP / VX / Ace | — | `bitmap`, `blend_type`, `color`, `dispose`, `disposed?`, `new`, `opacity`, `ox`, `oy`, `viewport`, `visible`, `z`, `zoom_x`, `zoom_y` | `tone` | — |
| Rect | XP / VX | `height`, `new`, `set`, `width`, `x`, `y` | — | — | — |
| Rect | Ace | `height`, `new`, `set`, `width`, `x`, `y` | `empty` | — | — |
| Sprite | XP | `bitmap`, `blend_type`, `dispose`, `disposed?`, `new`, `opacity`, `ox`, `oy`, `src_rect`, `update`, `visible`, `x`, `y`, `z` | `angle`, `color`, `mirror`, `viewport`, `zoom_x`, `zoom_y` | `bush_depth`, `flash`, `tone` | — |
| Sprite | VX / Ace | `bitmap`, `blend_type`, `dispose`, `disposed?`, `new`, `opacity`, `ox`, `oy`, `src_rect`, `visible`, `x`, `y`, `z` | `angle`, `color`, `height`, `mirror`, `update`, `viewport`, `width`, `zoom_x`, `zoom_y` | `bush_depth`, `bush_opacity`, `flash`, `tone`, `wave_amp`, `wave_length`, `wave_phase`, `wave_speed` | — |
| Table | XP / VX / Ace | `[]`, `[]=`, `new`, `resize`, `xsize`, `ysize`, `zsize` | — | — | — |
| Tilemap | XP | `autotiles`, `flash_data`, `map_data`, `new`, `tileset`, `update`, `viewport` | `dispose`, `disposed?`, `ox`, `oy`, `visible` | `priorities` | — |
| Tilemap | VX | `bitmaps`, `flash_data`, `map_data`, `new`, `update`, `viewport` | `dispose`, `disposed?`, `ox`, `oy`, `visible` | `passages` | — |
| Tilemap | Ace | `bitmaps`, `flash_data`, `map_data`, `new`, `update`, `viewport` | `dispose`, `disposed?`, `ox`, `oy`, `visible` | `flags` | — |
| Tone | XP / VX / Ace | `blue`, `gray`, `green`, `new`, `red`, `set` | — | — | — |
| Viewport | XP / VX / Ace | `dispose`, `disposed?`, `new`, `rect` | `ox`, `oy`, `visible`, `z` | `color`, `flash`, `tone`, `update` | — |
| Window | XP | `back_opacity`, `contents`, `cursor_rect`, `dispose`, `height`, `new`, `width`, `windowskin`, `x`, `y` | `active`, `contents_opacity`, `disposed?`, `opacity`, `ox`, `oy`, `pause`, `stretch`, `update`, `viewport`, `visible`, `z` | — | — |
| Window | VX | `back_opacity`, `contents`, `cursor_rect`, `dispose`, `height`, `new`, `width`, `windowskin`, `x`, `y` | `active`, `contents_opacity`, `disposed?`, `opacity`, `openness`, `ox`, `oy`, `pause`, `update`, `viewport`, `visible`, `z` | — | — |
| Window | Ace | `back_opacity`, `contents`, `cursor_rect`, `dispose`, `height`, `new`, `tone`, `width`, `windowskin`, `x`, `y` | `active`, `arrows_visible`, `close?`, `contents_opacity`, `disposed?`, `move`, `opacity`, `open?`, `openness`, `ox`, `oy`, `padding`, `padding_bottom`, `pause`, `update`, `viewport`, `visible`, `z` | — | — |
| Graphics | XP | `frame_count`, `freeze`, `transition`, `update` | `frame_rate`, `frame_reset` | — | — |
| Graphics | VX | `frame_count`, `freeze`, `height`, `snap_to_bitmap`, `update`, `width` | `brightness`, `fadein`, `fadeout`, `frame_rate`, `frame_reset`, `resize_screen`, `wait` | `transition` | — |
| Graphics | Ace | `frame_count`, `freeze`, `height`, `snap_to_bitmap`, `transition`, `update`, `width` | `brightness`, `fadein`, `fadeout`, `frame_rate`, `frame_reset`, `resize_screen`, `wait` | `play_movie` | — |
| Audio | XP / VX | `bgm_stop`, `bgs_fade`, `me_play`, `me_stop`, `se_play` | `bgm_fade`, `bgs_stop`, `me_fade`, `se_stop` | `bgm_play`, `bgs_play` | — |
| Audio | Ace | `bgm_pos`, `bgm_stop`, `bgs_fade`, `bgs_pos`, `me_play`, `me_stop`, `se_play`, `setup_midi` | `bgm_fade`, `bgs_stop`, `me_fade`, `se_stop` | `bgm_play`, `bgs_play` | — |
| Input | XP / VX / Ace | `dir4`, `dir8`, `press?`, `repeat?`, `trigger?`, `update` | — | — | — |

| Manual entries | T | I | P | M | Total |
| --- | ---: | ---: | ---: | ---: | ---: |
| XP | 92 | 54 | 15 | 0 | 161 |
| VX | 95 | 64 | 22 | 0 | 181 |
| Ace | 102 | 73 | 22 | 0 | 197 |

## Boundaries outside the member count

| Area | XP / RGSS1 | VX / RGSS2 | VX Ace / RGSS3 |
| --- | --- | --- | --- |
| Ruby dialect | crysirror-ruby Ruby18: byte strings, character literals, `when x:`, outer-binding block parameters, `$!`, Zlib, 1.8 methods, Thread/Mutex/Queue; MRI 1.8.1 fixture for strings and literals | Same | crysirror-ruby Ruby19: encodings with `encode` and character-aware Shift_JIS/EUC-JP/GBK/Big5/EUC-KR/UTF-16/32 strings, Fiber, Thread/Mutex/Queue, Zlib, `$!`; MRI 1.9.2 fixture for UTF-8, byte access and Fiber |
| Database | Stock Knight Blade map, troop, character, inventory and battle data loaded. RPG::Sprite effects and timing checked for specified cases | Typed Actor, map/event, distinct scope and occasion predicates, original game slot | Typed Actor inheritance, effect and damage defaults, formula evaluation, equip ranking, scope predicates, animation screen position, map/event and original game combat |
| Serialization | Marshal 4.8, zlib script order, cyclic graph, user dumps, private slot and fresh-process reload. Random-access file update and append compared against MRI. | Same, including the game’s thumbnail and multi-stream slot | Same, including typed database and two-stream game slot |
| Resource loading | Loose and RGSSAD projects, XP English RTP | Loose and RGSS2A projects, self-contained Legionwood | Loose and RGSS3A projects, Ace English RTP |
| Desktop integration | Muted PCM mixer exercised | Scoped window identity, keybd_event full-screen sequence, INI buffer and slot-thumbnail callback | Muted PCM mixer and clock API exercised |

Actor, Class and Class::Learning have versioned constructors. XP/VX actor parameter tables and the Ace class table have independent whole-payload checks. Enemy, State and Troop records still lack their complete edition-specific constructor defaults. Reading an existing record through Marshal can populate fields that would be absent on a fresh instance. Marshal compatibility has no exhaustive cross-MRI object corpus. Native Windows slot import is untested. Other Ruby syntax, standard libraries, encodings, legacy extensions, font catalogues and save/restore-on-failure cases need independent comparisons. Game-folder plug-in DLLs load through the shared PE loader and run on the portable i686 guest CPU (`crysirror-x86`); their imports bind to the shared Win32 registry and an unresolved import fails visibly when called. The [shared Win32 registry](../crysirror-win32/README.md) serves KERNEL32, all USER32 exports, GDI32, WINMM, DirectDraw, DirectSound and DirectInput 3-8 imports and six synchronous ANSI WinINet functions. RGSS retains the screenshot plug-in mapping. HTTP requires an exact-origin player grant. RGSS Win32 playback and transfer tests. The native-key state covers only keyboard/pointer inputs admitted by the host.

Tilemap tests distinguish an A2 table face that extends into the next row, ordinary autotiles and Ace shadow bits. Layer priority intersections, arbitrary scaled/rotated bush sprites and combined per-object/viewport tones still need reference comparisons. Immediate viewport color and flash have pixel tests. Sprite and Plane tone and color under a toned viewport compose in RGSS order (object tone, object color, viewport tone, then viewport color) and match that sequence within one level in VX and Ace (`tests/fixtures/tone_replay.py`). The 8-bit rounding RGSS applies between the stages is not reproduced, and XP has no snapshot check. Font drawing uses installed or project faces. Matching Windows font availability, glyph hinting and localized defaults on every host remain open. ME transport has tests for natural completion and replacement. Millisecond fade curves lack a Windows capture. Radial blur and wave have numerical and rendered checks. Native sampling, subpixel rounding and combined transforms still need a Windows oracle. Ace movie tests cover timed Theora and Vorbis, held pictures and restoration. Less common layouts have no comparison.

Desktop offscreen tests do not establish console, mobile, physical keyboard or speaker behavior. RPG Maker 2000/2003 (event command interpreter), MV/MZ (JavaScript environment) and earlier or other products have separate runtime requirements and are outside these counts.

[XP manual](https://www.rpg-maker.fr/dl/monos/aide/xp/source/rgss/gc_bitmap.html) · [VX manual](https://www.rpg-maker.fr/dl/monos/aide/vx/source/rgss/gc_bitmap.html) · [Ace manual](https://rpgvxace.azurewebsites.net/rgss/gc_bitmap.html) · Original project results and commands · [Behavior fixtures](tests/fixtures)
