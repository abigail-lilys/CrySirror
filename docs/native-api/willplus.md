# WillPlus / AdvHD developer reference

[All engines](README.md)

Mode: `adopt`.

## ABI and host contract

WS2 **V1/V2/V3** operand layouts are recognized separately; the runtime executor
is **V3**. Scripts use ror-2 decoding. Meanings are inferred from reviewed script
operands/call sites because the installed AdvHD executable is packed; these
inferences are not a native-handler parity claim. Lua host calls are addressed
by global name or `(class, method)`, independently of WS2 opcodes.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| WS2 control, variables, flags and Lua calls | `vm.rs` and shared Lua interpreter | Native scene/PC and script-held menus remain in the adapter. |
| `cfunc`, `cclass`, `os` and `io` | `system.rs` and VM host methods | Native arguments/results; class/method and library scopes remain distinct. |
| Layer sets, PNA, effects and transitions | Shared Image/Layer service | Tree flattens in native depth-first order; resources/tweens can wait. |
| Message windows, choices and backlog | Shared GlyphRun/UI | Script window keys and wait/page policy. |
| Audio / movie | Shared Audio/Media | Native channel state, volume and completion. |
| ARC resources / `save\` files | Scoped Storage and shared ARC readers | Ordered mounts, read-only game data and writable Save namespace. |

Desktop detection uses `AdvHD.exe` and Pulltop-layout ARCs, canvas 1280×720,
start scene `START`. Other callers must supply archive order, entry and profile.
`0x42` attributes compose the layer (additive blend, screen-fixed against the
0x67 quake, excluded from snapshot composition), `0x46` groups 10/11 carry the
layer's clip and source-crop rects, and `0x56/0x5C` compose and stop the streak
weather from the instruction's operand block. Those field meanings follow the
operand form the reviewed scripts pass; the packed executable was not
disassembled. V1/V2 decode rows are not runtime support. Other unlisted
opcodes/methods fail visibly.

Source/provenance: [crate](../../crates/crysirror-willplus/),
[WS2 layouts](../../crates/crysirror-willplus/src/tables.rs),
[executor and Lua methods](../../crates/crysirror-willplus/src/vm.rs).
Generation establishes documentation consistency, not a platform/game run.

<!-- BEGIN GENERATED DISPATCH TABLES -->

## Opcode and API implementation tables

`Handled` means an executable source branch exists. It is not a claim that every argument/subselector or a complete game has been audited. Explicit gaps are shown per row.

| Status | Entries |
| --- | ---: |
| Decode only | 331 |
| Empty handler | 7 |
| Handled | 182 |

No row is `Partial`: every former gap has an executable branch, and the row's
condition column states the remaining restriction. These tables cover the
checked-in catalogues and explicit dispatch branches. An engine-wide upstream
denominator is not inferred from these rows.

## Lua class dispatch / Bridge<'_>

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `("CLegacyFontInfo", add)` | add | Handled | — | [vm.rs:2017](../../crates/crysirror-willplus/src/vm.rs#L2017) |
| `("CLegacyFontInfo", changeColor)` | change Color | Handled | — | [vm.rs:2026](../../crates/crysirror-willplus/src/vm.rs#L2026) |
| `("CLegacyFontInfo", create)` | create | Handled | — | [vm.rs:1995](../../crates/crysirror-willplus/src/vm.rs#L1995) |
| `("CLegacyFontInfo", remove)` | remove | Handled | — | [vm.rs:2022](../../crates/crysirror-willplus/src/vm.rs#L2022) |
| `("lua_AutoCursor", AutoCursor)` | Pointer warp toward a button (mouseAutoMove setting): the host does not move the OS pointer, so no auto-move is ever ru… | Handled | — | [vm.rs:2067](../../crates/crysirror-willplus/src/vm.rs#L2067) |
| `("lua_AutoCursor", GetCursorPos)` | Get Cursor Pos | Handled | — | [vm.rs:2069](../../crates/crysirror-willplus/src/vm.rs#L2069) |
| `("lua_AutoCursor", IsMove)` | Is Move | Handled | — | [vm.rs:2068](../../crates/crysirror-willplus/src/vm.rs#L2068) |
| `("lua_AutoCursor", SetCursor)` | Set Cursor | Handled | — | [vm.rs:2064](../../crates/crysirror-willplus/src/vm.rs#L2064) |
| `("lua_DataSort", DeleteData)` | Delete Data | Handled | — | [vm.rs:2091](../../crates/crysirror-willplus/src/vm.rs#L2091) |
| `("lua_DataSort", GetProtect)` | Get Protect | Handled | — | [vm.rs:2086](../../crates/crysirror-willplus/src/vm.rs#L2086) |
| `("lua_DataSort", Insert)` | Insert | Handled | — | [vm.rs:2078](../../crates/crysirror-willplus/src/vm.rs#L2078) |
| `("lua_DataSort", ResetMark)` | Save-list edit object: Insert lists a normal slot, Toggle marks it for deletion, DeleteData removes the marked slots | Handled | — | [vm.rs:2074](../../crates/crysirror-willplus/src/vm.rs#L2074) |
| `("lua_DataSort", Toggle)` | Toggle | Handled | — | [vm.rs:2079](../../crates/crysirror-willplus/src/vm.rs#L2079) |
| `("lua_DataSort", size)` | size | Handled | — | [vm.rs:2087](../../crates/crysirror-willplus/src/vm.rs#L2087) |
| `("lua_MeasureTime", diff)` | Scale for effect delays measured since construction (1 = as authored) | Handled | — | [vm.rs:2071](../../crates/crysirror-willplus/src/vm.rs#L2071) |
| `("lua_Mixer", getMasterMute)` | get Master Mute | Handled | — | [vm.rs:2109](../../crates/crysirror-willplus/src/vm.rs#L2109) |
| `("lua_Mixer", getMasterVolume)` | Master volume 0..1000 and mute (config SOUND page); applied to every voice's gain at start | Handled | — | [vm.rs:2102](../../crates/crysirror-willplus/src/vm.rs#L2102) |
| `("lua_Mixer", setMasterMute)` | set Master Mute | Handled | — | [vm.rs:2110](../../crates/crysirror-willplus/src/vm.rs#L2110) |
| `("lua_Mixer", setMasterVolume)` | set Master Volume | Handled | — | [vm.rs:2103](../../crates/crysirror-willplus/src/vm.rs#L2103) |
| `("lua_Registry", GetDWORD)` | Get DWORD | Handled | — | [vm.rs:2115](../../crates/crysirror-willplus/src/vm.rs#L2115) |
| `("lua_Registry", IsKeyDWORD)` | Is Key DWORD | Handled | — | [vm.rs:2116](../../crates/crysirror-willplus/src/vm.rs#L2116) |
| `("lua_Registry", SetDWORD)` | Set DWORD | Handled | — | [vm.rs:2117](../../crates/crysirror-willplus/src/vm.rs#L2117) |
| `("lua_Sounds", BgmPlay)` | Bgm Play | Handled | — | [vm.rs:2033](../../crates/crysirror-willplus/src/vm.rs#L2033) |
| `("lua_Sounds", BgmStop)` | Bgm Stop | Handled | — | [vm.rs:2056](../../crates/crysirror-willplus/src/vm.rs#L2056) |
| `("lua_Sounds", IsPlaying)` | Is Playing | Handled | — | [vm.rs:2063](../../crates/crysirror-willplus/src/vm.rs#L2063) |
| `("lua_Sounds", SndPlay)` | Snd Play | Handled | — | [vm.rs:2033](../../crates/crysirror-willplus/src/vm.rs#L2033) |
| `("lua_Sounds", SndStop)` | Snd Stop | Handled | — | [vm.rs:2056](../../crates/crysirror-willplus/src/vm.rs#L2056) |
| `(_, delete)` | delete | Handled | — | [vm.rs:2009](../../crates/crysirror-willplus/src/vm.rs#L2009) |
| `(_, new)` | Construct an object | Handled | — | [vm.rs:2002](../../crates/crysirror-willplus/src/vm.rs#L2002) |

## Lua host API / layers / call / Layers

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `add` | Create a set, or a styled text layer from the text-style values | Handled | — | [layers.rs:376](../../crates/crysirror-willplus/src/layers.rs#L376) |
| `cancelEffect` | cancel Effect | Handled | — | [layers.rs:715](../../crates/crysirror-willplus/src/layers.rs#L715) |
| `cancelSubLayerEffect` | cancel Sub Layer Effect | Handled | — | [layers.rs:715](../../crates/crysirror-willplus/src/layers.rs#L715) |
| `clearHitTestAll` | clear Hit Test All | Handled | — | [layers.rs:668](../../crates/crysirror-willplus/src/layers.rs#L668) |
| `clearText` | clear Text | Handled | — | [layers.rs:556](../../crates/crysirror-willplus/src/layers.rs#L556) |
| `copySnap` | copy Snap | Handled | — | [layers.rs:821](../../crates/crysirror-willplus/src/layers.rs#L821) |
| `create` | create | Handled | — | [layers.rs:375](../../crates/crysirror-willplus/src/layers.rs#L375) |
| `delete` | delete | Handled | — | [layers.rs:375](../../crates/crysirror-willplus/src/layers.rs#L375) |
| `effectText` | effectText reveals the text at the message speed, then the host calls onMessageOutEnd(set) (config TEXT page sample) | Handled | — | [layers.rs:531](../../crates/crysirror-willplus/src/layers.rs#L531) |
| `forwardLayerOrder` | forward Layer Order | Handled | — | [layers.rs:757](../../crates/crysirror-willplus/src/layers.rs#L757) |
| `getAnimationState` | get Animation State | Handled | — | [layers.rs:800](../../crates/crysirror-willplus/src/layers.rs#L800) |
| `getCursorPos` | get Cursor Pos | Handled | — | [layers.rs:677](../../crates/crysirror-willplus/src/layers.rs#L677) |
| `getParam` | get Param | Handled | — | [layers.rs:368](../../crates/crysirror-willplus/src/layers.rs#L368) |
| `getScreenAspect` | get Screen Aspect | Handled | — | [layers.rs:814](../../crates/crysirror-willplus/src/layers.rs#L814) |
| `getSubLayerParam` | get Sub Layer Param | Handled | — | [layers.rs:369](../../crates/crysirror-willplus/src/layers.rs#L369) |
| `initSubLayer` | init Sub Layer | Handled | — | [layers.rs:572](../../crates/crysirror-willplus/src/layers.rs#L572) |
| `insertLayer` | insert Layer | Handled | — | [layers.rs:438](../../crates/crysirror-willplus/src/layers.rs#L438) |
| `insertLogPreviewLayer` | insert Log Preview Layer | Handled | — | [layers.rs:490](../../crates/crysirror-willplus/src/layers.rs#L490) |
| `insertPNARefLayer` | insert PNARef Layer | Handled | — | [layers.rs:466](../../crates/crysirror-willplus/src/layers.rs#L466) |
| `insertPreviewLayer` | insert Preview Layer | Handled | — | [layers.rs:501](../../crates/crysirror-willplus/src/layers.rs#L501) |
| `insertTextLayer` | insert Text Layer | Handled | — | [layers.rs:511](../../crates/crysirror-willplus/src/layers.rs#L511) |
| `insertThumbnailLayer` | insert Thumbnail Layer | Handled | — | [layers.rs:481](../../crates/crysirror-willplus/src/layers.rs#L481) |
| `isEffect` | is Effect | Handled | — | [layers.rs:731](../../crates/crysirror-willplus/src/layers.rs#L731) |
| `isMosaic` | is Mosaic | Handled | — | [layers.rs:815](../../crates/crysirror-willplus/src/layers.rs#L815) |
| `isTransition` | is Transition | Handled | — | [layers.rs:753](../../crates/crysirror-willplus/src/layers.rs#L753) |
| `isVisible` | is Visible | Handled | — | [layers.rs:657](../../crates/crysirror-willplus/src/layers.rs#L657) |
| `messageLength` | message Length | Handled | — | [layers.rs:548](../../crates/crysirror-willplus/src/layers.rs#L548) |
| `remove` | remove | Handled | — | [layers.rs:426](../../crates/crysirror-willplus/src/layers.rs#L426) |
| `removeLayer` | remove Layer | Handled | — | [layers.rs:565](../../crates/crysirror-willplus/src/layers.rs#L565) |
| `removeSnap` | remove Snap | Handled | — | [layers.rs:822](../../crates/crysirror-willplus/src/layers.rs#L822) |
| `rtSnap` | rt Snap | Handled | — | [layers.rs:821](../../crates/crysirror-willplus/src/layers.rs#L821) |
| `setAnimation` | set Animation | Handled | — | [layers.rs:772](../../crates/crysirror-willplus/src/layers.rs#L772) |
| `setBlurCount` | Snapshot blur radius for menu backgrounds (snapshots compose live) | Handled | — | [layers.rs:813](../../crates/crysirror-willplus/src/layers.rs#L813) |
| `setEffect` | set Effect | Handled | — | [layers.rs:684](../../crates/crysirror-willplus/src/layers.rs#L684) |
| `setForceBG` | set Force BG | Handled | — | [layers.rs:826](../../crates/crysirror-willplus/src/layers.rs#L826) |
| `setOverlaySet` | set Overlay Set | Handled | — | [layers.rs:805](../../crates/crysirror-willplus/src/layers.rs#L805) |
| `setParam` | set Param | Handled | — | [layers.rs:621](../../crates/crysirror-willplus/src/layers.rs#L621) |
| `setSnap` | setSnap2 re-takes an existing snapshot (log redraw) | Handled | — | [layers.rs:817](../../crates/crysirror-willplus/src/layers.rs#L817) |
| `setSnap2` | setSnap2 re-takes an existing snapshot (log redraw) | Handled | — | [layers.rs:817](../../crates/crysirror-willplus/src/layers.rs#L817) |
| `setSubLayerEffect` | set Sub Layer Effect | Handled | — | [layers.rs:684](../../crates/crysirror-willplus/src/layers.rs#L684) |
| `setSubLayerHitTest` | set Sub Layer Hit Test | Handled | — | [layers.rs:661](../../crates/crysirror-willplus/src/layers.rs#L661) |
| `setSubLayerParam` | set Sub Layer Param | Handled | — | [layers.rs:585](../../crates/crysirror-willplus/src/layers.rs#L585) |
| `setSubLayerVisible` | set Sub Layer Visible | Handled | — | [layers.rs:579](../../crates/crysirror-willplus/src/layers.rs#L579) |
| `setText` | effectText reveals the text at the message speed, then the host calls onMessageOutEnd(set) (config TEXT page sample) | Handled | — | [layers.rs:531](../../crates/crysirror-willplus/src/layers.rs#L531) |
| `setVisible` | set Visible | Handled | — | [layers.rs:651](../../crates/crysirror-willplus/src/layers.rs#L651) |
| `startAnimation` | start Animation | Handled | — | [layers.rs:781](../../crates/crysirror-willplus/src/layers.rs#L781) |
| `startEffect` | start Effect | Handled | — | [layers.rs:703](../../crates/crysirror-willplus/src/layers.rs#L703) |
| `startSubLayerEffect` | start Sub Layer Effect | Handled | — | [layers.rs:703](../../crates/crysirror-willplus/src/layers.rs#L703) |
| `startTransition` | start Transition | Handled | — | [layers.rs:738](../../crates/crysirror-willplus/src/layers.rs#L738) |
| `stopAnimation` | stop Animation | Handled | — | [layers.rs:791](../../crates/crysirror-willplus/src/layers.rs#L791) |
| `swapLayerOrder` | swap Layer Order | Handled | — | [layers.rs:757](../../crates/crysirror-willplus/src/layers.rs#L757) |
| `updateTextColor` | Text layers read their CLegacyFontInfo colours at composition | Handled | — | [layers.rs:811](../../crates/crysirror-willplus/src/layers.rs#L811) |

## Lua host API / log / call

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `getIndexLogLayerText` | get Index Log Layer Text | Handled | — | [log.rs:168](../../crates/crysirror-willplus/src/log.rs#L168) |
| `getLogLineToIndex` | get Log Line To Index | Handled | — | [log.rs:164](../../crates/crysirror-willplus/src/log.rs#L164) |
| `getLogTextDrawCount` | get Log Text Draw Count | Handled | — | [log.rs:137](../../crates/crysirror-willplus/src/log.rs#L137) |
| `getLogTextLine` | get Log Text Line | Handled | — | [log.rs:138](../../crates/crysirror-willplus/src/log.rs#L138) |
| `getLogTextRect` | get Log Text Rect | Handled | — | [log.rs:162](../../crates/crysirror-willplus/src/log.rs#L162) |
| `getLogTextRectIndex` | get Log Text Rect Index | Handled | — | [log.rs:163](../../crates/crysirror-willplus/src/log.rs#L163) |
| `hitTestLogLayerText` | hit Test Log Layer Text | Handled | — | [log.rs:151](../../crates/crysirror-willplus/src/log.rs#L151) |
| `onWheelMouseLogLayer` | on Wheel Mouse Log Layer | Handled | — | [log.rs:139](../../crates/crysirror-willplus/src/log.rs#L139) |
| `pageUpLogText` | page Up Log Text | Handled | — | [log.rs:146](../../crates/crysirror-willplus/src/log.rs#L146) |
| `stopLogVoice` | stop Log Voice | Handled | — | [log.rs:172](../../crates/crysirror-willplus/src/log.rs#L172) |

## Lua host API / vm / cfunc / Bridge<'_>

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `CSaveDataManager__lua_FindNewData` | (mode, ..) -> (mode of the newest data, its slot); slot 0 when empty | Handled | — | [vm.rs:1951](../../crates/crysirror-willplus/src/vm.rs#L1951) |
| `CSaveDataManager__lua_GetEnabled` | CSave Data Manager lua Get Enabled | Handled | — | [vm.rs:1943](../../crates/crysirror-willplus/src/vm.rs#L1943) |
| `CSaveDataManager__lua_GetSaveDataChapter` | CSave Data Manager lua Get Save Data Chapter | Handled | — | [vm.rs:2168](../../crates/crysirror-willplus/src/vm.rs#L2168) |
| `CSaveDataManager__lua_GetSaveDataDate` | CSave Data Manager lua Get Save Data Date | Handled | — | [vm.rs:1944](../../crates/crysirror-willplus/src/vm.rs#L1944) |
| `CSaveDataManager__lua_GetSaveDataText` | CSave Data Manager lua Get Save Data Text | Handled | — | [vm.rs:1945](../../crates/crysirror-willplus/src/vm.rs#L1945) |
| `CSaveDataManager__lua_GetSavePath` | CSave Data Manager lua Get Save Path | Handled | — | [vm.rs:1957](../../crates/crysirror-willplus/src/vm.rs#L1957) |
| `CSaveDataManager__lua_GetThumbnailPath` | CSave Data Manager lua Get Thumbnail Path | Handled | — | [vm.rs:1946](../../crates/crysirror-willplus/src/vm.rs#L1946) |
| `CSaveDataManager__lua_IsData` | CSave Data Manager lua Is Data | Handled | — | [vm.rs:1943](../../crates/crysirror-willplus/src/vm.rs#L1943) |
| `CSaveDataManager__lua_IsResume` | CSave Data Manager lua Is Resume | Handled | — | [vm.rs:1942](../../crates/crysirror-willplus/src/vm.rs#L1942) |
| `D3DApp__lua_PostMouseMove` | Re-deliver the pointer next frame (hover refresh after a menu) | Handled | — | [vm.rs:1918](../../crates/crysirror-willplus/src/vm.rs#L1918) |
| `LegacyGame__lua_GetFlag` | Legacy Game lua Get Flag | Handled | — | [vm.rs:1868](../../crates/crysirror-willplus/src/vm.rs#L1868) |
| `LegacyGame__lua_GetGameState` | Legacy Game lua Get Game State | Handled | — | [vm.rs:1849](../../crates/crysirror-willplus/src/vm.rs#L1849) |
| `LegacyGame__lua_GetString` | Legacy Game lua Get String | Handled | — | [vm.rs:1893](../../crates/crysirror-willplus/src/vm.rs#L1893) |
| `LegacyGame__lua_GetVariable` | Legacy Game lua Get Variable | Handled | — | [vm.rs:1883](../../crates/crysirror-willplus/src/vm.rs#L1883) |
| `LegacyGame__lua_NeedPreview` | Config display-mode preview (window/fullscreen are host policy) | Handled | — | [vm.rs:1931](../../crates/crysirror-willplus/src/vm.rs#L1931) |
| `LegacyGame__lua_NeedProcess` | Legacy Game lua Need Process | Handled | — | [vm.rs:1898](../../crates/crysirror-willplus/src/vm.rs#L1898) |
| `LegacyGame__lua_NeedShell` | Opening a web page (survey / site links) is not done from game data; the request is reported | Handled | — | [vm.rs:1934](../../crates/crysirror-willplus/src/vm.rs#L1934) |
| `LegacyGame__lua_NeedVolumeUpdate` | Volume settings changed for a category: playing voices take their new gains after this call | Handled | — | [vm.rs:1924](../../crates/crysirror-willplus/src/vm.rs#L1924) |
| `LegacyGame__lua_SelectItem` | Legacy Game lua Select Item | Handled | — | [vm.rs:1861](../../crates/crysirror-willplus/src/vm.rs#L1861) |
| `LegacyGame__lua_SetFlag` | Legacy Game lua Set Flag | Handled | — | [vm.rs:1869](../../crates/crysirror-willplus/src/vm.rs#L1869) |
| `LegacyGame__lua_SetGameState` | One argument toggles: hide/unhide, skip on/off and the DISABLEDATA backup/restore pairs all call it that way | Handled | — | [vm.rs:1852](../../crates/crysirror-willplus/src/vm.rs#L1852) |
| `LegacyGame__lua_SetLoadProc` | Load hook names (cast-off/tips features this title disables) | Handled | — | [vm.rs:1929](../../crates/crysirror-willplus/src/vm.rs#L1929) |
| `LegacyGame__lua_SetSaveComment` | Legacy Game lua Set Save Comment | Handled | — | [vm.rs:1938](../../crates/crysirror-willplus/src/vm.rs#L1938) |
| `LegacyGame__lua_SetString` | Legacy Game lua Set String | Handled | — | [vm.rs:1894](../../crates/crysirror-willplus/src/vm.rs#L1894) |
| `LegacyGame__lua_SetVariable` | Legacy Game lua Set Variable | Handled | — | [vm.rs:1888](../../crates/crysirror-willplus/src/vm.rs#L1888) |
| `MyConv__lua_sjistoutf8` | My Conv lua sjistoutf8 | Handled | — | [vm.rs:1965](../../crates/crysirror-willplus/src/vm.rs#L1965) |
| `MyConv__lua_utf8tosjis` | My Conv lua utf8tosjis | Handled | — | [vm.rs:1958](../../crates/crysirror-willplus/src/vm.rs#L1958) |

## WS2 V1 opcodes

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x00` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:17](../../crates/crysirror-willplus/src/tables.rs#L17) |
| `0x01` | Operand layout: bhfaa | Decode only | No executor for this profile | [tables.rs:18](../../crates/crysirror-willplus/src/tables.rs#L18) |
| `0x02` | Operand layout: a | Decode only | No executor for this profile | [tables.rs:19](../../crates/crysirror-willplus/src/tables.rs#L19) |
| `0x04` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:20](../../crates/crysirror-willplus/src/tables.rs#L20) |
| `0x05` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:21](../../crates/crysirror-willplus/src/tables.rs#L21) |
| `0x06` | Operand layout: a | Decode only | No executor for this profile | [tables.rs:22](../../crates/crysirror-willplus/src/tables.rs#L22) |
| `0x07` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:23](../../crates/crysirror-willplus/src/tables.rs#L23) |
| `0x08` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:24](../../crates/crysirror-willplus/src/tables.rs#L24) |
| `0x09` | Operand layout: bhf | Decode only | No executor for this profile | [tables.rs:25](../../crates/crysirror-willplus/src/tables.rs#L25) |
| `0x0A` | Operand layout: hf | Decode only | No executor for this profile | [tables.rs:26](../../crates/crysirror-willplus/src/tables.rs#L26) |
| `0x0B` | Operand layout: hb | Decode only | No executor for this profile | [tables.rs:27](../../crates/crysirror-willplus/src/tables.rs#L27) |
| `0x0C` | Operand layout: hbh* | Decode only | No executor for this profile | [tables.rs:28](../../crates/crysirror-willplus/src/tables.rs#L28) |
| `0x0D` | Operand layout: hhf | Decode only | No executor for this profile | [tables.rs:29](../../crates/crysirror-willplus/src/tables.rs#L29) |
| `0x0E` | Operand layout: hhb | Decode only | No executor for this profile | [tables.rs:30](../../crates/crysirror-willplus/src/tables.rs#L30) |
| `0x0F` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:31](../../crates/crysirror-willplus/src/tables.rs#L31) |
| `0x11` | Operand layout: sf | Decode only | No executor for this profile | [tables.rs:32](../../crates/crysirror-willplus/src/tables.rs#L32) |
| `0x12` | Operand layout: sbs | Decode only | No executor for this profile | [tables.rs:33](../../crates/crysirror-willplus/src/tables.rs#L33) |
| `0x13` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:34](../../crates/crysirror-willplus/src/tables.rs#L34) |
| `0x14` | Operand layout: iss | Decode only | No executor for this profile | [tables.rs:35](../../crates/crysirror-willplus/src/tables.rs#L35) |
| `0x15` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:36](../../crates/crysirror-willplus/src/tables.rs#L36) |
| `0x16` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:37](../../crates/crysirror-willplus/src/tables.rs#L37) |
| `0x17` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:38](../../crates/crysirror-willplus/src/tables.rs#L38) |
| `0x18` | Operand layout: bs | Decode only | No executor for this profile | [tables.rs:39](../../crates/crysirror-willplus/src/tables.rs#L39) |
| `0x19` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:40](../../crates/crysirror-willplus/src/tables.rs#L40) |
| `0x1A` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:41](../../crates/crysirror-willplus/src/tables.rs#L41) |
| `0x1B` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:42](../../crates/crysirror-willplus/src/tables.rs#L42) |
| `0x1C` | Operand layout: ssh | Decode only | No executor for this profile | [tables.rs:43](../../crates/crysirror-willplus/src/tables.rs#L43) |
| `0x1D` | Operand layout: h | Decode only | No executor for this profile | [tables.rs:44](../../crates/crysirror-willplus/src/tables.rs#L44) |
| `0x1E` | Operand layout: ssffhhb | Decode only | No executor for this profile | [tables.rs:45](../../crates/crysirror-willplus/src/tables.rs#L45) |
| `0x1F` | Operand layout: sf | Decode only | No executor for this profile | [tables.rs:46](../../crates/crysirror-willplus/src/tables.rs#L46) |
| `0x20` | Operand layout: sfh | Decode only | No executor for this profile | [tables.rs:47](../../crates/crysirror-willplus/src/tables.rs#L47) |
| `0x21` | Operand layout: shhh | Decode only | No executor for this profile | [tables.rs:48](../../crates/crysirror-willplus/src/tables.rs#L48) |
| `0x22` | Operand layout: sb | Decode only | No executor for this profile | [tables.rs:49](../../crates/crysirror-willplus/src/tables.rs#L49) |
| `0x28` | Operand layout: ssffhhbhhb | Decode only | No executor for this profile | [tables.rs:50](../../crates/crysirror-willplus/src/tables.rs#L50) |
| `0x29` | Operand layout: sf | Decode only | No executor for this profile | [tables.rs:51](../../crates/crysirror-willplus/src/tables.rs#L51) |
| `0x2A` | Operand layout: sfh | Decode only | No executor for this profile | [tables.rs:52](../../crates/crysirror-willplus/src/tables.rs#L52) |
| `0x2B` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:53](../../crates/crysirror-willplus/src/tables.rs#L53) |
| `0x2C` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:54](../../crates/crysirror-willplus/src/tables.rs#L54) |
| `0x2D` | Operand layout: sb | Decode only | No executor for this profile | [tables.rs:55](../../crates/crysirror-willplus/src/tables.rs#L55) |
| `0x2E` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:56](../../crates/crysirror-willplus/src/tables.rs#L56) |
| `0x2F` | Operand layout: shf | Decode only | No executor for this profile | [tables.rs:57](../../crates/crysirror-willplus/src/tables.rs#L57) |
| `0x32` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:58](../../crates/crysirror-willplus/src/tables.rs#L58) |
| `0x33` | Operand layout: ssbb | Decode only | No executor for this profile | [tables.rs:59](../../crates/crysirror-willplus/src/tables.rs#L59) |
| `0x34` | Operand layout: ssbb | Decode only | No executor for this profile | [tables.rs:60](../../crates/crysirror-willplus/src/tables.rs#L60) |
| `0x35` | Operand layout: ssbbb | Decode only | No executor for this profile | [tables.rs:61](../../crates/crysirror-willplus/src/tables.rs#L61) |
| `0x36` | Operand layout: sfffffffbb | Decode only | No executor for this profile | [tables.rs:62](../../crates/crysirror-willplus/src/tables.rs#L62) |
| `0x37` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:63](../../crates/crysirror-willplus/src/tables.rs#L63) |
| `0x38` | Operand layout: sb | Decode only | No executor for this profile | [tables.rs:64](../../crates/crysirror-willplus/src/tables.rs#L64) |
| `0x39` | Operand layout: sbbh* | Decode only | No executor for this profile | [tables.rs:65](../../crates/crysirror-willplus/src/tables.rs#L65) |
| `0x3A` | Operand layout: sbb | Decode only | No executor for this profile | [tables.rs:66](../../crates/crysirror-willplus/src/tables.rs#L66) |
| `0x3B` | Operand layout: sshhhffffffff | Decode only | No executor for this profile | [tables.rs:67](../../crates/crysirror-willplus/src/tables.rs#L67) |
| `0x3C` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:68](../../crates/crysirror-willplus/src/tables.rs#L68) |
| `0x3D` | Operand layout: h | Decode only | No executor for this profile | [tables.rs:69](../../crates/crysirror-willplus/src/tables.rs#L69) |
| `0x3E` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:70](../../crates/crysirror-willplus/src/tables.rs#L70) |
| `0x3F` | Operand layout: s* | Decode only | No executor for this profile | [tables.rs:71](../../crates/crysirror-willplus/src/tables.rs#L71) |
| `0x40` | Operand layout: ssb | Decode only | No executor for this profile | [tables.rs:72](../../crates/crysirror-willplus/src/tables.rs#L72) |
| `0x41` | Operand layout: sb | Decode only | No executor for this profile | [tables.rs:73](../../crates/crysirror-willplus/src/tables.rs#L73) |
| `0x42` | Operand layout: sh | Decode only | No executor for this profile | [tables.rs:74](../../crates/crysirror-willplus/src/tables.rs#L74) |
| `0x43` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:75](../../crates/crysirror-willplus/src/tables.rs#L75) |
| `0x44` | Operand layout: ssb | Decode only | No executor for this profile | [tables.rs:76](../../crates/crysirror-willplus/src/tables.rs#L76) |
| `0x45` | Operand layout: shffff | Decode only | No executor for this profile | [tables.rs:77](../../crates/crysirror-willplus/src/tables.rs#L77) |
| `0x46` | Operand layout: shbffff | Decode only | No executor for this profile | [tables.rs:78](../../crates/crysirror-willplus/src/tables.rs#L78) |
| `0x47` | Operand layout: sshbbfffffhf | Decode only | No executor for this profile | [tables.rs:79](../../crates/crysirror-willplus/src/tables.rs#L79) |
| `0x48` | Operand layout: sshbbs | Decode only | No executor for this profile | [tables.rs:80](../../crates/crysirror-willplus/src/tables.rs#L80) |
| `0x49` | Operand layout: sss | Decode only | No executor for this profile | [tables.rs:81](../../crates/crysirror-willplus/src/tables.rs#L81) |
| `0x4A` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:82](../../crates/crysirror-willplus/src/tables.rs#L82) |
| `0x4B` | Operand layout: shhffff | Decode only | No executor for this profile | [tables.rs:83](../../crates/crysirror-willplus/src/tables.rs#L83) |
| `0x4C` | Operand layout: shhbffff | Decode only | No executor for this profile | [tables.rs:84](../../crates/crysirror-willplus/src/tables.rs#L84) |
| `0x4D` | Operand layout: sshhbbfffffhf | Decode only | No executor for this profile | [tables.rs:85](../../crates/crysirror-willplus/src/tables.rs#L85) |
| `0x4E` | Operand layout: sshhbbs | Decode only | No executor for this profile | [tables.rs:86](../../crates/crysirror-willplus/src/tables.rs#L86) |
| `0x4F` | Operand layout: sshs | Decode only | No executor for this profile | [tables.rs:87](../../crates/crysirror-willplus/src/tables.rs#L87) |
| `0x50` | Operand layout: ssh | Decode only | No executor for this profile | [tables.rs:88](../../crates/crysirror-willplus/src/tables.rs#L88) |
| `0x51` | Operand layout: sshfb | Decode only | No executor for this profile | [tables.rs:89](../../crates/crysirror-willplus/src/tables.rs#L89) |
| `0x52` | Operand layout: ssfhfbs | Decode only | No executor for this profile | [tables.rs:90](../../crates/crysirror-willplus/src/tables.rs#L90) |
| `0x53` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:91](../../crates/crysirror-willplus/src/tables.rs#L91) |
| `0x54` | Operand layout: sss | Decode only | No executor for this profile | [tables.rs:92](../../crates/crysirror-willplus/src/tables.rs#L92) |
| `0x55` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:93](../../crates/crysirror-willplus/src/tables.rs#L93) |
| `0x56` | Operand layout: sbhfffffffffffbffffbhshssf | Decode only | No executor for this profile | [tables.rs:94](../../crates/crysirror-willplus/src/tables.rs#L94) |
| `0x57` | Operand layout: sh | Decode only | No executor for this profile | [tables.rs:95](../../crates/crysirror-willplus/src/tables.rs#L95) |
| `0x58` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:96](../../crates/crysirror-willplus/src/tables.rs#L96) |
| `0x59` | Operand layout: ssh | Decode only | No executor for this profile | [tables.rs:97](../../crates/crysirror-willplus/src/tables.rs#L97) |
| `0x5A` | Operand layout: sh* | Decode only | No executor for this profile | [tables.rs:98](../../crates/crysirror-willplus/src/tables.rs#L98) |
| `0x5B` | Operand layout: shb | Decode only | No executor for this profile | [tables.rs:99](../../crates/crysirror-willplus/src/tables.rs#L99) |
| `0x5C` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:100](../../crates/crysirror-willplus/src/tables.rs#L100) |
| `0x5D` | Operand layout: ssb | Decode only | No executor for this profile | [tables.rs:101](../../crates/crysirror-willplus/src/tables.rs#L101) |
| `0x5E` | Operand layout: sff | Decode only | No executor for this profile | [tables.rs:102](../../crates/crysirror-willplus/src/tables.rs#L102) |
| `0x64` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:103](../../crates/crysirror-willplus/src/tables.rs#L103) |
| `0x65` | Operand layout: hbffbs | Decode only | No executor for this profile | [tables.rs:104](../../crates/crysirror-willplus/src/tables.rs#L104) |
| `0x66` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:105](../../crates/crysirror-willplus/src/tables.rs#L105) |
| `0x67` | Operand layout: bbhfffffb | Decode only | No executor for this profile | [tables.rs:106](../../crates/crysirror-willplus/src/tables.rs#L106) |
| `0x68` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:107](../../crates/crysirror-willplus/src/tables.rs#L107) |
| `0x6E` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:108](../../crates/crysirror-willplus/src/tables.rs#L108) |
| `0x6F` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:109](../../crates/crysirror-willplus/src/tables.rs#L109) |
| `0x70` | Operand layout: sh | Decode only | No executor for this profile | [tables.rs:110](../../crates/crysirror-willplus/src/tables.rs#L110) |
| `0x71` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:111](../../crates/crysirror-willplus/src/tables.rs#L111) |
| `0x72` | Operand layout: shhs | Decode only | No executor for this profile | [tables.rs:112](../../crates/crysirror-willplus/src/tables.rs#L112) |
| `0x73` | Operand layout: ssh | Decode only | No executor for this profile | [tables.rs:113](../../crates/crysirror-willplus/src/tables.rs#L113) |
| `0xFA` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:114](../../crates/crysirror-willplus/src/tables.rs#L114) |
| `0xFB` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:115](../../crates/crysirror-willplus/src/tables.rs#L115) |
| `0xFC` | Operand layout: h | Decode only | No executor for this profile | [tables.rs:116](../../crates/crysirror-willplus/src/tables.rs#L116) |
| `0xFD` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:117](../../crates/crysirror-willplus/src/tables.rs#L117) |
| `0xFE` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:118](../../crates/crysirror-willplus/src/tables.rs#L118) |
| `0xFF` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:119](../../crates/crysirror-willplus/src/tables.rs#L119) |

## WS2 V2 opcodes

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x00` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:122](../../crates/crysirror-willplus/src/tables.rs#L122) |
| `0x01` | Operand layout: bhfaa | Decode only | No executor for this profile | [tables.rs:123](../../crates/crysirror-willplus/src/tables.rs#L123) |
| `0x02` | Operand layout: a | Decode only | No executor for this profile | [tables.rs:124](../../crates/crysirror-willplus/src/tables.rs#L124) |
| `0x04` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:125](../../crates/crysirror-willplus/src/tables.rs#L125) |
| `0x05` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:126](../../crates/crysirror-willplus/src/tables.rs#L126) |
| `0x06` | Operand layout: a | Decode only | No executor for this profile | [tables.rs:127](../../crates/crysirror-willplus/src/tables.rs#L127) |
| `0x07` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:128](../../crates/crysirror-willplus/src/tables.rs#L128) |
| `0x08` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:129](../../crates/crysirror-willplus/src/tables.rs#L129) |
| `0x09` | Operand layout: bhf | Decode only | No executor for this profile | [tables.rs:130](../../crates/crysirror-willplus/src/tables.rs#L130) |
| `0x0A` | Operand layout: hf | Decode only | No executor for this profile | [tables.rs:131](../../crates/crysirror-willplus/src/tables.rs#L131) |
| `0x0B` | Operand layout: hb | Decode only | No executor for this profile | [tables.rs:132](../../crates/crysirror-willplus/src/tables.rs#L132) |
| `0x0C` | Operand layout: hbh* | Decode only | No executor for this profile | [tables.rs:133](../../crates/crysirror-willplus/src/tables.rs#L133) |
| `0x0D` | Operand layout: hhf | Decode only | No executor for this profile | [tables.rs:134](../../crates/crysirror-willplus/src/tables.rs#L134) |
| `0x0E` | Operand layout: hhb | Decode only | No executor for this profile | [tables.rs:135](../../crates/crysirror-willplus/src/tables.rs#L135) |
| `0x0F` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:136](../../crates/crysirror-willplus/src/tables.rs#L136) |
| `0x11` | Operand layout: sf | Decode only | No executor for this profile | [tables.rs:137](../../crates/crysirror-willplus/src/tables.rs#L137) |
| `0x12` | Operand layout: sbs | Decode only | No executor for this profile | [tables.rs:138](../../crates/crysirror-willplus/src/tables.rs#L138) |
| `0x13` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:139](../../crates/crysirror-willplus/src/tables.rs#L139) |
| `0x14` | Operand layout: iss | Decode only | No executor for this profile | [tables.rs:140](../../crates/crysirror-willplus/src/tables.rs#L140) |
| `0x15` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:141](../../crates/crysirror-willplus/src/tables.rs#L141) |
| `0x16` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:142](../../crates/crysirror-willplus/src/tables.rs#L142) |
| `0x17` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:143](../../crates/crysirror-willplus/src/tables.rs#L143) |
| `0x18` | Operand layout: bs | Decode only | No executor for this profile | [tables.rs:144](../../crates/crysirror-willplus/src/tables.rs#L144) |
| `0x19` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:145](../../crates/crysirror-willplus/src/tables.rs#L145) |
| `0x1A` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:146](../../crates/crysirror-willplus/src/tables.rs#L146) |
| `0x1B` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:147](../../crates/crysirror-willplus/src/tables.rs#L147) |
| `0x1C` | Operand layout: sshb | Decode only | No executor for this profile | [tables.rs:148](../../crates/crysirror-willplus/src/tables.rs#L148) |
| `0x1D` | Operand layout: h | Decode only | No executor for this profile | [tables.rs:149](../../crates/crysirror-willplus/src/tables.rs#L149) |
| `0x1E` | Operand layout: ssffhhb | Decode only | No executor for this profile | [tables.rs:150](../../crates/crysirror-willplus/src/tables.rs#L150) |
| `0x1F` | Operand layout: sf | Decode only | No executor for this profile | [tables.rs:151](../../crates/crysirror-willplus/src/tables.rs#L151) |
| `0x20` | Operand layout: sfh | Decode only | No executor for this profile | [tables.rs:152](../../crates/crysirror-willplus/src/tables.rs#L152) |
| `0x21` | Operand layout: shhh | Decode only | No executor for this profile | [tables.rs:153](../../crates/crysirror-willplus/src/tables.rs#L153) |
| `0x22` | Operand layout: sb | Decode only | No executor for this profile | [tables.rs:154](../../crates/crysirror-willplus/src/tables.rs#L154) |
| `0x28` | Operand layout: ssffhhbhhb | Decode only | No executor for this profile | [tables.rs:155](../../crates/crysirror-willplus/src/tables.rs#L155) |
| `0x29` | Operand layout: sf | Decode only | No executor for this profile | [tables.rs:156](../../crates/crysirror-willplus/src/tables.rs#L156) |
| `0x2A` | Operand layout: sfh | Decode only | No executor for this profile | [tables.rs:157](../../crates/crysirror-willplus/src/tables.rs#L157) |
| `0x2B` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:158](../../crates/crysirror-willplus/src/tables.rs#L158) |
| `0x2C` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:159](../../crates/crysirror-willplus/src/tables.rs#L159) |
| `0x2D` | Operand layout: sb | Decode only | No executor for this profile | [tables.rs:160](../../crates/crysirror-willplus/src/tables.rs#L160) |
| `0x2E` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:161](../../crates/crysirror-willplus/src/tables.rs#L161) |
| `0x2F` | Operand layout: shf | Decode only | No executor for this profile | [tables.rs:162](../../crates/crysirror-willplus/src/tables.rs#L162) |
| `0x32` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:163](../../crates/crysirror-willplus/src/tables.rs#L163) |
| `0x33` | Operand layout: ssbb | Decode only | No executor for this profile | [tables.rs:164](../../crates/crysirror-willplus/src/tables.rs#L164) |
| `0x34` | Operand layout: ssbb | Decode only | No executor for this profile | [tables.rs:165](../../crates/crysirror-willplus/src/tables.rs#L165) |
| `0x35` | Operand layout: ssbbb | Decode only | No executor for this profile | [tables.rs:166](../../crates/crysirror-willplus/src/tables.rs#L166) |
| `0x36` | Operand layout: sfffffffbb | Decode only | No executor for this profile | [tables.rs:167](../../crates/crysirror-willplus/src/tables.rs#L167) |
| `0x37` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:168](../../crates/crysirror-willplus/src/tables.rs#L168) |
| `0x38` | Operand layout: sb | Decode only | No executor for this profile | [tables.rs:169](../../crates/crysirror-willplus/src/tables.rs#L169) |
| `0x39` | Operand layout: sbbh* | Decode only | No executor for this profile | [tables.rs:170](../../crates/crysirror-willplus/src/tables.rs#L170) |
| `0x3A` | Operand layout: sbb | Decode only | No executor for this profile | [tables.rs:171](../../crates/crysirror-willplus/src/tables.rs#L171) |
| `0x3B` | Operand layout: sshhhffffffff | Decode only | No executor for this profile | [tables.rs:172](../../crates/crysirror-willplus/src/tables.rs#L172) |
| `0x3C` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:173](../../crates/crysirror-willplus/src/tables.rs#L173) |
| `0x3D` | Operand layout: h | Decode only | No executor for this profile | [tables.rs:174](../../crates/crysirror-willplus/src/tables.rs#L174) |
| `0x3E` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:175](../../crates/crysirror-willplus/src/tables.rs#L175) |
| `0x3F` | Operand layout: s* | Decode only | No executor for this profile | [tables.rs:176](../../crates/crysirror-willplus/src/tables.rs#L176) |
| `0x40` | Operand layout: ssb | Decode only | No executor for this profile | [tables.rs:177](../../crates/crysirror-willplus/src/tables.rs#L177) |
| `0x41` | Operand layout: sb | Decode only | No executor for this profile | [tables.rs:178](../../crates/crysirror-willplus/src/tables.rs#L178) |
| `0x42` | Operand layout: sh | Decode only | No executor for this profile | [tables.rs:179](../../crates/crysirror-willplus/src/tables.rs#L179) |
| `0x43` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:180](../../crates/crysirror-willplus/src/tables.rs#L180) |
| `0x44` | Operand layout: ssb | Decode only | No executor for this profile | [tables.rs:181](../../crates/crysirror-willplus/src/tables.rs#L181) |
| `0x45` | Operand layout: shffff | Decode only | No executor for this profile | [tables.rs:182](../../crates/crysirror-willplus/src/tables.rs#L182) |
| `0x46` | Operand layout: shbffff | Decode only | No executor for this profile | [tables.rs:183](../../crates/crysirror-willplus/src/tables.rs#L183) |
| `0x47` | Operand layout: sshbbfffffhf | Decode only | No executor for this profile | [tables.rs:184](../../crates/crysirror-willplus/src/tables.rs#L184) |
| `0x48` | Operand layout: sshbbs | Decode only | No executor for this profile | [tables.rs:185](../../crates/crysirror-willplus/src/tables.rs#L185) |
| `0x49` | Operand layout: sss | Decode only | No executor for this profile | [tables.rs:186](../../crates/crysirror-willplus/src/tables.rs#L186) |
| `0x4A` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:187](../../crates/crysirror-willplus/src/tables.rs#L187) |
| `0x4B` | Operand layout: shhffff | Decode only | No executor for this profile | [tables.rs:188](../../crates/crysirror-willplus/src/tables.rs#L188) |
| `0x4C` | Operand layout: shhbffff | Decode only | No executor for this profile | [tables.rs:189](../../crates/crysirror-willplus/src/tables.rs#L189) |
| `0x4D` | Operand layout: sshhbbfffffhf | Decode only | No executor for this profile | [tables.rs:190](../../crates/crysirror-willplus/src/tables.rs#L190) |
| `0x4E` | Operand layout: sshhbbs | Decode only | No executor for this profile | [tables.rs:191](../../crates/crysirror-willplus/src/tables.rs#L191) |
| `0x4F` | Operand layout: sshs | Decode only | No executor for this profile | [tables.rs:192](../../crates/crysirror-willplus/src/tables.rs#L192) |
| `0x50` | Operand layout: ssh | Decode only | No executor for this profile | [tables.rs:193](../../crates/crysirror-willplus/src/tables.rs#L193) |
| `0x51` | Operand layout: sshfb | Decode only | No executor for this profile | [tables.rs:194](../../crates/crysirror-willplus/src/tables.rs#L194) |
| `0x52` | Operand layout: ssfhfbs | Decode only | No executor for this profile | [tables.rs:195](../../crates/crysirror-willplus/src/tables.rs#L195) |
| `0x53` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:196](../../crates/crysirror-willplus/src/tables.rs#L196) |
| `0x54` | Operand layout: sss | Decode only | No executor for this profile | [tables.rs:197](../../crates/crysirror-willplus/src/tables.rs#L197) |
| `0x55` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:198](../../crates/crysirror-willplus/src/tables.rs#L198) |
| `0x56` | Operand layout: sbhfffffffffffbffffbhshssf | Decode only | No executor for this profile | [tables.rs:199](../../crates/crysirror-willplus/src/tables.rs#L199) |
| `0x57` | Operand layout: sh | Decode only | No executor for this profile | [tables.rs:200](../../crates/crysirror-willplus/src/tables.rs#L200) |
| `0x58` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:201](../../crates/crysirror-willplus/src/tables.rs#L201) |
| `0x59` | Operand layout: ssh | Decode only | No executor for this profile | [tables.rs:202](../../crates/crysirror-willplus/src/tables.rs#L202) |
| `0x5A` | Operand layout: sh* | Decode only | No executor for this profile | [tables.rs:203](../../crates/crysirror-willplus/src/tables.rs#L203) |
| `0x5B` | Operand layout: shb | Decode only | No executor for this profile | [tables.rs:204](../../crates/crysirror-willplus/src/tables.rs#L204) |
| `0x5C` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:205](../../crates/crysirror-willplus/src/tables.rs#L205) |
| `0x5D` | Operand layout: ssb | Decode only | No executor for this profile | [tables.rs:206](../../crates/crysirror-willplus/src/tables.rs#L206) |
| `0x5E` | Operand layout: sff | Decode only | No executor for this profile | [tables.rs:207](../../crates/crysirror-willplus/src/tables.rs#L207) |
| `0x5F` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:208](../../crates/crysirror-willplus/src/tables.rs#L208) |
| `0x60` | Operand layout: hhhh | Decode only | No executor for this profile | [tables.rs:209](../../crates/crysirror-willplus/src/tables.rs#L209) |
| `0x61` | Operand layout: bffff | Decode only | No executor for this profile | [tables.rs:210](../../crates/crysirror-willplus/src/tables.rs#L210) |
| `0x62` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:211](../../crates/crysirror-willplus/src/tables.rs#L211) |
| `0x63` | Operand layout: sb | Decode only | No executor for this profile | [tables.rs:212](../../crates/crysirror-willplus/src/tables.rs#L212) |
| `0x64` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:213](../../crates/crysirror-willplus/src/tables.rs#L213) |
| `0x65` | Operand layout: hbffbs | Decode only | No executor for this profile | [tables.rs:214](../../crates/crysirror-willplus/src/tables.rs#L214) |
| `0x66` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:215](../../crates/crysirror-willplus/src/tables.rs#L215) |
| `0x67` | Operand layout: bbhfffffb | Decode only | No executor for this profile | [tables.rs:216](../../crates/crysirror-willplus/src/tables.rs#L216) |
| `0x68` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:217](../../crates/crysirror-willplus/src/tables.rs#L217) |
| `0x69` | Operand layout: sbbfffffhf | Decode only | No executor for this profile | [tables.rs:218](../../crates/crysirror-willplus/src/tables.rs#L218) |
| `0x6A` | Operand layout: shbbs | Decode only | No executor for this profile | [tables.rs:219](../../crates/crysirror-willplus/src/tables.rs#L219) |
| `0x6E` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:220](../../crates/crysirror-willplus/src/tables.rs#L220) |
| `0x6F` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:221](../../crates/crysirror-willplus/src/tables.rs#L221) |
| `0x70` | Operand layout: sh | Decode only | No executor for this profile | [tables.rs:222](../../crates/crysirror-willplus/src/tables.rs#L222) |
| `0x71` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:223](../../crates/crysirror-willplus/src/tables.rs#L223) |
| `0x72` | Operand layout: shhs | Decode only | No executor for this profile | [tables.rs:224](../../crates/crysirror-willplus/src/tables.rs#L224) |
| `0x73` | Operand layout: ssh | Decode only | No executor for this profile | [tables.rs:225](../../crates/crysirror-willplus/src/tables.rs#L225) |
| `0x74` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:226](../../crates/crysirror-willplus/src/tables.rs#L226) |
| `0x75` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:227](../../crates/crysirror-willplus/src/tables.rs#L227) |
| `0x78` | Operand layout: ssbb | Decode only | No executor for this profile | [tables.rs:228](../../crates/crysirror-willplus/src/tables.rs#L228) |
| `0x79` | Operand layout: ssf | Decode only | No executor for this profile | [tables.rs:229](../../crates/crysirror-willplus/src/tables.rs#L229) |
| `0x7A` | Operand layout: ssfbbs | Decode only | No executor for this profile | [tables.rs:230](../../crates/crysirror-willplus/src/tables.rs#L230) |
| `0x7B` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:231](../../crates/crysirror-willplus/src/tables.rs#L231) |
| `0x7C` | Operand layout: ssf | Decode only | No executor for this profile | [tables.rs:232](../../crates/crysirror-willplus/src/tables.rs#L232) |
| `0x7D` | Operand layout: sf | Decode only | No executor for this profile | [tables.rs:233](../../crates/crysirror-willplus/src/tables.rs#L233) |
| `0x7E` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:234](../../crates/crysirror-willplus/src/tables.rs#L234) |
| `0xC8` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:235](../../crates/crysirror-willplus/src/tables.rs#L235) |
| `0xC9` | Operand layout: sshhh | Decode only | No executor for this profile | [tables.rs:236](../../crates/crysirror-willplus/src/tables.rs#L236) |
| `0xCA` | Operand layout: ss | Decode only | No executor for this profile | [tables.rs:237](../../crates/crysirror-willplus/src/tables.rs#L237) |
| `0xCB` | Operand layout: sbb | Decode only | No executor for this profile | [tables.rs:238](../../crates/crysirror-willplus/src/tables.rs#L238) |
| `0xCC` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:239](../../crates/crysirror-willplus/src/tables.rs#L239) |
| `0xCD` | Operand layout: sssssfb | Decode only | No executor for this profile | [tables.rs:240](../../crates/crysirror-willplus/src/tables.rs#L240) |
| `0xCE` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:241](../../crates/crysirror-willplus/src/tables.rs#L241) |
| `0xCF` | Operand layout: ssf | Decode only | No executor for this profile | [tables.rs:242](../../crates/crysirror-willplus/src/tables.rs#L242) |
| `0xD0` | Operand layout: sh | Decode only | No executor for this profile | [tables.rs:243](../../crates/crysirror-willplus/src/tables.rs#L243) |
| `0xD1` | Operand layout: sh | Decode only | No executor for this profile | [tables.rs:244](../../crates/crysirror-willplus/src/tables.rs#L244) |
| `0xD2` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:245](../../crates/crysirror-willplus/src/tables.rs#L245) |
| `0xD3` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:246](../../crates/crysirror-willplus/src/tables.rs#L246) |
| `0xD4` | Operand layout: shh | Decode only | No executor for this profile | [tables.rs:247](../../crates/crysirror-willplus/src/tables.rs#L247) |
| `0xF8` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:248](../../crates/crysirror-willplus/src/tables.rs#L248) |
| `0xF9` | Operand layout: bs | Decode only | No executor for this profile | [tables.rs:249](../../crates/crysirror-willplus/src/tables.rs#L249) |
| `0xFA` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:250](../../crates/crysirror-willplus/src/tables.rs#L250) |
| `0xFB` | Operand layout: b | Decode only | No executor for this profile | [tables.rs:251](../../crates/crysirror-willplus/src/tables.rs#L251) |
| `0xFC` | Operand layout: h | Decode only | No executor for this profile | [tables.rs:252](../../crates/crysirror-willplus/src/tables.rs#L252) |
| `0xFD` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:253](../../crates/crysirror-willplus/src/tables.rs#L253) |
| `0xFE` | Operand layout: s | Decode only | No executor for this profile | [tables.rs:254](../../crates/crysirror-willplus/src/tables.rs#L254) |
| `0xFF` | Operand layout: none | Decode only | No executor for this profile | [tables.rs:255](../../crates/crysirror-willplus/src/tables.rs#L255) |

## WS2 V3 opcodes

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x00` | Execute execute branch | Empty handler | Original no-op status not established | [vm.rs:1306](../../crates/crysirror-willplus/src/vm.rs#L1306) |
| `0x01` | Conditional branch | Handled | Unknown operator encodings still fail (`compare`) | [vm.rs:1307](../../crates/crysirror-willplus/src/vm.rs#L1307) |
| `0x02` | Jump | Handled | — | [vm.rs:1324](../../crates/crysirror-willplus/src/vm.rs#L1324) |
| `0x04` | Call a script | Handled | — | [vm.rs:1325](../../crates/crysirror-willplus/src/vm.rs#L1325) |
| `0x05` | Return | Handled | — | [vm.rs:1332](../../crates/crysirror-willplus/src/vm.rs#L1332) |
| `0x06` | Jump | Handled | — | [vm.rs:1324](../../crates/crysirror-willplus/src/vm.rs#L1324) |
| `0x07` | Transfer to another script | Handled | — | [vm.rs:1337](../../crates/crysirror-willplus/src/vm.rs#L1337) |
| `0x08` | 0x08: title EXIT | Handled | — | [vm.rs:1473](../../crates/crysirror-willplus/src/vm.rs#L1473) |
| `0x09` | Variable arithmetic/assignment | Handled | Unknown operators, zero division and out-of-range shifts fail (`arithmetic`) | [vm.rs:1350](../../crates/crysirror-willplus/src/vm.rs#L1350) |
| `0x0A` | Operand layout: hf | Decode only | No extracted executor route | [tables.rs:267](../../crates/crysirror-willplus/src/tables.rs#L267) |
| `0x0B` | Set a flag | Handled | — | [vm.rs:1359](../../crates/crysirror-willplus/src/vm.rs#L1359) |
| `0x0C` | Operand layout: hbh* | Decode only | No extracted executor route | [tables.rs:269](../../crates/crysirror-willplus/src/tables.rs#L269) |
| `0x0D` | Fill variable range | Handled | — | [vm.rs:1367](../../crates/crysirror-willplus/src/vm.rs#L1367) |
| `0x0E` | Fill flag range | Handled | — | [vm.rs:1373](../../crates/crysirror-willplus/src/vm.rs#L1373) |
| `0x0F` | Present choices | Handled | — | [vm.rs:1416](../../crates/crysirror-willplus/src/vm.rs#L1416) |
| `0x11` | Start named timer (`sf` layout) | Handled | — | [vm.rs:1489](../../crates/crysirror-willplus/src/vm.rs#L1489) |
| `0x12` | Wait for named timer | Handled | — | [vm.rs:1494](../../crates/crysirror-willplus/src/vm.rs#L1494) |
| `0x13` | Subscript end sync marker | Handled | — | [vm.rs:1503](../../crates/crysirror-willplus/src/vm.rs#L1503) |
| `0x14` | Display message | Handled | — | [vm.rs:1406](../../crates/crysirror-willplus/src/vm.rs#L1406) |
| `0x15` | Set speaker | Handled | — | [vm.rs:1414](../../crates/crysirror-willplus/src/vm.rs#L1414) |
| `0x16` | Close message window | Handled | — | [vm.rs:1415](../../crates/crysirror-willplus/src/vm.rs#L1415) |
| `0x17` | 0x17 / 0x71 close the title/menu reset sequences (after 0x68 b1): clear running tweens and pending queues / screen effe… | Handled | — | [vm.rs:1480](../../crates/crysirror-willplus/src/vm.rs#L1480) |
| `0x18` | Operand layout: bs | Decode only | No extracted executor route | [tables.rs:280](../../crates/crysirror-willplus/src/tables.rs#L280) |
| `0x19` | Operand layout: none | Decode only | No extracted executor route | [tables.rs:281](../../crates/crysirror-willplus/src/tables.rs#L281) |
| `0x1A` | Call Lua | Handled | — | [vm.rs:1518](../../crates/crysirror-willplus/src/vm.rs#L1518) |
| `0x1B` | Open system screen | Handled | Ids 0..9 map through `system_screen`/`screen_action`; other ids fail | [vm.rs:1653](../../crates/crysirror-willplus/src/vm.rs#L1653) |
| `0x1C` | Call Lua | Handled | — | [vm.rs:1569](../../crates/crysirror-willplus/src/vm.rs#L1569) |
| `0x1D` | Execute execute branch | Empty handler | Original no-op status not established | [vm.rs:1462](../../crates/crysirror-willplus/src/vm.rs#L1462) |
| `0x1E` | Play BGM | Handled | — | [vm.rs:1420](../../crates/crysirror-willplus/src/vm.rs#L1420) |
| `0x1F` | Stop BGM | Handled | — | [vm.rs:1426](../../crates/crysirror-willplus/src/vm.rs#L1426) |
| `0x20` | Set volume | Handled | — | [vm.rs:1450](../../crates/crysirror-willplus/src/vm.rs#L1450) |
| `0x21` | Operand layout: shhh | Decode only | No extracted executor route | [tables.rs:289](../../crates/crysirror-willplus/src/tables.rs#L289) |
| `0x22` | Operand layout: sb | Decode only | No extracted executor route | [tables.rs:290](../../crates/crysirror-willplus/src/tables.rs#L290) |
| `0x28` | Play sound/voice | Handled | — | [vm.rs:1439](../../crates/crysirror-willplus/src/vm.rs#L1439) |
| `0x29` | Stop sound | Handled | — | [vm.rs:1426](../../crates/crysirror-willplus/src/vm.rs#L1426) |
| `0x2A` | Set volume | Handled | — | [vm.rs:1450](../../crates/crysirror-willplus/src/vm.rs#L1450) |
| `0x2B` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:294](../../crates/crysirror-willplus/src/tables.rs#L294) |
| `0x2C` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:295](../../crates/crysirror-willplus/src/tables.rs#L295) |
| `0x2D` | Pause or resume sound channel | Handled | — | [vm.rs:1549](../../crates/crysirror-willplus/src/vm.rs#L1549) |
| `0x2E` | Execute execute branch | Empty handler | Original no-op status not established | [vm.rs:1448](../../crates/crysirror-willplus/src/vm.rs#L1448) |
| `0x2F` | Operand layout: shf | Decode only | No extracted executor route | [tables.rs:298](../../crates/crysirror-willplus/src/tables.rs#L298) |
| `0x32` | Set face graphic | Handled | — | [vm.rs:1760](../../crates/crysirror-willplus/src/vm.rs#L1760) |
| `0x33` | Load layer image | Handled | — | [vm.rs:1582](../../crates/crysirror-willplus/src/vm.rs#L1582) |
| `0x34` | Load PNA | Handled | — | [vm.rs:1588](../../crates/crysirror-willplus/src/vm.rs#L1588) |
| `0x35` | Movie control (bind/play asset) | Handled | — | [vm.rs:1606](../../crates/crysirror-willplus/src/vm.rs#L1606) |
| `0x36` | Operand layout: sfffffffbb | Decode only | No extracted executor route | [tables.rs:303](../../crates/crysirror-willplus/src/tables.rs#L303) |
| `0x37` | Erase layers | Handled | — | [vm.rs:1594](../../crates/crysirror-willplus/src/vm.rs#L1594) |
| `0x38` | Clear layer animation/movie state | Handled | — | [vm.rs:1728](../../crates/crysirror-willplus/src/vm.rs#L1728) |
| `0x39` | Select PNA parts | Handled | — | [vm.rs:1605](../../crates/crysirror-willplus/src/vm.rs#L1605) |
| `0x3A` | Movie loop/wait mode (`0` non-blocking, `1`/`2` blocking) | Handled | Modes `0..=2` handled; other modes fail | [vm.rs:1615](../../crates/crysirror-willplus/src/vm.rs#L1615) |
| `0x3B` | Operand layout: sshhhffffffff | Decode only | No extracted executor route | [tables.rs:308](../../crates/crysirror-willplus/src/tables.rs#L308) |
| `0x3C` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:309](../../crates/crysirror-willplus/src/tables.rs#L309) |
| `0x3D` | Enable screen tone filter | Handled | — | [vm.rs:1751](../../crates/crysirror-willplus/src/vm.rs#L1751) |
| `0x3E` | Clear screen tone filter | Handled | — | [vm.rs:1755](../../crates/crysirror-willplus/src/vm.rs#L1755) |
| `0x3F` | Set stacking order | Handled | — | [vm.rs:1616](../../crates/crysirror-willplus/src/vm.rs#L1616) |
| `0x40` | Set layer mask | Handled | — | [vm.rs:1745](../../crates/crysirror-willplus/src/vm.rs#L1745) |
| `0x41` | Operand layout: sb | Decode only | No extracted executor route | [tables.rs:314](../../crates/crysirror-willplus/src/tables.rs#L314) |
| `0x42` | Record layer attributes | Handled | 1 additive, 2 screen-fixed, 3 snapshot-excluded; other ids are recorded | [vm.rs:1752](../../crates/crysirror-willplus/src/vm.rs#L1752) |
| `0x43` | Execute execute branch | Empty handler | Original no-op status not established | [vm.rs:1462](../../crates/crysirror-willplus/src/vm.rs#L1462) |
| `0x44` | Operand layout: ssb | Decode only | No extracted executor route | [tables.rs:317](../../crates/crysirror-willplus/src/tables.rs#L317) |
| `0x45` | Read layer property group | Handled | — | [vm.rs:1621](../../crates/crysirror-willplus/src/vm.rs#L1621) |
| `0x46` | Set layer property group | Handled | Group 10 clip, 11 source crop; empty extent clears | [vm.rs:1641](../../crates/crysirror-willplus/src/vm.rs#L1641) |
| `0x47` | Queue layer tween | Handled | — | [vm.rs:1659](../../crates/crysirror-willplus/src/vm.rs#L1659) |
| `0x48` | Start tween queue | Handled | — | [vm.rs:1671](../../crates/crysirror-willplus/src/vm.rs#L1671) |
| `0x49` | Operand layout: sss | Decode only | No extracted executor route | [tables.rs:322](../../crates/crysirror-willplus/src/tables.rs#L322) |
| `0x4A` | Operand layout: ss | Decode only | No extracted executor route | [tables.rs:323](../../crates/crysirror-willplus/src/tables.rs#L323) |
| `0x4B` | Operand layout: shhffff | Decode only | No extracted executor route | [tables.rs:324](../../crates/crysirror-willplus/src/tables.rs#L324) |
| `0x4C` | Operand layout: shhbffff | Decode only | No extracted executor route | [tables.rs:325](../../crates/crysirror-willplus/src/tables.rs#L325) |
| `0x4D` | Operand layout: sshhbbfffffhf | Decode only | No extracted executor route | [tables.rs:326](../../crates/crysirror-willplus/src/tables.rs#L326) |
| `0x4E` | Operand layout: sshhbbs | Decode only | No extracted executor route | [tables.rs:327](../../crates/crysirror-willplus/src/tables.rs#L327) |
| `0x4F` | Operand layout: sshs | Decode only | No extracted executor route | [tables.rs:328](../../crates/crysirror-willplus/src/tables.rs#L328) |
| `0x50` | Operand layout: ssh | Decode only | No extracted executor route | [tables.rs:329](../../crates/crysirror-willplus/src/tables.rs#L329) |
| `0x51` | Operand layout: sshfb | Decode only | No extracted executor route | [tables.rs:330](../../crates/crysirror-willplus/src/tables.rs#L330) |
| `0x52` | Operand layout: ssfhfbs | Decode only | No extracted executor route | [tables.rs:331](../../crates/crysirror-willplus/src/tables.rs#L331) |
| `0x53` | Stop queued/running layer animation | Handled | — | [vm.rs:1843](../../crates/crysirror-willplus/src/vm.rs#L1843) |
| `0x54` | Operand layout: sss | Decode only | No extracted executor route | [tables.rs:333](../../crates/crysirror-willplus/src/tables.rs#L333) |
| `0x55` | Operand layout: ss | Decode only | No extracted executor route | [tables.rs:334](../../crates/crysirror-willplus/src/tables.rs#L334) |
| `0x56` | Streak weather | Handled | Region, colour, speed, angle, count, length, enable byte | [vm.rs:1704](../../crates/crysirror-willplus/src/vm.rs#L1704) |
| `0x57` | Wait for layer tweens | Handled | — | [vm.rs:1686](../../crates/crysirror-willplus/src/vm.rs#L1686) |
| `0x58` | Layer name | Handled | — | [vm.rs:1695](../../crates/crysirror-willplus/src/vm.rs#L1695) |
| `0x59` | Operand layout: ssh | Decode only | No extracted executor route | [tables.rs:338](../../crates/crysirror-willplus/src/tables.rs#L338) |
| `0x5A` | Operand layout: sh* | Decode only | No extracted executor route | [tables.rs:339](../../crates/crysirror-willplus/src/tables.rs#L339) |
| `0x5B` | Toggle individual PNA layer part visibility | Handled | — | [vm.rs:1893](../../crates/crysirror-willplus/src/vm.rs#L1893) |
| `0x5C` | Streak weather | Handled | Stops the named effect's overlay | [vm.rs:1728](../../crates/crysirror-willplus/src/vm.rs#L1728) |
| `0x5D` | Operand layout: ssb | Decode only | No extracted executor route | [tables.rs:342](../../crates/crysirror-willplus/src/tables.rs#L342) |
| `0x5E` | Operand layout: sff | Decode only | No extracted executor route | [tables.rs:343](../../crates/crysirror-willplus/src/tables.rs#L343) |
| `0x5F` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:344](../../crates/crysirror-willplus/src/tables.rs#L344) |
| `0x60` | Operand layout: hhhh | Decode only | No extracted executor route | [tables.rs:345](../../crates/crysirror-willplus/src/tables.rs#L345) |
| `0x61` | Operand layout: bffff | Decode only | No extracted executor route | [tables.rs:346](../../crates/crysirror-willplus/src/tables.rs#L346) |
| `0x62` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:347](../../crates/crysirror-willplus/src/tables.rs#L347) |
| `0x63` | Operand layout: sb | Decode only | No extracted executor route | [tables.rs:348](../../crates/crysirror-willplus/src/tables.rs#L348) |
| `0x64` | Prepare screen transition | Handled | — | [vm.rs:1777](../../crates/crysirror-willplus/src/vm.rs#L1777) |
| `0x65` | Run screen transition | Handled | — | [vm.rs:1782](../../crates/crysirror-willplus/src/vm.rs#L1782) |
| `0x66` | Set transition rule | Handled | — | [vm.rs:1781](../../crates/crysirror-willplus/src/vm.rs#L1781) |
| `0x67` | Start finite/infinite screen quake (`o[2]` cycle count) | Handled | — | [vm.rs:1952](../../crates/crysirror-willplus/src/vm.rs#L1952) |
| `0x68` | Update state / quake, dirty | Handled | — | [vm.rs:1773](../../crates/crysirror-willplus/src/vm.rs#L1773) |
| `0x69` | Operand layout: sbbfffffhf | Decode only | No extracted executor route | [tables.rs:354](../../crates/crysirror-willplus/src/tables.rs#L354) |
| `0x6A` | Operand layout: shbbs | Decode only | No extracted executor route | [tables.rs:355](../../crates/crysirror-willplus/src/tables.rs#L355) |
| `0x6B` | Operand layout: ss | Decode only | No extracted executor route | [tables.rs:356](../../crates/crysirror-willplus/src/tables.rs#L356) |
| `0x6C` | Operand layout: sff | Decode only | No extracted executor route | [tables.rs:357](../../crates/crysirror-willplus/src/tables.rs#L357) |
| `0x6E` | Execute execute branch | Handled | — | [vm.rs:1733](../../crates/crysirror-willplus/src/vm.rs#L1733) |
| `0x6F` | Execute execute branch | Handled | — | [vm.rs:1742](../../crates/crysirror-willplus/src/vm.rs#L1742) |
| `0x70` | Operand layout: sh | Decode only | No extracted executor route | [tables.rs:360](../../crates/crysirror-willplus/src/tables.rs#L360) |
| `0x71` | Update state / quake, state / rule, dirty | Handled | — | [vm.rs:1485](../../crates/crysirror-willplus/src/vm.rs#L1485) |
| `0x72` | Operand layout: shhs | Decode only | No extracted executor route | [tables.rs:362](../../crates/crysirror-willplus/src/tables.rs#L362) |
| `0x73` | Match bound layer asset name against prefix/empty into flag | Handled | — | [vm.rs:1963](../../crates/crysirror-willplus/src/vm.rs#L1963) |
| `0x74` | Operand layout: ss | Decode only | No extracted executor route | [tables.rs:364](../../crates/crysirror-willplus/src/tables.rs#L364) |
| `0x75` | Bind key to source layer's loaded asset filename | Handled | — | [vm.rs:1979](../../crates/crysirror-willplus/src/vm.rs#L1979) |
| `0x78` | Operand layout: ssbbb | Decode only | No extracted executor route | [tables.rs:366](../../crates/crysirror-willplus/src/tables.rs#L366) |
| `0x79` | Operand layout: ssf | Decode only | No extracted executor route | [tables.rs:367](../../crates/crysirror-willplus/src/tables.rs#L367) |
| `0x7A` | Operand layout: ssfbbs | Decode only | No extracted executor route | [tables.rs:368](../../crates/crysirror-willplus/src/tables.rs#L368) |
| `0x7B` | Operand layout: ss | Decode only | No extracted executor route | [tables.rs:369](../../crates/crysirror-willplus/src/tables.rs#L369) |
| `0x7C` | Operand layout: ssf | Decode only | No extracted executor route | [tables.rs:370](../../crates/crysirror-willplus/src/tables.rs#L370) |
| `0x7D` | Operand layout: sf | Decode only | No extracted executor route | [tables.rs:371](../../crates/crysirror-willplus/src/tables.rs#L371) |
| `0x7E` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:372](../../crates/crysirror-willplus/src/tables.rs#L372) |
| `0x7F` | Operand layout: sfffff | Decode only | No extracted executor route | [tables.rs:373](../../crates/crysirror-willplus/src/tables.rs#L373) |
| `0x80` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:374](../../crates/crysirror-willplus/src/tables.rs#L374) |
| `0x81` | Operand layout: sbsffb | Decode only | No extracted executor route | [tables.rs:375](../../crates/crysirror-willplus/src/tables.rs#L375) |
| `0x82` | Operand layout: ssf | Decode only | No extracted executor route | [tables.rs:376](../../crates/crysirror-willplus/src/tables.rs#L376) |
| `0x83` | Operand layout: ssff | Decode only | No extracted executor route | [tables.rs:377](../../crates/crysirror-willplus/src/tables.rs#L377) |
| `0x84` | Operand layout: sssfhf | Decode only | No extracted executor route | [tables.rs:378](../../crates/crysirror-willplus/src/tables.rs#L378) |
| `0x85` | Operand layout: ssbf | Decode only | No extracted executor route | [tables.rs:379](../../crates/crysirror-willplus/src/tables.rs#L379) |
| `0x86` | Operand layout: sfff | Decode only | No extracted executor route | [tables.rs:380](../../crates/crysirror-willplus/src/tables.rs#L380) |
| `0x87` | Operand layout: sf | Decode only | No extracted executor route | [tables.rs:381](../../crates/crysirror-willplus/src/tables.rs#L381) |
| `0x88` | Operand layout: sssfhf | Decode only | No extracted executor route | [tables.rs:382](../../crates/crysirror-willplus/src/tables.rs#L382) |
| `0x8C` | Operand layout: sssbb | Decode only | No extracted executor route | [tables.rs:383](../../crates/crysirror-willplus/src/tables.rs#L383) |
| `0x8D` | Operand layout: issbbs | Decode only | No extracted executor route | [tables.rs:384](../../crates/crysirror-willplus/src/tables.rs#L384) |
| `0x8E` | Operand layout: issbbs | Decode only | No extracted executor route | [tables.rs:385](../../crates/crysirror-willplus/src/tables.rs#L385) |
| `0x8F` | Operand layout: ss | Decode only | No extracted executor route | [tables.rs:386](../../crates/crysirror-willplus/src/tables.rs#L386) |
| `0x90` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:387](../../crates/crysirror-willplus/src/tables.rs#L387) |
| `0x96` | Operand layout: hffff | Decode only | No extracted executor route | [tables.rs:388](../../crates/crysirror-willplus/src/tables.rs#L388) |
| `0x97` | Operand layout: hbffff | Decode only | No extracted executor route | [tables.rs:389](../../crates/crysirror-willplus/src/tables.rs#L389) |
| `0x98` | Operand layout: shbbfffffhf | Decode only | No extracted executor route | [tables.rs:390](../../crates/crysirror-willplus/src/tables.rs#L390) |
| `0x99` | Operand layout: shbbs | Decode only | No extracted executor route | [tables.rs:391](../../crates/crysirror-willplus/src/tables.rs#L391) |
| `0x9A` | Operand layout: none | Decode only | No extracted executor route | [tables.rs:392](../../crates/crysirror-willplus/src/tables.rs#L392) |
| `0x9B` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:393](../../crates/crysirror-willplus/src/tables.rs#L393) |
| `0x9C` | Operand layout: ss | Decode only | No extracted executor route | [tables.rs:394](../../crates/crysirror-willplus/src/tables.rs#L394) |
| `0x9D` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:395](../../crates/crysirror-willplus/src/tables.rs#L395) |
| `0x9E` | Operand layout: sb | Decode only | No extracted executor route | [tables.rs:396](../../crates/crysirror-willplus/src/tables.rs#L396) |
| `0x9F` | Operand layout: sb | Decode only | No extracted executor route | [tables.rs:397](../../crates/crysirror-willplus/src/tables.rs#L397) |
| `0xC8` | Operand layout: none | Decode only | No extracted executor route | [tables.rs:398](../../crates/crysirror-willplus/src/tables.rs#L398) |
| `0xC9` | Operand layout: sshhhh | Decode only | No extracted executor route | [tables.rs:399](../../crates/crysirror-willplus/src/tables.rs#L399) |
| `0xCA` | Operand layout: ss | Decode only | No extracted executor route | [tables.rs:400](../../crates/crysirror-willplus/src/tables.rs#L400) |
| `0xCB` | Operand layout: sbb | Decode only | No extracted executor route | [tables.rs:401](../../crates/crysirror-willplus/src/tables.rs#L401) |
| `0xCC` | Operand layout: none | Decode only | No extracted executor route | [tables.rs:402](../../crates/crysirror-willplus/src/tables.rs#L402) |
| `0xCD` | Operand layout: sssssfb | Decode only | No extracted executor route | [tables.rs:403](../../crates/crysirror-willplus/src/tables.rs#L403) |
| `0xCE` | Operand layout: b | Decode only | No extracted executor route | [tables.rs:404](../../crates/crysirror-willplus/src/tables.rs#L404) |
| `0xCF` | Operand layout: ssf | Decode only | No extracted executor route | [tables.rs:405](../../crates/crysirror-willplus/src/tables.rs#L405) |
| `0xD0` | Operand layout: sh | Decode only | No extracted executor route | [tables.rs:406](../../crates/crysirror-willplus/src/tables.rs#L406) |
| `0xD1` | Operand layout: sh | Decode only | No extracted executor route | [tables.rs:407](../../crates/crysirror-willplus/src/tables.rs#L407) |
| `0xD2` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:408](../../crates/crysirror-willplus/src/tables.rs#L408) |
| `0xD3` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:409](../../crates/crysirror-willplus/src/tables.rs#L409) |
| `0xD4` | Operand layout: shh | Decode only | No extracted executor route | [tables.rs:410](../../crates/crysirror-willplus/src/tables.rs#L410) |
| `0xE6` | Execute execute branch | Empty handler | Original no-op status not established | [vm.rs:1462](../../crates/crysirror-willplus/src/vm.rs#L1462) |
| `0xE7` | Operand layout: none | Decode only | No extracted executor route | [tables.rs:412](../../crates/crysirror-willplus/src/tables.rs#L412) |
| `0xE8` | Operand layout: none | Decode only | No extracted executor route | [tables.rs:413](../../crates/crysirror-willplus/src/tables.rs#L413) |
| `0xF0` | Operand layout: b | Decode only | No extracted executor route | [tables.rs:414](../../crates/crysirror-willplus/src/tables.rs#L414) |
| `0xF8` | Operand layout: none | Decode only | No extracted executor route | [tables.rs:415](../../crates/crysirror-willplus/src/tables.rs#L415) |
| `0xF9` | Operand layout: bs | Decode only | No extracted executor route | [tables.rs:416](../../crates/crysirror-willplus/src/tables.rs#L416) |
| `0xFA` | Operand layout: none | Decode only | No extracted executor route | [tables.rs:417](../../crates/crysirror-willplus/src/tables.rs#L417) |
| `0xFB` | 0xFB b1/b0 brackets the brand logos in start.ws2 and 0xFD precedes new-game/replay fades; neither has a visible effect … | Empty handler | Original no-op status not established | [vm.rs:1465](../../crates/crysirror-willplus/src/vm.rs#L1465) |
| `0xFC` | 0xFC h: system voice by SYSVOICE_* id (h1 = SYSVOICE_STARTUP after the brand logo), played by the Lua layer | Handled | — | [vm.rs:1468](../../crates/crysirror-willplus/src/vm.rs#L1468) |
| `0xFD` | 0xFB b1/b0 brackets the brand logos in start.ws2 and 0xFD precedes new-game/replay fades; neither has a visible effect … | Empty handler | Original no-op status not established | [vm.rs:1465](../../crates/crysirror-willplus/src/vm.rs#L1465) |
| `0xFE` | Operand layout: s | Decode only | No extracted executor route | [tables.rs:421](../../crates/crysirror-willplus/src/tables.rs#L421) |
| `0xFF` | End script | Handled | — | [vm.rs:1341](../../crates/crysirror-willplus/src/vm.rs#L1341) |

## Subselectors and conditional dispatch

Patterns retain their source namespace and guards. `_` is the fallback of that table. Boolean/optional results follow the function's return contract. Call-site names identify the implementation to inspect, including indirect service calls.

### Layers.rs / ease

```rust
fn ease(kind: i64, t: f64) -> f64
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `1` | Local state/value operations | Handled | [173](../../crates/crysirror-willplus/src/layers.rs#L173) |
| `kind` | `2` | Local state/value operations | Handled | [174](../../crates/crysirror-willplus/src/layers.rs#L174) |
| `kind` | `3` | Local state/value operations | Handled | [175](../../crates/crysirror-willplus/src/layers.rs#L175) |
| `kind` | `_` | Local state/value operations | Handled | [176](../../crates/crysirror-willplus/src/layers.rs#L176) |

### Layers.rs / Layers::call

```rust
fn call(&mut self, method: &str, args: &[Value], now: u64, cursor: [f64; 2], geometry: &mut dyn Geometry) -> Result<Vec<Value>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `method` | `_` | Local state/value operations | Handled | [370](../../crates/crysirror-willplus/src/layers.rs#L370) |
| `condition; under method="forwardLayerOrder" \| "swapLayerOrder"` | `method == "swapLayerOrder"` | Local state/value operations | Handled | [757](../../crates/crysirror-willplus/src/layers.rs#L757) |
| `method` | `other` | Local state/value operations | Unsupported: AdvHD lua_Layers:{other} is not connected | [830](../../crates/crysirror-willplus/src/layers.rs#L830) |

### Log.rs / call

```rust
fn call(layers: &mut Layers, log: &[LogEntry], fonts: &BTreeMap<(String, String), crate::vm::FontStyle>, method: &str, args: &[Value], redraw: &mut bool) -> Result<Option<Vec<Value>>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `method == "insertLogLayer"` | Params::default, BTreeMap::new | Handled | [109](../../crates/crysirror-willplus/src/log.rs#L109) |
| `method` | `_` | Local state/value operations | Handled | [173](../../crates/crysirror-willplus/src/log.rs#L173) |

### Program.rs / Decoder<'_, F>::instruction

```rust
fn instruction(&mut self, choice_body: bool) -> Result<Instruction>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `opcode == 0x0f && choice_body` | self.operands, self.instruction | Handled | [136](../../crates/crysirror-willplus/src/program.rs#L136) |

### Save.rs / file_name

```rust
fn file_name(mode: i64, slot: i64) -> Option<String>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `mode` | `MODE_NORMAL if (1..=999).contains(&slot)` | Local state/value operations | Handled | [58](../../crates/crysirror-willplus/src/save.rs#L58) |
| `mode` | `MODE_QUICK if (1..=5).contains(&slot)` | Local state/value operations | Handled | [59](../../crates/crysirror-willplus/src/save.rs#L59) |
| `mode` | `MODE_AUTO if (1..=5).contains(&slot)` | Local state/value operations | Handled | [60](../../crates/crysirror-willplus/src/save.rs#L60) |
| `mode` | `MODE_SELECT` | Local state/value operations | Handled | [61](../../crates/crysirror-willplus/src/save.rs#L61) |
| `mode` | `MODE_RESUME` | Local state/value operations | Handled | [62](../../crates/crysirror-willplus/src/save.rs#L62) |
| `mode` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [63](../../crates/crysirror-willplus/src/save.rs#L63) |

### Save.rs / Machine::run_processes

```rust
fn run_processes(&mut self, host: &mut dyn HostServices) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"LUA_PROCESS_SAVEGAME"` | self.save_to | Handled | [253](../../crates/crysirror-willplus/src/save.rs#L253) |
| `name` | `"LUA_PROCESS_QUICKSAVEGAME"` | self.newest, self.save_to | Handled | [254](../../crates/crysirror-willplus/src/save.rs#L254) |
| `name` | `"LUA_PROCESS_SELECTSAVEGAME"` | self.save_to | Handled | [258](../../crates/crysirror-willplus/src/save.rs#L258) |
| `name` | `"LUA_PROCESS_LOADGAME"` | self.load_from | Handled | [259](../../crates/crysirror-willplus/src/save.rs#L259) |
| `name` | `"LUA_PROCESS_QUICKLOADGAME"` | self.newest, self.load_from | Handled | [260](../../crates/crysirror-willplus/src/save.rs#L260) |
| `name` | `"LUA_PROCESS_AUTOLOADGAME"` | self.newest, self.load_from | Handled | [264](../../crates/crysirror-willplus/src/save.rs#L264) |
| `name` | `"LUA_PROCESS_SELECTLOADGAME"` | self.load_from | Handled | [268](../../crates/crysirror-willplus/src/save.rs#L268) |
| `name` | `"LUA_PROCESS_RESUMEGAME"` | self.load_from | Handled | [269](../../crates/crysirror-willplus/src/save.rs#L269) |
| `name` | `"LUA_PROCESS_TITLE"` | self.to_title | Handled | [270](../../crates/crysirror-willplus/src/save.rs#L270) |
| `name` | `"LUA_PROCESS_BACKGAME"` | usize::try_from, self.state.log.len, self.state.log.truncate, self.load_state | Handled | [273](../../crates/crysirror-willplus/src/save.rs#L273) |
| `name` | `"LUA_PROCESS_QUIT"` | self.save_global | Handled | [279](../../crates/crysirror-willplus/src/save.rs#L279) |
| `name` | `"LUA_PROCESS_VOICEREPEAT"` | self.state.line_voice.clone, crate::vm::sound_channel, self.play | Handled | [283](../../crates/crysirror-willplus/src/save.rs#L283) |
| `name` | `"LUA_PROCESS_LOG_VOICEPLAY"` | usize::try_from, self.state.log.get, crate::vm::sound_channel, self.play | Handled | [289](../../crates/crysirror-willplus/src/save.rs#L289) |
| `name` | `"LUA_PROCESS_UPDATEDATA" \| "LUA_PROCESS_UPDATEMSGSPEED" \| "LUA_PROCESS_UPDATEBGMCUT" \| "LUA_PROCESS_UPDATEBGV" \| "LUA_PROCESS_ASPECTMODE" \| "LUA_PROCESS_SCREENMODE" \| "LUA_PROCESS_MINIMIZED" \| "LUA_PROCESS_MOUSEMOVE" \| "LUA_PROCESS_CHANGELANGUAGE" \| "LUA_PROCESS_RTSNAP"` | Local state/value operations | Empty handler: Original no-op status not established | [299](../../crates/crysirror-willplus/src/save.rs#L299) |
| `name` | `other` | Local state/value operations | Unsupported: AdvHD NeedProcess({other}, {argument}) is not connected | [301](../../crates/crysirror-willplus/src/save.rs#L301) |

### Vm.rs / ease

```rust
fn ease(mode: u8, t: f32) -> f32
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `mode` | `2` | Local state/value operations | Handled | [318](../../crates/crysirror-willplus/src/vm.rs#L318) |
| `mode` | `3` | Local state/value operations | Handled | [319](../../crates/crysirror-willplus/src/vm.rs#L319) |
| `mode` | `_` | Local state/value operations | Handled | [320](../../crates/crysirror-willplus/src/vm.rs#L320) |

### Vm.rs / compare

```rust
pub fn compare(op: u8, current: f32, value: f32) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op & 0x7f` | `0` | Local state/value operations (`current >= value`) | Handled | [368](../../crates/crysirror-willplus/src/vm.rs#L368) |
| `op & 0x7f` | `1` | Local state/value operations (`current <= value`) | Handled | [369](../../crates/crysirror-willplus/src/vm.rs#L369) |
| `op & 0x7f` | `2` | Local state/value operations (`current == value`) | Handled | [370](../../crates/crysirror-willplus/src/vm.rs#L370) |
| `op & 0x7f` | `3` | Local state/value operations (`current != value`) | Handled | [371](../../crates/crysirror-willplus/src/vm.rs#L371) |
| `op & 0x7f` | `4` | Local state/value operations (`current > value`) | Handled | [372](../../crates/crysirror-willplus/src/vm.rs#L372) |
| `op & 0x7f` | `5` | Local state/value operations (`current < value`) | Handled | [373](../../crates/crysirror-willplus/src/vm.rs#L373) |
| `op & 0x7f` | `other` | Local state/value operations | Unsupported: AdvHD 0x01 comparison operator {other} is not connected | [374](../../crates/crysirror-willplus/src/vm.rs#L374) |

### Vm.rs / arithmetic

```rust
pub fn arithmetic(op: u8, current: f32, operand: f32) -> Result<f32>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op & 0x7f` | `0` | Local state/value operations (assign) | Handled | [386](../../crates/crysirror-willplus/src/vm.rs#L386) |
| `op & 0x7f` | `1` | Local state/value operations (subtract) | Handled | [387](../../crates/crysirror-willplus/src/vm.rs#L387) |
| `op & 0x7f` | `2` | Local state/value operations (add) | Handled | [388](../../crates/crysirror-willplus/src/vm.rs#L388) |
| `op & 0x7f` | `3` | Local state/value operations (multiply) | Handled | [389](../../crates/crysirror-willplus/src/vm.rs#L389) |
| `op & 0x7f` | `4` | Local state/value operations (divide) | Handled | [390](../../crates/crysirror-willplus/src/vm.rs#L390) |
| `op & 0x7f` | `5` | Local state/value operations (modulo) | Handled | [394](../../crates/crysirror-willplus/src/vm.rs#L394) |
| `op & 0x7f` | `6` | Local state/value operations (and) | Handled | [398](../../crates/crysirror-willplus/src/vm.rs#L398) |
| `op & 0x7f` | `7` | Local state/value operations (or) | Handled | [399](../../crates/crysirror-willplus/src/vm.rs#L399) |
| `op & 0x7f` | `8` | Local state/value operations (xor) | Handled | [400](../../crates/crysirror-willplus/src/vm.rs#L400) |
| `op & 0x7f` | `9` | Local state/value operations (shift left) | Handled | [401](../../crates/crysirror-willplus/src/vm.rs#L401) |
| `op & 0x7f` | `10` | Local state/value operations (shift right) | Handled | [405](../../crates/crysirror-willplus/src/vm.rs#L405) |
| `op & 0x7f` | `11` | Local state/value operations (negate) | Handled | [409](../../crates/crysirror-willplus/src/vm.rs#L409) |
| `op & 0x7f` | `other` | Local state/value operations | Unsupported: AdvHD 0x09 operator {other} is not connected | [410](../../crates/crysirror-willplus/src/vm.rs#L410) |

### Vm.rs / screen_action

```rust
pub fn screen_action(screen: SystemScreen) -> ScreenAction
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `screen` | `SystemScreen::Config` | The config window | OpenConfig(0) | [467](../../crates/crysirror-willplus/src/vm.rs#L467) |
| `screen` | `SystemScreen::Sound` | The config window | OpenConfig(1) | [468](../../crates/crysirror-willplus/src/vm.rs#L468) |
| `screen` | `SystemScreen::Text` | The config window | OpenConfig(2) | [469](../../crates/crysirror-willplus/src/vm.rs#L469) |
| `screen` | `SystemScreen::Save` | The config window | OpenConfig(4) | [470](../../crates/crysirror-willplus/src/vm.rs#L470) |
| `screen` | `SystemScreen::Load` | The config window | OpenConfig(5) | [471](../../crates/crysirror-willplus/src/vm.rs#L471) |
| `screen` | `SystemScreen::Backlog` | `openMessageLog` | OpenBacklog | [472](../../crates/crysirror-willplus/src/vm.rs#L472) |
| `screen` | `SystemScreen::Gallery` | `openGalleryTitle` | OpenGallery | [473](../../crates/crysirror-willplus/src/vm.rs#L473) |
| `screen` | `SystemScreen::Title` | `to_title` | ReturnToTitle | [474](../../crates/crysirror-willplus/src/vm.rs#L474) |
| `screen` | `SystemScreen::Quit` | `save_global` then halt | Quit | [475](../../crates/crysirror-willplus/src/vm.rs#L475) |

### Vm.rs / Bridge<'_>::cfunc

```rust
fn cfunc(&mut self, name: &str, args: &[crysirror_lua::Value]) -> Result<Vec<crysirror_lua::Value>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `other` | Local state/value operations | Unsupported: AdvHD cfunc.{other} is not connected | [1719](../../crates/crysirror-willplus/src/vm.rs#L1719) |

### Vm.rs / Bridge<'_>::file_method

```rust
fn file_method(&mut self, this: u32, name: &str, a: &[crysirror_lua::Value]) -> Result<Vec<crysirror_lua::Value>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"read"` | Local state/value operations | Handled: `*n`/`*l`/`*a` formats handled (default `*l`); other formats fail | [1897](../../crates/crysirror-willplus/src/vm.rs#L1897) |
| `name` | `"write"` | Local state/value operations | Handled | [1924](../../crates/crysirror-willplus/src/vm.rs#L1924) |
| `name` | `"close"` | VfsPath::new, self.services.write_atomic, self.registry.objects.remove | Handled | [1931](../../crates/crysirror-willplus/src/vm.rs#L1931) |
| `name` | `other` | Local state/value operations | Unsupported: AdvHD file:{other} is not connected | [1940](../../crates/crysirror-willplus/src/vm.rs#L1940) |

### Vm.rs / Bridge<'_>::library

```rust
fn library(&mut self, (lib, name): (&str, &str), args: &[crysirror_lua::Value]) -> Result<Vec<crysirror_lua::Value>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `(lib, name)` | `("os", "time")` | Local state/value operations | Handled | [1949](../../crates/crysirror-willplus/src/vm.rs#L1949) |
| `(lib, name)` | `("os", "clock")` | Local state/value operations | Handled | [1950](../../crates/crysirror-willplus/src/vm.rs#L1950) |
| `(lib, name)` | `("os", "date")` | i64::from | Handled: `%Y`/`%m`/`%d`/`%H`/`%M`/`%S` specifiers handled; other `%` formats fail | [1951](../../crates/crysirror-willplus/src/vm.rs#L1951) |
| `(lib, name)` | `("os", "remove")` | self.services.storage | Handled | [1960](../../crates/crysirror-willplus/src/vm.rs#L1960) |
| `(lib, name)` | `("io", "open")` | Vec::new, self.services.storage, self.registry.add | Handled | [1968](../../crates/crysirror-willplus/src/vm.rs#L1968) |
| `(lib, name)` | `other` | Local state/value operations | Unsupported: AdvHD {}.{} is not connected | [1987](../../crates/crysirror-willplus/src/vm.rs#L1987) |

### Vm.rs / Bridge<'_>::method

```rust
fn method(&mut self, lua: &mut crysirror_lua::Lua, object: crate::system::Object, id: u32, name: &str, args: &[crysirror_lua::Value]) -> Result<Vec<crysirror_lua::Value>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name; under (class, name)=("lua_Layers", _)` | `"create"` | Local state/value operations | Handled | [1745](../../crates/crysirror-willplus/src/vm.rs#L1745) |
| `name; under (class, name)=("lua_Layers", _)` | `_` | crate::log::call, self.state.ui.call | Handled | [1746](../../crates/crysirror-willplus/src/vm.rs#L1746) |
| `(class, name)` | `(class, name)` | Local state/value operations | Unsupported: AdvHD {class}:{name} is not connected | [1859](../../crates/crysirror-willplus/src/vm.rs#L1859) |

### Vm.rs / Machine::execute

```rust
pub fn execute(&mut self, host: &mut dyn HostServices, program: &Program, i: &Instruction, now: u64) -> Result<Option<VmYield>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under i.opcode=0x01` | `op & 0x80 != 0` | self.var | Handled | [1307](../../crates/crysirror-willplus/src/vm.rs#L1307) |
| `condition; under i.opcode=0x01` | `op & 0x80 == 0` | self.state.flags | Handled | [1307](../../crates/crysirror-willplus/src/vm.rs#L1307) |
| `condition; under i.opcode=0x01` | `compare(op & 0x7f, current, value)?` | `compare` (below) | Handled | [1315](../../crates/crysirror-willplus/src/vm.rs#L1315) |
| `condition; under i.opcode=0x09` | `op & 0x80 != 0` | self.var | Handled | [1350](../../crates/crysirror-willplus/src/vm.rs#L1350) |
| `condition; under i.opcode=0x09` | `arithmetic(op & 0x7f, current, operand)?` | `arithmetic` (below) | Handled | [1358](../../crates/crysirror-willplus/src/vm.rs#L1358) |
| `condition; under i.opcode=0x1f \| 0x29` | `id == "*"` | self.state.channels.iter | Handled | [1426](../../crates/crysirror-willplus/src/vm.rs#L1426) |
| `condition; under i.opcode=0x1f \| 0x29` | `id == "*"` | self.state.music.clear | Handled | [1426](../../crates/crysirror-willplus/src/vm.rs#L1426) |
| `condition; under i.opcode=0x28` | `id.starts_with("char")` | Local state/value operations | Handled | [1439](../../crates/crysirror-willplus/src/vm.rs#L1439) |
| `condition; under i.opcode=0x57` | `short(&o[1])? != 0 && self.tweens_pending(&name)` | Wait::Tweens, VmYield::WaitUntil | Handled | [1686](../../crates/crysirror-willplus/src/vm.rs#L1686) |
| `i.opcode` | `other` | Local state/value operations | Unsupported: AdvHD WS2 opcode {other:#04x} is not connected | [1801](../../crates/crysirror-willplus/src/vm.rs#L1801) |

### Vm.rs / Machine::flush

```rust
fn flush(&mut self, host: &mut dyn HostServices) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(id) = op["layer"]["id"].as_u64()` | Local state/value operations | Handled | [544](../../crates/crysirror-willplus/src/vm.rs#L544) |

### Vm.rs / Machine::flush_system

```rust
fn flush_system(&mut self, host: &mut dyn HostServices, ops: &mut Vec<Json>, live: &mut BTreeSet<u32>) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under &item.kind=Kind::Pna { path }` | `!sub.visible \|\| sub.params.color[3] <= 0.` | Local state/value operations | Handled | [701](../../crates/crysirror-willplus/src/vm.rs#L701) |
| `condition; under &item.kind=Kind::Text { size, margins, line, text, font_size, color, edge, reveal }` | `set.name == "system" && item.key == "Txt01"` | self.state.msg.page.clone, self.message_visible, host.now_ms | Handled | [768](../../crates/crysirror-willplus/src/vm.rs#L768) |
| `condition; under &item.kind=Kind::Text { size, margins, line, text, font_size, color, edge, reveal }` | `set.name == "system" && item.key == "Name01"` | self.state.speaker_raw.is_empty, self.state.speaker.clone, self.state.speaker_raw.clone | Handled | [770](../../crates/crysirror-willplus/src/vm.rs#L770) |

### Vm.rs / Machine::lua_call

```rust
fn lua_call(&mut self, host: &mut dyn HostServices, name: &str, args: Vec<crysirror_lua::Value>) -> Result<Vec<crysirror_lua::Value>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!self.state.system_ready && !matches!(name, "initLegacyGame" \| "initSystemScreen" \| "checkInitVersion")` | self.lua_call, std::env::var_os | Handled | [390](../../crates/crysirror-willplus/src/vm.rs#L390) |
| `condition` | `matches!(name, "initLegacyGame" \| "initSystemScreen" \| "checkInitVersion")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [390](../../crates/crysirror-willplus/src/vm.rs#L390) |

### Vm.rs / Machine::shake

```rust
fn shake(&mut self, now: u64) -> [f32; 2]
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `quake.kind == 4` | Local state/value operations | Handled | [940](../../crates/crysirror-willplus/src/vm.rs#L940) |

### Vm.rs / Machine::step

```rust
fn step(&mut self, host: &mut dyn HostServices, input: InputFrame, budget: u32) -> Result<VmYield>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `spec.split_once(':').is_some_and(\|(scene, pc)\| scene.eq_ignore_ascii_case(&self.state.scene) && u32::from_str_radix(pc.trim_start_matches("0x"), 16) == Ok(instruction.pc))` | self.flush, VmYield::WaitUntil | Handled | [1075](../../crates/crysirror-willplus/src/vm.rs#L1075) |

### Vm.rs / Machine::tick_tweens

```rust
fn tick_tweens(&mut self, now: u64) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `track.mode == 1` | Local state/value operations | Handled | [901](../../crates/crysirror-willplus/src/vm.rs#L901) |