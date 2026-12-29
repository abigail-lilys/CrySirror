// SPDX-License-Identifier: MPL-2.0
//! The functions that scripts of the older generation call. Their numbers and arguments
//! are part of the format, so all of them are here, in their order.

use super::program::FIRST_FUNCTION;
pub use crate::functions::Support;

/// How an argument is written in the bytecode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A register, a value or a calculation. Scripts leave one out as -1.
    Number,
    Text,
    LongText,
    /// The register for a result.
    Result,
    /// A byte that says how a text ends.
    Flag,
    /// The number of a text in its script, for what was read; or of a voice.
    Count,
}

pub struct Function {
    pub name: &'static str,
    pub call: Call,
    pub kinds: Vec<Kind>,
    /// Whether the rest waits for the next frame.
    pub yields: bool,
    pub support: Support,
    pub meaning: &'static str,
}

/// A digit repeats the kind before it: `N7` is seven numbers. A point at the end lets a
/// frame pass.
fn kinds(signature: &str) -> Vec<Kind> {
    let mut out: Vec<Kind> = Vec::new();
    let mut count = 0;
    for letter in signature.chars().chain([' ']) {
        if let Some(digit) = letter.to_digit(10) {
            count = count * 10 + digit as usize;
            continue;
        }
        if let (1.., Some(last)) = (count, out.last().copied()) {
            out.extend(std::iter::repeat_n(last, count - 1));
        }
        count = 0;
        out.extend(match letter {
            'N' => Some(Kind::Number),
            'S' => Some(Kind::Text),
            'T' => Some(Kind::LongText),
            'R' => Some(Kind::Result),
            '+' => Some(Kind::Flag),
            '#' => Some(Kind::Count),
            _ => None,
        });
    }
    out
}

macro_rules! functions {
    ($($call:ident $signature:literal $support:ident $meaning:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Call { $($call,)* }

        /// All functions; the first has the number [`FIRST_FUNCTION`].
        pub fn all() -> &'static [Function] {
            static ALL: std::sync::OnceLock<Vec<Function>> = std::sync::OnceLock::new();
            ALL.get_or_init(|| vec![$(Function {
                name: stringify!($call),
                call: Call::$call,
                kinds: kinds($signature),
                yields: $signature.ends_with('.'),
                support: Support::$support,
                meaning: $meaning,
            },)*])
        }
    };
}

pub fn by_number(number: u16) -> Option<&'static Function> {
    let index = number.checked_sub(FIRST_FUNCTION)?;
    all().get(usize::from(index))
}

functions! {
    B "N7." Known "shows a background: change, number, version, time, place, softness of the edge";
    BT "N7." Known "the same without a frame before it";
    BC "N7." Known "a background behind the characters that are there";
    BCT "N7." Known "the same without a frame before it";
    BD "" Known "takes the background away at once";
    BR "N4." Known "a background without characters, at the usual speed";
    BF "N5." Known "a background behind the characters, with a time";
    V "N8." Known "shows an event picture";
    H "N8." Known "shows a picture of the other set of event pictures";
    S "N4." Known "moves over the picture: place, time, ease";
    Z "N6." Known "moves and zooms to a part of the picture";
    FI "." Known "fades in from a colour";
    FIF "N." Known "the same with a time";
    FO "." Known "fades out to black";
    FOF "N." Known "the same with a time";
    FB "N4." Known "fades to a colour";
    PFI "N6." Known "opens from black by a pattern";
    PFO "N6." Known "closes to black by a pattern";
    PWI "N6." Known "opens from white by a pattern";
    PWO "N6." Known "closes to white by a pattern";
    Q "N4." Known "shakes the picture, the text or both";
    F "N5." Known "flashes in a colour";
    C "N8." Known "shows a character: who, pose, place, way in, layer, brightness, opacity, time";
    CR "N3." Known "takes a character away";
    CP "N3." Known "changes a character's pose";
    CL "N3." Known "moves a character to another place";
    CY "N2." Known "puts a character on another layer";
    CB "N3." Known "changes a character's brightness";
    CA "N3." Known "changes a character's opacity";
    CW "N6" Known "a character that comes with the next background";
    CRW "N2" Known "a character that leaves with the next background";
    W "N." Known "nothing; an older window";
    WR "N." Known "nothing; an older window";
    KW "N" Known "how long a line stays when it goes on by itself";
    K "." Known "waits for the reader";
    M "N4" Known "plays music: piece, fade, whether it repeats, volume";
    MS "N" Known "stops the music";
    MP "N" Older "holds the music, or lets it go on";
    MV "N2" Known "changes the volume of the music";
    MW "." Known "waits until the volume of the music has changed";
    SE "N2" Known "plays a sound";
    SEP "N5" Known "plays a sound in a channel";
    SES "N2" Known "stops a channel";
    SEW "N." Known "waits for a channel to end";
    SEV "N3" Known "changes the volume of a channel";
    SEVW "N." Known "waits until the volume of a channel has changed";
    SetVolumeVoiceChar "N2" Known "the volume of a character's voice";
    SetVolumeVoiceScript "N" Known "the volume of all voices";
    SV "N3#N" Known "a voice by the names of another game";
    SVEX "N6" Known "the same with all parts of the name";
    VV "N3#N" Known "a voice: who, volume, whether it repeats, line, channel";
    VA "N3#N" Known "the same";
    VB "N3#N" Known "the same";
    VC "N3#N" Known "the same, silent when the player has another name and no recording fits";
    VX "N6" Known "a voice of another scenario";
    VW "N." Known "waits for a voice";
    VS "N2" Known "stops a voice";
    VI "#N2" Known "the scenario that the next voices belong to";
    R "N3." Known "rain, which this engine has never drawn";
    RC "N3." Known "changes wind, speed and amount of what falls";
    RR "." Known "ends what falls and waits for that";
    LF "N3" Known "the sun in the lens: side, direction, time";
    WE "N3." Known "bends the background in waves: strength, time, 0 up and down or 1 like water";
    WER "" Known "ends the waves";
    SetFlag "N2" Known "sets a flag of the story; 50 to 99 are kept for all stories";
    GetFlag "NR" Known "reads one";
    SetGameFlag "N2" Known "sets a flag that all stories share";
    GetGameFlag "NR" Known "reads one";
    LoadScript "S." Known "goes on in another script";
    GameEnd "N." Known "ends the story and shows the title";
    CallFunc "N15" Ignored "calls into the program, which has nothing there";
    ViewClock "N3." Known "turns the clock to a time of the day";
    SetWeatherMode "N" Known "rainy versions of the backgrounds";
    SetTimeMode "N2" Known "time of day and an effect on all colours";
    SetTimeBack "N2" Known "the same for backgrounds alone";
    SetTimeChar "N2" Known "the same for characters alone";
    SetMatrix "N" Ignored "a look for tests";
    ShowChipBack "N2." Known "shows a picture out of parts: change, time";
    PoseChipBack "" Known "holds it and hides it";
    PlayChipBack "" Known "lets it go on";
    SetChipBack "N5" Known "begins a picture out of parts: its number, and the place and size of the view";
    SetChipParts "N13" Known "puts a part there: number, place, size, distance and count of copies, depth, transparency, layer, blending";
    SetChipScroll "N4" Known "moves the view: place, time, ease";
    SetChipScroll2 "N4" Known "moves it by a distance";
    SetChipScrollSpeed "N3" Known "keeps it moving: speed, time to get there";
    WaitChipScroll "." Known "waits until the view stands still";
    WaitChipScrollSpeed "." Known "waits until it has its speed";
    SetChipCharCash "N2" Known "reads a figure ahead; here files are read when they are needed";
    ResetChipCharCash "" Known "forgets those";
    SetChipChar "N6" Known "puts a figure there: who, pose, place, rounds of the animation, layer";
    SetChipCharAni "N3" Known "changes its pose";
    ResetChipChar "N" Known "takes it away";
    SetChipCharParam "N3" Older "how it blends; what bends or cuts it up is drawn plain";
    SetChipCharBright "N4" Known "its brightness";
    SetChipCharMove "N4" Known "moves it: place, time";
    SetChipCharMove2 "N4" Known "moves it by a distance";
    SetChipCharMoveSpeed "N4" Known "keeps it moving: speed, time to get there";
    GetChipCharMove "NRR" Known "where it is";
    GetChipCharMoveSpeed "NRR" Known "how fast it is";
    CopyChipCharPos "N2" Known "puts one figure where another is";
    SetChipCharRev "N2" Known "mirrors it";
    ThroughChipCharAni "N" Known "leaves the stretch of the animation that repeats";
    WaitChipCharRepeat "N2." Known "waits for the end of such a stretch";
    WaitChipCharAni "N2." Older "waits for the animation; the source never stops waiting";
    WaitChipCharAniLoop "N2." Older "the same after one more round";
    WaitChipCharMove "N." Known "waits until it stands still";
    GetBack "." Older "keeps the whole screen as the background; the parts stay parts here";
    SetBack "N2." Known "shows a background by its whole number";
    SetBack2 "N7." Known "the same with a place and a time";
    SetCg "N2." Known "shows an event picture by its whole number";
    SetCg2 "N4." Known "the same with a place";
    SetBackPos "N2" Known "the part of the picture that shows";
    SetBackPosZ "N4" Known "the same with a size";
    SetBackScroll "N4." Known "moves over the picture";
    SetBackScrollZ "N6." Known "moves and zooms";
    SetBackCScope "N" Known "nothing; a wide frame that the source no longer has";
    WaitBackCScope "." Known "nothing";
    LockBackCScope "N" Known "nothing";
    SetBackFadeIn "N2." Known "fades in";
    SetBackFadeOut "N2." Known "fades out";
    SetBackFadeRGB "N5." Known "fades to a colour";
    SetShake "N5." Known "shakes, with a speed";
    StopShake "." Known "ends shaking";
    SetFlash "N5." Known "flashes";
    SetChar "N8" Known "shows a character without waiting";
    ResetChar "N3" Known "takes a character away without waiting";
    SetCharPose "N2" Known "changes a pose without waiting";
    SetCharLocate "N2" Known "moves a character without waiting";
    SetCharLayer "N2" Known "puts a character on another layer";
    WaitChar "N." Known "waits for a character";
    SetBlock "N" Known "marks a part of the script as read";
    SetWindow "N." Known "nothing; an older window";
    ResetWindow "N." Known "nothing; an older window";
    SetMessage "NS#." Known "a line of text";
    SetMessage2 "T+#." Known "a page of text: text, how it ends, its number";
    SetMessageEx "N2SN#." Known "a line of text at a place";
    SetChipMessage "S#" Known "a line of text without waiting";
    AddMessage "NS." Known "goes on with the text";
    AddMessage2 "T+." Known "goes on with the page of text";
    SetMessageWait "N." Known "how long a line stays when it goes on by itself";
    ResetMessage "." Known "takes the text away";
    WaitKey "." Known "waits for the reader";
    SetSelectMes "SN3" Known "a choice: text, two numbers that nothing uses, delay";
    SetSelectMesEx "S2N2" Known "a choice that goes on in another script";
    SetSelect "R." Known "lets the reader choose";
    SetSelectEx "." Known "lets the reader choose the next script";
    PlayBgm "N2" Known "plays music";
    PlayBgmEx "N5" Known "plays music in one of three streams";
    StopBgm "N" Known "stops the music";
    StopBgmEx "N2" Known "stops a stream";
    SetVolumeBgm "N2" Known "changes the volume of the music";
    SetVolumeBgmEx "N3" Known "changes the volume of a stream";
    PlaySe "N" Known "plays a sound";
    PlaySeEx "N5" Known "plays a sound in a channel";
    StopSeEx "N2" Known "stops a channel";
    SetVolumeSe "N3" Known "changes the volume of a channel";
    SetWeather "N4" Known "0 rain, 1 petals: kind, wind, speed, amount";
    ChangeWeather "N3" Known "changes wind, speed and amount";
    ResetWeather "." Known "ends what falls and waits for that";
    SetLensFrea "N3" Known "the sun in the lens";
    SetWavEffect "N3." Known "bends the background in waves, with numbers of the engine's own";
    ResetWavEffect "" Known "ends the waves";
    SetWarp "N8." Older "a lens on the background: kind, level, time, times, direction, place, traces, which are not drawn";
    ResetWarp "N." Known "ends the lens after so many times";
    WaitFrame "N." Known "waits so many frames";
    SetBmp "N2SN2SN2S" Known "an image in a slot: slot, depth, name, layer, transparency, curves, colour, brightness, archive";
    SetBmpEx "N2SN3S" Known "the same in the colours of the background or of characters";
    SetBmp4Bmp "N4" Known "nothing; the source leaves it empty";
    SetBmpPrim "N4" Ignored "a plain area in a slot, which the source sets up wrongly";
    ResetBmp "N" Known "empties a slot";
    ResetBmpAll "" Known "empties all slots";
    SetBmpAnime "NSN3" Known "a film of the engine's own format in a slot: slot, name, layer, transparency, rounds";
    ResetBmpAnime "N" Known "empties a slot";
    WaitBmpAnime "N." Known "waits for that film";
    SetTitle "." Known "shows the title";
    SetEnding "N2." Known "plays the movie of an ending";
    SetOpening "." Known "plays the opening movie";
    SetAvi "N4S" Known "a movie in a slot: movie, slot, size, name";
    ResetAvi "" Known "ends the movie in a slot";
    WaitAvi "." Known "waits for the movie in a slot";
    SetAviFull "" Known "nothing; the source leaves it empty";
    WaitAviFull "." Known "nothing";
    SetBmpDisp "N2" Known "shows or hides a slot";
    SetBmpLayer "N2" Known "the layer of a slot";
    SetBmpParam "N3" Older "how a slot blends; what bends or cuts it up is drawn plain";
    SetBmpRevParam "N2" Known "mirrors a slot";
    SetBmpBright "N4" Known "brightness of a slot";
    SetBmpMove "N3" Known "moves a slot";
    SetBmpPos "N7" Known "part and place of a slot";
    SetBmpZoom "N5" Known "place and size of a slot";
    SetBmpZoom2 "N4" Known "zooms a slot around a point";
    SetDemoFlag "N2" Known "goes on by itself";
    SetSceneNo "N" Known "nothing; the source leaves it empty";
    SetEndingNo "N" Known "nothing; the source leaves it empty";
    SetReplayNo "N" Known "a scene can be seen again from the title";
    SetSoundEvent "N7" Known "sounds for an event in the animation of a figure: who, event, up to four sounds, by chance";
    SetSoundEventVolume "N4" Known "how loud they are";
    SetPotaPota "N3." Older "red drops on the picture, of an older game: size, amount, time";
    GetTime "R" Known "milliseconds";
    WaitTime "N." Known "waits until such a time";
    SetTextFormat "N11" Known "size, place, spacing and pace of free text";
    SetTextSync "N2" Known "puts free text below another";
    SetText "NS." Known "free text";
    SetTextEx "S." Known "free text below the last";
    ResetText "N" Known "takes free text away";
    WaitText "N." Known "waits for free text";
    ResetTextAll "" Known "takes all free text away";
    SetDemoFadeFlag "N" Known "nothing; the source leaves it empty";
    Mov2 "RN" Known "a register gets a number";
    Sin "RN2" Known "sine of tenths of a degree, times 4096";
    Cos "RN2" Known "cosine of that";
    Abs "RN" Known "a number without its sign";
    SetCutCut "N" Ignored "a look for tests";
    SetNoise "N3." Known "noise over the picture: on, strength, time";
    T "N2" Known "time of day and an effect on all colours";
    SetUsoErr "" Ignored "a false message of Windows, as a joke";
    LoadScriptNum "N." Known "goes on in a script by its number";
    SetRipple "N3" Known "a ring on water, which the source counts but never draws";
    SetRippleSet "N3" Known "many of them";
    WaitRipple "." Known "waits until they are gone";
    SetRippleLost "." Older "the background sinks under falling drops; where they fall is chance";
    MLW "." Known "waits for the music to end";
    VT "N8." Known "an event picture without a frame before it";
    HT "N8." Known "a picture of the other set without a frame before it";
    SetMapEvent "N3S" Known "someone to meet on the map: who, where, clothes, script";
    VIB "N3" Known "nothing; a game pad";
    ViewCalender "N2." Known "shows the calendar page of a day";
    SetSakura "N3" Known "petals: amount, whether to begin at once, whether to go on";
    StopSakura "." Known "ends the petals";
    SkipDate "N2" Known "the day that comes after this one";
    SetMovie "N." Known "plays a movie: 0 opening, 1 ending, 2 trailer, 3 the maker's";
    DebugBox "NS" Known "nothing; a message for the makers";
    VHFlag "N2" Known "marks an event picture as seen";
    GetSystemTime "R4" Older "hour, day, month and year, without the time zone";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_are_read() {
        use Kind::*;
        assert_eq!(all().len(), 234);
        assert_eq!(kinds("N2SN#."), [Number, Number, Text, Number, Count]);
        assert_eq!(kinds("T+#"), [LongText, Flag, Count]);
        assert_eq!(kinds("R4"), [Result; 4]);
        assert!(kinds(".").is_empty());
        assert_eq!(by_number(297).unwrap().call, Call::GetSystemTime);
        assert_eq!(by_number(198).unwrap().call, Call::SetMessage2);
        assert!(by_number(298).is_none());
        assert!(by_number(63).is_none());
    }
}
