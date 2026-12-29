//! Native filter continuation: asset policy and ordered shared image jobs.
//! Intermediate generations remain unpublished and are released between steps;
//! only the final resource replaces the object's visible lease.
use super::*;
use crysirror_core::image_processing::{ImageJob, ImageResource};
use crysirror_image::affine_blend::AffineBlendByte128;
use std::collections::VecDeque;

pub(super) enum Step {
    Effects(Arc<[u8]>),
    Blend {
        path: String,
        spec: AffineBlendByte128,
        back: bool,
    },
}
enum Pending {
    Read {
        path: String,
        spec: AffineBlendByte128,
        back: bool,
        task: Task<Arc<[u8]>>,
    },
    Decode {
        path: String,
        spec: AffineBlendByte128,
        back: bool,
        job: ImageJob,
    },
    Submit {
        input: ImageInput,
        effects: Arc<[u8]>,
        memory_retries: u8,
    },
    Process(ImageJob),
}
pub(in super::super) struct Preparation {
    id: String,
    slot: usize,
    source: String,
    steps: VecDeque<Step>,
    current: Arc<dyn ImageResource>,
    pending: Option<Pending>,
}
impl Preparation {
    pub(super) fn new(
        id: &str,
        slot: usize,
        source: &str,
        steps: Vec<Step>,
        current: Arc<dyn ImageResource>,
    ) -> Self {
        Self {
            id: id.into(),
            slot,
            source: source.into(),
            steps: steps.into(),
            current,
            pending: None,
        }
    }
    pub(super) fn matches(&self, id: &str, slot: usize, source: &str) -> bool {
        self.id == id && self.slot == slot && self.source == source
    }
    pub(super) fn poll(
        &mut self,
        h: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<Option<Arc<dyn ImageResource>>> {
        loop {
            if let Some(pending) = self.pending.take() {
                match pending {
                    Pending::Read {
                        path,
                        spec,
                        back,
                        mut task,
                    } => {
                        let bytes = match task.try_take() {
                            Ok(Some(bytes)) => bytes,
                            Ok(None) => {
                                self.pending = Some(Pending::Read {
                                    path,
                                    spec,
                                    back,
                                    task,
                                });
                                return Ok(None);
                            }
                            Err(error) => {
                                // A missing or unreadable blend source keeps the
                                // unfiltered image: the picture is wrong, the
                                // story is not.
                                log::warn!(
                                    "QLIE blend source {path} unavailable, keeping the unfiltered image: {error:#}"
                                );
                                self.steps.clear();
                                return Ok(Some(self.current.clone()));
                            }
                        };
                        let job = h.image_metadata(client)?.begin_encoded(&path, bytes)?;
                        self.pending = Some(Pending::Decode {
                            path,
                            spec,
                            back,
                            job,
                        });
                    }
                    Pending::Decode {
                        path,
                        spec,
                        back,
                        mut job,
                    } => match job.poll()? {
                        ImageProcessState::Pending => {
                            self.pending = Some(Pending::Decode {
                                path,
                                spec,
                                back,
                                job,
                            });
                            return Ok(None);
                        }
                        ImageProcessState::Failed(error) => {
                            log::warn!(
                                "QLIE blend source {path} failed to decode, keeping the unfiltered image: {error}"
                            );
                            self.steps.clear();
                            return Ok(Some(self.current.clone()));
                        }
                        ImageProcessState::Ready(external) => {
                            //55DB28 restores the base alpha after the draw;
                            //the shared affine operation retains it directly.
                            let current = ImageInput::Resource(self.current.clone());
                            let external = ImageInput::Resource(external);
                            let (destination, source) = if back {
                                (external, current)
                            } else {
                                (current, external)
                            };
                            let input = ImageInput::Raster {
                                destination: Box::new(destination),
                                source: Box::new(source),
                            };
                            let effects = serde_json::to_vec(&[
                                crysirror_image::effects::ImageEffect::AffineBlend { spec },
                            ])?;
                            self.pending = Some(Pending::Submit {
                                input,
                                effects: effects.into(),
                                memory_retries: 0,
                            });
                        }
                    },
                    Pending::Submit {
                        input,
                        effects,
                        memory_retries,
                    } => {
                        // Keep both leases when admission is deferred. The
                        // blend source may have taken several ticks to decode.
                        match h
                            .image_metadata(client)?
                            .begin_process(input.clone(), effects.clone())
                        {
                            Ok(job) => self.pending = Some(Pending::Process(job)),
                            Err(crysirror_core::Error::Limit(reason)) => {
                                match admission(reason, memory_retries) {
                                    Admission::Retry(memory_retries) => {
                                        self.pending = Some(Pending::Submit {
                                            input,
                                            effects,
                                            memory_retries,
                                        });
                                        return Ok(None);
                                    }
                                    Admission::KeepImage => {
                                        log::warn!(
                                            "QLIE filter exceeded {reason}, keeping the previous image"
                                        );
                                        self.steps.clear();
                                        return Ok(Some(self.current.clone()));
                                    }
                                    Admission::Reject => {
                                        return Err(crysirror_core::Error::Limit(reason).into());
                                    }
                                }
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                    Pending::Process(mut job) => match job.poll()? {
                        ImageProcessState::Pending => {
                            self.pending = Some(Pending::Process(job));
                            return Ok(None);
                        }
                        ImageProcessState::Failed(error) => {
                            log::warn!(
                                "QLIE resource filter worker failed, keeping the previous image: {error}"
                            );
                            self.steps.clear();
                            return Ok(Some(self.current.clone()));
                        }
                        ImageProcessState::Ready(image) => self.current = image,
                    },
                }
                continue;
            }
            match self.steps.pop_front() {
                None => return Ok(Some(self.current.clone())),
                Some(Step::Effects(effects)) => {
                    self.pending = Some(Pending::Submit {
                        input: ImageInput::Resource(self.current.clone()),
                        effects,
                        memory_retries: 0,
                    });
                }
                Some(Step::Blend { path, spec, back }) => {
                    let storage = h.storage(client)?;
                    let source = path.clone();
                    let task = pool.spawn(move |cancel| {
                        cancel.check()?;
                        let reader = storage.open_asset(&VfsPath::new(Mount::Asset, &source)?)?;
                        let bytes =
                            crysirror_resource::read_all(reader.as_ref(), 64 * 1024 * 1024)?;
                        cancel.check()?;
                        Ok(Arc::<[u8]>::from(bytes))
                    })?;
                    self.pending = Some(Pending::Read {
                        path,
                        spec,
                        back,
                        task,
                    });
                }
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Admission {
    Retry(u8),
    KeepImage,
    Reject,
}

fn admission(reason: &str, retries: u8) -> Admission {
    match reason {
        "image preparation task capacity" => Admission::Retry(retries),
        // Give other in-flight image jobs a chance to release scratch memory.
        // A job larger than the entire pool must not block the VM indefinitely.
        "image processing memory budget" if retries < 3 => Admission::Retry(retries + 1),
        "image processing memory budget"
        | "image effect pixel budget"
        | "image effect output pixel budget"
        | "image composition byte budget"
        | "image resource pixel budget"
        | "image effect scratch budget" => Admission::KeepImage,
        _ => Admission::Reject,
    }
}

#[test]
fn filter_limits_distinguish_pressure_from_invalid_requests() {
    assert_eq!(
        admission("image preparation task capacity", 3),
        Admission::Retry(3)
    );
    assert_eq!(
        admission("image processing memory budget", 0),
        Admission::Retry(1)
    );
    assert_eq!(
        admission("image processing memory budget", 3),
        Admission::KeepImage
    );
    assert_eq!(
        admission("image effect output pixel budget", 0),
        Admission::KeepImage
    );
    assert_eq!(
        admission("image effect specification", 0),
        Admission::Reject
    );
}
