// SPDX-License-Identifier: MPL-2.0
//! A console image is a complete player for one set of native clients.
//! Only the compiled catalog can name code. The one-shot ticket names data.
#[cfg(any(console_runner, test))]
use crate::games;
use crate::games::Game;
use anyhow::{Context, Result, ensure};
#[cfg(any(console_launcher, test))]
use std::collections::BTreeSet;
#[cfg(any(console_runner, test))]
use std::io::Read;
use std::{fs, path::Path};

const TICKET: &str = "cache/next-game-v1";
const MAX_TICKET: u64 = 2048;

#[cfg(any(console_launcher, test))]
fn profile<'a, 'b>(
    clients: impl Iterator<Item = &'a str>,
    catalog: &'b str,
) -> Result<Option<&'b str>> {
    let required: BTreeSet<_> = clients
        .filter_map(|id| match id {
            "crysirror-script-v1" => None,
            "com3d2" => Some("cm3d2"),
            "entisgds" => Some("entisgls"),
            id => Some(id),
        })
        .collect();
    if required.is_empty() {
        return Ok(None);
    }
    let mut matches = catalog.split(',').filter(|entry| {
        entry.split('+').all(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        }) && entry.split('+').eq(required.iter().copied())
    });
    let image = matches
        .next()
        .with_context(|| format!("no installed engine image for {required:?}"))?;
    ensure!(
        matches.next().is_none(),
        "ambiguous engine image for {required:?}"
    );
    Ok(Some(image))
}

#[cfg(console_launcher)]
pub(crate) fn select(game: &Game) -> Result<Option<&'static str>> {
    let catalog = env!("CRYSIRROR_CONSOLE_CATALOG");
    let dir = &game.dir;
    // Mirror the native session's priority for disc installs.
    if dir.join("Scene.pck").is_file() && dir.join("Gameexe.dat").is_file() {
        return profile(["siglus"].into_iter(), catalog);
    }
    if crysirror_cmvs_integrated::console::is_game(dir) {
        return profile(["cmvs"].into_iter(), catalog);
    }
    let manifest = dir.join("project.json");
    let project: crysirror_runtime::Project = if manifest.is_file() {
        crysirror_runtime::Project::load(&manifest)?
    } else {
        serde_json::from_value(crysirror_launch::detect::detect(dir)?.project)?
    };
    profile(project.clients.iter().map(|c| c.adapter.as_str()), catalog)
}

#[cfg(any(console_launcher, test))]
fn write_ticket(root: &Path, game: &Game, image: &str) -> Result<()> {
    fs::create_dir_all(root.join("cache"))?;
    let path = root.join(TICKET);
    let bytes = serde_json::to_vec(&(image, &game.id))?;
    ensure!(bytes.len() as u64 <= MAX_TICKET, "game identifier too long");
    // A torn write must not replace the previous selection.
    let tmp = path.with_extension("tmp");
    let mut out = fs::File::create(&tmp)?;
    std::io::Write::write_all(&mut out, &bytes)?;
    out.sync_all()?;
    drop(out);
    if path.exists() {
        fs::remove_file(&path)?;
    }
    fs::rename(tmp, path)?;
    Ok(())
}

#[cfg(any(console_runner, test))]
pub(crate) fn consume(root: &Path, image: &str) -> Result<Game> {
    let path = root.join(TICKET);
    // A loader without next-load support can launch an engine NRO directly.
    // Only an absent ticket may fall back. Never ignore a corrupt ticket.
    #[cfg(target_os = "horizon")]
    if !path.try_exists()? {
        return games::select(root);
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .context("start the game from the CrySirror launcher")?
        .take(MAX_TICKET + 1)
        .read_to_end(&mut bytes)?;
    fs::remove_file(path)?;
    ensure!(bytes.len() as u64 <= MAX_TICKET, "oversized game ticket");
    let (expected, id): (String, String) = serde_json::from_slice(&bytes)?;
    ensure!(
        expected == image,
        "expected engine image {expected:?}, got {image:?}"
    );
    games::list(root)?
        .into_iter()
        .find(|game| game.id == id)
        .context("the selected game is no longer installed")
}

#[cfg(console_launcher)]
pub(crate) fn prepare(root: &Path, game: &Game, image: &'static str) -> Result<()> {
    let path = image_path(image);
    ensure!(fs::File::open(&path).is_ok(), "missing engine image {path}");
    #[cfg(target_os = "horizon")]
    {
        unsafe extern "C" {
            fn envHasNextLoad() -> bool;
        }
        ensure!(
            unsafe { envHasNextLoad() },
            "this loader cannot switch NROs. Select the game in selected-game and open {path} directly"
        );
    }
    write_ticket(root, game, image)
}

#[cfg(all(console_launcher, target_os = "vita"))]
fn image_path(image: &str) -> String {
    format!("app0:engines/{image}.self")
}

#[cfg(all(console_launcher, target_os = "horizon"))]
fn image_path(image: &str) -> String {
    format!("sdmc:/switch/CrySirror/engines/{image}.nro")
}

#[cfg(console_launcher)]
pub(crate) fn activate(image: &'static str) -> Result<()> {
    use std::ffi::{CString, c_char};
    let path = CString::new(image_path(image))?;
    crate::log(&format!("starting engine image {path:?}"));
    #[cfg(target_os = "horizon")]
    {
        unsafe extern "C" {
            fn envSetNextLoad(path: *const c_char, argv: *const c_char) -> u32;
        }
        // libnx copies the path and arguments into the loader environment.
        let rc = unsafe { envSetNextLoad(path.as_ptr(), path.as_ptr()) };
        ensure!(rc == 0, "envSetNextLoad failed: {rc:#x}");
    }
    #[cfg(target_os = "vita")]
    {
        unsafe extern "C" {
            fn sceAppMgrLoadExec(
                path: *const c_char,
                argv: *const *mut c_char,
                opt: *const std::ffi::c_void,
            ) -> i32;
        }
        // No argument parsing or executable paths from writable game storage.
        let rc = unsafe { sceAppMgrLoadExec(path.as_ptr(), std::ptr::null(), std::ptr::null()) };
        ensure!(rc >= 0, "sceAppMgrLoadExec failed: {rc:#x}");
        // Vita3K acknowledges the request before dispatching the new SELF.
        // Returning from main here races that dispatch with process exit.
        std::thread::sleep(std::time::Duration::from_secs(30));
        anyhow::bail!("the system acknowledged {path:?} but did not replace the player");
    }
    #[cfg(target_os = "horizon")]
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_client_set_or_visible_failure() {
        let catalog = "kid,leaf,kid+leaf,cm3d2,entisgls";
        let find = |ids: &[&str]| profile(ids.iter().copied(), catalog);
        assert_eq!(find(&["crysirror-script-v1"]).unwrap(), None);
        assert_eq!(
            find(&["leaf", "kid", "kid", "crysirror-script-v1"]).unwrap(),
            Some("kid+leaf")
        );
        assert_eq!(find(&["com3d2"]).unwrap(), Some("cm3d2"));
        assert_eq!(find(&["entisgds", "entisgls"]).unwrap(), Some("entisgls"));
        for ids in [
            &["../kid"][..],
            &["kid+leaf"],
            &["unknown"],
            &["leaf", "luca"],
        ] {
            assert!(find(ids).is_err());
        }
        assert!(profile(["kid"].into_iter(), "kid,kid").is_err());
    }

    #[test]
    fn consume_once_and_resolve_only_installed_games() {
        let root = std::env::temp_dir().join(format!("crysirror-image-{}", std::process::id()));
        let mut game = Game {
            id: "雪 1".into(),
            dir: root.join("games/雪 1"),
        };
        fs::create_dir_all(&game.dir).unwrap();
        fs::write(root.join("selected-game"), "another").unwrap();
        write_ticket(&root, &game, "kid").unwrap();
        assert!(consume(&root, "leaf").is_err());
        assert!(consume(&root, "kid").is_err());
        write_ticket(&root, &game, "kid").unwrap();
        assert_eq!(consume(&root, "kid").unwrap(), game);
        assert!(consume(&root, "kid").is_err());
        game.id = "../cache".into();
        write_ticket(&root, &game, "kid").unwrap();
        assert!(consume(&root, "kid").is_err());
        assert_eq!(
            fs::read_to_string(root.join("selected-game")).unwrap(),
            "another"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
