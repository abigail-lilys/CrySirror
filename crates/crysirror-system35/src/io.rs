//! The boundary between the portable VM and its host.
//!
//! The VM never opens a file, a device or a window. It reads game data through
//! [`GameFiles`], keeps saves through [`SaveStore`], and exchanges frames,
//! input, sound and glyphs with the adapter through the plain data in [`Io`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

/// Data archive families, in the order of the original engine's file table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Scenario,
    Graphics,
    Wave,
    Midi,
    Data,
    Resource,
    Music,
}

/// Numbered pictures of a demo. A missing frame keeps the preceding
/// picture on screen for its tick, without renumbering later frames.
pub trait DemoFrames {
    fn slot_count(&self) -> usize;
    fn frame(&self, no: usize) -> Option<Vec<u8>>;
}

/// Read-only access to the installed game.
pub trait GameFiles {
    /// Entry `no` (zero based) of an archive family.
    fn read(&self, kind: Kind, no: usize) -> Option<Arc<[u8]>>;
    /// Whether the archive family has an entry linked at `no` (zero based).
    fn linked(&self, kind: Kind, no: usize) -> bool;
    /// Whether that entry's volume is installed too.
    fn exists(&self, kind: Kind, no: usize) -> bool;
    /// Number of link slots in an archive family. Zero when it is absent.
    fn count(&self, kind: Kind) -> usize;
    /// A loose file in the game folder, found without regard to letter case.
    fn loose(&self, name: &str) -> Option<Arc<[u8]>>;
    /// Initial contents of an installed data file before a partial update.
    /// Hosts with fallible storage must distinguish missing from unreadable.
    fn loose_for_update(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.loose(name).map(|data| data.to_vec()))
    }
    /// Open the numeric ALK directory. Only requested pictures are read.
    fn demo_frames(&self, name: &str) -> Result<Rc<dyn DemoFrames>, String>;
    /// Names of the loose files in the game folder.
    fn names(&self) -> Vec<String>;
}

/// Calendar time in the host's zone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Civil {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    /// Sunday is zero.
    pub weekday: u16,
}

/// The writable save area.
pub trait SaveStore {
    fn load(&self, name: &str) -> Option<Vec<u8>>;
    /// A missing file permits initialization from the install. A failed
    /// read must leave the current save untouched.
    fn load_for_update(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.load(name))
    }
    /// Replace `name` in one step. False when the host refused.
    fn save(&self, name: &str, data: &[u8]) -> bool;
    fn remove(&self, name: &str) -> bool;
    fn modified(&self, name: &str) -> Option<Civil>;
}

/// Colour samples as the archive stores them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pixels {
    /// Palette indices.
    Indexed(Vec<u8>),
    /// RGB565 words.
    High(Vec<u16>),
    /// Packed R, G, B bytes.
    True(Vec<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureKind {
    Vsp,
    Pms8,
    Pms16,
    Bmp8,
    Bmp24,
    Qnt,
    Jpeg,
    Webp,
}

/// A decoded picture that still has its origin, palette and separate alpha.
#[derive(Clone, Debug)]
pub struct Picture {
    pub kind: PictureKind,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub pixels: Pixels,
    pub palette: Option<Box<[[u8; 3]; 256]>>,
    /// Default palette bank of a VSP, or the bank mask of a PMS8.
    pub bank: u16,
    pub alpha: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Encoding {
    #[default]
    Sjis,
    Utf8,
    /// Chinese releases that replaced the text with GBK.
    Gbk,
}

/// Format and text services shared with the other engines.
pub trait Codecs {
    fn picture(&self, data: &[u8]) -> Result<Picture, String>;
    fn decode_text(&self, encoding: Encoding, bytes: &[u8]) -> String;
    fn encode_text(&self, encoding: Encoding, text: &str) -> Vec<u8>;
    fn inflate(&self, data: &[u8], limit: usize) -> Option<Vec<u8>>;
    fn deflate(&self, data: &[u8]) -> Vec<u8>;
}

/// A composed picture of the view area.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontKey {
    pub mincho: bool,
    pub size: u16,
}

/// Coverage of one glyph relative to the pen position on the base line.
#[derive(Clone, Debug, Default)]
pub struct GlyphBitmap {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub coverage: Vec<u8>,
}

/// Sources of encoded sound. The adapter resolves them when it starts a voice.
#[derive(Clone, Debug)]
pub enum SoundSource {
    Encoded(Arc<[u8]>),
    /// A music archive stream occupying a PCM slot (S3xMusic channel one).
    Music(Arc<[u8]>),
    /// A loose file of the game folder.
    File(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Voice {
    /// Compact disc, BGM archive or streamed music.
    Music,
    Midi,
    /// Effect slots. The number is the engine's own slot number.
    Wave(u16),
    /// Right half of a slot that plays two files at once.
    WaveRight(u16),
}

/// Which side of the output a voice belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Both,
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub struct Play {
    pub voice: Voice,
    pub source: SoundSource,
    /// Total passes, or none for an endless loop.
    pub passes: Option<u32>,
    /// Loop window in source sample frames.
    pub loop_start: u64,
    pub loop_end: Option<u64>,
    pub start_ms: u32,
    /// Linear gain, already including the mixer level.
    pub gain: f32,
    pub swap_channels: bool,
    pub side: Side,
    pub fade_in_ms: u32,
}

#[derive(Clone, Debug)]
pub enum SoundCommand {
    Play(Play),
    Stop {
        voice: Voice,
        fade_ms: u32,
    },
    Gain {
        voice: Voice,
        gain: f32,
        over_ms: u32,
    },
    Pause {
        voice: Voice,
        paused: bool,
    },
    /// Open a live General MIDI output.
    MidiOpen {
        gain: f32,
    },
    /// Channel messages to play now, in order.
    MidiSend(Vec<Vec<u8>>),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct VoiceState {
    /// The source still has input left. True while it is being prepared.
    pub playing: bool,
    /// Fade-in, gain ramp or stop fade on this voice, including a queued ramp.
    pub fading: bool,
    /// Source position, which can wrap at a loop point.
    pub position_ms: u32,
    /// Mixer transport time across passes. Preparation and pause do not count.
    pub elapsed_ms: u64,
    /// Latched by the mixer when the first source or loop endpoint is reached.
    pub first_pass_complete: bool,
    /// Zero until the host knows it.
    pub length_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Hidden,
    Arrow,
    Wait,
    Beam,
    Cross,
    Hand,
    Move,
    No,
}

/// A pointer picture carried by the game's resource archive.
#[derive(Clone, Debug)]
pub struct CursorImage {
    pub width: u32,
    pub height: u32,
    pub hot_x: i32,
    pub hot_y: i32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug)]
pub enum Cursor {
    Shape(CursorShape),
    Image(Rc<CursorImage>),
}

/// Counts of what the script asked for, without any text of the game.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub commands: u64,
    pub missing_commands: BTreeMap<String, u64>,
    pub missing_functions: BTreeMap<String, u64>,
    pub warnings: BTreeMap<String, u64>,
    pub modules: BTreeMap<String, u64>,
    /// Scenario pages that ran.
    pub pages: BTreeSet<usize>,
}

impl Report {
    const LIMIT: usize = 512;
    /// Count a line. True when it is new.
    pub fn note(map: &mut BTreeMap<String, u64>, text: &str) -> bool {
        if let Some(n) = map.get_mut(text) {
            *n += 1;
            return false;
        }
        if map.len() < Self::LIMIT {
            map.insert(text.into(), 1);
            return true;
        }
        false
    }
}

/// Everything the running script and its host tell each other.
#[derive(Default)]
pub struct Io {
    // Host to script.
    pub now_ms: u64,
    pub civil: Option<Civil>,
    pub keys: Keys,
    pub pointer: (i32, i32),
    pub wheel_up: u32,
    pub wheel_down: u32,
    pub joystick: u16,
    /// Set by the host whenever any input value changed.
    pub input_changed: bool,
    pub voices: HashMap<Voice, VoiceState>,
    pub glyphs: HashMap<(FontKey, char), Option<Rc<GlyphBitmap>>>,
    /// Characters the input method finished, oldest first.
    pub typed: String,
    /// An input method is composing, so its keys are not the game's.
    pub composing: bool,
    pub stop: bool,
    /// Desktop size and depth, for scripts that ask.
    pub desktop: (u16, u16),

    // Script to host.
    pub frame: Option<Frame>,
    /// A bounded program stream, consumed by the host on the next step.
    #[cfg(feature = "runtime")]
    pub movie: Option<Arc<dyn crysirror_core::service::AssetReader>>,
    pub movie_playing: bool,
    /// Inclusive frame interval. A new interval takes effect once timing is known.
    pub movie_range: Option<[u32; 2]>,
    pub movie_seek: bool,
    pub movie_repeat: bool,
    pub title: Option<String>,
    pub sound: VecDeque<SoundCommand>,
    pub glyph_wants: Vec<(FontKey, char)>,
    pub glyph_asked: HashSet<(FontKey, char)>,
    /// A text field is open. The host sends typed characters meanwhile.
    pub text_field: Option<[i32; 4]>,
    pub cursor: Option<Cursor>,
    pub warp: Option<(i32, i32)>,
    pub log: Vec<String>,
    pub report: Report,
    /// Page and byte offset of the command that runs now.
    pub place: (usize, usize),
}

pub type SharedIo = Rc<RefCell<Io>>;

/// Held keys by Windows virtual key code.
#[derive(Clone)]
pub struct Keys(pub [bool; 256]);

impl Default for Keys {
    fn default() -> Self {
        Self([false; 256])
    }
}

/// Virtual key codes the engine itself looks at.
#[allow(missing_docs)]
pub mod vk {
    pub const MOUSE_LEFT: usize = 0x01;
    pub const MOUSE_RIGHT: usize = 0x02;
    pub const MOUSE_MIDDLE: usize = 0x04;
    pub const BACKSPACE: usize = 0x08;
    pub const TAB: usize = 0x09;
    pub const RETURN: usize = 0x0d;
    pub const SHIFT: usize = 0x10;
    pub const CTRL: usize = 0x11;
    pub const ESCAPE: usize = 0x1b;
    pub const SPACE: usize = 0x20;
    pub const PAGE_UP: usize = 0x21;
    pub const PAGE_DOWN: usize = 0x22;
    pub const END: usize = 0x23;
    pub const HOME: usize = 0x24;
    pub const LEFT: usize = 0x25;
    pub const UP: usize = 0x26;
    pub const RIGHT: usize = 0x27;
    pub const DOWN: usize = 0x28;
    pub const PAD_2: usize = 0x62;
    pub const PAD_4: usize = 0x64;
    pub const PAD_6: usize = 0x66;
    pub const PAD_8: usize = 0x68;
    pub const KEY_Z: usize = 0x5a;
    pub const F1: usize = 0x70;
}
