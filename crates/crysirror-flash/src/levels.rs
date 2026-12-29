// SPDX-License-Identifier: MPL-2.0
//! One local movie per explicit host load. AVM1 owns the levels, display list,
//! input dispatch and timing. No directory or external URL access is granted.
use super::*;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

#[derive(Default, Clone)]
pub(super) struct Admission {
    active: Rc<RefCell<Option<Pending>>>,
}

#[derive(Default)]
struct Pending {
    asset: Option<flash_flv::Companion>,
    task: Option<OwnedFuture<(), loader::Error>>,
}

// Restore the closed navigator on errors and during worker panic recovery.
struct Scope<'a>(&'a Admission);
impl Drop for Scope<'_> {
    fn drop(&mut self) {
        self.0.active.take();
    }
}

impl Admission {
    pub(super) fn fetch(&self, request: &NavRequest) -> Option<Box<dyn SuccessResponse>> {
        let mut active = self.active.borrow_mut();
        let asset = &mut active.as_mut()?.asset;
        let response = asset.as_ref()?.fetch(request)?;
        *asset = None;
        Some(response)
    }

    pub(super) fn spawn(
        &self,
        future: OwnedFuture<(), loader::Error>,
    ) -> Option<OwnedFuture<(), loader::Error>> {
        if let Some(request) = self.active.borrow_mut().as_mut()
            && request.task.is_none()
        {
            request.task = Some(future);
            None
        } else {
            Some(future)
        }
    }

    fn apply(
        &self,
        player: &std::sync::Mutex<ruffle_core::Player>,
        version: u8,
        level: i32,
        source: Option<(Url, Vec<u8>)>,
    ) -> Result<()> {
        let url = source
            .as_ref()
            .map(|(u, _)| u.to_string())
            .unwrap_or_default();
        let asset = source.map(|(url, data)| flash_flv::Companion::new(url, data));
        self.active.replace(Some(Pending { asset, task: None }));
        let _scope = Scope(self);
        {
            let mut p = player
                .lock()
                .map_err(|_| anyhow::anyhow!("Flash worker lock"))?;
            control::level_action(&mut p, version, level, &url)?;
        }
        // Load and unload can both schedule a task that takes the player lock.
        // Poll outside the lock. Only in-memory responses are admitted.
        let task = self
            .active
            .borrow_mut()
            .as_mut()
            .and_then(|p| p.task.take());
        if let Some(mut task) = task {
            use std::task::{Context, Poll, Waker};
            let mut cx = Context::from_waker(Waker::noop());
            match task.as_mut().poll(&mut cx) {
                Poll::Ready(result) => {
                    result.map_err(|e| anyhow::anyhow!("SWF level loader: {e}"))?
                }
                Poll::Pending => bail!("SWF level load did not complete"),
            }
        }
        ensure!(
            self.active
                .borrow()
                .as_ref()
                .is_some_and(|p| p.asset.is_none()),
            "level asset was not loaded"
        );
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Levels {
    pub(super) admission: Admission,
    sizes: BTreeMap<i32, u64>,
}

impl Levels {
    pub(super) fn load(
        &mut self,
        player: &std::sync::Mutex<ruffle_core::Player>,
        storage: &dyn ClientStorage,
        version: u8,
        level: i32,
        path: Option<VfsPath>,
    ) -> Result<MovieValue> {
        ensure!(level > 0, "invalid supplementary SWF level");
        let Some(path) = path else {
            self.admission.apply(player, version, level, None)?;
            self.sizes.remove(&level);
            return Ok(MovieValue::Undefined);
        };
        ensure!(
            path.mount() == Mount::Asset && path.relative().to_ascii_lowercase().ends_with(".swf"),
            "expected a local SWF asset"
        );
        ensure!(
            self.sizes.contains_key(&level) || self.sizes.len() < 32,
            "Flash level limit"
        );
        let data = inline_movie_bytes(read_asset(storage, &path, MAX_INLINE_SWF_BYTES)?)?;
        let size = data.len() as u64;
        let retained =
            self.sizes.values().sum::<u64>() - self.sizes.get(&level).copied().unwrap_or(0);
        ensure!(
            size + retained <= MAX_INLINE_SWF_BYTES,
            "Flash level byte budget"
        );
        let url = inline_url(
            path.relative()
                .rsplit('/')
                .next()
                .context("SWF asset name")?,
        )?;
        {
            let movie = SwfMovie::from_data(&data, url.to_string(), None, None)
                .map_err(|e| anyhow::anyhow!("invalid level SWF: {e}"))?;
            ensure!(
                !movie.is_action_script_3(),
                "AVM1 levels require an AVM1 movie"
            );
            ensure!(
                [movie.width(), movie.height()]
                    .iter()
                    .all(|d| (1.0..=8192.0).contains(&d.to_pixels())),
                "unsupported level dimensions"
            );
        }

        self.admission
            .apply(player, version, level, Some((url, data)))?;
        let mut p = player
            .lock()
            .map_err(|_| anyhow::anyhow!("Flash worker lock"))?;
        p.preload(&mut ExecutionLimit::none());
        control::target_action(
            &mut p,
            version,
            &format!("_level{level}"),
            control::TargetAction::InitializeLevel,
        )?;
        self.sizes.insert(level, size);
        Ok(MovieValue::Undefined)
    }
}
