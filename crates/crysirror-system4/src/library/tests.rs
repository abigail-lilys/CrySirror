//! Whole calls: from a script's arguments, over the worker, to its results.
use super::{plain::Plain, *};
use crate::{ain::Variable, vm::Step as VmStep};
use crysirror_core::{
    service::{FileSystem, UploadedImage},
    state::Command,
};
use std::{collections::BTreeMap, io::Write, sync::Mutex};

const ME: ClientId = ClientId(1);

#[derive(Default)]
struct Storage(Mutex<BTreeMap<(Mount, String), Vec<u8>>>);
impl ClientStorage for Storage {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.0
            .lock()
            .unwrap()
            .get(&(path.mount(), path.relative().into()))
            .cloned()
            .ok_or(Error::NotFound)
    }
    fn open_read(
        &self,
        path: &VfsPath,
    ) -> crysirror_core::Result<Arc<dyn crysirror_core::service::AssetReader>> {
        self.open_asset(&VfsPath::new(
            Mount::Asset,
            &format!("saved/{}", path.relative()),
        )?)
    }
    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
        assert_eq!(path.mount(), Mount::Save);
        let mut files = self.0.lock().unwrap();
        files.insert((Mount::Save, path.relative().into()), data.to_vec());
        files.insert(
            (Mount::Asset, format!("saved/{}", path.relative())),
            data.to_vec(),
        );
        Ok(())
    }
    fn remove(&self, path: &VfsPath) -> crysirror_core::Result<()> {
        let mut files = self.0.lock().unwrap();
        files.remove(&(Mount::Asset, format!("saved/{}", path.relative())));
        files
            .remove(&(Mount::Save, path.relative().into()))
            .map(|_| ())
            .ok_or(Error::NotFound)
    }
    fn metadata(
        &self,
        mount: Mount,
        name: &str,
    ) -> crysirror_core::Result<Option<crysirror_core::service::StorageMetadata>> {
        let files = self.0.lock().unwrap();
        let file = files.get(&(mount, name.into()));
        let is_directory = files
            .keys()
            .any(|(m, n)| *m == mount && n.starts_with(&format!("{name}/")));
        Ok(
            (file.is_some() || is_directory).then(|| crysirror_core::service::StorageMetadata {
                is_directory,
                size: file.map(|f| f.len() as u64),
                created_ms: None,
                modified_ms: None,
                accessed_ms: None,
            }),
        )
    }
    fn list(&self, mount: Mount, dir: &str) -> crysirror_core::Result<Vec<String>> {
        let start = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let files = self.0.lock().unwrap();
        let names = files
            .keys()
            .filter(|(m, _)| *m == mount)
            .filter_map(|(_, n)| n.strip_prefix(&start));
        let mut names = names
            .map(|n| n.split('/').next().unwrap().to_owned())
            .collect::<Vec<_>>();
        names.dedup();
        Ok(names)
    }
}
#[derive(Default)]
pub(super) struct Host {
    storage: Arc<Storage>,
    now: u64,
    pub(super) images: Vec<(u32, Arc<dyn ImageResource>)>,
    pub(super) layers: Vec<serde_json::Value>,
    film: Vec<String>,
    /// The pointer and the buttons that are down.
    pub(super) pointer: Option<([i32; 2], u64)>,
    pub(super) observed: u64,
}
impl FileSystem for Host {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        unreachable!()
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        unreachable!()
    }
}
impl HostServices for Host {
    fn media_reader(
        &mut self,
        _: ClientId,
        _: u32,
        file: Arc<dyn crysirror_core::service::AssetReader>,
        options: crysirror_core::service::MediaSourceOptions,
    ) -> crysirror_core::Result<VfsPath> {
        self.film
            .push(format!("{} bytes at {}", file.len()?, options.gain));
        VfsPath::new(Mount::Asset, "film/1")
    }
    fn media_request(
        &mut self,
        _: ClientId,
        request: crysirror_core::service::MediaRequest,
    ) -> crysirror_core::Result<VfsPath> {
        self.film.push(format!("{request:?}"));
        VfsPath::new(Mount::Asset, "film/1")
    }
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn submit_engine(&mut self, _: ClientId, _: u32, batch: &[u8]) -> crysirror_core::Result<()> {
        self.layers.push(serde_json::from_slice(batch).unwrap());
        Ok(())
    }
    fn image_metadata(
        &mut self,
        _: ClientId,
    ) -> crysirror_core::Result<Arc<dyn crysirror_core::service::ImageMetadata>> {
        Ok(Arc::new(Decoder))
    }
    fn input_observation(
        &self,
        client: ClientId,
    ) -> crysirror_core::Result<crysirror_core::service::InputObservation> {
        Ok(crysirror_core::service::InputObservation {
            client,
            revision: self.observed,
            time_ms: self.now,
            buttons_down: self.pointer.map_or(0, |p| p.1),
            buttons_pressed: 0,
            pointer: self.pointer.map(|p| p.0),
            pointer_inside: Some(self.pointer.is_some()),
            focused: Some(true),
        })
    }
    fn now_ms(&self) -> u64 {
        self.now
    }
    fn storage(&mut self, _: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        Ok(self.storage.clone())
    }
    fn publish_image_resource(
        &mut self,
        _: ClientId,
        id: u32,
        image: Arc<dyn ImageResource>,
    ) -> crysirror_core::Result<UploadedImage> {
        let size = image.size();
        self.images.push((id, image));
        let path = VfsPath::new(Mount::Cache, &format!("image/{}", self.images.len()))?;
        Ok(UploadedImage {
            path,
            size,
            opaque: false,
        })
    }
    fn release_image_resource(&mut self, _: ClientId, _: &str) -> crysirror_core::Result<()> {
        Ok(())
    }
}

/// Decodes pictures of one kind: width, height and the pixels.
struct Decoder;
struct Decoded(Option<Arc<dyn ImageResource>>);
impl crysirror_core::image_processing::ImageProcess for Decoded {
    fn poll(&mut self) -> crysirror_core::Result<ImageProcessState> {
        // Never at the first look, as a worker would be.
        Ok(self
            .0
            .take()
            .map_or(ImageProcessState::Pending, ImageProcessState::Ready))
    }
}
impl crysirror_core::service::ImageMetadata for Decoder {
    fn size(&self, _: &str) -> crysirror_core::Result<[u32; 2]> {
        unreachable!()
    }
    fn begin_encoded(&self, _: &str, bytes: Arc<[u8]>) -> crysirror_core::Result<ImageJob> {
        let size = [bytes[0].into(), bytes[1].into()];
        Ok(Box::new(Decoded(Some(Arc::new(RgbaImage::new(
            ME,
            size,
            bytes[2..].into(),
        )?)))))
    }
}
/// A picture in one colour, as [`Decoder`] takes it.
pub(super) fn picture(size: [u8; 2], color: [u8; 4]) -> Vec<u8> {
    size.into_iter()
        .chain(std::iter::repeat_n(color, usize::from(size[0]) * usize::from(size[1])).flatten())
        .collect()
}

/// An argument of a call.
pub(super) enum Arg<'a> {
    Int(i32),
    Float(f32),
    Text(&'a str),
    /// A reference to a number, with what is in it before.
    Ref(i32),
    TextRef(&'a str),
    /// An array of numbers by reference.
    Row(Vec<i32>),
    /// An array of texts by reference.
    Texts(&'a [&'a str]),
    /// A structure, or an array of them, by reference.
    Value(Plain),
}
use Arg::{Int, Ref, Row, Text, TextRef};

pub(super) struct Bench {
    pub(super) libraries: Libraries,
    pub(super) bridge: Bridge,
    cg: NativeCg,
    files: NativeFiles,
    texts: NativeText,
    audio: NativeAudio,
    read: crate::native_msgskip::NativeMsgSkip,
    pub(super) host: Host,
    /// Functions that the script's library declares beside the one that is called.
    pub(super) declared: Vec<&'static str>,
    pub(super) structures: Vec<crate::ain::Structure>,
    /// How often a call had to wait.
    waits: usize,
    steps: Vec<Step>,
}
/// What a call returned, what its references hold, and whether it showed a picture.
#[derive(Debug, PartialEq)]
pub(super) struct Done {
    pub(super) value: Option<i32>,
    pub(super) numbers: Vec<i32>,
    pub(super) texts: Vec<Vec<u8>>,
    pub(super) rows: Vec<Vec<i32>>,
    pub(super) values: Vec<Plain>,
    shown: bool,
}
impl Bench {
    pub(super) fn new() -> Self {
        let files = NativeFiles::new(ME).unwrap();
        let mut host = Host::default();
        let mut sact = crate::sact::Sact::new([4, 2], ["one".into(), "two".into()]).unwrap();
        sact.initialized = true;
        let mut sprites = crate::sprites::Sprites::new(ME, [4, 2]).unwrap();
        sprites
            .create(ME, 7, [2, 1], [1, 2, 3, 4], &mut host)
            .unwrap();
        sact.sprites = Some(sprites);
        let mut bridge = Bridge::default();
        bridge.sact = Some(sact);
        Self {
            libraries: Libraries::new(ME, files.io_pool()),
            bridge,
            cg: NativeCg::default(),
            texts: NativeText::new(ME, files.io_pool()),
            audio: NativeAudio::new(ME, files.io_pool()),
            read: crate::native_msgskip::NativeMsgSkip::new(ME, files.io_pool()),
            files,
            host,
            declared: Vec::new(),
            structures: Vec::new(),
            waits: 0,
            steps: Vec::new(),
        }
    }
    pub(super) fn file(&mut self, name: &str, bytes: &[u8]) {
        self.host
            .storage
            .0
            .lock()
            .unwrap()
            .insert((Mount::Asset, name.into()), bytes.to_vec());
    }
    pub(super) fn call(
        &mut self,
        library: &str,
        name: &str,
        returns: i32,
        arguments: &[Arg<'_>],
    ) -> Result<Done> {
        let kinds = arguments.iter().map(|a| match a {
            Int(_) => 10,
            Arg::Float(_) => 11,
            Text(_) => 12,
            Ref(_) => 18,
            TextRef(_) => 20,
            Row(_) => 22,
            Arg::Texts(_) => 24,
            Arg::Value(Plain::Structure(..)) => 21,
            Arg::Value(_) => 25,
        });
        let function = HllFunction {
            name: name.into(),
            return_kind: returns,
            arguments: kinds.map(|k| (vec![], k)).collect(),
        };
        let declared = self.declared.iter().map(|name| HllFunction {
            name: name.as_bytes().to_vec(),
            return_kind: 0,
            arguments: vec![],
        });
        let number = Variable {
            name: vec![],
            kind: 10,
            structure: -1,
            rank: 0,
            group: None,
        };
        let mut machine = Machine::new(Arc::new(Program {
            version: 5,
            code: vec![0x5a, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x2f, 0],
            functions: vec![Function {
                address: 0,
                name: b"main".to_vec(),
                is_label: false,
                return_kind: 0,
                return_structure: -1,
                arguments: 0,
                variables: vec![],
                crc: 0,
            }],
            globals: vec![number; arguments.len()],
            structures: self.structures.clone(),
            messages: vec![Default::default(); 8],
            libraries: vec![Library {
                name: library.into(),
                functions: std::iter::once(function).chain(declared).collect(),
            }],
            ..Default::default()
        }))?;
        let (mut references, mut rows, mut values) = (Vec::new(), Vec::new(), Vec::new());
        for (i, argument) in arguments.iter().enumerate() {
            match argument {
                Int(n) => machine.stack.push(*n),
                Arg::Float(n) => machine.stack.push(n.to_bits() as i32),
                Ref(n) => {
                    machine.heap.set(0, i as i32, *n)?;
                    machine.stack.extend([0, i as i32]);
                }
                Row(values) => {
                    let kind = PageKind::Array {
                        kind: 14,
                        structure: -1,
                        rank: 1,
                    };
                    let slot = machine.heap.alloc(Object::Page(Some(Page {
                        kind,
                        values: values.clone(),
                    })))?;
                    machine.stack.push(slot);
                    rows.push(slot);
                }
                Arg::Value(value) => {
                    let slot = self.make(&mut machine, value)?;
                    machine.stack.push(slot);
                    values.push(slot);
                }
                Arg::Texts(texts) => {
                    let kind = PageKind::Array {
                        kind: 16,
                        structure: -1,
                        rank: 1,
                    };
                    let mut values = Vec::new();
                    for text in *texts {
                        values.push(
                            machine
                                .heap
                                .alloc(Object::String(Arc::new(text.as_bytes().to_vec())))?,
                        );
                    }
                    references.extend(&values);
                    machine.stack.push(
                        machine
                            .heap
                            .alloc(Object::Page(Some(Page { kind, values })))?,
                    );
                }
                Text(t) | TextRef(t) => {
                    let slot = machine
                        .heap
                        .alloc(Object::String(Arc::new(t.as_bytes().to_vec())))?;
                    machine.stack.push(slot);
                    if matches!(argument, TextRef(_)) {
                        references.push(slot);
                    }
                }
            }
        }
        let call = loop {
            if let VmStep::External(call) = machine.step()? {
                break call;
            }
        };
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let shown = loop {
            let done = self
                .read
                .dispatch(ME, &mut machine, &call, &self.files, &mut self.host)?;
            let done = if done.is_some() {
                done
            } else {
                self.libraries.dispatch(
                    ME,
                    &mut machine,
                    &call,
                    &mut self.bridge,
                    &mut self.cg,
                    &self.files,
                    &mut self.texts,
                    &mut self.audio,
                    &mut self.host,
                )?
            };
            match done.context("no such function")? {
                Dispatch::Completed => break false,
                Dispatch::Presented => break true,
                Dispatch::WaitUntil(_) => {
                    ensure!(std::time::Instant::now() < end, "a call never ended");
                    assert!(self.libraries.has_pending() || self.read.pending_init());
                    self.waits += 1;
                    // Worker completion polls are not simulated frames. A busy
                    // executor must not consume the whole EffectCopy interval
                    // before the test host has presented its first image.
                    let working = self.libraries.pending.as_ref().is_some_and(|(_, steps)| {
                        steps.iter().any(|step| matches!(step, Step::Task(_)))
                    });
                    if !working {
                        self.host.now += 1;
                    }
                    std::thread::sleep(std::time::Duration::from_micros(200));
                }
            }
        };
        assert!(!self.libraries.has_pending());
        let mut numbers = Vec::new();
        for (i, _) in arguments
            .iter()
            .enumerate()
            .filter(|(_, a)| matches!(a, Ref(_)))
        {
            numbers.push(machine.heap.get(0, i as i32)?);
        }
        let texts = references
            .into_iter()
            .map(|slot| Ok(machine.heap.string(slot)?.to_vec()))
            .collect::<Result<_>>()?;
        let value = if returns == 0 {
            None
        } else {
            machine.stack.pop()
        };
        assert!(machine.stack.is_empty());
        let rows = rows
            .into_iter()
            .map(|slot| Ok(machine.heap.page(slot)?.values.clone()))
            .collect::<Result<_>>()?;
        let values = values
            .into_iter()
            .map(|slot| self.desk(&mut machine).plain(slot))
            .collect::<Result<_>>()?;
        Ok(Done {
            value,
            numbers,
            texts,
            rows,
            values,
            shown,
        })
    }
    fn make(&mut self, machine: &mut Machine, value: &Plain) -> Result<i32> {
        self.desk(machine).make(value)
    }
    /// Access to the values of a script outside a call.
    fn desk<'a>(&'a mut self, machine: &'a mut Machine) -> Desk<'a> {
        Desk {
            owner: ME,
            arguments: Vec::new(),
            machine,
            bridge: &mut self.bridge,
            cg: &mut self.cg,
            files: &self.files,
            texts: &mut self.texts,
            audio: &mut self.audio,
            host: &mut self.host,
            pool: self.libraries.pool.clone(),
            painters: &mut self.libraries.painters,
            steps: &mut self.steps,
            next: 0,
            returns: 0,
            shown: false,
        }
    }
    pub(super) fn int(&mut self, library: &str, name: &str, arguments: &[Arg<'_>]) -> i32 {
        self.call(library, name, 10, arguments)
            .unwrap()
            .value
            .unwrap()
    }
}

#[test]
fn a_written_file_is_read_again_without_being_closed() {
    let mut b = Bench::new();
    assert_eq!(b.int("File2", "OpenForWrite", &[Text("a.dat")]), 1);
    assert_eq!(b.int("File2", "WriteInt", &[Int(-5)]), 1);
    assert_eq!(b.int("File2", "WriteString", &[Text("one")]), 1);
    // Writes, and then looks for the file to read, in one call.
    assert_eq!(b.int("File2", "OpenForRead", &[Text("a.dat")]), 1);
    assert_eq!(
        b.call("File2", "ReadInt", 10, &[Ref(0)]).unwrap().numbers,
        [-5]
    );
    assert_eq!(
        b.call("File2", "ReadString", 10, &[TextRef("")])
            .unwrap()
            .texts,
        [b"one"]
    );
    assert_eq!(b.int("File2", "ReadInt", &[Ref(0)]), 0);
    assert!(b.waits > 0);
    assert_eq!(b.int("File2", "OpenForRead", &[Text("other")]), 0);
}

#[test]
fn a_function_that_is_not_known_is_left_to_the_others() {
    let mut b = Bench::new();
    assert!(
        b.call("File2", "Unknown", 10, &[])
            .unwrap_err()
            .to_string()
            .contains("no such function")
    );
    assert!(b.call("SACT2", "SP_Create", 10, &[]).is_err());
    let error = format!(
        "{:#}",
        b.call("Timer", "Wait", 0, &[Text("x")]).unwrap_err()
    );
    assert!(
        error.contains("Timer.Wait") && error.contains("not a number"),
        "{error}"
    );
}

#[test]
fn time_passes_in_a_wait() {
    let mut b = Bench::new();
    let before = b.host.now;
    b.call("Timer", "Wait", 0, &[Int(25)]).unwrap();
    assert_eq!(b.host.now - before, 25);
    b.call("Timer", "Wait", 0, &[Int(5)]).unwrap();
    assert_eq!(b.host.now - before, 30);
    b.call("Timer", "Wait", 0, &[Int(-1)]).unwrap();
    assert_eq!(b.int("Timer", "Get", &[]), 30);
}

#[test]
fn registers_and_values_are_kept_between_calls() {
    let mut b = Bench::new();
    assert_eq!(
        b.int("PassRegister", "SetFileName", &[Int(0), Text("p.psr")]),
        1
    );
    assert_eq!(b.int("PassRegister", "RegistNumber", &[Int(0), Int(9)]), 1);
    assert_eq!(
        b.int("PassRegister", "SetFileName", &[Int(1), Text("p.psr")]),
        1
    );
    assert_eq!(b.int("PassRegister", "ExistNumber", &[Int(1), Int(9)]), 1);
    assert_eq!(b.int("PassRegister", "ExistNumber", &[Int(1), Int(8)]), 0);
    assert_eq!(
        b.int("CommonSystemData", "SetDataString", &[Text("k"), Text("v")]),
        1
    );
    let found = b
        .call(
            "CommonSystemData",
            "GetDataString",
            47,
            &[Text("k"), TextRef("")],
        )
        .unwrap();
    assert_eq!((found.value, found.texts), (Some(1), vec![b"v".to_vec()]));
    let found = b
        .call("CommonSystemData", "GetDataInt", 47, &[Text("k"), Ref(3)])
        .unwrap();
    assert_eq!((found.value, found.numbers), (Some(0), vec![3]));
}

#[test]
fn a_character_file_is_read_once() {
    let mut plain = vec![0u8; 400];
    plain[4..8].copy_from_slice(b"Enmy");
    plain[8] = 100;
    plain[100 + 5 * 4] = 77;
    plain[188..192].copy_from_slice(b"Name");
    crysirror_resource::legacy_stream::mt19937_1998_xor(&mut plain[4..], 12753);
    plain[..4].copy_from_slice(b"CHR\0");
    let mut b = Bench::new();
    b.file("chr/3.CHR", &plain);
    assert_eq!(b.int("ChrLoader", "GetStatus", &[Int(3), Int(0)]), 77);
    let waits = b.waits;
    assert_eq!(b.int("ChrLoader", "GetStatus", &[Int(3), Int(12)]), 0);
    assert_eq!(
        b.call("ChrLoader", "GetName", 10, &[Int(3), TextRef("")])
            .unwrap()
            .texts,
        [b"Name"]
    );
    assert_eq!(b.waits, waits);
    assert_eq!(b.int("ChrLoader", "IsExist", &[Int(4)]), 0);
}

#[test]
fn surfaces_reach_the_screen() {
    let mut b = Bench::new();
    // `Init` asks for fonts and sound, which this host does not have; a screen
    // that is ready is taken as it is.
    b.bridge.sact.as_mut().unwrap().claim_for_tests(ME);
    b.call("Gpx2Plus", "Init", 0, &[Int(0), Text("")]).unwrap();
    assert_eq!(b.int("Gpx2Plus", "Create", &[Int(2), Int(2), Int(24)]), 1);
    b.call(
        "Gpx2Plus",
        "Fill",
        0,
        &[1, 0, 0, 2, 2, 200, 100, 50].map(Int),
    )
    .unwrap();
    assert_eq!(
        b.int("Gpx2Plus", "GetPixsel", &[1, 1, 1].map(Int)),
        0xC86432
    );
    b.call("Gpx2Plus", "Copy", 0, &[0, 1, 0, 1, 0, 0, 2, 2].map(Int))
        .unwrap();
    assert!(
        b.call("Gpx2Plus", "Update", 0, &[0, 0, 4, 2].map(Int))
            .unwrap()
            .shown
    );
    let red = |b: &Bench| {
        b.host
            .images
            .last()
            .unwrap()
            .1
            .rgba()
            .chunks(4)
            .map(|p| p[0])
            .collect::<Vec<_>>()
    };
    assert_eq!(red(&b), [0, 200, 200, 0, 0, 200, 200, 0]);
    // Over to black in time; every picture on the way is shown.
    assert_eq!(
        b.int("Gpx2Plus", "CreatePixelOnly", &[Int(4), Int(2), Int(24)]),
        2
    );
    let before = b.host.images.len();
    let changed = b
        .call(
            "Gpx2Plus",
            "EffectCopy",
            10,
            &[1, 0, 0, 0, 0, 0, 2, 0, 0, 4, 2, 60].map(Int),
        )
        .unwrap();
    assert_eq!((changed.value, changed.shown), (Some(1), true));
    assert!(b.host.images.len() > before + 3);
    let steps = b.host.images[before..]
        .iter()
        .map(|i| i.1.rgba()[4])
        .collect::<Vec<_>>();
    assert!(
        steps.is_sorted_by(|a, b| a >= b) && steps[0] > 150,
        "{steps:?}"
    );
    assert_eq!(red(&b), [0; 8]);
}

#[test]
fn a_text_is_drawn_with_the_fonts_of_the_game() {
    let mut b = Bench::new();
    b.bridge.sact.as_mut().unwrap().claim_for_tests(ME);
    b.file("game.FNL", &fonts::tests::font());
    b.call("Gpx2Plus", "Init", 0, &[Int(0), Text("")]).unwrap();
    for command in ["<F256><S4><C9,8,7>", "A", "A"] {
        b.call("Gpx2Plus", "MsgAddText", 0, &[Text(command)])
            .unwrap();
    }
    b.int("Gpx2Plus", "Create", &[Int(8), Int(4), Int(24)]);
    b.call("Gpx2Plus", "MsgDraw", 0, &[1, 0, 0].map(Int))
        .unwrap();
    let row = (0..8)
        .map(|x| b.int("Gpx2Plus", "GetPixsel", &[1, x, 3].map(Int)) != 0)
        .collect::<Vec<_>>();
    assert_eq!(row, [true, true, false, true, true, false, false, false]);
}

#[test]
fn acx_tables_give_their_cells() {
    let mut raw = Vec::new();
    for v in [2, 0, 2, 1, 6] {
        raw.extend(i32::to_le_bytes(v));
    }
    raw.extend(b"six\0");
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&raw).unwrap();
    let packed = z.finish().unwrap();
    let mut file = b"ACX\0\0\0\0\0".to_vec();
    file.extend((packed.len() as u32).to_le_bytes());
    file.extend((raw.len() as u32).to_le_bytes());
    file.extend(packed);
    let mut b = Bench::new();
    b.file("Data/T.acx", &file);
    assert_eq!(b.int("ACXLoader", "Load", &[Text("data\\t.ACX")]), 1);
    assert_eq!(b.int("ACXLoader", "GetNumofColumn", &[]), 2);
    assert_eq!(
        b.call("ACXLoader", "GetDataInt", 47, &[Int(0), Int(0), Ref(0)])
            .unwrap()
            .numbers,
        [6]
    );
    assert_eq!(
        b.call(
            "ACXLoaderP2",
            "GetDataStringByKey",
            47,
            &[Int(6), Int(1), TextRef("")]
        )
        .unwrap()
        .texts,
        [b"six"]
    );
    assert_eq!(
        b.call("ACXLoader", "GetDataInt", 47, &[Int(0), Int(1), Ref(4)])
            .unwrap()
            .numbers,
        [4]
    );
}

#[test]
fn stoat_and_sact_keep_distinct_draw_methods() {
    let mut b = Bench::new();
    let sprites = b.bridge.sact.as_mut().unwrap().sprites.as_mut().unwrap();
    for (external, internal) in [(1, 3), (3, 1), (2, 2), (0, 0)] {
        assert_eq!(sprites.scalar_for_engine(ME, b"SP_SetDrawMethod", &[3, external], &mut b.host, true).unwrap(), Some(1));
        assert_eq!(sprites.get(3).unwrap().draw_method, internal);
        assert_eq!(sprites.scalar_for_engine(ME, b"SP_GetDrawMethod", &[3], &mut b.host, true).unwrap(), Some(external));
    }
    assert!(sprites.scalar(ME, b"SP_SetDrawMethod", &[3, 3], &mut b.host).is_err());
}

#[test]
fn moving_sprites_reach_the_scene_and_are_saved() {
    let mut b = Bench::new();
    b.call(
        "SACT2",
        "MultiSprite_SetDefaultPos",
        10,
        &[1, 3, 40, 50].map(Int),
    )
    .unwrap();
    assert_eq!(
        b.int("SACT2", "MultiSprite_ResetDefaultPos", &[1, 3].map(Int)),
        1
    );
    b.int("SACT2", "MultiSprite_SetZ", &[1, 3, 900].map(Int));
    let time = 100f32.to_bits() as i32;
    b.int(
        "SACT2",
        "MultiSprite_BeginMove",
        &[1, 3, 0, 0, 10, 20, 100, 5, time].map(Int),
    );
    assert_eq!(b.int("SACT2", "MultiSprite_GetMaxMoveTotalTime", &[]), 105);
    b.call("SACT2", "MultiSprite_SetAllMoveCurrentTime", 0, &[Int(55)])
        .unwrap();
    assert_eq!(
        b.call(
            "SACT2",
            "MultiSprite_GetPos",
            10,
            &[Int(1), Int(3), Ref(0), Ref(0)]
        )
        .unwrap()
        .numbers,
        [5, 10]
    );
    b.int("SACT2", "MultiSprite_UpdateView", &[]);
    assert_eq!(b.int("SACT2", "SP_GetMaxZ", &[]), 900);
    let layer = b.host.layers.last().unwrap()["layers"][0]["layer"].clone();
    assert_eq!(
        (&layer["rect"][0], &layer["rect"][1], &layer["order"][0]),
        (&json(5), &json(10), &json(900))
    );
    let saved = b
        .call("SACT2", "MultiSprite_Encode", 10, &[Row(vec![])])
        .unwrap()
        .rows
        .remove(0);
    b.int("SACT2", "MultiSprite_SetPos", &[1, 3, 0, 0].map(Int));
    assert_eq!(b.int("SACT2", "MultiSprite_Decode", &[Row(saved)]), 1);
    assert_eq!(
        b.call(
            "SACT2",
            "MultiSprite_GetPos",
            10,
            &[Int(1), Int(3), Ref(0), Ref(0)]
        )
        .unwrap()
        .numbers,
        [5, 10]
    );
    assert_eq!(b.int("SACT2", "MultiSprite_Decode", &[Row(vec![77])]), 0);
    assert_eq!(
        b.int("SACT2", "MultiSprite_SetZ", &[64, 3, 900].map(Int)),
        0
    );
}
fn json(n: i32) -> serde_json::Value {
    serde_json::json!(n)
}

#[test]
fn single_characters_are_sprites() {
    let mut b = Bench::new();
    b.file("game.fnl", &fonts::tests::font());
    b.call("SACT2", "SP_SetTextSpriteType", 0, &[Int(256)])
        .unwrap();
    b.call("SACT2", "SP_SetTextSpriteSize", 0, &[Int(4)])
        .unwrap();
    assert_eq!(
        b.call("SACT2", "SP_GetFontWidth", 10, &[Text("AA"), Ref(0)])
            .unwrap()
            .numbers,
        [6]
    );
    assert_eq!(b.int("SACT2", "SP_SetTextSprite", &[Int(9), Text("AB")]), 1);
    let sprite = b
        .bridge
        .sact
        .as_ref()
        .unwrap()
        .sprites
        .as_ref()
        .unwrap()
        .get(9)
        .unwrap()
        .clone();
    assert_eq!(sprite.size, [3, 4]);
    assert_eq!(b.int("SACT2", "CharSpriteManager_CreateHandle", &[]), 0);
    b.call("SACT2", "CharSprite_SetPos", 0, &[0, 6, 7].map(Int))
        .unwrap();
    let saved = b
        .call("SACT2", "CharSpriteManager_Save", 10, &[Row(vec![])])
        .unwrap()
        .rows
        .remove(0);
    assert_eq!(
        b.int("SACT2", "CharSpriteManager_ReleaseHandle", &[Int(0)]),
        1
    );
    assert!(
        b.call("SACT2", "CharSprite_SetZ", 0, &[0, 6].map(Int))
            .is_err()
    );
    assert_eq!(b.int("SACT2", "CharSpriteManager_Load", &[Row(saved)]), 1);
    b.call("SACT2", "CharSpriteManager_Rebuild", 0, &[])
        .unwrap();
    b.call("SACT2", "CharSprite_SetZ", 0, &[0, 6].map(Int))
        .unwrap();
}

#[test]
fn the_log_is_read_page_by_page() {
    let mut b = Bench::new();
    for (name, text) in [
        ("ADVLogList_AddText", "one"),
        ("ADVLogList_AddText", " two"),
        ("ADVLogList_AddNewLine", ""),
    ] {
        let arguments = if text.is_empty() {
            vec![]
        } else {
            vec![TextRef(text)]
        };
        b.call("SACT2", name, 0, &arguments).unwrap();
    }
    b.call("SACT2", "ADVLogList_AddVoice", 0, &[Int(12)])
        .unwrap();
    b.call("AnteaterADVEngine", "ADVLogList_AddNewPage", 0, &[])
        .unwrap();
    assert_eq!(b.int("SACT2", "ADVLogList_GetNumofADVLog", &[]), 2);
    assert_eq!(
        b.int("SACT2", "ADVLogList_GetNumofADVLogText", &[Int(0)]),
        2
    );
    let line = b
        .call(
            "SACT2",
            "ADVLogList_GetADVLogText",
            0,
            &[Int(0), Int(0), TextRef("")],
        )
        .unwrap();
    assert_eq!(line.texts, [b"one two"]);
    assert_eq!(b.int("SACT2", "ADVLogList_GetADVLogVoice", &[Int(0)]), 12);
    assert_eq!(
        b.int(
            "AnteaterADVEngine",
            "ADVLogList_GetADVLogVoice",
            &[Int(0), Int(0)]
        ),
        12
    );
}

#[test]
fn settings_are_kept_and_all_sprites_go() {
    let mut b = Bench::new();
    assert_eq!(b.int("SACT2", "SYSTEM_GetConfigOverFrameRateSleep", &[]), 1);
    b.call("SACT2", "SYSTEM_SetConfigOverFrameRateSleep", 0, &[Int(0)])
        .unwrap();
    assert_eq!(b.int("SACT2", "SYSTEM_GetConfigOverFrameRateSleep", &[]), 0);
    assert_eq!(
        b.bridge
            .sact
            .as_ref()
            .unwrap()
            .sprites
            .as_ref()
            .unwrap()
            .count(),
        1
    );
    b.int("SACT2", "SP_DeleteAll", &[]);
    assert_eq!(
        b.bridge
            .sact
            .as_ref()
            .unwrap()
            .sprites
            .as_ref()
            .unwrap()
            .count(),
        0
    );
    assert_eq!(
        b.call("SystemService", "GetWindowSetting", 47, &[Int(6), Ref(9)])
            .unwrap()
            .numbers,
        [1]
    );
    assert_eq!(
        b.int("SystemService", "SetWindowSetting", &[Int(6), Int(0)]),
        1
    );
    assert_eq!(
        b.call("SystemService", "GetWindowSetting", 47, &[Int(6), Ref(9)])
            .unwrap()
            .numbers,
        [0]
    );
    assert_eq!(
        b.call("SystemService", "GetWindowSetting", 47, &[Int(7), Ref(9)])
            .unwrap()
            .value,
        Some(0)
    );
    let (first, second) = (b.host.now, 12);
    b.call("SACT2", "Sleep", 0, &[]).unwrap();
    b.call("SACT2", "Sleep", 0, &[]).unwrap();
    assert!(b.host.now >= first + second);
}

#[test]
fn a_call_of_the_sound_part_is_a_script_of_its_own() {
    let (machine, call) = sound_script("Sound_PrepareFromFile", &[7], Some(b"a.ogg")).unwrap();
    let arguments = machine.hll_arguments(&call).unwrap();
    assert!(
        matches!(&arguments[..], [Argument::Scalar { bits: 7, .. }, Argument::String { bytes, .. }] if bytes[..] == *b"a.ogg")
    );
    let mut b = Bench::new();
    // Nothing is prepared on this channel, and this host cannot play.
    assert!(b.call("SoundFilePlayer", "Play", 47, &[Int(1)]).is_err());
}

#[test]
fn a_film_runs_inside_a_sprite() {
    let mut b = Bench::new();
    b.file("Movie/Op.mpg", b"12345");
    assert_eq!(b.int("DrawMovie2", "Run", &[]), 0);
    assert_eq!(b.int("DrawMovie2", "Load", &[Text("movie\\none.mpg")]), 0);
    assert_eq!(b.int("DrawMovie2", "IsEnd", &[]), 1);
    assert_eq!(b.int("DrawMovie2", "Load", &[Text("movie\\op.mpg")]), 1);
    b.call("DrawMovie2", "SetInnerVolume", 0, &[Int(50)])
        .unwrap();
    assert_eq!(b.int("DrawMovie2", "Draw", &[Int(7)]), 0);
    assert_eq!(b.int("DrawMovie2", "Run", &[]), 1);
    assert_eq!(
        (
            b.int("DrawMovie2", "Draw", &[Int(8)]),
            b.int("DrawMovie2", "Draw", &[Int(7)])
        ),
        (0, 1)
    );
    let layer = &b.host.layers.last().unwrap()["layers"][0]["layer"];
    assert_eq!(
        (layer["paint"]["asset"].as_str(), layer["rect"][2].as_u64()),
        (Some("film/1"), Some(2))
    );
    b.call("DrawMovie2", "Release", 0, &[]).unwrap();
    assert_eq!(b.host.film.len(), 2);
    assert_eq!(b.host.film[0], "5 bytes at 0.5");
    assert!(b.host.film[1].starts_with("Remove"));
}
#[test]
fn libraries_that_do_nothing_let_the_script_go_on() {
    let mut b = Bench::new();
    assert_eq!(b.int("AliceLogo4", "Init", &[Int(0)]), 1);
    assert_eq!(
        b.call("AliceLogo4", "Run", 0, &[Int(0), Int(1)])
            .unwrap()
            .value,
        None
    );
    assert_eq!(b.int("SteamAdapter", "Init", &[]), 0);
    assert_eq!(b.int("Array", "NV_eneq", &[Row(vec![3, 1, 3]), Int(3)]), 2);
    let found = b
        .call(
            "Array",
            "NV_sceq",
            10,
            &[Row(vec![3, 1, 3]), Int(1), Int(3), Ref(-1)],
        )
        .unwrap();
    assert_eq!((found.value, found.numbers), (Some(1), vec![2]));
    b.call("MainSurface", "SetOverlayFlag", 0, &[Int(4)])
        .unwrap();
    assert_eq!(b.int("MainSurface", "GetOverlayFlag", &[]), 4);
}
#[test]
fn monsters_and_maps_of_the_battles() {
    let page = crate::code_page::CodePage::default();
    let text = page
        .encode("モンスター[0] = {\n名前 = \"ハニー\"\nスケール = 2\n}\n")
        .unwrap();
    let mut b = Bench::new();
    b.file(
        "Data/reigndata.RED",
        &aar::tests::archive(&[("other", b"x"), ("Monster.txt", &text)]),
    );
    assert_eq!(b.int("MonsterInfo", "Load", &[Text("none.txt")]), 0);
    assert_eq!(b.int("MonsterInfo", "Load", &[Text("monster.TXT")]), 1);
    assert_eq!(b.int("MonsterInfo", "GetNumof", &[]), 1);
    let name = b
        .call("MonsterInfo", "GetViewName", 0, &[Int(0), TextRef("")])
        .unwrap();
    assert_eq!(name.texts[0], page.encode("ハニー").unwrap());

    let packed = |raw: &[u8]| {
        let mut z = flate2::write::ZlibEncoder::new(
            (raw.len() as u32).to_le_bytes().to_vec(),
            flate2::Compression::default(),
        );
        z.write_all(raw).unwrap();
        z.finish().unwrap()
    };
    let (list, body) = (
        packed(b"\x07\0\0\0\x01\0\0\0"),
        packed(&[5, 1, 0, 0, 0, b'a', 0]),
    );
    let mut file = b"TS3M".to_vec();
    let maps = 28 + 8 + list.len() as u32;
    let after = maps + 16;
    for n in [100, 28, 28, 28, maps, maps, 2, list.len() as u32] {
        file.extend(u32::to_le_bytes(n));
    }
    file.extend(&list);
    for n in [1, 33, body.len() as u32, after] {
        file.extend(u32::to_le_bytes(n));
    }
    file.extend(&body);
    b.file("Data/Toushin3Map.dat", &file);
    assert_eq!(b.int("Toushin3Loader", "GetMapInfoCount", &[]), -1);
    assert_eq!(b.int("Toushin3Loader", "LoadMapInfo", &[]), 1);
    assert_eq!(b.int("Toushin3Loader", "GetMapInfoCount", &[]), 2);
    b.int("Toushin3Loader", "LoadMapData", &[Int(33)]);
    let byte = b.call("Toushin3Loader", "GetByte", 10, &[Ref(0)]).unwrap();
    let int = b.call("Toushin3Loader", "GetInt", 10, &[Ref(0)]).unwrap();
    let text = b
        .call("Toushin3Loader", "GetString", 10, &[TextRef("")])
        .unwrap();
    assert_eq!(
        (byte.numbers[0], int.numbers[0], &text.texts[0][..]),
        (5, 1, &b"a"[..])
    );
    assert_eq!(b.int("Toushin3Loader", "UnloadMapData", &[]), 1);
}

#[test]
fn messages_are_marked_when_they_are_asked_about() {
    let mut b = Bench::new();
    let mut ask =
        |name: &str, arguments: &[Arg<'_>]| b.call("vmMsgSkip", name, 10, arguments).unwrap().value;
    assert_eq!(ask("EnumHandle", &[]), Some(0));
    assert_eq!(ask("Open", &[Text("read.asd"), Int(0)]), Some(1));
    assert_eq!(ask("EnumHandle", &[]), Some(1));
    assert_eq!(
        [
            ask("Query", &[Int(1), Int(3)]),
            ask("Query", &[Int(1), Int(3)])
        ],
        [Some(0), Some(0)]
    );
    let _ = b.call("vmMsgSkip", "SetState", 0, &[Int(1)]).unwrap();
    let mut ask = |n: i32| {
        b.call("vmMsgSkip", "Query", 10, &[Int(1), Int(n)])
            .unwrap()
            .value
    };
    assert_eq!(
        [ask(3), ask(4), ask(4), ask(99)],
        [Some(1), Some(0), Some(1), Some(0)]
    );
}
#[test]
fn later_settings_of_sprites() {
    let mut b = Bench::new();
    let sprites = b.bridge.sact.as_mut().unwrap().sprites.as_mut().unwrap();
    sprites
        .create(ME, 3, [20, 10], [9, 9, 9, 255], &mut b.host)
        .unwrap();
    sprites
        .scalar(ME, b"SP_SetPos", &[3, 100, 50], &mut b.host)
        .unwrap();
    let last = |b: &Bench| b.host.layers.last().unwrap()["layers"][0]["layer"].clone();
    assert_eq!(
        last(&b)["filter"]["multiply"],
        serde_json::json!([1.0, 1.0, 1.0])
    );
    b.int(
        "SACT2",
        "SP_SetAddColor",
        &[Int(3), Int(51), Int(0), Int(300), Int(0)],
    );
    b.int(
        "SACT2",
        "SP_SetMultipleColor",
        &[Int(3), Int(0), Int(255), Int(255)],
    );
    assert_eq!(
        last(&b)["filter"],
        serde_json::json!({"multiply":[0.0, 1.0, 1.0],"add":[0.0, 0.0, 1.0]})
    );
    b.int(
        "SACT2",
        "SP_SetSurfaceArea",
        &[Int(3), Int(5), Int(2), Int(30), Int(4)],
    );
    let layer = last(&b);
    assert_eq!(
        (&layer["rect"], &layer["clip"]),
        (
            &serde_json::json!([95, 48, 20, 10]),
            &serde_json::json!([5, 2, 15, 4])
        )
    );
    let area = b
        .call(
            "SACT2",
            "SP_GetSurfaceArea",
            10,
            &[Int(3), Ref(0), Ref(0), Ref(0), Ref(0)],
        )
        .unwrap();
    assert_eq!(area.numbers, [5, 2, 30, 4]);
    let corner = |x: f32, y: f32, u: f32, v: f32| [x, y, 0., 1., u, v].map(Arg::Float);
    // Twice as large and turned by a quarter.
    let corners = [
        corner(300., 0., 0., 0.),
        corner(300., 40., 20., 0.),
        corner(280., 40., 20., 10.),
        corner(280., 0., 0., 10.),
    ];
    let mut arguments = vec![Int(3)];
    arguments.extend(corners.into_iter().flatten());
    assert_eq!(b.int("SACT2", "SP_SetSpriteTransformPos", &arguments), 0);
    b.int("SACT2", "SP_SetSpriteTransformMode", &[Int(3), Int(1)]);
    assert_eq!(last(&b)["visible"], serde_json::json!(false));
    assert_eq!(b.int("SACT2", "SP_SetSpriteTransformPos", &arguments), 1);
    let matrix: Vec<f64> = last(&b)["transform"]["local_matrix"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_f64().unwrap())
        .collect();
    assert_eq!(
        [
            matrix[0], matrix[1], matrix[4], matrix[5], matrix[12], matrix[13]
        ],
        [0., 2., -2., 0., 300., 0.]
    );
    b.int("SACT2", "SP_Suspend", &[Int(3)]);
    assert_eq!(b.int("SACT2", "SP_IsSuspend", &[Int(3)]), 1);
}

#[test]
fn sounds_go_by_name() {
    use crate::assets::{Class, tests::assets};
    let mut b = Bench::new();
    let classes = [
        (Class::Sound, vec![("beep.ogg", 1, vec![1])]),
        (Class::Voice, vec![("hello.ogg", 1, vec![2])]),
    ];
    b.bridge.assets = Some(Arc::new(assets(&classes)));
    let mut ask = |name: &str, arguments: &[Arg<'_>]| b.int("SACT2", name, arguments);
    assert_eq!(
        ["beep", "HELLO", "none"].map(|name| ask("IsExistFile", &[Text(name)])),
        [1, 1, 0]
    );
    assert_eq!(ask("GetGroupNumFromFile", &[Text("beep")]), 2);
    assert_eq!(ask("IsExistSeID", &[Int(4)]), 0);
    assert_eq!(ask("IsPlaySe", &[Int(4)]), 0);
    ask("SetSeParam", &[Int(4), Int(100), Int(0)]);
    assert_eq!(
        [
            ask("IsExistSeID", &[Int(4)]),
            ask("IsPlaySe", &[Int(4)]),
            ask("StopSe", &[Int(4)])
        ],
        [1, 0, 1]
    );
    assert_eq!(ask("Prepare", &[Int(1), Text("none"), Int(0)]), 0);
    assert_eq!(ask("MillisecondsToSamples", &[Int(500), Int(44100)]), 22050);
}
