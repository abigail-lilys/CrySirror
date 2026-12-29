# LiveMaker

Adapter: [crysirror-livemaker](../../crates/crysirror-livemaker/README.md) (`adopt`).
Shared formats: `livemaker/vf`, `livemaker/gal`, `livemaker/galx` in
`crates/crysirror-formats-arc/src/livemaker.rs`.

These tables are maintained by hand. `tools/native_api_inventory.py` has no
LiveMaker profile yet.

## ABI

| Item | Contract |
| --- | --- |
| Profiles | LSB 103..=117 (LiveMaker 2: 103..=116, 3: 117); TpWord 100..=105; VF directory 100..=102 |
| Command identity | One byte `CommandType` 0x00..=0x3F, then `Indent u32, Mute u8, NotUpdate u8, LineNo u32` |
| PC unit | Index into the chart's command list. Jump/Call labels and While/Break/Continue targets are command indices |
| Operands | `TLiveParser`: a list of `(op, result name, [func], operands)` entries; `____` names are parser temporaries. Operand types: Var, Int (i32), Float (80-bit), Flag (u8), Str (CP932) |
| Component commands | One parser per property enabled in the chart's per-type flag stream, in ascending property id order |
| Version gates | Exactly as serialized: Wait/TextIns/MovieStop/Flip StopEvent `> 0x6A`, Flip Source `> 0x64`, DifferenceOnly `> 0x74`, GameSave Label `> 0x68`, PropMotion Paused `> 0x6B`, CallHist/FormatHist `> 0x6E` |

## Execution and coverage

A chart that runs off its end returns to its caller. Live components can keep an event-driven project running after its last chart frame returns. Waiting frames retain their own event policy, caller parameters and result reference. Three conditional compilation markers advance the runtime PC, as in the original base Execute at 0x1933d0.

The component and expression registries describe dispatch, not equivalence. The two examined retail projects use LSB 117. Their scripts do not exercise every registered operation. The exact command names, operand schemas and version gates are in [lsb.rs](../../crates/crysirror-livemaker/src/lsb.rs). [vm.rs](../../crates/crysirror-livemaker/src/vm.rs) implements command execution and component callbacks.

| Command group | Current behavior | Remaining coverage |
| --- | --- | --- |
| Flow, waits, variables and events | Frame-local variables, Call parameters/results, wait clocks, StopEvent, timers, PC reset and input-raised callbacks | Cross-version equivalence and all callbacks have not been exercised |
| Image, caption, CG caption and message boxes | Shared image, atlas and font rendering, measured caption rows, text playback, read-page flags | Per-character decorations, inline image presentation, rich text history and some layout rules |
| Menu, preview menu, button, edit and memo | Shared text editor, pointer press/release capture, menu state images, grouped button selection, XML 200 and binary 100–106 preview menus | Pixel masks, all preview animations, IME state, keyboard and focus parity |
| Range controls | Two-state track sheets, thumb/arrow sprite states, dragging, scroll pages, arrow repeat and animated gauge gain/loss | Retail appearance and event ordering across versions |
| History | Records completed pages, supports named format geometry, page and pixel windows and maximum page counts | Decorated glyphs, inline pictures and exact font-dependent line breaking |
| Sound, movie, cinema, Flip and PropMotion | Shared audio/video, image and sound cinema tracks, chain timing, independent X/Y movement and scale easing, mutable clip properties, instant/fade transitions and timed component property changes | Additional clip classes and properties, transition masks and other wipes |
| Save, load, status and cabinets | Adapter slots restore VM objects and source audio position; read-page data remains independent of slots | Original LiveMaker save.dat interchange |
| MapImgNew and TileNew | Image-map rectangle, ellipse and polygon regions drive hover drawing and selection. Tile sprites use scrolling, flipping and repeated texture coordinates. | Map keyboard navigation and cross-version pixel checks |
| ParticleNew, FireNew, WaveNew | The chart reader recognizes these three constructors. | Component execution and rendering |

The file commands distinguish process memory, per-game writable files and mounted read-only assets. SaveScreen requests a detached scene capture and a GAL encoding worker. ExtractFile enumerates the requested directory with DOS wildcard rules, supports multiple patterns and waits for displayed overwrite decisions. Desktop destinations are limited to directories exposed by the host. SaveScreen does not yet include separately presented UI widgets.

## Expression functions

The registry contains 171 function IDs. 68 dispatch to the value evaluator, 100 to the VM and 3 remain open. These are dispatch counts. Individual operand variants and host operations have their own verification boundaries.

| ID | Function | Dispatch |
| --- | --- | --- |
| `0x00` | IntToStr | Value evaluator |
| `0x01` | IntToHex | Value evaluator |
| `0x02` | GetProp | VM |
| `0x03` | SetProp | VM |
| `0x04` | GetArraySize | VM |
| `0x05` | Length | Value evaluator |
| `0x06` | JLength | Value evaluator |
| `0x07` | Copy | Value evaluator |
| `0x08` | JCopy | Value evaluator |
| `0x09` | Delete | Value evaluator |
| `0x0A` | JDelete | Value evaluator |
| `0x0B` | Insert | Value evaluator |
| `0x0C` | JInsert | Value evaluator |
| `0x0D` | CompareStr | Value evaluator |
| `0x0E` | CompareText | Value evaluator |
| `0x0F` | Pos | Value evaluator |
| `0x10` | JPos | Value evaluator |
| `0x11` | Trim | Value evaluator |
| `0x12` | JTrim | Value evaluator |
| `0x13` | Exists | VM |
| `0x14` | Not | Value evaluator |
| `0x15` | SetArray | VM |
| `0x16` | FillMem | VM |
| `0x17` | CopyMem | VM |
| `0x18` | GetCheck | VM |
| `0x19` | SetCheck | VM |
| `0x1A` | Random | Value evaluator |
| `0x1B` | GetSaveCaption | VM |
| `0x1C` | ArrayToString | VM |
| `0x1D` | StringToArray | VM |
| `0x1E` | IndexOfStr | VM |
| `0x1F` | SortStr | Value evaluator |
| `0x20` | ListCompo | VM |
| `0x21` | ToClientX | VM |
| `0x22` | ToClientY | VM |
| `0x23` | ToScreenX | VM |
| `0x24` | ToScreenY | VM |
| `0x25` | Int | Value evaluator |
| `0x26` | Float | Value evaluator |
| `0x27` | Sin | Value evaluator |
| `0x28` | Cos | Value evaluator |
| `0x29` | Tan | Value evaluator |
| `0x2A` | ArcSin | Value evaluator |
| `0x2B` | ArcCos | Value evaluator |
| `0x2C` | ArcTan | Value evaluator |
| `0x2D` | ArcTan2 | Value evaluator |
| `0x2E` | Hypot | Value evaluator |
| `0x2F` | IndexOfMenu | VM |
| `0x30` | Abs | Value evaluator |
| `0x31` | Fabs | Value evaluator |
| `0x32` | VarExists | VM |
| `0x33` | EncodeDate | Value evaluator |
| `0x34` | EncodeTime | Value evaluator |
| `0x35` | DecodeDate | Value evaluator |
| `0x36` | DecodeTime | Value evaluator |
| `0x37` | GetYear | Value evaluator |
| `0x38` | GetMonth | Value evaluator |
| `0x39` | GetDay | Value evaluator |
| `0x3A` | GetHour | Value evaluator |
| `0x3B` | GetMin | Value evaluator |
| `0x3C` | GetSec | Value evaluator |
| `0x3D` | GetWeek | Value evaluator |
| `0x3E` | GetWeekStr | Value evaluator |
| `0x3F` | GetWeekJStr | Value evaluator |
| `0x40` | FixStr | Value evaluator |
| `0x41` | GetDisplayMode | VM |
| `0x42` | AddArray | VM |
| `0x43` | InsertArray | VM |
| `0x44` | DeleteArray | VM |
| `0x45` | InPrimary | VM |
| `0x46` | CopyArray | VM |
| `0x47` | FileExists | VM |
| `0x48` | LoadTextFile | VM |
| `0x49` | LowerCase | Value evaluator |
| `0x4A` | UpperCase | Value evaluator |
| `0x4B` | ExtractFilePath | Value evaluator |
| `0x4C` | ExtractFileName | Value evaluator |
| `0x4D` | ExtractFileExt | Value evaluator |
| `0x4E` | IsPathDelimiter | Value evaluator |
| `0x4F` | AddBackSlash | Value evaluator |
| `0x50` | ChangeFileExt | Value evaluator |
| `0x51` | IsDelimiter | Value evaluator |
| `0x52` | StringOfChar | Value evaluator |
| `0x53` | StringReplace | Value evaluator |
| `0x54` | AssignTemp | VM |
| `0x55` | HanToZen | Value evaluator |
| `0x56` | ZenToHan | Value evaluator |
| `0x57` | DBCreateTable | VM |
| `0x58` | DBSetActive | VM |
| `0x59` | DBAddField | VM |
| `0x5A` | DBSetRecNo | VM |
| `0x5B` | DBInsert | VM |
| `0x5C` | DBDelete | VM |
| `0x5D` | DBGetInt | VM |
| `0x5E` | DBSetInt | VM |
| `0x5F` | DBGetFloat | VM |
| `0x60` | DBSetFloat | VM |
| `0x61` | DBGetBool | VM |
| `0x62` | DBSetBool | VM |
| `0x63` | DBGetStr | VM |
| `0x64` | DBSetStr | VM |
| `0x65` | DBRecordCount | VM |
| `0x66` | DBFindFirst | VM |
| `0x67` | DBFindLast | VM |
| `0x68` | DBFindNext | VM |
| `0x69` | DBFindPrior | VM |
| `0x6A` | DBLocate | VM |
| `0x6B` | DBLoadTsvFile | VM |
| `0x6C` | DBDirectGetInt | VM |
| `0x6D` | DBDirectSetInt | VM |
| `0x6E` | DBDirectGetFloat | VM |
| `0x6F` | DBDirectSetFloat | VM |
| `0x70` | DBDirectGetBool | VM |
| `0x71` | DBDirectSetBool | VM |
| `0x72` | DBDirectGetStr | VM |
| `0x73` | DBDirectSetStr | VM |
| `0x74` | DBCopyTable | VM |
| `0x75` | DBDeleteTable | VM |
| `0x76` | DBInsertTable | VM |
| `0x77` | DBCopy | VM |
| `0x78` | DBClearTable | VM |
| `0x79` | DBSort | VM |
| `0x7A` | DBGetActive | VM |
| `0x7B` | DBGetRecNo | VM |
| `0x7C` | DBClearRecord | VM |
| `0x7D` | SetWallPaper | Open |
| `0x7E` | Min | Value evaluator |
| `0x7F` | Max | Value evaluator |
| `0x80` | Fmin | Value evaluator |
| `0x81` | Fmax | Value evaluator |
| `0x82` | GetVarType | VM |
| `0x83` | GetEnabled | VM |
| `0x84` | SetEnabled | VM |
| `0x85` | AddDelimiter | Value evaluator |
| `0x86` | ListSaveCaption | VM |
| `0x87` | OpenUrl | VM |
| `0x88` | Calc | VM |
| `0x89` | SaveScreen | VM |
| `0x8A` | StrToIntDef | Value evaluator |
| `0x8B` | StrToFloatDef | Value evaluator |
| `0x8C` | GetVisible | VM |
| `0x8D` | SetVisible | VM |
| `0x8E` | GetHistoryCount | VM |
| `0x8F` | GetHistoryMaxCount | VM |
| `0x90` | SetHistoryMaxCount | VM |
| `0x91` | GetGroupIndex | VM |
| `0x92` | GetSelected | VM |
| `0x93` | SetSelected | VM |
| `0x94` | SelectOpenFile | VM |
| `0x95` | SelectSaveFile | VM |
| `0x96` | SelectDirectory | VM |
| `0x97` | ExtractFile | VM |
| `0x98` | Chr | Value evaluator |
| `0x99` | Ord | Value evaluator |
| `0x9A` | InCabinet | VM |
| `0x9B` | PushVar | VM |
| `0x9C` | PopVar | VM |
| `0x9D` | DeleteStack | VM |
| `0x9E` | CopyFile | VM |
| `0x9F` | DBGetTableCount | VM |
| `0xA0` | DBGetTable | VM |
| `0xA1` | CreateObject | VM |
| `0xA2` | DeleteObject | VM |
| `0xA3` | GetItem | VM |
| `0xA4` | UniqueArray | Value evaluator |
| `0xA5` | TrimArray | VM |
| `0xA6` | GetImeOpened | Open |
| `0xA7` | SetImeOpened | Open |
| `0xA8` | Alert | VM |
| `0xA9` | GetCinemaProp | VM |
| `0xAA` | SetCinemaProp | VM |

See the dated validation record for retail observations and focused tests. Native addresses in the source refer to the 102 Processing v1.02 executable unless qualified.
