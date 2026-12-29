// SPDX-License-Identifier: MPL-2.0
//! The engine functions that scripts call: `.fnc` files give each number a name, its
//! arguments and their defaults. What a function does is found by its name, since
//! numbers may differ between games.

use crate::{bytes, vm::Value};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;

const NAME: usize = 32;
/// Up to the defaults: name, count, flags, result type and 16 argument types.
const RECORD: usize = 56;
const MAX_ARGUMENTS: usize = 16;
/// Default of an argument that has none.
const REQUIRED: u32 = 0x8000_0000;
/// What the developers' compiler leaves in unused memory.
const JUNK: [u32; 3] = [0xcccc_cccc, 0xcdcd_cdcd, 0xffff_cccc];

#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    pub name: String,
    /// The default of each argument.
    pub arguments: Vec<Option<Value>>,
    /// Type of each argument: 3 number, 4 fraction, 5 and 6 text, 7 line.
    pub types: Vec<u8>,
    /// Whether the original waits here until the function is done.
    pub waits: bool,
}

pub type Functions = BTreeMap<u16, Function>;

/// Whether a record starts here: a name, a sane count, known types.
fn starts(data: &[u8], at: usize) -> bool {
    let Ok(record) = bytes::slice(data, at, RECORD) else {
        return false;
    };
    let length = record[..NAME].iter().position(|byte| *byte == 0);
    let name = &record[..length.unwrap_or(0)];
    let count = usize::from(record[NAME]);
    let kind = |kind: &u8| (1..16).contains(kind);
    matches!(name.first(), Some(byte) if !byte.is_ascii_digit())
        && name
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && count <= MAX_ARGUMENTS
        && matches!(bytes::u32(record, 36), Ok(3 | 4))
        && record[40..40 + count].iter().all(kind)
}

/// Reads a `.fnc` file. The records have gaps between them, so each next one is looked
/// for behind the defaults of the last.
pub fn parse(data: &[u8]) -> Result<Functions> {
    let first = bytes::u32(data, 0)?;
    let mut functions = Functions::new();
    let mut at = 4;
    ensure!(starts(data, at), "the function table has no first record");
    for id in first.. {
        let record = &data[at..];
        let count = usize::from(record[NAME]);
        let types = record[40..40 + count].to_vec();
        let after = at + RECORD;
        let next = (after..data.len()).find(|next| starts(data, *next));
        let defaults = &data[after..next.unwrap_or(data.len())];
        // Some tables may keep defaults only where the flag is set, so a short gap has none.
        let has_defaults = defaults.len() >= count * 4;
        let arguments = types.iter().enumerate().map(|(i, kind)| {
            let raw = bytes::u32(defaults, i * 4).ok().filter(|_| has_defaults)?;
            match kind {
                _ if raw == REQUIRED || JUNK.contains(&raw) => None,
                4 => Some(Value::Float(f32::from_bits(raw))),
                // A text cannot have a number as its default, but "none" can be one.
                _ => Some(Value::Int(raw as i32)),
            }
        });
        let function = Function {
            name: bytes::name(&record[..NAME]),
            arguments: arguments.collect(),
            types: types.clone(),
            waits: record[NAME + 1] & 1 != 0,
        };
        let id = u16::try_from(id)?;
        functions.insert(id, function);
        let Some(next) = next else { break };
        at = next;
    }
    Ok(functions)
}

/// Whether the engine can do what a function asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// As wa2port has it from the program of *White Album 2*, checked on its scripts.
    Known,
    /// As in an older engine of Leaf, whose function has this name.
    Older,
    /// By its name and by whether the game's table has it wait.
    Guessed,
    /// Only the name is known, or what it shows is left out. The story goes on.
    Ignored,
}

macro_rules! calls {
    ($($call:ident: $($name:literal)+ = $support:ident, $what:literal;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub enum Call { $($call),+ }

        /// Names, support and purpose of every function that is not refused.
        pub const CALLS: &[(&[&str], Call, Support, &str)] =
            &[$((&[$($name),+], Call::$call, Support::$support, $what)),+];
    };
}

calls! {
    Load: "SLoad" = Known, "goes to another script";
    Enter: "SCall" = Known, "runs another script and comes back";
    Block: "call" = Known, "runs a labelled block of the script";
    Run: "run" = Known, "marks the start of a script";
    Print: "print" "printEx" "printEx2" = Known, "text for the developers";
    Return: "ret" = Known, "leaves a script or block";
    Int: "int" = Known, "makes a whole number";
    Float: "float" = Known, "makes a fraction";
    Random: "rand" = Known, "a random number below the argument";
    Sin: "sin" = Known, "sine of degrees";
    Cos: "cos" = Known, "cosine of degrees";
    Tan: "tan" = Known, "tangent of degrees";
    Asin: "asin" = Known, "arc sine in degrees";
    Acos: "acos" = Known, "arc cosine in degrees";
    Atan: "atan" = Known, "arc tangent in degrees";
    Atan2: "atan2" = Known, "angle of a point in degrees";
    Pow: "pow" = Known, "power";
    Sqrt: "sqrt" = Known, "square root";
    Time: "time" = Known, "milliseconds";

    Message: "SetMessage" "SetMessageE" "SetMessage2" = Known, "shows a line of text";
    MessageEnd: "EndMessage" "WaitMessage2" = Known, "waits for the reader";
    Key: "K" = Older, "waits for a key";
    Demo: "SetDemoMode" = Older, "lines go on by themselves";
    Window: "W" = Older, "opens the message window, as the next line does";
    WindowOff: "WR" = Known, "closes the message window";
    Speaker: "WN" "WNS" "WN2" "WNS2" = Known, "name of the speaker";
    Novel: "NevelMode" = Known, "text over the whole screen, or in the window";
    NovelPage: "NB" "NBR" = Guessed, "starts a page of text over the whole screen";

    VoiceScene: "VI" = Known, "script number in the names of voices";
    Voice: "VV" = Known, "voice of the next line";
    VoiceOf: "VX" = Known, "voice of the next line, from another script";
    VoiceNow: "VA" = Older, "voice, on a channel next to that of the line";
    VoiceStop: "VS" = Known, "stops the voice";
    VoiceWait: "VW" = Older, "waits for the voice to end";
    VoiceVolume: "VXV" = Older, "volume of voices";

    Back: "B" "B2" = Known, "background without characters";
    BackOnly: "BC" "BC2" = Known, "background behind the characters";
    Visual: "V" "V2" = Known, "event picture";
    VisualH: "H" "H2" = Known, "event picture";
    Shake: "SetShake" "SetShake2" = Known, "shakes the screen";
    ShakeStop: "StopShake" = Known, "ends the shaking";
    StopAll: "StopSZR" = Guessed, "ends scrolling and zooming";
    ViewWait: "WSZ" = Guessed, "waits for scrolling and zooming";
    Flash: "F" = Known, "to a colour and back";
    Fade: "FB" = Known, "brightness of the picture";
    Scroll: "S" = Older, "scrolls the picture";
    Zoom: "Z" = Older, "zooms into the picture";
    Rain: "R" = Older, "rain; how the drops look is this crate's own";
    Character: "C" "CS" = Known, "shows a character and waits";
    CharacterNow: "CW" = Known, "shows a character with the next change";
    CharacterOff: "CR" = Known, "removes a character and waits";
    CharacterOffNow: "CRW" "CRW2" = Known, "removes a character with the next change";
    CharacterMove: "CM" = Ignored, "moves a character";
    TimeOfDay: "SetTimeMode" = Known, "picks the version of backgrounds and the tone of characters";
    Chroma: "SetChromaMode" = Older, "how much colour pictures keep";
    Tone: "SetEffctMode" = Known, "colour curves for pictures";
    Weather: "SetWeather" "SetWeather2" = Known, "snow, petals or sparks";
    WeatherChange: "ChangeWeather" = Older, "wind, speed and amount";
    WeatherOff: "ResetWeather" = Known, "ends the weather and waits for the last of it";
    Calendar: "Calender" = Known, "a card with the date, in an own look";

    BitmapLoad: "LoadBmp" = Known, "puts an image into a slot";
    BitmapAnimation: "LoadBmpAnime" = Older, "puts an animation into a slot and plays it";
    BitmapPlay: "SetBmpAnimePlay" = Older, "plays a sprite of an animation";
    BitmapAnimationWait: "WaitBmpAnime" = Older, "waits for an animation to end";
    BitmapAnimationFree: "ResetBmpAnime" = Older, "empties a slot";
    BitmapFree: "ReleaseBmp" = Known, "empties a slot";
    BitmapShow: "SetBmpDisp" = Older, "shows or hides a slot";
    BitmapLayer: "SetBmpLayer" = Older, "order of a slot";
    BitmapBlend: "SetBmpParam" = Older, "blending and opacity of a slot";
    BitmapLight: "SetBmpBright" = Older, "brightness of a slot";
    BitmapAlpha: "SetBmpAlpha" = Known, "opacity of a slot";
    BitmapMove: "SetBmpMove" = Known, "place of a slot";
    BitmapPart: "SetBmpPos" = Older, "place and part of a slot";
    BitmapSize: "SetBmpZoom" = Older, "place and size of a slot";
    BitmapZoom: "SetBmpZoom2" = Older, "enlarges a slot around a point";
    BitmapMirror: "SetBmpRevParam" = Older, "mirrors a slot";
    BitmapTurn: "SetBmpRoll" = Older, "turns a slot around a point";
    BitmapMovie: "SetBmpAvi" = Older, "plays a movie in a slot";
    BitmapMovieWait: "WaitBmpAvi" = Older, "waits for a movie in a slot to end";

    Music: "M" "M2" = Known, "plays music";
    MusicStop: "MS" = Known, "stops music";
    MusicPause: "MP" = Older, "holds music, or lets it go on";
    MusicVolume: "MV" = Known, "volume of music";
    MusicVolumeWait: "MW" = Older, "waits for the volume of music";
    MusicWait: "MLW" = Older, "waits for music to end";
    Sound: "SE" = Known, "plays a sound";
    SoundOn: "SEP" = Known, "plays a sound on a channel";
    SoundStop: "SES" = Known, "stops a channel";
    SoundVolume: "SEV" = Known, "volume of a channel";
    SoundWait: "SEW" = Older, "waits for a channel to end";
    SoundVolumeWait: "SEVW" = Older, "waits for a channel's volume";
    Movie: "SetMovie" = Known, "plays a movie";

    Wait: "Wait" "Wait2" = Known, "waits for sixtieths of a second";
    Frame: "runEX" = Known, "waits for the next picture";
    TimerStart: "StartTimer" = Known, "sets the timer to zero";
    TimerWait: "WaitTimer" = Known, "waits until the timer has a value";
    TimerGet: "GetTimer" = Known, "milliseconds of the timer";
    SkipGet: "GetSkip" "GetSkip2" = Known, "whether the reader is skipping";
    SkipCheck: "IfSkip" = Known, "stops skipping of unread text before a choice";
    SkipOff: "SkipOFF" "SkipOff" "StopSkip" = Known, "stops skipping";
    Click: "GetClick" = Known, "whether the reader pressed";

    Title: "GoTitle" = Known, "back to the title";
    FlagGet: "GetGameFlag" = Known, "a flag that all playthroughs share";
    FlagSet: "SetGameFlag" = Known, "sets such a flag";
    Seen: "V_Flag" = Known, "marks an event picture as seen";
    SeenH: "H_Flag" = Known, "marks an event picture as seen";
    ChoiceText: "SetSelectMess" = Known, "adds a choice";
    Choice: "SetSelect" = Known, "lets the reader choose";
    Mode: "EroMode" = Known, "a mark for some scenes, without effect here";
    Replay: "GetReplayMode" = Known, "number of the replayed scene, or 0";
    LogOut: "LogOut" = Ignored, "for the developers";
}

/// What to do for a function; nothing for an unknown one.
pub fn find(name: &str) -> Option<(Call, Support)> {
    let named = |entry: &&(&[&str], Call, Support, &str)| entry.0.contains(&name);
    let (_, call, support, _) = CALLS.iter().find(named)?;
    Some((*call, *support))
}
