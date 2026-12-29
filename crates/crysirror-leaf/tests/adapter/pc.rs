// SPDX-License-Identifier: MPL-2.0
use super::*;
use buttons::{ENTER, ESCAPE, LEFT, RIGHT};
use common::older::{A::N, f, game, say, sdt};
use crysirror_core::{
    image_processing::{ImageJob, ImageProcess, ImageProcessState, RgbaImage},
    service::{CivilTime, CivilTimeQuery, CivilTimeState},
};
use crysirror_leaf::lf::original::Save;

#[derive(Default)]
pub(super) struct Presenter {
    captures: u8,
    foreign: bool,
}

struct Clock(u8);
impl CivilTimeQuery for Clock {
    fn client(&self) -> ClientId {
        CLIENT
    }
    fn poll(&mut self) -> Outcome<CivilTimeState> {
        self.0 += 1;
        match self.0 {
            1 => Ok(CivilTimeState::Pending),
            2 => Ok(CivilTimeState::Ready(
                CivilTime::from_unix_ms(CLIENT, 1_000_000_000_000, 0).unwrap(),
            )),
            _ => panic!("clock sampled twice"),
        }
    }
}

struct Readback {
    client: ClientId,
    pending: bool,
    serial: u8,
}
impl ImageProcess for Readback {
    fn poll(&mut self) -> Outcome<ImageProcessState> {
        if std::mem::take(&mut self.pending) {
            return Ok(ImageProcessState::Pending);
        }
        let bytes = [self.serial, 30, 42, 255].repeat(80 * 60);
        Ok(ImageProcessState::Ready(Arc::new(RgbaImage::new(
            self.client,
            [80, 60],
            bytes.into(),
        )?)))
    }
}

impl Presenter {
    pub(super) fn clock(&self, client: ClientId) -> Outcome<Box<dyn CivilTimeQuery>> {
        assert_eq!(client, CLIENT);
        Ok(Box::new(Clock(0)))
    }
    pub(super) fn image(
        &mut self,
        client: ClientId,
        size: [u32; 2],
        order: [i32; 2],
        commands: &[u8],
    ) -> Outcome<ImageJob> {
        assert_eq!(client, CLIENT);
        assert_eq!(order, [i32::MAX; 2]);
        assert_eq!(size, [80, 60]);
        let requests: Vec<crysirror_scene::layer::LayerCommand> =
            serde_json::from_slice(commands).unwrap();
        assert_eq!(requests.len(), 1);
        let request: serde_json::Value = serde_json::from_slice(commands).unwrap();
        let paint = &request[0]["layer"]["paint"];
        assert_eq!(paint["kind"], "snapshot");
        assert_eq!(paint["size"], serde_json::json!([800, 600]));
        let scene = paint.to_string();
        assert!(scene.contains("upload/"), "story pictures missing");
        assert!(
            !scene.contains("glyph_run"),
            "menu or dialogue in thumbnail"
        );
        self.captures += 1;
        Ok(Box::new(Readback {
            client: if self.foreign { ClientId(99) } else { client },
            serial: self.captures,
            pending: true,
        }))
    }
}

fn menu() -> Session {
    let code = [
        f("B", &[N(-2), N(10), N(0), N(0)]),
        f("C", &[N(1), N(1), N(1), N(-2)]),
        say("保存前。", 1),
        say("保存後。", 2),
        f("GameEnd", &[]),
    ];
    let folder = game(&[("EV_0301MORNING", sdt(&code))]);
    let host = installed(
        folder
            .names
            .iter()
            .map(|n| (n.as_str(), folder.data[n].clone()))
            .collect(),
    );
    let mut session = Session::new(host);
    session.rest(3);
    for button in [ENTER, ENTER] {
        session.frame(button);
    }
    session.until("story", |h| shown(h, "保存前。"));
    session.rest(80);
    session.frame(ESCAPE);
    session.frame(ENTER);
    assert!(shown(&session.host, "PC保存へ"));
    // From slot one, wrap past Back to the format switch.
    for button in [LEFT, LEFT, ENTER] {
        session.frame(button);
    }
    assert!(shown(&session.host, "JSON保存へ"));
    assert!(shown(&session.host, "PC01"));
    session
}

fn shown(host: &Computer, text: &str) -> bool {
    texts(host).iter().any(|line| line.contains(text))
}

fn pc(number: usize) -> VfsPath {
    VfsPath::new(Mount::Save, &format!("leaf/save_{number:02}.sav")).unwrap()
}

fn finish(session: &mut Session, notice: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !shown(&session.host, notice) {
        assert!(
            std::time::Instant::now() < deadline,
            "missing {notice}: {:?}",
            texts(&session.host)
        );
        session.frame(0);
        std::thread::yield_now();
    }
}

#[test]
fn pc_pages_publish_only_after_both_receipts_and_reload_the_wait_after_restart() {
    let mut s = menu();
    let label = parts(&s.host)
        .filter_map(|l| l["paint"]["glyphs"].as_array())
        .flat_map(|g| g.windows(2))
        .find(|g| g[0]["character"] == "P" && g[1]["character"] == "C")
        .unwrap();
    assert_eq!(label[0]["horizontal_scale"], 0.5);
    assert!(label[1]["horizontal_scale"].is_null());
    assert_eq!(
        label[1]["baseline"][0].as_f64().unwrap() - label[0]["baseline"][0].as_f64().unwrap(),
        label[0]["cell_width"].as_f64().unwrap()
    );
    // Go to the preceding page, which wraps to page ten, then PC100.
    for key in [LEFT, LEFT, LEFT, LEFT, ENTER, LEFT] {
        s.frame(key);
    }
    assert!(shown(&s.host, "PC100"));
    s.frame(ENTER);
    assert!(shown(&s.host, "PCセーブ中"));
    assert_eq!(s.host.pc.captures, 1);
    s.frame(ENTER);
    s.frame(RIGHT);
    assert!(s.host.storage.read(&pc(99)).is_err());
    finish(&mut s, "PCセーブしました");
    assert_eq!(s.host.pc.captures, 1);
    let bytes = s.host.storage.read(&pc(99)).unwrap();
    let saved = Save::parse(&bytes).unwrap();
    assert_eq!(bytes.len(), 30952);
    assert_eq!(saved.head.time, [2001, 9, 9, 1, 46, 40]);
    assert_eq!(saved.head.line, "保存前。");
    assert_eq!(saved.head.picture.rgba, [1, 30, 42, 255].repeat(4800));
    assert!(s.host.storage.read(&pc(0)).is_err());
    assert!(
        s.host
            .storage
            .read(&VfsPath::new(Mount::Save, "leaf/save99.json").unwrap())
            .is_err()
    );
    let mut again = Session::new(Computer {
        storage: s.host.storage.clone(),
        ..Default::default()
    });
    again.rest(3);
    again.frame(RIGHT);
    again.frame(ENTER);
    assert!(shown(&again.host, "PC100"));
    again.frame(ENTER);
    again.frame(ENTER);
    again.until("restored story", |h| shown(h, "保存前。"));
    again.rest(100);
    again.frame(ENTER);
    again.until("following wait", |h| shown(h, "保存後。"));
    assert_eq!(again.host.storage.read(&pc(99)).unwrap(), bytes);
}

#[test]
fn pc_capture_cancels_and_protects_overwrites_and_conflicting_files() {
    let mut s = menu();
    for key in [ENTER, 0, ESCAPE] {
        s.frame(key);
    }
    assert!(shown(&s.host, "中止しました"));
    s.rest(6);
    assert!(s.host.storage.read(&pc(0)).is_err());
    s.host.pc.foreign = true;
    s.frame(ENTER);
    finish(&mut s, "PCセーブできません");
    assert!(s.host.storage.read(&pc(0)).is_err());
    s.host.pc.foreign = false;
    s.frame(ENTER);
    finish(&mut s, "PCセーブしました");
    s.frame(ENTER);
    assert!(shown(&s.host, "上書き"));
    s.frame(ENTER); // No is selected.
    assert_eq!(s.host.pc.captures, 3);
    for key in [ENTER, LEFT, ENTER] {
        s.frame(key);
    }
    finish(&mut s, "PCセーブしました");
    let saved = Save::parse(&s.host.storage.read(&pc(0)).unwrap()).unwrap();
    assert_eq!(saved.head.picture.rgba[0], 4);
    for key in [ENTER, LEFT, ENTER] {
        s.frame(key);
    }
    s.host
        .storage
        .write_atomic(&pc(0), b"external revision")
        .unwrap();
    finish(&mut s, "PCセーブできません");
    assert_eq!(s.host.storage.read(&pc(0)).unwrap(), b"external revision");
    for key in [ESCAPE, ESCAPE, buttons::F5] {
        s.frame(key);
    }
    assert!(
        s.host
            .storage
            .read(&VfsPath::new(Mount::Save, "leaf/save00.json").unwrap())
            .is_ok()
    );
    assert_eq!(s.host.storage.read(&pc(0)).unwrap(), b"external revision");
}

#[test]
fn pc_menu_keeps_installed_and_client_files_with_the_same_number_separate() {
    let mut s = menu();
    s.frame(ENTER);
    finish(&mut s, "PCセーブしました");
    let client = s.host.storage.read(&pc(0)).unwrap();
    let mut installed = client.clone();
    // Mark the independent installation's thumbnail with another color.
    installed[56..59].copy_from_slice(&[42, 30, 99]);
    let path = VfsPath::new(Mount::Asset, "WA2/save_00.sav").unwrap();
    s.host
        .storage
        .0
        .lock()
        .unwrap()
        .insert(path.clone(), installed.clone());

    let mut again = Session::new(Computer {
        storage: s.host.storage.clone(),
        ..Default::default()
    });
    again.rest(3);
    for key in [RIGHT, ENTER] {
        again.frame(key);
    }
    assert!(shown(&again.host, "元01"));
    assert!(shown(&again.host, "PC01"));
    for key in [ESCAPE, LEFT, ENTER, ENTER] {
        again.frame(key);
    }
    again.until("story", |host| shown(host, "保存前。"));
    again.rest(80);
    again.frame(ESCAPE);
    again.frame(ENTER);
    let mut click = |x, y| {
        again.host.now += 17;
        let input = InputFrame {
            pointer_x: x,
            pointer_y: y,
            buttons_pressed: buttons::MOUSE_LEFT,
            ..Default::default()
        };
        again.vm.step(&mut again.host, input, 1000).unwrap();
    };
    click(610, 510);
    click(140, 142);
    assert!(shown(&again.host, "PC01  上書き"));
    assert!(!shown(&again.host, "元01"));
    again.host.pc.captures = 8;
    again.frame(LEFT);
    again.frame(ENTER);
    finish(&mut again, "PCセーブしました");
    assert_eq!(again.host.storage.read(&path).unwrap(), installed);
    let new = again.host.storage.read(&pc(0)).unwrap();
    assert_eq!(Save::parse(&new).unwrap().head.picture.rgba[0], 9);
    assert_ne!(new, client);
}
