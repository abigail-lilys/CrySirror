//! Libraries that ask for little: older names of the same input, a log window,
//! searches in an archive, and those whose work is not needed to play on.
use super::{Answer, Desk, float, int, nothing, truth};
use crate::assets::Class;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Extras {
    overlay: i32,
    log_open: bool,
    found: Vec<Vec<u8>>,
    said: BTreeSet<String>,
}
impl Extras {
    pub(super) fn call(&mut self, library: &[u8], name: &str, desk: &mut Desk<'_>) -> Answer {
        match (library, name) {
            (b"ADVSYS", "Init") => int(1),
            (b"ADVSYS", "SYSTEM_IsResetOnce") => int(0),
            (b"ADVSYS", "KEY_IsDown") | (b"IbisInputEngine", "Key_IsDown") => {
                int(desk.bridge.input.key(desk.int(0)?)?)
            }
            (b"MainSurface", "SetOverlayFlag") => {
                self.overlay = desk.int(0)?;
                nothing()
            }
            (b"MainSurface", "GetOverlayFlag") => int(self.overlay),

            (b"IbisInputEngine", "Mouse_GetPos") => {
                let observation = desk.host.input_observation(desk.owner)?;
                crate::input::Input::validate_scope(observation, desk.owner)?;
                let (at, focused) = crate::input::Input::pointer(observation)?;
                desk.set(0, at[0])?;
                desk.set(1, at[1])?;
                int(focused)
            }
            // The player does not move or hide the pointer for a script.
            (b"IbisInputEngine", "Mouse_MovePosImmediately" | "Mouse_HideCursorByGame") => {
                truth(true)
            }
            (b"IbisInputEngine", "Mouse_HideByStepMessage" | "Joystick_ClearCaptureFlag") => {
                nothing()
            }
            (b"IbisInputEngine", "MouseWheel_ClearCount") => {
                desk.bridge.input.clear_wheel();
                nothing()
            }
            (b"IbisInputEngine", "MouseWheel_GetCount") => {
                let [forward, back] = desk.bridge.input.wheel();
                desk.set(0, forward)?;
                desk.set(1, back)?;
                nothing()
            }
            (b"IbisInputEngine", "Joystick_GetNumofDevice" | "Joystick_IsKeyDown") => int(0),
            (b"IbisInputEngine", "Joystick_GetAxis") => float(0.0),

            (b"CrayfishLogViewer", "OpenViewer" | "CloseViewer") => {
                self.log_open = name == "OpenViewer";
                truth(true)
            }
            (b"CrayfishLogViewer", "IsOpenedViewer") => truth(self.log_open),
            (b"CrayfishLogViewer", "AddText" | "ClearText") => truth(true),
            (b"CrayfishLogViewer", "SetWindowTitleName" | "SetSaveFolderName") => nothing(),

            (b"Array", "NV_eneq") => {
                let value = desk.int(1)?;
                int(desk.array(0)?.iter().filter(|v| **v == value).count() as i32)
            }
            (b"Array", "NV_sceq") => {
                let [from, value] = desk.ints(1)?;
                let found = search(&desk.array(0)?, from, value);
                if let Some(at) = found {
                    desk.set(3, at as i32)?;
                }
                int(found.is_some().into())
            }

            (b"CGManager", "Init") => truth(true),
            // The archives of a game are open from the start.
            (b"CGManager" | b"AFAFactory", "LoadArchive") => truth(true),
            (b"CGManager", "IsExist") => {
                let name = desk.unicode(0)?;
                let assets = desk.bridge.assets.clone();
                truth(assets.is_some_and(|a| a.number(Class::Cg, &name).is_some()))
            }
            (b"CGManager", "GetInfo") => {
                let name = desk.unicode(0)?;
                let number = desk
                    .bridge
                    .assets
                    .as_ref()
                    .and_then(|a| a.number(Class::Cg, &name));
                let file = match number {
                    Some(number) => desk.numbered(Class::Cg, number)?,
                    None => None,
                };
                let Some(file) = file else {
                    return truth(false);
                };
                let Some(picture) = desk.decode(&file)? else {
                    return truth(false);
                };
                let alpha = picture.pixels.chunks_exact(4).any(|p| p[3] != 255);
                for (i, v) in [
                    picture.size[0] as i32,
                    picture.size[1] as i32,
                    24,
                    1,
                    alpha.into(),
                ]
                .into_iter()
                .enumerate()
                {
                    desk.set(i + 1, v)?;
                }
                truth(true)
            }
            (b"AFAFactory", "IsExistArchive") => truth(false),
            (b"AFAFactory", "SearchTitle" | "PrefixSearchTitle" | "SuffixSearchTitle") => {
                let part = desk.unicode(1)?;
                let page = desk.code_page();
                self.found = match (desk.int(0)?, &desk.bridge.assets) {
                    (2, Some(assets)) => assets
                        .names(Class::Cg, &part)
                        .filter_map(|n| page.encode(n))
                        .collect(),
                    _ => Vec::new(),
                };
                int(self.found.len() as i32)
            }
            (b"AFAFactory", "GetCountOfSearchData") => int(self.found.len() as i32),
            (b"AFAFactory", "GetSearchTitleByIndex") => {
                let at = usize::try_from(desk.int(1)?).unwrap_or(usize::MAX);
                desk.set_text(2, self.found.get(at).cloned().unwrap_or_default())?;
                nothing()
            }

            // Short films before a title that no published source describes.
            (
                b"AliceLogo" | b"AliceLogo3" | b"AliceLogo4" | b"AliceLogo5" | b"MamanyoDemo",
                "Init",
            ) => int(1),
            (b"DALKEDemo" | b"MamanyoSDemo", "Init") => int(0),
            (
                b"AliceLogo" | b"AliceLogo3" | b"AliceLogo4" | b"AliceLogo5" | b"MamanyoDemo",
                "SetWaveNum" | "Run",
            ) => {
                self.left_out(library, name);
                int(0)
            }
            // Services of a shop or a network, which are never there.
            (b"Discord", "Update" | "UpdateActivity") => nothing(),
            (b"HTTPDownloader", "Get" | "Post") | (b"SteamAdapter", "Init" | "GetAppID") => {
                self.left_out(library, name);
                int(0)
            }
            _ => Ok(None),
        }
    }
    /// What the last sprite engine asks of its sound part.
    pub(super) fn groups(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "GetMasterGroup" | "GetBGMGroup" | "GetSEGroup" | "GetVoiceGroup"
            | "GetGimicSEGroup" | "GetBackVoiceGroup" => int(0),
            "SetGlobalFocus" => nothing(),
            "Sound_GetGroupNumFromDataNum" => int(desk.audio.group_of_sound(desk.int(0)?)),
            "Sound_GetDataLength" => {
                let file = desk.numbered(Class::Sound, desk.int(0)?)?;
                int(file.map_or(0, |f| f.len() as i32))
            }
            _ => Ok(None),
        }
    }
    fn left_out(&mut self, library: &[u8], name: &str) {
        let what = format!("{}.{name}", String::from_utf8_lossy(library));
        if !self.said.contains(&what) {
            log::warn!("System4: {what} is not supported and does nothing");
            self.said.insert(what);
        }
    }
}
/// Forwards from a place, or backwards when its highest bit is set.
fn search(values: &[i32], from: i32, value: i32) -> Option<usize> {
    if from >= 0 {
        return (from as usize..values.len()).find(|i| values[*i] == value);
    }
    let from = (from & i32::MAX) as usize;
    values.get(..=from)?.iter().rposition(|v| *v == value)
}

#[cfg(test)]
mod tests {
    use super::search;

    #[test]
    fn numbers_are_looked_for_both_ways() {
        let v = [4, 9, 4, 9];
        assert_eq!((search(&v, 1, 4), search(&v, 9, 4)), (Some(2), None));
        assert_eq!(
            (search(&v, i32::MIN | 1, 4), search(&v, i32::MIN | 2, 9)),
            (Some(0), Some(1))
        );
        assert_eq!(search(&v, i32::MIN | 4, 9), None);
    }
}
