# QLIE developer reference

[All engines](README.md)

Mode: `adopt`.

## ABI and host contract

Native `.s` script commands, value/control commands and object methods have
distinct namespaces. An object method requires its **kind/receiver plus name**;
a short method name is not globally unique. FilePack order, script source
positions and native object/thread state remain in the adapter.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| Control, values and expressions | `machine.rs` / `expression.rs` | Native labels, call/thread and value semantics. |
| Object and system methods | `adapter/objects.rs` and method modules | Receiver-kind guards apply before method dispatch. |
| ABMP/DPNG, cameras, filters and effects | Shared image-processing, Canvas and Layers | Resources and captures complete before publication. |
| Messages, buttons and native dialogs | Shared Text/UI/Input | Native result and wait state; callback routing stays scoped. |
| Sound filters, voice and movies | Shared Audio/Media | Native channel/cue and worker completion. |
| Saves / thumbnails / SystemData | Scoped Storage and image capture | CrySirror reader state and native IMOSYSDATA12 shared bank and logs. Original 6D5218 story state is unsupported. |

Game/patch packs are mounted in native priority order and the installed metadata
supplies the canvas. Guest scripts cannot escape client roots. Retired Twitter
posting and unconnected object/argument profiles fail visibly. The conditional
rules below retain `kind` guards rather than merging `list`, `timer`, `sys`,
`msg` and other receivers into one flat method table.

Source/provenance: [crate](../../crates/crysirror-qlie/),
[object dispatch](../../crates/crysirror-qlie/src/adapter/objects.rs).
Behavior: save/effect validation.

## Localized FilePack and save-menu behavior

- Disk launches index loose overrides after the archives. Each name is relative
  to the game's asset root. Remote providers keep their own routing. Alias
  lookup supports CP932 and GBK spellings without changing the on-disk path.
- Script decoding accepts BOMs, NUL-terminated byte strings and mixed CP932
  and GB18030 lines. Undecodable scripts and required catalogs fail loading.
- A query of an undeclared array with `\garr` returns four zeroes. An existing
  one-dimensional array of length N still reports `N, 1, 1, 1`.
- A queued button may run after the frame event during a stopped wait. An
  in-flight resource continuation keeps its owner until completion.
- A save thumbnail captures the game root. System UI stays outside that
  capture. Resource rebuild precedes resumption of the saved game thread.
- `sys\cr` releases cached visual resources. A live slot keeps its own
  published image reference until that slot is released.
- `misc\exct` uses the same scoped document viewer as `exec`. It also
  delegates HTTP(S) links to the presenting host once per call. Other schemes,
  embedded credentials and shell arguments are rejected.
- Inline `[w,n]` holds the current glyph prefix for n milliseconds, including
  at the start and end of a page. This interpretation of the observed
  `[w,200][spd,100]` sequence still needs a native timing comparison.

<!-- BEGIN GENERATED DISPATCH TABLES -->

## Opcode and API implementation tables

`Handled` means an executable source branch exists. It is not a claim that every argument/subselector or a complete game has been audited. Explicit gaps are shown per row.

| Status | Entries |
| --- | ---: |
| Empty handler | 13 |
| Handled | 681 |
| Partial | 5 |
| Unsupported | 2 |

These tables cover the checked-in catalogues and explicit dispatch branches. An engine-wide upstream denominator is not inferred from these rows.

## Object and system methods / adapter/abmp_native / abmp_native_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `?flt` | ?flt | Handled | — | [abmp_native.rs:258](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L258) |
| `?fo` | ?fo | Handled | — | [abmp_native.rs:258](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L258) |
| `?gfk` | ?gfk | Handled | — | [abmp_native.rs:165](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L165) |
| `?gfs` | ?gfs | Handled | — | [abmp_native.rs:165](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L165) |
| `?hit` | ?hit | Handled | — | [abmp_native.rs:55](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L55) |
| `?li` | ?li | Handled | — | [abmp_native.rs:269](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L269) |
| `?ls` | ?ls | Handled | — | [abmp_native.rs:269](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L269) |
| `?lsk` | ?lsk | Handled | — | [abmp_native.rs:67](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L67) |
| `?lst` | ?lst | Handled | — | [abmp_native.rs:67](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L67) |
| `?lv` | ?lv | Handled | — | [abmp_native.rs:85](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L85) |
| `?tmp` | ?tmp | Handled | — | [abmp_native.rs:208](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L208) |
| `?tt` | ?tt | Handled | — | [abmp_native.rs:125](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L125) |
| `flt` | flt | Handled | — | [abmp_native.rs:252](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L252) |
| `gfk` | gfk | Handled | — | [abmp_native.rs:147](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L147) |
| `gfs` | gfs | Handled | — | [abmp_native.rs:147](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L147) |
| `lidx` | lidx | Handled | — | [abmp_native.rs:107](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L107) |
| `lsk` | lsk | Handled | — | [abmp_native.rs:56](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L56) |
| `lst` | lst | Handled | — | [abmp_native.rs:56](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L56) |
| `lv` | lv | Handled | — | [abmp_native.rs:77](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L77) |
| `mem` | mem | Handled | — | [abmp_native.rs:218](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L218) |
| `ss` | ss | Handled | — | [abmp_native.rs:213](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L213) |
| `tmp` | tmp | Handled | — | [abmp_native.rs:178](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L178) |

## Object and system methods / adapter/camera / camera_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `?bm` | camex ?bm / ?col answer the stored blend and colour request | Handled | — | [camera.rs:269](../../crates/crysirror-qlie/src/adapter/camera.rs#L269) |
| `?col` | ?col | Handled | — | [camera.rs:273](../../crates/crysirror-qlie/src/adapter/camera.rs#L273) |
| `?mm` | ?mm | Handled | — | [camera.rs:258](../../crates/crysirror-qlie/src/adapter/camera.rs#L258) |
| `?p` | ?p | Handled | — | [camera.rs:211](../../crates/crysirror-qlie/src/adapter/camera.rs#L211) |
| `?p2` | ?p2/?p3: x, y, scale x/y percent, rotation degrees | Handled | — | [camera.rs:249](../../crates/crysirror-qlie/src/adapter/camera.rs#L249) |
| `?p3` | ?p2/?p3: x, y, scale x/y percent, rotation degrees | Handled | — | [camera.rs:249](../../crates/crysirror-qlie/src/adapter/camera.rs#L249) |
| `bm` | bm | Handled | — | [camera.rs:204](../../crates/crysirror-qlie/src/adapter/camera.rs#L204) |
| `col` | col | Handled | — | [camera.rs:118](../../crates/crysirror-qlie/src/adapter/camera.rs#L118) |
| `g` | g | Handled | — | [camera.rs:184](../../crates/crysirror-qlie/src/adapter/camera.rs#L184) |
| `g2` | g2 | Handled | — | [camera.rs:187](../../crates/crysirror-qlie/src/adapter/camera.rs#L187) |
| `i` | i | Handled | — | [camera.rs:48](../../crates/crysirror-qlie/src/adapter/camera.rs#L48) |
| `mm` | mm | Handled | — | [camera.rs:190](../../crates/crysirror-qlie/src/adapter/camera.rs#L190) |
| `p` | p | Handled | — | [camera.rs:224](../../crates/crysirror-qlie/src/adapter/camera.rs#L224) |
| `p2` | p2 | Handled | — | [camera.rs:224](../../crates/crysirror-qlie/src/adapter/camera.rs#L224) |
| `p3` | cam p/p2/p3 ( -> ): centre-relative position with optional scale percent and rotation degrees, then a duration | Handled | Guard: self.objects[id].kind == "cam" | [camera.rs:223](../../crates/crysirror-qlie/src/adapter/camera.rs#L223) |
| `pri` | pri | Handled | — | [camera.rs:60](../../crates/crysirror-qlie/src/adapter/camera.rs#L60) |
| `tf` | tf | Handled | — | [camera.rs:204](../../crates/crysirror-qlie/src/adapter/camera.rs#L204) |

## Object and system methods / adapter/cfg_settings / cfg_setting_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `fcd` | fcd | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `fdd` | fdd | Handled | — | [cfg_settings.rs:204](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L204) |
| `?bgi` | ?bgi | Handled | — | [cfg_settings.rs:269](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L269) |
| `?blp` | ?blp | Handled | — | [cfg_settings.rs:259](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L259) |
| `?crc` | ?crc | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?dfn` | +168 Game.txt DefaultFont (empty -> MS Gothic), resolved by against the installed faces with Tahoma as fallback | Handled | — | [cfg_settings.rs:281](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L281) |
| `?dsf` | ?dsf | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?fcd` | ?fcd | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?fcs` | ?fcs | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?fdd` | ?fdd | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?fil` | ?fil | Handled | — | [cfg_settings.rs:308](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L308) |
| `?kct` | ?kct | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?mam` | ?mam | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?mas` | ?mas | Handled | — | [cfg_settings.rs:247](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L247) |
| `?mge` | ?mge | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?mht` | ?mht | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?mrc` | ?mrc | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?mre` | ?mre | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?nct` | ?nct | Handled | — | [cfg_settings.rs:183](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L183) |
| `?nfs` | ?nfs | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?rfs` | ?rfs | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?ssd` | ?ssd | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?ssm` | ?ssm | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?swe` | ?swe | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?swi` | ?swi | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?swp` | ?swp | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?tdm` | ?tdm | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?ttm` | ?ttm | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `?vsw` | ?vsw | Handled | — | [cfg_settings.rs:184](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L184) |
| `bgi` | bgi | Handled | — | [cfg_settings.rs:265](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L265) |
| `blp` | Only parameter 0 exists; other indices are ignored | Handled | — | [cfg_settings.rs:253](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L253) |
| `blt` | Presentation/buffer setters of the older loader table | Handled | — | [cfg_settings.rs:213](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L213) |
| `cm` | cm | Handled | — | [cfg_settings.rs:217](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L217) |
| `crc` | crc | Handled | — | [cfg_settings.rs:196](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L196) |
| `cs` | cs | Handled | — | [cfg_settings.rs:229](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L229) |
| `dsf` | dsf | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `fcs` | fcs | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `fdm` | fdm | Handled | — | [cfg_settings.rs:217](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L217) |
| `fil` | +31C[i]; Game.txt OldFontILRate (default true) exchanges the stored interline value with the legacy 100 - rate form | Handled | — | [cfg_settings.rs:297](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L297) |
| `fps` | fps | Handled | — | [cfg_settings.rs:221](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L221) |
| `gim` | Presentation/buffer setters of the older loader table | Handled | — | [cfg_settings.rs:213](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L213) |
| `kct` | kct | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `mam` | mam | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `mas` | mas | Handled | — | [cfg_settings.rs:240](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L240) |
| `mct` | mct | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `md` | Presentation/buffer setters of the older loader table | Handled | — | [cfg_settings.rs:213](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L213) |
| `mge` | mge | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `mht` | mht | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `mrc` | mrc | Handled | — | [cfg_settings.rs:208](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L208) |
| `mre` | mre | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `nfs` | nfs | Handled | — | [cfg_settings.rs:196](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L196) |
| `rfs` | rfs | Handled | — | [cfg_settings.rs:196](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L196) |
| `sb` | sb | Handled | — | [cfg_settings.rs:225](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L225) |
| `sfs` | sfs is accepted and ignored by | Empty handler | Original no-op status not established | [cfg_settings.rs:234](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L234) |
| `sm` | Presentation/buffer setters of the older loader table | Handled | — | [cfg_settings.rs:213](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L213) |
| `ssd` | ssd | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `ssm` | ssm | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `swe` | swe | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `swi` | swi | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `swp` | swp | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `tdm` | tdm | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |
| `ttm` | ttm | Handled | — | [cfg_settings.rs:200](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L200) |
| `vsw` | vsw | Handled | — | [cfg_settings.rs:235](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L235) |

## Object and system methods / adapter/clip / clip_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `cb` | cb | Unsupported | QLIE clip\\cb: the host clipboard accepts text only | [clip.rs:27](../../crates/crysirror-qlie/src/adapter/clip.rs#L27) |
| `ci` | ci | Handled | — | [clip.rs:26](../../crates/crysirror-qlie/src/adapter/clip.rs#L26) |
| `cl` | cl | Empty handler | Original no-op status not established | [clip.rs:28](../../crates/crysirror-qlie/src/adapter/clip.rs#L28) |
| `ct` | ct | Empty handler | Original no-op status not established | [clip.rs:28](../../crates/crysirror-qlie/src/adapter/clip.rs#L28) |
| `gt` | gt | Empty handler | Original no-op status not established | [clip.rs:28](../../crates/crysirror-qlie/src/adapter/clip.rs#L28) |
| `pl` | pl | Empty handler | Original no-op status not established | [clip.rs:28](../../crates/crysirror-qlie/src/adapter/clip.rs#L28) |
| `pt` | pt | Empty handler | Original no-op status not established | [clip.rs:28](../../crates/crysirror-qlie/src/adapter/clip.rs#L28) |

## Object and system methods / adapter/dialogs/choice / choice_dialog_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `d1` | d1 | Handled | — | [choice.rs:61](../../crates/crysirror-qlie/src/adapter/dialogs/choice.rs#L61) |
| `d2` | d2 | Handled | — | [choice.rs:61](../../crates/crysirror-qlie/src/adapter/dialogs/choice.rs#L61) |
| `d3` | d3 | Handled | — | [choice.rs:61](../../crates/crysirror-qlie/src/adapter/dialogs/choice.rs#L61) |

## Object and system methods / adapter/files / file_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c` | c | Handled | — | [files.rs:306](../../crates/crysirror-qlie/src/adapter/files.rs#L306) |
| `?l` | ?l | Handled | — | [files.rs:299](../../crates/crysirror-qlie/src/adapter/files.rs#L299) |
| `g` | g | Handled | — | [files.rs:316](../../crates/crysirror-qlie/src/adapter/files.rs#L316) |
| `gl` | gl | Handled | — | [files.rs:316](../../crates/crysirror-qlie/src/adapter/files.rs#L316) |
| `i` | i | Handled | — | [files.rs:291](../../crates/crysirror-qlie/src/adapter/files.rs#L291) |
| `l` | l | Handled | — | [files.rs:180](../../crates/crysirror-qlie/src/adapter/files.rs#L180) |

## Object and system methods / adapter/files / file_method / receiver=kind == "path"

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `a` | a | Handled | — | [files.rs:143](../../crates/crysirror-qlie/src/adapter/files.rs#L143) |
| `d` | d | Handled | — | [files.rs:157](../../crates/crysirror-qlie/src/adapter/files.rs#L157) |
| `?lk` | ?lk | Handled | — | [files.rs:173](../../crates/crysirror-qlie/src/adapter/files.rs#L173) |
| `i` | i | Handled | — | [files.rs:168](../../crates/crysirror-qlie/src/adapter/files.rs#L168) |
| `lk` | lk | Handled | — | [files.rs:172](../../crates/crysirror-qlie/src/adapter/files.rs#L172) |

## Object and system methods / adapter/gesture_guide / gesture_guide_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `mgi` | mgi | Handled | — | [gesture_guide.rs:57](../../crates/crysirror-qlie/src/adapter/gesture_guide.rs#L57) |
| `mgl` | mgl | Handled | — | [gesture_guide.rs:68](../../crates/crysirror-qlie/src/adapter/gesture_guide.rs#L68) |
| `mgp` | mgp | Handled | — | [gesture_guide.rs:87](../../crates/crysirror-qlie/src/adapter/gesture_guide.rs#L87) |

## Object and system methods / adapter/glyph_pictures / glyph_picture_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `glpa` | glpa | Handled | — | [glyph_pictures.rs:336](../../crates/crysirror-qlie/src/adapter/glyph_pictures.rs#L336) |
| `glpf` | glpf | Handled | — | [glyph_pictures.rs:300](../../crates/crysirror-qlie/src/adapter/glyph_pictures.rs#L300) |
| `glpi` | glpi | Handled | — | [glyph_pictures.rs:281](../../crates/crysirror-qlie/src/adapter/glyph_pictures.rs#L281) |
| `glpo` | glpo | Handled | — | [glyph_pictures.rs:290](../../crates/crysirror-qlie/src/adapter/glyph_pictures.rs#L290) |
| `glps` | glps | Handled | — | [glyph_pictures.rs:294](../../crates/crysirror-qlie/src/adapter/glyph_pictures.rs#L294) |
| `gt` | gt | Handled | — | [glyph_pictures.rs:379](../../crates/crysirror-qlie/src/adapter/glyph_pictures.rs#L379) |

## Object and system methods / adapter/image_native / image_native_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `a` | a,alpha,time (): the colour animation's alpha alone, with the same linear calculator as col | Handled | — | [image_native.rs:75](../../crates/crysirror-qlie/src/adapter/image_native.rs#L75) |
| `bc` | bc | Handled | — | [image_native.rs:163](../../crates/crysirror-qlie/src/adapter/image_native.rs#L163) |
| `?a` | ?a | Handled | — | [image_native.rs:86](../../crates/crysirror-qlie/src/adapter/image_native.rs#L86) |
| `?alg` | ?alg | Handled | — | [image_native.rs:102](../../crates/crysirror-qlie/src/adapter/image_native.rs#L102) |
| `?alr` | ?alr | Handled | — | [image_native.rs:130](../../crates/crysirror-qlie/src/adapter/image_native.rs#L130) |
| `?anc` | ?anc | Handled | — | [image_native.rs:109](../../crates/crysirror-qlie/src/adapter/image_native.rs#L109) |
| `?bc` | ?bc (): 1 once the button was clicked, the counter then held at 1; bc () clicks it at its own position | Handled | — | [image_native.rs:155](../../crates/crysirror-qlie/src/adapter/image_native.rs#L155) |
| `?bm` | ?bm | Handled | — | [image_native.rs:120](../../crates/crysirror-qlie/src/adapter/image_native.rs#L120) |
| `?col` | ?col | Handled | — | [image_native.rs:113](../../crates/crysirror-qlie/src/adapter/image_native.rs#L113) |
| `?in` | ?in | Handled | — | [image_native.rs:132](../../crates/crysirror-qlie/src/adapter/image_native.rs#L132) |
| `?l` | ?l | Handled | — | [image_native.rs:149](../../crates/crysirror-qlie/src/adapter/image_native.rs#L149) |
| `?mm` | ?mm | Handled | — | [image_native.rs:125](../../crates/crysirror-qlie/src/adapter/image_native.rs#L125) |
| `?ost` | ?ost | Handled | — | [image_native.rs:139](../../crates/crysirror-qlie/src/adapter/image_native.rs#L139) |
| `?out` | ?out | Handled | — | [image_native.rs:132](../../crates/crysirror-qlie/src/adapter/image_native.rs#L132) |
| `?p2` | ?p2: x, y, priority, scale x/y, the repeat value; ?p3 adds the rotation before the last value | Handled | — | [image_native.rs:54](../../crates/crysirror-qlie/src/adapter/image_native.rs#L54) |
| `?p3` | ?p2: x, y, priority, scale x/y, the repeat value; ?p3 adds the rotation before the last value | Handled | — | [image_native.rs:54](../../crates/crysirror-qlie/src/adapter/image_native.rs#L54) |
| `?ps` | ?ps | Handled | — | [image_native.rs:133](../../crates/crysirror-qlie/src/adapter/image_native.rs#L133) |
| `?sp` | ?sp | Handled | — | [image_native.rs:130](../../crates/crysirror-qlie/src/adapter/image_native.rs#L130) |
| `?tab` | ?tab | Handled | — | [image_native.rs:130](../../crates/crysirror-qlie/src/adapter/image_native.rs#L130) |
| `?tf` | ?tf | Handled | — | [image_native.rs:130](../../crates/crysirror-qlie/src/adapter/image_native.rs#L130) |
| `?v` | ?v | Handled | — | [image_native.rs:145](../../crates/crysirror-qlie/src/adapter/image_native.rs#L145) |
| `?vtn` | ?vtn | Handled | — | [image_native.rs:130](../../crates/crysirror-qlie/src/adapter/image_native.rs#L130) |
| `alr` | alr,v / ?alr (+3113) are kept with the anchor settings | Handled | — | [image_native.rs:98](../../crates/crysirror-qlie/src/adapter/image_native.rs#L98) |
| `p2` | p2 | Handled | — | [image_native.rs:21](../../crates/crysirror-qlie/src/adapter/image_native.rs#L21) |
| `p3` | p3 | Handled | — | [image_native.rs:21](../../crates/crysirror-qlie/src/adapter/image_native.rs#L21) |

## Object and system methods / adapter/input_device / input_device_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `?bsv` | ?bsv | Handled | — | [input_device.rs:131](../../crates/crysirror-qlie/src/adapter/input_device.rs#L131) |
| `?hit` | ?hit | Handled | — | [input_device.rs:116](../../crates/crysirror-qlie/src/adapter/input_device.rs#L116) |
| `?swe` | ?swe | Handled | — | [input_device.rs:131](../../crates/crysirror-qlie/src/adapter/input_device.rs#L131) |
| `bs` | bs | Handled | — | [input_device.rs:117](../../crates/crysirror-qlie/src/adapter/input_device.rs#L117) |
| `bsv` | +174/+178 store two script values; ?bsv returns them | Handled | — | [input_device.rs:122](../../crates/crysirror-qlie/src/adapter/input_device.rs#L122) |
| `i` | i | Handled | — | [input_device.rs:89](../../crates/crysirror-qlie/src/adapter/input_device.rs#L89) |
| `mp` | mp/smp,x,y move the host pointer ( SetCursorPos); without coordinates they answer the pointer position | Handled | — | [input_device.rs:146](../../crates/crysirror-qlie/src/adapter/input_device.rs#L146) |
| `ms` | ms | Handled | — | [input_device.rs:101](../../crates/crysirror-qlie/src/adapter/input_device.rs#L101) |
| `sk` | sk | Handled | — | [input_device.rs:94](../../crates/crysirror-qlie/src/adapter/input_device.rs#L94) |
| `smp` | mp/smp,x,y move the host pointer ( SetCursorPos); without coordinates they answer the pointer position | Handled | — | [input_device.rs:146](../../crates/crysirror-qlie/src/adapter/input_device.rs#L146) |

## Object and system methods / adapter/math / math_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `abs` | abs | Handled | — | [math.rs:187](../../crates/crysirror-qlie/src/adapter/math.rs#L187) |
| `atan` | atan | Handled | — | [math.rs:129](../../crates/crysirror-qlie/src/adapter/math.rs#L129) |
| `col` | col | Handled | — | [math.rs:148](../../crates/crysirror-qlie/src/adapter/math.rs#L148) |
| `cos` | cos | Handled | — | [math.rs:115](../../crates/crysirror-qlie/src/adapter/math.rs#L115) |
| `max` | reduces all supplied operands, retaining signed integer ordering rather than converting them through a float result | Handled | — | [math.rs:92](../../crates/crysirror-qlie/src/adapter/math.rs#L92) |
| `min` | reduces all supplied operands, retaining signed integer ordering rather than converting them through a float result | Handled | — | [math.rs:92](../../crates/crysirror-qlie/src/adapter/math.rs#L92) |
| `pow` | pow | Handled | — | [math.rs:129](../../crates/crysirror-qlie/src/adapter/math.rs#L129) |
| `rnd` | / rnd ->. This is the thread's MT generator, distinct from TABMP's1024-entry Delphi noise ring | Handled | — | [math.rs:71](../../crates/crysirror-qlie/src/adapter/math.rs#L71) |
| `sat` | sat | Handled | — | [math.rs:179](../../crates/crysirror-qlie/src/adapter/math.rs#L179) |
| `sin` | sin | Handled | — | [math.rs:114](../../crates/crysirror-qlie/src/adapter/math.rs#L114) |
| `sqr` | sqr | Handled | — | [math.rs:187](../../crates/crysirror-qlie/src/adapter/math.rs#L187) |
| `sqrt` | sqrt | Handled | — | [math.rs:110](../../crates/crysirror-qlie/src/adapter/math.rs#L110) |
| `tan` | tan | Handled | — | [math.rs:116](../../crates/crysirror-qlie/src/adapter/math.rs#L116) |

## Object and system methods / adapter/math / misc_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `efe` | efe -> (Sysutils.ExtractFileExt): text from the last '.' when it follows the last '\\' or ':'; else empty | Handled | — | [math.rs:217](../../crates/crysirror-qlie/src/adapter/math.rs#L217) |
| `gcd` | gcd | Handled | — | [math.rs:265](../../crates/crysirror-qlie/src/adapter/math.rs#L265) |
| `glpk` | glpk | Handled | — | [math.rs:271](../../crates/crysirror-qlie/src/adapter/math.rs#L271) |
| `gsf` | gsf | Handled | — | [math.rs:283](../../crates/crysirror-qlie/src/adapter/math.rs#L283) |
| `info` | info | Partial | unsupported QLIE host-information key {query} | [math.rs:227](../../crates/crysirror-qlie/src/adapter/math.rs#L227) |
| `tgt` | tgt | Handled | — | [math.rs:299](../../crates/crysirror-qlie/src/adapter/math.rs#L299) |

## Object and system methods / adapter/message / message_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `cc` | cc | Handled | — | [message.rs:825](../../crates/crysirror-qlie/src/adapter/message.rs#L825) |
| `?ap` | ?ap | Handled | — | [message.rs:975](../../crates/crysirror-qlie/src/adapter/message.rs#L975) |
| `?as` | ?as | Handled | — | [message.rs:971](../../crates/crysirror-qlie/src/adapter/message.rs#L971) |
| `?kwb` | ?kwb | Handled | — | [message.rs:988](../../crates/crysirror-qlie/src/adapter/message.rs#L988) |
| `?kwd` | ?kwd | Handled | — | [message.rs:1015](../../crates/crysirror-qlie/src/adapter/message.rs#L1015) |
| `?kwe` | ?kwe | Handled | — | [message.rs:989](../../crates/crysirror-qlie/src/adapter/message.rs#L989) |
| `?kwl` | ?kwl | Handled | — | [message.rs:994](../../crates/crysirror-qlie/src/adapter/message.rs#L994) |
| `?mc` | ?mc | Handled | — | [message.rs:1037](../../crates/crysirror-qlie/src/adapter/message.rs#L1037) |
| `?ns` | ?ns | Handled | — | [message.rs:998](../../crates/crysirror-qlie/src/adapter/message.rs#L998) |
| `?nsw` | ?nsw | Handled | — | [message.rs:985](../../crates/crysirror-qlie/src/adapter/message.rs#L985) |
| `?tda` | ?tda | Handled | — | [message.rs:892](../../crates/crysirror-qlie/src/adapter/message.rs#L892) |
| `?tlt` | ?tlt | Handled | — | [message.rs:1015](../../crates/crysirror-qlie/src/adapter/message.rs#L1015) |
| `?tmg` | ?tmg | Handled | — | [message.rs:880](../../crates/crysirror-qlie/src/adapter/message.rs#L880) |
| `?tp` | ?tp | Handled | — | [message.rs:867](../../crates/crysirror-qlie/src/adapter/message.rs#L867) |
| `?ts` | ?ts | Handled | — | [message.rs:1024](../../crates/crysirror-qlie/src/adapter/message.rs#L1024) |
| `ap` | ap | Handled | — | [message.rs:961](../../crates/crysirror-qlie/src/adapter/message.rs#L961) |
| `as` | as | Handled | — | [message.rs:913](../../crates/crysirror-qlie/src/adapter/message.rs#L913) |
| `kwb` | kwb | Handled | — | [message.rs:931](../../crates/crysirror-qlie/src/adapter/message.rs#L931) |
| `kwd` | kwd,v (+3752) and tlt,v (, +3749) are kept settings | Handled | — | [message.rs:1003](../../crates/crysirror-qlie/src/adapter/message.rs#L1003) |
| `kwe` | kwe | Handled | — | [message.rs:931](../../crates/crysirror-qlie/src/adapter/message.rs#L931) |
| `kwl` | kwl | Handled | — | [message.rs:943](../../crates/crysirror-qlie/src/adapter/message.rs#L943) |
| `mc` | mc | Handled | — | [message.rs:1029](../../crates/crysirror-qlie/src/adapter/message.rs#L1029) |
| `n` | n | Handled | — | [message.rs:698](../../crates/crysirror-qlie/src/adapter/message.rs#L698) |
| `ns` | ns | Handled | — | [message.rs:952](../../crates/crysirror-qlie/src/adapter/message.rs#L952) |
| `nsw` | nsw | Handled | — | [message.rs:922](../../crates/crysirror-qlie/src/adapter/message.rs#L922) |
| `o` | o | Handled | — | [message.rs:698](../../crates/crysirror-qlie/src/adapter/message.rs#L698) |
| `sk` | sk | Handled | — | [message.rs:1029](../../crates/crysirror-qlie/src/adapter/message.rs#L1029) |
| `t` | t | Handled | — | [message.rs:698](../../crates/crysirror-qlie/src/adapter/message.rs#L698) |
| `tlt` | kwd,v (+3752) and tlt,v (, +3749) are kept settings | Handled | — | [message.rs:1003](../../crates/crysirror-qlie/src/adapter/message.rs#L1003) |
| `tmg` | tmg | Handled | — | [message.rs:904](../../crates/crysirror-qlie/src/adapter/message.rs#L904) |
| `tp` | tp | Handled | — | [message.rs:857](../../crates/crysirror-qlie/src/adapter/message.rs#L857) |
| `ts` | ts | Handled | — | [message.rs:839](../../crates/crysirror-qlie/src/adapter/message.rs#L839) |

## Object and system methods / adapter/misc_native / misc_native_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `cfe` | cfe | Handled | — | [misc_native.rs:258](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L258) |
| `?lng` | ?lng | Handled | — | [misc_native.rs:295](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L295) |
| `?now` | ?now | Handled | — | [misc_native.rs:336](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L336) |
| `bsno` | bsno | Handled | — | [misc_native.rs:337](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L337) |
| `code` | code,text,mode,seed,key: mode 0 encodes, otherwise decodes; a zero seed is 0xC4 () | Handled | — | [misc_native.rs:320](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L320) |
| `crc` | crc,text: over the UTF-16 bytes, IntToHex(v, 4) | Handled | — | [misc_native.rs:263](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L263) |
| `efn` | efn | Handled | — | [misc_native.rs:250](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L250) |
| `exct` | ShellExecute "open" maps to the host viewer for scoped documents. The older exct spelling also sends web links to the U… | Partial | QLIE shell arguments are unsupported / QLIE unsupported document scheme | [misc_native.rs:307](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L307) |
| `exec` | ShellExecute "open" maps to the host viewer for scoped documents. The older exct spelling also sends web links to the U… | Partial | QLIE shell arguments are unsupported / QLIE unsupported document scheme | [misc_native.rs:307](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L307) |
| `exp` | exp | Handled | — | [misc_native.rs:254](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L254) |
| `fid` | fid | Handled | — | [misc_native.rs:337](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L337) |
| `fkey` | fkey answers only when an external key object was attached (engine+324, set by the online activation path); never here | Empty handler | Original no-op status not established | [misc_native.rs:304](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L304) |
| `fsha` | fsha | Handled | — | [misc_native.rs:337](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L337) |
| `gfe` | gfe | Handled | — | [misc_native.rs:337](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L337) |
| `id` | id (): a fresh GUID mixed by , four 8-digit words | Handled | — | [misc_native.rs:279](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L279) |
| `lng` | lng | Handled | — | [misc_native.rs:295](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L295) |
| `now` | now | Handled | — | [misc_native.rs:336](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L336) |
| `ptof` | ptof | Handled | — | [misc_native.rs:335](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L335) |
| `tsha` | tsha,text () hashes as many bytes of the UTF-16 buffer as the string has characters, i.e. the first half of its code un… | Handled | — | [misc_native.rs:270](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L270) |

## Object and system methods / adapter/native_wait / wait_statement

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `btn` | btn | Handled | — | [native_wait.rs:101](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L101) |
| `msg` | msg | Handled | — | [native_wait.rs:100](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L100) |
| `sndt` | sndt | Handled | — | [native_wait.rs:89](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L89) |
| `time` | time | Handled | — | [native_wait.rs:74](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L74) |
| `wav` | wav | Handled | — | [native_wait.rs:96](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L96) |

## Object and system methods / adapter/objects / object_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `d` | d | Handled | — | [objects.rs:3098](../../crates/crysirror-qlie/src/adapter/objects.rs#L3098) |
| `e` | e | Handled | — | [objects.rs:3098](../../crates/crysirror-qlie/src/adapter/objects.rs#L3098) |
| `dc` | dc | Handled | — | [objects.rs:2979](../../crates/crysirror-qlie/src/adapter/objects.rs#L2979) |
| `?ck` | ?ck | Handled | Guard: matches!(kind.as_str(), "btn" \\| "sbtn") | [objects.rs:2229](../../crates/crysirror-qlie/src/adapter/objects.rs#L2229) |
| `?dc` | ?dc | Handled | — | [objects.rs:3289](../../crates/crysirror-qlie/src/adapter/objects.rs#L3289) |
| `?e` | ?e | Handled | — | [objects.rs:3044](../../crates/crysirror-qlie/src/adapter/objects.rs#L3044) |
| `?exv` | ?exv | Handled | — | [objects.rs:3220](../../crates/crysirror-qlie/src/adapter/objects.rs#L3220) |
| `?lk` | ?lk | Handled | — | [objects.rs:2241](../../crates/crysirror-qlie/src/adapter/objects.rs#L2241) |
| `?m` | ?m | Handled | — | [objects.rs:3024](../../crates/crysirror-qlie/src/adapter/objects.rs#L3024) |
| `?mi` | ?mi | Handled | — | [objects.rs:2940](../../crates/crysirror-qlie/src/adapter/objects.rs#L2940) |
| `?nt` | ?nt | Handled | Guard: kind == "snd" | [objects.rs:2723](../../crates/crysirror-qlie/src/adapter/objects.rs#L2723) |
| `?p` | ?p | Handled | Guard: kind == "snd" | [objects.rs:3073](../../crates/crysirror-qlie/src/adapter/objects.rs#L3073) |
| `?p4` | ?p4 | Handled | Guard: kind != "snd" | [objects.rs:2918](../../crates/crysirror-qlie/src/adapter/objects.rs#L2918) |
| `?pri` | ?pri | Handled | Guard: kind != "snd" | [objects.rs:2872](../../crates/crysirror-qlie/src/adapter/objects.rs#L2872) |
| `?sc` | ?sc | Handled | Guard: kind != "snd" | [objects.rs:2255](../../crates/crysirror-qlie/src/adapter/objects.rs#L2255) |
| `?sk` | ?sk -> : decoder stream position, rounded ms | Handled | Guard: kind == "snd" | [objects.rs:2713](../../crates/crysirror-qlie/src/adapter/objects.rs#L2713) |
| `?tt` | ?tt | Handled | Guard: kind == "snd" | [objects.rs:2723](../../crates/crysirror-qlie/src/adapter/objects.rs#L2723) |
| `?ui` | ?ui | Handled | — | [objects.rs:3010](../../crates/crysirror-qlie/src/adapter/objects.rs#L3010) |
| `?us` | ?us | Handled | — | [objects.rs:3010](../../crates/crysirror-qlie/src/adapter/objects.rs#L3010) |
| `?v` | ?v | Handled | Guard: kind == "snd" | [objects.rs:3202](../../crates/crysirror-qlie/src/adapter/objects.rs#L3202) |
| `?wh` | ?wh -> /: the image's canvas width and height | Handled | Guard: kind != "snd" | [objects.rs:2909](../../crates/crysirror-qlie/src/adapter/objects.rs#L2909) |
| `?wim` | ?wim | Handled | Guard: kind != "snd" | [objects.rs:2274](../../crates/crysirror-qlie/src/adapter/objects.rs#L2274) |
| `alg` | alg | Handled | — | [objects.rs:2831](../../crates/crysirror-qlie/src/adapter/objects.rs#L2831) |
| `alg2` | alg2 | Handled | — | [objects.rs:2831](../../crates/crysirror-qlie/src/adapter/objects.rs#L2831) |
| `anc` | anc,obj: +132 anchor object reference (type 2); any other argument type is the native type error | Handled | — | [objects.rs:2883](../../crates/crysirror-qlie/src/adapter/objects.rs#L2883) |
| `bm` | bm | Handled | — | [objects.rs:3047](../../crates/crysirror-qlie/src/adapter/objects.rs#L3047) |
| `ck` | ck | Handled | Guard: matches!(kind.as_str(), "btn" \\| "sbtn") | [objects.rs:2199](../../crates/crysirror-qlie/src/adapter/objects.rs#L2199) |
| `cm` | cm | Handled | — | [objects.rs:3350](../../crates/crysirror-qlie/src/adapter/objects.rs#L3350) |
| `col` | col | Handled | — | [objects.rs:3252](../../crates/crysirror-qlie/src/adapter/objects.rs#L3252) |
| `ds` | ds | Handled | — | [objects.rs:3300](../../crates/crysirror-qlie/src/adapter/objects.rs#L3300) |
| `exr` | exr | Handled | — | [objects.rs:3213](../../crates/crysirror-qlie/src/adapter/objects.rs#L3213) |
| `exv` | exv | Handled | — | [objects.rs:3220](../../crates/crysirror-qlie/src/adapter/objects.rs#L3220) |
| `fo` | fo: per-channel filter stages (), applied by the next playback through a prepared shared PCM chain | Handled | Guard: kind == "snd" | [objects.rs:2649](../../crates/crysirror-qlie/src/adapter/objects.rs#L2649) |
| `g` | g | Handled | — | [objects.rs:3248](../../crates/crysirror-qlie/src/adapter/objects.rs#L3248) |
| `g2` | g2 | Handled | — | [objects.rs:2840](../../crates/crysirror-qlie/src/adapter/objects.rs#L2840) |
| `hs` | hs | Handled | — | [objects.rs:3300](../../crates/crysirror-qlie/src/adapter/objects.rs#L3300) |
| `i` | i | Handled | — | [objects.rs:2286](../../crates/crysirror-qlie/src/adapter/objects.rs#L2286) |
| `in` | in: object input group at +3053 (omitted -> 255; movie -> ) | Handled | — | [objects.rs:2950](../../crates/crysirror-qlie/src/adapter/objects.rs#L2950) |
| `l` | l | Handled | — | [objects.rs:2303](../../crates/crysirror-qlie/src/adapter/objects.rs#L2303) |
| `li` | li | Handled | — | [objects.rs:2485](../../crates/crysirror-qlie/src/adapter/objects.rs#L2485) |
| `lk` | lk | Handled | — | [objects.rs:3160](../../crates/crysirror-qlie/src/adapter/objects.rs#L3160) |
| `ls` | ls | Handled | — | [objects.rs:2498](../../crates/crysirror-qlie/src/adapter/objects.rs#L2498) |
| `m` | m | Handled | — | [objects.rs:3114](../../crates/crysirror-qlie/src/adapter/objects.rs#L3114) |
| `mi` | mi | Handled | — | [objects.rs:2931](../../crates/crysirror-qlie/src/adapter/objects.rs#L2931) |
| `midx` | midx | Handled | — | [objects.rs:3035](../../crates/crysirror-qlie/src/adapter/objects.rs#L3035) |
| `mm` | mm | Handled | — | [objects.rs:3338](../../crates/crysirror-qlie/src/adapter/objects.rs#L3338) |
| `ost` | ost,on,start,length (): sound-synchronised timeline; ?ost returns them ( pushes the flag only when set) | Handled | Guard: kind != "snd" | [objects.rs:2846](../../crates/crysirror-qlie/src/adapter/objects.rs#L2846) |
| `out` | out: object display group (omitted -> 255; movie -> ) | Handled | — | [objects.rs:2963](../../crates/crysirror-qlie/src/adapter/objects.rs#L2963) |
| `p` | p | Handled | Guard: kind == "snd" | [objects.rs:2629](../../crates/crysirror-qlie/src/adapter/objects.rs#L2629) |
| `p2` | p2 | Handled | Guard: kind == "snd" | [objects.rs:2629](../../crates/crysirror-qlie/src/adapter/objects.rs#L2629) |
| `p4` | p4 | Handled | — | [objects.rs:2778](../../crates/crysirror-qlie/src/adapter/objects.rs#L2778) |
| `pan` | pan | Handled | Guard: kind == "snd" | [objects.rs:2697](../../crates/crysirror-qlie/src/adapter/objects.rs#L2697) |
| `pp` | pp | Handled | — | [objects.rs:3059](../../crates/crysirror-qlie/src/adapter/objects.rs#L3059) |
| `pri` | pri/?pri: wrapper +20 update group (see render) | Handled | Guard: kind != "snd" | [objects.rs:2864](../../crates/crysirror-qlie/src/adapter/objects.rs#L2864) |
| `ps` | ps | Handled | — | [objects.rs:2986](../../crates/crysirror-qlie/src/adapter/objects.rs#L2986) |
| `s` | s | Handled | Guard: kind == "snd" | [objects.rs:2611](../../crates/crysirror-qlie/src/adapter/objects.rs#L2611) |
| `sc` | sc | Handled | Guard: kind != "snd" | [objects.rs:2245](../../crates/crysirror-qlie/src/adapter/objects.rs#L2245) |
| `sk` | sk | Handled | Guard: kind == "snd" | [objects.rs:2659](../../crates/crysirror-qlie/src/adapter/objects.rs#L2659) |
| `skp` | skp | Handled | — | [objects.rs:3152](../../crates/crysirror-qlie/src/adapter/objects.rs#L3152) |
| `sp` | sp | Handled | — | [objects.rs:3350](../../crates/crysirror-qlie/src/adapter/objects.rs#L3350) |
| `tab` | tab | Handled | — | [objects.rs:3350](../../crates/crysirror-qlie/src/adapter/objects.rs#L3350) |
| `tf` | tf | Handled | — | [objects.rs:3350](../../crates/crysirror-qlie/src/adapter/objects.rs#L3350) |
| `tt` | tt | Handled | Guard: kind == "theora" | [objects.rs:2765](../../crates/crysirror-qlie/src/adapter/objects.rs#L2765) |
| `ui` | ui | Handled | — | [objects.rs:3328](../../crates/crysirror-qlie/src/adapter/objects.rs#L3328) |
| `us` | us | Handled | — | [objects.rs:3328](../../crates/crysirror-qlie/src/adapter/objects.rs#L3328) |
| `v` | v | Handled | Guard: kind == "snd" | [objects.rs:3187](../../crates/crysirror-qlie/src/adapter/objects.rs#L3187) |
| `vtn` | vtn | Handled | — | [objects.rs:3350](../../crates/crysirror-qlie/src/adapter/objects.rs#L3350) |
| `wim` | wim | Handled | Guard: kind != "snd" | [objects.rs:2267](../../crates/crysirror-qlie/src/adapter/objects.rs#L2267) |

## Object and system methods / adapter/objects / object_method / receiver=kind == "cfg"

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `faa` | faa | Handled | — | [objects.rs:1095](../../crates/crysirror-qlie/src/adapter/objects.rs#L1095) |
| `faa2` | faa2 | Handled | — | [objects.rs:1095](../../crates/crysirror-qlie/src/adapter/objects.rs#L1095) |
| `?blt` | ?blt | Handled | — | [objects.rs:796](../../crates/crysirror-qlie/src/adapter/objects.rs#L796) |
| `?cm` | ?cm | Handled | — | [objects.rs:796](../../crates/crysirror-qlie/src/adapter/objects.rs#L796) |
| `?cs` | ?cs | Handled | — | [objects.rs:796](../../crates/crysirror-qlie/src/adapter/objects.rs#L796) |
| `?cv` | +4B8/+5B8/+7B8 per-voice volume, mute and the third bank | Handled | — | [objects.rs:982](../../crates/crysirror-qlie/src/adapter/objects.rs#L982) |
| `?cvi` | +4B8/+5B8/+7B8 per-voice volume, mute and the third bank | Handled | — | [objects.rs:982](../../crates/crysirror-qlie/src/adapter/objects.rs#L982) |
| `?cvm` | +4B8/+5B8/+7B8 per-voice volume, mute and the third bank | Handled | — | [objects.rs:982](../../crates/crysirror-qlie/src/adapter/objects.rs#L982) |
| `?cvv` | +4B8/+5B8/+7B8 per-voice volume, mute and the third bank | Handled | — | [objects.rs:982](../../crates/crysirror-qlie/src/adapter/objects.rs#L982) |
| `?faa` | ?faa | Handled | — | [objects.rs:1134](../../crates/crysirror-qlie/src/adapter/objects.rs#L1134) |
| `?fdm` | ?fdm | Handled | — | [objects.rs:796](../../crates/crysirror-qlie/src/adapter/objects.rs#L796) |
| `?fn` | ?fn | Handled | — | [objects.rs:1109](../../crates/crysirror-qlie/src/adapter/objects.rs#L1109) |
| `?fps` | ?fps | Handled | — | [objects.rs:796](../../crates/crysirror-qlie/src/adapter/objects.rs#L796) |
| `?fs` | ?fs | Handled | — | [objects.rs:831](../../crates/crysirror-qlie/src/adapter/objects.rs#L831) |
| `?fsc` | ?fsc | Handled | — | [objects.rs:1109](../../crates/crysirror-qlie/src/adapter/objects.rs#L1109) |
| `?fst` | ?fst | Handled | — | [objects.rs:1109](../../crates/crysirror-qlie/src/adapter/objects.rs#L1109) |
| `?gim` | ?gim | Handled | — | [objects.rs:796](../../crates/crysirror-qlie/src/adapter/objects.rs#L796) |
| `?il` | ?il | Handled | — | [objects.rs:856](../../crates/crysirror-qlie/src/adapter/objects.rs#L856) |
| `?ma` | ?ma | Handled | — | [objects.rs:890](../../crates/crysirror-qlie/src/adapter/objects.rs#L890) |
| `?ma2` | ?ma2 | Handled | — | [objects.rs:890](../../crates/crysirror-qlie/src/adapter/objects.rs#L890) |
| `?mcw` | ?mcw | Handled | — | [objects.rs:1062](../../crates/crysirror-qlie/src/adapter/objects.rs#L1062) |
| `?md` | ?md | Handled | — | [objects.rs:796](../../crates/crysirror-qlie/src/adapter/objects.rs#L796) |
| `?ms` | ?ms | Handled | — | [objects.rs:1062](../../crates/crysirror-qlie/src/adapter/objects.rs#L1062) |
| `?mtw` | ?mtw | Handled | — | [objects.rs:1062](../../crates/crysirror-qlie/src/adapter/objects.rs#L1062) |
| `?sb` | ?sb | Handled | — | [objects.rs:796](../../crates/crysirror-qlie/src/adapter/objects.rs#L796) |
| `?sfs` | ?sfs | Handled | — | [objects.rs:796](../../crates/crysirror-qlie/src/adapter/objects.rs#L796) |
| `?sm` | ?sm | Handled | — | [objects.rs:796](../../crates/crysirror-qlie/src/adapter/objects.rs#L796) |
| `?vtm` | ?vtm | Handled | — | [objects.rs:918](../../crates/crysirror-qlie/src/adapter/objects.rs#L918) |
| `?vtv` | ?vtv | Handled | — | [objects.rs:918](../../crates/crysirror-qlie/src/adapter/objects.rs#L918) |
| `cvi` | +4B8/+5B8/+7B8 per-voice volume, mute and the third bank | Handled | — | [objects.rs:982](../../crates/crysirror-qlie/src/adapter/objects.rs#L982) |
| `cvm` | +4B8/+5B8/+7B8 per-voice volume, mute and the third bank | Handled | — | [objects.rs:982](../../crates/crysirror-qlie/src/adapter/objects.rs#L982) |
| `cvv` | +4B8/+5B8/+7B8 per-voice volume, mute and the third bank | Handled | — | [objects.rs:982](../../crates/crysirror-qlie/src/adapter/objects.rs#L982) |
| `fn` | fn | Handled | — | [objects.rs:1079](../../crates/crysirror-qlie/src/adapter/objects.rs#L1079) |
| `fn2` | fn2 | Handled | — | [objects.rs:1079](../../crates/crysirror-qlie/src/adapter/objects.rs#L1079) |
| `fnl` | fnl | Handled | — | [objects.rs:1147](../../crates/crysirror-qlie/src/adapter/objects.rs#L1147) |
| `fs` | fs | Handled | — | [objects.rs:807](../../crates/crysirror-qlie/src/adapter/objects.rs#L807) |
| `fsc` | fsc | Handled | — | [objects.rs:1095](../../crates/crysirror-qlie/src/adapter/objects.rs#L1095) |
| `fsc2` | fsc2 | Handled | — | [objects.rs:1095](../../crates/crysirror-qlie/src/adapter/objects.rs#L1095) |
| `fst` | fst | Handled | — | [objects.rs:1095](../../crates/crysirror-qlie/src/adapter/objects.rs#L1095) |
| `fst2` | fst2 | Handled | — | [objects.rs:1095](../../crates/crysirror-qlie/src/adapter/objects.rs#L1095) |
| `il` | il | Handled | — | [objects.rs:845](../../crates/crysirror-qlie/src/adapter/objects.rs#L845) |
| `ma` | ma | Handled | — | [objects.rs:868](../../crates/crysirror-qlie/src/adapter/objects.rs#L868) |
| `ma2` | ma2 | Handled | — | [objects.rs:868](../../crates/crysirror-qlie/src/adapter/objects.rs#L868) |
| `mcw` | mcw | Handled | — | [objects.rs:1054](../../crates/crysirror-qlie/src/adapter/objects.rs#L1054) |
| `ms` | ms | Handled | — | [objects.rs:1054](../../crates/crysirror-qlie/src/adapter/objects.rs#L1054) |
| `mtw` | mtw | Handled | — | [objects.rs:1054](../../crates/crysirror-qlie/src/adapter/objects.rs#L1054) |
| `smr` | smr | Handled | — | [objects.rs:807](../../crates/crysirror-qlie/src/adapter/objects.rs#L807) |
| `vtm` | vtm | Handled | — | [objects.rs:954](../../crates/crysirror-qlie/src/adapter/objects.rs#L954) |
| `vtv` | vtv | Handled | — | [objects.rs:933](../../crates/crysirror-qlie/src/adapter/objects.rs#L933) |

## Object and system methods / adapter/objects / object_method / receiver=kind == "dat"

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c` | c | Handled | — | [objects.rs:1523](../../crates/crysirror-qlie/src/adapter/objects.rs#L1523) |
| `d` | d | Handled | — | [objects.rs:1509](../../crates/crysirror-qlie/src/adapter/objects.rs#L1509) |
| `?g` | ?g | Handled | — | [objects.rs:1537](../../crates/crysirror-qlie/src/adapter/objects.rs#L1537) |
| `?gd` | ?gd | Handled | — | [objects.rs:1537](../../crates/crysirror-qlie/src/adapter/objects.rs#L1537) |
| `cp` | Copy a value | Handled | — | [objects.rs:1513](../../crates/crysirror-qlie/src/adapter/objects.rs#L1513) |
| `g` | g | Handled | — | [objects.rs:1537](../../crates/crysirror-qlie/src/adapter/objects.rs#L1537) |
| `gd` | gd | Handled | — | [objects.rs:1537](../../crates/crysirror-qlie/src/adapter/objects.rs#L1537) |
| `l` | l | Handled | — | [objects.rs:1504](../../crates/crysirror-qlie/src/adapter/objects.rs#L1504) |
| `s` | s | Handled | — | [objects.rs:1491](../../crates/crysirror-qlie/src/adapter/objects.rs#L1491) |

## Object and system methods / adapter/objects / object_method / receiver=kind == "inp"

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `?mge` | ?mge | Handled | — | [objects.rs:1964](../../crates/crysirror-qlie/src/adapter/objects.rs#L1964) |
| `?mgp` | ?mgp,flag (): press xy, pointer xy, drag buttons (drag-masked when flag is 1) and the eight-way gesture direction (-1 w… | Handled | — | [objects.rs:1954](../../crates/crysirror-qlie/src/adapter/objects.rs#L1954) |
| `?mp` | ?mp | Handled | — | [objects.rs:1973](../../crates/crysirror-qlie/src/adapter/objects.rs#L1973) |
| `?mw` | ?mw | Handled | — | [objects.rs:1926](../../crates/crysirror-qlie/src/adapter/objects.rs#L1926) |
| `?sc` | ?sc | Handled | — | [objects.rs:2075](../../crates/crysirror-qlie/src/adapter/objects.rs#L2075) |
| `?swp` | ?swp,masked -> (shared pointer_swipe tracker) | Handled | — | [objects.rs:1940](../../crates/crysirror-qlie/src/adapter/objects.rs#L1940) |
| `gbc` | gbc | Handled | — | [objects.rs:1977](../../crates/crysirror-qlie/src/adapter/objects.rs#L1977) |
| `gsc` | gsc | Handled | — | [objects.rs:1977](../../crates/crysirror-qlie/src/adapter/objects.rs#L1977) |
| `k2` | k2,code...: every active code (at most 16) in argument order; kl2,first,last scans a code range, where codes the host c… | Handled | — | [objects.rs:2116](../../crates/crysirror-qlie/src/adapter/objects.rs#L2116) |
| `kl` | Early QLIE kl[,mode...]: scans VK 0..=0xFF (skipping Shift/Ctrl/Alt VKs 0x10..=0x12) per mode and stores up to 16 activ… | Handled | — | [objects.rs:2143](../../crates/crysirror-qlie/src/adapter/objects.rs#L2143) |
| `kl2` | k2,code...: every active code (at most 16) in argument order; kl2,first,last scans a code range, where codes the host c… | Handled | — | [objects.rs:2116](../../crates/crysirror-qlie/src/adapter/objects.rs#L2116) |
| `mge` | mge,v only stores +424 for ?mge; scripts poll ?mgp | Handled | — | [objects.rs:2067](../../crates/crysirror-qlie/src/adapter/objects.rs#L2067) |
| `sc` | sc | Handled | — | [objects.rs:2075](../../crates/crysirror-qlie/src/adapter/objects.rs#L2075) |
| `swe` | swe,mask[,inertia]: stores +428/+432 (inertia defaults to 1) | Handled | — | [objects.rs:2058](../../crates/crysirror-qlie/src/adapter/objects.rs#L2058) |
| `swp` | swp,1 -> clears the swipe latch and velocity | Handled | — | [objects.rs:1933](../../crates/crysirror-qlie/src/adapter/objects.rs#L1933) |

## Object and system methods / adapter/objects / object_method / receiver=kind == "rep"

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `a` | a | Partial | unsupported QLIE replacement mode {mode} | [objects.rs:1555](../../crates/crysirror-qlie/src/adapter/objects.rs#L1555) |
| `d` | d | Handled | — | [objects.rs:1593](../../crates/crysirror-qlie/src/adapter/objects.rs#L1593) |
| `?c` | ?c | Handled | — | [objects.rs:1610](../../crates/crysirror-qlie/src/adapter/objects.rs#L1610) |
| `?g` | ?g | Handled | — | [objects.rs:1613](../../crates/crysirror-qlie/src/adapter/objects.rs#L1613) |
| `?lk` | Native exposes the enabled byte here, despite the name ?lk | Handled | — | [objects.rs:1612](../../crates/crysirror-qlie/src/adapter/objects.rs#L1612) |
| `et` | et | Handled | — | [objects.rs:1607](../../crates/crysirror-qlie/src/adapter/objects.rs#L1607) |
| `i` | i | Handled | — | [objects.rs:1600](../../crates/crysirror-qlie/src/adapter/objects.rs#L1600) |
| `lk` | lk | Handled | — | [objects.rs:1554](../../crates/crysirror-qlie/src/adapter/objects.rs#L1554) |
| `nt` | nt | Handled | — | [objects.rs:1607](../../crates/crysirror-qlie/src/adapter/objects.rs#L1607) |

## Object and system methods / adapter/objects / object_method / receiver=kind == "skey"

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `a` | a | Handled | — | [objects.rs:1675](../../crates/crysirror-qlie/src/adapter/objects.rs#L1675) |
| `d` | d,code () removes one binding | Handled | — | [objects.rs:1688](../../crates/crysirror-qlie/src/adapter/objects.rs#L1688) |
| `dc` | dc,n (+30): the sound channel of the key-click effect, clamped to the manager's channel range (64 slots here) | Handled | — | [objects.rs:1695](../../crates/crysirror-qlie/src/adapter/objects.rs#L1695) |
| `?lk` | ?lk | Handled | — | [objects.rs:1674](../../crates/crysirror-qlie/src/adapter/objects.rs#L1674) |
| `i` | i | Handled | — | [objects.rs:1669](../../crates/crysirror-qlie/src/adapter/objects.rs#L1669) |
| `lk` | lk | Handled | — | [objects.rs:1673](../../crates/crysirror-qlie/src/adapter/objects.rs#L1673) |

## Object and system methods / adapter/objects / object_method / receiver=kind == "sys"

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `?ap` | ?ap | Handled | — | [objects.rs:1766](../../crates/crysirror-qlie/src/adapter/objects.rs#L1766) |
| `?fcs` | ?fcs | Handled | — | [objects.rs:1831](../../crates/crysirror-qlie/src/adapter/objects.rs#L1831) |
| `?gs` | ?gs returns the configured game screen width/height | Handled | — | [objects.rs:1881](../../crates/crysirror-qlie/src/adapter/objects.rs#L1881) |
| `?in` | ?in | Handled | — | [objects.rs:1866](../../crates/crysirror-qlie/src/adapter/objects.rs#L1866) |
| `?lk` | ?lk | Handled | — | [objects.rs:1885](../../crates/crysirror-qlie/src/adapter/objects.rs#L1885) |
| `?lkc` | ?lkc | Handled | — | [objects.rs:1885](../../crates/crysirror-qlie/src/adapter/objects.rs#L1885) |
| `?mrd` | ?mrd | Handled | — | [objects.rs:1730](../../crates/crysirror-qlie/src/adapter/objects.rs#L1730) |
| `?mt` | ?mt | Handled | — | [objects.rs:1763](../../crates/crysirror-qlie/src/adapter/objects.rs#L1763) |
| `?n` | ?n | Handled | — | [objects.rs:1811](../../crates/crysirror-qlie/src/adapter/objects.rs#L1811) |
| `?p` | ?p | Handled | — | [objects.rs:1885](../../crates/crysirror-qlie/src/adapter/objects.rs#L1885) |
| `?skp` | skp and ?skp both answer the skip flag ( LABEL_48) | Handled | — | [objects.rs:1713](../../crates/crysirror-qlie/src/adapter/objects.rs#L1713) |
| `?sr` | ?sr | Handled | — | [objects.rs:1831](../../crates/crysirror-qlie/src/adapter/objects.rs#L1831) |
| `?tef` | ?tef | Handled | — | [objects.rs:1852](../../crates/crysirror-qlie/src/adapter/objects.rs#L1852) |
| `?ver` | ?ver returns the build string literal and 1 () | Handled | — | [objects.rs:1876](../../crates/crysirror-qlie/src/adapter/objects.rs#L1876) |
| `ap` | ap | Handled | — | [objects.rs:1760](../../crates/crysirror-qlie/src/adapter/objects.rs#L1760) |
| `dskp` | dskp | Handled | — | [objects.rs:1709](../../crates/crysirror-qlie/src/adapter/objects.rs#L1709) |
| `eve` | eve | Partial | unsupported QLIE system event {} | [objects.rs:1748](../../crates/crysirror-qlie/src/adapter/objects.rs#L1748) |
| `fcs` | sr stores a raw @@label () at system+28; fcs stores the form-close save filename at system+32 | Handled | — | [objects.rs:1827](../../crates/crysirror-qlie/src/adapter/objects.rs#L1827) |
| `in` | in/?in: the global input mask at system+364. The constructor default is ; an omitted argument | Handled | — | [objects.rs:1860](../../crates/crysirror-qlie/src/adapter/objects.rs#L1860) |
| `lk` | lk | Handled | — | [objects.rs:1822](../../crates/crysirror-qlie/src/adapter/objects.rs#L1822) |
| `lkc` | lkc | Handled | — | [objects.rs:1822](../../crates/crysirror-qlie/src/adapter/objects.rs#L1822) |
| `n` | n stores seven save-metadata strings with [...] tags removed (); n2,i,s stores one raw (i <= 6) | Handled | — | [objects.rs:1778](../../crates/crysirror-qlie/src/adapter/objects.rs#L1778) |
| `n2` | n2 | Handled | — | [objects.rs:1802](../../crates/crysirror-qlie/src/adapter/objects.rs#L1802) |
| `p` | p | Handled | — | [objects.rs:1822](../../crates/crysirror-qlie/src/adapter/objects.rs#L1822) |
| `skp` | skp and ?skp both answer the skip flag ( LABEL_48) | Handled | — | [objects.rs:1713](../../crates/crysirror-qlie/src/adapter/objects.rs#L1713) |
| `sr` | sr stores a raw @@label () at system+28; fcs stores the form-close save filename at system+32 | Handled | — | [objects.rs:1827](../../crates/crysirror-qlie/src/adapter/objects.rs#L1827) |
| `tef` | tef: thumbnail effect mode/x/y at system+412..420, applied by to the save thumbnail | Handled | — | [objects.rs:1842](../../crates/crysirror-qlie/src/adapter/objects.rs#L1842) |
| `tz` | tz | Handled | — | [objects.rs:1822](../../crates/crysirror-qlie/src/adapter/objects.rs#L1822) |

## Object and system methods / adapter/objects / object_method / receiver=kind == "timer"

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `d` | d | Handled | — | [objects.rs:1461](../../crates/crysirror-qlie/src/adapter/objects.rs#L1461) |
| `e` | e | Handled | — | [objects.rs:1458](../../crates/crysirror-qlie/src/adapter/objects.rs#L1458) |
| `?e` | ?e | Handled | — | [objects.rs:1465](../../crates/crysirror-qlie/src/adapter/objects.rs#L1465) |
| `?in` | ?in | Handled | — | [objects.rs:1478](../../crates/crysirror-qlie/src/adapter/objects.rs#L1478) |
| `?l` | ?l | Handled | — | [objects.rs:1441](../../crates/crysirror-qlie/src/adapter/objects.rs#L1441) |
| `?out` | ?out | Handled | — | [objects.rs:1484](../../crates/crysirror-qlie/src/adapter/objects.rs#L1484) |
| `?t` | ?t | Handled | — | [objects.rs:1457](../../crates/crysirror-qlie/src/adapter/objects.rs#L1457) |
| `?tt` | ?tt | Handled | — | [objects.rs:1473](../../crates/crysirror-qlie/src/adapter/objects.rs#L1473) |
| `i` | i | Handled | — | [objects.rs:1431](../../crates/crysirror-qlie/src/adapter/objects.rs#L1431) |
| `in` | in | Handled | — | [objects.rs:1474](../../crates/crysirror-qlie/src/adapter/objects.rs#L1474) |
| `l` | l | Handled | — | [objects.rs:1434](../../crates/crysirror-qlie/src/adapter/objects.rs#L1434) |
| `out` | +29 output group mask ( default 0xFF) | Handled | — | [objects.rs:1480](../../crates/crysirror-qlie/src/adapter/objects.rs#L1480) |
| `t` | t | Handled | — | [objects.rs:1452](../../crates/crysirror-qlie/src/adapter/objects.rs#L1452) |
| `tt` | tt | Handled | — | [objects.rs:1469](../../crates/crysirror-qlie/src/adapter/objects.rs#L1469) |

## Object and system methods / adapter/objects / object_method / receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog")

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `a` | a | Handled | — | [objects.rs:1228](../../crates/crysirror-qlie/src/adapter/objects.rs#L1228) |
| `d` | flog d,name () deletes one named entry | Handled | Guard: kind == "flog" | [objects.rs:1317](../../crates/crysirror-qlie/src/adapter/objects.rs#L1317) |
| `cc` | cc | Handled | — | [objects.rs:1223](../../crates/crysirror-qlie/src/adapter/objects.rs#L1223) |
| `?c` | ?c | Handled | — | [objects.rs:1277](../../crates/crysirror-qlie/src/adapter/objects.rs#L1277) |
| `?g` | ?g | Handled | Guard: kind == "log" | [objects.rs:1282](../../crates/crysirror-qlie/src/adapter/objects.rs#L1282) |
| `?k` | ?k | Handled | Guard: kind == "llog" | [objects.rs:1325](../../crates/crysirror-qlie/src/adapter/objects.rs#L1325) |
| `?k2` | ?k2 | Handled | Guard: kind == "llog" | [objects.rs:1325](../../crates/crysirror-qlie/src/adapter/objects.rs#L1325) |
| `?lk` | ?lk | Handled | — | [objects.rs:1222](../../crates/crysirror-qlie/src/adapter/objects.rs#L1222) |
| `ct` | ct | Handled | Guard: kind == "log" | [objects.rs:1278](../../crates/crysirror-qlie/src/adapter/objects.rs#L1278) |
| `g` | g | Handled | Guard: kind != "log" | [objects.rs:1306](../../crates/crysirror-qlie/src/adapter/objects.rs#L1306) |
| `i` | i | Handled | — | [objects.rs:1223](../../crates/crysirror-qlie/src/adapter/objects.rs#L1223) |
| `k` | k | Handled | Guard: kind == "llog" | [objects.rs:1325](../../crates/crysirror-qlie/src/adapter/objects.rs#L1325) |
| `k2` | k2 | Handled | Guard: kind == "llog" | [objects.rs:1325](../../crates/crysirror-qlie/src/adapter/objects.rs#L1325) |
| `lk` | lk | Handled | — | [objects.rs:1221](../../crates/crysirror-qlie/src/adapter/objects.rs#L1221) |
| `s` | s | Handled | Guard: kind == "log" | [objects.rs:1256](../../crates/crysirror-qlie/src/adapter/objects.rs#L1256) |

## Object and system methods / adapter/objects / object_method / receiver=matches!(kind.as_str(), "table" \| "list")

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `a` | a | Handled | — | [objects.rs:618](../../crates/crysirror-qlie/src/adapter/objects.rs#L618) |
| `c` | c | Handled | — | [objects.rs:602](../../crates/crysirror-qlie/src/adapter/objects.rs#L602) |
| `d` | d | Handled | — | [objects.rs:572](../../crates/crysirror-qlie/src/adapter/objects.rs#L572) |
| `aa` | aa | Handled | — | [objects.rs:609](../../crates/crysirror-qlie/src/adapter/objects.rs#L609) |
| `ad` | ad | Handled | — | [objects.rs:540](../../crates/crysirror-qlie/src/adapter/objects.rs#L540) |
| `dd` | dd | Handled | — | [objects.rs:565](../../crates/crysirror-qlie/src/adapter/objects.rs#L565) |
| `?c` | ?c | Handled | — | [objects.rs:463](../../crates/crysirror-qlie/src/adapter/objects.rs#L463) |
| `?i` | ?i | Handled | — | [objects.rs:554](../../crates/crysirror-qlie/src/adapter/objects.rs#L554) |
| `?n` | ?n | Handled | — | [objects.rs:481](../../crates/crysirror-qlie/src/adapter/objects.rs#L481) |
| `?s` | ?s | Handled | — | [objects.rs:464](../../crates/crysirror-qlie/src/adapter/objects.rs#L464) |
| `?txt` | ?txt | Handled | — | [objects.rs:527](../../crates/crysirror-qlie/src/adapter/objects.rs#L527) |
| `?v` | ?v | Handled | — | [objects.rs:430](../../crates/crysirror-qlie/src/adapter/objects.rs#L430) |
| `asn` | asn | Handled | — | [objects.rs:619](../../crates/crysirror-qlie/src/adapter/objects.rs#L619) |
| `bpos` | bpos | Handled | — | [objects.rs:634](../../crates/crysirror-qlie/src/adapter/objects.rs#L634) |
| `brep` | brep | Handled | — | [objects.rs:655](../../crates/crysirror-qlie/src/adapter/objects.rs#L655) |
| `comb` | comb | Handled | — | [objects.rs:686](../../crates/crysirror-qlie/src/adapter/objects.rs#L686) |
| `i` | i | Handled | — | [objects.rs:416](../../crates/crysirror-qlie/src/adapter/objects.rs#L416) |
| `idx` | idx | Handled | — | [objects.rs:667](../../crates/crysirror-qlie/src/adapter/objects.rs#L667) |
| `idxn` | idxn | Handled | — | [objects.rs:667](../../crates/crysirror-qlie/src/adapter/objects.rs#L667) |
| `l` | l | Handled | — | [objects.rs:420](../../crates/crysirror-qlie/src/adapter/objects.rs#L420) |
| `s` | s | Handled | — | [objects.rs:486](../../crates/crysirror-qlie/src/adapter/objects.rs#L486) |
| `sort` | sort | Handled | — | [objects.rs:630](../../crates/crysirror-qlie/src/adapter/objects.rs#L630) |
| `sw` | sw,i,j: TStrings.Exchange; an index outside the list raises the native list-index error | Handled | — | [objects.rs:451](../../crates/crysirror-qlie/src/adapter/objects.rs#L451) |
| `txt` | txt | Handled | — | [objects.rs:501](../../crates/crysirror-qlie/src/adapter/objects.rs#L501) |
| `v` | v | Handled | — | [objects.rs:446](../../crates/crysirror-qlie/src/adapter/objects.rs#L446) |

## Object and system methods / adapter/objects / object_method / receiver=matches!(kind.as_str(), "tdat" \| "mdat")

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c` | c | Handled | — | [objects.rs:1392](../../crates/crysirror-qlie/src/adapter/objects.rs#L1392) |
| `d` | d | Handled | — | [objects.rs:1362](../../crates/crysirror-qlie/src/adapter/objects.rs#L1362) |
| `?g` | ?g | Handled | — | [objects.rs:1355](../../crates/crysirror-qlie/src/adapter/objects.rs#L1355) |
| `?gd` | ?gd | Handled | — | [objects.rs:1411](../../crates/crysirror-qlie/src/adapter/objects.rs#L1411) |
| `?lim` | ?lim | Handled | — | [objects.rs:1348](../../crates/crysirror-qlie/src/adapter/objects.rs#L1348) |
| `cp` | Copy a value | Handled | — | [objects.rs:1398](../../crates/crysirror-qlie/src/adapter/objects.rs#L1398) |
| `g` | g | Handled | — | [objects.rs:1355](../../crates/crysirror-qlie/src/adapter/objects.rs#L1355) |
| `gd` | gd | Handled | — | [objects.rs:1411](../../crates/crysirror-qlie/src/adapter/objects.rs#L1411) |
| `i` | i | Handled | — | [objects.rs:1352](../../crates/crysirror-qlie/src/adapter/objects.rs#L1352) |
| `l` | l | Handled | — | [objects.rs:1384](../../crates/crysirror-qlie/src/adapter/objects.rs#L1384) |
| `lim` | lim | Handled | — | [objects.rs:1339](../../crates/crysirror-qlie/src/adapter/objects.rs#L1339) |
| `s` | s | Handled | — | [objects.rs:1372](../../crates/crysirror-qlie/src/adapter/objects.rs#L1372) |

## Object and system methods / adapter/objects/bar / bar_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `a` | a | Handled | — | [bar.rs:251](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L251) |
| `d` | d | Handled | — | [bar.rs:158](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L158) |
| `e` | e | Handled | — | [bar.rs:158](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L158) |
| `dc` | dc | Handled | — | [bar.rs:362](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L362) |
| `?a` | ?a | Handled | — | [bar.rs:270](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L270) |
| `?anc` | ?anc | Handled | — | [bar.rs:337](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L337) |
| `?dc` | ?dc | Handled | — | [bar.rs:301](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L301) |
| `?e` | ?e | Handled | — | [bar.rs:163](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L163) |
| `?hit` | ?dc/?sc answer the stored sound file names, ?mm the mode | Handled | — | [bar.rs:300](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L300) |
| `?in` | ?in | Handled | — | [bar.rs:406](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L406) |
| `?l` | ?l/?l2 answer the load arguments' image names | Handled | — | [bar.rs:320](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L320) |
| `?l2` | ?l/?l2 answer the load arguments' image names | Handled | — | [bar.rs:320](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L320) |
| `?lk` | ?lk | Handled | — | [bar.rs:276](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L276) |
| `?mi` | ?mi | Handled | — | [bar.rs:406](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L406) |
| `?mm` | ?mm | Handled | — | [bar.rs:310](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L310) |
| `?mv` | ?mv | Handled | — | [bar.rs:220](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L220) |
| `?out` | ?out | Handled | — | [bar.rs:406](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L406) |
| `?p` | ?p | Handled | — | [bar.rs:243](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L243) |
| `?sc` | ?sc | Handled | — | [bar.rs:301](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L301) |
| `?ui` | ?ui | Handled | — | [bar.rs:285](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L285) |
| `?us` | ?us | Handled | — | [bar.rs:285](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L285) |
| `?v` | ?v | Handled | — | [bar.rs:216](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L216) |
| `?vi` | ?vi | Handled | — | [bar.rs:222](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L222) |
| `?vt` | ?vt | Handled | — | [bar.rs:221](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L221) |
| `?vtn` | ?vtn | Handled | — | [bar.rs:406](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L406) |
| `anc` | anc,name (+150/+154/+158) sets the anchor of the bar's images; ?anc answers it | Handled | — | [bar.rs:332](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L332) |
| `i` | i | Handled | — | [bar.rs:29](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L29) |
| `in` | in | Handled | — | [bar.rs:362](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L362) |
| `l` | l | Handled | — | [bar.rs:45](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L45) |
| `l2` | l2 | Handled | — | [bar.rs:45](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L45) |
| `lk` | lk | Handled | — | [bar.rs:271](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L271) |
| `mi` | mi | Handled | — | [bar.rs:362](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L362) |
| `mm` | mm | Handled | — | [bar.rs:362](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L362) |
| `mv` | mv | Handled | — | [bar.rs:164](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L164) |
| `out` | out | Handled | — | [bar.rs:362](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L362) |
| `p` | p | Handled | — | [bar.rs:235](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L235) |
| `sc` | sc | Handled | — | [bar.rs:362](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L362) |
| `skp` | skp,ms ( -> ) advances the bar's value transition by ms; this host completes it | Handled | — | [bar.rs:343](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L343) |
| `ui` | ui | Handled | — | [bar.rs:277](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L277) |
| `us` | us | Handled | — | [bar.rs:277](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L277) |
| `v` | v | Handled | — | [bar.rs:175](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L175) |
| `vi` | vi | Handled | — | [bar.rs:175](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L175) |
| `vt` | vt | Handled | — | [bar.rs:227](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L227) |
| `vtn` | vtn | Handled | — | [bar.rs:362](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L362) |

## Object and system methods / adapter/reg / reg_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `?k` | ?k | Handled | — | [reg.rs:81](../../crates/crysirror-qlie/src/adapter/reg.rs#L81) |
| `?kl` | ?kl | Handled | — | [reg.rs:119](../../crates/crysirror-qlie/src/adapter/reg.rs#L119) |
| `?v` | ?v | Handled | — | [reg.rs:108](../../crates/crysirror-qlie/src/adapter/reg.rs#L108) |
| `?vl` | ?vl | Handled | — | [reg.rs:119](../../crates/crysirror-qlie/src/adapter/reg.rs#L119) |
| `dk` | dk | Handled | — | [reg.rs:82](../../crates/crysirror-qlie/src/adapter/reg.rs#L82) |
| `dv` | dv | Handled | — | [reg.rs:102](../../crates/crysirror-qlie/src/adapter/reg.rs#L102) |
| `k` | k | Handled | — | [reg.rs:74](../../crates/crysirror-qlie/src/adapter/reg.rs#L74) |
| `vi` | vi | Handled | — | [reg.rs:89](../../crates/crysirror-qlie/src/adapter/reg.rs#L89) |
| `vs` | vs | Handled | — | [reg.rs:89](../../crates/crysirror-qlie/src/adapter/reg.rs#L89) |

## Object and system methods / adapter/sdat / sdat_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `d` | d | Handled | — | [sdat.rs:71](../../crates/crysirror-qlie/src/adapter/sdat.rs#L71) |
| `l` | l | Handled | — | [sdat.rs:62](../../crates/crysirror-qlie/src/adapter/sdat.rs#L62) |
| `s` | s | Handled | — | [sdat.rs:53](../../crates/crysirror-qlie/src/adapter/sdat.rs#L53) |

## Object and system methods / adapter/snd_native / snd_native_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `?fo` | ?fo answers the stored filter chain text | Handled | — | [snd_native.rs:234](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L234) |
| `?l` | ?l () and dsnd \?l (): the loaded file name | Handled | — | [snd_native.rs:155](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L155) |
| `?mnv` | ?mnv,type (): the volume-type level x256 (cfg vtv) | Handled | — | [snd_native.rs:180](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L180) |
| `?nv` | ?nv (): the voice's current amplitude x256 | Handled | — | [snd_native.rs:172](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L172) |
| `?nv2` | ?nv2 | Handled | — | [snd_native.rs:215](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L215) |
| `?pan` | ?pan (): the voice pan, -256..256 (last pan request) | Handled | — | [snd_native.rs:160](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L160) |
| `?t` | ?t | Handled | — | [snd_native.rs:131](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L131) |
| `?v2` | ?v2 | Handled | — | [snd_native.rs:215](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L215) |
| `?vtn` | ?vtn | Handled | — | [snd_native.rs:131](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L131) |
| `\?l` | ?l () and dsnd \?l (): the loaded file name | Handled | — | [snd_native.rs:155](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L155) |
| `\?p` | dsnd \?p ( -> ): DirectSound buffer status, 0 without a playing buffer, 1 playing, 2 playing and looping | Handled | — | [snd_native.rs:142](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L142) |
| `pm` | pm | Handled | — | [snd_native.rs:228](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L228) |
| `sv` | sv | Handled | — | [snd_native.rs:48](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L48) |
| `t` | t/vtn,type (/) select the volume track; ?t/?vtn read it back | Handled | — | [snd_native.rs:126](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L126) |
| `tt` | tt answers like ?tt plus an empty ResultStr (LABEL_59) | Handled | — | [snd_native.rs:239](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L239) |
| `v2` | v2,slot,level[,fade_ms]: per-channel secondary multiplicative gain slot | Handled | — | [snd_native.rs:193](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L193) |

## Object and system methods / adapter/sys_native / sys_native_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c` | c | Handled | — | [sys_native.rs:59](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L59) |
| `e` | e | Handled | — | [sys_native.rs:93](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L93) |
| `ee` | ee | Handled | — | [sys_native.rs:67](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L67) |
| `fc` | fc stores a process-wide string (+ global) | Handled | — | [sys_native.rs:166](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L166) |
| `?blt` | Presenter blit mode 0..4 (cfg BitBltMode in this host) | Handled | — | [sys_native.rs:122](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L122) |
| `?ckc` | ?ckc | Handled | — | [sys_native.rs:109](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L109) |
| `?eve` | ?eve | Handled | — | [sys_native.rs:196](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L196) |
| `?fc` | ?fc | Handled | — | [sys_native.rs:169](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L169) |
| `?hdr` | ?hdr | Handled | — | [sys_native.rs:257](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L257) |
| `?mod` | ?mod | Handled | — | [sys_native.rs:110](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L110) |
| `?mpd` | ?mpd (): reader position as file, 1-based line and label | Handled | — | [sys_native.rs:265](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L265) |
| `?msd` | r,label,file: request 8 with "label,file" (); handled by reset_engine after the frame's input pass | Handled | — | [sys_native.rs:83](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L83) |
| `?ods` | /: presentation rectangle size of the screen | Handled | — | [sys_native.rs:115](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L115) |
| `?out` | ?out | Handled | — | [sys_native.rs:150](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L150) |
| `?rev` | StrToIntDef("564", 0): the engine revision | Handled | — | [sys_native.rs:120](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L120) |
| `?run` | ?run | Handled | — | [sys_native.rs:142](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L142) |
| `?ss` | ?ss | Handled | — | [sys_native.rs:158](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L158) |
| `?tc` | ?tc | Handled | — | [sys_native.rs:178](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L178) |
| `?tz` | ?tz | Handled | — | [sys_native.rs:151](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L151) |
| `?v` | ?v | Handled | — | [sys_native.rs:164](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L164) |
| `ckc` | ckc | Handled | — | [sys_native.rs:108](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L108) |
| `cr` | empties resource caches ( sets capacity to zero and back). Live visual objects retain their own publications | Handled | — | [sys_native.rs:104](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L104) |
| `eve` | eve | Handled | — | [sys_native.rs:187](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L187) |
| `fm` | fm | Handled | — | [sys_native.rs:99](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L99) |
| `h` | h | Handled | — | [sys_native.rs:60](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L60) |
| `hdr` | hdr | Handled | — | [sys_native.rs:236](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L236) |
| `l` | l | Handled | — | [sys_native.rs:61](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L61) |
| `m` | m | Handled | — | [sys_native.rs:62](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L62) |
| `msd` | r,label,file: request 8 with "label,file" (); handled by reset_engine after the frame's input pass | Handled | — | [sys_native.rs:83](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L83) |
| `out` | out | Handled | — | [sys_native.rs:143](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L143) |
| `ql` | ql | Handled | — | [sys_native.rs:65](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L65) |
| `qs` | qs | Handled | — | [sys_native.rs:64](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L64) |
| `r` | r | Handled | — | [sys_native.rs:84](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L84) |
| `ref` | ref ( + ) forces a screen redraw; the engine presents every frame | Empty handler | Original no-op status not established | [sys_native.rs:107](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L107) |
| `rr` | rr | Handled | — | [sys_native.rs:66](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L66) |
| `rsr` | srr executes "\ret,<sr label>" () on this thread; rsr is the early scene-return sibling (deferring cross-thread when \s… | Handled | — | [sys_native.rs:211](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L211) |
| `run` | run | Handled | — | [sys_native.rs:137](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L137) |
| `s` | s | Handled | — | [sys_native.rs:63](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L63) |
| `srr` | srr executes "\ret,<sr label>" () on this thread; rsr is the early scene-return sibling (deferring cross-thread when \s… | Handled | — | [sys_native.rs:211](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L211) |
| `ss` | ss | Handled | — | [sys_native.rs:157](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L157) |
| `tc` | tc/?tc: the main form caption (/) | Handled | — | [sys_native.rs:173](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L173) |
| `v` | v | Handled | — | [sys_native.rs:163](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L163) |

## Object and system methods / adapter/text_statements / text_statement

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `bspl` | bspl | Handled | — | [text_statements.rs:29](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L29) |
| `btra` | btra | Handled | — | [text_statements.rs:38](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L38) |
| `dbrk` | dbrk | Empty handler | Original no-op status not established | [text_statements.rs:91](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L91) |
| `dmon` | dmon | Empty handler | Original no-op status not established | [text_statements.rs:91](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L91) |
| `dout` | dout | Empty handler | Original no-op status not established | [text_statements.rs:91](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L91) |
| `drun` | drun | Handled | — | [text_statements.rs:92](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L92) |
| `fobj` | fobj | Handled | — | [text_statements.rs:102](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L102) |
| `hanc` | hanc | Handled | — | [text_statements.rs:45](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L45) |
| `hcpy` | hcpy | Handled | — | [text_statements.rs:67](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L67) |
| `hlen` | hlen | Handled | — | [text_statements.rs:49](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L49) |
| `hpos` | hpos | Handled | — | [text_statements.rs:53](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L53) |

## Object and system methods / adapter/theora_native / theora_native_method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `?bm` | ?bm | Handled | — | [theora_native.rs:59](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L59) |
| `?in` | ?in | Handled | — | [theora_native.rs:60](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L60) |
| `?l` | ?l | Handled | — | [theora_native.rs:67](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L67) |
| `?ost` | ?ost | Handled | — | [theora_native.rs:52](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L52) |
| `?out` | ?out | Handled | — | [theora_native.rs:60](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L60) |
| `?pp` | ?pp | Handled | — | [theora_native.rs:52](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L52) |
| `?sk` | ?sk | Handled | — | [theora_native.rs:71](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L71) |
| `?ss` | ?ss | Handled | — | [theora_native.rs:52](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L52) |
| `?tf` | ?tf | Handled | — | [theora_native.rs:59](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L59) |
| `?v` | ?v | Handled | — | [theora_native.rs:63](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L63) |
| `?vtn` | ?vtn | Handled | — | [theora_native.rs:59](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L59) |
| `ost` | ost | Handled | — | [theora_native.rs:29](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L29) |
| `pp` | pp | Handled | — | [theora_native.rs:29](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L29) |
| `s` | s | Handled | — | [theora_native.rs:85](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L85) |
| `sk` | sk | Handled | — | [theora_native.rs:78](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L78) |
| `ss` | ss | Handled | — | [theora_native.rs:30](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L30) |

## Object and system methods / adapter/visual / effect_current

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c` | c | Handled | — | [visual.rs:1947](../../crates/crysirror-qlie/src/adapter/visual.rs#L1947) |
| `dc` | mb ( +4C) makes request a full presenter redraw each frame (); vtn (+71) selects the effect sounds' volume track. Both … | Handled | — | [visual.rs:1909](../../crates/crysirror-qlie/src/adapter/visual.rs#L1909) |
| `?bg` | Queries of the stored effect state (): ?v +6D, ?dc +60, ?sc, ?vtn +71, ?mb (1 when set, else 0), ?fdm mode/strength, ?b… | Handled | — | [visual.rs:1921](../../crates/crysirror-qlie/src/adapter/visual.rs#L1921) |
| `?c` | ?c | Handled | — | [visual.rs:1880](../../crates/crysirror-qlie/src/adapter/visual.rs#L1880) |
| `?dc` | Queries of the stored effect state (): ?v +6D, ?dc +60, ?sc, ?vtn +71, ?mb (1 when set, else 0), ?fdm mode/strength, ?b… | Handled | — | [visual.rs:1921](../../crates/crysirror-qlie/src/adapter/visual.rs#L1921) |
| `?fdm` | ?fdm | Handled | — | [visual.rs:1935](../../crates/crysirror-qlie/src/adapter/visual.rs#L1935) |
| `?mb` | ?mb | Handled | — | [visual.rs:1930](../../crates/crysirror-qlie/src/adapter/visual.rs#L1930) |
| `?sc` | Queries of the stored effect state (): ?v +6D, ?dc +60, ?sc, ?vtn +71, ?mb (1 when set, else 0), ?fdm mode/strength, ?b… | Handled | — | [visual.rs:1921](../../crates/crysirror-qlie/src/adapter/visual.rs#L1921) |
| `?v` | Queries of the stored effect state (): ?v +6D, ?dc +60, ?sc, ?vtn +71, ?mb (1 when set, else 0), ?fdm mode/strength, ?b… | Handled | — | [visual.rs:1921](../../crates/crysirror-qlie/src/adapter/visual.rs#L1921) |
| `?vtn` | Queries of the stored effect state (): ?v +6D, ?dc +60, ?sc, ?vtn +71, ?mb (1 when set, else 0), ?fdm mode/strength, ?b… | Handled | — | [visual.rs:1921](../../crates/crysirror-qlie/src/adapter/visual.rs#L1921) |
| `bg` | bg | Handled | — | [visual.rs:1940](../../crates/crysirror-qlie/src/adapter/visual.rs#L1940) |
| `fdi` | fdi | Handled | Guard: a.first().map(Value::integer).transpose()? == Some(2) | [visual.rs:1983](../../crates/crysirror-qlie/src/adapter/visual.rs#L1983) |
| `fdm` | fdm | Handled | — | [visual.rs:1888](../../crates/crysirror-qlie/src/adapter/visual.rs#L1888) |
| `fdo` | fdo | Handled | Guard: a.first().map(Value::integer).transpose()? == Some(2) | [visual.rs:1983](../../crates/crysirror-qlie/src/adapter/visual.rs#L1983) |
| `fdp` | mb ( +4C) makes request a full presenter redraw each frame (); vtn (+71) selects the effect sounds' volume track. Both … | Handled | — | [visual.rs:1909](../../crates/crysirror-qlie/src/adapter/visual.rs#L1909) |
| `i` | i | Handled | — | [visual.rs:2133](../../crates/crysirror-qlie/src/adapter/visual.rs#L2133) |
| `mb` | mb ( +4C) makes request a full presenter redraw each frame (); vtn (+71) selects the effect sounds' volume track. Both … | Handled | — | [visual.rs:1909](../../crates/crysirror-qlie/src/adapter/visual.rs#L1909) |
| `pri` | mb ( +4C) makes request a full presenter redraw each frame (); vtn (+71) selects the effect sounds' volume track. Both … | Handled | — | [visual.rs:1909](../../crates/crysirror-qlie/src/adapter/visual.rs#L1909) |
| `sc` | mb ( +4C) makes request a full presenter redraw each frame (); vtn (+71) selects the effect sounds' volume track. Both … | Handled | — | [visual.rs:1909](../../crates/crysirror-qlie/src/adapter/visual.rs#L1909) |
| `v` | mb ( +4C) makes request a full presenter redraw each frame (); vtn (+71) selects the effect sounds' volume track. Both … | Handled | — | [visual.rs:1909](../../crates/crysirror-qlie/src/adapter/visual.rs#L1909) |
| `vtn` | mb ( +4C) makes request a full presenter redraw each frame (); vtn (+71) selects the effect sounds' volume track. Both … | Handled | — | [visual.rs:1909](../../crates/crysirror-qlie/src/adapter/visual.rs#L1909) |

## Script commands

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `cfe` | cfe | Handled | — | [adapter.rs:1431](../../crates/crysirror-qlie/src/adapter.rs#L1431) |
| `blank` | blank | Handled | — | [adapter.rs:1741](../../crates/crysirror-qlie/src/adapter.rs#L1741) |
| `bmat` | bmat | Handled | — | [adapter.rs:1683](../../crates/crysirror-qlie/src/adapter.rs#L1683) |
| `bsub` | bsub | Handled | — | [adapter.rs:1448](../../crates/crysirror-qlie/src/adapter.rs#L1448) |
| `char` | char | Handled | — | [adapter.rs:1556](../../crates/crysirror-qlie/src/adapter.rs#L1556) |
| `clk` | clk | Handled | — | [adapter.rs:1301](../../crates/crysirror-qlie/src/adapter.rs#L1301) |
| `copy` | copy | Handled | — | [adapter.rs:1409](../../crates/crysirror-qlie/src/adapter.rs#L1409) |
| `cpy` | cpy | Handled | — | [adapter.rs:1409](../../crates/crysirror-qlie/src/adapter.rs#L1409) |
| `ddlg` | dthm and ddlg are explicit release-build no-ops | Empty handler | Original no-op status not established | [adapter.rs:1678](../../crates/crysirror-qlie/src/adapter.rs#L1678) |
| `del` | del | Handled | — | [adapter.rs:1342](../../crates/crysirror-qlie/src/adapter.rs#L1342) |
| `derr` | derr | Unsupported | QLIE script error: {} | [adapter.rs:1334](../../crates/crysirror-qlie/src/adapter.rs#L1334) |
| `div` | div | Handled | — | [adapter.rs:1627](../../crates/crysirror-qlie/src/adapter.rs#L1627) |
| `draw` | draw | Handled | — | [adapter.rs:1310](../../crates/crysirror-qlie/src/adapter.rs#L1310) |
| `dthm` | dthm and ddlg are explicit release-build no-ops | Empty handler | Original no-op status not established | [adapter.rs:1678](../../crates/crysirror-qlie/src/adapter.rs#L1678) |
| `ecpy` | ecpy | Handled | — | [adapter.rs:1539](../../crates/crysirror-qlie/src/adapter.rs#L1539) |
| `efn` | efn | Handled | — | [adapter.rs:1431](../../crates/crysirror-qlie/src/adapter.rs#L1431) |
| `elen` | elen | Handled | — | [adapter.rs:1519](../../crates/crysirror-qlie/src/adapter.rs#L1519) |
| `epos` | epos | Handled | — | [adapter.rs:1526](../../crates/crysirror-qlie/src/adapter.rs#L1526) |
| `exop` | exop | Handled | — | [adapter.rs:1737](../../crates/crysirror-qlie/src/adapter.rs#L1737) |
| `fexs` | fexs | Handled | — | [adapter.rs:1343](../../crates/crysirror-qlie/src/adapter.rs#L1343) |
| `fint` | fint | Handled | — | [adapter.rs:1725](../../crates/crysirror-qlie/src/adapter.rs#L1725) |
| `fmt` | fmt | Handled | — | [adapter.rs:1574](../../crates/crysirror-qlie/src/adapter.rs#L1574) |
| `fsha` | fsha | Handled | — | [adapter.rs:1222](../../crates/crysirror-qlie/src/adapter.rs#L1222) |
| `len` | len | Handled | — | [adapter.rs:1409](../../crates/crysirror-qlie/src/adapter.rs#L1409) |
| `lexs` | lexs | Handled | — | [adapter.rs:1551](../../crates/crysirror-qlie/src/adapter.rs#L1551) |
| `lowc` | lowc | Handled | — | [adapter.rs:1507](../../crates/crysirror-qlie/src/adapter.rs#L1507) |
| `max` | max | Handled | — | [adapter.rs:1481](../../crates/crysirror-qlie/src/adapter.rs#L1481) |
| `min` | min | Handled | — | [adapter.rs:1481](../../crates/crysirror-qlie/src/adapter.rs#L1481) |
| `play` | play | Handled | — | [adapter.rs:1328](../../crates/crysirror-qlie/src/adapter.rs#L1328) |
| `pos` | pos | Handled | — | [adapter.rs:1494](../../crates/crysirror-qlie/src/adapter.rs#L1494) |
| `rep` | rep | Handled | — | [adapter.rs:1627](../../crates/crysirror-qlie/src/adapter.rs#L1627) |
| `scp` | scp | Handled | — | [adapter.rs:1232](../../crates/crysirror-qlie/src/adapter.rs#L1232) |
| `skip` | skip | Handled | — | [adapter.rs:1272](../../crates/crysirror-qlie/src/adapter.rs#L1272) |
| `srct` | srct | Handled | — | [adapter.rs:1221](../../crates/crysirror-qlie/src/adapter.rs#L1221) |
| `stid` | stid | Handled | — | [adapter.rs:1725](../../crates/crysirror-qlie/src/adapter.rs#L1725) |
| `stop` | stop | Handled | — | [adapter.rs:1314](../../crates/crysirror-qlie/src/adapter.rs#L1314) |
| `swap` | swap | Handled | — | [adapter.rs:1567](../../crates/crysirror-qlie/src/adapter.rs#L1567) |
| `text` | text | Handled | — | [adapter.rs:1741](../../crates/crysirror-qlie/src/adapter.rs#L1741) |
| `thrd` | thrd | Handled | — | [adapter.rs:1221](../../crates/crysirror-qlie/src/adapter.rs#L1221) |
| `trim` | trim | Handled | — | [adapter.rs:1563](../../crates/crysirror-qlie/src/adapter.rs#L1563) |
| `tsub` | tsub | Handled | — | [adapter.rs:1221](../../crates/crysirror-qlie/src/adapter.rs#L1221) |
| `upc` | upc | Handled | — | [adapter.rs:1507](../../crates/crysirror-qlie/src/adapter.rs#L1507) |
| `vget` | vget | Handled | — | [adapter.rs:1223](../../crates/crysirror-qlie/src/adapter.rs#L1223) |
| `vset` | vset | Handled | — | [adapter.rs:1223](../../crates/crysirror-qlie/src/adapter.rs#L1223) |
| `wait` | wait | Handled | — | [adapter.rs:1265](../../crates/crysirror-qlie/src/adapter.rs#L1265) |
| `zenc` | zenc | Handled | — | [adapter.rs:1427](../../crates/crysirror-qlie/src/adapter.rs#L1427) |
| `zero` | zero | Handled | — | [adapter.rs:1310](../../crates/crysirror-qlie/src/adapter.rs#L1310) |

## Subselectors and conditional dispatch

Patterns retain their source namespace and guards. `_` is the fallback of that table. Boolean/optional results follow the function's return contract. Call-site names identify the implementation to inspect, including indirect service calls.

### Adapter.rs / QlieVm::due_timer

```rust
fn due_timer(&mut self, m: &Machine) -> Option<thread::Callback>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `o.kind != "timer" \|\| o.thread != thread` | Local state/value operations | Handled | [1013](../../crates/crysirror-qlie/src/adapter.rs#L1013) |

### Adapter.rs / QlieVm::key_callback

```rust
fn key_callback(&self, m: &Machine) -> Result<Option<thread::Callback>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `code & 0xffff == 0x120` | Local state/value operations | Handled | [1108](../../crates/crysirror-qlie/src/adapter.rs#L1108) |

### Adapter.rs / QlieVm::native

```rust
fn native(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        ins: &Instruction,
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under ins.op.as_str()="vget" \| "vset"` | `ins.op == "vget"` | Local state/value operations | Handled | [1225](../../crates/crysirror-qlie/src/adapter.rs#L1225) |
| `condition; under ins.op.as_str()="copy" \| "cpy" \| "len"` | `ins.op == "len"` | Value::Int, i32::try_from | Handled | [1412](../../crates/crysirror-qlie/src/adapter.rs#L1412) |
| `condition; under ins.op.as_str()="efn" \| "cfe"` | `ins.op == "efn"` | Local state/value operations | Handled | [1433](../../crates/crysirror-qlie/src/adapter.rs#L1433) |
| `condition; under ins.op.as_str()="bsub"` | `let Some(inner) = unwrap_brace_literal(&a[0])` | Local state/value operations | Handled | [1454](../../crates/crysirror-qlie/src/adapter.rs#L1454) |
| `condition; under ins.op.as_str()="min" \| "max"` | `ins.op == "min"` | Local state/value operations | Handled | [1486](../../crates/crysirror-qlie/src/adapter.rs#L1486) |
| `condition; under ins.op.as_str()="lowc" \| "upc"` | `ins.op == "lowc"` | Local state/value operations | Handled | [1512](../../crates/crysirror-qlie/src/adapter.rs#L1512) |
| `condition; under ins.op.as_str()="rep" \| "div"` | `ins.op == "rep"` | Local state/value operations | Handled | [1631](../../crates/crysirror-qlie/src/adapter.rs#L1631) |
| `condition; under ins.op.as_str()="bmat"` | `let Some(inner) = unwrap_brace_literal(&a[0])` | crate::bregexp::match_pattern | Handled | [1685](../../crates/crysirror-qlie/src/adapter.rs#L1685) |
| `ins.op.as_str()` | `op if op.starts_with('^')` | self.expand_line | Handled | [1742](../../crates/crysirror-qlie/src/adapter.rs#L1742) |
| `ins.op.as_str()` | `_` | self.selection.len, self.object_method, self.selection.get, self.selection.first | Handled | [1745](../../crates/crysirror-qlie/src/adapter.rs#L1745) |

### Adapter/abmp_native.rs / QlieVm::abmp_native_method

```rust
fn abmp_native_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="lsk" \| "lst"` | `op == "lsk"` | Local state/value operations | Handled | [60](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L60) |
| `(slot, self.abmp_clock(id)?); under op="?lsk" \| "?lst"` | `(Some(slot), Some(clock)) if op == "?lsk"` | Local state/value operations | Handled | [71](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L71) |
| `(slot, self.abmp_clock(id)?); under op="?lsk" \| "?lst"` | `(Some(slot), Some(clock))` | Local state/value operations | Handled | [72](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L72) |
| `(slot, self.abmp_clock(id)?); under op="?lsk" \| "?lst"` | `_` | Local state/value operations | Handled | [73](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L73) |
| `condition; under op="gfs" \| "gfk"` | `op == "gfs"` | Local state/value operations | Handled | [151](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L151) |
| `condition; under op="gfs" \| "gfk"` | `op == "gfs"` | Local state/value operations | Handled | [157](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L157) |
| `condition; under op="?gfs" \| "?gfk"` | `op == "?gfs"` | i32::from | Handled | [170](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L170) |
| `condition; under op="?tmp"` | `self.objects[id].properties.contains_key("tmp")` | Value::Int | Handled | [209](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L209) |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [283](../../crates/crysirror-qlie/src/adapter/abmp_native.rs#L283) |

### Adapter/animation.rs / easing_with_strength

```rust
fn easing_with_strength(
    mode: i32,
    strength: i32,
) -> Result<crysirror_scene::layer::Easing>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under mode=15..=20` | `matches!(mode, 17 \| 18)` | Local state/value operations | Handled | [497](../../crates/crysirror-qlie/src/adapter/animation.rs#L497) |
| `mode` | `0` | Local state/value operations | Handled | [464](../../crates/crysirror-qlie/src/adapter/animation.rs#L464) |
| `mode` | `1` | Local state/value operations | Handled | [465](../../crates/crysirror-qlie/src/adapter/animation.rs#L465) |
| `mode` | `2` | Local state/value operations | Handled | [466](../../crates/crysirror-qlie/src/adapter/animation.rs#L466) |
| `mode` | `6` | Local state/value operations | Unsupported: QLIE noisy interpolation requires a retained procedural motion producer | [467](../../crates/crysirror-qlie/src/adapter/animation.rs#L467) |
| `mode` | `3` | Local state/value operations | Handled | [468](../../crates/crysirror-qlie/src/adapter/animation.rs#L468) |
| `mode` | `4` | Local state/value operations | Handled | [472](../../crates/crysirror-qlie/src/adapter/animation.rs#L472) |
| `mode` | `7` | Local state/value operations | Handled | [476](../../crates/crysirror-qlie/src/adapter/animation.rs#L476) |
| `mode` | `8` | Local state/value operations | Handled | [480](../../crates/crysirror-qlie/src/adapter/animation.rs#L480) |
| `mode` | `12` | Local state/value operations | Handled | [484](../../crates/crysirror-qlie/src/adapter/animation.rs#L484) |
| `mode` | `13` | Local state/value operations | Handled | [489](../../crates/crysirror-qlie/src/adapter/animation.rs#L489) |
| `mode` | `14` | Local state/value operations | Handled | [492](../../crates/crysirror-qlie/src/adapter/animation.rs#L492) |
| `mode` | `15..=20` | Local state/value operations | Handled | [495](../../crates/crysirror-qlie/src/adapter/animation.rs#L495) |
| `mode` | `21` | Local state/value operations | Handled | [501](../../crates/crysirror-qlie/src/adapter/animation.rs#L501) |
| `mode` | `_` | Local state/value operations | Handled | [510](../../crates/crysirror-qlie/src/adapter/animation.rs#L510) |

### Adapter/animation.rs / sample

```rust
fn sample(
    track: &Track,
    time: u64,
    values: &Values,
    random: &mut animation_clock::RandomTable,
) -> Result<Option<Sample>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `mode == 0 \|\| mode == 11 \|\| !(0..=21).contains(&mode) \|\| a[0] == b[0] \|\| points.windows(2).all(\|pair\| pair[0] == pair[1])` | Local state/value operations | Handled | [627](../../crates/crysirror-qlie/src/adapter/animation.rs#L627) |
| `condition` | `let Some(curve) = match mode { 2 => Some(F::BSpline), 5 => Some(F::Hermite), 9 => Some(F::TangentBezier), 10 => Some(F::AlternatingBezier { odd: (index - 1) & 1 != 0, }), _ => None, }` | Local state/value operations | Handled | [639](../../crates/crysirror-qlie/src/adapter/animation.rs#L639) |
| `mode` | `2` | Local state/value operations | Handled | [640](../../crates/crysirror-qlie/src/adapter/animation.rs#L640) |
| `mode` | `5` | Local state/value operations | Handled | [641](../../crates/crysirror-qlie/src/adapter/animation.rs#L641) |
| `mode` | `9` | Local state/value operations | Handled | [642](../../crates/crysirror-qlie/src/adapter/animation.rs#L642) |
| `mode` | `10` | Local state/value operations | Handled | [643](../../crates/crysirror-qlie/src/adapter/animation.rs#L643) |
| `mode` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [646](../../crates/crysirror-qlie/src/adapter/animation.rs#L646) |
| `condition` | `mode == 6` | f64::from | Handled | [650](../../crates/crysirror-qlie/src/adapter/animation.rs#L650) |
| `condition` | `a[45] != 0 && a[0] != b[0]` | Local state/value operations | Handled | [696](../../crates/crysirror-qlie/src/adapter/animation.rs#L696) |
| `condition` | `b[0]>a[0]` | Local state/value operations | Handled | [739](../../crates/crysirror-qlie/src/adapter/animation.rs#L739) |

### Adapter/animation/legacy.rs / finish

```rust
fn finish(tag: &str, channel: u8, frames: &mut [[i32; 115]]) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `tag == "ablayer15" && channel == 1 && frames.iter().all(\|key\| key[36] == 0 && key[37] == 0)` | Local state/value operations | Handled | [91](../../crates/crysirror-qlie/src/adapter/animation/legacy.rs#L91) |
| `condition` | `matches!(kind, 20 \| 21) \|\| generator` | Local state/value operations | Handled | [115](../../crates/crysirror-qlie/src/adapter/animation/legacy.rs#L115) |
| `condition` | `matches!(kind, 20 \| 21)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [115](../../crates/crysirror-qlie/src/adapter/animation/legacy.rs#L115) |
| `condition` | `key[94] & 4 != 0` | Local state/value operations | Handled | [127](../../crates/crysirror-qlie/src/adapter/animation/legacy.rs#L127) |
| `condition` | `key[94] & 8 != 0` | Local state/value operations | Handled | [130](../../crates/crysirror-qlie/src/adapter/animation/legacy.rs#L130) |
| `condition` | `matches!(kind, 20 \| 21)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [135](../../crates/crysirror-qlie/src/adapter/animation/legacy.rs#L135) |

### Adapter/animation/legacy.rs / upgrade

```rust
fn upgrade(tag: &str, raw: &[u8]) -> Result<[i32; 115]>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(key[1] as u8, 3 \| 4 \| 7 \| 13 \| 18 \| 19)` | Local state/value operations | Handled | [77](../../crates/crysirror-qlie/src/adapter/animation/legacy.rs#L77) |

### Adapter/animation_clock.rs / motion_uses_elapsed

```rust
fn motion_uses_elapsed(motion: &animation::Motion) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(selector, 0x10000100 \| 0x10000101)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [148](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L148) |

### Adapter/animation_clock.rs / Clock::advance_once

```rust
fn advance_once(
        &mut self,
        bundle: &resources::Bundle,
        delta: i64,
        values: &animation::Values,
        flags: &[bool; 32],
        targets: &BTreeMap<u8, u8>,
        random: &mut RandomTable,
        audio_level: i32,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key[52]` | `3` | Local state/value operations | Handled | [469](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L469) |
| `key[52]` | `9` | Local state/value operations | Handled | [470](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L470) |
| `key[52]` | `14` | Local state/value operations | Handled | [471](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L471) |
| `key[52]` | `_` | Local state/value operations | Handled | [472](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L472) |
| `condition; under key[52]=1` | `(1..32).contains(&selector)` | i64::from | Handled | [499](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L499) |
| `key[52]; under key[52]=3 \| 9 \| 14 if entered` | `3` | Local state/value operations | Handled | [520](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L520) |
| `key[52]; under key[52]=3 \| 9 \| 14 if entered` | `9` | Local state/value operations | Handled | [521](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L521) |
| `key[52]; under key[52]=3 \| 9 \| 14 if entered` | `_` | Local state/value operations | Handled | [522](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L522) |
| `key[52]; under key[52]=6 \| 10 \| 15 if entered` | `6` | Local state/value operations | Handled | [553](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L553) |
| `key[52]; under key[52]=6 \| 10 \| 15 if entered` | `10` | Local state/value operations | Handled | [554](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L554) |
| `key[52]; under key[52]=6 \| 10 \| 15 if entered` | `_` | Local state/value operations | Handled | [555](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L555) |
| `condition; under key[52]=12 \| 13 if entered` | `key[52] == 12` | Local state/value operations | Handled | [565](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L565) |
| `key[52]` | `0 \| 2 \| 8 \| 11` | Local state/value operations | Empty handler: Original no-op status not established | [491](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L491) |
| `key[52]` | `1` | i64::from, usize::try_from | Handled | [492](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L492) |
| `key[52]` | `3 \| 9 \| 14 if entered` | Local state/value operations | Handled | [518](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L518) |
| `key[52]` | `4` | i64::from, usize::try_from | Handled | [526](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L526) |
| `key[52]` | `5 if entered` | usize::try_from, self.reset | Handled | [540](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L540) |
| `key[52]` | `6 \| 10 \| 15 if entered` | Local state/value operations | Handled | [551](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L551) |
| `key[52]` | `7` | self.tracks.iter_mut, i64::from | Handled | [559](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L559) |
| `key[52]` | `12 \| 13 if entered` | Local state/value operations | Handled | [564](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L564) |
| `key[52]` | `3 \| 5 \| 6 \| 9 \| 10 \| 12 \| 13 \| 14 \| 15` | Local state/value operations | Empty handler: Original no-op status not established | [574](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L574) |
| `key[52]` | `event` | Local state/value operations | Unsupported: unsupported QLIE animation event {event} | [575](../../crates/crysirror-qlie/src/adapter/animation_clock.rs#L575) |

### Adapter/camera.rs / QlieVm::camera_method

```rust
fn camera_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="i"` | `self.objects[id].properties.contains_key("col")` | self.submit | Handled | [49](../../crates/crysirror-qlie/src/adapter/camera.rs#L49) |
| `condition; under op="col"` | `self.objects[id].properties.contains_key("col")` | serde_json::from_slice, h.query_engine, EngineQuery::Layer | Handled | [140](../../crates/crysirror-qlie/src/adapter/camera.rs#L140) |
| `op; under op="p" \| "p2" \| "p3" if self.objects[id].kind == "cam"` | `_` | Local state/value operations | Handled | [224](../../crates/crysirror-qlie/src/adapter/camera.rs#L224) |
| `condition; under op="?mm"` | `self.objects[id].kind == "cam"` | Value::Int | Handled | [260](../../crates/crysirror-qlie/src/adapter/camera.rs#L260) |
| `op` | `"p" if self.objects[id].kind != "cam"` | animation::repeat, self.property_easing, Vec::new, self.submit | Handled | [76](../../crates/crysirror-qlie/src/adapter/camera.rs#L76) |
| `op` | `"p" \| "p2" \| "p3" if self.objects[id].kind == "cam"` | self.property_easing, self.submit, self.objects.get_mut | Handled | [223](../../crates/crysirror-qlie/src/adapter/camera.rs#L223) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported QLIE camera method \\{op} | [279](../../crates/crysirror-qlie/src/adapter/camera.rs#L279) |
| `condition` | `matches!(op, "pri" \| "i")` | self.objects.values, self.submit | Handled | [281](../../crates/crysirror-qlie/src/adapter/camera.rs#L281) |
| `condition` | `matches!(op, "pri" \| "i")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [281](../../crates/crysirror-qlie/src/adapter/camera.rs#L281) |

### Adapter/capture.rs / freeze_glyph_reveal

```rust
fn freeze_glyph_reveal(paint: &serde_json::Value) -> Result<Option<serde_json::Value>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `paint["kind"].as_str() != Some("glyph_run")` | Local state/value operations | Handled | [303](../../crates/crysirror-qlie/src/adapter/capture.rs#L303) |

### Adapter/capture.rs / scale_paint_alpha

```rust
fn scale_paint_alpha(mut paint: serde_json::Value, alpha: u64) -> Result<serde_json::Value>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `paint["kind"].as_str().unwrap_or("")` | `"group"` | Local state/value operations | Handled | [287](../../crates/crysirror-qlie/src/adapter/capture.rs#L287) |
| `paint["kind"].as_str().unwrap_or("")` | `"solid" \| "text" \| "glyph_run"` | Local state/value operations | Handled | [288](../../crates/crysirror-qlie/src/adapter/capture.rs#L288) |
| `paint["kind"].as_str().unwrap_or("")` | `"image" \| "projected_mesh"` | Local state/value operations | Handled | [289](../../crates/crysirror-qlie/src/adapter/capture.rs#L289) |
| `paint["kind"].as_str().unwrap_or("")` | `kind` | Local state/value operations | Unsupported: QLIE capture alpha for paint kind {kind} | [290](../../crates/crysirror-qlie/src/adapter/capture.rs#L290) |

### Adapter/capture.rs / QlieVm::capture_scene

```rust
fn capture_scene(
        &mut self,
        h: &mut dyn HostServices,
        mut commands: Vec<serde_json::Value>,
        priority: i32,
        threads: [bool; 2],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `command["op"] == "copy_subtree"` | u32::try_from | Handled | [116](../../crates/crysirror-qlie/src/adapter/capture.rs#L116) |
| `condition` | `let Some(source) = command["source"] .as_u64() .and_then(\|id\| u32::try_from(id).ok())` | Local state/value operations | Handled | [117](../../crates/crysirror-qlie/src/adapter/capture.rs#L117) |
| `condition` | `command["op"] != "copy_subtree"` | Local state/value operations | Handled | [153](../../crates/crysirror-qlie/src/adapter/capture.rs#L153) |
| `condition` | `command["op"] != "copy_subtree"` | Local state/value operations | Handled | [256](../../crates/crysirror-qlie/src/adapter/capture.rs#L256) |

### Adapter/cfg_settings.rs / QlieVm::cfg_setting_method

```rust
fn cfg_setting_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [187](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L187) |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [326](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L326) |

### Adapter/cfg_settings.rs / QlieVm::game_bool

```rust
fn game_bool(&self, key: &str, default: bool) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `self.game_settings() .into_iter() .flat_map(\|s\| s.lines()) .filter_map(\|line\| line.split_once('=')) .find(\|(k, _)\| k.trim().eq_ignore_ascii_case(key)) .map(\|(_, v)\| v.trim().to_ascii_lowercase()) .as_deref()` | `Some("true")` | Local state/value operations | Handled | [104](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L104) |
| `self.game_settings() .into_iter() .flat_map(\|s\| s.lines()) .filter_map(\|line\| line.split_once('=')) .find(\|(k, _)\| k.trim().eq_ignore_ascii_case(key)) .map(\|(_, v)\| v.trim().to_ascii_lowercase()) .as_deref()` | `Some("false")` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [105](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L105) |
| `self.game_settings() .into_iter() .flat_map(\|s\| s.lines()) .filter_map(\|line\| line.split_once('=')) .find(\|(k, _)\| k.trim().eq_ignore_ascii_case(key)) .map(\|(_, v)\| v.trim().to_ascii_lowercase()) .as_deref()` | `_` | Local state/value operations | Handled | [106](../../crates/crysirror-qlie/src/adapter/cfg_settings.rs#L106) |

### Adapter/clip.rs / QlieVm::clip_method

```rust
fn clip_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `_` | Local state/value operations | Unsupported: unsupported QLIE clip method \\{op} | [29](../../crates/crysirror-qlie/src/adapter/clip.rs#L29) |
| `op` | `_` | Local state/value operations | Handled | [47](../../crates/crysirror-qlie/src/adapter/clip.rs#L47) |
| `condition; under op="pl"` | `let Some(o) = self.objects.get_mut(&s(0)).filter(\|o\| o.kind == "list")` | super::objects::strings_install | Handled | [66](../../crates/crysirror-qlie/src/adapter/clip.rs#L66) |
| `op` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [70](../../crates/crysirror-qlie/src/adapter/clip.rs#L70) |

### Adapter/dialogs.rs / QlieVm::dialog_method

```rust
fn dialog_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "sl"` | self.list_dialog | Handled | [29](../../crates/crysirror-qlie/src/adapter/dialogs.rs#L29) |
| `condition` | `op == "f"` | self.font_dialog | Handled | [32](../../crates/crysirror-qlie/src/adapter/dialogs.rs#L32) |
| `condition` | `op == "c"` | self.color_dialog_method | Handled | [35](../../crates/crysirror-qlie/src/adapter/dialogs.rs#L35) |
| `condition` | `matches!(op, "o" \| "s")` | self.file_dialog_method | Handled | [38](../../crates/crysirror-qlie/src/adapter/dialogs.rs#L38) |
| `condition` | `matches!(op, "o" \| "s")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [38](../../crates/crysirror-qlie/src/adapter/dialogs.rs#L38) |
| `condition` | `matches!(op, "d1" \| "d2" \| "d3" \| "sd1" \| "sd2" \| "sd3")` | self.choice_dialog_method | Handled | [41](../../crates/crysirror-qlie/src/adapter/dialogs.rs#L41) |
| `condition` | `matches!(op, "d1" \| "d2" \| "d3" \| "sd1" \| "sd2" \| "sd3")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [41](../../crates/crysirror-qlie/src/adapter/dialogs.rs#L41) |
| `condition` | `(widget == Some(d.field as u64) && event["kind"] == "submit") \|\| (widget == Some(d.button as u64) && event["kind"] == "activate")` | Local state/value operations | Handled | [87](../../crates/crysirror-qlie/src/adapter/dialogs.rs#L87) |
| `condition` | `(widget == Some(d.field as u64) && event["kind"] == "cancel") \|\| (d.cancel.is_some_and(\|cancel\| widget == Some(cancel as u64)) && event["kind"] == "activate")` | Local state/value operations | Handled | [93](../../crates/crysirror-qlie/src/adapter/dialogs.rs#L93) |

### Adapter/dialogs/choice.rs / QlieVm::choice_dialog_method

```rust
fn choice_dialog_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `_` | usize::from | Handled | [68](../../crates/crysirror-qlie/src/adapter/dialogs/choice.rs#L68) |
| `condition` | `event["kind"] == "activate"` | Local state/value operations | Handled | [114](../../crates/crysirror-qlie/src/adapter/dialogs/choice.rs#L114) |

### Adapter/dialogs/color.rs / QlieVm::color_dialog_method

```rust
fn color_dialog_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `event["kind"] == "activate"` | u64::from | Handled | [47](../../crates/crysirror-qlie/src/adapter/dialogs/color.rs#L47) |

### Adapter/dialogs/file.rs / QlieVm::file_dialog_method

```rust
fn file_dialog_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "o"` | Local state/value operations | Handled | [53](../../crates/crysirror-qlie/src/adapter/dialogs/file.rs#L53) |

### Adapter/dialogs/font.rs / QlieVm::font_dialog

```rust
fn font_dialog(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `a[1].text().is_empty()` | Local state/value operations | Handled | [83](../../crates/crysirror-qlie/src/adapter/dialogs/font.rs#L83) |
| `condition` | `id == dialog.root + 5 && kind == "activate" \|\| id == dialog.field && kind == "cancel"` | Local state/value operations | Handled | [147](../../crates/crysirror-qlie/src/adapter/dialogs/font.rs#L147) |
| `condition` | `id == dialog.button && kind == "activate" \|\| id == dialog.field && kind == "submit"` | Local state/value operations | Handled | [152](../../crates/crysirror-qlie/src/adapter/dialogs/font.rs#L152) |
| `condition` | `kind == "change" && (dialog.root + 10..=dialog.root + 13).contains(&id)` | Local state/value operations | Handled | [156](../../crates/crysirror-qlie/src/adapter/dialogs/font.rs#L156) |
| `condition` | `kind == "activate" && id == dialog.root + 14` | self.submit | Handled | [168](../../crates/crysirror-qlie/src/adapter/dialogs/font.rs#L168) |
| `condition` | `kind == "change" && (dialog.root + 20..=dialog.root + 22).contains(&id)` | serde_json::from_slice, h.query_engine, EngineQuery::UiWidget, self.submit | Handled | [172](../../crates/crysirror-qlie/src/adapter/dialogs/font.rs#L172) |
| `condition` | `kind == "activate" && matches!(id,value if value==dialog.root+6\|\|value==dialog.root+7)` | self.submit | Handled | [193](../../crates/crysirror-qlie/src/adapter/dialogs/font.rs#L193) |
| `condition; under receiver=kind == "activate" && matches!(id,value if value==dialog.root+6\|\|value==dialog.root+7)` | `id == dialog.root + 6` | Local state/value operations | Handled | [196](../../crates/crysirror-qlie/src/adapter/dialogs/font.rs#L196) |

### Adapter/dialogs/list.rs / QlieVm::list_dialog

```rust
fn list_dialog(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `id == dialog.button && kind == "activate" \|\| kind == "cancel"` | Local state/value operations | Handled | [148](../../crates/crysirror-qlie/src/adapter/dialogs/list.rs#L148) |
| `condition` | `kind != "activate"` | Local state/value operations | Handled | [152](../../crates/crysirror-qlie/src/adapter/dialogs/list.rs#L152) |
| `condition` | `id == dialog.root + 6 \|\| id == dialog.root + 7` | self.list_dialog_read_fields, self.list_dialog_rows | Handled | [155](../../crates/crysirror-qlie/src/adapter/dialogs/list.rs#L155) |
| `condition` | `id == dialog.root + 6` | Local state/value operations | Handled | [157](../../crates/crysirror-qlie/src/adapter/dialogs/list.rs#L157) |
| `condition` | `id == dialog.root + 5 && picker.clipboard.is_none()` | self.list_dialog_read_fields, h.begin_desktop_request, self.submit | Handled | [166](../../crates/crysirror-qlie/src/adapter/dialogs/list.rs#L166) |

### Adapter/files.rs / decode_list

```rust
fn decode_list(bytes: Vec<u8>, mode: i32, key: i32) -> Option<Vec<u8>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `mode == 1` | crysirror_resource::lane_feedback::decrypt | Handled | [362](../../crates/crysirror-qlie/src/adapter/files.rs#L362) |

### Adapter/files.rs / encode_list

```rust
fn encode_list(text: &[u8], mode: i32, key: i32) -> Option<Vec<u8>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `mode` | `0` | Local state/value operations | Handled | [375](../../crates/crysirror-qlie/src/adapter/files.rs#L375) |
| `mode` | `1` | crysirror_resource::lane_feedback::encrypt | Handled | [376](../../crates/crysirror-qlie/src/adapter/files.rs#L376) |
| `mode` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [382](../../crates/crysirror-qlie/src/adapter/files.rs#L382) |

### Adapter/files.rs / QlieVm::file_method

```rust
fn file_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        kind: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == "path"` | crate::program::canonical, Value::Int, i32::from | Partial: unsupported QLIE path method {op} | [137](../../crates/crysirror-qlie/src/adapter/files.rs#L137) |
| `op; under receiver=kind == "path"` | `_` | Local state/value operations | Unsupported: unsupported QLIE path method {op} | [174](../../crates/crysirror-qlie/src/adapter/files.rs#L174) |
| `condition; under op="g" \| "gl"` | `op == "g"` | Local state/value operations | Handled | [318](../../crates/crysirror-qlie/src/adapter/files.rs#L318) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported QLIE file method {op} | [337](../../crates/crysirror-qlie/src/adapter/files.rs#L337) |

### Adapter/files.rs / QlieVm::list_file_method

```rust
fn list_file_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "lff"` | self.pool.spawn, VfsPath::new, crysirror_resource::read_all, crate::program::decode_text | Handled | [406](../../crates/crysirror-qlie/src/adapter/files.rs#L406) |
| `condition` | `op == "lff"` | Value::Int, self.objects.get_mut, super::objects::strings_install | Handled | [445](../../crates/crysirror-qlie/src/adapter/files.rs#L445) |

### Adapter/filters.rs / constant_mode

```rust
fn constant_mode(value: &str) -> Result<crysirror_image::rgb_lut::ConstantByteBlend>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `(id, value.to_ascii_lowercase().as_str())` | `(0 \| 1, _) \| (_, "" \| "pass" \| "normal")` | Local state/value operations | Handled | [15](../../crates/crysirror-qlie/src/adapter/filters.rs#L15) |
| `(id, value.to_ascii_lowercase().as_str())` | `(2, _) \| (_, "screen")` | Local state/value operations | Handled | [16](../../crates/crysirror-qlie/src/adapter/filters.rs#L16) |
| `(id, value.to_ascii_lowercase().as_str())` | `(3, _) \| (_, "multiple" \| "multiply" \| "modulate")` | Local state/value operations | Handled | [17](../../crates/crysirror-qlie/src/adapter/filters.rs#L17) |
| `(id, value.to_ascii_lowercase().as_str())` | `(4, _) \| (_, "difference")` | Local state/value operations | Handled | [18](../../crates/crysirror-qlie/src/adapter/filters.rs#L18) |
| `(id, value.to_ascii_lowercase().as_str())` | `(5, _) \| (_, "lighten")` | Local state/value operations | Handled | [19](../../crates/crysirror-qlie/src/adapter/filters.rs#L19) |
| `(id, value.to_ascii_lowercase().as_str())` | `(6, _) \| (_, "darken")` | Local state/value operations | Handled | [20](../../crates/crysirror-qlie/src/adapter/filters.rs#L20) |
| `(id, value.to_ascii_lowercase().as_str())` | `(7, _) \| (_, "add" \| "lineardodge")` | Local state/value operations | Handled | [21](../../crates/crysirror-qlie/src/adapter/filters.rs#L21) |
| `(id, value.to_ascii_lowercase().as_str())` | `(8, _) \| (_, "sub")` | Local state/value operations | Handled | [22](../../crates/crysirror-qlie/src/adapter/filters.rs#L22) |
| `(id, value.to_ascii_lowercase().as_str())` | `(9, _) \| (_, "subnot" \| "linearburn")` | Local state/value operations | Handled | [23](../../crates/crysirror-qlie/src/adapter/filters.rs#L23) |
| `(id, value.to_ascii_lowercase().as_str())` | `(10, _) \| (_, "exclusion")` | Local state/value operations | Handled | [24](../../crates/crysirror-qlie/src/adapter/filters.rs#L24) |
| `(id, value.to_ascii_lowercase().as_str())` | `(11, _) \| (_, "overlay")` | Local state/value operations | Handled | [25](../../crates/crysirror-qlie/src/adapter/filters.rs#L25) |
| `(id, value.to_ascii_lowercase().as_str())` | `(12, _) \| (_, "hardlight")` | Local state/value operations | Handled | [26](../../crates/crysirror-qlie/src/adapter/filters.rs#L26) |
| `(id, value.to_ascii_lowercase().as_str())` | `(13, _) \| (_, "linearlight")` | Local state/value operations | Handled | [27](../../crates/crysirror-qlie/src/adapter/filters.rs#L27) |
| `(id, value.to_ascii_lowercase().as_str())` | `(14, _) \| (_, "pinlight")` | Local state/value operations | Handled | [28](../../crates/crysirror-qlie/src/adapter/filters.rs#L28) |
| `(id, value.to_ascii_lowercase().as_str())` | `_` | Local state/value operations | Unsupported: unsupported QLIE constant blend {value} | [29](../../crates/crysirror-qlie/src/adapter/filters.rs#L29) |

### Adapter/filters.rs / luminance_map

```rust
fn luminance_map(a: &[String]) -> Result<serde_json::Value>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `a[0].as_str()` | `"binalize"` | f64::from | Handled | [49](../../crates/crysirror-qlie/src/adapter/filters.rs#L49) |
| `a[0].as_str()` | `"gmap2"` | Local state/value operations | Handled | [58](../../crates/crysirror-qlie/src/adapter/filters.rs#L58) |
| `a[0].as_str()` | `"gmap3"` | Local state/value operations | Handled | [67](../../crates/crysirror-qlie/src/adapter/filters.rs#L67) |
| `a[0].as_str()` | `_` | Local state/value operations | Unsupported: QLIE unknown colour-map method | [84](../../crates/crysirror-qlie/src/adapter/filters.rs#L84) |

### Adapter/filters.rs / QlieVm::filter_steps

```rust
fn filter_steps(&self, source: &str) -> Result<Vec<Step>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under a[0].as_str()="zoom"\|"zoom2"` | `a[0]=="zoom"` | Local state/value operations | Handled | [277](../../crates/crysirror-qlie/src/adapter/filters.rs#L277) |
| `condition; under a[0].as_str()="range" \| "toneline"` | `a[0]=="range"` | Local state/value operations | Handled | [298](../../crates/crysirror-qlie/src/adapter/filters.rs#L298) |
| `a[0].as_str()` | `"blend"` | Step::Effects, serde_json::to_vec, std::mem::take, crate::program::canonical, self.config.assets.get | Handled | [191](../../crates/crysirror-qlie/src/adapter/filters.rs#L191) |
| `a[0].as_str()` | `"goverlay"` | Local state/value operations | Handled | [220](../../crates/crysirror-qlie/src/adapter/filters.rs#L220) |
| `a[0].as_str()` | `"blurmask"` | Local state/value operations | Handled | [226](../../crates/crysirror-qlie/src/adapter/filters.rs#L226) |
| `a[0].as_str()` | `"distwave"` | f64::from, self.random.as_ref, Vec::new | Partial: unsupported QLIE distwave waveform {value} / unsupported QLIE distwave edge {value} | [239](../../crates/crysirror-qlie/src/adapter/filters.rs#L239) |
| `a[0].as_str()` | `"resize"` | crate::expression::parse_integer | Handled | [256](../../crates/crysirror-qlie/src/adapter/filters.rs#L256) |
| `a[0].as_str()` | `"clipmask"` | Local state/value operations | Handled | [267](../../crates/crysirror-qlie/src/adapter/filters.rs#L267) |
| `a[0].as_str()` | `"zoom"\|"zoom2"` | f64::from | Handled | [274](../../crates/crysirror-qlie/src/adapter/filters.rs#L274) |
| `a[0].as_str()` | `"stretch"` | Local state/value operations | Handled | [281](../../crates/crysirror-qlie/src/adapter/filters.rs#L281) |
| `a[0].as_str()` | `"sphere"` | Local state/value operations | Handled | [287](../../crates/crysirror-qlie/src/adapter/filters.rs#L287) |
| `a[0].as_str()` | `"binalize"\|"gmap2"\|"gmap3"` | Local state/value operations | Handled | [288](../../crates/crysirror-qlie/src/adapter/filters.rs#L288) |
| `a[0].as_str()` | `"gamma"` | crysirror_image::rgb_lut::RgbLookup::gamma_byte_ramp, f64::from | Handled | [289](../../crates/crysirror-qlie/src/adapter/filters.rs#L289) |
| `a[0].as_str()` | `"bright"` | crysirror_image::rgb_lut::RgbLookup::brightness_contrast_byte250, f64::from | Handled | [293](../../crates/crysirror-qlie/src/adapter/filters.rs#L293) |
| `a[0].as_str()` | `"range" \| "toneline"` | crysirror_image::rgb_lut::RgbLookup::linear_byte_ramp | Handled | [297](../../crates/crysirror-qlie/src/adapter/filters.rs#L297) |
| `a[0].as_str()` | `"color"` | crysirror_image::rgb_lut::RgbLookup::constant_byte256 | Handled | [310](../../crates/crysirror-qlie/src/adapter/filters.rs#L310) |
| `a[0].as_str()` | `"chroma"` | f64::from | Handled | [325](../../crates/crysirror-qlie/src/adapter/filters.rs#L325) |
| `a[0].as_str()` | `"huechroma"` | f64::from | Handled | [333](../../crates/crysirror-qlie/src/adapter/filters.rs#L333) |
| `a[0].as_str()` | `"blur"` | Local state/value operations | Handled | [339](../../crates/crysirror-qlie/src/adapter/filters.rs#L339) |
| `a[0].as_str()` | `"colorfill"` | crysirror_image::rgb_lut::RgbLookup::constant_byte256 | Handled | [350](../../crates/crysirror-qlie/src/adapter/filters.rs#L350) |
| `a[0].as_str()` | `"flip"` | Local state/value operations | Handled | [368](../../crates/crysirror-qlie/src/adapter/filters.rs#L368) |
| `a[0].as_str()` | `"mirror"` | Local state/value operations | Handled | [370](../../crates/crysirror-qlie/src/adapter/filters.rs#L370) |
| `a[0].as_str()` | `"mosaic" \| "mosic"` | Local state/value operations | Handled | [372](../../crates/crysirror-qlie/src/adapter/filters.rs#L372) |
| `a[0].as_str()` | `"canvas"` | Local state/value operations | Handled | [379](../../crates/crysirror-qlie/src/adapter/filters.rs#L379) |
| `a[0].as_str()` | `_` | Local state/value operations | Unsupported: unsupported QLIE resource filter {command} | [380](../../crates/crysirror-qlie/src/adapter/filters.rs#L380) |

### Adapter/generator.rs / QlieVm::generator_method

```rust
fn generator_method(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "g"` | h.now_ms | Handled | [126](../../crates/crysirror-qlie/src/adapter/generator.rs#L126) |
| `condition` | `!reset && (source.is_empty() \|\| self.objects[id].generator.is_some()) && self.objects[id] .properties .get("generator_source") .and_then(\|v\| v.first()) .map(Value::text) .as_deref() == Some(source.as_str())` | Local state/value operations | Handled | [162](../../crates/crysirror-qlie/src/adapter/generator.rs#L162) |

### Adapter/generator.rs / QlieVm::update_generators

```rust
fn update_generators(&mut self, h: &mut dyn HostServices) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(o.kind.as_str(), "cam" \| "camex")` | Local state/value operations | Handled | [346](../../crates/crysirror-qlie/src/adapter/generator.rs#L346) |

### Adapter/generator/string.rs / parse

```rust
fn parse(source: &str, seed: u32, now: u64) -> Result<BTreeMap<u8, Generator>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name.as_str()` | `"none"` | Local state/value operations | Handled | [33](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L33) |
| `name.as_str()` | `"random"` | Local state/value operations | Handled | [34](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L34) |
| `name.as_str()` | `"absrandom"` | Local state/value operations | Handled | [35](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L35) |
| `name.as_str()` | `"square"` | Local state/value operations | Handled | [36](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L36) |
| `name.as_str()` | `"abssquare"` | Local state/value operations | Handled | [37](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L37) |
| `name.as_str()` | `"triangle"` | Local state/value operations | Handled | [38](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L38) |
| `name.as_str()` | `"abstriangle"` | Local state/value operations | Handled | [39](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L39) |
| `name.as_str()` | `"sin"` | Local state/value operations | Handled | [40](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L40) |
| `name.as_str()` | `"abssin"` | Local state/value operations | Handled | [41](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L41) |
| `name.as_str()` | `"randomlinear"` | Local state/value operations | Handled | [42](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L42) |
| `name.as_str()` | `"absrandomlinear"` | Local state/value operations | Handled | [43](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L43) |
| `name.as_str()` | `"randombezier"` | Local state/value operations | Handled | [44](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L44) |
| `name.as_str()` | `"absrandombezier"` | Local state/value operations | Handled | [45](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L45) |
| `name.as_str()` | `_` | Local state/value operations | Unsupported: unsupported QLIE generator wave {name} | [46](../../crates/crysirror-qlie/src/adapter/generator/string.rs#L46) |

### Adapter/gesture_guide.rs / QlieVm::gesture_guide_method

```rust
fn gesture_guide_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [96](../../crates/crysirror-qlie/src/adapter/gesture_guide.rs#L96) |

### Adapter/glyph_pictures.rs / QlieVm::glyph_picture_method

```rust
fn glyph_picture_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<Option<bool>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(op, "glpi" \| "glpo" \| "glps" \| "glpf" \| "glpa" \| "gt")` | Local state/value operations | Handled | [267](../../crates/crysirror-qlie/src/adapter/glyph_pictures.rs#L267) |
| `condition` | `matches!(op, "glpi" \| "glpo" \| "glps" \| "glpf" \| "glpa" \| "gt")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [267](../../crates/crysirror-qlie/src/adapter/glyph_pictures.rs#L267) |
| `op` | `_` | Local state/value operations | Handled | [385](../../crates/crysirror-qlie/src/adapter/glyph_pictures.rs#L385) |

### Adapter/image_native.rs / QlieVm::image_native_method

```rust
fn image_native_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="p2" \| "p3"` | `op == "p2"` | Local state/value operations | Handled | [22](../../crates/crysirror-qlie/src/adapter/image_native.rs#L22) |
| `condition; under op="p2" \| "p3"` | `op == "p3"` | Local state/value operations | Handled | [28](../../crates/crysirror-qlie/src/adapter/image_native.rs#L28) |
| `condition; under op="?p2" \| "?p3"` | `op == "?p3"` | Local state/value operations | Handled | [65](../../crates/crysirror-qlie/src/adapter/image_native.rs#L65) |
| `op; under op="?in" \| "?out" \| "?ps" \| "?sp" \| "?tf" \| "?tab" \| "?vtn" \| "?alr"` | `_` | Local state/value operations | Handled | [134](../../crates/crysirror-qlie/src/adapter/image_native.rs#L134) |
| `condition; under op="bc"` | `o.kind == "sbtn"` | self.button_callbacks.push_back | Handled | [167](../../crates/crysirror-qlie/src/adapter/image_native.rs#L167) |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [172](../../crates/crysirror-qlie/src/adapter/image_native.rs#L172) |

### Adapter/input_device.rs / QlieVm::input_device_method

```rust
fn input_device_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="?bsv" \| "?swe"` | `op == "?swe"` | Local state/value operations | Handled | [139](../../crates/crysirror-qlie/src/adapter/input_device.rs#L139) |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [156](../../crates/crysirror-qlie/src/adapter/input_device.rs#L156) |

### Adapter/input_device.rs / QlieVm::synthetic_key

```rust
fn synthetic_key(&mut self, code: i32) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `code & bit != 0` | self.synthetic_key | Handled | [169](../../crates/crysirror-qlie/src/adapter/input_device.rs#L169) |
| `condition` | `matches!(key, 0xF0 \| 0xF1)` | Local state/value operations | Handled | [176](../../crates/crysirror-qlie/src/adapter/input_device.rs#L176) |
| `code & 0xF0000` | `0x00000` | Local state/value operations | Handled | [181](../../crates/crysirror-qlie/src/adapter/input_device.rs#L181) |
| `code & 0xF0000` | `0x10000` | Local state/value operations | Handled | [185](../../crates/crysirror-qlie/src/adapter/input_device.rs#L185) |
| `code & 0xF0000` | `0x20000 \| 0x30000 \| 0x40000` | Local state/value operations | Handled | [186](../../crates/crysirror-qlie/src/adapter/input_device.rs#L186) |
| `code & 0xF0000` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [190](../../crates/crysirror-qlie/src/adapter/input_device.rs#L190) |

### Adapter/keys.rs / gesture_bit

```rust
fn gesture_bit(key: i32) -> Option<u64>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `0x100..=0x117` | Local state/value operations | Handled | [38](../../crates/crysirror-qlie/src/adapter/keys.rs#L38) |
| `key` | `0x120` | Local state/value operations | Handled | [39](../../crates/crysirror-qlie/src/adapter/keys.rs#L39) |
| `key` | `0x121` | Local state/value operations | Handled | [40](../../crates/crysirror-qlie/src/adapter/keys.rs#L40) |
| `key` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [41](../../crates/crysirror-qlie/src/adapter/keys.rs#L41) |

### Adapter/keys.rs / QlieVm::key_without_drag

```rust
fn key_without_drag(&self, code: i32, edge: Edge) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.keys.gesture_mask & bit != 0 && range.contains(&key)` | self.key_edge, i32::from | Handled | [131](../../crates/crysirror-qlie/src/adapter/keys.rs#L131) |
| `condition` | `matches!(key, 1 \| 2 \| 4)` | self.key_edge, self.swipe.dragging, self.swipe.latched | Handled | [135](../../crates/crysirror-qlie/src/adapter/keys.rs#L135) |

### Adapter/keys.rs / QlieVm::native_key_active

```rust
fn native_key_active(&self, code: i32) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code & 0xF0000` | `0x00000 \| 0x80000` | self.key_edge | Handled | [146](../../crates/crysirror-qlie/src/adapter/keys.rs#L146) |
| `code & 0xF0000` | `0x10000 \| 0x90000` | self.key_without_drag | Handled | [147](../../crates/crysirror-qlie/src/adapter/keys.rs#L147) |
| `code & 0xF0000` | `0x20000 \| 0xA0000` | self.key_edge | Handled | [148](../../crates/crysirror-qlie/src/adapter/keys.rs#L148) |
| `code & 0xF0000` | `0x30000 \| 0xB0000` | self.key_edge | Handled | [151](../../crates/crysirror-qlie/src/adapter/keys.rs#L151) |
| `code & 0xF0000` | `0x40000` | self.key_edge | Handled | [152](../../crates/crysirror-qlie/src/adapter/keys.rs#L152) |
| `code & 0xF0000` | `0x50000` | self.key_edge | Handled | [153](../../crates/crysirror-qlie/src/adapter/keys.rs#L153) |
| `code & 0xF0000` | `0xC0000` | self.key_without_drag | Handled | [154](../../crates/crysirror-qlie/src/adapter/keys.rs#L154) |
| `code & 0xF0000` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [155](../../crates/crysirror-qlie/src/adapter/keys.rs#L155) |

### Adapter/math.rs / QlieVm::math_method

```rust
fn math_method(
        &mut self,
        m: &mut Machine,
        op: &str,
        args: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="min" \| "max"` | `op == "min"` | Local state/value operations | Handled | [94](../../crates/crysirror-qlie/src/adapter/math.rs#L94) |
| `op; under op="sqrt" \| "sin" \| "cos" \| "tan"` | `_` | Local state/value operations | Handled | [117](../../crates/crysirror-qlie/src/adapter/math.rs#L117) |
| `condition; under op="pow" \| "atan"` | `op == "pow"` | f64::from | Handled | [134](../../crates/crysirror-qlie/src/adapter/math.rs#L134) |
| `condition; under op="abs" \| "sqr"` | `op == "abs"` | Local state/value operations | Handled | [195](../../crates/crysirror-qlie/src/adapter/math.rs#L195) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported QLIE math method \\{op} | [203](../../crates/crysirror-qlie/src/adapter/math.rs#L203) |

### Adapter/math.rs / QlieVm::misc_method

```rust
fn misc_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        args: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="gsf"` | `matches!(selector, 0x1000 \| 0x1001)` | Local state/value operations | Handled | [292](../../crates/crysirror-qlie/src/adapter/math.rs#L292) |
| `condition; under op="gsf"` | `matches!(selector, 0x1000 \| 0x1001)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [292](../../crates/crysirror-qlie/src/adapter/math.rs#L292) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported QLIE miscellaneous method \\{op} | [303](../../crates/crysirror-qlie/src/adapter/math.rs#L303) |

### Adapter/message.rs / QlieVm::message_method

```rust
fn message_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        ins: &Instruction,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="o" \| "t" \| "n"` | `op == "n"` | Local state/value operations | Handled | [699](../../crates/crysirror-qlie/src/adapter/message.rs#L699) |
| `condition; under op="o" \| "t" \| "n"` | `op == "t"` | Local state/value operations | Handled | [701](../../crates/crysirror-qlie/src/adapter/message.rs#L701) |
| `condition; under op="kwb" \| "kwe"` | `op == "kwb"` | Local state/value operations | Handled | [937](../../crates/crysirror-qlie/src/adapter/message.rs#L937) |
| `op; under op="?kwb" \| "?kwe" \| "?nsw"` | `_` | Local state/value operations | Handled | [990](../../crates/crysirror-qlie/src/adapter/message.rs#L990) |
| `condition; under op="kwd" \| "tlt"` | `op == "kwd"` | i32::from | Handled | [1004](../../crates/crysirror-qlie/src/adapter/message.rs#L1004) |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [1053](../../crates/crysirror-qlie/src/adapter/message.rs#L1053) |

### Adapter/minor_kinds.rs / QlieVm::minor_kind_method

```rust
fn minor_kind_method(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        kind: &str,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<Option<bool>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under (kind, op)=("ppngpool", "d")` | `name.to_ascii_lowercase().ends_with(".png")` | self.resource_candidates, self.config.assets.contains_key, self.png_pool.insert | Handled | [38](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L38) |
| `condition; under (kind, op)=("twitter", "s" \| "url")` | `op == "url"` | Local state/value operations | Handled | [58](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L58) |
| `(kind, op)` | `("ext", "s")` | self.global_strings.insert | Handled | [27](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L27) |
| `(kind, op)` | `("ext", "i")` | Local state/value operations | Empty handler: Original no-op status not established | [30](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L30) |
| `(kind, op)` | `("ppngpool", "d")` | self.resource_candidates, self.config.assets.contains_key, self.png_pool.insert | Handled | [35](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L35) |
| `(kind, op)` | `("ppngpool", "a")` | self.png_pool.remove | Handled | [47](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L47) |
| `(kind, op)` | `("ppngpool", "cc")` | self.png_pool.clear | Handled | [50](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L50) |
| `(kind, op)` | `("twitter", "s" \| "url")` | self.objects.get_mut | Handled | [55](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L55) |
| `(kind, op)` | `("twitter", "?g")` | Value::Int | Handled | [63](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L63) |
| `(kind, op)` | `("twitter", "i")` | self.objects.get_mut | Handled | [75](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L75) |
| `(kind, op)` | `("twitter", "auth" \| "post")` | h.append_log | Handled | [80](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L80) |
| `(kind, op)` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [85](../../crates/crysirror-qlie/src/adapter/minor_kinds.rs#L85) |

### Adapter/misc_native.rs / QlieVm::file_query

```rust
fn file_query(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "bsno" \|\| (op == "fsha" && name.eq_ignore_ascii_case("self"))` | VfsPath::new, crate::program::canonical, h.storage, self.pool.spawn, crysirror_resource::checksum::sha256 | Handled | [415](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L415) |
| `condition` | `self.misc_io.is_none() && op == "fid"` | Value::Int, self.capability_path, h.storage, self.pool.spawn, MiscIo::Exists | Handled | [433](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L433) |

### Adapter/misc_native.rs / QlieVm::misc_native_method

```rust
fn misc_native_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<Option<bool>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="exec" \| "exct"` | `op == "exct" && target.contains("://")` | self.open_web_link | Handled | [311](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L311) |
| `a[2].integer()?; under op="code"` | `0` | Local state/value operations | Handled | [324](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L324) |
| `a[2].integer()?; under op="code"` | `v` | Local state/value operations | Handled | [325](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L325) |
| `condition; under op="code"` | `mode == 0` | Local state/value operations | Handled | [328](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L328) |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [338](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L338) |

### Adapter/misc_native.rs / QlieVm::resource_to_file

```rust
fn resource_to_file(&mut self, h: &mut dyn HostServices, m: &mut Machine, a: &[Value]) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `a[0].text().is_empty()` | Local state/value operations | Handled | [537](../../crates/crysirror-qlie/src/adapter/misc_native.rs#L537) |

### Adapter/native_system_data.rs / parse_svar_block

```rust
fn parse_svar_block(
    block: &[u8],
    seed: u32,
    is_unicode: bool,
) -> Result<(
    BTreeMap<String, Value>,
    BTreeMap<String, usize>,
    BTreeMap<String, String>,
    BTreeMap<String, Vec<usize>>,
)>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == 3` | Local state/value operations | Handled | [195](../../crates/crysirror-qlie/src/adapter/native_system_data.rs#L195) |
| `condition` | `kind == 0` | Value::Int | Handled | [206](../../crates/crysirror-qlie/src/adapter/native_system_data.rs#L206) |
| `condition` | `kind == 0` | Local state/value operations | Handled | [217](../../crates/crysirror-qlie/src/adapter/native_system_data.rs#L217) |

### Adapter/native_wait.rs / QlieVm::frame_wait_method

```rust
fn frame_wait_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "?msd"` | Value::Int, i32::from | Handled | [308](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L308) |

### Adapter/native_wait.rs / QlieVm::wait_of

```rust
fn wait_of(&self, record: &Record, now: u64, m: &mut Machine) -> Result<Option<Wait>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `record.mode` | `0` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [246](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L246) |
| `record.mode` | `1` | Value::Int | Handled | [247](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L247) |
| `record.mode` | `2` | Wait::Stop | Handled | [251](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L251) |
| `record.mode` | `3` | Wait::FixedClock | Handled | [258](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L258) |
| `record.mode` | `4` | Wait::Clock | Handled | [259](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L259) |
| `record.mode` | `5` | self.clock_slot | Handled | [260](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L260) |
| `record.mode` | `6` | Local state/value operations | Handled | [264](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L264) |
| `record.mode` | `7 \| 8` | Local state/value operations | Handled | [265](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L265) |
| `record.mode` | `9` | Local state/value operations | Handled | [266](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L266) |
| `record.mode` | `10` | Local state/value operations | Handled | [267](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L267) |
| `record.mode` | `mode` | Local state/value operations | Unsupported: QLIE msd wait mode {mode} is not a native mode | [268](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L268) |

### Adapter/native_wait.rs / QlieVm::wait_statement

```rust
fn wait_statement(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[String],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [107](../../crates/crysirror-qlie/src/adapter/native_wait.rs#L107) |

### Adapter/objects.rs / log_plain_text

```rust
fn log_plain_text(source: &str) -> String
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `(name, parts.len())` | `("lim", 3)` | crate::expression::parse_integer | Handled | [35](../../crates/crysirror-qlie/src/adapter/objects.rs#L35) |
| `(name, parts.len())` | `("pc" \| "pr", 2) \| ("rb", 3)` | Local state/value operations | Handled | [39](../../crates/crysirror-qlie/src/adapter/objects.rs#L39) |
| `(name, parts.len())` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [40](../../crates/crysirror-qlie/src/adapter/objects.rs#L40) |

### Adapter/objects.rs / native_key

```rust
fn native_key(code: i32) -> Result<u64>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code & 0xffff` | `0xf0` | Local state/value operations | Handled | [82](../../crates/crysirror-qlie/src/adapter/objects.rs#L82) |
| `code & 0xffff` | `0xf1` | Local state/value operations | Handled | [83](../../crates/crysirror-qlie/src/adapter/objects.rs#L83) |
| `code & 0xffff` | `value` | B::windows_virtual_key | Partial: unsupported QLIE input key {code:#x} | [84](../../crates/crysirror-qlie/src/adapter/objects.rs#L84) |

### Adapter/objects.rs / set_name_value

```rust
fn set_name_value(o: &mut Object, name: &str, value: &str) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(line) = o.lines.iter_mut().find(\|l\| { l.split_once('=') .is_some_and(\|p\| p.0.eq_ignore_ascii_case(name)) })` | Local state/value operations | Handled | [69](../../crates/crysirror-qlie/src/adapter/objects.rs#L69) |

### Adapter/objects.rs / QlieVm::free_object

```rust
fn free_object(&mut self, h: &mut dyn HostServices, o: Object) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `o.kind == "bar"` | self.objects.remove, self.free_object | Handled | [264](../../crates/crysirror-qlie/src/adapter/objects.rs#L264) |
| `condition` | `matches!(o.kind.as_str(), "cam" \| "camex") && o.properties.contains_key("col")` | self.remove_layer_if_present | Handled | [278](../../crates/crysirror-qlie/src/adapter/objects.rs#L278) |
| `condition` | `o.kind == "snd" && o.channel != 0` | h.submit_audio | Handled | [287](../../crates/crysirror-qlie/src/adapter/objects.rs#L287) |

### Adapter/objects.rs / QlieVm::object

```rust
fn object(&mut self, m: &Machine) -> Result<String>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(kind.as_str(), "rep" \| "path")` | Self::builtin | Handled | [346](../../crates/crysirror-qlie/src/adapter/objects.rs#L346) |
| `condition` | `id.starts_with("system/")` | Local state/value operations | Handled | [358](../../crates/crysirror-qlie/src/adapter/objects.rs#L358) |
| `condition` | `id.starts_with("object/")` | Local state/value operations | Handled | [360](../../crates/crysirror-qlie/src/adapter/objects.rs#L360) |

### Adapter/objects.rs / QlieVm::object_method

```rust
fn object_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        ins: &Instruction,
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `self.objects[&id].kind.as_str()` | `"dsnd"` | Local state/value operations | Handled | [384](../../crates/crysirror-qlie/src/adapter/objects.rs#L384) |
| `self.objects[&id].kind.as_str()` | `"csr"` | Local state/value operations | Handled | [385](../../crates/crysirror-qlie/src/adapter/objects.rs#L385) |
| `self.objects[&id].kind.as_str()` | `"scsr"` | Local state/value operations | Handled | [386](../../crates/crysirror-qlie/src/adapter/objects.rs#L386) |
| `self.objects[&id].kind.as_str()` | `"show"` | Local state/value operations | Handled | [391](../../crates/crysirror-qlie/src/adapter/objects.rs#L391) |
| `self.objects[&id].kind.as_str()` | `other` | Local state/value operations | Handled | [392](../../crates/crysirror-qlie/src/adapter/objects.rs#L392) |
| `condition` | `matches!(kind.as_str(), "file" \| "path")` | self.file_method | Handled | [407](../../crates/crysirror-qlie/src/adapter/objects.rs#L407) |
| `condition` | `matches!(kind.as_str(), "table" \| "list") && matches!(op, "lff" \| "stf")` | self.list_file_method | Handled | [410](../../crates/crysirror-qlie/src/adapter/objects.rs#L410) |
| `condition` | `matches!(kind.as_str(), "table" \| "list")` | self.objects.get_mut, self.resolve, crate::program::canonical, strings::install_text, Value::Int | Partial: unsupported QLIE {kind} method \\{op} | [413](../../crates/crysirror-qlie/src/adapter/objects.rs#L413) |
| `condition; under receiver=matches!(kind.as_str(), "table" \| "list") / op="?s"` | `kind == "table"` | Local state/value operations | Handled | [468](../../crates/crysirror-qlie/src/adapter/objects.rs#L468) |
| `condition; under receiver=matches!(kind.as_str(), "table" \| "list") / op="s"` | `kind == "table"` | Local state/value operations | Handled | [490](../../crates/crysirror-qlie/src/adapter/objects.rs#L490) |
| `condition; under receiver=matches!(kind.as_str(), "table" \| "list") / op="txt"` | `kind == "list"` | String::new | Handled | [502](../../crates/crysirror-qlie/src/adapter/objects.rs#L502) |
| `condition; under receiver=matches!(kind.as_str(), "table" \| "list") / op="d"` | `kind == "table"` | usize::try_from | Handled | [573](../../crates/crysirror-qlie/src/adapter/objects.rs#L573) |
| `condition; under receiver=matches!(kind.as_str(), "table" \| "list") / op="idx" \| "idxn"` | `op == "idx"` | Local state/value operations | Handled | [674](../../crates/crysirror-qlie/src/adapter/objects.rs#L674) |
| `op; under receiver=matches!(kind.as_str(), "table" \| "list")` | `_` | Local state/value operations | Unsupported: unsupported QLIE {kind} method \\{op} | [698](../../crates/crysirror-qlie/src/adapter/objects.rs#L698) |
| `condition` | `matches!(kind.as_str(), "ext" \| "ppngpool" \| "twitter")` | self.minor_kind_method | Unsupported: unsupported QLIE {kind} method \\{op} | [702](../../crates/crysirror-qlie/src/adapter/objects.rs#L702) |
| `condition` | `kind == "reg"` | self.reg_method | Handled | [708](../../crates/crysirror-qlie/src/adapter/objects.rs#L708) |
| `condition` | `kind == "clip"` | self.clip_method | Handled | [711](../../crates/crysirror-qlie/src/adapter/objects.rs#L711) |
| `condition` | `kind == "sdat"` | self.sdat_method | Handled | [714](../../crates/crysirror-qlie/src/adapter/objects.rs#L714) |
| `condition` | `kind == "dlgs"` | self.dialog_method | Handled | [717](../../crates/crysirror-qlie/src/adapter/objects.rs#L717) |
| `condition` | `kind == "cfg"` | self.config_settings_map, self.objects.get_mut, crate::expression::parse_integer, super::cfg_settings::load, self.cfg_setting_method | Partial: unsupported QLIE cfg method \\{op} | [720](../../crates/crysirror-qlie/src/adapter/objects.rs#L720) |
| `condition; under receiver=kind == "cfg"` | `!self.objects[&id] .properties .contains_key("native/config_loaded")` | self.config_settings_map, self.objects.get_mut, crate::expression::parse_integer, super::cfg_settings::load | Handled | [721](../../crates/crysirror-qlie/src/adapter/objects.rs#L721) |
| `condition; under receiver=kind == "cfg"` | `let Some(name) = settings.get(&format!("font[{index}].name"))` | Local state/value operations | Handled | [784](../../crates/crysirror-qlie/src/adapter/objects.rs#L784) |
| `condition; under receiver=kind == "cfg" / op="fs" \| "smr"` | `op == "fs"` | Local state/value operations | Handled | [810](../../crates/crysirror-qlie/src/adapter/objects.rs#L810) |
| `condition; under receiver=kind == "cfg" / op="ma" \| "ma2"` | `op == "ma2"` | Local state/value operations | Handled | [872](../../crates/crysirror-qlie/src/adapter/objects.rs#L872) |
| `condition; under receiver=kind == "cfg" / op="?ma" \| "?ma2"` | `op == "?ma2"` | Value::Int | Handled | [891](../../crates/crysirror-qlie/src/adapter/objects.rs#L891) |
| `condition; under receiver=kind == "cfg" / op="?vtv" \| "?vtm"` | `op == "?vtm"` | i32::from | Handled | [924](../../crates/crysirror-qlie/src/adapter/objects.rs#L924) |
| `condition; under receiver=kind == "cfg" / op="?cv" \| "?cvv" \| "?cvm" \| "?cvi" \| "cvv" \| "cvm" \| "cvi"` | `let Some(index) = key .trim() .to_ascii_lowercase() .strip_prefix("act[") .and_then(\|s\| s.strip_suffix(']')) .and_then(\|s\| s.parse::<usize>().ok()) .filter(\|i\| *i < 64)` | Local state/value operations | Handled | [996](../../crates/crysirror-qlie/src/adapter/objects.rs#L996) |
| `condition; under receiver=kind == "cfg" / op="?cv" \| "?cvv" \| "?cvm" \| "?cvi" \| "cvv" \| "cvm" \| "cvi"` | `op == "?cv"` | Value::Int | Handled | [1020](../../crates/crysirror-qlie/src/adapter/objects.rs#L1020) |
| `condition; under receiver=kind == "cfg" / op="?cv" \| "?cvv" \| "?cvm" \| "?cvi" \| "cvv" \| "cvm" \| "cvi"` | `op == "?cvv"` | Local state/value operations | Handled | [1033](../../crates/crysirror-qlie/src/adapter/objects.rs#L1033) |
| `key; under receiver=kind == "cfg" / op="?ms" \| "?mtw" \| "?mcw"` | `"ms"` | Local state/value operations | Handled | [1065](../../crates/crysirror-qlie/src/adapter/objects.rs#L1065) |
| `key; under receiver=kind == "cfg" / op="?ms" \| "?mtw" \| "?mcw"` | `"mtw"` | Local state/value operations | Handled | [1066](../../crates/crysirror-qlie/src/adapter/objects.rs#L1066) |
| `key; under receiver=kind == "cfg" / op="?ms" \| "?mtw" \| "?mcw"` | `_` | Local state/value operations | Handled | [1067](../../crates/crysirror-qlie/src/adapter/objects.rs#L1067) |
| `condition; under receiver=kind == "cfg" / op="?fn" \| "?faa" \| "?fst" \| "?fsc"` | `op == "?fn"` | Local state/value operations | Handled | [1125](../../crates/crysirror-qlie/src/adapter/objects.rs#L1125) |
| `op; under receiver=kind == "cfg" / op="?fn" \| "?faa" \| "?fst" \| "?fsc"` | `_` | Local state/value operations | Handled | [1135](../../crates/crysirror-qlie/src/adapter/objects.rs#L1135) |
| `condition; under receiver=kind == "cfg" / op="fnl"` | `matches!( name.to_ascii_lowercase().as_str(), "system" \| "system_fix" \| "system_pro" \| "system_ext" )` | Local state/value operations | Handled | [1176](../../crates/crysirror-qlie/src/adapter/objects.rs#L1176) |
| `op; under receiver=kind == "cfg"` | `_` | self.unavailable.insert, Value::Int | Partial: unsupported QLIE cfg method \\{op} | [1199](../../crates/crysirror-qlie/src/adapter/objects.rs#L1199) |
| `condition` | `matches!(kind.as_str(), "log" \| "llog" \| "flog")` | self.objects.get_mut, native_log::method, Value::Int, i32::from, Vec::with_capacity | Partial: unsupported QLIE native {kind} method \\{op} | [1215](../../crates/crysirror-qlie/src/adapter/objects.rs#L1215) |
| `condition; under receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog")` | `kind == "log" && native_log::method(o, m, op, &a)?` | Local state/value operations | Handled | [1217](../../crates/crysirror-qlie/src/adapter/objects.rs#L1217) |
| `condition; under receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog") / op="a"` | `kind == "log"` | Vec::with_capacity, Value::Text, Value::Int, serde_json::to_string | Handled | [1230](../../crates/crysirror-qlie/src/adapter/objects.rs#L1230) |
| `op; under receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog")` | `"s" if kind == "log"` | usize::try_from, Vec::with_capacity, Value::Text, Value::Int, serde_json::to_string | Handled | [1256](../../crates/crysirror-qlie/src/adapter/objects.rs#L1256) |
| `op; under receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog")` | `"ct" if kind == "log"` | Local state/value operations | Handled | [1278](../../crates/crysirror-qlie/src/adapter/objects.rs#L1278) |
| `op; under receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog")` | `"?g" if kind == "log"` | usize::try_from, Value::Int | Handled | [1282](../../crates/crysirror-qlie/src/adapter/objects.rs#L1282) |
| `op; under receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog")` | `"?g" \| "g" if kind != "log"` | crate::expression::parse_integer, Value::Int | Handled | [1306](../../crates/crysirror-qlie/src/adapter/objects.rs#L1306) |
| `op; under receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog")` | `"s" if kind != "log"` | Local state/value operations | Handled | [1313](../../crates/crysirror-qlie/src/adapter/objects.rs#L1313) |
| `op; under receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog")` | `"d" if kind == "flog"` | Local state/value operations | Handled | [1317](../../crates/crysirror-qlie/src/adapter/objects.rs#L1317) |
| `op; under receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog")` | `"?k" \| "?k2" \| "k2" \| "k" if kind == "llog"` | native_log::clear_results, Value::Int, i32::from | Handled | [1325](../../crates/crysirror-qlie/src/adapter/objects.rs#L1325) |
| `op; under receiver=matches!(kind.as_str(), "log" \| "llog" \| "flog")` | `_` | Local state/value operations | Unsupported: unsupported QLIE native {kind} method \\{op} | [1329](../../crates/crysirror-qlie/src/adapter/objects.rs#L1329) |
| `condition` | `matches!(kind.as_str(), "tdat" \| "mdat")` | crate::program::canonical, self.stacks.entry, self.stacks.get, Value::Int, self.save_reader | Partial: unsupported QLIE native checkpoint method \\{op} | [1333](../../crates/crysirror-qlie/src/adapter/objects.rs#L1333) |
| `op; under receiver=matches!(kind.as_str(), "tdat" \| "mdat")` | `_` | Local state/value operations | Unsupported: unsupported QLIE native checkpoint method \\{op} | [1416](../../crates/crysirror-qlie/src/adapter/objects.rs#L1416) |
| `condition` | `kind == "timer"` | self.objects.get_mut, Value::Int, i32::from | Partial: unsupported QLIE timer method \\{op} | [1420](../../crates/crysirror-qlie/src/adapter/objects.rs#L1420) |
| `op; under receiver=kind == "timer"` | `_` | Local state/value operations | Unsupported: unsupported QLIE timer method \\{op} | [1485](../../crates/crysirror-qlie/src/adapter/objects.rs#L1485) |
| `condition` | `kind == "dat"` | crate::program::canonical, self.save_reader, save_metadata::SaveTarget::File, self.load_reader, self.mutate_save | Partial: unsupported QLIE original-save method \\{op} | [1489](../../crates/crysirror-qlie/src/adapter/objects.rs#L1489) |
| `condition; under receiver=kind == "dat" / op="g" \| "?g" \| "gd" \| "?gd"` | `matches!(op, "gd" \| "?gd")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1541](../../crates/crysirror-qlie/src/adapter/objects.rs#L1541) |
| `op; under receiver=kind == "dat"` | `_` | Local state/value operations | Unsupported: unsupported QLIE original-save method \\{op} | [1543](../../crates/crysirror-qlie/src/adapter/objects.rs#L1543) |
| `condition` | `kind == "rep"` | self.rewrite_line, self.objects.get_mut, regex::escape, regex::RegexBuilder::new, Value::Int | Partial: unsupported QLIE replacement mode {mode} / unsupported QLIE replacement method \\{op} | [1546](../../crates/crysirror-qlie/src/adapter/objects.rs#L1546) |
| `condition; under receiver=kind == "rep"` | `op == "?r"` | self.rewrite_line | Handled | [1547](../../crates/crysirror-qlie/src/adapter/objects.rs#L1547) |
| `condition; under receiver=kind == "rep" / op="a"` | `mode == 0` | regex::escape | Handled | [1570](../../crates/crysirror-qlie/src/adapter/objects.rs#L1570) |
| `op; under receiver=kind == "rep"` | `_` | Local state/value operations | Unsupported: unsupported QLIE replacement method \\{op} | [1635](../../crates/crysirror-qlie/src/adapter/objects.rs#L1635) |
| `condition` | `kind == "math"` | self.math_method | Handled | [1639](../../crates/crysirror-qlie/src/adapter/objects.rs#L1639) |
| `condition` | `kind == "misc"` | self.misc_native_method | Handled | [1642](../../crates/crysirror-qlie/src/adapter/objects.rs#L1642) |
| `condition` | `kind == "misc" && op != "prm"` | self.misc_method | Handled | [1647](../../crates/crysirror-qlie/src/adapter/objects.rs#L1647) |
| `condition` | `kind == "misc" && op == "prm"` | Value::Int, self.config.parameters.len, self.config.parameters.get | Handled | [1650](../../crates/crysirror-qlie/src/adapter/objects.rs#L1650) |
| `condition` | `kind == "skey"` | self.gesture_guide_method, self.objects.get_mut, Value::Int, i32::from | Partial: unsupported QLIE system key method \\{op} | [1663](../../crates/crysirror-qlie/src/adapter/objects.rs#L1663) |
| `op; under receiver=kind == "skey"` | `_` | Local state/value operations | Unsupported: unsupported QLIE system key method \\{op} | [1699](../../crates/crysirror-qlie/src/adapter/objects.rs#L1699) |
| `condition` | `kind == "sys"` | self.sys_native_method, self.objects.get_mut, Value::Int, i32::from, h.now_ms | Partial: unsupported QLIE system event {} / unsupported QLIE system method \\{op} | [1703](../../crates/crysirror-qlie/src/adapter/objects.rs#L1703) |
| `op; under receiver=kind == "sys"` | `_` | Local state/value operations | Unsupported: unsupported QLIE system method \\{op} | [1895](../../crates/crysirror-qlie/src/adapter/objects.rs#L1895) |
| `condition` | `matches!(kind.as_str(), "cam" \| "camex")` | self.camera_method | Handled | [1899](../../crates/crysirror-qlie/src/adapter/objects.rs#L1899) |
| `condition` | `matches!(kind.as_str(), "msg" \| "btn" \| "sbtn")` | self.glyph_picture_method | Handled | [1902](../../crates/crysirror-qlie/src/adapter/objects.rs#L1902) |
| `condition` | `matches!(kind.as_str(), "msg" \| "btn" \| "sbtn") && self.message_method(h, m, &id, ins, &a)?` | Local state/value operations | Handled | [1907](../../crates/crysirror-qlie/src/adapter/objects.rs#L1907) |
| `condition` | `kind == "bar"` | self.bar_method | Handled | [1912](../../crates/crysirror-qlie/src/adapter/objects.rs#L1912) |
| `condition` | `kind == "eff"` | self.effect | Handled | [1915](../../crates/crysirror-qlie/src/adapter/objects.rs#L1915) |
| `condition` | `kind == "inp"` | self.input_device_method, i32::from, Value::Int, self.swipe.reset_latch, self.swipe.report | Partial: unsupported QLIE input method \\{op} | [1918](../../crates/crysirror-qlie/src/adapter/objects.rs#L1918) |
| `condition; under receiver=kind == "inp" / op="gbc" \| "gsc"` | `op == "gbc"` | h.query_engine, EngineQuery::UiSubtreeEvents, serde_json::from_slice, self.objects.get_mut | Handled | [1982](../../crates/crysirror-qlie/src/adapter/objects.rs#L1982) |
| `condition; under receiver=kind == "inp" / op="gbc" \| "gsc"` | `events.iter().any(\|e\| e["kind"] == "activate")` | self.objects.get_mut | Handled | [2001](../../crates/crysirror-qlie/src/adapter/objects.rs#L2001) |
| `condition; under receiver=kind == "inp" / op="gbc" \| "gsc"` | `op == "gbc"` | Local state/value operations | Handled | [2029](../../crates/crysirror-qlie/src/adapter/objects.rs#L2029) |
| `condition; under receiver=kind == "inp" / op="sc" \| "?sc"` | `let Some(keys) = self .objects .get(&Self::builtin("skey", self.objects[&id].thread)) .filter(\|o\| !o.locked)` | self.native_key_active | Handled | [2087](../../crates/crysirror-qlie/src/adapter/objects.rs#L2087) |
| `condition; under receiver=kind == "inp" / op="sc" \| "?sc"` | `pointer_on_widget && (code & 0xFFF) == 1` | Local state/value operations | Handled | [2104](../../crates/crysirror-qlie/src/adapter/objects.rs#L2104) |
| `condition; under receiver=kind == "inp" / op="k2" \| "kl2"` | `op == "k2"` | Local state/value operations | Handled | [2117](../../crates/crysirror-qlie/src/adapter/objects.rs#L2117) |
| `condition; under receiver=kind == "inp" / op="k2" \| "kl2"` | `op == "kl2"` | self.native_key_active | Handled | [2125](../../crates/crysirror-qlie/src/adapter/objects.rs#L2125) |
| `op; under receiver=kind == "inp"` | `_` | Local state/value operations | Unsupported: unsupported QLIE input method \\{op} | [2168](../../crates/crysirror-qlie/src/adapter/objects.rs#L2168) |
| `condition` | `matches!(kind.as_str(), "img" \| "btn" \| "msg" \| "simg" \| "sbtn") && op == "flt"` | usize::try_from, self.image_filter | Handled | [2176](../../crates/crysirror-qlie/src/adapter/objects.rs#L2176) |
| `condition` | `matches!(kind.as_str(), "img" \| "btn" \| "msg" \| "simg" \| "sbtn") && (self.abmp_native_method(h, m, &id, op, &a)? \|\| self.image_native_method(h, m, &id, op, &a)?)` | Local state/value operations | Handled | [2182](../../crates/crysirror-qlie/src/adapter/objects.rs#L2182) |
| `condition` | `kind == "theora" && self.theora_native_method(h, m, &id, op, &a)?` | Local state/value operations | Handled | [2188](../../crates/crysirror-qlie/src/adapter/objects.rs#L2188) |
| `condition` | `kind == "snd" && self.snd_native_method(h, m, &id, op, &a)?` | Local state/value operations | Handled | [2191](../../crates/crysirror-qlie/src/adapter/objects.rs#L2191) |
| `condition` | `matches!( kind.as_str(), "img" \| "btn" \| "msg" \| "simg" \| "sbtn" \| "theora" \| "snd" )` | self.objects.get_mut, h.now_ms, Value::Int, i32::from, u32::try_from | Partial: unsupported QLIE {kind} method \\{op} | [2194](../../crates/crysirror-qlie/src/adapter/objects.rs#L2194) |
| `condition; under op="l"` | `kind == "snd"` | h.submit_audio | Handled | [2306](../../crates/crysirror-qlie/src/adapter/objects.rs#L2306) |
| `condition; under op="l"` | `kind == "theora"` | self.resolve_movie | Handled | [2354](../../crates/crysirror-qlie/src/adapter/objects.rs#L2354) |
| `condition; under op="l"` | `!matches!(kind.as_str(), "theora" \| "snd") && !super::visual::is_movie_path(&path) && !path.starts_with("$$$")` | Vec::new, self.resolve, self.objects.get_mut, self.load_image, self.update_slot_overrides_for | Handled | [2359](../../crates/crysirror-qlie/src/adapter/objects.rs#L2359) |
| `condition; under op="l" / receiver=!matches!(kind.as_str(), "theora" \| "snd") && !super::visual::is_movie_path(&path) && !path.starts_with("$$$")` | `name.starts_with("$$$")` | Local state/value operations | Handled | [2374](../../crates/crysirror-qlie/src/adapter/objects.rs#L2374) |
| `condition; under op="l"` | `kind == "theora" \|\| kind == "snd"` | self.objects.get_mut, h.submit_audio | Handled | [2462](../../crates/crysirror-qlie/src/adapter/objects.rs#L2462) |
| `condition; under op="l" / receiver=kind == "theora" \|\| kind == "snd"` | `kind == "snd" && o.asset.as_deref() != Some(&path)` | h.submit_audio | Handled | [2464](../../crates/crysirror-qlie/src/adapter/objects.rs#L2464) |
| `condition; under op="p" \| "p2" if kind == "snd"` | `op == "p" && n(0)? != 0` | Local state/value operations | Handled | [2633](../../crates/crysirror-qlie/src/adapter/objects.rs#L2633) |
| `condition; under op="p" \| "p2" if kind == "snd"` | `loops == -2 && self.objects[&id].channel != 0` | h.submit_audio | Handled | [2634](../../crates/crysirror-qlie/src/adapter/objects.rs#L2634) |
| `condition; under op="?nt" \| "?tt" if kind == "snd"` | `op == "?nt"` | u64::from | Handled | [2727](../../crates/crysirror-qlie/src/adapter/objects.rs#L2727) |
| `condition; under op="p4"` | `mode == 6` | Local state/value operations | Handled | [2794](../../crates/crysirror-qlie/src/adapter/objects.rs#L2794) |
| `condition; under op="alg" \| "alg2"` | `op == "alg2"` | Local state/value operations | Handled | [2832](../../crates/crysirror-qlie/src/adapter/objects.rs#L2832) |
| `condition; under op="in"` | `kind == "theora"` | Local state/value operations | Handled | [2951](../../crates/crysirror-qlie/src/adapter/objects.rs#L2951) |
| `condition; under op="out"` | `kind == "theora"` | Local state/value operations | Handled | [2964](../../crates/crysirror-qlie/src/adapter/objects.rs#L2964) |
| `condition; under op="?us" \| "?ui"` | `op == "?us"` | Local state/value operations | Handled | [3017](../../crates/crysirror-qlie/src/adapter/objects.rs#L3017) |
| `condition; under op="e" \| "d"` | `!visible && kind == "btn"` | Local state/value operations | Handled | [3108](../../crates/crysirror-qlie/src/adapter/objects.rs#L3108) |
| `condition; under op="lk"` | `locked && kind == "btn"` | Local state/value operations | Handled | [3165](../../crates/crysirror-qlie/src/adapter/objects.rs#L3165) |
| `condition; under op="lk"` | `matches!(kind.as_str(), "btn" \| "sbtn") && (locked \|\| was_locked)` | h.now_ms | Handled | [3168](../../crates/crysirror-qlie/src/adapter/objects.rs#L3168) |
| `condition; under op="exv" \| "?exv"` | `op == "exv"` | Local state/value operations | Handled | [3226](../../crates/crysirror-qlie/src/adapter/objects.rs#L3226) |
| `condition; under op="ds" \| "hs"` | `op == "ds" && self.objects[&id].created` | self.put_parent | Handled | [3324](../../crates/crysirror-qlie/src/adapter/objects.rs#L3324) |
| `condition; under op="ui" \| "us"` | `op == "us"` | Local state/value operations | Handled | [3330](../../crates/crysirror-qlie/src/adapter/objects.rs#L3330) |
| `op` | `"ck" if matches!(kind.as_str(), "btn" \| "sbtn")` | self.objects.get_mut, h.now_ms | Handled | [2199](../../crates/crysirror-qlie/src/adapter/objects.rs#L2199) |
| `op` | `"?ck" if matches!(kind.as_str(), "btn" \| "sbtn")` | Value::Int | Handled | [2229](../../crates/crysirror-qlie/src/adapter/objects.rs#L2229) |
| `op` | `"sc" if kind != "snd"` | self.objects.get_mut, u32::try_from | Handled | [2245](../../crates/crysirror-qlie/src/adapter/objects.rs#L2245) |
| `op` | `"?sc" if kind != "snd"` | Value::Int | Handled | [2255](../../crates/crysirror-qlie/src/adapter/objects.rs#L2255) |
| `op` | `"wim" if kind != "snd"` | self.objects.get_mut, f64::from | Handled | [2267](../../crates/crysirror-qlie/src/adapter/objects.rs#L2267) |
| `op` | `"?wim" if kind != "snd"` | Value::Int | Handled | [2274](../../crates/crysirror-qlie/src/adapter/objects.rs#L2274) |
| `op` | `"s" if kind == "snd"` | h.submit_audio | Handled | [2611](../../crates/crysirror-qlie/src/adapter/objects.rs#L2611) |
| `op` | `"p" \| "p2" if kind == "snd"` | h.submit_audio, self.play_sound | Handled | [2629](../../crates/crysirror-qlie/src/adapter/objects.rs#L2629) |
| `op` | `"fo" if kind == "snd"` | super::sound_filters::parse, self.objects.get_mut | Handled | [2649](../../crates/crysirror-qlie/src/adapter/objects.rs#L2649) |
| `op` | `"sk" if kind == "snd"` | h.audio_seek_preparation, h.release_audio_seek, h.audio_info, u64::from, h.begin_audio_seek | Handled | [2659](../../crates/crysirror-qlie/src/adapter/objects.rs#L2659) |
| `op` | `"pan" if kind == "snd"` | self.objects.get_mut, h.submit_audio | Handled | [2697](../../crates/crysirror-qlie/src/adapter/objects.rs#L2697) |
| `op` | `"?sk" if kind == "snd"` | f64::from, Value::Int, i32::try_from | Handled | [2713](../../crates/crysirror-qlie/src/adapter/objects.rs#L2713) |
| `op` | `"?nt" \| "?tt" if kind == "snd"` | h.audio_info, u64::from, Value::Int, i32::try_from | Handled | [2723](../../crates/crysirror-qlie/src/adapter/objects.rs#L2723) |
| `op` | `"p" if kind == "theora"` | self.media_ids.contains, self.media_ids.insert, self.objects.get_mut, h.media_request, self.put_parent | Handled | [2738](../../crates/crysirror-qlie/src/adapter/objects.rs#L2738) |
| `op` | `"?tt" \| "tt" if kind == "theora"` | h.media_info, Value::Int, i32::try_from | Handled | [2765](../../crates/crysirror-qlie/src/adapter/objects.rs#L2765) |
| `op` | `"ost" if kind != "snd"` | self.objects.get_mut | Handled | [2846](../../crates/crysirror-qlie/src/adapter/objects.rs#L2846) |
| `op` | `"pri" if kind != "snd"` | Local state/value operations | Handled | [2864](../../crates/crysirror-qlie/src/adapter/objects.rs#L2864) |
| `op` | `"?pri" if kind != "snd"` | Value::Int | Handled | [2872](../../crates/crysirror-qlie/src/adapter/objects.rs#L2872) |
| `op` | `"?wh" if kind != "snd"` | super::render::image_extent, Value::Int | Handled | [2909](../../crates/crysirror-qlie/src/adapter/objects.rs#L2909) |
| `op` | `"?p4" if kind != "snd"` | super::render::ObjectPose::of, Value::Int | Handled | [2918](../../crates/crysirror-qlie/src/adapter/objects.rs#L2918) |
| `op` | `"?p" if kind == "snd"` | Value::Int, i32::from | Handled | [3073](../../crates/crysirror-qlie/src/adapter/objects.rs#L3073) |
| `op` | `"?p" if kind == "theora"` | Value::Int, i32::from | Handled | [3082](../../crates/crysirror-qlie/src/adapter/objects.rs#L3082) |
| `op` | `"v" if kind == "snd"` | self.objects.get_mut, h.submit_audio | Handled | [3187](../../crates/crysirror-qlie/src/adapter/objects.rs#L3187) |
| `op` | `"?v" if kind == "snd"` | h.audio_info, Value::Int | Handled | [3202](../../crates/crysirror-qlie/src/adapter/objects.rs#L3202) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported QLIE {kind} method \\{op} | [3357](../../crates/crysirror-qlie/src/adapter/objects.rs#L3357) |

### Adapter/objects.rs / RecordingHost::submit_engine

```rust
fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op["op"].as_str()=Some("put")` | `let Some(v) = op["layer"]["visible"].as_bool()` | self.layer_visible.insert | Handled | [5400](../../crates/crysirror-qlie/src/adapter/objects.rs#L5400) |
| `op["op"].as_str()` | `Some("set_clip" \| "set_viewport_clip")` | self.clip_ops.push | Handled | [5395](../../crates/crysirror-qlie/src/adapter/objects.rs#L5395) |
| `op["op"].as_str()` | `Some("put")` | self.layer_visible.insert | Handled | [5398](../../crates/crysirror-qlie/src/adapter/objects.rs#L5398) |
| `op["op"].as_str()` | `Some("set_visible")` | Local state/value operations | Handled | [5404](../../crates/crysirror-qlie/src/adapter/objects.rs#L5404) |
| `op["op"].as_str()` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [5409](../../crates/crysirror-qlie/src/adapter/objects.rs#L5409) |
| `op["op"].as_str()` | `Some("put")` | Local state/value operations | Handled | [5416](../../crates/crysirror-qlie/src/adapter/objects.rs#L5416) |
| `op["op"].as_str()` | `Some("set_visible")` | Local state/value operations | Handled | [5423](../../crates/crysirror-qlie/src/adapter/objects.rs#L5423) |
| `op["op"].as_str()` | `Some("set_enabled")` | Local state/value operations | Handled | [5428](../../crates/crysirror-qlie/src/adapter/objects.rs#L5428) |
| `op["op"].as_str()` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [5433](../../crates/crysirror-qlie/src/adapter/objects.rs#L5433) |

### Adapter/objects.rs / RenderHost::submit_engine

```rust
fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op["op"].as_str()` | `Some("put")` | self.layers.insert | Handled | [4519](../../crates/crysirror-qlie/src/adapter/objects.rs#L4519) |
| `op["op"].as_str()` | `Some("set_visible")` | self.layers.get_mut | Handled | [4524](../../crates/crysirror-qlie/src/adapter/objects.rs#L4524) |
| `op["op"].as_str()` | `Some("set_parent")` | self.layers.get_mut | Handled | [4530](../../crates/crysirror-qlie/src/adapter/objects.rs#L4530) |
| `op["op"].as_str()` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [4536](../../crates/crysirror-qlie/src/adapter/objects.rs#L4536) |

### Adapter/objects.rs / VisibilityHost::submit_engine

```rust
fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op["op"].as_str() == Some("set_visible")` | self.visibility_ops.push | Handled | [5037](../../crates/crysirror-qlie/src/adapter/objects.rs#L5037) |

### Adapter/objects/bar.rs / QlieVm::bar_method

```rust
fn bar_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="l" \| "l2"` | `op == "l2"` | Local state/value operations | Handled | [48](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L48) |
| `condition; under op="l" \| "l2"` | `!self.objects[id] .properties .get("bar/loading") .and_then(\|v\| v.first()) .is_some_and(\|v\| v.text() == signature)` | self.objects.remove, self.free_object, Default::default, String::new, self.resolve | Handled | [61](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L61) |
| `condition; under op="l" \| "l2"` | `index == 2 && op == "l"` | String::new | Handled | [87](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L87) |
| `condition; under op="v" \| "vi"` | `op == "vi"` | Local state/value operations | Handled | [178](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L178) |
| `op; under op="?v" \| "?vi" \| "?mv" \| "?vt"` | `_` | Local state/value operations | Handled | [223](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L223) |
| `condition; under op="?us" \| "?ui"` | `op == "?us"` | Local state/value operations | Handled | [292](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L292) |
| `condition; under op="vtn" \| "dc" \| "sc" \| "in" \| "out" \| "mi" \| "mm"` | `op == "out"` | Self::output_mask_allows_with, Self::transition_object_clock_visibility | Handled | [379](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L379) |
| `condition; under op="vtn" \| "dc" \| "sc" \| "in" \| "out" \| "mi" \| "mm"` | `let Some(child) = self.objects[id] .properties .get(&format!("bar/{part}_id")) .and_then(\|v\| v.first()) .map(Value::text)` | self.visual_time, self.objects.get_mut, Self::output_mask_allows_with, Self::transition_object_clock_visibility | Handled | [384](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L384) |
| `condition; under op="vtn" \| "dc" \| "sc" \| "in" \| "out" \| "mi" \| "mm"` | `op == "out"` | Self::output_mask_allows_with, Self::transition_object_clock_visibility | Handled | [395](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L395) |
| `condition; under op="vtn" \| "dc" \| "sc" \| "in" \| "out" \| "mi" \| "mm"` | `matches!(op, "in" \| "out") && self.objects[id].created` | self.put_parent | Handled | [402](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L402) |
| `condition; under op="vtn" \| "dc" \| "sc" \| "in" \| "out" \| "mi" \| "mm"` | `matches!(op, "in" \| "out")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [402](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L402) |
| `condition; under op="?in" \| "?out" \| "?mi" \| "?vtn"` | `matches!(op, "?in" \| "?out")` | Local state/value operations | Handled | [414](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L414) |
| `condition; under op="?in" \| "?out" \| "?mi" \| "?vtn"` | `matches!(op, "?in" \| "?out")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [414](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L414) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported QLIE scrollbar method \\{op} | [421](../../crates/crysirror-qlie/src/adapter/objects/bar.rs#L421) |

### Adapter/objects/native_log.rs / method

```rust
fn method(
    object: &mut Object,
    machine: &mut Machine,
    operation: &str,
    arguments: &[Value],
) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `operation` | `"?o"` | usize::try_from, Value::Int | Handled | [45](../../crates/crysirror-qlie/src/adapter/objects/native_log.rs#L45) |
| `operation` | `"?c" if object.properties.contains_key(LEGACY)` | Value::Int | Handled | [63](../../crates/crysirror-qlie/src/adapter/objects/native_log.rs#L63) |
| `operation` | `"o"` | serde_json::to_string | Handled | [67](../../crates/crysirror-qlie/src/adapter/objects/native_log.rs#L67) |
| `operation` | `"s" if object.properties.contains_key(LEGACY)` | usize::try_from, serde_json::to_string | Handled | [77](../../crates/crysirror-qlie/src/adapter/objects/native_log.rs#L77) |
| `operation` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [85](../../crates/crysirror-qlie/src/adapter/objects/native_log.rs#L85) |

### Adapter/objects/strings.rs / install_text

```rust
fn install_text(object: &mut Object, source: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `object.kind == "table"` | Local state/value operations | Handled | [15](../../crates/crysirror-qlie/src/adapter/objects/strings.rs#L15) |
| `condition; under receiver=object.kind == "table"` | `!name.is_empty() && !name.contains("//") && !value.contains("//")` | Local state/value operations | Handled | [20](../../crates/crysirror-qlie/src/adapter/objects/strings.rs#L20) |

### Adapter/pointer_pick.rs / QlieVm::active_widget_claims_click

```rust
fn active_widget_claims_click(
        &self,
        h: &mut dyn HostServices,
    ) -> Result<(bool, bool)>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `o.thread != thread \|\| !o.created \|\| o.locked \|\| !matches!(o.kind.as_str(), "btn" \| "sbtn" \| "bar") \|\| !self.is_object_visible(o) \|\| !self.input_mask_allows(o)` | Local state/value operations | Handled | [106](../../crates/crysirror-qlie/src/adapter/pointer_pick.rs#L106) |
| `condition` | `(o.kind == "btn" && o.properties.contains_key("input/pending_click")) \|\| (o.kind == "bar" && o.properties.contains_key("bar/pending_change"))` | Local state/value operations | Handled | [115](../../crates/crysirror-qlie/src/adapter/pointer_pick.rs#L115) |
| `condition` | `!pointer_on && (o.button_state.1 \|\| self.collision_hit(h, id, x, y)?)` | Local state/value operations | Handled | [122](../../crates/crysirror-qlie/src/adapter/pointer_pick.rs#L122) |

### Adapter/pointer_pick.rs / QlieVm::collision_hit_object

```rust
fn collision_hit_object(o: &Object, x: i32, y: i32) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `o.kind == "bar"` | Local state/value operations | Handled | [64](../../crates/crysirror-qlie/src/adapter/pointer_pick.rs#L64) |

### Adapter/pointer_pick.rs / QlieVm::select_points

```rust
fn select_points(&self, h: &mut dyn HostServices) -> Result<Vec<([i32; 2], i32)>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `sp == [0, 0] \|\| !self.group_admitted(&id)` | Local state/value operations | Handled | [193](../../crates/crysirror-qlie/src/adapter/pointer_pick.rs#L193) |

### Adapter/reg.rs / QlieVm::reg_method

```rust
fn reg_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(op, "?kl" \| "?vl")` | Local state/value operations | Handled | [67](../../crates/crysirror-qlie/src/adapter/reg.rs#L67) |
| `condition` | `matches!(op, "?kl" \| "?vl")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [67](../../crates/crysirror-qlie/src/adapter/reg.rs#L67) |
| `condition; under op="vs" \| "vi"` | `op == "vs"` | RegValue::Text | Handled | [90](../../crates/crysirror-qlie/src/adapter/reg.rs#L90) |
| `condition; under op="?kl" \| "?vl"` | `op == "?vl"` | Local state/value operations | Handled | [121](../../crates/crysirror-qlie/src/adapter/reg.rs#L121) |
| `condition; under op="?kl" \| "?vl" / names=Some(names)` | `let Some(o) = self.objects.get_mut(&target).filter(\|o\| o.kind == "list")` | super::objects::strings_install | Handled | [134](../../crates/crysirror-qlie/src/adapter/reg.rs#L134) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported QLIE reg method \\{op} | [142](../../crates/crysirror-qlie/src/adapter/reg.rs#L142) |

### Adapter/render.rs / object_samples_time

```rust
fn object_samples_time(o: &Object, now: u64) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `o.kind == "bar"` | Local state/value operations | Handled | [1994](../../crates/crysirror-qlie/src/adapter/render.rs#L1994) |

### Adapter/render.rs / update

```rust
fn update(vm: &mut QlieVm, h: &mut dyn HostServices) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `o.kind == "img" && o.properties.contains_key("bar/owner")` | Local state/value operations | Handled | [3289](../../crates/crysirror-qlie/src/adapter/render.rs#L3289) |
| `condition` | `matches!(o.kind.as_str(), "btn" \| "sbtn")` | serde_json::from_slice, h.query_engine, EngineQuery::UiInteraction, EngineQuery::UiSubtreeEvents, Vec::new | Handled | [3310](../../crates/crysirror-qlie/src/adapter/render.rs#L3310) |
| `condition` | `o.kind == "btn"` | Local state/value operations | Handled | [3338](../../crates/crysirror-qlie/src/adapter/render.rs#L3338) |
| `condition; under receiver=else: o.kind == "btn"` | `o.kind == "sbtn"` | Local state/value operations | Handled | [3341](../../crates/crysirror-qlie/src/adapter/render.rs#L3341) |
| `condition` | `o.kind != "theora"` | h.media_request | Handled | [3428](../../crates/crysirror-qlie/src/adapter/render.rs#L3428) |
| `condition` | `matches!(o.kind.as_str(), "btn" \| "sbtn")` | QlieVm::object_display_space_rect, usize::from | Handled | [3645](../../crates/crysirror-qlie/src/adapter/render.rs#L3645) |

### Adapter/render.rs / update_bars

```rust
fn update_bars(
    vm: &mut QlieVm,
    h: &mut dyn HostServices,
    commands: &mut Vec<serde_json::Value>,
    ui: &mut Vec<serde_json::Value>,
) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(event) = events.into_iter().rev().find(\|e\| e.kind == "change")` | Local state/value operations | Handled | [1698](../../crates/crysirror-qlie/src/adapter/render.rs#L1698) |

### Adapter/render.rs / Traversal<'_>::bundle

```rust
fn bundle(
        &mut self,
        bundle: &resources::Bundle,
        time: u64,
        parent: u32,
        motion_index: usize,
        depth: usize,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `sample.kind == 12` | self.layer | Handled | [895](../../crates/crysirror-qlie/src/adapter/render.rs#L895) |
| `condition` | `sample.kind == 0` | Local state/value operations | Handled | [901](../../crates/crysirror-qlie/src/adapter/render.rs#L901) |
| `condition` | `sample.kind == 5` | Local state/value operations | Handled | [904](../../crates/crysirror-qlie/src/adapter/render.rs#L904) |
| `condition` | `sample.kind == 6` | self.collision_quad, Arc::from, Vec::new, self.collision_regions.push, self.collision_keys.push | Handled | [910](../../crates/crysirror-qlie/src/adapter/render.rs#L910) |
| `condition` | `sample.kind == 8` | usize::try_from, self.object.images.get, u64::from, self.collision_quad, self.hit_mask_planes.contains_key | Handled | [927](../../crates/crysirror-qlie/src/adapter/render.rs#L927) |
| `condition` | `matches!(sample.kind, 15 \| 16 \| 17)` | self.blend_mode, animation::blend, self.sampling, self.layer | Handled | [1015](../../crates/crysirror-qlie/src/adapter/render.rs#L1015) |
| `condition; under sample.kind=_` | `mode&0x7f==0` | Local state/value operations | Handled | [1026](../../crates/crysirror-qlie/src/adapter/render.rs#L1026) |
| `sample.kind` | `15` | Local state/value operations | Handled | [1019](../../crates/crysirror-qlie/src/adapter/render.rs#L1019) |
| `sample.kind` | `17` | Local state/value operations | Handled | [1019](../../crates/crysirror-qlie/src/adapter/render.rs#L1019) |
| `sample.kind` | `_` | animation::blend, self.sampling | Handled | [1020](../../crates/crysirror-qlie/src/adapter/render.rs#L1020) |
| `condition` | `matches!(sample.kind, 20 \| 21)` | self.particles | Handled | [1036](../../crates/crysirror-qlie/src/adapter/render.rs#L1036) |
| `condition` | `matches!(sample.kind,18\|19)` | usize::try_from, f64::from, std::ptr::eq, self.blend_mode, animation::blend | Handled | [1049](../../crates/crysirror-qlie/src/adapter/render.rs#L1049) |
| `condition` | `sample.kind==19&&selected!=255&&f64::from(sample.model_morph_weight)>0.99999` | std::ptr::eq | Handled | [1064](../../crates/crysirror-qlie/src/adapter/render.rs#L1064) |
| `condition` | `sample.kind==19` | Local state/value operations | Handled | [1076](../../crates/crysirror-qlie/src/adapter/render.rs#L1076) |
| `condition` | `matches!(sample.kind, 1 \| 14)` | Local state/value operations | Handled | [1110](../../crates/crysirror-qlie/src/adapter/render.rs#L1110) |
| `condition` | `member.nested.is_some()&&!matches!(sample.kind,3\|4\|7\|13)` | Local state/value operations | Handled | [1124](../../crates/crysirror-qlie/src/adapter/render.rs#L1124) |
| `condition` | `sample.kind == 7 && member.nested.is_none()` | Local state/value operations | Handled | [1125](../../crates/crysirror-qlie/src/adapter/render.rs#L1125) |
| `condition` | `sample.kind==9&&amount==255` | usize::try_from, self.object.images.get, std::array::from_fn, u64::from | Handled | [1211](../../crates/crysirror-qlie/src/adapter/render.rs#L1211) |
| `condition` | `matches!(sample.kind, 9 \| 11 \| 24)` | self.dual_image | Handled | [1336](../../crates/crysirror-qlie/src/adapter/render.rs#L1336) |
| `condition` | `!matches!(sample.kind, 1 \| 14) && nested.is_none()` | self.layer, serde_json::from_value | Handled | [1355](../../crates/crysirror-qlie/src/adapter/render.rs#L1355) |
| `condition` | `self.coverage_write\|\|sample.kind==13` | self.layer | Handled | [1358](../../crates/crysirror-qlie/src/adapter/render.rs#L1358) |
| `condition` | `matches!(sample.kind,1\|14)` | Local state/value operations | Handled | [1396](../../crates/crysirror-qlie/src/adapter/render.rs#L1396) |
| `condition` | `sample.kind==2` | Local state/value operations | Handled | [1397](../../crates/crysirror-qlie/src/adapter/render.rs#L1397) |
| `condition` | `sample.kind == 22` | Local state/value operations | Handled | [1410](../../crates/crysirror-qlie/src/adapter/render.rs#L1410) |
| `condition` | `sample.kind == 10` | usize::try_from | Handled | [1422](../../crates/crysirror-qlie/src/adapter/render.rs#L1422) |

### Adapter/render.rs / Traversal<'_>::collision_frame

```rust
fn collision_frame(&mut self, parent:u32) -> Result<crysirror_scene::projection::HierarchyFrame>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(node)=self.object.published_children.iter() .find(\|node\|node["id"].as_u64()==Some(u64::from(id)))` | serde_json::from_value, Default::default | Handled | [187](../../crates/crysirror-qlie/src/adapter/render.rs#L187) |

### Adapter/render.rs / Traversal<'_>::dual_image

```rust
fn dual_image(
        &mut self,
        bundle: &resources::Bundle,
        motion: usize,
        track: usize,
        sample: &animation::Sample,
        primary: &UploadedImage,
    ) -> Result<Option<UploadedImage>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `sample.kind` | `9 if amount == 255` | Local state/value operations | Handled | [399](../../crates/crysirror-qlie/src/adapter/render.rs#L399) |
| `sample.kind` | `9` | Local state/value operations | Handled | [400](../../crates/crysirror-qlie/src/adapter/render.rs#L400) |
| `sample.kind` | `11` | Local state/value operations | Handled | [401](../../crates/crysirror-qlie/src/adapter/render.rs#L401) |
| `sample.kind` | `24` | Local state/value operations | Handled | [402](../../crates/crysirror-qlie/src/adapter/render.rs#L402) |
| `sample.kind` | `_` | Local state/value operations | Handled | [403](../../crates/crysirror-qlie/src/adapter/render.rs#L403) |

### Adapter/render.rs / Traversal<'_>::layer

```rust
fn layer(&mut self, mut spec: serde_json::Value) -> Result<u32>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `spec["paint"]["kind"] == "image"` | u32::from | Handled | [253](../../crates/crysirror-qlie/src/adapter/render.rs#L253) |
| `condition` | `self.coverage_write&&!matches!(kind,"group"\|"ordered_state"\|"coverage_reset"\|"coverage_write")` | Local state/value operations | Handled | [290](../../crates/crysirror-qlie/src/adapter/render.rs#L290) |
| `condition` | `matches!(kind,"group"\|"ordered_state"\|"coverage_reset"\|"coverage_write")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [290](../../crates/crysirror-qlie/src/adapter/render.rs#L290) |
| `condition` | `!matches!(spec["paint"]["kind"].as_str(),Some("image"\|"legacy_mesh"\|"projected_mesh"\|"coverage_write"))` | Local state/value operations | Handled | [293](../../crates/crysirror-qlie/src/adapter/render.rs#L293) |

### Adapter/render.rs / Traversal<'_>::particles

```rust
fn particles(
        &mut self,
        bundle: &resources::Bundle,
        sample: &animation::Sample,
        parent: u32,
        depth: usize,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `sample.kind == 21` | Local state/value operations | Handled | [509](../../crates/crysirror-qlie/src/adapter/render.rs#L509) |

### Adapter/render.rs / Traversal<'_>::sampling

```rust
fn sampling(&self,sample:&animation::Sample) -> u8
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `sample.kind==22` | Local state/value operations | Handled | [241](../../crates/crysirror-qlie/src/adapter/render.rs#L241) |
| `condition` | `mode==0` | Local state/value operations | Handled | [243](../../crates/crysirror-qlie/src/adapter/render.rs#L243) |

### Adapter/replacement.rs / QlieVm::expand_line

```rust
fn expand_line(&mut self, m: &mut Machine, ins: &Instruction) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `ins.op == "blank"` | String::new | Handled | [121](../../crates/crysirror-qlie/src/adapter/replacement.rs#L121) |
| `condition` | `ins.op == "text"` | Local state/value operations | Handled | [123](../../crates/crysirror-qlie/src/adapter/replacement.rs#L123) |

### Adapter/replacement.rs / QlieVm::rewrite_line

```rust
fn rewrite_line(&self, line: &str, manager: &str) -> Result<String>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `mode == 0` | String::from_utf8, crysirror_text::byte_replace::replace_spans_bytes | Handled | [27](../../crates/crysirror-qlie/src/adapter/replacement.rs#L27) |
| `mode` | `1` | Local state/value operations | Handled | [53](../../crates/crysirror-qlie/src/adapter/replacement.rs#L53) |
| `mode` | `2` | Local state/value operations | Handled | [60](../../crates/crysirror-qlie/src/adapter/replacement.rs#L60) |
| `mode` | `3` | String::new | Handled | [61](../../crates/crysirror-qlie/src/adapter/replacement.rs#L61) |
| `mode` | `_` | Local state/value operations | Unsupported: unsupported QLIE replacement mode {mode} | [78](../../crates/crysirror-qlie/src/adapter/replacement.rs#L78) |

### Adapter/resources.rs / bundle

```rust
fn bundle(
    input: Arc<[u8]>,
    client: ClientId,
    cancel: &crysirror_tasks::Cancellation,
    depth: usize,
    slots: &mut usize,
    id: usize,
) -> Result<Bundle>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `e.metadata["kind"] == 6 && !bytes.is_empty()` | Arc::from, Box::new | Handled | [224](../../crates/crysirror-qlie/src/adapter/resources.rs#L224) |
| `condition` | `e.metadata["kind"] == 8 && !bytes.is_empty()` | crysirror_asset::tqmo::Model::parse, Arc::from, Arc::new | Handled | [231](../../crates/crysirror-qlie/src/adapter/resources.rs#L231) |

### Adapter/save_metadata.rs / Envelope::set_body

```rust
fn set_body(&mut self, bytes: &[u8], key: u32, mode: u8) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `mode` | `0` | Local state/value operations | Handled | [197](../../crates/crysirror-qlie/src/adapter/save_metadata.rs#L197) |
| `mode` | `1` | crysirror_resource::byte_pair::encode_literals | Handled | [198](../../crates/crysirror-qlie/src/adapter/save_metadata.rs#L198) |
| `mode` | `2` | crysirror_resource::word_run_length::encode_literals | Handled | [199](../../crates/crysirror-qlie/src/adapter/save_metadata.rs#L199) |
| `mode` | `_` | Local state/value operations | Unsupported: unsupported QLIE save encoding mode {mode} | [200](../../crates/crysirror-qlie/src/adapter/save_metadata.rs#L200) |

### Adapter/save_metadata/native.rs / NativeObject::read

```rust
fn read(kind: &Text, r: &mut Reader<'_>) -> Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind.as_str()` | `"img" \| "simg"` | ObjectPayload::Image, Image::read | Handled | [1352](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L1352) |
| `kind.as_str()` | `"msg"` | ObjectPayload::Message, MessageObject::read | Handled | [1353](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L1353) |
| `kind.as_str()` | `"btn" \| "sbtn"` | MessageObject::read | Handled | [1354](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L1354) |
| `kind.as_str()` | `"bar"` | Image::read | Handled | [1363](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L1363) |
| `kind.as_str()` | `"file"` | ObjectPayload::File | Handled | [1385](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L1385) |
| `kind.as_str()` | `"list" \| "table" \| "ppngpool"` | ObjectPayload::Strings | Handled | [1386](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L1386) |
| `kind.as_str()` | `"theora"` | Local state/value operations | Handled | [1390](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L1390) |
| `kind.as_str()` | `"timer"` | Local state/value operations | Handled | [1401](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L1401) |
| `kind.as_str()` | `"sys" \| "dat" \| "sdat" \| "snd" \| "dsnd" \| "eff" \| "scsr" \| "csr" \| "log" \| "rep" \| "path" \| "slog" \| "flog" \| "llog" \| "math" \| "cfg" \| "misc" \| "inp" \| "skey" \| "clip" \| "dlgs" \| "reg" \| "mdat" \| "tdat" \| "cam" \| "camex" \| "twitter" \| "ext"` | Local state/value operations | Handled | [1414](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L1414) |
| `kind.as_str()` | `_` | Local state/value operations | Unsupported: unsupported QLIE native object payload class {kind} | [1419](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L1419) |

### Adapter/save_metadata/native.rs / ValueRecord::read

```rust
fn read(r: &mut Reader<'_>, objects: &mut dyn ObjectCodec) -> Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == 3` | Local state/value operations | Handled | [858](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L858) |
| `kind; under receiver=else: kind == 3` | `0` | Local state/value operations | Handled | [868](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L868) |
| `kind; under receiver=else: kind == 3` | `1` | Local state/value operations | Handled | [872](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L872) |
| `kind; under receiver=else: kind == 3` | `2` | Vec::with_capacity, Vec::new | Handled | [876](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L876) |
| `kind; under receiver=else: kind == 3` | `_` | Local state/value operations | Handled | [892](../../crates/crysirror-qlie/src/adapter/save_metadata/native.rs#L892) |

### Adapter/save_state.rs / LoadCover::remove

```rust
fn remove(&mut self, vm: &mut QlieVm, h: &mut dyn HostServices) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Err(error) = vm.submit(h, json!({"layers":[{"op":"remove","id":layer}]}))` | Local state/value operations | Handled | [541](../../crates/crysirror-qlie/src/adapter/save_state.rs#L541) |
| `condition` | `let Err(error) = vm.submit(h, json!({"canvases":[{"op":"destroy","id":self.canvas}]}))` | Local state/value operations | Handled | [546](../../crates/crysirror-qlie/src/adapter/save_state.rs#L546) |

### Adapter/save_state.rs / QlieVm::begin_restore_inner

```rust
fn begin_restore_inner(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        save: ParsedSave,
        cover: &mut Option<LoadCover>,
        rollback: Option<RollbackState>,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `id.starts_with("object/") && !names.contains_key(&id)` | Local state/value operations | Handled | [986](../../crates/crysirror-qlie/src/adapter/save_state.rs#L986) |
| `condition` | `id.starts_with("object/") && !names.contains_key(id)` | Local state/value operations | Handled | [992](../../crates/crysirror-qlie/src/adapter/save_state.rs#L992) |
| `condition; under ready=Ok(true) / h.begin_canvas_image(self.client, canvas)=Err(error)` | `let Err(error) = self.submit(h, json!({"canvases":[{"op":"destroy","id":canvas}]}))` | self.log_failure | Handled | [1057](../../crates/crysirror-qlie/src/adapter/save_state.rs#L1057) |
| `condition` | `saved.kind == "sbtn"` | Local state/value operations | Handled | [1183](../../crates/crysirror-qlie/src/adapter/save_state.rs#L1183) |

### Adapter/save_state.rs / QlieVm::capture_state

```rust
fn capture_state(
        &self,
        h: &mut dyn HostServices,
        m: &Machine,
        flags: i32,
    ) -> Result<CaptureInputs>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(o.kind.as_str(), "snd" \| "dsnd") && o.channel != 0` | h.audio_info, f64::from | Handled | [769](../../crates/crysirror-qlie/src/adapter/save_state.rs#L769) |
| `(o.kind.as_str(), o.media)` | `("theora", Some(media))` | h.media_info | Handled | [804](../../crates/crysirror-qlie/src/adapter/save_state.rs#L804) |
| `(o.kind.as_str(), o.media)` | `_` | Local state/value operations | Handled | [808](../../crates/crysirror-qlie/src/adapter/save_state.rs#L808) |
| `condition` | `matches!(o.kind.as_str(), "cam" \| "camex") && o.properties.contains_key("col")` | Local state/value operations | Handled | [884](../../crates/crysirror-qlie/src/adapter/save_state.rs#L884) |

### Adapter/save_state.rs / SavedObject::restore_phases

```rust
fn restore_phases(&self) -> Vec<Phase>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.kind == "theora" && self.media_position.is_some()` | Local state/value operations | Handled | [712](../../crates/crysirror-qlie/src/adapter/save_state.rs#L712) |
| `condition` | `self.kind == "eff" && self.capture_views.as_ref().is_some_and(\|views\| !views.is_empty())` | Local state/value operations | Handled | [719](../../crates/crysirror-qlie/src/adapter/save_state.rs#L719) |

### Adapter/sdat.rs / QlieVm::sdat_method

```rust
fn sdat_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "i"` | Local state/value operations | Handled | [28](../../crates/crysirror-qlie/src/adapter/sdat.rs#L28) |
| `condition` | `op == "d"` | Local state/value operations | Handled | [39](../../crates/crysirror-qlie/src/adapter/sdat.rs#L39) |
| `op` | `_` | self.pool.spawn, SdatIo::Exists, system_data::exists | Handled | [80](../../crates/crysirror-qlie/src/adapter/sdat.rs#L80) |

### Adapter/snd_native.rs / QlieVm::snd_native_method

```rust
fn snd_native_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `vm.objects[id].channel == 0` | Local state/value operations | Handled | [36](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L36) |
| `op` | `_` | Local state/value operations | Handled | [246](../../crates/crysirror-qlie/src/adapter/snd_native.rs#L246) |

### Adapter/sound_filters.rs / parse

```rust
fn parse(source: &str) -> Result<Chain>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name.as_str()` | `"echo"` | Local state/value operations | Handled | [54](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L54) |
| `name.as_str()` | `"reverb"` | Local state/value operations | Handled | [58](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L58) |
| `name.as_str()` | `"chorus"` | Local state/value operations | Handled | [63](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L63) |
| `name.as_str()` | `"volume"` | Local state/value operations | Handled | [75](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L75) |
| `name.as_str()` | `"distortion"` | Local state/value operations | Handled | [80](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L80) |
| `name.as_str()` | `"noise"` | Local state/value operations | Handled | [85](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L85) |
| `name.as_str()` | `"3bandeq"` | Local state/value operations | Handled | [95](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L95) |
| `name.as_str()` | `"mono"` | Local state/value operations | Handled | [102](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L102) |
| `name.as_str()` | `"pitchshift"` | Local state/value operations | Handled | [103](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L103) |
| `name.as_str()` | `"timescale"` | Local state/value operations | Handled | [109](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L109) |
| `name.as_str()` | `"agc"` | Local state/value operations | Handled | [114](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L114) |
| `name.as_str()` | `other` | Local state/value operations | Unsupported: unsupported QLIE sound filter {other} | [120](../../crates/crysirror-qlie/src/adapter/sound_filters.rs#L120) |

### Adapter/sys_native.rs / QlieVm::sys_native_method

```rust
fn sys_native_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [68](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L68) |
| `condition; under op="?ss"` | `self.sys_int(id, "ss", 0) != 0` | Value::Int | Handled | [159](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L159) |
| `condition; under op="srr" \| "rsr"` | `op == "srr"` | Local state/value operations | Handled | [220](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L220) |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [280](../../crates/crysirror-qlie/src/adapter/sys_native.rs#L280) |

### Adapter/text_statements.rs / QlieVm::text_statement

```rust
fn text_statement(&mut self, m: &mut Machine, op: &str, a: &[String]) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="drun"` | `command == "clear"` | self.global_strings.remove | Handled | [94](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L94) |
| `condition; under op="drun"` | `command == "file" \|\| command.is_empty()` | self.global_strings.get | Handled | [97](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L97) |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [110](../../crates/crysirror-qlie/src/adapter/text_statements.rs#L110) |

### Adapter/theora_native.rs / QlieVm::theora_native_method

```rust
fn theora_native_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op; under op="ss" \| "pp" \| "ost"` | `_` | Local state/value operations | Handled | [30](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L30) |
| `condition; under op="ss" \| "pp" \| "ost"` | `op == "ost"` | Value::Int | Handled | [35](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L35) |
| `condition; under op="ss" \| "pp" \| "ost"` | `op == "ost"` | Value::Int, i32::from | Handled | [47](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L47) |
| `condition; under op="?ss" \| "?pp" \| "?ost"` | `op == "?ss"` | Local state/value operations | Handled | [54](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L54) |
| `op; under op="?bm" \| "?in" \| "?out" \| "?tf" \| "?vtn"` | `_` | Local state/value operations | Handled | [60](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L60) |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [90](../../crates/crysirror-qlie/src/adapter/theora_native.rs#L90) |

### Adapter/thread.rs / QlieVm::is_structural_layer_kind

```rust
fn is_structural_layer_kind(kind: &str) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(kind, "eff" \| "cam" \| "camex")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [325](../../crates/crysirror-qlie/src/adapter/thread.rs#L325) |

### Adapter/thread.rs / QlieVm::output_mask_allows_with

```rust
fn output_mask_allows_with(o: &Object, mask: i32) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `o.kind == "theora"` | Local state/value operations | Handled | [334](../../crates/crysirror-qlie/src/adapter/thread.rs#L334) |

### Adapter/thread.rs / QlieVm::thread_instruction

```rust
fn thread_instruction(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        ins: &Instruction,
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `selector; under ins.op.as_str()="thrd"` | `1` | self.start_system_reader | Handled | [813](../../crates/crysirror-qlie/src/adapter/thread.rs#L813) |
| `selector; under ins.op.as_str()="thrd"` | `0` | self.discard_system_objects, self.suspended_host.take, self.restore_host_context, h.now_ms, self.submit | Handled | [822](../../crates/crysirror-qlie/src/adapter/thread.rs#L822) |
| `selector; under ins.op.as_str()="thrd"` | `_` | Local state/value operations | Unsupported: unsupported QLIE thread selector {selector} | [852](../../crates/crysirror-qlie/src/adapter/thread.rs#L852) |
| `ins.op.as_str()` | `"srct"` | Machine::context_builtin, self.selection.iter, self.selection.clone | Handled | [793](../../crates/crysirror-qlie/src/adapter/thread.rs#L793) |
| `ins.op.as_str()` | `"thrd"` | self.start_system_reader, self.discard_system_objects, self.suspended_host.take, self.restore_host_context, h.now_ms | Partial: unsupported QLIE thread selector {selector} | [809](../../crates/crysirror-qlie/src/adapter/thread.rs#L809) |
| `ins.op.as_str()` | `"tsub"` | self.take_host_context, h.now_ms | Handled | [855](../../crates/crysirror-qlie/src/adapter/thread.rs#L855) |
| `ins.op.as_str()` | `_` | Local state/value operations | Handled | [895](../../crates/crysirror-qlie/src/adapter/thread.rs#L895) |

### Adapter/visual.rs / parse_game_thread_image_priority

```rust
fn parse_game_thread_image_priority(name: &str) -> Result<i32>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `"$$$gamethreadimage"` | crate::expression::parse_integer | Handled | [32](../../crates/crysirror-qlie/src/adapter/visual.rs#L32) |
| `kind` | `"$$$gamethreadimagez"` | crate::expression::parse_integer | Handled | [39](../../crates/crysirror-qlie/src/adapter/visual.rs#L39) |
| `kind` | `_` | Local state/value operations | Unsupported: unsupported QLIE game-thread capture {name} | [47](../../crates/crysirror-qlie/src/adapter/visual.rs#L47) |

### Adapter/visual.rs / QlieVm::effect_current

```rust
fn effect_current(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="fdm"` | `!matches!(mode,1..=4\|7..=8\|12..=20)` | Local state/value operations | Handled | [1891](../../crates/crysirror-qlie/src/adapter/visual.rs#L1891) |
| `op; under op="?v" \| "?dc" \| "?sc" \| "?vtn" \| "?mb" \| "?bg"` | `_` | Value::Int | Handled | [1931](../../crates/crysirror-qlie/src/adapter/visual.rs#L1931) |
| `condition; under op="fdi" \| "fdo" if a.first().map(Value::integer).transpose()? == Some(2)` | `op == "fdo"` | Local state/value operations | Handled | [2008](../../crates/crysirror-qlie/src/adapter/visual.rs#L2008) |
| `condition; under op="fdi" \| "fdo"` | `op == "fdo"` | Local state/value operations | Handled | [2051](../../crates/crysirror-qlie/src/adapter/visual.rs#L2051) |
| `op` | `"fdi" \| "fdo" if a.first().map(Value::integer).transpose()? == Some(2)` | self.property_easing, super::animation::blend, Vec::new, std::mem::replace, self.submit | Handled | [1983](../../crates/crysirror-qlie/src/adapter/visual.rs#L1983) |
| `op` | `"fdi" if a.first().map(Value::integer).transpose()? == Some(4)` | self.property_easing, self.cancel_animated_transition, self.submit | Handled | [2013](../../crates/crysirror-qlie/src/adapter/visual.rs#L2013) |
| `op` | `"fdo" if !matches!(a.first().map(Value::integer).transpose()?, Some(0 \| 1 \| 3)) \|\| a.get(2).map(Value::text).unwrap_or_default().to_ascii_lowercase().ends_with(".b")` | Local state/value operations | Empty handler: Original no-op status not established | [2043](../../crates/crysirror-qlie/src/adapter/visual.rs#L2043) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported QLIE effect method \\{op} | [2134](../../crates/crysirror-qlie/src/adapter/visual.rs#L2134) |

### Adapter/visual.rs / QlieVm::position_repeated

```rust
fn position_repeated(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        duration: u64,
        repeat: i32,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `mode == 6` | self.begin_jitter_position | Handled | [1812](../../crates/crysirror-qlie/src/adapter/visual.rs#L1812) |

### Adapter/visual.rs / QlieVm::property_easing

```rust
fn property_easing(
        &self,
        id: &str,
        key: &str,
    ) -> Result<crysirror_scene::layer::Easing>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(self.objects[id].kind.as_str(), "cam" \| "camex")` | Local state/value operations | Handled | [322](../../crates/crysirror-qlie/src/adapter/visual.rs#L322) |
| `condition` | `key == "fdm"` | i32::from | Handled | [334](../../crates/crysirror-qlie/src/adapter/visual.rs#L334) |
| `condition` | `!matches!(mode,1..=4\|7..=8\|12..=20)` | Local state/value operations | Handled | [338](../../crates/crysirror-qlie/src/adapter/visual.rs#L338) |
| `condition` | `matches!(self.objects[id].kind.as_str(), "cam" \| "camex")` | Local state/value operations | Handled | [341](../../crates/crysirror-qlie/src/adapter/visual.rs#L341) |
| `condition` | `!matches!(mode, 0 \| 1 \| 3 \| 4 \| 7 \| 8 \| 12..=20)` | Local state/value operations | Handled | [345](../../crates/crysirror-qlie/src/adapter/visual.rs#L345) |

### Adapter/visual.rs / QlieVm::put_parent

```rust
fn put_parent(&mut self, h: &mut dyn HostServices, id: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `o.kind == "eff"` | self.root_layer_for | Handled | [1635](../../crates/crysirror-qlie/src/adapter/visual.rs#L1635) |

### Adapter/visual.rs / QlieVm::retire_slot_contents

```rust
fn retire_slot_contents(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        index: usize,
        clear_nested: bool,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(member.metadata["kind"].as_i64(), Some(6..=8))` | Local state/value operations | Handled | [1076](../../crates/crysirror-qlie/src/adapter/visual.rs#L1076) |

### Adapter/visual.rs / QlieVm::update_slot_overrides_for

```rust
fn update_slot_overrides_for(
        &mut self,
        h: &mut dyn HostServices,
        target: Option<&str>,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.slot_override_batch.is_empty() && !self.objects.values().any(\|object\| { object .properties .keys() .any(\|key\| key.starts_with("load/slot/")) })` | Local state/value operations | Handled | [2260](../../crates/crysirror-qlie/src/adapter/visual.rs#L2260) |

### Expression.rs / malformed_expressions_never_panic

```rust
fn malformed_expressions_never_panic() -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"a"` | Value::Int | Handled | [387](../../crates/crysirror-qlie/src/expression.rs#L387) |
| `name` | `_` | Value::Int | Handled | [388](../../crates/crysirror-qlie/src/expression.rs#L388) |

### Expression.rs / Parser<'_, F>::expression

```rust
fn expression(&mut self, min: u8, evaluate: bool) -> Result<Value>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under token=Token::Name(mut name)` | `self.op("[")` | Vec::new, self.op, Value::Int, self.expression | Handled | [163](../../crates/crysirror-qlie/src/expression.rs#L163) |
| `condition; under token=Token::Name(mut name)` | `self.op(",") \|\| self.op("]")` | Value::Int | Handled | [168](../../crates/crysirror-qlie/src/expression.rs#L168) |
| `condition; under token=Token::Name(mut name)` | `!self.op(",")` | Local state/value operations | Handled | [174](../../crates/crysirror-qlie/src/expression.rs#L174) |
| `condition; under token=Token::Name(mut name)` | `name.starts_with("@@")` | Value::Text | Handled | [185](../../crates/crysirror-qlie/src/expression.rs#L185) |
| `op.as_str(); under token=Token::Op(op) if matches!(op.as_str(), "+" \| "-" \| "!" \| "~")` | `"!"` | Value::Int, i32::from | Handled | [203](../../crates/crysirror-qlie/src/expression.rs#L203) |
| `op.as_str(); under token=Token::Op(op) if matches!(op.as_str(), "+" \| "-" \| "!" \| "~")` | `"~"` | Value::Int | Handled | [204](../../crates/crysirror-qlie/src/expression.rs#L204) |
| `op.as_str(); under token=Token::Op(op) if matches!(op.as_str(), "+" \| "-" \| "!" \| "~")` | `"-"` | Value::Int | Handled | [205](../../crates/crysirror-qlie/src/expression.rs#L205) |
| `op.as_str(); under token=Token::Op(op) if matches!(op.as_str(), "+" \| "-" \| "!" \| "~")` | `_` | Value::Int | Handled | [206](../../crates/crysirror-qlie/src/expression.rs#L206) |
| `op.as_str()` | `"\|\|"` | Local state/value operations | Handled | [218](../../crates/crysirror-qlie/src/expression.rs#L218) |
| `op.as_str()` | `"&&"` | Local state/value operations | Handled | [219](../../crates/crysirror-qlie/src/expression.rs#L219) |
| `op.as_str()` | `"==" \| "!="` | Local state/value operations | Handled | [222](../../crates/crysirror-qlie/src/expression.rs#L222) |
| `op.as_str()` | `"<" \| ">" \| "<=" \| ">="` | Local state/value operations | Handled | [223](../../crates/crysirror-qlie/src/expression.rs#L223) |
| `op.as_str()` | `"\|"` | Local state/value operations | Handled | [224](../../crates/crysirror-qlie/src/expression.rs#L224) |
| `op.as_str()` | `"^"` | Local state/value operations | Handled | [225](../../crates/crysirror-qlie/src/expression.rs#L225) |
| `op.as_str()` | `"&"` | Local state/value operations | Handled | [226](../../crates/crysirror-qlie/src/expression.rs#L226) |
| `op.as_str()` | `"<<" \| ">>"` | Local state/value operations | Handled | [227](../../crates/crysirror-qlie/src/expression.rs#L227) |
| `op.as_str()` | `"+" \| "-"` | Local state/value operations | Handled | [228](../../crates/crysirror-qlie/src/expression.rs#L228) |
| `op.as_str()` | `"*" \| "/" \| "%"` | Local state/value operations | Handled | [229](../../crates/crysirror-qlie/src/expression.rs#L229) |
| `op.as_str()` | `_` | Local state/value operations | Handled | [230](../../crates/crysirror-qlie/src/expression.rs#L230) |
| `op.as_str(); under op.as_str()=_` | `"+"` | Local state/value operations | Handled | [264](../../crates/crysirror-qlie/src/expression.rs#L264) |
| `op.as_str(); under op.as_str()=_` | `"-"` | Local state/value operations | Handled | [265](../../crates/crysirror-qlie/src/expression.rs#L265) |
| `op.as_str(); under op.as_str()=_` | `"*"` | Local state/value operations | Handled | [266](../../crates/crysirror-qlie/src/expression.rs#L266) |
| `op.as_str(); under op.as_str()=_` | `"/"` | Local state/value operations | Handled | [267](../../crates/crysirror-qlie/src/expression.rs#L267) |
| `op.as_str(); under op.as_str()=_` | `"%"` | Local state/value operations | Handled | [271](../../crates/crysirror-qlie/src/expression.rs#L271) |
| `op.as_str(); under op.as_str()=_` | `"&"` | Local state/value operations | Handled | [275](../../crates/crysirror-qlie/src/expression.rs#L275) |
| `op.as_str(); under op.as_str()=_` | `"\|"` | Local state/value operations | Handled | [276](../../crates/crysirror-qlie/src/expression.rs#L276) |
| `op.as_str(); under op.as_str()=_` | `"^"` | Local state/value operations | Handled | [277](../../crates/crysirror-qlie/src/expression.rs#L277) |
| `op.as_str(); under op.as_str()=_` | `"<<"` | Local state/value operations | Handled | [278](../../crates/crysirror-qlie/src/expression.rs#L278) |
| `op.as_str(); under op.as_str()=_` | `">>"` | Local state/value operations | Handled | [279](../../crates/crysirror-qlie/src/expression.rs#L279) |
| `op.as_str(); under op.as_str()=_` | `"<"` | i32::from | Handled | [280](../../crates/crysirror-qlie/src/expression.rs#L280) |
| `op.as_str(); under op.as_str()=_` | `">"` | i32::from | Handled | [281](../../crates/crysirror-qlie/src/expression.rs#L281) |
| `op.as_str(); under op.as_str()=_` | `"<="` | i32::from | Handled | [282](../../crates/crysirror-qlie/src/expression.rs#L282) |
| `op.as_str(); under op.as_str()=_` | `">="` | i32::from | Handled | [283](../../crates/crysirror-qlie/src/expression.rs#L283) |
| `op.as_str(); under op.as_str()=_` | `_` | Local state/value operations | Handled | [284](../../crates/crysirror-qlie/src/expression.rs#L284) |
| `op.as_str()` | `"&&"` | Value::Int, i32::from | Handled | [243](../../crates/crysirror-qlie/src/expression.rs#L243) |
| `op.as_str()` | `"\|\|"` | Value::Int, i32::from | Handled | [244](../../crates/crysirror-qlie/src/expression.rs#L244) |
| `op.as_str()` | `"+" \| "&" if matches!(left, Value::Text(_))` | Value::Text | Handled | [247](../../crates/crysirror-qlie/src/expression.rs#L247) |
| `op.as_str()` | `"==" \| "!="` | Value::Int, i32::from | Handled | [253](../../crates/crysirror-qlie/src/expression.rs#L253) |
| `op.as_str()` | `_` | Value::Int, i32::from | Handled | [260](../../crates/crysirror-qlie/src/expression.rs#L260) |

### Machine.rs / run_control

```rust
fn run_control(m: &mut Machine, limit: usize) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `ins.op == "ret"` | Local state/value operations | Handled | [2071](../../crates/crysirror-qlie/src/machine.rs#L2071) |

### Machine.rs / Machine::assign

```rust
fn assign(&mut self, name: &str, value: Value) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!self.frame.locals.contains_key(&key) && (self.frame.arrays.get(&key).is_some_and(\|count\| *count > 0) \|\| (!self.global_contains(&key) && self .global_array_extent(&key) .is_some_and(\|count\| count > 0)))` | Local state/value operations | Handled | [440](../../crates/crysirror-qlie/src/machine.rs#L440) |
| `kind.map(String::as_str)` | `Some("int")` | Value::Int | Handled | [462](../../crates/crysirror-qlie/src/machine.rs#L462) |
| `kind.map(String::as_str)` | `Some("str")` | Value::Text | Handled | [463](../../crates/crysirror-qlie/src/machine.rs#L463) |
| `kind.map(String::as_str)` | `_` | Local state/value operations | Handled | [464](../../crates/crysirror-qlie/src/machine.rs#L464) |

### Machine.rs / Machine::cal

```rust
fn cal(&mut self, source: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(name) = assignment.strip_suffix("++")` | self.eval, self.assign, Value::Int | Handled | [491](../../crates/crysirror-qlie/src/machine.rs#L491) |
| `condition` | `let Some(name) = assignment.strip_suffix("--")` | self.eval, self.assign, Value::Int | Handled | [494](../../crates/crysirror-qlie/src/machine.rs#L494) |

### Machine.rs / Machine::control

```rust
fn control(&mut self, ins: &Instruction) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under ins.op.as_str()="vget" \| "vset"` | `ins.op == "vget"` | self.value, self.key, self.game_value, self.game_key | Handled | [1100](../../crates/crysirror-qlie/src/machine.rs#L1100) |
| `condition; under ins.op.as_str()="vget" \| "vset"` | `ins.op == "vget"` | self.assign | Handled | [1118](../../crates/crysirror-qlie/src/machine.rs#L1118) |
| `condition; under ins.op.as_str()="for"` | `a.get(1).is_some_and(\|condition\| !condition.is_empty()) && !self.eval(&a[1])?.truth()` | self.frame.loops.remove | Handled | [1175](../../crates/crysirror-qlie/src/machine.rs#L1175) |
| `condition; under ins.op.as_str()="end" \| "fi" \| "next"` | `begin.op == "for"` | self.cal | Handled | [1191](../../crates/crysirror-qlie/src/machine.rs#L1191) |
| `condition; under ins.op.as_str()="end" \| "fi" \| "next"` | `begin.op == "case"` | self.frame.cases.pop | Handled | [1197](../../crates/crysirror-qlie/src/machine.rs#L1197) |
| `condition; under ins.op.as_str()="brk" \| "cnt"` | `ins.op == "brk"` | self.frame.loops.remove | Handled | [1216](../../crates/crysirror-qlie/src/machine.rs#L1216) |
| `condition; under ins.op.as_str()="of" \| "ans"` | `matches!(op, "if" \| "for" \| "case")` | Local state/value operations | Handled | [1276](../../crates/crysirror-qlie/src/machine.rs#L1276) |
| `condition; under ins.op.as_str()="of" \| "ans"` | `matches!(op, "if" \| "for" \| "case")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1276](../../crates/crysirror-qlie/src/machine.rs#L1276) |
| `condition; under ins.op.as_str()="of" \| "ans"` | `matches!(op, "end" \| "fi" \| "next")` | Local state/value operations | Handled | [1278](../../crates/crysirror-qlie/src/machine.rs#L1278) |
| `condition; under ins.op.as_str()="of" \| "ans"` | `matches!(op, "end" \| "fi" \| "next")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1278](../../crates/crysirror-qlie/src/machine.rs#L1278) |
| `condition; under ins.op.as_str()="of" \| "ans"` | `depth == 0 && matches!(op, "of" \| "ans" \| "else")` | Local state/value operations | Handled | [1280](../../crates/crysirror-qlie/src/machine.rs#L1280) |
| `condition; under ins.op.as_str()="of" \| "ans"` | `matches!(op, "of" \| "ans" \| "else")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1280](../../crates/crysirror-qlie/src/machine.rs#L1280) |
| `condition; under ins.op.as_str()="sub" \| "subp" \| "subr" \| "jmp" \| "go"` | `is_call && file.as_deref().is_some_and(\|name\| { !name.is_empty() && !name.eq_ignore_ascii_case("self") && self.resolve_file(name).is_err() })` | Local state/value operations | Handled | [1300](../../crates/crysirror-qlie/src/machine.rs#L1300) |
| `condition; under ins.op.as_str()="sub" \| "subp" \| "subr" \| "jmp" \| "go"` | `ins.op == "subp"` | Local state/value operations | Handled | [1307](../../crates/crysirror-qlie/src/machine.rs#L1307) |
| `condition; under ins.op.as_str()="sub" \| "subp" \| "subr" \| "jmp" \| "go"` | `matches!(ins.op.as_str(), "sub" \| "subr")` | self.call_parameter | Handled | [1315](../../crates/crysirror-qlie/src/machine.rs#L1315) |
| `kind.as_str(); under ins.op.as_str()="sarr"` | `"int"` | Value::Int | Handled | [1416](../../crates/crysirror-qlie/src/machine.rs#L1416) |
| `kind.as_str(); under ins.op.as_str()="sarr"` | `"str" \| "obj"` | Value::Text, String::new | Handled | [1417](../../crates/crysirror-qlie/src/machine.rs#L1417) |
| `kind.as_str(); under ins.op.as_str()="sarr"` | `_` | self.object_types.insert, Value::Text | Handled | [1418](../../crates/crysirror-qlie/src/machine.rs#L1418) |
| `ins.op.as_str()` | `"var" \| "gvar" \| "svar"` | self.declare | Handled | [1050](../../crates/crysirror-qlie/src/machine.rs#L1050) |
| `ins.op.as_str()` | `"init"` | self.key, self.global_arrays, self.shared_bank.arrays.get, self.value, self.assign | Handled | [1051](../../crates/crysirror-qlie/src/machine.rs#L1051) |
| `ins.op.as_str()` | `"cal"` | self.cal | Handled | [1097](../../crates/crysirror-qlie/src/machine.rs#L1097) |
| `ins.op.as_str()` | `"vget" \| "vset"` | self.value, self.key, self.game_value, self.game_key, self.eval | Handled | [1098](../../crates/crysirror-qlie/src/machine.rs#L1098) |
| `ins.op.as_str()` | `"include"` | self.resolve_file, self.push_inline | Handled | [1124](../../crates/crysirror-qlie/src/machine.rs#L1124) |
| `ins.op.as_str()` | `"if"` | self.eval | Handled | [1130](../../crates/crysirror-qlie/src/machine.rs#L1130) |
| `ins.op.as_str()` | `"else"` | self.frame.cases.last, self.frame.cases.pop, self.frame.cases.last_mut | Handled | [1136](../../crates/crysirror-qlie/src/machine.rs#L1136) |
| `ins.op.as_str()` | `"for"` | self.frame.loops.insert, self.eval, self.frame.loops.remove, self.cal | Handled | [1155](../../crates/crysirror-qlie/src/machine.rs#L1155) |
| `ins.op.as_str()` | `"end" \| "fi" \| "next"` | self.cal, self.frame.cases.pop | Handled | [1184](../../crates/crysirror-qlie/src/machine.rs#L1184) |
| `ins.op.as_str()` | `"brk" \| "cnt"` | self.frame.loops.remove | Handled | [1201](../../crates/crysirror-qlie/src/machine.rs#L1201) |
| `ins.op.as_str()` | `"case"` | self.eval | Handled | [1235](../../crates/crysirror-qlie/src/machine.rs#L1235) |
| `ins.op.as_str()` | `"of" \| "ans"` | self.frame.cases.pop, self.eval, self.frame.cases.last_mut, self.frame.pc.saturating_add | Handled | [1241](../../crates/crysirror-qlie/src/machine.rs#L1241) |
| `ins.op.as_str()` | `"sub" \| "subp" \| "subr" \| "jmp" \| "go"` | self.eval, self.call_parameter, self.resolve_file, self.stack.len, self.capture_call_results | Handled | [1289](../../crates/crysirror-qlie/src/machine.rs#L1289) |
| `ins.op.as_str()` | `"ret"` | self.call_parameter | Handled | [1334](../../crates/crysirror-qlie/src/machine.rs#L1334) |
| `ins.op.as_str()` | `"vexs"` | self.thread_kind, self.source_thread_kind, self.suspended_game.as_ref, self.game_key, self.global_value_for | Handled | [1346](../../crates/crysirror-qlie/src/machine.rs#L1346) |
| `ins.op.as_str()` | `"sarr"` | self.eval_array_shape, Self::array_element_count, self.frame.arrays.contains_key, self.frame.arrays.get, self.global_arrays | Handled | [1376](../../crates/crysirror-qlie/src/machine.rs#L1376) |
| `ins.op.as_str()` | `"garr"` | self.frame_array_shape, self.frame.locals.contains_key, self.global_contains, self.global_array_extent, self.undeclared_arrays_warned.insert | Handled | [1454](../../crates/crysirror-qlie/src/machine.rs#L1454) |
| `ins.op.as_str()` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [1499](../../crates/crysirror-qlie/src/machine.rs#L1499) |

### Machine.rs / Machine::declare

```rust
fn declare(&mut self, op: &str, args: &[String]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "var"` | self.frame.array_shapes.insert | Handled | [527](../../crates/crysirror-qlie/src/machine.rs#L527) |
| `condition` | `op == "svar"` | self.shared_bank.array_shapes.insert | Handled | [529](../../crates/crysirror-qlie/src/machine.rs#L529) |
| `condition` | `op == "svar"` | Local state/value operations | Handled | [544](../../crates/crysirror-qlie/src/machine.rs#L544) |
| `condition` | `op == "svar"` | self.shared_bank.arrays.insert | Handled | [557](../../crates/crysirror-qlie/src/machine.rs#L557) |
| `condition` | `(if global { if op == "svar" { &self.shared_bank.values } else { self.thread_globals() } } else { &self.frame.locals }) .contains_key(&key)` | Local state/value operations | Handled | [582](../../crates/crysirror-qlie/src/machine.rs#L582) |
| `condition` | `op == "svar"` | Local state/value operations | Handled | [583](../../crates/crysirror-qlie/src/machine.rs#L583) |
| `kind.as_str()` | `"int"` | Value::Int | Handled | [604](../../crates/crysirror-qlie/src/machine.rs#L604) |
| `kind.as_str()` | `"str" \| "obj"` | Value::Text, String::new | Handled | [605](../../crates/crysirror-qlie/src/machine.rs#L605) |
| `kind.as_str()` | `_` | self.object_types.insert, Value::Text | Handled | [606](../../crates/crysirror-qlie/src/machine.rs#L606) |
| `condition` | `op == "svar"` | self.shared_bank.values.insert | Handled | [617](../../crates/crysirror-qlie/src/machine.rs#L617) |

### Machine.rs / Machine::inject

```rust
fn inject(&mut self, source: &str, bindings: BTreeMap<String, Value>) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Err(error) = self.jump("@@top", Some(&name), Some(vec![]), false)` | self.transient.remove, self.programs.remove | Unsupported: Unconditional rejection | [376](../../crates/crysirror-qlie/src/machine.rs#L376) |

### Machine.rs / Machine::inline_label_chain

```rust
fn inline_label_chain(
        &self,
        path: &str,
        label: &str,
        depth: usize,
    ) -> Result<Option<Vec<(String, usize)>>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `ins.op != "include"` | Local state/value operations | Handled | [896](../../crates/crysirror-qlie/src/machine.rs#L896) |

### Machine.rs / Machine::value

```rust
fn value(&self, name: &str) -> Result<Value>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.frame.arrays.get(&name).is_some_and(\|count\| *count > 0)` | self.frame.locals.get | Handled | [255](../../crates/crysirror-qlie/src/machine.rs#L255) |
| `condition` | `let Some(value) = self.frame.locals.get(&format!("{name}[0]"))` | Local state/value operations | Handled | [256](../../crates/crysirror-qlie/src/machine.rs#L256) |
| `condition` | `self .global_array_extent(&name) .is_some_and(\|count\| count > 0)` | self.global_value | Handled | [266](../../crates/crysirror-qlie/src/machine.rs#L266) |
| `condition` | `let Some(value) = self.global_value(&format!("{name}[0]"))` | Local state/value operations | Handled | [270](../../crates/crysirror-qlie/src/machine.rs#L270) |
| `condition` | `name.starts_with("paramstr[")` | Value::Text, String::new | Handled | [274](../../crates/crysirror-qlie/src/machine.rs#L274) |
| `condition` | `name.starts_with("paramint[")` | Value::Int | Handled | [277](../../crates/crysirror-qlie/src/machine.rs#L277) |
| `condition; under name.as_str()="selffilename" \| "selffilepath"` | `name == "selffilepath"` | Self::frame_reader_path | Handled | [298](../../crates/crysirror-qlie/src/machine.rs#L298) |
| `name.as_str()` | `"true"` | Value::Int | Handled | [281](../../crates/crysirror-qlie/src/machine.rs#L281) |
| `name.as_str()` | `"#quot"` | Value::Text | Handled | [283](../../crates/crysirror-qlie/src/machine.rs#L283) |
| `name.as_str()` | `"false" \| "null" \| "nil"` | Value::Int | Handled | [284](../../crates/crysirror-qlie/src/machine.rs#L284) |
| `name.as_str()` | `"self"` | Value::Text, self.reader_path | Handled | [285](../../crates/crysirror-qlie/src/machine.rs#L285) |
| `name.as_str()` | `"selffilename" \| "selffilepath"` | Value::Text, Self::frame_reader_path | Handled | [286](../../crates/crysirror-qlie/src/machine.rs#L286) |
| `name.as_str()` | `"selfthreadname"` | Value::Text, self.thread_kind | Handled | [307](../../crates/crysirror-qlie/src/machine.rs#L307) |
| `name.as_str()` | `_` | Local state/value operations | Unsupported: undefined QLIE variable {name} | [308](../../crates/crysirror-qlie/src/machine.rs#L308) |

### Machine/context.rs / Machine::assign_game

```rust
fn assign_game(&mut self, name: &str, value: Value) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!game.frame.locals.contains_key(&key) && (game.frame.arrays.get(&key).is_some_and(\|count\| *count > 0) \|\| (!self.globals.contains_key(&key) && !self.shared_bank.values.contains_key(&key) && self .arrays .get(&key) .or_else(\|\| self.shared_bank.arrays.get(&key)) .is_some_and(\|count\| *count > 0)))` | Local state/value operations | Handled | [101](../../crates/crysirror-qlie/src/machine/context.rs#L101) |

### Machine/context.rs / Machine::game_value

```rust
fn game_value(&self, name: &str) -> Result<Value>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `game.frame.arrays.get(&name).is_some_and(\|count\| *count > 0)` | Local state/value operations | Handled | [41](../../crates/crysirror-qlie/src/machine/context.rs#L41) |
| `condition` | `let Some(value) = game.frame.locals.get(&format!("{name}[0]"))` | Local state/value operations | Handled | [42](../../crates/crysirror-qlie/src/machine/context.rs#L42) |
| `condition` | `self .arrays .get(&name) .or_else(\|\| self.shared_bank.arrays.get(&name)) .is_some_and(\|count\| *count > 0)` | self.global_value_for | Handled | [52](../../crates/crysirror-qlie/src/machine/context.rs#L52) |
| `condition` | `let Some(value) = self.global_value_for(ThreadKind::Game, &format!("{name}[0]"))` | Local state/value operations | Handled | [58](../../crates/crysirror-qlie/src/machine/context.rs#L58) |

### Machine/context.rs / Machine::set_source_thread

```rust
fn set_source_thread(&mut self, selector: i32) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `selector` | `0` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [140](../../crates/crysirror-qlie/src/machine/context.rs#L140) |
| `selector` | `1` | Local state/value operations | Handled | [141](../../crates/crysirror-qlie/src/machine/context.rs#L141) |
| `selector` | `_` | Local state/value operations | Unsupported: unsupported QLIE source-thread selector {selector} | [142](../../crates/crysirror-qlie/src/machine/context.rs#L142) |

### Program.rs / Program::parse_source

```rust
fn parse_source(path: &str, text: &str, file_admission: bool) -> Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "then"` | Local state/value operations | Handled | [596](../../crates/crysirror-qlie/src/program.rs#L596) |
| `condition` | `matches!(op.as_str(), "if" \| "for" \| "case")` | Local state/value operations | Handled | [607](../../crates/crysirror-qlie/src/program.rs#L607) |
| `condition` | `op == "else"` | Local state/value operations | Handled | [610](../../crates/crysirror-qlie/src/program.rs#L610) |
| `condition` | `matches!(op.as_str(), "end" \| "fi" \| "next")` | Local state/value operations | Handled | [626](../../crates/crysirror-qlie/src/program.rs#L626) |
