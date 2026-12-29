# Custom Maid 3D 2

[Engine Wiki](../README.md) · Adapter ID: `cm3d2`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| Custom Maid 3D 2 | Save / load | Reached day 2 and exercised a save slot from the daytime menu. |

## Implementation and references

- [Adapter guide](../../../crates/crysirror-cm3d2/README.md)
- [Implementation](../../../crates/crysirror-cm3d2/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/cm3d2.rs)

## Known gaps

- **Game logic.** Scene-specific branches beyond the installed-data runs in `SceneUserEdit`, `SceneEdit`, `SceneCharacterSelect`, `SceneDaily`, `SceneStartDaily`, `SceneYotogi`, `SceneMaidManagement`, `SceneShop`, `SceneTrophy`, `SceneTryInfo`, `SceneToTitle`, `SceneSingleEffect`, `SceneStaffRoll`, `SceneDance_DDFL`, and `SceneCompetitiveShow`; the remaining ~90 KAG tags of `BaseKagManager`/`ADVKagManager`/ `YotogiKagManager`/`MotionKagManager`, the 45 remaining TJS functions of `ScriptManager.Initialize`, unverified message-window voice behavior, unported settings controls and save variants, `CharacterMgr`/`Maid`/`TBody` (`.menu` assembly, parts, morphs, bone morphs, physics hair, IK, eye/head look), `MaidParam`/`PlayerParam`/`Schedule`/ `Yotogi` state from the `.nei` tables, `SoundMgr` (BGM/SE/voice from `sound.arc`/`voice*.arc`), and original `SaveData/*.save` compatibility.
- **Ngui.** `UILabel` effects (shadow/outline), justified text, gradient, colour markup and bitmap `UIFont` labels, tiled/filled/advanced sprites, flips, panel clipping and soft clip, anchors to targets declared after the widget and to cameras, transform rotation, `UIGrid`/`UITable`/`UIScrollView` layout, tweens beyond the verified title and roster clips, animated button transitions, drag handling and the physical controller/IME paths.
- **Rendering.** `CM3D2/Man` reads a GrabPass (`Color·ALPHAMAN + grab·(1−ALPHAMAN)`, alpha `ALPHAMAN_CUT`), so its own overlaps do not stack; the engine alpha blend lets them stack. `ボーンにアタッチ` hand items keep the rest offset instead of the identity local transform, and `アタッチ <slot> <point>` attach points are recorded but not applied.
- **Standalone.** 2026-11-23 — added the standalone archive plan, Unity serialized format 17 and startup through the retail title. Start resumes the original scenario and reaches the request for `SceneNetorareCheck`.
