# Naughty Dog script ABI (BCAS20097 01.00)

Findings from the owner-supplied decrypted `EBOOT.elf` (not distributed) and the installed `dc1.psarc`. Addresses are PPU virtual addresses of that ELF. String references go through per-module constant pools that a TOC slot points to (for example the slot at 0xe0ff78 for the script VM module).

## DC modules (`dc1.psarc/*.bin`)

| Offset | Meaning |
| --- | --- |
| 0x00 | `"DC00"` |
| 0x04 | version 1 |
| 0x08 | payload size; the fix-up table follows it |
| 0x10 | pointer to the root value |
| size | fix-up count, then payload offsets of pointer words |

Every value is preceded by its type `StringId` (CRC-32, polynomial 0x04C11DB7, MSB first, initial 0). The root is a `script-file` `{1, count, [(name, value)]}`. A pointer may equal the payload size (an empty trailing array). `startup.bin`'s `top-level` lambda calls `add-import-module` (0xc66a1ce6) and `add-load-module` with `'script`; 86 modules load in that order. The reference SID database at icemesh `3e3025c` maps 0xc66a1ce6 to an unrelated multiplayer name.

## Script lambdas

`script-lambda` is `{code, statics, 'function}`. The interpreter is `sub_1594E0` ("Eval: Unknown opcode"); `sub_158288` ("RunScript") is a second entry and `sub_154F00` the tracing disassembler whose format strings name the opcodes. An instruction is a big-endian word `[op][a][b][c]`; registers are 32-bit.

| Op | Name | Semantics (`r` = registers, `s` = statics) |
| --- | --- | --- |
| 0x00 | Return | return `r[b]` to the caller's destination register |
| 0x01–0x04 | IAdd ISub IMul IDiv | `r[a] = r[b] op r[c]` (signed) |
| 0x05–0x08 | FAdd FSub FMul FDiv | float |
| 0x09–0x0b | LoadStaticInt/Float/Pointer | `r[a] = s[r[b]]` |
| 0x0c | LoadU16Imm | `r[a] = c << 8 \| b` |
| 0x0d–0x0f | LoadU32/Float/Pointer | `r[a] = *r[b]` |
| 0x10–0x12 | Store… | `*r[b] = r[c]; r[a] = r[c]` |
| 0x13–0x15 | Lookup… | `r[a]` = value of symbol `s[b]`; unknown: error and a null-symbol value |
| 0x16–0x18 | Move… | `r[a] = r[b]` |
| 0x19 / 0x1a | CastInteger / CastFloat | convert `r[a]` in place |
| 0x1b | CallFf | DC lambda `r[b]`, `c` arguments from r24…, result to `r[a]` |
| 0x1c | Call | native `r[b]` as `fn(result*, c, args[16] = r24…r39)` |
| 0x1d | IEqual | `r[a] = 1` or 0 |
| 0x1e–0x21 | IGT IGTE ILT ILTE | −1 or 0 |
| 0x22 | FEqual | 1.0f or 0.0f (`fsel` on −\|b−c\|) |
| 0x23–0x26 | FGT FGTE FLT FLTE | −1 or 0 |
| 0x27–0x2a | IMod FMod IAbs FAbs | |
| 0x2d / 0x2e / 0x2f | Branch / BranchIf / BranchIfNot | target `c << 8 \| a`, condition `r[b]` |
| 0x30–0x37 | logic/bitwise NOT AND NOT OR XOR NOR, logic AND OR | logic results −1 or 0 |
| 0x38 / 0x39 | INeg / FNeg | |
| 0x3a | LoadParamCnt | caller argument count |
| 0x3b–0x3e | IAddImm ISubImm IMulImm IDivImm | immediate `c`; IDivImm divides the sign-extended value as unsigned 64-bit |
| 0x3f–0x41 | LoadStatic…Imm | `r[a] = s[b]` |

Other opcodes report "Unknown opcode". After a native call the interpreter reads the status word before the argument block: 1 suspends the lambda, keeping the frame chain, and resumes at the next instruction; 2 abandons it. `sub_153618` sets 1 (waits) and `sub_15362C` sets 2 (`go`). The P601 conservative `dc1.psarc` census of 177 modules finds 52,401 relocated lambda records. 60,028 of 60,033 direct native `Call` sites resolve to 580 known names in the current registry. These counts exclude task-manager records, PAK scripts and dynamic dispatch; see the sampled module audit.

## Natives

`src/native_names.rs` currently lists 838 names (P602 adds two original dynamic cutscene registrations). It includes the ELF static records `{opd, object, "DcName", "script-name"}`, dynamic registrations and names that only appear as `Call` targets. A name alone is not evidence of a host handler or original consumer. Implemented semantics in `src/ss.rs` follow these entry points:

| Native | PPU | Behaviour |
| --- | --- | --- |
| `go` | 0x7d4884 | posts event `go` (0xc2c05f3a) with the state to the caller's process; status 2 |
| `wait` / `wait-frames` | 0x7d6b34 / 0x7d6914 | suspend for seconds / frames × 1/30 s when positive |
| `wait-one-frame` / `wait-for` / `signal` | 0x7d5f90 / 0x7d617c / 0x7d6d38 | |
| `set-/get-int32` etc. | 0x7d7b5c / 0x7d83a0 | `(var, value, [object])` on the process variables |
| `tag-symbol` etc. | 0x7d5664 | the caller's spawner property |
| `send-event` | 0x83da8 | `(event, target, args…)` |
| `spawn-script` | 0x7d4260 | start a process |
| `spawn-entity` / `kill-entity` / `object-spawned?` | 0x150674 / 0x140484 / 0x14032c | |
| `get-spawner-locator` | 0x14bf58 | heap locator |
| `task-find`, `task-subnode-active?`, `task-subnode-complete`, `task-subnode-play` | 0x143358, 0x140efc, 0x13f5e4, 0x141e50 | lookup first selects the chapter node, then its subnode (0x7e4c50). Subnode names repeat across chapters. |
| `cutscene-bind-actor` | 0x8bb2ac → 0x8b9b58 | game SID, scene SID; replace the cast Actor +356/+360 weak pair; no immediate show/hide. |
| `cutscene-hide-actor` | 0x8bba58 → 0x8b99d0 / 0x8b8cc0 | exact SID. While a manager exists, scene weak target then separate game weak target, then outer game call; missing scene target does not skip the two game lookups. Event `0xf57ba7ff`; no generic collision object visibility shortcut. |
| `cutscene-show-actor` | 0x8bb954 → 0x8b8da8 | exact gameplay weak target only; event `0x271af020`. Cast termination instead follows the explicitly bound weak slot and generation via 0x8bbff8, independent of later spawner name reuse. |
| `fade-to-black` / `fade-to-white` | 0x13d3f4 / 0x13d3ac | `(alpha, seconds)` screen fade |
| `set-black-fade` / `set-white-fade` | 0x13d344 / 0x14aee4 | `(seconds, on)` |
| `player-disable-controls` | 0x673fc8 | preset 0 installs the control override and 5 clears it. Presets 1–4 still use coarse filtering. The separate explicit native takes a mask. In the prologue, the region scripts request mask 2 for Circle and mask 4 for Cross. These selectively block those actions while leaving stick input available. |
| `symbol-eq?` / `lerp-scale` / `random-float` | 0x2dbf60 / 0x1416cc / 0x141654 | equality; `clamp((x − a)/(b − a))` mapped onto `c…d`; uniform [0, 1) |
| `get-locator-distance` | 0x14f7b0 | distance between two locator records |
| `set-visible` | 0x13ae98 | `(object, on)`, any non-zero shows |
| `object-on-object?` | 0x143c54 | `(object, support)`: the object stands on the support's rigid body (here the player's platform or grip body) |
| `get-object-id` / `get-object-state` | 0x144838 / 0x1429e8 | the process id word (+76; here the name) / its state |
| `npc-alive?` / `npc-killed?` / `npc-die` | 0x22e1b4 / 0x22a900 / 0x22b8b8 | the NPC manager's process for the name (or the caller): not dead / dead, else the spawner's killed flag (flags 0x2000_0000) / kill. NPC spawners are `Soldier` processes and characters the NPC state machine drives |
| `npc-alive-count` / `npc-max-count` | 0x221708 / 0x221070 | the manager's live count / the constant 15 |
| `npc-group-alive-count` / `-dead-count` / `-find-first-alive` | — | the same tests over an entity group's members (inferred from the names) |
| `part-module-loaded?` | 0x1405a0 | the particle module is in the loaded-module table (`sub_765C50`) |
| `add-dynamic-light` | 0x14389c | `(name, locator, radius, [cone-degrees], [enabled])`. Zero selects a point light. The nonzero angle selects a spotlight. By default the light is enabled. |
| `add-dynamic-light-joint` | 0x14a778 | `(name, object, joint, radius, [cone-degrees], [enabled])`. The native record carries a generational object handle and joint index. |
| `update-dynamic-light` | 0x143778 | `(name, locator, radius, [cone-degrees])`. Edits an existing record, detaches its joint and restores white, preserving the light type and gain. |
| `set-dynamic-light-color` / `remove-dynamic-light` | 0x143678 / 0x13ceec | `(name, r, g, b, [gain])` with default gain 1. The colour call returns existence. Removal returns zero. |
| `set-shader-instance-param` / `set-single-shader-instance-param` | 0x145bb8 / 0x13dbd8 | Write a vector or one component in the drawable's four vectors of `g_optionalInstanceParameters`. CrySirror retains script writes in object state. The translated materials do not consume the block yet. |
| `levels-fully-spawned?` / `levels-fully-spawned-ignore-player?` | 0x140e50 / 0x1384c8 | Both check a nonempty list of nonzero level SIDs. Only the ordinary form first resolves the primary player's current weak generation (0x575744) and bound active component (0x708d98). Resident level state 7 and display bit are necessary, not proof that every eligible level actor is ready (0xb6a30 → 0x7f838). |

`camera-fade-out` (0x13b210) fades a named camera object, not the screen.

The script light pool contains 32 records (`sub_7A88C`). Under pressure,
`sub_7AFB8` searches for a light behind the camera before comparing distance.
`sub_7B998` converts the optional cone from degrees to radians, and
`sub_133568` uses the half-angle for the cone. CrySirror maps the record to
shared point and spot lights, with an inner cone of 90% of the outer and
exponent falloff. Joint lights currently follow the object's frame and
its bind joint. They need the evaluated joint pose for bone animation.

## State scripts

`state-script {name, ?, initial state, ?, options, state count, states}`; state `{name, block count, blocks}`; block `{kind, event, 0, track group}` with kinds 0 begin, 1 end, 2 event, 3 update (strings of `sub_7DEB70`); track group `{count, tracks}`; track `{name, lambda count, [(label, lambda)]}`. Spawners name their script with the string property `state-script` (0x45c51f9f).

## Tasks

`tasks.bin` `*task-graph*` is `{node map, node edges}` with `%start`/`%end` edges. A node is `{name, world, ss-module, subnode map, subnode edges}`; a subnode holds name, title, level, a combined name, a record at +0x1c whose word 0 is 3 when complete (`task-subnode-complete?` in `task-defines.bin`), and a `continue` record naming the player and companion continue spawners. A subnode's +0x38 is a start lambda and +0x40 a task-manager record `{?, type, flag, params, name string, name}` with types `TaskManagerPlayMovie` (movie name), `TaskManagerMessageDialog` (text key), `TaskManagerMainMenu` and `none`. Text catalog IDs in `text1.psarc` are the `StringId` of the key.

## Main menu

`TaskManagerMainMenu`'s update (`sub_98478`) loads level `menu-temple` once through the level manager (`sub_BA9D0`) and `sub_98634` sets a `CameraControlFixed` camera; the subnode's own level `menu` is a flat board at the origin with the localized logos (`general/menu/logo2[-ita|-spa|-jpn|-kor].tga` with `-alpha` masks, stored bottom row first) and chapter/movie shots, drawn as 2D art. `menu-temple`'s `CAMERA_TABLE_1` start camera `|_cam_start_1` sits at the `menu-camera-1` spawner, whose `fov` property is 75. `dc1.psarc/menu.bin` `*menu-pages*` is `{count, pages}`: a page (0x44 bytes) has its name, title text key at +0x10, flags at +0x1c and buttons `{count, array}` at +0x20; a button (0x48 bytes) has its name, type +8, action +0xc, text key +0x14 and a condition +0x1c. `PAGE_ROOT_MAIN` (title `MENU_LEGAL_COPYRIGHT`, button `MENU_PRESS_START`) leads, without a save, to `PAGE_NEWPROFILE` (New Game, Load Game [0x13], Multiplayer, Options, Medals [0x13]) and New Game to `PAGE_NEWGAME` (Ultra-Easy [0x1d], Easy, Normal, Hard, Ultra-Hard [0x13]). Catalog text uses `\` for line breaks. The condition codes and the button-to-page dispatch live in the EBOOT and are not decoded; the player hides conditional buttons and maps page buttons by name.

## Load regions

`sub_BF890` (`game/level-mgr.cpp`, "[Load Regions] region '%s', task '%s'") reads `REGION_TREE` regions: name at +0, entry count (`i16`) at +0x1c, tag count at +0x1e, tags at +0x20, entries `{key, type, value}` at +0x24. Tag 0xf131b5e1 holds a script lambda stored in the package; its result selects scheme N (default 1). Keys `level`/`level-N` load and display, `level-no-display[-N]` fill the second list, 0x4f807b48 applies to every scheme. Each name was confirmed by its `StringId`.

## Sky

`sky-…` level packages hold one mesh (a closed dome about 120 m across on `sky-train-wreck`) whose first material binds the sky image to sampler 0 (`sky-train-wreck-color`, 4096 × 2048 DXT1) and two cloud layers with masks to samplers 1–4. The material table's shader array (+0x1c, 16-byte `{0, 0, vertex program, fragment program}`) gives shader 0 for the main pass. Its fragment program normalises the view vector (interpolant TEX2) and computes `u = atan2(z, x) / 2π` (an atan polynomial −0.0134805…0.999996 with the |z| > |x|, x < 0 and z < 0 fix-ups) and `v = acos(y) · 2/π` (the −0.0187293, 0.074261, −0.212114, 1.5707288 polynomial): a hemispherical latitude–longitude image with the zenith at the top and the horizon on the bottom row. The cloud layers use scrolled coordinates from interpolant TEX1 and mask textures; runtime constants (time, layer scales) are patched in and not read here. The player renders the sky image as the environment (`crysirror_asset::sky::ImageSky`) instead of drawing the dome, which otherwise blocks the sun's shadow map and hides geometry beyond 50 m.

## Baked lighting

`LIGHT_TABLE_1` holds a light record at +0x28, the probe count at +0x18 and the probe array at +0x30. A probe is 240 bytes: a position in metres and two sets of nine RGB spherical-harmonic coefficients (coefficient-major, RGB interleaved), then padding. The `ice-cave-temple` probes (635) lie on a 2 m grid. The player sums both sets, evaluates them as radiance with cosine convolution per vertex and draws the result through `baked_vertex_irradiance`. Which lighting each set holds and the brightness scale are not established. The `default-lightmap0/1` textures in level packages are 32 × 32 defaults, not baked maps.

The BCAS20097 title's placed instance supplies the main pass's actual vertex lighting. Instance +0x18 points to pairs of pointers, one pair per fragment. The first points to the replacement stream list, the second to the replacement quantization descriptor. The first stream holds attribute 0x4c, with variable bit depths even though the corresponding prototype field has zero bits. The regular kind 4/6 rules produce RGB light and a fourth shadow channel. On `menu-temple` the table covers all 37 fragments and 12,383 vertices. The gold main pass (shader 34) sends v8.rgb × c[467].x and v8.w to TEX5. The binding names c[467] `g_basis3InGameScalar`. The settings writer at 0x123C1C prints this from record +0x7e0, and the title area's value is 6.99962. The same vertex program raises v4.x to `g_fBlendSoftness_fBlendOffset.y` before passing the layer mask to the fragment program.

Uniquely placed geometry exports those RGB values through the shared baked-irradiance effect. Conversion to irradiance includes π because the shared diffuse BRDF divides by π. The environment scale follows changes of the active area's render settings. Repeated instances still share their prototype mesh. The original fourth channel's distance-dependent mix with the screen shadow and its light pre-pass normal terms are not reproduced. The temple gold material's alternate shader 40 samples `indirect.rgbmax` and `indirect.rgbmaxdelta` through TEX4 (v5.xy), reconstructing RGB × alpha × 10 + delta × 0.01. The default title geometry uses the vertex path above.

Indoor levels without a rendered sky now provide their probe radiance to the shared reflection prefilter. A fixed menu samples its camera neighbourhood. Mobile cameras use the field mean. The resulting low-frequency reflection is a reconstruction from the SH9 field, not an original specular cubemap.

Texture descriptors carry the source file name (`…/name-color.tga/….ndb`); materials are matched to their colour map by that name.

## Trigger regions

`src/trigger.rs` documents the layout. A region is tested in its parent spawner's live frame, and holds nothing while that parent is not spawned; a region without a parent is tested in level space. It is the union of its shape nodes: six-face plane sets (`max(n·p + d) < 0`), spheres and cylinders, while quads never hold a point. Flag bit 0 disables a region. The player is tested only against regions of the `player` category (the grid bucket, equal to the `apply-to` entry). `player-in-region?` and `object-in-region?` (`(object, region)`) use this test with threshold 0. The player's overlap set drives three tag lambdas in package VM memory: enter 0x1157c38c, inside 0xf131b5e1 and exit 0x5b4bfb24. The PPU dispatch paths are 0x1156ac, 0x1155cc and 0x115500. Region +0x0c can also point at a process descriptor with type 0xc013a7cd at +4 and a state-script symbol at +8. Its process receives the enter/inside/exit event with the object's name as the first symbol argument (0x115424). 48 of the 69 `train-wreck-climb-fg` regions have enter scripts, including the `rs-task-…-complete` regions. The level origin is taken as zero, and the adapter tracks overlaps for the player. NPC overlap caches and the original scheduling frequency have not been verified.

## Vertex dequantization and skinning

Each descriptor attribute (`id`, kind << 4 | components, parameter offset, bit depths) is its own MSB-first bit stream. Kind 4: N floats `a`, N floats `b`, `value = a · (1 + v · 2⁻²¹) + b`; kind 6 adds N `u32` offsets `I`, `value = a · (1 + (4v + I) · 2⁻²³) + b`; kind 0 is signed normalised `v · 2 / (2ᵈ − 1) − 1` (normals, tangents, attribute 0x15). Positions are metres in the prototype's frame, texture coordinates are in textures. Source: the public Uncharted 3 PS3 actor decoder `bc160201983/Uncharted-The-Nathan-Drake-Collection-PC-port` (`u3mp/paktools/ps3geom.py`, commit `1294635`), checked there against the PS4 assets. On Uncharted 2 it puts the 1 m crate on the floor (y 0.004…0.999), the hero's feet at y = 0 (1.90 m tall, fingertips beside the `npc-normal-base` finger joints), the `train-wreck-b` box car roof on its Havok collision, and the `train-wreck-wide` valley floor at the river (−125.4 against −124.6 m). The earlier data fits (a 2^(N − 22) grid unit, origins fitted to the per-fragment world spheres at instance +0x14, UVs centred by +0.5, art groups moved to their `vis_sphere`) approximated these formulas and are replaced.

Fragment byte +0x20 counts descriptor rows and +0x2f all streams. Fragment +0x0c points to skin information on skinned fragments: `u16` sizes of streams s1–s4, the palette range count, s1–s4 pointers at +0xc and palette ranges `{u16 first joint, u16 count}` at +0x20. Groups of four vertices take one s1 code: 4/6 a joint list shared by the lanes from s2 (`u16` palette offsets × 48, +4 while more follow), 2/10 per-lane rows of four `u16` from s3 (lane order 1, 0, 3, 2), 0 repeats the previous group, 8 keeps its joints; 6/8/10 read four `u8` weights per joint row from s4, 2/4 weight the first joint fully. Every installed skinned fragment consumes its streams exactly.

Skeletons: `JOINT_HIERARCHY` `{8, joint count, JH block, flip data, names, 0, …, skeleton id}`; the JH block (magic `0x4a48010a`) holds the joint count at +0xc, offsets at +0x28 (per-joint `{flags, parent, first child, next sibling}`), +0x2c (default local poses, 48 bytes `scale | quat | translation`) and +0x44 (3 × 4 inverse bind matrices, 48 bytes each); names are `{StringId, string}` pairs. `npc-normal-base` `skel` has 124 joints rooted at the feet (ankles 0.12 m, pelvis 1.06 m, A-pose).

The injured player model has two joints named `l_front_hair_b_dynamic`. Mesh and animation-library bindings preserve both palette indices. In the 230-joint player hierarchy the paired full-weight position and rotation constraint records (commands 51/52) identify eight rigid helper drivers. Other corrective drivers and curves do not reduce to these rigid pairs.

## Animation clips

`ANIM` items hold the clip at +8 (ICE "CD" clip data, magic `0x43440107`; `ANIM_RAWCHANNELS` carry only the `align` and `apReference` channels). Clip header: hierarchy hash +4 (the skeleton's JH hash: the player clips name `0xef94465d`, the 230-joint rig in `actor27.psarc/proto.pak`, 204 animated joints, with 1,548 clips), size +8, frame count `u16` +0xe, frames per second +0x1c, program block +0x30, first frame record +0x38. The program after the block's 16-byte mask is a list of `{u8 argument count, u8 opcode, u16 arguments}` with the EBOOT's animation command numbering (`sub_2D7058` names: 11 `CopyUniformDataToKeyCache`, 15/16 `KeyCacheUniformLerp/Slerp`, 21–24 constant vector/quaternion decompression, 26 `Dec3VecFloat16`, 27 `Dec3VecRange`, 28 `DecompressQuatSmallestThree`, 29/30 `PostDecompressQuatLog[Pca]`); data offsets are relative to the program (block + 0x10: 0x60 in the player clips, 0x50 in the `anim-train-wreck-climb` prop clips), lists are padded to multiples of 8 with a repeated output, and outputs are offsets into a 48-byte-per-joint buffer (scale, quaternion, translation). Decoding rules and their evidence are in `src/anim.rs`. `Dec3VecRange` records are 16 bytes (three unsigned steps followed by three signed minima, each triple stored MSB-first at widths 22, 21 and 21) followed by a 4-byte `[a, b, a + b, c]` width table per item; `DecompressQuatSmallestThree` descriptors use the same width form.

The SPU handlers are in the `CalcInfluences` job (loaded at local store 0x4000; dispatcher at listing 0x946C, 62-entry handler table at 0xA850 indexed by the opcode above; `Dec3VecRange` 0x30C0, `PostDecompressQuatLog` 0x6C80, `PostDecompressQuatLogPca` 0x6E90), and their formulas were checked by executing those handlers on controlled inputs:

- The constant quaternion handler at 0x23E8 reads 16, 15 and 15 bits plus the two-bit largest-component index. At each width n the scale is √2 / 2ⁿ and the bias is −1 / √2.
- `Dec3VecRange` widths use the low six bits of bytes 0, 1 and 3. The top two bits of each are a predictor `f`: when non-zero, component `f − 1` of the previous item's decoded vector of the same frame is added to that component.
- `PostDecompressQuatLog(count, keys, parameters, key slot)` turns each key vector `v` into `e = (s·v, c)` with `t = v·v`, `c = 1 − t/2 + 0.04152372 t² − 0.0012714077 t³` and `s = 1 − t/6 + 0.0083172908 t² − 0.00018526176 t³` (constants at listing 0xA7F0/0xA800), then `q = q0 ⊗ e`. The parameters are 16 bytes per pair of items with interleaved `s16 / 32768` halfwords `[x0 x1 y0 y1 z0 z1 w0 w1]`. Nothing is relative to the rest pose and the result is not renormalised.
- `PostDecompressQuatLogPca` gives `q = P ⊗ e ⊗ Q`, with 16 bytes per item `[Px Qx Py Qy Pz Qz Pw Qw]` (`s16 / 32768`).

Every opcode of `idle`, `walk`, `move` and `walk-hurt` decodes.

## Player animation state machine

State records are 0x48 bytes: +0 name, +4 id, +0x10 tree, +0x14 logical animation, +0x30 transitions, and +0x38/+0x3c script lambdas. The +0x3c lambda returns non-zero for mirrored states (`ledge-shimmy-left` 1, `-right` 0; both trees name `ledge-grab-shuffle-r-hurt`). Mirrored clips are built from the bind pose: each joint takes its `l_`/`r_` partner's pose reflected across the YZ plane, `W′ⱼ = R·W_p·R·(R·B_p·R)⁻¹·Bⱼ`. `SKELETON_FLIPDATA` holds 39 joint pairs, each with a 32-bit component code (`0x0ed8bed8`, `0x0ed8fa9c`, `0x0a9889ef`), and is not decoded.

### States

`dc1.psarc/anim-player.bin` `anim-actor` `anim-player`: state count +0x30, inline 0x48-byte states +0x34, initial state +0x38 (`idle`); layout in `src/anim_state.rs`. 988 states; transitions `{request, flags, blend record, target, 0, 0, fade, -1, 0}` with `auto` taken at the end of the state's animation. Blend trees are nested blend nodes (type `0xb249ac72`), layer/select nodes (`0x1c3f471c`) and `anim-node-animation` leaves; the `run` tree's select node lists clips by movement type (`run-tense`, `walk-balance`, `walk-hurt`, `run-hurt-long`, …), the options of the `move` `player-overlay-info` that `set-walk-type`/`set-run-type` choose. Hurt clips live in `actor27.psarc/anim-proto-hurt.pak`. The `align` raw channel gives root motion (`move` 2.8 m/s, `walk` 1.5, `walk-hurt` 0.8, `run-hurt-long` 3.9).

Blend-tree nodes (`src/anim_tree.rs`):

- **Blend** `{left, right, flags, lambda, 1.0}`: the lambda `(node, info, phase, instance)` returns the right child's weight.
- **Select** `{default, alternatives, flags, lambda, 0}`: the lambda `(node, info, instance)` returns the child to evaluate. DC arrays carry no length.

The 6,131 tree lambdas only read two per-actor blocks and call `lerp-scale` (PPU 0x1416cc: `t = clamp((x − a)/(b − a), 0, 1)`, `c(1 − t) + d t`) and `minmax` (0x14ab64: `min(max(x, lo), hi)`).

- **Instance block:** +48 is the movement-type index and +52 the weapon index.
  - Movement types: the 39 records of `#b35a5e92`, 0x6c bytes each, with the `StringId` at +0x40, the name at +0x48 and the index at +0x4c. `run` 0, `walk` 2, `run-tense` 3, `run-stealth` 7, `run-mo` 9, `run-hurt` 11, `walk-hurt` 14, `relaxed-run` 38.
  - Weapons: the `weapon-base` `player-overlay-info`: binoculars, no-weapon, pistol, long-gun, grenade, crossbow, rpg.
- **Info block (locomotion states):** +28/+32 lean right/left, +40 uphill (`run-incline`), +44 downhill spine, +48/+52 stairs up/down. +0x228 is a cycle phase. These meanings are inferred from the clips the blends lead to.

Every state evaluates. With zero inputs: `idle` is `idle` plus the additive `idle-base-big-add`, `walk-hurt` turns it into `idle-hurt` and `run` into `walk-hurt-long`, and a lean of 0.5 blends `move-lean-r`. Clips named `…-add` hold local deltas (near-identity rotations, untouched joints unanimated) and play as additive layers.

The PPU locomotion controller is reproduced from the transition table in `src/player.rs`. Jumps, falls and landings have no incoming transitions and are entered directly.

Animation leaves are `{clip, ?, ?, phase lambda, ?, clip lambda}`. The phase lambda `(node, info, instance, state phase, 0)` returns the sample phase; look sweeps read it from the info block (NPC +140 left–right, +144 up–down; aim +92/+96). The clip lambda `(node, info, instance)` replaces the clip (`face-reaction`).

`anim-npc.bin` has the same `anim-actor` layout: 264 states, initial `s_ambient-gunout-idle`. Its lambdas also call `angle-mod` (PPU 0x2db59c: `fmod(x, 360)` brought into [−180, 180] with the TOC constants 360, 180 and −180).

NPC leaves are logical animations that `anim-sets.bin` `anim-set`s (`{array, count}` of `{logical, clip}`) map to the character's clips. Example: `*flynn-anim-set*` maps 274 of its 276 leaves into `anim-flynn.pak`, and `*flynn-heist-anim-set*` overrides 4 of them. No module or EBOOT string links characters to sets. The `*NAME-anim-set*` names match 11 art-group and character names, which is the rule used here.

Task continuation records (subnode +0x28) are `{string, StringId}` slots: the player's spawner at +0, allies' at +0x08 to +0x48 (`continue-flynn-…` in 24 records, `continue-rescuer-…`, `continue-ally-…`) and the camera's at +0x50.

## Script animation

- **`animate` and `wait-animate`** accept a spawner, a process bound to a spawner, or `player`. For `self` (0xffb75566), PPU 0x710C58 uses the calling process's entity handle. PPU 0x2DCB18 copies ANIM payload +4 bit 0 into the playing state's loop bit. PPU 0x2EAD8C computes the period from clip-data +0x28 × +0x2c, the final sample index times seconds per frame. The adapter reads options 2 (blend in), 4 (blend out), 7 (locator) and 11 (force looping). `wait-animate` can resume at the end of the first pass while the loop continues (0x162640).
- **SimpleActor** requests the art group's `idle` clip on its base layer (0x160428). In `menu-temple` this drives eight cloth banners and one vine. Fourteen pigeon spawners at the origin instead run `ss-play-anim-on-spawn`, whose begin block calls `animate(self, tag-symbol(anim-name))`. Their individual clips from `anim-menu` carry absolute joint trajectories on the common 19-joint pigeon rig.
- **`get-animation-phase`:** `(get-animation-phase object)` returns the phase (0–1).
- **`get-object-locator` / `get-ap-ref-locator`:** `(get-object-locator object)` and `(get-ap-ref-locator ? object)` return that object's locator record `{x, y, z, 1, qx, qy, qz, qw}`.
- **Where clips come from:** the entity rig's packages, then the `pak22.txt` `actor` packages of the task's levels (`anim-train-wreck-climb` for the prologue cars). The clip is decoded for that rig's skeleton and played from a single-clip library.
- **Root motion:** `ANIM_RAWCHANNELS` channels hold the first and last transforms (two 11-float `{quaternion, scale, translation, 0}` records) and at +88 `{samples, u16 record bytes, u16 components, u16 flags, u16 count}`. Records are 12 bytes (translation, components 4) or 28 bytes (quaternion then translation, components 6), one per frame. `walk` moves 1.9 m/s, `move` 4.0 m/s, `move^turn-180^move` turns 180° and `jump-long` drops 3.25 m. A script animation places clip space at `locator · (align(0) · apReference(0))⁻¹`, or at the entity's start times `align(0)⁻¹`, and moves the entity along `align`.
- **Clips from other rigs:** story clips for the player (`anim-train-wreck`) name the `npc-normal-base` hierarchy (`6077142a`, 124 joints), while the player models skin to the `proto.pak` rig (230 joints, 106 joint names shared). Such clips decode with the rig whose hash they name and bind to the entity by joint name.
- **Prologue:** `train-wreck-climb` plays `idle-00-car-a`, `idle-00-car-b`, `idle-00-undercarriage` and `idle-00-ladder` (10.07 s), the 1.2 s `drake-platform-drop-door` and the single-frame `broken` pose. Props hold the last frame of a finished animation, including its collision skin and root relative to a moving parent. The player continues from the scripted pose when control returns. Concurrent animation waits that already completed can deliver their events before a sibling track changes state.

## Scripted cameras

- **`camera-enable`:** `(camera-enable 'cam-name …)` selects a camera spawner (`cam-railing-center-intro-1`). The camera looks along the spawner's local +z: from the climb start camera, +z points at the player's spawn with a dot product of 0.996. Up is local +y, and the spawner's `fov` property (75–110 in `train-wreck-climb-fg`) is horizontal.
- **Release:** `camera-disable` / `camera-abandon` / `camera-disable-all` return to the follow camera. In `train-wreck-climb` the intro camera is released right after it is enabled.
- **Camera animations:** `(camera-animation-enable name clip blend)` (`DcCameraAnimationEnable` → `sub_366730`) keeps up to 10 named camera animations (64-byte records); a running one keeps its phase, and the scripts call it every frame while it should run. `camera-animation-disable` (`sub_364550`) ends one. The clips are in the level's `camera-…` actor package (`camera-train-wreck.pak`: `camera-train-wreck-treadmill`, `-exterior-small`, …); their camera channel is raw channel `0x306c3455` (no string with that id is stored): per frame `[fov°, ?, ?, quaternion, translation]` (components 7) or `[quaternion, translation]` (components 6). They loop and offset the active camera in camera space, relative to their first frame; that application is inferred. `sub_36624C` beside them is a separate procedural shake.
- **Object-relative cameras:** camera spawners parented to a moved object (the `cam-car-b-…` cameras of `train-wreck-car-b-1`) follow its pose like other child spawners (below). `camera-local-space` (in `ss-sham`, `ss-train`, `ss-warzone` only) is not implemented.

## Foreground (art-group) meshes

Art-group meshes use the same descriptors as level geometry (above); their `vis_sphere` tags (`TAG_VEC4`) bound the model, and spheres of animated objects cover their motion. Skinned player models carry no `JOINT_HIERARCHY`; they bind to the `proto.pak` rig (230 joints), whose `idle` clip the player renders.

## Spawners

Spawner (+0x40) points to a parent spawner; locators of children are in the parent's frame. Children follow their parent object when it moves: script root motion places `train-wreck-car-b-1` about 1.1 m from its spawner (`idle-00-car-b`: `apReference` holds the inverse of the spawner rotation exactly, `align(0)` a further 0.67 m), and its rail, seats, shimmy rails and child cameras keep their spawner offsets from it (`child = parent now · parent spawner⁻¹ · child spawner`). The player stands and hangs on such bodies and rides their motion. Flag 0x40000000 is set on continue points, companion placements and cameras and is treated as no-auto-birth; the flag test in the ELF has not been located.

## Collision and climb edges

`src/collision.rs` documents the layouts. Art groups carry `COLLISION_DATA_FOREGROUND` (Havok 6.1 packfiles bound to joints, so the bind pose places them in the art-group frame); levels carry `COLLISION_DATA_HAVOK_BG` triangle subparts in the render meshes' metre space. PAT bits 0–5 are the surface type; the flag bits come from the name table at EBOOT 0xd6c9e0. Climb edges are built offline: levels store them in `FEATURE_DB_2`, props behind their collision wrapper (+0x10). `train-wreck-car-b` reads 2,697 collision triangles (extents −2.50…2.52 × −0.17…5.76 × −12.44…13.58 m), 438 edges and 132 corners; the `train-wreck-climb-fg` level holds no edges, its prologue edges belong to the car's props. Packages without native collision fall back to their render triangles for the viewer's ground.

## Material layering

`src/rsx.rs` decodes RSX fragment programs. The shader table is `MATERIAL_TABLE_1` +0x1c; each program stores its size at +0 and its microcode at +0x10, with instruction words half-swapped. Passes bind texture units through their parameter table at pass data +0x14: 16-byte records `{u16 register, u16, u32 class, u32 value, u32 name}`, with the count in the low half of word 2 and names in a package string pool. For a sampler record (class low half 0x0202), +0 selects the texture unit and +12 selects the material sampler index. Several units can reference the same sampler. Class 0x0201 binds global buffers: the light pre-pass on 12/13 and the screen shadow. In `rock-to-snow`, rock is unit 2, mask unit 0 and snow unit 3. The recogniser follows weights as affine sums of the world normal's y (`TEX2`, from `v2 · c[8…10]`), the vertex mask (`COL0.x`, attribute 0x15) and texture channels, and finds two-layer blends:

- **Slope:** `mix(top, side, saturate(1 − n.y))`. `trnwrk-snow-mod-cliff-cheap` puts rock under snow on the same UV (`TEX0 = v1.xyxy`). The `cliffwall-snow` and `snow-boulder` programs use a computed light grey on top (0.5 plus three saturated terms in gamma space). `trnwrk-tree-bark-cheap` carries snow on its bark.
- **Height mask:** the side layer is weighted `saturate((mask.g − (1 + s)·m + 2s) / 2s)`, with `m` the vertex mask and `s` = `g_fBlendSoftness` (0.1). It appears in `trn-wide-mountains-snow/rock-to-snow`, 13 `ice-cave-temple` materials and the `menu-temple` gold and plaster blends.

Shading follows the native passes: diffuse light from the pre-pass and probes, with specular only through a `…-spec-mask` sampler, so materials without one reflect nothing (the shared PBR environment reflection is off for them). The first non-placeholder `…-normal` sampler perturbs the normal; DXT5 normal maps hold X in alpha and Y in green (mean channels `(0, 136, 0, 139)`), DXT1 ones XYZ in RGB. Water binds an environment reflection map (`…-env-reflection`, 128² lat-long) that its program adds at 0.6 along the reflection vector over the scrolling colour; here a smooth specular reflects the environment instead.

The title gold's main pass (shader 34 in `menu-temple`) interpolates two half vectors formed per vertex from the normalized view vector, geometric normal and sun direction. FP 0x0310 and 0x0380 take their saturated dot products with the shading normal. The log–multiply–exp pairs at 0x03e0 and 0x0460 raise both to the material exponent (194.5). The directional lobe multiplies the sun contribution and the other multiplies the placed light with an additional ambient-occlusion factor. Both have scale 1.33 on the six gold materials. A seventh material, `tmp-entry-statue-bag-of-kittens/01`, binds the same programs with scale 1.32. At 0x0410 and 0x04d0 units 5 and 4 supply the green-channel specular masks for the upper and base layers. The same height blend mixes both specular and albedo layers. All six title gold materials bind both units to their own sampler 4. The vertex and fragment instruction streams select the shared `layered_blinn` material. The normal prepass (shader 35) binds its sole normal map on unit 1. Instructions 0x0020–0x0120 convert the red and green samples to signed XY, reconstruct positive Z with a square root and normalize, including for BC1-encoded maps. The screen-light input uses the shared renderer's shadow evaluation. The tangent basis is regenerated from positions, normals and UVs.

Pass 5 holds the albedo alone. Materials whose pass 0 binds none (`snow-ground-main-noblend`) take it from there.

## Hanging and climbing

The hang and climb clips locate the edge by `apReference` relative to `align`: with `AP = align(0) · apReference(0)`, the root stands at `edge · AP⁻¹ · align(t)`, where the edge frame has +z into the wall (against the edge's wall normal) and +y up. `ledge-grab-idle-hurt` holds the edge 1.53 m above and 0.5 m ahead of the root. The chest step (`ledge-grab^ledge-grab-chest-hurt`) ends, and the knee step (`ledge-grab-chest^ledge-grab-knee-hurt`) begins, with the root 0.6 m below and 0.34–0.37 m behind the edge. State flow from `anim-player.bin`: requests `ledge-shimmy-left`/`-right`/`ledge-grab` from the hang; `ledge-climb-up` → `ledge-climb-up-2` (`auto`), whose `idle`/`run` requests lead to `climb-onto-1-75m^idle`/`^run` and then `idle`/`run` (`auto`). The PPU controller that issues these requests and its edge queries (`sub_4FC568`) are not decompiled. Here a continue spawner within 0.3 m of an edge starts hanging (the spawner marks the grab point; `continue-player-climb-1` lies 0.11 m from `trn-wrk-rail` edge 7). Shimmy root motion slides the grip along the edge and across its `prev`/`next` links. The climb is offered when a standable surface lies within 0.35 m of the edge height 0.45 m beyond it. An airborne player grabs an edge within 0.45 m of the hang reach that faces it. The reach, offer and grab distances are not native. Jumps between edges (`ledge-jump-begin` → `-mid` → `-end`, `auto`) use clips the EBOOT names directly (`ledge-jump-up-short`/`-long`, `-right-short`/`-long`, …). Their `apReference` locates the target edge, 2.43 m (short) or 3.90 m (long) above the root at the start, against 1.53 m in the hang. Here the tree's default clip plays, and the root eases from the hang to the target edge's hang over 0.9 s.

## Render settings

`src/render_settings.rs` documents the layout. `render-settings.bin` holds 238 `render-settings-2` records named `*AREA-render-settings-NN*`. Its `render-settings-menu-entries` lists every field as `{":name", offset, type, step, step, min, max}`, in groups for lighting, shadow, fog, wind, sky, post and tonemap. The EBOOT's writer (`sub_123C1C`) places lighting at 0, post at 0x440 and tonemap at 0x4b0. Trigger regions select a record with a `render-settings` entry, and cutscenes use `set-render-settings` (`scenes.bin`). The tonemap group holds Hable's constants, a light range of ±4 stops, an adaption time and a key, `tonemap-manual-exposure-value`. Two records differ sharply:
- `*menu-temple-render-settings-01*`: key 0.052, shoulder 2, toe 0.75, bias −2.6;
- the train-wreck records: key 0.4–0.7, shoulder 0.42–0.6, bias 0.5.

Render-settings regions belong to the `camera` category (0x89335b6e) and are tested at the camera's eye. The prologue's `regiongroup-train-wreck-climb-states-1` selects `#f8cd5e96`. The native exposure method at record +0x4B0 is separate from the filmic bias: method 0 is manual (PPU `0x7BB020`, gain `2^EV` from +0x4BC), with no automatic luminance adjustment. Nonmanual modes 1/2/3 are not fully mapped and still use approximate automatic metering. See the controlled courtyard HDR readback. The area's Hable curve remains unchanged, and the probe scale (2) was fitted on the menu. Regions that pick their record by script lambda (`train-wreck`) are not evaluated. The writer prints `:fog` from 0x1b0 and `:sky-fog` from 0x3d0 (an earlier reading of 0x3d0 as the fog took the sky fog). The fog writer `sub_7587F8` turns the group into a Gaussian fog: opacity `density·(1 − exp(−(max((w − start)/range, 0)·max(1 − (y − height-start)/height-range, 0))²))` at view depth `w` and height `y`, with `density` applied only when the multiplier is at least 1; colour is linear (the menu temple's (2.6, 2.75, 1.5), start 10 m, range 25.7 m, density 0.2, a negative height range that thickens the fog upward). It maps to the shared fog's Gaussian model (`FogModel::Gaussian`: density 1/range, height falloff 1/height-range, negative allowed) with eye distance standing in for `w`; the floor-fog term `exp(−h²)` (`floor-fog-height-start`/`-range`) is not applied. Particles drawn additively are attenuated by the fog instead of taking its colour, as the godray program does (`colour × (F·ρ + 1 − ρ)`).

## Particle effects

`src/particle.rs` documents the descriptor layout. Trigger regions name the area's particle DC module with a `part-module` entry (`menu-temple-ingame10` → `part-menu`, `train-wreck-ingame10` → `part-trainwreck`, `part-trainwreck-climb`), and `PartSpawner` spawners place an `effect-group-desc` by its `particle-group` string, with `color` and `effect-scale` (vec4, property type 8), `alpha` and `sprite-scale` tags (`sub_7616E8`). Each `particle-effect-desc` (version 8) holds looping cubic curves, ramps (step, linear, ease-in, ease-out, cosine), an attribute table, a spawn and an update program for the 23-operation interpreter of the SPU particle job (`sub_12E0`, the RNG `rng·0x6255 + 0x3619` restarted from each particle's seed), the emission (+0xc8, a burst count with flag 0x4, otherwise particles/s), the render orientation (+0x4c: 0 camera-facing, 1 about spawner Y, 2–4 velocity, 5/6 the spawner's YZ/XZ plane, 7 its frame) and the emitter shape (+0xec: point with a lifespan mode, or a volume). Materials are `particle.pak`'s `MATERIAL_TABLE_1` (+0xc count, +0x20 records, record +0x18 `StringId`; pass data +0x30 the colour blend factors, +0x34 the alpha factors). Float parameters at or above 2⁶³ reference ramps and above 2⁶⁴ curves. Every descriptor of the 61 installed particle modules translates (`examples/particle_effects --check`). The menu's light shafts are 1-particle infinite planes (`menu-godray-barndoor` 8.5 × 16 m about ±1.2 m offsets; `-skinny-hres` 0.63 × 10.5 m), the dust 14 particles/s for 3–10 s, 0.03 m, from a 2.0 × 0.4 × 2.3 m box.

The menu shaft material `godrays-fog/default` (0xd9a5e9e2) uses RSX pass 0, shader 0x1e. Its RGB is the sRGB-decoded diffuse times the interpolated vertex RGB and fog transmittance. The six scrolling world-space `fog-trans` taps, opaque-depth fade and vertex alpha feed the separate alpha output. Both blend operations add source and destination with unit factors. The particle build job (image 0xbb8900, file offsets 0x5ed4 and 0x6068–0x6250) scales and packs the four vertex channels independently. The quad twists its two scaled basis vectors in the placed emitter frame, including when the particle centre is already in world coordinates. Dust uses shader 0x23 and factors `ONE, ONE_MINUS_SRC_ALPHA`. Its vertex alpha comes from render map 5, destination 4, channel 3: the eight-byte binding selects ramp 3 although the named `alpha` attribute has no slot. The dust fragment program emits zero output alpha; its visible brightness still follows the render-map ramp.

The cull job reads the pass from the low nibble at descriptor +0x48 (SPU 0xdc64–0xdc8c). Pass 3 resolves per particle by Euclidean camera distance into buckets 0, 1 or 2 (0xe078–0xe100). The active render settings supply mid and far thresholds at +0x49c/+0x4a0 through PPU `sub_76A230`; the temple values are 10 and 50 m. The sort job reads the same nibble (0x1b28–0x1b58). All six menu shaft types request pass 3; dust requests pass 4. PPU `sub_6B2B8` draws the low-resolution buckets before pass 4 and composites them once with `post-56.pak`'s `levels/post/particle-techs/Default`, RSX shader 0x92, factors `ONE, ONE_MINUS_SRC_ALPHA`. Source RGB remains independent of coverage. The adapter applies the six `fog-trans.g` world-coordinate samples (material scroll 0, 0.075, 0; scale 0.35) and renders the title shafts with independent additive RGB. An experiment applying the shared full-resolution coverage composite to these shafts exposed dark quad boundaries against the temple. The native low-resolution target's per-material channel writes and prior contents require further evidence before enabling it on this material. The original adaptive lower-resolution targets and depth-directed upsampling, the exact radial soft-depth factor, floor fog and the random dust atlas frame remain open.

## Navigation, splines and cover

`src/nav.rs` documents the layouts. `NAV_MESH_1` meshes hold up to 255 clockwise (x, z) polygons with per-edge neighbours, a lookup grid and links that pair meshes by `StringId` (a link polygon copies the partner's pre-link polygon). The path search follows `NavControl::PathFindPs` (`sub_2AEF88`): `FindPoly` with a 2 m vertical tolerance, A* with successor nodes at the closest point of the shared edge, `g + |step|`, `h = |goal − p|`, 300 open nodes. `ice-cave-temple-ingame10`'s rescuer route `ict-rescuer-5a` → `continue-rescuer-…-cp-2` is 15.13 m. `SPLINE_TABLE` records are uniform Catmull-Rom (linear with flag 2 or two points, closed with flag 1), lengths by Gauss–Legendre quadrature and 31-entry arc tables (`sub_36480`); `train-wreck-climb-fg-ingame10`'s curved splines measure 5.748, 2.954 and 13.795 m as stored. Their points are in the level frame and follow a moving parent spawner. Cover points come from `FEATURE_DB_2` corners at login (`sub_197F10`). `LEVEL_OFFSET_1` (level +0x20) offsets nav meshes, splines, features and collision; the installed train-wreck and menu levels store zero, `ice-cave-temple` (0, 0, −300).

| Native | PPU | Semantics |
|---|---|---|
| `spline-locator-at-distance` | 0x1666f8 | `(spline, distance)`: a locator at the point facing along the tangent |
| `spline-distance-locator` / `spline-distance-spawner` | 0x165be0 | `(spline, locator/spawner)`: arc distance of the closest point (sampled here) |

## NPC agents

The NPC natives (PPU 0x221000–0x22E200, `src/ss_npc.rs`) look the NPC up in
the NPC manager (`sub_1E2968`, live NPCs only); without a name they use the
calling process. Failures print the original message and return 0. State
lives in `src/npc.rs`:

| Native | Native field / rule |
| --- | --- |
| `npc-set-accuracy-multiplier` | Npc +0x26E4 (default 1.0); returns 1 when found |
| `npc-enable-shooting` / `npc-set-shot-damage-multiplier` / `npc-set-zone-update-method` / `npc-disable-flinch` | `m_pConfiguration` (+0x2660): +0x30 bit 29 = shooting disabled, +0x38 float, +0xCC word, word 0 bit 58 cleared |
| `npc-add-skill` / `npc-remove-skill` | configuration +0x20 bit mask |
| `npc-set-in-combat` / `npc-set-preoccupied` / `npc-in-combat?` | `m_pKnowledge` (+0x2664) state +0x1450: 4 combat, 1 preoccupied (`sub_1D6580`, `sub_1BB62C`) |
| `npc-override-contact-status` | argument 0/1/2 → contact status 1/2/3 (`sub_1D6748`) |
| `npc-prefer-target` | knowledge +0x1190 |
| `npc-set-demeanor` | 1 and 2 select those demeanours, others 0 (`sub_1A3EE4`) |
| `npc-set-zone-*` | two 32-byte zones at Npc +0x2680: radius +0, y-threshold +4 (absolute values); a marker spawner's tags 0xA28A0AEC/0xAC43D55D apply when ≥ 0 and set update method 3 |
| `npc-set-can-die` / `npc-set-can-be-hit` | health component (+0x15C) vtable +0x4C; can-be-hit also sends `ignore-all-fire-no-blood` with the inverted flag |
| `npc-set-ignore` / `npc-mark-as-defunct` | targeting bit 14 / Npc +0x1858 bit 42 |
| `set-object-faction` | factions 0–11; others are invalid (`sub_85A40`) |
| `npc-is-player-in-front?` | player within 2 m and unit offset · forward ≥ 0.5 |
| `broadcast-event-to-npcs` | event and arguments to every manager slot's process |
| `npc-move-to-spawner` (npc spawner [motion] [goal]) | motion 0 walk, 2 sprint, else run (codes 1/5/3); goal 1 stop-and-face, 2 continue, else stop; the spawner's 0xA28A0AEC tag is the arrival radius |
| `npc-move-to` (npc point [motion]) | run by default; both fail "off the nav mesh" without a nav path |
| `npc-turn-to`, `wait-npc-bind`, `npc-unbind`, `npc-use-scripted-ap`, `wait-npc-leave-scripted-ap`, `npc-use-closest-cover` | orders of the scripted skill (skill 2, `sub_2A10B0`); the AP spawner must be of type `action-pack` |

The `wait-` forms suspend the track until the order completes. Speeds,
turn rate and the immediate bind are not native (the skill moves by clip
root motion).

## Player and utility natives

| Native | Native rule |
| --- | --- |
| `player-disable-brutal-melee`, `set-player-invincible`, `player-force-light-combo-tutorial`, `set-player-infinite-ammo` | script settings (`sub_15F480`/`sub_15F8AC`, priority 100) ids 0x8E83955A, 0xA707046C, 0x0892FFA1 and the variable at 0xF5041A; an override lives 9 frames after each call (`sub_15E628`), so scripts repeat them per frame. `Runtime::setting` reads them |
| `player-has-weapon?` / `give-player-weapon` (weapon [ammo]) | the inventory at player +0x388 (`sub_2CE6D0`); ammo −1 is the weapon's full load; giving a held weapon only sets its ammo |
| `player-in-state?` | asks the player process (event 0x27807427) for its state class; the controller reports `Normal`, `Falling`, `Edge`, `EdgeClimbUp` or `JumpAcross` |
| `player-in-combat?` | the global combat flag (`sub_7E8748`); here any NPC in knowledge state 4 |
| `kill-player-no-anim` ([ragdoll] [death-cam] [delay]) | defaults false, true, 1/15 s; returns 1 with a player |
| `player-set-prone-mode` | the prone settings record (player +0x2190) |
| `get-joint-angle-diff-from-bindpose` | degrees (× 57.29578) between a joint's local and bind rotations |
| `jump` (label) | sets the track's next entry to the label's (`sub_7DACBC`); the lambda continues |
| `wait-until-frame` (frame) | waits until frame/30 s after the state began |
| `group-count` / `group-at` | entity groups; the built-in groups 0x37665F0E, 0xFE8E71E9 (type 0x88DBCF2F), 0x49E5675B (Villager), 0x1A4EB1EF (0xD86D38AA), 0xAB7A1939 (Soldier) and 0x26D8AC33 (all) count live NPCs (`sub_A0E58`) |
| `string<-string-id` / `print-symbol` | the `StringId` table name; ids it lacks read `(#f)`, a null id `(null)` |
| `get-difficulty` | the profile's difficulty (+0x1DE0; 2 in multiplayer); 1 by default |
| `random-integer` (n) | ⌊random-float × n⌋ |

## Object natives

`src/ss_object.rs`. A process name stands for its spawner and `self` for the caller's.

| Native | Native rule |
| --- | --- |
| `wait-spawn-entity`, `spawn-entity-at` (name locator), `wait-spawn-entity-at` | `sub_150008`; spawning completes in the frame here, so the wait forms do not suspend |
| `entity-auto-spawn-once` | the spawner spawns once (`sub_7E5CC`); 1 when it exists |
| `select-best-schema-spawner` (spawner index) | the existing spawners named by tag `schema-spawner` (hard/crushing lists 0xD25696B0/0x931A2C11 only in multiplayer), `index` modulo their count |
| `make-inert` | the caller's object stops (vtable +0x94): no collision, no script clip |
| `look-at-object` (character target attach [blend]) / `clear-look-at` | 1 when both objects exist |
| `set-mesh-visible` (object mesh on?) | exactly three arguments |
| `camera-shake` (type amount [name]) | 0x94F866AC stops shakes, 0xCF489DC4 a procedural shake (`sub_36611C`), `grenade-shake` plays camera clip 0x7F36E1FE (`sub_3669C8`) |
| `set-collision-layer` | the layer index of the name (`sub_377F48`) |
| `get-object-health` | breakables 0x8B7D6F1A: hit points / maximum; characters: health component vtable +0x3C; `RailVehicle`: +0x1B4 |
| `set-animation-speed` (object speed [layer 6]) | event 0xAF4A581F; the played clip time stays continuous |
| `spline-activate` (spline on?) | flag bit 61 marks the spline inactive; 1 when found |

Further natives: `enable-`/`disable-nav-blocker-object` and `block-`/`unblock-nav-poly-under-object` set the blocked flag (0x02) of the nav polygon under the object (`sub_F44D0`, `sub_F4348`); `remove-`/`regenerate-cover-action-packs-from-object` (`sub_F8B80`, `sub_F94A0`); `disc?` compares the `-disc` command-line id at game state +0x1DA0 (unset on the retail disc, so `e3` is false); `is-fma` reads the flag byte +0x1DC5; `sub_15F480(owner, variable, value, priority)` overrides a setting variable: `allow-camera-cut-compensate` has its own owner sid (0xFAA7265B, the key here), while `set-ragdoll-flow` and `player-force-hard-land` share the owner `script` (0x4D95EDB1) and are keyed by their variables 0xE14CB0 and 0xF504F1 (the hard landing holds for 9 frames and makes the next fall landing `fall-land-hard-*`); `weapon-set-reset` copies the 80-byte `weapon-set` `*player-starting-weapons*` (four 16-byte slots `{name, weapon, ammo, 0}`, `player-settings.bin`) over the saved set (`sub_7E84CC`), which here replaces the inventory; `game-task-graph-login` logs a graph in (`sub_7E4518`); `update-task-menu` marks the chapter menu for rebuilding (`sub_7EC0F8`).

## Dialogue

`vox.bin` (`src/vox.rs`): `vox-info` records (0x30 bytes): +0x00 id, +0x18 the default speaker, +0x20 track count, +0x24 tracks. A track (16 bytes) is `{speaker character, flags, line count, lines}`, keyed by a character (`drake`, `soldier-a`, …) or `any`; a line (24 bytes) is `{name, 0, 0, flags, id, flags}` naming `sound1/speech/english.psarc/<name>.xvag`. 24,311 of the 24,330 line names on the disc resolve to files (19 are empty).

`say` (object vox [distance] [distance] …) posts event 0x13011B9C to the object's vox controller (`sub_14E790`) and returns 1 when it plays; `wait-say` also waits for the line to end, or one second when nothing played (`sub_14EBD8`). `stop-speaking` (event 0x6F437411) and `is-speaking` (event 0xEC6D8062) need an existing object; `say-pre-roll` takes exactly two arguments (`sub_32B5A8`). Lines play through the host's voice bus: XVAG PS-ADPCM converted to WAVE, decoded by the host's audio workers.

## Sound effects

`src/sound.rs`. `audio.bin` records of type 0xEE0BFF2F are `{id, Scream name, flags, class, …, half-float parameters}`; `play-sound` (name [volume 1] [pitch 0]), `play-sound-at-position` (name point [volume] [pitch]) and `play-sound-at-joint` (name object joint [volume] [pitch]) start a sound process for the record (`sub_138650`) and return its id; `stop-sound` (id) ends it (`sub_7092F0`, `sub_7095F0`). `set-mixer-override` selects a mixer snapshot (`sub_2F04B8`); `cache-sound-stream` prefetches a stream (`sub_2FA2E0`); `sync-audio-meta-data`/`sync-vox-meta-data` reload the tables (`sub_3037B8`, `sub_32FD08`).

Scream banks (`sound1/banks.psarc`): `{3, section count, (offset, size)…}`; section 0 is the `SBlk` block (magic stored `klBS`, version 4), section 1 the samples. `SBlk` +0x14 sound count, +0x18 grain count (high half), +0x1C sounds (12 bytes: volume, …, +4 grain count, +8 first grain offset), +0x20 grains (8 bytes: `command << 24 | data offset`, delay), +0x34 grain data, +0x38 name table (`{bank name[8], buckets, strings offset}`, then 16-byte `{string:u32, hash:u32, bucket-head:u16, next:u16, sound-index:u16, pad:u16}` per sound). Grain command 1 plays a tone: 24 bytes ending in the sample offset and size; command 5 plays another sound — by name when the word at +0xC is −1 (name at +0x14), else by the index in byte 8. Tones are raw PS-ADPCM (VAG loop flags 0x04 start, 0x02 repeat) or MP3 behind a 0x80-byte header `{1, codec 3, …, +0x0C rate 48000, …, +0x34 data size}` (MPEG-1 Layer III, 48 kHz, 288-byte frames).

On the disc, 182 banks hold 4,792 sounds and 12,806 tone grains (2,297 MP3). Of 3,966 audio records, 3,373 name a bank sound. The sound index at +12 forms a permutation in all 182 banks; in hud.bnk, +8 has 232 distinct values for 359 sounds.

The bank tone `hud.bnk/drake-impact-foot` carries extended PS3 VAG predictor indices 5, 6 and 9 in ordinary frames. All eleven extra indices (5–15) occur before the end marker somewhere on this disc. Flag 1 ends playback after the final samples; flag 7 is a silent pad. The shared decoder represents the extended coefficients in units of 1/256, retaining its existing rounded accumulation. [Extended predictor table and frame semantics in vgmstream](https://github.com/vgmstream/vgmstream/blob/025860b137a392e017942c078161b67a25bdc016/src/coding/psx_decoder.c).

Player animation effects use the ARTGROUP_DATA pointer at +0x10 in `proto-eff.pak`. A clip table contains triples of clip SID, cue count and cue pointer (PPU 0x7C624). Each cue contains the effect SID, authored frame, tag count and tag pointer (0x7C5E8–0x7C600). The on-disk count includes the frame already stored in the header. Tags such as name, joint, volume and type occupy 8 bytes apiece. The installed config has 244 mesh audio profiles (`mesh-audio-config.bin`). The dispatcher at 0x30CBF8 passes direct sound IDs through, formats gear sounds from the mesh gear prefix, and uses 0x30B0E8 to combine the character prefix, contact name, PAT surface and mesh suffix for foot and hand effects. The adapter follows the presenting player's primary clip across authored 30 Hz cue frames and self-loops. Its contact probes use the support or held edge; articulated per-joint contact and the original blend-limiter policy remain unverified.

## Vehicles

`src/vehicle.rs`, `src/ss_vehicle.rs`. The tank natives are registered at run time (`sub_83BF50` calls `sub_1538C0(slot, &opd, "DcTank…", script name)`; `native_names.rs` now carries these addresses) and post command events to the tank process through `sub_83AED4`, which checks the argument count against each native's range (`tank-teleport` 2, `tank-30cal-fire-at-location`/`-object` 2, `tank-30cal-cease-fire` 1, `tank-move-tracking-object` 3–6 `(tank object min max speed accel)`, `wait-tank-move-to` 2–4 `(tank position speed accel)`, `wait-tank-fire-at-object` 2–3 `(tank object pause)`). Tank hit points are process +0x1040 and their maximum +0x1044; `tank-set-health` clamps (`sub_832808`) and 0 destroys the tank (vtable +0x118). The helicopter natives find the heli process (`sub_808BC0`) and write: aim point +0x240 (radius) with the object handle +0x244/+0x248 cleared; target object handle +0x244/+0x248 (default `player`); firing state +0x2EC and enable +0x2CC (both default true); MG stats burst +0x2E4 (20), spread +0x2D8 (0), +0x2D4 (1.0), +0x2DC (5.0); base pitch +0x31C in radians from degrees. `heli-enable-wind` is script setting 0xC28245EB held 30 frames. The tank aim and fire natives are `sub_83AED4` commands with their argument ranges and events: `tank-aim-forward (tank)` 1 / 0x1348E62B, `tank-aim-at-location (tank position)` 2 / 0x9F55DAFF, `tank-aim-at-object (tank object)` 2 / 0x1583C2B2, `tank-fire-at-location (tank position [pause])` 2–3 / 0x62B2F34F, `tank-move-to (tank position [speed] [accel])` 2–4; the wait forms (`sub_83B6C0`) take the same commands (the fire form 2–4 arguments) and end on event 0x6E9B6EF2. `tank-fire (tank)` needs exactly one argument and sends event 0xD310256D. `in-front-of-tank? (tank object)` compares the object's offset with the tank's forward axis. `heli-fire-missile (heli target [delay] [flag])` launches through `sub_803D10`; its wait form also waits for the missile. `heli-animate-gun` and `heli-set-hover` (heli [on]) set flags +1133 and +1132 (default on).

## Game-state natives

`src/ss_misc.rs`: `spawn-explosion` (locator type …, `sub_EE608`); `c-spawn-npc` (spawner [at-spawner], `sub_80E00`); `npc-collect-one` culls one NPC when more than ten live (`sub_2231A8`); `grenade-director-enable`/`-disable` (player +0x20B0, single player only); `set-table-shader-material-values-param` (table t) blends each 20-byte `{material, parameter, components 1|3, from, to}` entry to `(1 − t)·from + t·to` (`sub_145720`); `set-character-wet-mask-value` and `set-state-character-accumulates-snow-from-sky` (+0x4E1) write the character weather object; the journal page is game state +0x1F1C (`journal-set-page` stores page − 1 for pages from 2, `journal-clear-page` −1); `grab-rope` sends the grabber event 0x37DDF093; `hide-hud` sets HUD +0x64D; `spawn-message` (`sub_D45C4`); `kill-all-breakables` (`sub_70F788`).

Further natives (`src/ss_misc.rs`): `set-render-settings` (name [name blend]) applies a `render-settings` record at priority 140 (`sub_12A7D0`) or a field-wise blend of two (`sub_127BA4`), returning 1 when the records exist (the lookup table is 0x30DD9F2D, or 0x9EC6D522 while an FMA plays); `set-render-settings-defaults` returns to the regions' choice. `from-ups` (value dt) is `value·dt` (PPU 0x2DB580) and `from-ups-no-dt` multiplies by the frame time (`sub_46938`). `fma-request-part-module` loads a particle module (`sub_76CFC0`); `kill-part-spawner` needs a `PartSpawner` (0xA51C3C09) and sends it event 0x188467CC. In single player `sub_4466F4` (network game) is false, so `net-is-host` and the coop id/task natives return 0. `event-sender`/`event-sender?` read the sender of the event being handled (`sub_84DF4`, `sub_846A8`); `get-state-time` counts 1/300 s ticks since the state began (`sub_7D7318`); `wait-until` waits until that many seconds into the state; `get-self-id` is the `self` object's id word (+0x4C).

### Particle motion

The spawn and update programs never write `posX..Z`/`velX..Z`: birth velocity comes from the emitter shape and motion from the force nodes, integrated by the SPU update job. The shape and node fields are Maya emitter and field attributes exported in order. Point shape (`#1d9d708e`): +0x04 mode (0 omni, 1 directional), +0x30 direction, +0x40 speed, +0x44 speed random, +0x48 spread (fraction of 180°), +0x4C/+0x50 minimum/maximum distance. Volume shape (`#aee75cf5`, read by the SPU function at 0x7B38: a vector at +0x40 and seven curve-capable scalars +0x50..+0x68): direction +0x40, speed +0x50 (a multiplier — 561 volume emitters keep the Maya default away-from-centre 1 with speed 0 and stay still), speed random +0x54, away-from-centre +0x58, away-from-axis +0x5C, along-axis +0x60, around-axis +0x64, random direction +0x68. Nodes `{kind, 0, magnitude +0x8, …, max distance +0x10 (−1 unlimited), position +0x20, …, direction/frequency +0x50}`: kind 2 drag, 3 gravity (9.8 along (0, −1, 0) on the disc), 5 radial about a position, 8 turbulence (+0x50 frequency). The menu dust has speed 0 and moves by drag 3, gravity 0.5 along (0.2, −1, −0.2) and turbulence.

## Combat

`src/combat.rs`. `weapons.bin` maps weapon names to `weapon-def` records: +0x28/+0x2C/+0x30 the fire, reload and empty sound names (`p-fire`, `ak-fire`), +0x34 the weapon art group, +0x50 the shell-ejection effect, +0x54 the shell sound, +0x8C the muzzle-flash effect, +0x08 automatic, +0x0C class (0 pistol, 1 rifle, 2 shotgun), +0x14 seconds between shots, +0x18 clip, +0xE0 bullet, +0xE4 pellets, +0xE8 pellet spread (degrees). `ai.bin` maps archetype names (the spawner tag `archetype`, e.g. `medium-mg-burst`) to `ai-archetype` records: +0x10 vision range, +0x14 class name, +0x18 damage class (`light-class`, `medium-class`, `heavy-class`, `armor-class`, `sla-class`, …), +0x3C hit points, +0x50 `ai-weapon-skill` (+0x00 weapon, +0x28/+0x2C pause between bursts, +0x30/+0x34 shots per burst). `damage-settings.bin` `*weapon-damage-settings*` maps weapon → damage class → boxed `int32` hit points per bullet. `dda-settings.bin` holds `{low, mid, high}` triples per difficulty (normal 2.5/5/8). On the disc: 42 weapons, 133 archetypes, 83 weapon skills, 349 damage entries. Other soldier spawner tags: `character-variant`, `starting-gun-state`, `combat-behavior`, `starting-demeanor`, `vision-set`, `patrol_route`, `investigate-radius`, `collision-settings`, `prop-set`, `inert`, `DontAllowHide`.

### Feature flags

The debug printer `sub_62EC50` names the feature flag bits. Edges: `EdgeNoSwing` 0x1, `EdgeCanStand` 0x2, `EdgeCanHang` 0x4, `EdgeResistWalk` 0x8, `EdgeCanUseLowCover` 0x10, `EdgeLadder` 0x20, `EdgeNoJumpAim` 0x40, `EdgeForeground` 0x2000, `EdgeLoop` 0x4000, `EdgeDummy` 0x8000. Corners: `CornerHandPlaced` 0x1, `CornerLowCover` 0x2, `CornerCanStepOut` 0x4, `CornerPeekLeft` 0x8, `CornerPeekRight` 0x10, `CornerPeekOver` 0x20, `CornerNoPlayer` 0x40, `CornerForeground` 0x2000, `CornerIsActive` 0x8000. (The earlier reading of corner 0x20 as wildfire cover was wrong: it is peek-over, i.e. low cover.)

## Water

`WATER_DATA` package items (`src/water.rs`): +0x4 count, +0x8 records of 0x70 bytes: +0x1C surface plane normal, +0x28 plane constant (`n·p = d`), +0x2C bounding box minimum, +0x38 maximum. `dig-02-ship-water` holds six bodies (the first level at y = −103.5, the second tilted, normal (0.038, 0.999, −0.0096)).

## HUD

`hud-settings.bin` holds 32 `hud-button` records (`src/hud.rs`): `{x, y, w, h}` floats on the 1280×720 screen, +0x28 a text catalog key (`EXPLOSIVE_1`, `HINT_HOLD`, `OBJECTIVE`, …), +0x30/+0x34 text offset, +0x38 RGBA colour, +0x48 an array of material paths (`general/hud/buttons/circle-button-pulse-small/Default`). The materials are in `pak22/hud.pak` (`MATERIAL_TABLE_1`, lowercase `…/default`): pass 0 holds a colour texture and a grey mask. `display-button-hud` (element) shows an element (`sub_8A26D0`); `hide-hint` clears the hint and sets script setting 0x01827BE9 (`sub_14209C`).

## Splines, trains and rail vehicles

`src/follow.rs`, `src/ss_rail.rs`. Game objects that can track splines hold a tracker at object +312 (`sub_71124C`): `set-spline-follow-speed (object speed [immediate])` writes the target speed +0xD8 and, with the third argument, the current speed +0xDC (clearing +0xD4); `follow-spline (object [spline])` calls the tracker's first virtual with the spline (none detaches); `set-spline-follow-distance` writes +0x38 then recomputes (`sub_16842C`); `wait-spline-distance (object metres)` waits until the object is that far along (no wait when already there or off a spline); `transfer-to-spline (object spline [mode 1|2])` sends event 0xF5157C98; `get-spline-length` is `sub_343FC`. Train cars are process type `TrainCar` (0xDFDDF753): `train-set-speed-mph (head-car mph [immediate])` multiplies by 0.44704 and sets the target (`sub_7F6EE8`) or current speed (`sub_7F6DF8`); `train-set-acceleration` writes +916 on every coupled car (links +1676/+1680); `train-spawn-on-track (spawner car offset [exclusion-region]…)` places the spawner at the car's `train-get-spline`/`train-get-distance` plus the offset unless it falls in an exclusion region (`sub_115EE0`, 0.1 m). Rail vehicles follow rail movers kept by the manager at 0xFE2CDC (`sub_821DC0` by index): a mover's speed is +0x14 (m/s; `rail-set-mover-speed (speed [mover])`), its follow distance +0x1C and followed object +0x20 (`rail-set-mover-follow-distance (metres [mover] [object])`, `sub_8212B4`); `rail-activate-mover (index [spline])` defaults to `main-mover-spline-1`; `rail-set-speed (vehicle fraction [immediate])` takes a fraction of the vehicle's maximum (`sub_80EBA0`, derived from the mover's speed; logged as mph × 2.23694).

## Player settings, pad buttons and player requests

`src/ss_player.rs`. `sub_15F480(owner, variable, &value, priority, …, &extra)` overrides the variable for nine frames plus `extra` ticks; `FLAG_SETTINGS` lists the 26 natives that set a flag variable to true (addresses resolved from the TOC: `player-disable-jump` 0xF504E4, `player-disable-cover` 0xF504EA, `player-no-reload` 0xF5041C, `player-hide-weapons` 0xF50536, `player-disable-roll` 0xF504E9, …). `set-player-max-fall-height (metres)` is a float override (`sub_15F934`) of 0xF5050C, default 8 m; `player-force-aiming-time (seconds)` holds 0xF503FE for `seconds × 300` extra ticks; `set-reverse-jump-enable (on)` writes 0xF50495; `set-reload-pistol-if-empty (on)` writes 0xF5049A persistently (`sub_15F8AC`). `sub_137B28` translates libpad's digital buttons into the bits scripts see: up 0x1, left 0x2, right 0x4, down 0x8, L2 0x10, R2 0x20, cross 0x40, L1 0x80, R1 0x100, square 0x200, triangle 0x400, circle 0x800, R3 0x1000, start 0x2000, select 0x4000, L3 0x8000; `pad-get-info` returns held, pressed and released words in that order. `kill-player` sends event 0xC888CE24 and `fall-to-death (flag value)` event 0x9C13A939 to the player; `set-player-health`/`get-player-health` call the health system at player +348 (virtuals +0x10 and +0x24, whole hit points); `get-player-speed` is the length of the horizontal velocity; `player-turn-to (point)` is `sub_5794C0`; `set-move-mode` selects a `*player-move-modes*` entry (108-byte records, `sub_644BC0`). The start-phase natives (`calc-start-phase`, `-range`, `-max-frames`) match the player's two foot channels (sids 0x14645816, 0x219592F1) against the clip (`sub_4F5468` → `sub_4F4DD0`).

## Further NPC and object natives

`set-object-health (object fraction)` sets hit points to `fraction ×` the health system's maximum (virtuals +0x28, +0x10; NPCs only). `wait-npc-use-closest-cover (npc bound-frame [threat])` queues the cover skill around the required frame, with an optional threat object (22B278 → 29A538 → 299B24; the non-waiting 299C14 shares that writer); `wait-npc-use-scripted-ap`, `wait-for-npc-not-busy` wait on the scripted skill. `translate-y-loop (object speed min max)` moves the object up by `speed ×` the frame time per call and back to `min` past `max`. `attach-flashlight (object joint index r g b …)`, `turn-on-flashlight (object on)` and `kill-flashlight (object)` manage a light on a joint. `shut-up (object [seconds])` stops the speaker and mutes it; `suppress-idle-speech (seconds)` mutes idle chatter. `swap-entity (process spawner)` kills the process's object and spawns the spawner.

## Remaining script natives

Handlers listen for the `Attack` event (0x0539335E; found as the event of the handler blocks whose lambdas call these queries). Attack events carry an attack record as their first argument (`sub_81ADC`: +4 attack type 0–8, +8/+12 the source process handle checked against +0x38, +24 damage); `event-attack-type?`, `event-attack-source?` and `event-object-damage` read it. `make-vector (x y z [w])` allocates 16 bytes, defaults 0 and w 1 (`sub_910094`). `pow-float (x)` is `sub_ABB33C`. `facing-point? (frame frame)` asserts two arguments. `set-rain-state (state)` goes to the weather system (`sub_84F8E0`) and `set-time-to-dry-period (seconds)` to `sub_379244`. The multiplayer natives see no network game in single player (`sub_4466F4`).

## Free ropes

Free ropes are `ProcessFreeRope` (0xAAF85EAD) spawners hanging from the spawner position; the art group names the length (`rope5m`, `rope8m`). Their tags include floats 0xA7527A3B (2.0, 2.5, 5.0 on the disc) and 0xD712F161 (1.0) whose meanings are not decoded. The player's rope states are `free-rope-grab`, `free-rope-idle`, `free-rope-swing-{mid^front,mid^back,front^mid,back^mid}` and `free-rope^jump-long`; overhead bars use `ledge-overhead-swing-enter`, `ledge-overhead-swing` and `ledge-overhead-swing-jump`; wall jumps `wall-jump-ant-90` and `wall-jump-90-long-jump`.

## Hints, wall ropes and events to native processes

`Hint` spawners (process type 0x9711BC65) are native processes. Their tags: `message-type` (the HUD element, `*hud-hint*` 0xD38744BD: the triangle-down button with `HINT_HINT`), `message` (the text key, `HINT_MOVE_PLAYER`, `HINT_X_JUMP`, …), `on-timer`, `display-time-initial`, `display-time-repeat`, `repeat-time`, `repeat-count` (−1 without end), `off-leave-region`, `dpad-activate`, `category`, `vox`, `vox-speaker`, `contextual-look-object`/`-spawner` and `camera-entity-fade-time`. Scripts drive them with events: `turn-on` (0x93F72B34), `turn-off` (0xE31EE130) and `reset` (0xD8B09E0C); `hide-hint` hides the shown one. The same `turn-on`/`turn-off` events switch script dynamic lights (`fx-lit-…`), and `disable-object-features` (0x0CEB848A) removes an object's climbing features. `WallRope` spawners (0xF9CB4287) hang from their position with tags `Length` (0xFDC4BC55, metres), `disable-swing`, `physStartIndex`, `physJointSpacing`, `physStartUnusable`, `physStartInactive`, `spawn-task` and `spawn-sub-task`; `ProcessFreeRope` adds `play-idle-swing-anim`, `grab-dist-from-bottom`, `no-hang-from` and `no-features`.

### Fixed climbing pipes on the overturned train

The train level stores four climbable pipes in `SPLINE_TABLE`. Their type-3
properties hold relocated C strings. The original fixed-rope loader
(`sub_68113C`) reads the geometry type and contact sound. This path selects
`type=fixed-rope` with `sound-type=pipe`. The hand position follows the
active curve by arc distance in its parent's live frame. During the lower
rail break the level script switches from the car's spline to a spline
parented to the animated single-joint rail dummy.

From `ledge-grab`, requests 0x34DE7305 and 0x4B1114E2 enter the two
`ledge-grab^stiff-vine` handovers. From pipe idle the original graph takes
0xFBC9D5E6 to climb and 0x3E0D0961 to slide. Request 0x41C84248 returns
from either to idle. Upward motion comes from the selected climb clip's
`align` samples. The ordinary and injured idle clips have different
`apReference` heights (1.0723 and 1.4066 m). Script class `StiffVine`
identifies the grip. The on-disc registration for
`player-disable-jump-from-edge` at 0xDBEB7C points to PPU 0x672214,
which sets the timed flag at 0xF5042D when the rail region requests it.

## BCAS20097 movie and music playback

The 47 task-film resources in `movie1` use elementary MPEG video and separate
soundtracks. The unlocalized `sce-ndi-logos` mix is in `sound1/streams`. The
other 46 same-stem mixes are in `sound1/speech/english` on this disc.
`start-movie-audio` (0x13C5E0) passes the C string and signed second argument to
0xD919C and returns zero. The helper starts the stream once and retains the
offset at +0x1A0. The movie update at 0xDACB4 reads the audio clock and subtracts
the offset for picture timing. Task entry reuses a matching prestarted voice.
The engine projects the six encoded planes to stereo using their XVAG speaker
roles. The logo and story film mixes put the centre channel on different planes.

The menu subnode points at its audio settings at +0x2C. Slot +0x0C of those
settings selects music-settings record 0x824AFBB3. Records of type 0x40A43830
contain a selection mode at +0, four previous indices starting at +0x98,
and an entry count and pointer at +0xA8/+0xAC. Each eight-byte entry has a
filename pointer and a binary16 dB adjustment at +4. The menu mode starts on
entry zero, `81_UNCH2_NatesTheme`, at −8 dB. Script native
`play-music-stinger` (0x13BA68) passes a record ID to 0x319F78 and returns
zero. Cue selection follows 0x319598. CrySirror uses its own deterministic
random sequence. Native mixer snapshots, layered adaptive transitions and the
exact sub-frame timing of the two scripted flashback handoffs remain unverified.


### Wall-rope traversal (BCAS20097 01.00)

The edge-to-rope requests in `anim-player.bin` are 0xCE340538 (right) and
0xB1FB62DF (left). The reverse requests are 0x08FDB8EC and 0x7732DF0B.
Each plays two clips in the same align frame, then automatically enters
`wall-rope-idle` or `ledge-grab` with a 0.4 s fade. The right-hand pair in
`proto.pak` moves the root horizontally by about 0.49 m and vertically by
0.47 m. The player fits this trajectory to the selected world-space grips.

`sub_6A4618` requests 0x668C107F on a swing reversal. The turn's auto
transition returns to swing with a 0.5 s fade. `anim-proto-ropes.pak` holds
the run, walk, turn, release and catch clips. The movement direction feeds
the mirror lambda at instance +0x1C. The turn uses its inverse. Absolute
tangential speed drives the run/walk blend at info +0xDC between 1.6 and
5.0 m/s. The portable pendulum retains its own pump and damping constants.

For a parallel edge, `sub_7058CC` tests the wall normal (0.7), lateral travel
against the normal (0.3), and grab height against horizontal distance.
`sub_705634` sets the targeted jump duration using horizontal travel and
height with gravity 10 m/s². The catch begins at the target edge transformed
by the clip's action-pack reference and initial align. The adapter samples
the resulting arc, checks it against solid geometry and completes the catch
through the native animation table. It currently searches nearby collision
edges and uses ray segments for clearance. Exact native candidate generation,
the swept-volume test and the perpendicular catch variants are outside this
parallel-edge implementation. A release with no selected target enters
`wall-rope-jump-miss` and carries the swing tangent into airborne movement.

### BCAS20097 title text

The retail descriptor `PS3_GAME/USRDIR/data/fonts/main.fnt` names Adelon-Serial
DB, bold, size 42, line height 42 and baseline 34. Its 204 Unicode glyphs
and 621 kerning pairs refer to the 256 × 128 `main_00.tga` VRAM descriptor
in `build/main/misc1/debugrenderingf.pak`. The packed mask values 1, 2, 4, 8
select alpha, red, green, blue of the decoded surface with Y inverted. In
that orientation every glyph's outer texel border is clear. The English
catalog string “Press the START button” advances 324 pixels at native size
and “New Game” advances 160. Title text uses the shared retained image-glyph
path with per-character offsets, advances and pair kerning. The disc also
provides Japanese, Korean, Chinese and Russian menu font descriptors.

The PPU root-page path in `sub_4196E8` requests drawable type 8 aligned to
horizontal centre and top. `sub_42EC60` gives it a 1024 × 256 rectangle.
`sub_426C40` computes the alignment and `sub_429720` case 8 adds 80 pixels
to Y before drawing material slot 0. This yields (128, 80) at 1280 × 720.
`sub_428558` populates slots 0 and 1 with the logo and edge materials. In
a user-supplied video frame, the best correlation between the English disc
logo and the normalized capture was 0.963 at (128.84, 79.37), with scale
(1.002, 1.006). The root prompt and legal notice use measured tracking,
line spacing, neutral tints and downward shadows from the same English frame.
Their exact native colour constants and other locales' visual layout are
unverified. Submenu coordinates and focus styles have independent layout.

The menu drawer loads `general/menu/menu-edge/Default` into slot 1 at
`sub_428558`. Before drawing widgets, `sub_431E18` checks that page flag
`0x2` is clear and calls the edge draw through `sub_431CB0` and
`sub_4271A0`. `sub_4242FC` spans the current viewport. The root page has
flags `0x5001`. All five passes of the edge material in `pak22/menu.pak`
bind colour `0x3290a96d` and mask `0x4bd4efea`. The shared image layer
reads the 256 × 256 board below the logo and text and clears it when the VM
leaves the menu. The mask's red channel is 186 at the corners, 140 at the
middle of the top edge and zero at the centre. Its corner colour is sRGB
(24, 34, 28). The tomb's distance and height fog and the statue's material
are separate world draws.
