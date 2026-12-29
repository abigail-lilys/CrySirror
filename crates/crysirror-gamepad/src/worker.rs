// SPDX-License-Identifier: MPL-2.0
use crate::{
    GamepadEvent,
    native::{DeviceEvent, Driver},
};
use anyhow::{Result, anyhow};
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Instant, SystemTime};

// One replaceable frame. Never hold this lock while polling or touching gilrs.
type Feedback = Arc<Mutex<Option<(Instant, BTreeMap<u32, [u16; 2]>)>>>;

/// Native discovery and polling run on one device owner. The frame loop only
/// consumes completed batches. Dropping the frontend cancels further polls
/// without waiting for an OS device call.
pub struct Backend {
    feedback: Feedback,
    next: SyncSender<()>,
    batches: Receiver<Result<Vec<DeviceEvent>>>,
    controls_since: Option<SystemTime>,
    devices: Vec<crate::DeviceInfo>,
    identities: Receiver<Vec<crate::DeviceInfo>>,
}

impl Backend {
    pub fn start() -> Result<Self> {
        let (send, identities) = sync_channel(1);
        let feedback = Feedback::default();
        let inbox = feedback.clone();
        let mut backend = Self::spawn(move || {
            let mut driver = Driver::new()?;
            Ok(move || {
                let events = driver.poll()?;
                let request = inbox.lock().ok().and_then(|mut slot| slot.take());
                if let Some((when, mut levels)) = request {
                    if when.elapsed().as_millis() >= 500 {
                        levels.clear();
                    }
                    // A recycled OS slot cannot inherit the old pad's request.
                    for (_, event) in &events {
                        if let GamepadEvent::Disconnected { id } = event {
                            levels.remove(id);
                        }
                    }
                    driver.set_rumble(levels);
                }
                let _ = send.try_send(driver.devices());
                Ok(events)
            })
        })?;
        backend.feedback = feedback;
        backend.identities = identities;
        Ok(backend)
    }

    fn spawn<F, P>(open: F) -> Result<Self>
    where
        F: FnOnce() -> Result<P> + Send + 'static,
        P: FnMut() -> Result<Vec<DeviceEvent>>,
    {
        let (next, requests) = sync_channel(1);
        let (send, batches) = sync_channel(1);
        thread::Builder::new()
            .name("crysirror-gamepad".into())
            .spawn(move || {
                let mut poll = match open() {
                    Ok(poll) => poll,
                    Err(err) => {
                        let _ = send.send(Err(err));
                        return;
                    }
                };
                while requests.recv().is_ok() {
                    let batch = poll();
                    let failed = batch.is_err();
                    if send.send(batch).is_err() || failed {
                        break;
                    }
                }
            })?;
        let _ = next.try_send(());
        Ok(Self {
            feedback: Feedback::default(),
            next,
            batches,
            controls_since: None,
            devices: Vec::new(),
            identities: sync_channel(1).1,
        })
    }

    /// Submit the latest complete motor snapshot. Omitted devices stop.
    pub fn set_rumble(&self, mut levels: BTreeMap<u32, [u16; 2]>) {
        if levels.len() > crate::MAX_GAMEPADS {
            levels.clear();
        }
        if let Ok(mut slot) = self.feedback.lock() {
            *slot = Some((Instant::now(), levels));
        }
    }

    /// After a window focus or suspend transition, keep device lifecycle
    /// events but reject control edges captured before the transition.
    pub fn reset_controls(&mut self) {
        self.set_rumble(BTreeMap::new());
        self.controls_since = Some(SystemTime::now());
    }

    /// None means the previous request is still outstanding. An empty batch
    /// indicates a ready backend with no new device events.
    pub fn devices(&self) -> &[crate::DeviceInfo] {
        &self.devices
    }

    pub fn poll(&mut self) -> Result<Option<Vec<GamepadEvent>>> {
        if let Ok(devices) = self.identities.try_recv() {
            self.devices = devices;
        }
        match self.batches.try_recv() {
            Ok(result) => {
                let events = result?;
                if let Ok(devices) = self.identities.try_recv() {
                    self.devices = devices;
                }
                let _ = self.next.try_send(());
                Ok(Some(
                    events
                        .into_iter()
                        .filter_map(|(time, event)| {
                            let lifecycle = matches!(
                                event,
                                GamepadEvent::Connected { .. } | GamepadEvent::Disconnected { .. }
                            );
                            (lifecycle || self.controls_since.is_none_or(|cutoff| time >= cutoff))
                                .then_some(event)
                        })
                        .collect(),
                ))
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(anyhow!("gamepad worker stopped")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GamepadFamily, PadButton};
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    const TIMEOUT: Duration = Duration::from_secs(3);

    fn wait_batch(backend: &mut Backend) -> Result<Vec<GamepadEvent>> {
        let start = Instant::now();
        loop {
            if let Some(events) = backend.poll()? {
                return Ok(events);
            }
            assert!(start.elapsed() < TIMEOUT, "no worker response");
            thread::yield_now();
        }
    }

    #[test]
    fn frame_poll_returns_while_device_open_and_native_poll_are_stalled() {
        let (open, opening) = channel();
        let (release_open, open_gate) = channel();
        let (poll, polling) = channel();
        let (release_poll, poll_gate) = channel();
        let connect = GamepadEvent::Connected {
            id: 7,
            family: GamepadFamily::Xbox,
        };
        let mut backend = Backend::spawn(move || {
            open.send(()).unwrap();
            open_gate.recv_timeout(TIMEOUT)?;
            Ok(move || {
                poll.send(())?;
                poll_gate.recv_timeout(TIMEOUT)?;
                Ok(vec![(SystemTime::now(), connect)])
            })
        })
        .unwrap();
        opening.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(backend.poll().unwrap(), None);
        release_open.send(()).unwrap();
        polling.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(backend.poll().unwrap(), None);
        release_poll.send(()).unwrap();
        assert_eq!(wait_batch(&mut backend).unwrap(), vec![connect]);
        polling.recv_timeout(TIMEOUT).unwrap();
        drop(backend);
        release_poll.send(()).unwrap();
    }

    #[test]
    fn focus_change_discards_stale_controls_and_preserves_hotplug_order() {
        let (release, gate) = channel();
        let connect = GamepadEvent::Connected {
            id: 9,
            family: GamepadFamily::Nintendo,
        };
        let press = GamepadEvent::Button {
            id: 9,
            button: PadButton::South,
            value: 1.,
        };
        let lift = GamepadEvent::Button {
            id: 9,
            button: PadButton::South,
            value: 0.,
        };
        let disconnect = GamepadEvent::Disconnected { id: 9 };
        let mut backend = Backend::spawn(move || {
            Ok(move || {
                gate.recv_timeout(TIMEOUT)?;
                let now = SystemTime::now();
                Ok(vec![
                    (SystemTime::UNIX_EPOCH, connect),
                    (SystemTime::UNIX_EPOCH, press),
                    (now, press),
                    (now, lift),
                    (now, disconnect),
                ])
            })
        })
        .unwrap();
        backend.reset_controls();
        release.send(()).unwrap();
        assert_eq!(
            wait_batch(&mut backend).unwrap(),
            vec![connect, press, lift, disconnect]
        );
    }

    #[test]
    fn unavailable_device_backend_reports_the_open_error() {
        let mut backend = Backend::spawn(|| -> Result<fn() -> Result<Vec<DeviceEvent>>> {
            anyhow::bail!("device unavailable")
        })
        .unwrap();
        assert_eq!(
            wait_batch(&mut backend).unwrap_err().to_string(),
            "device unavailable"
        );
    }
}
