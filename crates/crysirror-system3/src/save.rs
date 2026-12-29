//! Save files, laid out as the Windows versions of these engines did.
//!
//! A file holds the place in the script, the variables, the windows and the
//! strings. It holds no picture: scripts draw their screen again.

use crysirror_system35::R;

use crate::engine::Engine;
use crate::screen::Area;
use crate::window::Window;

const HEAD: usize = 112;
const SIZE: usize = 9510;
const STRING: usize = 22;
const VARS: usize = 512;
const STRINGS_FILE: &str = "ASLEEP.DAT";

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes(&mut self, n: usize) -> &[u8] {
        let (a, b) = self.0.split_at(n.min(self.0.len()));
        self.0 = b;
        a
    }
    fn word(&mut self) -> u16 {
        match self.bytes(2) {
            &[a, b] => u16::from_le_bytes([a, b]),
            _ => 0,
        }
    }
    fn string(&mut self) -> Vec<u8> {
        let b = self.bytes(STRING);
        b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())].to_vec()
    }
    fn window(&mut self) -> Window {
        let [sx, sy, ex, ey, save, frame, _, _] = std::array::from_fn(|_| self.word());
        // Places left of the screen are kept as negative numbers.
        let area = [sx, sy, ex, ey].map(|v| i32::from(v as i16));
        let area = Area::new(area[0], area[1], area[2], area[3]);
        Window::new(area, frame != 0, save != 0)
    }
}

fn put(out: &mut Vec<u8>, v: u16) {
    out.extend(v.to_le_bytes());
}
fn put_string(out: &mut Vec<u8>, s: &[u8]) {
    let end = out.len() + STRING;
    out.extend_from_slice(&s[..s.len().min(STRING)]);
    out.resize(end, 0);
}
fn put_window(out: &mut Vec<u8>, w: &Window) {
    let a = w.area;
    let words = [a.sx, a.sy, a.ex, a.ey, w.save.into(), w.frame.into(), 0, 0];
    words.iter().for_each(|&v| put(out, v as u16));
}

impl Engine {
    pub(crate) fn save_name(index: i32) -> String {
        format!("ASLEEP_{}.DAT", (b'A' + (index - 1) as u8) as char)
    }
    /// A save of this player, or else one of the original in the game folder.
    pub(crate) fn read_save(&self, name: &str) -> Option<Vec<u8>> {
        let own = self.store.load(name);
        own.or_else(|| self.files.loose(name).map(|d| d.to_vec()))
    }

    pub(crate) fn save(&mut self, index: i32) {
        let head = format!(
            "This is save data for System{}  Union  [CrySirror] For NACT/ADV system",
            self.title.version
        );
        let mut out = head.into_bytes();
        out.resize(HEAD, b' ');
        let place = [
            self.sc.page as u16 + 1,
            0,
            0,
            0,
            self.audio.page as u16,
            0,
            self.sc.at as u16,
            0,
        ];
        place.iter().for_each(|&v| put(&mut out, v));
        self.var[..VARS].iter().for_each(|&v| put(&mut out, v));
        let (m, t) = (self.menu_style, self.text_style);
        put(&mut out, m.size as u16);
        put(&mut out, t.size as u16);
        for c in [
            self.scr.bank.unwrap_or(0),
            t.color,
            m.color,
            m.frame,
            m.back,
            t.frame,
            t.back,
        ] {
            put(&mut out, c.into());
        }
        for w in self.menu_w.iter().chain(&self.text_w) {
            put_window(&mut out, w);
        }
        for s in self
            .strings
            .iter()
            .chain(self.string_stack.iter().flatten())
        {
            put_string(&mut out, s);
        }
        for v in self.var_stack.iter().flatten() {
            put(&mut out, *v);
        }
        debug_assert_eq!(out.len(), SIZE);
        if !self.store.save(&Self::save_name(index), &out) {
            self.note("a save could not be written".into());
        }
    }
    /// False when there is no such save.
    pub(crate) fn load(&mut self, index: i32) -> R<bool> {
        let data = self.read_save(&Self::save_name(index));
        let Some(data) = data.filter(|d| d.len() >= SIZE) else {
            return Ok(false);
        };
        let mut r = Reader(&data[HEAD..]);
        let [page, _, _, _, music, _, at, _] = std::array::from_fn(|_| r.word());
        let Some(page) = page.checked_sub(1).map(usize::from) else {
            return Ok(false);
        };
        if !self.sc.saved_place(page, at.into()) {
            return Ok(false);
        }
        // The cached destination is ready. No fallible restore work follows.
        self.go(page, at.into())?;
        for v in &mut self.var[..VARS] {
            *v = r.word();
        }
        let sizes = [r.word(), r.word()];
        for (s, size) in self.styles().into_iter().zip(sizes) {
            s.size = i32::from(size).clamp(8, 64);
        }
        let mut color = || r.word() as u8;
        let bank = color();
        self.scr.bank = (bank != 0).then_some(bank);
        self.text_style.color = color();
        self.menu_style.color = color();
        self.menu_style.frame = color();
        self.menu_style.back = color();
        self.text_style.frame = color();
        self.text_style.back = color();
        for w in self.menu_w.iter_mut().chain(&mut self.text_w) {
            *w = r.window();
        }
        let stack = self.string_stack.iter_mut().flatten();
        for s in self.strings.iter_mut().chain(stack) {
            *s = r.string();
        }
        for v in self.var_stack.iter_mut().flatten() {
            *v = r.word();
        }
        self.play_music(music.into());
        Ok(true)
    }

    /// `L`: a save, the kept strings, or one variable of a save.
    pub(crate) fn load_command(&mut self, index: i32) -> R {
        match index {
            0 => {
                if let Some(data) = self
                    .read_save(STRINGS_FILE)
                    .filter(|d| d.len() >= 40 + self.strings.len() * STRING)
                {
                    let mut r = Reader(&data);
                    self.var[21..=40].fill_with(|| r.word());
                    self.strings.fill_with(|| r.string());
                }
            }
            1..=26 => {
                if self.load(index)? {
                    self.set_rnd(0);
                }
            }
            101..=126 => {
                let data = self.read_save(&Self::save_name(index - 100));
                let first = data.and_then(|d| {
                    let b = d.get(HEAD + 16..HEAD + 18)?;
                    Some(u16::from_le_bytes([b[0], b[1]]))
                });
                self.set_rnd(first.unwrap_or(255).into());
            }
            _ => {}
        }
        Ok(())
    }
    /// `Q 0`: strings and variables that all saves share.
    pub(crate) fn save_strings(&mut self) {
        let mut out = Vec::new();
        self.var[21..=40].iter().for_each(|&v| put(&mut out, v));
        self.strings.iter().for_each(|s| put_string(&mut out, s));
        if !self.store.save(STRINGS_FILE, &out) {
            self.note("the shared strings could not be written".into());
        }
    }
}
