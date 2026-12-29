# AmanatsuLocation

[Engine Wiki](../README.md) · Adapter ID: `amanatsu`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| Amanatsu Location | Gameplay | Loaded a separate save, entered the pool and completed a conversation event. |

## Implementation and references

- [Adapter guide](../../../crates/crysirror-amanatsu/README.md)
- [Implementation](../../../crates/crysirror-amanatsu/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/amanatsu.rs)

## Known gaps

- **Port.** Map HUD and time-zone variants beyond the verified pool routes (tutorial `ConfirmDialog`, HUD config/help and button fade animations, HScene coordinate card loading, the flag turning morning events 1/2 into 3, item-event CG and placement variants beyond the verified pool chair conversation, and the item HScene settings flag, `AutoSaveMode`, link-partner placement (`SetCharaForMap` `isLink`), the `MapSelectUI` hover faces (`_charaInfos`) and player icon (`_pIcon`), `MapSelectUI` next-zone reloading a map behind it, the light settings' reflection cubemaps, Azure's scattering integral, clouds, moon and stars (the sky is a gradient fit from the Azure hour, latitude and Rayleigh/Mie gradients), non-looping ActionPoint transitions, swimming/splines, obstacle avoidance, off-mesh links and native NavMesh path corners, `CharaSelectUI` sources/sorting/pairs/release, grid dragging, inertia and scrollbar gestures, `CommandScene` (prelude choice, the heroine-motion/water-gun/ `*_Fin` assets of `Get*Asset`, the HScene-after/move-map ends, the exact `GetGeneralCommandAgreeAsset` branches beyond favourability > 3, cost for massage/with/invite, the favourability level-up short movies (`IsNextShortMovie` gates, the movies and the LV increase are ported; `sm.rs` lists the timeline tracks that are not played), parameter gauge/max animations, `IsForgetPoint`; talks now play `e1-approach` and one `e1-N`), ADV expressions/motions/event CGs/cloth states and the auto/skip/log/config buttons and text reveal, map-select help and player settings beyond the verified config and return-to-title paths, the save list's comment entry, local-time stamps (UTC is used) and animations, map open flags from save progress); map rendering parity (reflection probes, the Azure sky time of day, Beautify sharpen/depth of field/film grain/vignette and URP ShadowsMidtonesHighlights (tonemap, exposure, saturation, contrast, colour temperature and bloom are applied), the PS Vita lite tonemap without colour grading, `AL/MapColorMask`, water and particle shaders, camera-light fades and `CmpCorrectLightAngle`); the synchronous `ChangeMap` import (≈1–2 s inside one VM step behind the fade) moving to a worker under ADR 0050; characters beyond the card-driven assembly in `CustomScene` (accessory swing and hide states, `customshape` face/body shape values, outstanding cosmetic layers and the AL shader terms without drawing evidence (see the per-material validation records), clothing body cut-outs, the eye bones, MagicaCloth depth curves, inertia and MeshCloth (BoneCloth hair and the body BoneSprings are simulated as spring bones; hair `colliderList`s hold only null slots in the shipped prefabs and no runtime assignment was found in `GameAssembly.dll`, so hair does not collide), height blending between the `_S/_M/_L` clips, controller transitions, characters on maps); the `CustomScene` character maker UI (instantiated from `lib/custom` prefabs at runtime; detail pages, editable character properties, native card writing and the dirty-card exit flow remain open).
