// SPDX-License-Identifier: MPL-2.0
//! The `BaseEventCommand` classes and their enter/move cycle.
//!
//! An event command is a JavaScript object, not an opcode: the data record
//! names a command class and the class decides what the command does. This copy
//! ships 32 classes, each declared as
//! `var XEventCommand = defineObject(BaseEventCommand, {…})` in its own unit of
//! the `eventcommand\` group, and each overrides both cycle methods:
//!
//! ```text
//! enterEventCommandCycle() -> EnterResult.OK | EnterResult.NOTENTER
//! moveEventCommandCycle()  -> MoveResult.SELECT | CANCEL | CONTINUE | END
//! ```
//!
//! The vocabulary is retail, from `constants\constants-enumeratedtype.js`:
//! `EnterResult = { OK: true, NOTENTER: false }` and
//! `MoveResult = { SELECT: 0, CANCEL: 1, CONTINUE: 200, END: 800 }`. The base
//! class in `base\base-objects.js` enters `NOTENTER` and moves `END`, so a
//! command that is not entered ends at once.
//!
//! [`Cycle`] is that contract: enter once, then move while the command answers
//! `CONTINUE`, and stop on any other boundary. It runs no script and holds no
//! state of its own, so a caller drives it against whatever host evaluates the
//! class body and decides the step budget.
//!
//! # Where the parameters come from
//!
//! The class body reads its parameters from the event-command data object the
//! engine publishes at `root.getEventCommandObject()`, which is the record the
//! event list points at. `eventcommand\eventcommand-choiceshow.js` shows the
//! shape: `_prepareEventCommandMemberData` takes `root.getEventCommandObject()`
//! and pulls `isTwoLines()`, `getMessage(i)`, `getIconResourceHandle(i)` and
//! `getSelfSwitchId(i)` off it. The adapter supplies that object; the members it
//! would need are among the `Open` rows of [`crate::host_api`]
//! ([`GAP_EVENT_PARAMS`]).
//!
//! # The data records behind a command (06.7)
//!
//! The command's parameters are a record of the `data.dts` data section, which
//! [`crate::archive::sdts::read_data_section`] decrypts. The section starts with
//! the 16 bytes the native hand-off copies to `[0x503270]`, then one `u32` whose
//! meaning is open (`0xFF` there selects one more skipped word), and from there
//! the per-class loaders run ([`DataSection`]).
//!
//! One class list is `u32 count` followed by `count × { u32 index, <fields> }`:
//! `loadDataList` at `0x48F120` reads the count, reads one `u32` into the
//! object's `+8`, and calls the class's own `load`, so the index precedes the
//! fields. A text field is a `u32` byte length and that many UTF-16LE bytes
//! (`0x48EFD0`). [`COMMAND_CLASSES`] states the field order of the five command
//! classes whose `load` was read; an id the factory builds without a read `load`
//! fails by name, as does an id the factory does not build at all (`no command
//! %d`, `0x4E0D44`).
//!
//! [`Machine`] then walks a decoded list the way the engine does: one cycle call
//! per frame, the next command after a boundary, and the end of the list when no
//! command is left.
//!
//! # The container that orders the records (06.9)
//!
//! An event page is data class 501 (`0x1F5`): its `load` at `0x48A760` reads one
//! condition flag and then `loadDataList(0x1F6)` into `+0xC`. A command record is
//! data class 502 (`0x1F6`): its `load` at `0x4856D0` reads the command type at
//! `+0xC` and hands the record to the factory at `0x4857E0`, so **each record
//! names its own class**. A page record is the list index, the condition flag and
//! then the command list; an event record embeds the page list at `+0x4C` and
//! carries its own name in the tail. [`decode_page_list`] and
//! [`decode_tagged_command_list`] read that grammar, and [`locate_page_list`]
//! accepts the first structurally complete page list of a section because the
//! fixed sequence of data-class lists before it (`0x45CE5A` onward) is not
//! decoded yet.
//!
//! [`CommandObject`] is what `root.getEventCommandObject()` answers while a
//! record runs: the wrapper's accessors read the command object the record's
//! `load` filled. Only the `MessageShow` wrapper (`0x4E012C`) was read in 06.9;
//! an accessor whose value source is unestablished is [`AccessorAnswer::Refused`]
//! and fails by name.

use anyhow::{Context, Result, bail};

/// Gap: the command classes whose record layout or cycle class is unread —
/// the ids the factory builds without a read `load`, and the one class whose
/// `load` was read only as a prefix.
pub const GAP_EVENT_PARAMS: &str = "event params";

/// Command type of `MessageShow`, the factory's zero case (`load` `0x486A60`).
///
/// The native event draw layer passes this type as its command wherever it
/// asks for the message window (`0x404E3D..0x404E4A` pushes `0`), and the
/// `MessageShow` wrapper (`0x4E012C`) is the one this port read.
pub const MESSAGE_SHOW: u32 = 0;

/// `MoveResult.SELECT`: the command's selection resolved.
pub const MOVE_SELECT: i32 = 0;
/// `MoveResult.CANCEL`: the command was cancelled.
pub const MOVE_CANCEL: i32 = 1;
/// `MoveResult.CONTINUE`: the command wants another move call.
pub const MOVE_CONTINUE: i32 = 200;
/// `MoveResult.END`: the command is finished.
pub const MOVE_END: i32 = 800;

/// One event-command class of this copy.
#[derive(Debug, Clone, Copy)]
pub struct EventCommand {
    /// Global the unit defines, e.g. `ChoiceShowEventCommand`.
    pub class: &'static str,
    /// Unit that declares it, in the store's backslash path form.
    pub unit: &'static str,
    /// `MoveResult` values the unit names. A class that computes its answer
    /// through helper methods names the codes those helpers return, so this is
    /// the set the class can produce and not a proof of every path.
    pub move_codes: &'static [i32],
}

/// The 32 `BaseEventCommand` classes this copy ships.
pub const EVENT_COMMANDS: &[EventCommand] = &[
    EventCommand {
        class: "BackgroundChangeEventCommand",
        unit: "eventcommand\\eventcommand-backgroundchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "BonusChangeEventCommand",
        unit: "eventcommand\\eventcommand-bonuschange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ChapterShowEventCommand",
        unit: "eventcommand\\eventcommand-chaptershow.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ChoiceShowEventCommand",
        unit: "eventcommand\\eventcommand-choiceshow.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ClassChangeEventCommand",
        unit: "eventcommand\\eventcommand-classchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "DamageHitEventCommand",
        unit: "eventcommand\\eventcommand-damagehit.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "DurabilityChangeEventCommand",
        unit: "eventcommand\\eventcommand-durabilitychange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ExperiencePlusEventCommand",
        unit: "eventcommand\\eventcommand-experienceplus.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ForceBattleEventCommand",
        unit: "eventcommand\\eventcommand-forcebattle.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "GoldChangeEventCommand",
        unit: "eventcommand\\eventcommand-goldchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "HpRecoveryEventCommand",
        unit: "eventcommand\\eventcommand-hprecovery.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "InfoWindowEventCommand",
        unit: "eventcommand\\eventcommand-infowindow.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ItemChangeEventCommand",
        unit: "eventcommand\\eventcommand-itemchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ItemUseEventCommand",
        unit: "eventcommand\\eventcommand-itemuse.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "LocationFocusEventCommand",
        unit: "eventcommand\\eventcommand-locationfocus.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MapPosChooseEventCommand",
        unit: "eventcommand\\eventcommand-mapposchoose.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MapPosOperationEventCommand",
        unit: "eventcommand\\eventcommand-mapposoperation.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MessageScrollEventCommand",
        unit: "eventcommand\\eventcommand-messagescroll.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MessageShowEventCommand",
        unit: "eventcommand\\eventcommand-messageshow.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MessageTeropEventCommand",
        unit: "eventcommand\\eventcommand-messageterop.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MessageTitleEventCommand",
        unit: "eventcommand\\eventcommand-messagetitle.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ParameterChangeEventCommand",
        unit: "eventcommand\\eventcommand-parameterchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "SaveCallEventCommand",
        unit: "eventcommand\\eventcommand-savecall.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ScriptExecuteEventCommand",
        unit: "eventcommand\\eventcommand-scriptexecute.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "SkillChangeEventCommand",
        unit: "eventcommand\\eventcommand-skillchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "StillMessageEventCommand",
        unit: "eventcommand\\eventcommand-stillmessage.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "TrophyChangeEventCommand",
        unit: "eventcommand\\eventcommand-trophychange.js",
        move_codes: &[800],
    },
    EventCommand {
        class: "UnitAllCommandEventCommand",
        unit: "eventcommand\\eventcommand-unitallcommand.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "UnitFusionEventCommand",
        unit: "eventcommand\\eventcommand-unitfusion.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "UnitMetamorphozeEventCommand",
        unit: "eventcommand\\eventcommand-unitmetamorphoze.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "UnitSlideEventCommand",
        unit: "eventcommand\\eventcommand-unitslide.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "UnitStateAdditionEventCommand",
        unit: "eventcommand\\eventcommand-unitstateaddition.js",
        move_codes: &[200, 800],
    },
];

/// Look a command class up by the global a record names.
pub fn command(class: &str) -> Option<&'static EventCommand> {
    EVENT_COMMANDS.iter().find(|command| command.class == class)
}

/// Which cycle method runs next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// `enterEventCommandCycle`.
    Enter,
    /// `moveEventCommandCycle`.
    Move,
    /// The command finished; no further call.
    Done,
}

impl Phase {
    /// The global method this phase calls, or `None` when the cycle is done.
    pub fn method(self) -> Option<&'static str> {
        match self {
            Phase::Enter => Some("enterEventCommandCycle"),
            Phase::Move => Some("moveEventCommandCycle"),
            Phase::Done => None,
        }
    }
}

/// The enter/move cycle of one command instance.
///
/// One instance per command occurrence: the class bodies keep the instance
/// state (`this._scrollbar`, `this._messageArray`, …), so a cycle is bound to
/// one object and is not reusable across occurrences.
#[derive(Debug, Clone)]
pub struct Cycle {
    command: &'static EventCommand,
    phase: Phase,
    moves: u32,
}

impl Cycle {
    /// Start the cycle for `class`.
    ///
    /// Fails by name for a class this copy does not ship.
    pub fn start(class: &str) -> Result<Cycle> {
        let Some(command) = command(class) else {
            bail!(
                "srpgstudio event: class \"{class}\" is not one of the {} event commands \
                 this copy ships (a record naming it would be a missing class, which the \
                 engine reports as `no command %d`)",
                EVENT_COMMANDS.len()
            );
        };
        Ok(Cycle {
            command,
            phase: Phase::Enter,
            moves: 0,
        })
    }

    /// The phase to run now, and its method name.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Move calls taken so far, so a caller can charge them to its budget.
    pub fn moves(&self) -> u32 {
        self.moves
    }

    /// Apply the value `enterEventCommandCycle` returned.
    ///
    /// `NOTENTER` (false) ends the command without a move; `OK` (true) lets it
    /// move. Fails by name when the cycle is not entering.
    pub fn entered(&mut self, entered: bool) -> Result<()> {
        if self.phase != Phase::Enter {
            bail!(
                "srpgstudio event: {} answered enterEventCommandCycle while the cycle is \
                 in {:?}",
                self.command.class,
                self.phase
            );
        }
        self.phase = if entered { Phase::Move } else { Phase::Done };
        Ok(())
    }

    /// Apply the value `moveEventCommandCycle` returned.
    ///
    /// `CONTINUE` asks for another move; `SELECT`, `CANCEL` and `END` finish the
    /// command. Any other value fails by name, including a value `undefined` in
    /// the script: the engine's own vocabulary has no such boundary.
    pub fn moved(&mut self, code: i32) -> Result<()> {
        if self.phase != Phase::Move {
            bail!(
                "srpgstudio event: {} answered moveEventCommandCycle while the cycle is \
                 in {:?}",
                self.command.class,
                self.phase
            );
        }
        match code {
            MOVE_CONTINUE => {
                self.moves += 1;
                Ok(())
            }
            MOVE_SELECT | MOVE_CANCEL | MOVE_END => {
                self.phase = Phase::Done;
                Ok(())
            }
            other => bail!(
                "srpgstudio event: {} answered moveEventCommandCycle with {other}, which is \
                 not a MoveResult value ({MOVE_SELECT} select, {MOVE_CANCEL} cancel, \
                 {MOVE_CONTINUE} continue, {MOVE_END} end)",
                self.command.class
            ),
        }
    }
}

/// Upper bound on a declared record count, so a corrupt list fails by name
/// instead of trying to allocate it.
const MAX_RECORDS: u32 = 1 << 20;
/// Upper bound on one text field, matching the widest text the store carries.
const MAX_TEXT_BYTES: u32 = 1 << 20;

/// Tag at which the version-gated fields appear: `[0x503268] >= 0x40F`, where
/// `[0x503268]` is the container tag of header `0x08` (`0x524` in this copy).
pub const VERSION_GATED_TAG: u32 = 0x40F;

/// One field of a command record, in the order the class's `load` reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// One little-endian `u32`.
    Word,
    /// One `u32` read only when the container tag reaches [`VERSION_GATED_TAG`].
    GatedWord,
    /// `u32` byte length, then that many UTF-16LE bytes (`0x48EFD0`).
    Text,
    /// A fixed run of bytes the class copies without interpreting (`movups`
    /// blocks, `take` runs in [`crate::map_list::command_extent`]).
    Bytes(u32),
    /// The same run under the container-tag gate.
    GatedBytes(u32),
    /// `u32 count`, then `count` elements of the given field list; this is
    /// `loadDataList` at `0x48F120` with a fixed element class.
    List(&'static [Field]),
    /// The same list under the container-tag gate.
    GatedList(&'static [Field]),
    /// `u32 count`, then `count` elements of a fixed byte size (`0x488ED0`'s
    /// `0x10`-byte map-chip records).
    CountedBytes(u32),
    /// The `0x47C2F0` block `ScriptExecute` carries after its two texts.
    ScriptBlock,
    /// One `u32`, read only when the record's first word has a non-zero high
    /// half (`0x488870`'s `+0xD0` word).
    WordIfFirstHighHalf,
    /// One `u32` when the record's first word has a zero high half, followed by
    /// an eleven-word block when that word is zero (`0x483B50`).
    FlagBlock,
}

/// The element layout of the `0xD5` choice record: the text `+0xC`, the
/// self-switch id `+0x10`, the icon pair `+0x18`/`+0x1C`, and the condition
/// gate `+0x20` (`0x47D850`; the accessors read those cells at
/// `0x42A7D0..0x42A940`).
const CHOICE_ITEM: &[Field] = &[
    Field::Text,
    Field::Word,
    Field::Word,
    Field::Word,
    Field::GatedWord,
];

/// One two-word list element: `0x1F7`-family classes and `0x1FD` (`0x47D3C0`).
const TWO_WORDS: &[Field] = &[Field::Word, Field::Word];
/// The one-word `0x9C6`/`0x1FB` element (`0x47DDF0`).
const ONE_WORD: &[Field] = &[Field::Word];

/// One command class whose record layout was read out of its `load`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandClass {
    /// Command type the factory at `0x4857E0` keys this class by.
    pub id: u32,
    /// Class name: the `MessageScroll` of `MessageScrollEventCommand`.
    pub class: &'static str,
    /// Virtual address of this class's `load`.
    pub load: u32,
    /// Fields in read order; the `u32 index` of `loadDataList` precedes them.
    pub fields: &'static [Field],
    /// The store class that implements this command's cycle. `None` means the 32
    /// classes this copy ships carry no class of this command's name; the native
    /// side is then either [`CommandClass::native`] or still unread.
    pub cycle: Option<&'static str>,
    /// The cycle of a command whose script container is `null` in
    /// `EventCommandManager._getEventCommandContainer`, measured in the native
    /// event driver. `None` when the class is a script class or its native
    /// cycle is not read.
    pub native: Option<NativeCycle>,
    /// Set when only a prefix of the `load` was read: a record of this class then
    /// fails by name instead of being decoded half-way.
    pub unread: Option<&'static str>,
}

/// The EXE-side cycle of a command the store ships no class for.
///
/// `EventCommandManager._getEventCommandContainer` maps these types to `null`
/// — "the event is not supported at the script level in a current version. The
/// implementation of the event is done at the EXE side" — so their enter/move
/// runs in `game.exe`, not in the `eventcommand\*.js` classes. The event
/// driver's enter pass (`0x40EF46..0x40F394`) dispatches them through the jump
/// tables at `0x410C64`/`0x410C84` and `0x410D54`/`0x410DAC`; this port mirrors
/// the effect each reachable class has on the session it can carry, and records
/// the classes whose arms were not read as a named [`NativeEffect::Command`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeCycle {
    /// `EventCommandType.VICTORYMAP` (`1401`, `0x579`), the class of `load`
    /// `0x486B80` (three words at `+0xC`/`+0x10`/`+0x14`).
    ///
    /// The driver's enter arm (`0x40F19D..0x40F2B6`) stores the three words into
    /// the session cells `+0x56FA4`/`+0x56FA8`/`+0x56FAC`, resets the event
    /// message/scene state (`0x412600`), clears the map-object list's `+0xDC`
    /// cells, sets `+0x4F1E0 = 0` and `+0x2B8 = 1`, and continues to the next
    /// command in the same pass — the command takes no per-frame move and its
    /// enter does not set the event's `PENDING` exit code (`0x411130` does not
    /// list `0x579`), so `EventCommandManager.returnEnterCode` answers
    /// `NOTENTER` after it.
    VictoryMap,
    /// `MessageErase` (`1`, `load` `0x486B80`): the message window's erase call
    /// (`EventCommandManager.eraseMessage`, driven by the driver's enter pass).
    EraseMessage,
    /// `ScreenScroll`/`ScreenEffect`/`ScreenStateChange`/`ScreenShake`
    /// (`200`..`202`, `204`): the screen-effect state the driver writes.
    Screen,
    /// `MusicPlay`/`MusicStop`/`SoundPlay`/`SoundStop`/`VideoPlay`
    /// (`300`..`304`): the media manager calls (`MediaCall`).
    Audio,
    /// `GraphicsShow`/`GraphicsHide`/`AnimationPlay`/`AnimationStop`/
    /// `MoveObjectShow`/`MoveObjectHide` (`400`..`405`): the map-layer object
    /// state.
    Graphics,
    /// `SceneChange` (`500`): the scene type the driver enters.
    Scene,
    /// `WaitAction` (`502`): the frame count the driver waits.
    Wait,
    /// `SwitchAction` (`503`): the switch cells the driver writes.
    Switch,
    /// `VariableAction` (`504`): the variable cells the driver writes.
    Variable,
    /// `EventSkip` (`505`): the skip mode the driver sets.
    EventSkip,
    /// Every other EXE-side class whose arm the port did not read: the record's
    /// words are decoded and reported, and the driver continues in the same
    /// pass, as the native enter pass does for a command with no per-frame
    /// move.
    Command,
}

/// What one native command did when it ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeEffect {
    /// [`NativeCycle::VictoryMap`]: the three cells the command's record wrote.
    VictoryMap {
        /// The next map id (`+0x56FA4`).
        next_map_id: u32,
        /// The rest-save type (`+0x56FA8`).
        rest_save_type: u32,
        /// The map-victory display flag (`+0x56FAC`).
        map_victory_displayable: u32,
    },
    /// [`NativeCycle::EraseMessage`]: the message window clears.
    EraseMessage,
    /// A screen-effect command and the cells its record carries.
    Screen {
        class: &'static str,
        words: Vec<u32>,
    },
    /// A media-manager command.
    Sound(SoundEffect),
    /// A map-layer graphics command and the cells its record carries.
    Graphics {
        class: &'static str,
        words: Vec<u32>,
    },
    /// [`NativeCycle::Scene`]: the scene type to enter.
    Scene { scene: u32 },
    /// [`NativeCycle::Wait`]: the frames to wait.
    Wait { frames: u32 },
    /// A switch write, with the record's cells.
    Switch { words: Vec<u32> },
    /// A variable write, with the record's cells.
    Variable { words: Vec<u32> },
    /// [`NativeCycle::EventSkip`]: the skip word the record carries.
    EventSkip { word: u32 },
    /// A native command whose arm the port carries as decoded cells only.
    Command {
        class: &'static str,
        words: Vec<u32>,
    },
}

/// The media manager call one native audio command performs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundEffect {
    /// `MusicPlay` (`300`): first, reference and play type, the three words its
    /// `load` (`0x4871F0`) reads into `+0x10`, `+0x14`, `+0x18`.
    MusicPlay {
        first: u32,
        reference: u32,
        play_type: i32,
    },
    /// `MusicStop` (`301`): stop type and speed (`+0xC`, `+0x10`).
    MusicStop { stop_type: i32, speed: i32 },
    /// `SoundPlay` (`302`): slot, first and reference. The load (`0x487230`)
    /// reads the slot word into `+0x18` first, then the `(first, reference)`
    /// pair into `+0x10`/`+0x14`, then the volume word into `+0x1C`.
    SoundPlay { slot: i32, first: u32, reference: u32 },
    /// `SoundStop` (`303`): slot and the all-slots flag (`+0xC`, `+0x10`).
    SoundStop { slot: i32, all: bool },
    /// `VideoPlay` (`304`), carried as decoded cells.
    VideoPlay { words: Vec<u32> },
}

impl NativeCycle {
    /// What this command does when its one enter call runs.
    ///
    /// The record must carry the class's decoded words exactly for a class
    /// whose arm reads a fixed count; a record whose word count differs cannot
    /// be one of this class's records and fails by name instead of reading
    /// neighbouring fields.
    pub fn effect(self, record: &CommandRecord) -> Result<NativeEffect> {
        let words = record.words();
        let class = record.class.class;
        let expect = |count: usize| -> Result<()> {
            if words.len() != count {
                bail!(
                    "srpgstudio event: the {class} record at {:#x} carries {} word(s); the \
                     class's `load` reads {count}, so the record is not decoded and the \
                     command cannot run",
                    record.offset,
                    words.len()
                );
            }
            Ok(())
        };
        match self {
            NativeCycle::VictoryMap => {
                expect(3)?;
                Ok(NativeEffect::VictoryMap {
                    next_map_id: words[0],
                    rest_save_type: words[1],
                    map_victory_displayable: words[2],
                })
            }
            NativeCycle::EraseMessage => Ok(NativeEffect::EraseMessage),
            NativeCycle::Screen => Ok(NativeEffect::Screen {
                class,
                words,
            }),
            NativeCycle::Audio => match record.class.id {
                300 => {
                    expect(3)?;
                    Ok(NativeEffect::Sound(SoundEffect::MusicPlay {
                        first: words[0],
                        reference: words[1],
                        play_type: words[2] as i32,
                    }))
                }
                301 => {
                    expect(2)?;
                    Ok(NativeEffect::Sound(SoundEffect::MusicStop {
                        stop_type: words[0] as i32,
                        speed: words[1] as i32,
                    }))
                }
                302 => {
                    expect(4)?;
                    Ok(NativeEffect::Sound(SoundEffect::SoundPlay {
                        slot: words[0] as i32,
                        first: words[1],
                        reference: words[2],
                    }))
                }
                303 => {
                    expect(2)?;
                    Ok(NativeEffect::Sound(SoundEffect::SoundStop {
                        slot: words[0] as i32,
                        all: words[1] != 0,
                    }))
                }
                _ => Ok(NativeEffect::Sound(SoundEffect::VideoPlay { words })),
            },
            NativeCycle::Graphics => Ok(NativeEffect::Graphics {
                class,
                words,
            }),
            NativeCycle::Scene => {
                expect(1)?;
                Ok(NativeEffect::Scene { scene: words[0] })
            }
            NativeCycle::Wait => {
                expect(1)?;
                let frames = words[0].clamp(1, MAX_WAIT_FRAMES);
                Ok(NativeEffect::Wait { frames })
            }
            NativeCycle::Switch => Ok(NativeEffect::Switch { words }),
            NativeCycle::Variable => Ok(NativeEffect::Variable { words }),
            NativeCycle::EventSkip => {
                expect(1)?;
                Ok(NativeEffect::EventSkip { word: words[0] })
            }
            NativeCycle::Command => Ok(NativeEffect::Command {
                class,
                words,
            }),
        }
    }
}

/// Upper bound on a wait command's frame count, so a corrupt word cannot park
/// the event for an unbounded run.
pub const MAX_WAIT_FRAMES: u32 = 600;

/// The command classes the factory at `0x4857E0` builds, in type order.
///
/// Every id the factory builds is listed: a class whose record body the port
/// decodes carries its field table and, for the playable classes, its wrapper
/// interface; a class whose body is only priced (a rare editor/exotic tail)
/// states that in `unread` and is priced by the map walker, so a page still
/// reaches it and [`Machine`] names it instead of misreading a neighbour.
/// The event vocabulary and the script classes come from
/// `executive\executive-eventcommandmanager.js` (`EventCommandType` 68 ids,
/// 32 `eventcommand\*.js` classes); the loads are the factory cases of
/// `0x4857E0`.
pub const COMMAND_CLASSES: &[CommandClass] = &[
    // Four words `+0x10`..`+0x1C`, then the text `+0xC`; the factory builds it on the `test ecx, ecx` case (`0x4857F3..0x4857F5`).
    CommandClass {
        id: 0,
        class: "MessageShow",
        load: 0x486A60,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Text,
        ],
        cycle: Some("MessageShowEventCommand"),
        native: None,
        unread: None,
    },
    // Three words, no text. The store ships no class; the driver erases the message window (`EventCommandManager.eraseMessage`).
    CommandClass {
        id: 1,
        class: "MessageErase",
        load: 0x486B80,
        fields: &[Field::Word, Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::EraseMessage),
        unread: None,
    },
    // `+0x10`, `+0x14`, the gated `+0x1C`/`+0x20`/`+0x18`, then the text `+0xC`.
    CommandClass {
        id: 2,
        class: "MessageTerop",
        load: 0x486BC0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::GatedWord,
            Field::GatedWord,
            Field::GatedWord,
            Field::Text,
        ],
        cycle: Some("MessageTeropEventCommand"),
        native: None,
        unread: None,
    },
    // `+0x10`, `+0x14`, the gated `+0x18`, then the text `+0xC`.
    CommandClass {
        id: 3,
        class: "StillMessage",
        load: 0x486C50,
        fields: &[Field::Word, Field::Word, Field::GatedWord, Field::Text],
        cycle: Some("StillMessageEventCommand"),
        native: None,
        unread: None,
    },
    // The same `0x486A60` body as type 0, under its own vtable `0x4E1368`.
    CommandClass {
        id: 100,
        class: "MessageScroll",
        load: 0x486A60,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Text,
        ],
        cycle: Some("MessageScrollEventCommand"),
        native: None,
        unread: None,
    },
    // The text `+0xC`, then `+0x18`, `+0x10`, `+0x14`, then the `0x10`-byte block `+0x20` (a `movups` copy).
    CommandClass {
        id: 101,
        class: "MessageTitle",
        load: 0x486AF0,
        fields: &[
            Field::Text,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Bytes(16),
        ],
        cycle: Some("MessageTitleEventCommand"),
        native: None,
        unread: None,
    },
    // `+0xC`, the text `+0x10`, `+0x14`..`+0x1C`, then the `0x10`-byte block `+0x20`.
    CommandClass {
        id: 102,
        class: "InfoWindow",
        load: 0x486D20,
        fields: &[
            Field::Word,
            Field::Text,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Bytes(16),
        ],
        cycle: Some("InfoWindowEventCommand"),
        native: None,
        unread: None,
    },
    // Under `tag >= 0x401` the `0xD5` choice list (`+0xC`), then one word `+0x10`. Each choice record is `CHOICE_ITEM`: text `+0xC`, self-switch `+0x10`, icon pair `+0x18`/`+0x1C`, gated condition word `+0x20`.
    CommandClass {
        id: 103,
        class: "ChoiceShow",
        load: 0x486DC0,
        fields: &[Field::GatedList(CHOICE_ITEM), Field::GatedWord],
        cycle: Some("ChoiceShowEventCommand"),
        native: None,
        unread: None,
    },
    // `+0xC`..`+0x18`, the `0x10`-byte block `+0x20`, `+0x30`, `+0x34`.
    CommandClass {
        id: 200,
        class: "ScreenScroll",
        load: 0x487440,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Bytes(16),
            Field::Word,
            Field::Word,
        ],
        cycle: None,
        native: Some(NativeCycle::Screen),
        unread: None,
    },
    // The `0x10`-byte block `+0xC`, then `+0x1C`, `+0x20`.
    CommandClass {
        id: 201,
        class: "ScreenEffect",
        load: 0x4873C0,
        fields: &[Field::Bytes(16), Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Screen),
        unread: None,
    },
    // One word (`0x47DDF0`).
    CommandClass {
        id: 202,
        class: "ScreenStateChange",
        load: 0x47DDF0,
        fields: &[Field::Word],
        cycle: None,
        native: Some(NativeCycle::Screen),
        unread: None,
    },
    // `+0xC`/`+0x14`/`+0x18`/`+0x1C`/`+0x24`/`+0x2C`, the `0x10`-byte block `+0x30`, `+0x40`; `+0x18` is the change type and `+0x1C` the transition type (`0x429DD0`/`0x429BA0`).
    CommandClass {
        id: 203,
        class: "BackgroundChange",
        load: 0x4874C0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Bytes(16),
            Field::Word,
        ],
        cycle: Some("BackgroundChangeEventCommand"),
        native: None,
        unread: None,
    },
    // Four words (`0x482990`; types `0xCC`, `0x44F` and `0x1103` share it).
    CommandClass {
        id: 204,
        class: "ScreenShake",
        load: 0x482990,
        fields: &[Field::Word, Field::Word, Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Screen),
        unread: None,
    },
    // `+0x10`/`+0x14` (one pair read) and `+0x18`: first, reference, play type.
    CommandClass {
        id: 300,
        class: "MusicPlay",
        load: 0x4871F0,
        fields: &[Field::Word, Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Audio),
        unread: None,
    },
    // `+0xC`, `+0x10`: stop type and speed.
    CommandClass {
        id: 301,
        class: "MusicStop",
        load: 0x47D3C0,
        fields: &[Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Audio),
        unread: None,
    },
    // The slot word `+0x18`, the pair `+0x10`/`+0x14` (first, reference), then `+0x1C`.
    CommandClass {
        id: 302,
        class: "SoundPlay",
        load: 0x487230,
        fields: &[Field::Word, Field::Word, Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Audio),
        unread: None,
    },
    // `+0xC`, `+0x10`: slot and the all-slots flag.
    CommandClass {
        id: 303,
        class: "SoundStop",
        load: 0x47D3C0,
        fields: &[Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Audio),
        unread: None,
    },
    // `+0x14`, `+0x18`, then the gated `+0x1C` (`tag >= 0x45E`).
    CommandClass {
        id: 304,
        class: "VideoPlay",
        load: 0x487350,
        fields: &[Field::Word, Field::Word, Field::GatedWord],
        cycle: None,
        native: Some(NativeCycle::Audio),
        unread: None,
    },
    // Six words, the `0x10`-byte block `+0x20`, four words, the gated `+0x48` (`tag >= 0x434`).
    CommandClass {
        id: 400,
        class: "GraphicsShow",
        load: 0x487030,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Bytes(16),
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::GatedWord,
        ],
        cycle: None,
        native: Some(NativeCycle::Graphics),
        unread: None,
    },
    // The shared three-word `0x486B80` body.
    CommandClass {
        id: 401,
        class: "GraphicsHide",
        load: 0x486B80,
        fields: &[Field::Word, Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Graphics),
        unread: None,
    },
    // Eight words `+0x14`..`+0x30`, then the `0x10`-byte block `+0x30`.
    CommandClass {
        id: 402,
        class: "AnimationPlay",
        load: 0x487140,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Bytes(16),
        ],
        cycle: None,
        native: Some(NativeCycle::Graphics),
        unread: None,
    },
    // Two words (`0x47D3C0`).
    CommandClass {
        id: 403,
        class: "AnimationStop",
        load: 0x47D3C0,
        fields: &[Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Graphics),
        unread: None,
    },
    // Seven words, the `0x10`-byte block `+0x28`, then the `0x1FD` two-word list `+0x38`.
    CommandClass {
        id: 404,
        class: "MoveObjectShow",
        load: 0x487280,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Bytes(16),
            Field::List(TWO_WORDS),
        ],
        cycle: None,
        native: Some(NativeCycle::Graphics),
        unread: None,
    },
    // Two words (`0x47D3C0`).
    CommandClass {
        id: 405,
        class: "MoveObjectHide",
        load: 0x47D3C0,
        fields: &[Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Graphics),
        unread: None,
    },
    // One word: the scene type.
    CommandClass {
        id: 500,
        class: "SceneChange",
        load: 0x47DDF0,
        fields: &[Field::Word],
        cycle: None,
        native: Some(NativeCycle::Scene),
        unread: None,
    },
    // `+0xC`, the name and argument texts `+0x10`/`+0x14`, the `0x47C2F0` block at `tag >= 0x49F`, then `+0xD0` when the first word has a non-zero high half.
    CommandClass {
        id: 501,
        class: "ScriptExecute",
        load: 0x488870,
        fields: &[
            Field::Word,
            Field::Text,
            Field::Text,
            Field::ScriptBlock,
            Field::WordIfFirstHighHalf,
        ],
        cycle: Some("ScriptExecuteEventCommand"),
        native: None,
        unread: None,
    },
    // One word: the frame count.
    CommandClass {
        id: 502,
        class: "WaitAction",
        load: 0x47DDF0,
        fields: &[Field::Word],
        cycle: None,
        native: Some(NativeCycle::Wait),
        unread: None,
    },
    // `+0xC`..`+0x1C` (five words; three are read as one pair plus one word), then the gated `+0x20` (`tag >= 0x4D5`).
    CommandClass {
        id: 503,
        class: "SwitchAction",
        load: 0x4876F0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::GatedWord,
        ],
        cycle: None,
        native: Some(NativeCycle::Switch),
        unread: None,
    },
    // The same `0x4876F0` body as type 503.
    CommandClass {
        id: 504,
        class: "VariableAction",
        load: 0x4876F0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::GatedWord,
        ],
        cycle: None,
        native: Some(NativeCycle::Variable),
        unread: None,
    },
    // One word: the skip word.
    CommandClass {
        id: 505,
        class: "EventSkip",
        load: 0x47DDF0,
        fields: &[Field::Word],
        cycle: None,
        native: Some(NativeCycle::EventSkip),
        unread: None,
    },
    // One word (`0x47DDF0`).
    CommandClass {
        id: 506,
        class: "SaveCall",
        load: 0x47DDF0,
        fields: &[Field::Word],
        cycle: Some("SaveCallEventCommand"),
        native: None,
        unread: None,
    },
    // `+0xC`, then the gated `0x1C`-byte block (`tag >= 0x463`).
    CommandClass {
        id: 507,
        class: "SystemSettings",
        load: 0x487780,
        fields: &[Field::Word, Field::GatedBytes(0x1C)],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // Three `0x9C6` one-word lists, then one word.
    CommandClass {
        id: 508,
        class: "EnvironmentAccess",
        load: 0x487800,
        fields: &[Field::List(ONE_WORD), Field::List(ONE_WORD), Field::List(ONE_WORD), Field::Word],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // `+0xC`, `+0x10`, the text `+0x14`, `+0x18`.
    CommandClass {
        id: 509,
        class: "ConsoleLog",
        load: 0x4878A0,
        fields: &[Field::Word, Field::Word, Field::Text, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // Six words.
    CommandClass {
        id: 510,
        class: "ObjectAdjust",
        load: 0x487920,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
        ],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // Two words; the id lies in the `0x1F4..0x1FF` span with no store name.
    CommandClass {
        id: 511,
        class: "Reserved511",
        load: 0x47D3C0,
        fields: &[Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // Six words, then the gated `+0x20` (`tag >= 0x461`).
    CommandClass {
        id: 1000,
        class: "UnitAppear",
        load: 0x488940,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::GatedWord,
        ],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // Seven words.
    CommandClass {
        id: 1001,
        class: "UnitRemove",
        load: 0x4889D0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
        ],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // its blob length, the `0x431`-gated run and two nested objects (`0x488A70`) are priced only by the map walker
    CommandClass {
        id: 1002,
        class: "UnitMove",
        load: 0x488A70,
        fields: &[],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: Some("its blob length, the `0x431`-gated run and two nested objects (`0x488A70`) are priced only by the map walker"),
    },
    // Two words.
    CommandClass {
        id: 1003,
        class: "UnitAssign",
        load: 0x488E90,
        fields: &[Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // Three words.
    CommandClass {
        id: 1100,
        class: "GoldChange",
        load: 0x486B80,
        fields: &[Field::Word, Field::Word, Field::Word],
        cycle: Some("GoldChangeEventCommand"),
        native: None,
        unread: None,
    },
    // Six words.
    CommandClass {
        id: 1101,
        class: "ItemChange",
        load: 0x488CE0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
        ],
        cycle: Some("ItemChangeEventCommand"),
        native: None,
        unread: None,
    },
    // `+0xC`, the `0x483B50` flag block, `+0x3C`.
    CommandClass {
        id: 1102,
        class: "ParameterChange",
        load: 0x488D60,
        fields: &[Field::Word, Field::FlagBlock, Field::Word],
        cycle: Some("ParameterChangeEventCommand"),
        native: None,
        unread: None,
    },
    // Four words (`0x482990`).
    CommandClass {
        id: 1103,
        class: "SkillChange",
        load: 0x482990,
        fields: &[Field::Word, Field::Word, Field::Word, Field::Word],
        cycle: Some("SkillChangeEventCommand"),
        native: None,
        unread: None,
    },
    // `+0xC`, the `0xC`-byte block `+0x10`, `+0x1C`, `+0x20`, `+0x24`.
    CommandClass {
        id: 1200,
        class: "HpRecovery",
        load: 0x488DA0,
        fields: &[
            Field::Word,
            Field::Bytes(12),
            Field::Word,
            Field::Word,
            Field::Word,
        ],
        cycle: Some("HpRecoveryEventCommand"),
        native: None,
        unread: None,
    },
    // `+0xC`, `+0x14`, `+0x18`, `+0x24`, `+0x28`, then the gated `+0x20` (`tag >= 0x488`).
    CommandClass {
        id: 1201,
        class: "DamageHit",
        load: 0x489020,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::GatedWord,
        ],
        cycle: Some("DamageHitEventCommand"),
        native: None,
        unread: None,
    },
    // Three words, then the gated `+0x18`/`+0x1C` (`tag >= 0x3F1`).
    CommandClass {
        id: 1202,
        class: "ExperiencePlus",
        load: 0x488E10,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::GatedWord,
            Field::GatedWord,
        ],
        cycle: Some("ExperiencePlusEventCommand"),
        native: None,
        unread: None,
    },
    // Three words (`0x4882D0`; type 1800 shares it).
    CommandClass {
        id: 1203,
        class: "ClassChange",
        load: 0x4882D0,
        fields: &[Field::Word, Field::Word, Field::Word],
        cycle: Some("ClassChangeEventCommand"),
        native: None,
        unread: None,
    },
    // Six words, then the gated `+0x24` (`tag >= 0x3F7`).
    CommandClass {
        id: 1300,
        class: "ItemUse",
        load: 0x4897B0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::GatedWord,
        ],
        cycle: Some("ItemUseEventCommand"),
        native: None,
        unread: None,
    },
    // Five words, the `0x1FB` lists `+0x24`/`+0x28`, then the gated `+0x2C` (`tag >= 0x418`).
    CommandClass {
        id: 1301,
        class: "ForceBattle",
        load: 0x488F40,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::List(ONE_WORD),
            Field::List(ONE_WORD),
            Field::GatedWord,
        ],
        cycle: Some("ForceBattleEventCommand"),
        native: None,
        unread: None,
    },
    // `+0xC` and the texts `+0x10`/`+0x14` (chapter name, map name).
    CommandClass {
        id: 1400,
        class: "ChapterShow",
        load: 0x489860,
        fields: &[Field::Word, Field::Text, Field::Text],
        cycle: Some("ChapterShowEventCommand"),
        native: None,
        unread: None,
    },
    // The shared three-word `0x486B80` body; the driver arm `0x40F19D..0x40F2B6` runs it.
    CommandClass {
        id: 1401,
        class: "VictoryMap",
        load: 0x486B80,
        fields: &[Field::Word, Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::VictoryMap),
        unread: None,
    },
    // Five words `+0xC`..`+0x1C`.
    CommandClass {
        id: 1402,
        class: "LocationFocus",
        load: 0x4890D0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
        ],
        cycle: Some("LocationFocusEventCommand"),
        native: None,
        unread: None,
    },
    // `+0xC`, `+0x10`, then a count and `count * 0x10` bytes.
    CommandClass {
        id: 1403,
        class: "MapChipChange",
        load: 0x488ED0,
        fields: &[Field::Word, Field::Word, Field::CountedBytes(0x10)],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // The shared three-word `0x486B80` body.
    CommandClass {
        id: 1404,
        class: "MapScroll",
        load: 0x486B80,
        fields: &[Field::Word, Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // Three `0x1F8` lists, then the gated fourth (`tag >= 0x3F9`).
    CommandClass {
        id: 1500,
        class: "EventStateChange",
        load: 0x487990,
        fields: &[Field::List(TWO_WORDS), Field::List(TWO_WORDS), Field::List(TWO_WORDS), Field::GatedList(TWO_WORDS)],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // ten words, four lists and two texts (`0x489180`) are priced only by the map walker
    CommandClass {
        id: 1501,
        class: "UnitInfoChange",
        load: 0x489180,
        fields: &[],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: Some("ten words, four lists and two texts (`0x489180`) are priced only by the map walker"),
    },
    // Nine words, then the gated `+0x30`/`+0x34` (`tag >= 0x400` and `>= 0x432`).
    CommandClass {
        id: 1502,
        class: "UnitStateChange",
        load: 0x489430,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::GatedWord,
            Field::GatedWord,
        ],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // its three `0x10`-byte blocks, three words, text and three lists (`0x489550`) are priced only by the map walker
    CommandClass {
        id: 1503,
        class: "MapInfoChange",
        load: 0x489550,
        fields: &[],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: Some("its three `0x10`-byte blocks, three words, text and three lists (`0x489550`) are priced only by the map walker"),
    },
    // One word.
    CommandClass {
        id: 1504,
        class: "MapStateChange",
        load: 0x489780,
        fields: &[Field::Word],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // Three words.
    CommandClass {
        id: 1600,
        class: "BonusChange",
        load: 0x486B80,
        fields: &[Field::Word, Field::Word, Field::Word],
        cycle: Some("BonusChangeEventCommand"),
        native: None,
        unread: None,
    },
    // `+0xC`, `+0x10`, `+0x28`, the `0x14`-byte block `+0x14`, `+0x24`.
    CommandClass {
        id: 1601,
        class: "TrophyChange",
        load: 0x487A70,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Bytes(20),
            Field::Word,
        ],
        cycle: Some("TrophyChangeEventCommand"),
        native: None,
        unread: None,
    },
    // One word.
    CommandClass {
        id: 1602,
        class: "RelativeTurnMeasure",
        load: 0x47DDF0,
        fields: &[Field::Word],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
    // The gated `+0xC` (`tag >= 0x436`), four words, the gated `+0x20` (`tag >= 0x42F`).
    CommandClass {
        id: 1603,
        class: "DurabilityChange",
        load: 0x487AE0,
        fields: &[
            Field::GatedWord,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::GatedWord,
        ],
        cycle: Some("DurabilityChangeEventCommand"),
        native: None,
        unread: None,
    },
    // `+0xC`, the `0xC`-byte block `+0x14`, `+0x18`, `+0x1C`, `+0x20`, then the gated `+0x18` (`tag >= 0x418`).
    CommandClass {
        id: 1604,
        class: "UnitStateAddition",
        load: 0x487BA0,
        fields: &[
            Field::Word,
            Field::Bytes(12),
            Field::Word,
            Field::Word,
            Field::GatedWord,
        ],
        cycle: Some("UnitStateAdditionEventCommand"),
        native: None,
        unread: None,
    },
    // five `0x10`-byte blocks, shifted runs and two gated words (`0x487E00`) are priced only by the map walker
    CommandClass {
        id: 1605,
        class: "UnitCapacityChange",
        load: 0x487E00,
        fields: &[],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: Some("five `0x10`-byte blocks, shifted runs and two gated words (`0x487E00`) are priced only by the map walker"),
    },
    // Five words.
    CommandClass {
        id: 1606,
        class: "UnitSlide",
        load: 0x488180,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
        ],
        cycle: Some("UnitSlideEventCommand"),
        native: None,
        unread: None,
    },
    // Six words.
    CommandClass {
        id: 1607,
        class: "UnitFusion",
        load: 0x4881F0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
        ],
        cycle: Some("UnitFusionEventCommand"),
        native: None,
        unread: None,
    },
    // Four words.
    CommandClass {
        id: 1608,
        class: "UnitMetamorphoze",
        load: 0x488270,
        fields: &[Field::Word, Field::Word, Field::Word, Field::Word],
        cycle: Some("UnitMetamorphozeEventCommand"),
        native: None,
        unread: None,
    },
    // its nested sub-command, gate word, `0x9C6` list and gated `0x1C`-byte tail (`0x488370`) are priced only by the map walker
    CommandClass {
        id: 1609,
        class: "UnitAllCommand",
        load: 0x488370,
        fields: &[],
        cycle: Some("UnitAllCommandEventCommand"),
        native: None,
        unread: Some("its nested sub-command, gate word, `0x9C6` list and gated `0x1C`-byte tail (`0x488370`) are priced only by the map walker"),
    },
    // its gated `0x1C`-byte head, nine words, gate, list and two-word tail (`0x4885E0`) are priced only by the map walker
    CommandClass {
        id: 1700,
        class: "PositionChoose",
        load: 0x4885E0,
        fields: &[],
        cycle: Some("MapPosChooseEventCommand"),
        native: None,
        unread: Some("its gated `0x1C`-byte head, nine words, gate, list and two-word tail (`0x4885E0`) are priced only by the map walker"),
    },
    // Seven words `+0xC`..`+0x2C`.
    CommandClass {
        id: 1701,
        class: "MapPosOperation",
        load: 0x4887C0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
            Field::Word,
        ],
        cycle: Some("MapPosOperationEventCommand"),
        native: None,
        unread: None,
    },
    // Three words; the factory builds `0x708` from the `0x4882D0` body with no store name.
    CommandClass {
        id: 1800,
        class: "Reserved1800",
        load: 0x4882D0,
        fields: &[Field::Word, Field::Word, Field::Word],
        cycle: None,
        native: Some(NativeCycle::Command),
        unread: None,
    },
];

/// The ids the script-visible factory at `0x4857E0` builds, as inclusive spans.
///
/// The factory at `0x4857E0` switches on the type id; an id outside every span
/// leaves it with the literal `no command %d` (`0x4E0D44`, referenced at
/// `0x486A1B`).
pub const COMMAND_ID_SPANS: &[(u32, u32)] = &[
    (0x01, 0x03),
    (0x64, 0x67),
    (0xC8, 0xCC),
    (0x12C, 0x130),
    (0x190, 0x195),
    (0x1F4, 0x1FF),
    (0x3E8, 0x3EB),
    (0x44C, 0x44F),
    (0x4B0, 0x4B3),
    (0x514, 0x515),
    (0x578, 0x57C),
    (0x5DC, 0x5E0),
    (0x640, 0x648),
    (0x6A5, 0x6A5),
    (0x708, 0x708),
];

/// Whether the factory builds `id`.
pub fn built_by_factory(id: u32) -> bool {
    COMMAND_ID_SPANS
        .iter()
        .any(|&(low, high)| (low..=high).contains(&id))
}

/// Look a command class up by its type id.
///
/// A type the factory builds without a read `load` fails by name, and so does an
/// id it does not build at all — the engine's own `no command %d`.
pub fn command_class(type_id: u32) -> Result<&'static CommandClass> {
    if let Some(class) = COMMAND_CLASSES.iter().find(|class| class.id == type_id) {
        return Ok(class);
    }
    if built_by_factory(type_id) {
        bail!(
            "srpgstudio event: command type {type_id} (0x{type_id:X}) is built by the factory \
             at 0x4857E0, but no class entry carries it; the table is the measured factory's \
             case list, so a missing entry means the case list and the table disagree \
             ({GAP_EVENT_PARAMS})"
        );
    }
    bail!(
        "srpgstudio event: no command {type_id}: the factory at 0x4857E0 has no case for it, \
         which is the engine's own `no command %d`"
    )
}

impl CommandClass {
    /// The fields a record of this class carries under `tag`.
    pub fn fields_at(&self, tag: u32) -> Vec<Field> {
        self.fields
            .iter()
            .copied()
            .filter(|field| {
                tag >= VERSION_GATED_TAG
                    || !matches!(
                        field,
                        Field::GatedWord | Field::GatedBytes(_) | Field::GatedList(_)
                    )
            })
            .collect()
    }
}

/// One decoded field value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A `u32` of the read order.
    Word(u32),
    /// A text field, decoded from UTF-16LE and kept verbatim.
    Text(String),
    /// A fixed byte run; the value is its length.
    Bytes(u32),
    /// A nested list; each element's values in read order.
    List(Vec<Vec<Value>>),
}

/// One record of a command-class list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRecord {
    /// The `u32` `loadDataList` reads into the object's `+8` before `load`.
    pub index: u32,
    /// Command type the factory keys the record's class by. A homogeneous list
    /// carries its list's type; a tagged command list carries each record's own.
    pub type_id: u32,
    /// The class the type resolves to.
    pub class: &'static CommandClass,
    /// The record-level text (`0x4856F1..0x485709`): the author's label for the
    /// command, stored before the class's own fields. A homogeneous data list
    /// carries none.
    pub label: Option<String>,
    /// Field values in read order.
    pub values: Vec<Value>,
    /// Offset of the record's first byte inside the section.
    pub offset: usize,
}

impl CommandRecord {
    /// The words of this record in read order.
    pub fn words(&self) -> Vec<u32> {
        self.values
            .iter()
            .filter_map(|value| match value {
                Value::Word(word) => Some(*word),
                Value::Text(_) | Value::Bytes(_) | Value::List(_) => None,
            })
            .collect()
    }

    /// The texts of this record in read order.
    pub fn texts(&self) -> Vec<&str> {
        self.values
            .iter()
            .filter_map(|value| match value {
                Value::Word(_) | Value::Bytes(_) | Value::List(_) => None,
                Value::Text(text) => Some(text.as_str()),
            })
            .collect()
    }

    /// The nested lists of this record in read order.
    pub fn lists(&self) -> Vec<&[Vec<Value>]> {
        self.values
            .iter()
            .filter_map(|value| match value {
                Value::List(items) => Some(items.as_slice()),
                _ => None,
            })
            .collect()
    }
}

/// One decoded class list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordList {
    /// Command type the list's class was keyed by.
    pub type_id: u32,
    /// The class, fixed for the whole list.
    pub class: &'static CommandClass,
    /// Records in stored order.
    pub records: Vec<CommandRecord>,
    /// Offset one past the last record: where the sequential reader stands.
    pub end: usize,
}

/// Decode one class list at `offset`.
///
/// The class is fixed for the whole list (`loadDataList`, `0x48F120`), so the
/// caller names it by type id; a wrong class cannot be detected from the bytes
/// alone, which is why the container that maps a list to its class has to be
/// read before a section can be walked (see [`GAP_EVENT_PARAMS`]). A class
/// whose own field table is not carried fails by name; a class whose field
/// order is carried is decoded field by field.
pub fn decode_record_list(
    section: &[u8],
    offset: usize,
    type_id: u32,
    tag: u32,
) -> Result<RecordList> {
    let class = command_class(type_id).map_err(|error| {
        anyhow::anyhow!("{error:#} (command list at {offset:#x})")
    })?;
    let count = word_at(section, offset, "list count")?;
    if count > MAX_RECORDS {
        bail!("srpgstudio event: list at {offset:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let fields = class.fields_at(tag);
    let mut cursor = offset + 4;
    let mut records = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let record_at = cursor;
        let stored_index = word_at(section, cursor, "record index")?;
        cursor += 4;
        let values = decode_body(section, &mut cursor, &fields, type_id, tag, record_at)?;
        records.push(CommandRecord {
            index: stored_index,
            type_id,
            class,
            label: None,
            values,
            offset: record_at,
        });
    }
    Ok(RecordList {
        type_id,
        class,
        records,
        end: cursor,
    })
}

/// Decode one record body with the class's field table, or price it through the
/// map walker when the port carries no field table for the class.
///
/// `cursor` stands at the first byte the class's `load` reads (just past the
/// record index). A class without a field table is priced by
/// [`crate::map_list::command_extent`], the same grammar the map reader uses,
/// and carries no values; [`Machine`] refuses it by name when it reaches it.
pub(crate) fn decode_body(
    section: &[u8],
    cursor: &mut usize,
    fields: &[Field],
    type_id: u32,
    tag: u32,
    record_at: usize,
) -> Result<Vec<Value>> {
    if fields.is_empty() {
        let end = crate::map_list::command_extent(section, *cursor, type_id, tag)
            .with_context(|| {
                format!(
                    "srpgstudio event: the body of command type {type_id} at {record_at:#x} is \
                     priced by the map walker"
                )
            })?;
        *cursor = end;
        return Ok(Vec::new());
    }
    decode_fields(section, cursor, fields)
}

/// Decode `fields` at `cursor`, advancing it.
fn decode_fields(section: &[u8], cursor: &mut usize, fields: &[Field]) -> Result<Vec<Value>> {
    let mut values = Vec::with_capacity(fields.len());
    let mut first_word = None;
    for field in fields {
        match *field {
            Field::Word | Field::GatedWord => {
                let word = word_at(section, *cursor, "record word")?;
                if first_word.is_none() {
                    first_word = Some(word);
                }
                values.push(Value::Word(word));
                *cursor += 4;
            }
            Field::Text => {
                let (text, next) = text_at(section, *cursor)?;
                values.push(Value::Text(text));
                *cursor = next;
            }
            Field::Bytes(length) | Field::GatedBytes(length) => {
                let end = *cursor + length as usize;
                if end > section.len() {
                    bail!(
                        "srpgstudio event: a {length}-byte block at {:#x} runs past the \
                         section's {} bytes",
                        *cursor,
                        section.len()
                    );
                }
                values.push(Value::Bytes(length));
                *cursor = end;
            }
            Field::List(elements) | Field::GatedList(elements) => {
                let count = word_at(section, *cursor, "list count")?;
                if count > MAX_RECORDS {
                    bail!(
                        "srpgstudio event: the nested list at {:#x} declares {count} \
                         records (limit {MAX_RECORDS})",
                        *cursor
                    );
                }
                *cursor += 4;
                let mut items = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    items.push(decode_fields(section, cursor, elements)?);
                }
                values.push(Value::List(items));
            }
            Field::ScriptBlock => {
                let (value, next) = script_block(section, *cursor)?;
                values.push(value);
                *cursor = next;
            }
            Field::CountedBytes(size) => {
                let count = word_at(section, *cursor, "counted block count")?;
                if count > MAX_RECORDS {
                    bail!(
                        "srpgstudio event: the counted block at {:#x} declares {count} \
                         elements (limit {MAX_RECORDS})",
                        *cursor
                    );
                }
                *cursor += 4;
                let length = count
                    .checked_mul(size)
                    .context("srpgstudio event: a counted block overflows")?;
                let end = *cursor + length as usize;
                if end > section.len() {
                    bail!(
                        "srpgstudio event: the counted block at {:#x} ({length} bytes) runs \
                         past the section's {} bytes",
                        *cursor,
                        section.len()
                    );
                }
                values.push(Value::Bytes(4 + length));
                *cursor = end;
            }
            Field::WordIfFirstHighHalf => {
                if first_word.is_some_and(|word| word >> 16 == 1) {
                    values.push(Value::Word(word_at(section, *cursor, "gated word")?));
                    *cursor += 4;
                }
            }
            Field::FlagBlock => {
                let flag = word_at(section, *cursor, "flag block word")?;
                values.push(Value::Word(flag));
                *cursor += 4;
                if flag == 0 {
                    let end = *cursor + 0x2C;
                    if end > section.len() {
                        bail!(
                            "srpgstudio event: the flag block at {:#x} runs past the section's \
                             {} bytes",
                            *cursor,
                            section.len()
                        );
                    }
                    values.push(Value::Bytes(0x2C));
                    *cursor = end;
                }
            }
        }
    }
    Ok(values)
}

/// The `0x47C2F0` block: thirteen words, a gate word, a one-word list, the
/// gate's condition object, and a length-prefixed byte blob.
fn script_block(section: &[u8], offset: usize) -> Result<(Value, usize)> {
    let mut cursor = offset;
    for _ in 0..14 {
        let _ = word_at(section, cursor, "script block word")?;
        cursor += 4;
    }
    let gate = word_at(section, cursor - 4, "script block gate word")?;
    let size = one_word_list(section, &mut cursor)?;
    if gate >> 16 != 0 {
        bail!(
            "srpgstudio event: the script block at {offset:#x} carries a condition (gate \
             {gate:#x}); the `0x483F60` condition object is not decoded"
        );
    }
    let length = word_at(section, cursor, "script block blob length")?;
    cursor += 4;
    let end = cursor + length as usize;
    if end > section.len() {
        bail!(
            "srpgstudio event: the script block's {length}-byte blob at {cursor:#x} runs \
             past the section's {} bytes",
            section.len()
        );
    }
    Ok((Value::Bytes(size + 4 + length), end))
}

/// One `u32 count` and `count` one-word elements; answer the consumed bytes.
fn one_word_list(section: &[u8], cursor: &mut usize) -> Result<u32> {
    let count = word_at(section, *cursor, "one-word list count")?;
    if count > MAX_RECORDS {
        bail!(
            "srpgstudio event: the one-word list at {:#x} declares {count} records (limit \
             {MAX_RECORDS})",
            *cursor
        );
    }
    *cursor += 4 + count as usize * 4;
    Ok(4 + count * 4)
}

/// The `u32` at `at`, or a named error carrying the offset.
fn word_at(section: &[u8], at: usize, what: &str) -> Result<u32> {
    let bytes = section.get(at..at + 4).with_context(|| {
        format!(
            "srpgstudio event: {what} truncated at {at:#x} (the section is {} bytes)",
            section.len()
        )
    })?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// One text field at `at`: a `u32` byte length and that many UTF-16LE bytes.
fn text_at(section: &[u8], at: usize) -> Result<(String, usize)> {
    let len = word_at(section, at, "text length")?;
    if len > MAX_TEXT_BYTES {
        bail!("srpgstudio event: text at {at:#x} declares {len} bytes (limit {MAX_TEXT_BYTES})");
    }
    if len % 2 != 0 {
        bail!("srpgstudio event: text at {at:#x} declares {len} bytes, not a UTF-16LE length");
    }
    let start = at + 4;
    let bytes = section.get(start..start + len as usize).with_context(|| {
        format!(
            "srpgstudio event: text at {start:#x} ({len} bytes) runs past the section's {} bytes",
            section.len()
        )
    })?;
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16(&units)
        .with_context(|| format!("srpgstudio event: text at {at:#x} is not valid UTF-16LE"))?;
    Ok((text, start + len as usize))
}

/// Offset of the section's leading word, right after the 16-byte key copy.
pub const LEAD_OFFSET: usize = 16;
/// The leading value that makes the native reader skip one more word.
pub const LEAD_SKIP: u32 = 0xFF;

/// Data class of an event page: 501 (`0x1F5`). Its `load` at `0x48A760` reads
/// one condition flag and then `loadDataList(0x1F6)` into `+0xC`
/// (`0x48A7A8..0x48A7B2`).
pub const PAGE_CLASS: u32 = 0x1F5;
/// Data class of one event command record: 502 (`0x1F6`). Its `load` at
/// `0x4856D0` reads the command type at `+0xC` and hands the record to the
/// factory at `0x4857E0`.
pub const COMMAND_RECORD_CLASS: u32 = 0x1F6;

/// One event page: the page index, and the command list its load reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// The `u32` `loadDataList` stores in the page's `+8`.
    pub index: u32,
    /// Commands in stored order; each record names its own class.
    pub commands: Vec<CommandRecord>,
    /// Offset of the page's first byte inside the section.
    pub offset: usize,
}

/// One page list, with the event-record tail that follows it.
///
/// The native event record (`0x489A20`) holds its pages at `+0x4C`: the count
/// and records of data class 501. After the list the record reads its name text
/// (`+0x58`, `0x489FDE`), eight bytes, and two more texts; the first of those
/// two (`+0x18`, `0x48A003`) is the event's own name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageList {
    pub pages: Vec<Page>,
    /// Offset one past the last text of the event tail.
    pub end: usize,
    /// The event name the tail carries (`+0x18`).
    pub event_name: String,
}

/// Decode one tagged command list at `offset`.
///
/// The native record load (`0x4856D0`) reads, in order: the command type at
/// `+0xC` (`0x4856DB..0x4856E3`), a flag word whose high half selects a text at
/// `+0x20` (`0x4856F1..0x485709`), a condition flag at `+0x14` (a nonzero value
/// selects a fixed structure loaded by `0x48B1D0`, not decoded here), the word
/// `0x48F18B..0x485768` stores at the command object's `+8`, and then the
/// class's own `load` through `call [eax+8]` (`0x485777`). The class therefore
/// comes from each record's own type tag, not from the list.
fn decode_tagged_command_list(
    section: &[u8],
    offset: usize,
    tag: u32,
) -> Result<(Vec<CommandRecord>, usize)> {
    let count = word_at(section, offset, "command count")?;
    if count > MAX_RECORDS {
        bail!(
            "srpgstudio event: command list at {offset:#x} declares {count} records (limit \
             {MAX_RECORDS})"
        );
    }
    let mut cursor = offset + 4;
    let mut records = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let record_at = cursor;
        let index = word_at(section, cursor, "command index")?;
        cursor += 4;
        let type_id = word_at(section, cursor, "command type")?;
        cursor += 4;
        let class = command_class(type_id)
            .map_err(|error| anyhow::anyhow!("{error:#} (command record at {record_at:#x})"))?;
        let flags = word_at(section, cursor, "command flags")?;
        cursor += 4;
        let label = if flags >> 16 == 1 {
            let (text, next) = text_at(section, cursor)?;
            cursor = next;
            Some(text)
        } else {
            None
        };
        let condition = word_at(section, cursor, "command condition flag")?;
        cursor += 4;
        if condition != 0 {
            bail!(
                "srpgstudio event: the {} record at {record_at:#x} carries a condition \
                 (flag {condition}); the condition structure loaded by 0x48B1D0 is not decoded",
                class.class
            );
        }
        let _command_word = word_at(section, cursor, "command word")?;
        cursor += 4;
        let values = decode_body(
            section,
            &mut cursor,
            &class.fields_at(tag),
            type_id,
            tag,
            record_at,
        )?;
        records.push(CommandRecord {
            index,
            type_id,
            class,
            label,
            values,
            offset: record_at,
        });
    }
    Ok((records, cursor))
}

/// Decode one page list at `offset`, including the event record's tail.
pub fn decode_page_list(section: &[u8], offset: usize, tag: u32) -> Result<PageList> {
    let count = word_at(section, offset, "page count")?;
    if count > MAX_RECORDS {
        bail!(
            "srpgstudio event: page list at {offset:#x} declares {count} pages (limit \
             {MAX_RECORDS})"
        );
    }
    let mut cursor = offset + 4;
    let mut pages = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let page_at = cursor;
        let index = word_at(section, cursor, "page index")?;
        cursor += 4;
        let condition = word_at(section, cursor, "page condition flag")?;
        cursor += 4;
        if condition != 0 {
            bail!(
                "srpgstudio event: page {index} at {page_at:#x} carries a condition (flag \
                 {condition}); the condition structure loaded by 0x48B1D0 is not decoded"
            );
        }
        let (commands, next) = decode_tagged_command_list(section, cursor, tag)?;
        cursor = next;
        pages.push(Page {
            index,
            commands,
            offset: page_at,
        });
    }
    // Event record tail (`0x489FDE..0x48A013`): name text, eight bytes, then
    // the text at `+0x18` (the event name) and the one at `+0x1C`.
    let (_record_name, next) = text_at(section, cursor)?;
    cursor = next;
    let cursor_after_words = cursor + 8;
    if cursor_after_words > section.len() {
        bail!(
            "srpgstudio event: the event record after the page list at {offset:#x} ends \
             before its eight-byte field"
        );
    }
    cursor = cursor_after_words;
    let (event_name, next) = text_at(section, cursor)?;
    cursor = next;
    let (_tail, next) = text_at(section, cursor)?;
    cursor = next;
    Ok(PageList {
        pages,
        end: cursor,
        event_name,
    })
}

/// One page list the section scan accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedPage {
    /// Offset of the list's `u32 count` inside the section.
    pub offset: usize,
    pub list: PageList,
}

/// Find the first page list a section carries.
///
/// The native loader reaches the event lists through a fixed sequence of data
/// class lists (`0x45CE5A` onward), most of which the port does not decode.
/// The port therefore addresses a page by structure instead of by a table
/// index: only a candidate whose pages, command lists, per-record types and
/// event-record tail all parse is accepted, and the word after the tail has to
/// name a following record (`1..=4096`) rather than arbitrary bytes. The first
/// accepted list is used. `docs/native-api/srpgstudio.md` records the offsets
/// this finds in the retail copy.
pub fn locate_page_list(section: &[u8], start: usize, tag: u32) -> Result<LocatedPage> {
    for offset in start..section.len().saturating_sub(16) {
        let Ok(list) = decode_page_list(section, offset, tag) else {
            continue;
        };
        if list.pages.is_empty() || list.event_name.is_empty() {
            continue;
        }
        if list.pages.iter().all(|page| page.commands.is_empty()) {
            continue;
        }
        if !list.pages[0]
            .commands
            .first()
            .is_some_and(|cmd| matches!(cmd.type_id, 0 | 3))
        {
            continue;
        }
        let next = match section.get(list.end..list.end + 4) {
            Some(bytes) => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            None => continue,
        };
        if !(1..=4096).contains(&next) {
            continue;
        }
        return Ok(LocatedPage { offset, list });
    }
    bail!(
        "srpgstudio event: no event page list in the {}-byte data section (the scan starts at \
         {start:#x}); the copy carries no command record the container can address",
        section.len()
    )
}

/// One command-layout entry: the data record `root.getBaseData()` answers
/// through `getCommandLayoutList(type).getData(i)`.
///
/// Wire order (verified byte-level against the retail section, 2026-12-07:
/// five lists at `0x1484F2E..0x1485A1A`, 10/23/21/21/2 records, 77/77): the
/// stored index, the visible/action/layout words, one condition word, the two
/// `(kind, index)` condition words exactly when that word is non-zero, then
/// the UTF-16LE name blob (u32 byte length including the NUL).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutRecord {
    /// The `u32` `loadDataList` stores in the record's `+8`.
    pub index: u32,
    /// `getCommandVisibleType`: `CommandVisibleType` (`SHOW` 0, `SWITCH` 1,
    /// `TESTPLAY` 2, `HIDE` 3, `constants\constants-enumeratedtype.js`).
    pub visible: u32,
    /// `getCommandActionType`: `CommandActionType` id.
    pub action: u32,
    /// The `CommandLayoutType` the record belongs to (`TITLE` 0 …
    /// `UNITMARSHAL` 4); every record of one list carries the list's type.
    pub layout: u32,
    /// The referenced `(kind, index)` pair a conditional record carries.
    ///
    /// Present exactly when the stored condition word is non-zero; the pair's
    /// semantics are the decoder's open item (loader report 2026-12-07).
    pub condition: Option<(u32, u32)>,
    /// `getName`, without the stored NUL terminator.
    pub name: String,
    /// Offset of the record's first word inside the section.
    pub offset: usize,
}

/// One command-layout list (`getCommandLayoutList(type)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutList {
    /// The `CommandLayoutType` this list holds.
    pub layout: u32,
    pub records: Vec<LayoutRecord>,
    /// Offset one past the last record's text.
    pub end: usize,
}

/// The number of `CommandLayoutType` values (`constants\constants-enumeratedtype.js`:
/// `TITLE` 0, `BATTLESETUP` 1, `MAPCOMMAND` 2, `REST` 3, `UNITMARSHAL` 4).
pub const COMMAND_LAYOUT_TYPES: u32 = 5;

/// `CommandVisibleType.SWITCH`: the record carries its switch reference.
pub const COMMAND_VISIBLE_SWITCH: u32 = 1;

/// `CommandVisibleType` values the store defines (`SHOW` 0, `SWITCH` 1,
/// `TESTPLAY` 2, `HIDE` 3).
const COMMAND_VISIBLE_MAX: u32 = 3;

/// Upper bound for one layout list: this copy's largest is 23.
const MAX_LAYOUT_RECORDS: u32 = 256;

/// Whether `action` is one of the ids `CommandActionType` names.
fn command_action_known(action: u32) -> bool {
    matches!(
        action,
        0..=2 | 10..=17 | 20..=27 | 30..=35 | 40..=44
    )
}

/// Decode one command-layout list at `offset`.
///
/// A record is the stored index word, `visible`, `action`, `layout`, the two
/// switch words when `visible` is `SWITCH`, and the name text. The
/// `layout` word is checked against the list's expected type, and the action
/// against `CommandActionType`'s vocabulary, so arbitrary bytes cannot pass as
/// a list.
fn decode_layout_list(section: &[u8], offset: usize, expected: u32) -> Result<LayoutList> {
    let count = word_at(section, offset, "command layout count")?;
    if count == 0 || count > MAX_LAYOUT_RECORDS {
        bail!(
            "srpgstudio event: command layout list at {offset:#x} declares {count} records \
             (limit {MAX_LAYOUT_RECORDS}, at least one)"
        );
    }
    let mut cursor = offset + 4;
    let mut records = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let record_at = cursor;
        let index = word_at(section, cursor, "command layout index")?;
        cursor += 4;
        let visible = word_at(section, cursor, "command visible type")?;
        cursor += 4;
        if visible > COMMAND_VISIBLE_MAX {
            bail!(
                "srpgstudio event: command layout record at {record_at:#x} declares visible \
                 type {visible} (CommandVisibleType has 0..={COMMAND_VISIBLE_MAX})"
            );
        }
        let action = word_at(section, cursor, "command action type")?;
        cursor += 4;
        if !command_action_known(action) {
            bail!(
                "srpgstudio event: command layout record at {record_at:#x} declares action \
                 {action}, which CommandActionType does not name"
            );
        }
        let layout = word_at(section, cursor, "command layout type")?;
        cursor += 4;
        if layout != expected {
            bail!(
                "srpgstudio event: command layout record at {record_at:#x} carries layout \
                 type {layout}, not the list's {expected}"
            );
        }
        if index != records.len() as u32 {
            bail!(
                "srpgstudio event: command layout record at {record_at:#x} carries index \
                 {index}, not the list position {}",
                records.len()
            );
        }
        let condition_type = word_at(section, cursor, "command condition type")?;
        cursor += 4;
        let condition = if condition_type != 0 {
            let kind = word_at(section, cursor, "command condition kind")?;
            cursor += 4;
            let number = word_at(section, cursor, "command condition index")?;
            cursor += 4;
            Some((kind, number))
        } else {
            None
        };
        let (name, next) = text_at(section, cursor)?;
        cursor = next;
        records.push(LayoutRecord {
            index,
            visible,
            action,
            layout,
            condition,
            name: name.trim_end_matches('\0').to_string(),
            offset: record_at,
        });
    }
    Ok(LayoutList {
        layout: expected,
        records,
        end: cursor,
    })
}

/// One command-layout run the section scan accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedLayouts {
    /// Offset of the first list's `u32 count` inside the section.
    pub offset: usize,
    /// The five lists in `CommandLayoutType` order.
    pub lists: Vec<LayoutList>,
}

/// Decode the run of five layout lists starting at `offset`.
fn decode_layout_run(section: &[u8], offset: usize) -> Result<Vec<LayoutList>> {
    let mut cursor = offset;
    let mut lists = Vec::with_capacity(COMMAND_LAYOUT_TYPES as usize);
    for expected in 0..COMMAND_LAYOUT_TYPES {
        let list = decode_layout_list(section, cursor, expected)?;
        cursor = list.end;
        lists.push(list);
    }
    Ok(lists)
}

/// Find the five `CommandLayoutType` lists the section carries.
///
/// The native loader reaches them through the data-section class sequence
/// (`0x45CE5A` onward), which the port does not decode; the lists are
/// addressed by structure like the page list. A candidate must yield all five
/// lists in order: non-empty, `layout` equal to the list's position, every
/// action named by `CommandActionType`, every visible type inside
/// `CommandVisibleType`, every name a non-empty UTF-16 text, and the word after
/// the fifth list names a following record (`1..=4096`). `docs/native-api/srpgstudio.md`
/// records the offset this finds in the retail copy and the table it decodes.
pub fn locate_command_layouts(section: &[u8], start: usize) -> Result<LocatedLayouts> {
    for offset in (start..section.len().saturating_sub(16)).step_by(2) {
        let Ok(lists) = decode_layout_run(section, offset) else {
            continue;
        };
        if lists.iter().any(|list| {
            list.records.is_empty() || list.records.iter().any(|record| record.name.is_empty())
        }) {
            continue;
        }
        let end = lists.last().map_or(offset, |list| list.end);
        let next = match section.get(end..end + 4) {
            Some(bytes) => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            None => continue,
        };
        if !(1..=4096).contains(&next) {
            continue;
        }
        return Ok(LocatedLayouts { offset, lists });
    }
    bail!(
        "srpgstudio event: no command layout table in the {}-byte data section (the scan starts \
         at {start:#x}); the copy carries no five-list CommandLayoutType run",
        section.len()
    )
}

/// What the command object answers for one accessor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessorAnswer {
    Number(i32),
    Boolean(bool),
    Text(String),
    /// The native wrapper answers the null object.
    Null,
    /// The accessor takes one index (`getMessage(i)`, `getSelfSwitchId(i)`, …)
    /// and reads it out of a decoded nested list.
    Indexed(IndexedAnswer),
    /// The accessor exists on the type's interface but its value source is not
    /// established; the call fails by name instead of answering a guess.
    Refused(&'static str),
}

/// The indexed accessors of `ICommandChoiceShow`, each reading one element of
/// the `0xD5` choice list (`0x42A7D0..0x42A940`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexedAnswer {
    /// `getMessage(i)`: the element's text (`+0xC`).
    ChoiceMessage,
    /// `getSelfSwitchId(i)`: the element's `+0x10` word.
    ChoiceSelfSwitch,
    /// `getIconResourceHandle(i)`: the element's `+0x18`/`+0x1C` pair.
    ChoiceIcon,
    /// `isChoiceDisplayable(i)`: the element's `+0x20` condition gate; the port
    /// answers `true` for an unconditional element and names the condition
    /// object otherwise.
    ChoiceDisplayable,
}

/// The object `root.getEventCommandObject()` returns for the running command.
///
/// The native handler (`0x427900`) answers the wrapper the command-object table
/// at `[0x503234]+0xC` holds for the running command's type (`0x470DB0`); the
/// table build at `0x46FB80` gives each type its vtable, and slots 7 and up of
/// that vtable are the `ICommand*` accessors whose names the `MyScriptLib`
/// type library declares. [`CommandObject::accessors`] states the measured
/// list per type, and [`CommandObject::answer`] reads the offsets the accessor
/// bodies use. A type whose interface was located but whose accessor bodies
/// were not attributed keeps the names and refuses each value by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandObject {
    pub type_id: u32,
    pub class: &'static CommandClass,
    pub index: u32,
    pub text: String,
    pub label: Option<String>,
    pub words: Vec<u32>,
    /// Every decoded field in read order, including nested lists.
    pub values: Vec<Value>,
}

/// `ICommandMessageShow` (type library tag `0x1F4`): the six accessors of
/// vtable `0x4E012C` slots 7..12.
const MESSAGE_SHOW_ACCESSORS: &[&str] = &[
    "getText",
    "getTextPosValue",
    "getSpeakerType",
    "getUnit",
    "getNpc",
    "getFacialExpressionId",
];

/// `ICommandMessageTerop` (tag `0x258`): the shared six plus
/// `isTeropWindowDisplayable` (vtable `0x4DDA14` slot 13).
const MESSAGE_TEROP_ACCESSORS: &[&str] = &[
    "getText",
    "getTextPosValue",
    "getSpeakerType",
    "getUnit",
    "getNpc",
    "getFacialExpressionId",
    "isTeropWindowDisplayable",
];

/// `ICommandStillMessage` (tag `0x2BC`): the interface declares no derived
/// member; the wrapper (vtable `0x4DDD3C`) still carries the shared accessors.
const STILL_MESSAGE_ACCESSORS: &[&str] = &[
    "getText",
    "getTextPosValue",
    "getSpeakerType",
    "getUnit",
    "getNpc",
    "getFacialExpressionId",
];

/// `ICommandMessageScroll` (tag `0x320`): `getX`, `isCenterShow`,
/// `getSpeedType`, `isStaffRoll` (vtable `0x4DDCD8` slots 7..11).
const MESSAGE_SCROLL_ACCESSORS: &[&str] = &[
    "getText",
    "getX",
    "isCenterShow",
    "getSpeedType",
    "isStaffRoll",
];

/// `ICommandMessageTitle` (tag `0x384`): `getY`, `isBackTarget` and the shared
/// title accessors (vtable `0x4DDA50` slots 7..11).
const MESSAGE_TITLE_ACCESSORS: &[&str] =
    &["getText", "getX", "getY", "isCenterShow", "isBackTarget"];

/// `ICommandInfoWindow` (tag `0x3E8`): `getMessage`, `getInfoType`,
/// `isCenterShow` (vtable `0x4DEED0` slots 7..12).
const INFO_WINDOW_ACCESSORS: &[&str] = &["getMessage", "getInfoType", "isCenterShow"];

/// `ICommandChoiceShow` (tag `0x44C`): the six members of vtable `0x4E03B8`
/// slots 7..13.
const CHOICE_SHOW_ACCESSORS: &[&str] = &[
    "getChoiceCount",
    "getMessage",
    "getSelfSwitchId",
    "getIconResourceHandle",
    "isChoiceDisplayable",
    "isTwoLines",
    "resetSelfSwitches",
];

/// `ICommandBackgroundChange` (tag `0x4B0`), vtable `0x4E0754` slots 7..8.
const BACKGROUND_CHANGE_ACCESSORS: &[&str] =
    &["getBackgroundChangeType", "getBackgroundTransitionType"];

/// `ICommandScriptExecute` (tag `0x514`), vtable `0x4DF718` slots 7..9.
const SCRIPT_EXECUTE_ACCESSORS: &[&str] =
    &["getEventCommandName", "getEventCommandArgument", "getOriginalContent"];

/// `ICommandSaveCall` (tag `0x578`), vtable `0x4DF8F4` slots 7..8.
const SAVE_CALL_ACCESSORS: &[&str] = &["getSaveCallType", "setCompleteSaveFlag"];

/// `ICommandChapterShow` (tag `0x9C4`), vtable `0x4DF8F4` slot 7 and the two
/// text accessors its unit body calls.
const CHAPTER_SHOW_ACCESSORS: &[&str] = &["getChapterName", "getMapName", "isMapInfoRef"];

/// `ICommandGoldChange` (tag `0x5DC`).
const GOLD_CHANGE_ACCESSORS: &[&str] = &["isGraphicsSkip"];
/// `ICommandItemChange` (tag `0x640`).
const ITEM_CHANGE_ACCESSORS: &[&str] = &[
    "getTargetUnit",
    "getTargetItem",
    "getIncreaseValue",
    "isStockChange",
    "isStockSend",
];
/// `ICommandParameterChange` (tag `0x6A4`).
const PARAMETER_CHANGE_ACCESSORS: &[&str] = &["getDopingParameter", "paramaeter"];
/// `ICommandSkillChange` (tag `0x708`).
const SKILL_CHANGE_ACCESSORS: &[&str] = &["getTargetSkill", "skill"];
/// `ICommandHpRecovey` (tag `0x76C`; the type library's spelling).
const HP_RECOVERY_ACCESSORS: &[&str] =
    &["getRecoveryAnime", "getRecoveryValue", "getRecoveryType"];
/// `ICommandDamageHit` (tag `0x7D0`).
const DAMAGE_HIT_ACCESSORS: &[&str] = &[
    "getLaunchUnit",
    "targetUnit",
    "getDamageAnime",
    "getDamageValue",
    "getDamageType",
    "getHit",
    "isMouseDamage",
];
/// `ICommandExperiencePlus` (tag `0x834`).
const EXPERIENCE_PLUS_ACCESSORS: &[&str] = &["getExperienceValue", "getExperiencePlusType"];
/// `ICommandClassChange` (tag `0x898`).
const CLASS_CHANGE_ACCESSORS: &[&str] = &["getTargetClass", "cls"];
/// `ICommandItemUse` (tag `0x8FC`).
const ITEM_USE_ACCESSORS: &[&str] = &["getUseUnit", "getUseItem", "getTargetX", "getTargetY"];
/// `ICommandForceBattle` (tag `0x960`).
const FORCE_BATTLE_ACCESSORS: &[&str] = &[
    "getForceSrc",
    "getForceDest",
    "getBattleType",
    "getSrcForceEntryType",
    "getDestForceEntryType",
    "isExperienceEnabled",
    "getFusionData",
    "fusion",
];
/// `ICommandLocationFocus` (tag `0xA28`).
const LOCATION_FOCUS_ACCESSORS: &[&str] = &["isPosBase"];
/// `ICommandTrophyChange` (tag `0xAF0`).
const TROPHY_CHANGE_ACCESSORS: &[&str] = &["getTrophy", "trophy", "getTrophyTargetType"];
/// `ICommandDurabilityChange` (tag `0xB54`).
const DURABILITY_CHANGE_ACCESSORS: &[&str] = &["getDurability"];
/// `ICommandUnitStateAddition` (tag `0xBB8`).
const UNIT_STATE_ADDITION_ACCESSORS: &[&str] = &["getStateInvocation"];
/// `ICommandUnitSlide` (tag `0xC1C`).
const UNIT_SLIDE_ACCESSORS: &[&str] = &["getDirectionType", "getPixelIndex", "getSlideType"];
/// `ICommandUnitFusion` (tag `0xC80`).
const UNIT_FUSION_ACCESSORS: &[&str] = &["getFusionActionType"];
/// `ICommandUnitMetamorphoze` (tag `0xCE4`).
const UNIT_METAMORPHOZE_ACCESSORS: &[&str] = &[
    "getMetamorphozeData",
    "metamorphoze",
    "getMetamorphozeActionType",
    "getUnitPerformanceType",
];
/// `ICommandUnitAllCommand` (tag `0xDAC`).
const UNIT_ALL_COMMAND_ACCESSORS: &[&str] = &[
    "getFilterFlag",
    "getAnime",
    "getAnimePlayType",
    "animePlayType",
    "isDataCondition",
    "getSubEventCommandObject",
    "object",
    "getSubEventCommandType",
    "getRangeType",
    "getRangeValue",
];
/// `ICommandMapPosChoose` (tag `0xE10`).
const MAP_POS_CHOOSE_ACCESSORS: &[&str] = &[
    "isSelfAllowed",
    "isUnitOnlyMode",
    "getPosChooseType",
    "isTerrainGroupCondition",
    "getBaseUnit",
    "setXToVariable",
    "setYToVariable",
    "setUnitIdToVariable",
    "unitId",
    "isCancelDisabled",
    "isWindowDisplayable",
    "isQuestionDisplayable",
];
/// `ICommandMapPosOperation` (tag `0xE74`).
const MAP_POS_OPERATION_ACCESSORS: &[&str] =
    &["isTransparentChip", "getMapPosOperationType", "getMapAnime"];
/// `ICommandBonusChange` (tag `0xA8C`): the type library declares no member.
const BONUS_CHANGE_ACCESSORS: &[&str] = &[];

/// The types the wrapper lookup at `0x470DB0` answers an object for: the table
/// build at `0x46FB80` installs one wrapper per entry, and a type with no entry
/// answers null (`0x427941..0x427951`).
pub const WRAPPER_TYPES: &[u32] = &[
    0, 2, 3, 100, 101, 102, 103, 203, 501, 506, 1003, 1100, 1101, 1102, 1103, 1200, 1201,
    1202, 1203, 1300, 1301, 1400, 1402, 1501, 1502, 1600, 1601, 1603, 1604, 1606, 1607,
    1608, 1609, 1700, 1701, 1800,
];

impl CommandObject {
    /// Build the object from a decoded command record.
    pub fn from_record(record: &CommandRecord) -> CommandObject {
        CommandObject {
            type_id: record.type_id,
            class: record.class,
            index: record.index,
            text: record
                .texts()
                .first()
                .map_or_else(String::new, |text| text.to_string()),
            label: record.label.clone(),
            words: record.words(),
            values: record.values.clone(),
        }
    }

    /// Whether the native wrapper lookup answers an object for this type.
    ///
    /// A type outside [`WRAPPER_TYPES`] answers null from
    /// `root.getEventCommandObject()` (`0x470DB0` has no case for it), which is
    /// not a refusal: the script sees the null the engine answers.
    pub fn has_wrapper(&self) -> bool {
        WRAPPER_TYPES.contains(&self.type_id)
    }

    /// The accessors the command's interface declares.
    ///
    /// The names come from the `MyScriptLib` type library (the `ICommand*`
    /// name tables) and the wrapper vtables the table build at `0x46FB80`
    /// installs; a type with no wrapper in the `0x470DB0` lookup answers the
    /// empty set (the native handler answers null for it).
    pub fn accessors(&self) -> &'static [&'static str] {
        match self.type_id {
            MESSAGE_SHOW => MESSAGE_SHOW_ACCESSORS,
            2 => MESSAGE_TEROP_ACCESSORS,
            3 => STILL_MESSAGE_ACCESSORS,
            100 => MESSAGE_SCROLL_ACCESSORS,
            101 => MESSAGE_TITLE_ACCESSORS,
            102 => INFO_WINDOW_ACCESSORS,
            103 => CHOICE_SHOW_ACCESSORS,
            203 => BACKGROUND_CHANGE_ACCESSORS,
            501 => SCRIPT_EXECUTE_ACCESSORS,
            506 => SAVE_CALL_ACCESSORS,
            1100 => GOLD_CHANGE_ACCESSORS,
            1101 => ITEM_CHANGE_ACCESSORS,
            1102 => PARAMETER_CHANGE_ACCESSORS,
            1103 => SKILL_CHANGE_ACCESSORS,
            1200 => HP_RECOVERY_ACCESSORS,
            1201 => DAMAGE_HIT_ACCESSORS,
            1202 => EXPERIENCE_PLUS_ACCESSORS,
            1203 => CLASS_CHANGE_ACCESSORS,
            1300 => ITEM_USE_ACCESSORS,
            1301 => FORCE_BATTLE_ACCESSORS,
            1400 => CHAPTER_SHOW_ACCESSORS,
            1402 => LOCATION_FOCUS_ACCESSORS,
            1600 => BONUS_CHANGE_ACCESSORS,
            1601 => TROPHY_CHANGE_ACCESSORS,
            1603 => DURABILITY_CHANGE_ACCESSORS,
            1604 => UNIT_STATE_ADDITION_ACCESSORS,
            1606 => UNIT_SLIDE_ACCESSORS,
            1607 => UNIT_FUSION_ACCESSORS,
            1608 => UNIT_METAMORPHOZE_ACCESSORS,
            1609 => UNIT_ALL_COMMAND_ACCESSORS,
            1700 => MAP_POS_CHOOSE_ACCESSORS,
            1701 => MAP_POS_OPERATION_ACCESSORS,
            _ => &[],
        }
    }

    /// The decoded text fields in read order.
    pub fn texts(&self) -> Vec<&str> {        self.values
            .iter()
            .filter_map(|value| match value {
                Value::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The first decoded nested list, when the type carries one.
    pub fn first_list(&self) -> Option<&[Vec<Value>]> {
        self.values.iter().find_map(|value| match value {
            Value::List(items) => Some(items.as_slice()),
            _ => None,
        })
    }

    /// Answer one accessor.
    pub fn answer(&self, name: &str) -> AccessorAnswer {
        if !self.accessors().contains(&name) {
            return AccessorAnswer::Refused(
                "the accessor is not one the type's interface declares",
            );
        }
        let word = |index: usize| -> i32 { self.words.get(index).map_or(0, |word| *word as i32) };
        let texts = self.texts();
        let text = |index: usize| -> String {
            texts.get(index).map_or_else(String::new, |text| text.to_string())
        };
        match (self.type_id, name) {
            // `0x429A30`: the command object's `+0xC`.
            (MESSAGE_SHOW, "getText") | (2, "getText") | (3, "getText") | (100, "getText")
            | (101, "getText") => {
                AccessorAnswer::Text(self.text.trim_end_matches('\0').to_string())
            }
            // `0x429A60`: `+0x10`.
            (MESSAGE_SHOW, "getTextPosValue") => AccessorAnswer::Number(word(0)),
            // `0x429A90`: `+0x14`.
            (MESSAGE_SHOW, "getSpeakerType") => AccessorAnswer::Number(word(1)),
            // `0x429BA0`: `+0x1C`.
            (MESSAGE_SHOW, "getFacialExpressionId") => AccessorAnswer::Number(word(3)),
            // `0x429AC0`: null unless the speaker type selects a unit, then the
            // unit table at `+0x18`/`+0x20` the port does not decode.
            (MESSAGE_SHOW, "getUnit") => {
                if word(1) != 0 {
                    AccessorAnswer::Null
                } else {
                    AccessorAnswer::Refused(
                        "the record names a unit and the port decodes no unit table",
                    )
                }
            }
            // `0x429B30`: null unless the speaker type selects an NPC.
            (MESSAGE_SHOW, "getNpc") => {
                if word(1) != 1 {
                    AccessorAnswer::Null
                } else {
                    AccessorAnswer::Refused(
                        "the record names an NPC and the port decodes no NPC table",
                    )
                }
            }
            // Terop (vtable `0x4DDA14`): the shared text, the position word at
            // `0x429A90` (`+0x14`), the facial id at `0x429BA0` (`+0x1C`) and
            // `isTeropWindowDisplayable` at `0x429DD0` (`+0x18`, the fifth
            // stream word).
            (2, "getTextPosValue") => AccessorAnswer::Number(word(1)),
            (2, "getFacialExpressionId") => AccessorAnswer::Number(word(2)),
            (2, "isTeropWindowDisplayable") => AccessorAnswer::Boolean(word(4) != 0),
            (2, "getSpeakerType") | (3, "getSpeakerType") | (2, "getUnit") | (2, "getNpc")
            | (3, "getUnit") | (3, "getNpc") | (3, "getFacialExpressionId")
            | (3, "getTextPosValue") => AccessorAnswer::Refused(
                "the accessor's field attribution is not established for this message class",
            ),
            // Scroll (vtable `0x4DDCD8`): `getX` `+0x10`, `isCenterShow` `+0x14`,
            // `getSpeedType` `+0x18`, `isStaffRoll` `+0x1C`.
            (100, "getX") => AccessorAnswer::Number(word(0)),
            (100, "isCenterShow") => AccessorAnswer::Boolean(word(1) != 0),
            (100, "getSpeedType") => AccessorAnswer::Number(word(2)),
            (100, "isStaffRoll") => AccessorAnswer::Boolean(word(3) != 0),
            // Title (vtable `0x4DDA50`): the text, then the words `+0x18`,
            // `+0x10`, `+0x14`; `isCenterShow` reads `+0x18` (`0x429F80`),
            // `getX`/`getY` the next two (`0x429A60`/`0x429A90`).
            (101, "isCenterShow") => AccessorAnswer::Boolean(word(0) != 0),
            (101, "getX") => AccessorAnswer::Number(word(1)),
            (101, "getY") => AccessorAnswer::Number(word(2)),
            (101, "isBackTarget") => AccessorAnswer::Refused(
                "the accessor's body (vtable 0x4DDA50 slot 11) was not read",
            ),
            // InfoWindow (vtable `0x4DEED0`): `getMessage` `0x42A750` reads the
            // text `+0x10`; `getInfoType` `0x429FE0` reads `+0xC`;
            // `isCenterShow` `0x429F50` tests `+0x1C`.
            (102, "getMessage") => AccessorAnswer::Text(text(0).trim_end_matches('\0').to_string()),
            (102, "getInfoType") => AccessorAnswer::Number(word(0)),
            (102, "isCenterShow") => AccessorAnswer::Boolean(word(3) != 0),
            // ChoiceShow (vtable `0x4E03B8`).
            (103, "getChoiceCount") => AccessorAnswer::Number(
                self.first_list().map_or(0, |items| items.len() as i32),
            ),
            (103, "getMessage") => AccessorAnswer::Indexed(IndexedAnswer::ChoiceMessage),
            (103, "getSelfSwitchId") => AccessorAnswer::Indexed(IndexedAnswer::ChoiceSelfSwitch),
            (103, "getIconResourceHandle") => AccessorAnswer::Indexed(IndexedAnswer::ChoiceIcon),
            (103, "isChoiceDisplayable") => {
                AccessorAnswer::Indexed(IndexedAnswer::ChoiceDisplayable)
            }
            (103, "isTwoLines") => AccessorAnswer::Boolean(word(0) == 2),
            (103, "resetSelfSwitches") => AccessorAnswer::Null,
            // BackgroundChange: `getBackgroundChangeType` `0x429DD0` reads
            // `+0x18`, `getBackgroundTransitionType` `0x429BA0` reads `+0x1C`.
            (203, "getBackgroundChangeType") => AccessorAnswer::Number(word(2)),
            (203, "getBackgroundTransitionType") => AccessorAnswer::Number(word(3)),
            // ScriptExecute: `getEventCommandName` (`0x42A0C0`) answers the
            // `+0x10` text, `getEventCommandArgument` (`0x42A100`) the `+0x14`
            // one; the content object's `0x47C2F0` body is decoded as a block.
            (501, "getEventCommandName") => {
                AccessorAnswer::Text(text(0).trim_end_matches('\0').to_string())
            }
            (501, "getEventCommandArgument") => {
                AccessorAnswer::Text(text(1).trim_end_matches('\0').to_string())
            }
            (501, "getOriginalContent") => AccessorAnswer::Refused(
                "the content object behind the `0x47C2F0` block is not built; \
                 `_configureOriginalEventCommand` registers no command in this copy",
            ),
            // SaveCall: `getSaveCallType` reads `+0xC`; the setter is a no-op on
            // the port's screen state.
            (506, "getSaveCallType") => AccessorAnswer::Number(word(0)),
            (506, "setCompleteSaveFlag") => AccessorAnswer::Null,
            // ChapterShow: `+0xC` is the map-info reference word, then the two
            // texts `+0x10`/`+0x14`.
            (1400, "getChapterName") => {
                AccessorAnswer::Text(text(0).trim_end_matches('\0').to_string())
            }
            (1400, "getMapName") => {
                AccessorAnswer::Text(text(1).trim_end_matches('\0').to_string())
            }
            (1400, "isMapInfoRef") => AccessorAnswer::Boolean(word(0) != 0),
            (_, other) => AccessorAnswer::Refused(if other.is_empty() {
                "the accessor has no recorded shape"
            } else {
                "the accessor's value source is not established"
            }),
        }
    }
}

/// The decrypted data section: key copy, leading word and the loaders' cursor.
///
/// The native hand-off (`0x45CE23`..`0x45CE57`) copies the first 16 bytes to
/// `[0x503270]`, reads one `u32`, skips one more word when that value is `0xFF`,
/// and hands the cursor to the per-class loaders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSection {
    bytes: Vec<u8>,
    material: [u8; crate::crypto::KEY_LEN],
    lead: u32,
    cursor: usize,
}

impl DataSection {
    /// Read the section header and check its self-proof.
    ///
    /// The first 16 bytes are the material `system.dat[8..24]` carries, so a
    /// mismatch means the key or the region boundary is wrong. Failures name
    /// both values instead of decoding a keystream.
    pub fn open(bytes: Vec<u8>, material: &[u8; crate::crypto::KEY_LEN]) -> Result<DataSection> {
        let head = bytes
            .get(..LEAD_OFFSET + 4)
            .with_context(|| format!("srpgstudio event: the data section is {} bytes, too short for its {LEAD_OFFSET:#x}-byte key copy and leading word", bytes.len()))?;
        let mut copy = [0u8; crate::crypto::KEY_LEN];
        copy.copy_from_slice(&head[..crate::crypto::KEY_LEN]);
        if &copy != material {
            bail!(
                "srpgstudio event: the data section starts with {} instead of the key material \
                 {} of system.dat[8..24]; the `_dynamic` key or the region boundary is wrong",
                hex(&copy),
                hex(material)
            );
        }
        let lead = word_at(&bytes, LEAD_OFFSET, "leading word")?;
        let cursor = if lead == LEAD_SKIP {
            LEAD_OFFSET + 8
        } else {
            LEAD_OFFSET + 4
        };
        if cursor > bytes.len() {
            bail!(
                "srpgstudio event: the {}-byte data section cannot hold its {cursor:#x}-byte \
                 hand-off (leading word {lead})",
                bytes.len()
            );
        }
        Ok(DataSection {
            bytes,
            material: copy,
            lead,
            cursor,
        })
    }

    /// The plaintext of the whole section.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The 16-byte key copy at `0x00`.
    pub fn material(&self) -> &[u8; crate::crypto::KEY_LEN] {
        &self.material
    }

    /// The leading word; its meaning is open (`238` in this copy), but `0xFF`
    /// selects the extra skipped word.
    pub fn lead(&self) -> u32 {
        self.lead
    }

    /// Where the per-class loaders start (`0x14`, or `0x18` after a `0xFF` lead).
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Decode the class list the loaders reach first, keyed by `type_id`.
    pub fn command_list(&self, type_id: u32, tag: u32) -> Result<RecordList> {
        decode_record_list(&self.bytes, self.cursor, type_id, tag)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a command's class body answered on one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The value `enterEventCommandCycle` returned.
    Enter(bool),
    /// A `MoveResult` code `moveEventCommandCycle` returned.
    Move(i32),
}

/// One frame the machine produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// The current command ran one cycle call.
    Ran {
        /// Record index of the command inside its list.
        record: usize,
        /// Command type the list was keyed by.
        type_id: u32,
        /// The cycle method that ran.
        phase: Phase,
        /// What the class body answered.
        answer: Answer,
        /// Move calls the command has taken so far.
        moves: u32,
    },
    /// The current command is EXE-side (its script container is `null`) and ran
    /// its native enter in this frame; the effect is the caller's to apply.
    ///
    /// The native driver runs such a command in the enter pass and continues to
    /// the next command in the same pass, so the machine has already advanced
    /// (or ended) when this frame is returned.
    Native {
        /// Record index of the command inside its list.
        record: usize,
        /// Command type the list was keyed by.
        type_id: u32,
        /// What the native body did.
        effect: NativeEffect,
    },
    /// No command is left: the list ended and the session has no event work.
    End,
}

/// One effect a command body applied.
///
/// The machine produces these while it evaluates a command; the caller applies
/// the ones it carries state for (message text, background cell, self switch,
/// media manager call, scene) and records the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// A message-class command displayed its line.
    Message {
        class: &'static str,
        text: String,
        /// `getTextPosValue` (`MessagePos`).
        position: u32,
        /// `getSpeakerType`.
        speaker: u32,
        /// `getFacialExpressionId`.
        facial: u32,
    },
    /// `MessageScroll` opened its scrolling text view.
    MessageScroll {
        text: String,
        x: i32,
        speed: u32,
        centered: bool,
        staff_roll: bool,
    },
    /// `MessageTitle` displayed its centered title text.
    Title {
        text: String,
        x: i32,
        y: i32,
        centered: bool,
    },
    /// `InfoWindow` opened its message window.
    InfoWindow {
        text: String,
        info_type: u32,
        centered: bool,
    },
    /// `ChapterShow` displayed its chapter and map names.
    Chapter {
        chapter: String,
        map: String,
        map_info_ref: bool,
    },
    /// `SaveCall` opened the load/save screen for its save type.
    Save { save_type: u32 },
    /// `MessageErase` cleared the message window.
    EraseMessage,
    /// `ChoiceShow` cleared the previous self switches before offering choices.
    ResetSelfSwitches,
    /// One self switch was set (the stock body calls `root.setSelfSwitch`).
    SelfSwitch { index: u32, value: bool },
    /// `BackgroundChange` started a background change.
    Background { change: u32, transition: u32 },
    /// `ChoiceShow` offered its choices.
    Choice { items: Vec<ChoiceItem> },
    /// A media manager call.
    Sound(SoundEffect),
    /// A scene-change command named its scene type.
    Scene { scene: u32 },
    /// `VICTORYMAP` wrote its three session cells.
    VictoryMap {
        next_map_id: u32,
        rest_save_type: u32,
        map_victory_displayable: u32,
    },
    /// A command whose class body the port carries as decoded cells; the
    /// class's own view/interaction is the host's (the map walker priced it).
    Command {
        class: &'static str,
        words: Vec<u32>,
    },
}

/// One choice of a `ChoiceShow` command: the `0xD5` record's cells
/// (`0x47D850`; accessors `0x42A7D0..0x42A940`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceItem {
    /// `getMessage(i)`: the element's text `+0xC`.
    pub text: String,
    /// `getSelfSwitchId(i)`: the element's `+0x10` word.
    pub self_switch: u32,
    /// `getIconResourceHandle(i)`: the element's `+0x18`/`+0x1C` pair.
    pub icon: (u32, u32),
    /// `isChoiceDisplayable(i)`: false when the element carries a condition
    /// (`+0x20` non-zero), whose object the port does not decode.
    pub displayable: bool,
}

/// What a script class body is doing, as the machine drives it.
#[derive(Debug, Clone)]
enum Body {
    /// A message/title/info/chapter/save command: the effect ran at enter and
    /// the command ends on the player's select edge (the stock bodies wait on
    /// their view's `move*` call, which ends on `InputControl.isSelectAction`
    /// or the screen's close).
    Message,
    /// `ChoiceShow`: the choices are offered at enter and the command ends on a
    /// selection, which sets the chosen self switch.
    Choice(Vec<ChoiceItem>),
    /// A body that applies its effect at enter and ends on its first move.
    OneMove,
    /// `ScriptExecute` with no registered custom command: the stock body's
    /// `_checkEventCommand` answers false, so the command does not enter.
    NotEnter,
}

impl Body {
    fn for_record(record: &CommandRecord) -> Body {
        match record.type_id {
            0 | 2 | 3 | 100 | 101 | 102 | 1400 | 506 => Body::Message,
            103 => Body::Choice(choice_items(record)),
            501 => Body::NotEnter,
            _ => Body::OneMove,
        }
    }
}

/// The choices of a `ChoiceShow` record.
fn choice_items(record: &CommandRecord) -> Vec<ChoiceItem> {
    let lists = record.lists();
    let Some(items) = lists.first() else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| {
            let text = item.iter().find_map(|value| match value {
                Value::Text(text) => Some(text.trim_end_matches('\0').to_string()),
                _ => None,
            });
            let words: Vec<u32> = item
                .iter()
                .filter_map(|value| match value {
                    Value::Word(word) => Some(*word),
                    _ => None,
                })
                .collect();
            ChoiceItem {
                text: text.unwrap_or_default(),
                self_switch: words.first().copied().unwrap_or(0),
                icon: (
                    words.get(1).copied().unwrap_or(0),
                    words.get(2).copied().unwrap_or(0),
                ),
                displayable: words.get(3).copied().unwrap_or(0) == 0,
            }
        })
        .collect()
}

/// The effect a script class body applies at its enter call.
fn enter_effects(record: &CommandRecord) -> Vec<Effect> {
    let class = record.class.class;
    let texts = record.texts();
    let text = || {
        texts
            .first()
            .map_or_else(String::new, |text| text.trim_end_matches('\0').to_string())
    };
    let text_at = |index: usize| {
        texts
            .get(index)
            .map_or_else(String::new, |text| text.trim_end_matches('\0').to_string())
    };
    let words = record.words();
    let word = |index: usize| words.get(index).copied().unwrap_or(0);
    match record.type_id {
        0 => vec![Effect::Message {
            class,
            text: text(),
            position: word(0),
            speaker: word(1),
            facial: word(3),
        }],
        2 => vec![Effect::Message {
            class,
            text: text(),
            position: word(1),
            speaker: word(0),
            facial: word(2),
        }],
        3 => vec![Effect::Message {
            class,
            text: text(),
            position: 2,
            speaker: word(0),
            facial: word(1),
        }],
        100 => vec![Effect::MessageScroll {
            text: text(),
            x: word(0) as i32,
            speed: word(2),
            centered: word(1) != 0,
            staff_roll: word(3) != 0,
        }],
        101 => vec![Effect::Title {
            text: text(),
            x: word(1) as i32,
            y: word(2) as i32,
            centered: word(0) != 0,
        }],
        102 => vec![Effect::InfoWindow {
            text: text(),
            info_type: word(0),
            centered: word(3) != 0,
        }],
        103 => vec![
            Effect::ResetSelfSwitches,
            Effect::Choice {
                items: choice_items(record),
            },
        ],
        203 => vec![Effect::Background {
            change: word(2),
            transition: word(3),
        }],
        506 => vec![Effect::Save { save_type: word(0) }],
        1400 => vec![Effect::Chapter {
            chapter: text_at(0),
            map: text_at(1),
            map_info_ref: word(0) != 0,
        }],
        _ => vec![Effect::Command {
            class,
            words,
        }],
    }
}

impl From<NativeEffect> for Effect {
    fn from(effect: NativeEffect) -> Effect {
        match effect {
            NativeEffect::VictoryMap {
                next_map_id,
                rest_save_type,
                map_victory_displayable,
            } => Effect::VictoryMap {
                next_map_id,
                rest_save_type,
                map_victory_displayable,
            },
            NativeEffect::EraseMessage => Effect::EraseMessage,
            NativeEffect::Screen { class, words }
            | NativeEffect::Graphics { class, words }
            | NativeEffect::Command { class, words } => Effect::Command { class, words },
            NativeEffect::Sound(sound) => Effect::Sound(sound),
            NativeEffect::Scene { scene } => Effect::Scene { scene },
            NativeEffect::Wait { frames } => Effect::Command {
                class: "WaitAction",
                words: vec![frames],
            },
            NativeEffect::Switch { words } => Effect::Command {
                class: "SwitchAction",
                words,
            },
            NativeEffect::Variable { words } => Effect::Command {
                class: "VariableAction",
                words,
            },
            NativeEffect::EventSkip { word } => Effect::Command {
                class: "EventSkip",
                words: vec![word],
            },
        }
    }
}

/// The engine's frame order is one enter or one move call per command
/// (`ScriptCall_Enter`/`ScriptCall_Move` are the engine's own hooks for it),
/// with the command's class body answering and the next command starting at the
/// boundary. The machine holds no clock and no randomness, so one list and one
/// answer sequence always produce one frame trace.
///
/// A script class body is the host-side implementation of its stock cycle
/// (`eventcommand\eventcommand-*.js`): the enter call reads the typed command
/// object and applies the class's effect, and the move call is the wait the
/// class's view performs. A command the store ships no class for runs its
/// native cycle ([`NativeCycle`]) in one [`Frame::Native`] step, because the
/// native driver runs those commands in its own enter pass and gives them no
/// per-frame move; a `WaitAction` is the one native command that keeps a frame
/// count.
#[derive(Debug)]
pub struct Machine {
    commands: Vec<CommandRecord>,
    program: usize,
    cycle: Option<Running>,
    frames: u64,
    /// The effects the commands applied, in frame order.
    effects: Vec<Effect>,
    /// The record the machine stopped on because its class has no measured
    /// cycle (the `unread` tail classes).
    halted: Option<usize>,
}

/// The cycle behind the current command.
#[derive(Debug)]
enum Running {
    /// A script class of the store, driven one call per frame.
    Script { cycle: Cycle, body: Body },
    /// The EXE-side implementation, which executes in one enter step.
    Native(NativeCycle),
    /// `WaitAction`: the native frame count, ticked one move per frame.
    Wait { frames: u32, moves: u32 },
}

/// The running cycle of one record, or `None` when its class body is only
/// priced (the `unread` tail) and has no measured cycle.
fn running_of(record: &CommandRecord) -> Result<Option<Running>> {
    if record.class.unread.is_some() {
        return Ok(None);
    }
    match (record.class.cycle, record.class.native) {
        (Some(name), _) => {
            let cycle = Cycle::start(name)?;
            let body = Body::for_record(record);
            Ok(Some(Running::Script { cycle, body }))
        }
        (None, Some(NativeCycle::Wait)) => {
            let frames = record.words().first().copied().unwrap_or(0).clamp(1, MAX_WAIT_FRAMES);
            Ok(Some(Running::Wait { frames, moves: 0 }))
        }
        (None, Some(native)) => Ok(Some(Running::Native(native))),
        (None, None) => Ok(None),
    }
}

/// What one step call decided while it held the cycle borrow.
enum Step {
    /// Run the EXE-side cycle in this step.
    Native(NativeCycle),
    /// Tick the native wait.
    Wait { code: i32, moves: u32 },
    /// Enter (or not enter) the script class body.
    Enter(bool),
    /// Move the script class body; a chosen self switch is applied first.
    Move {
        code: i32,
        self_switch: Option<u32>,
    },
    /// Nothing left to run.
    End,
}

impl Machine {
    /// Start the machine on `list`, entering its first command.
    ///
    /// Fails by name when neither the store ships a class for the command's
    /// cycle nor a native cycle was established, so a list of such commands
    /// never pretends to run.
    pub fn new(list: RecordList) -> Result<Machine> {
        if list.records.is_empty() {
            return Ok(Machine {
                commands: list.records,
                program: 0,
                cycle: None,
                frames: 0,
                effects: Vec::new(),
                halted: None,
            });
        }
        let Some(running) = running_of(&list.records[0])? else {
            bail!(
                "srpgstudio event: {} has no measured cycle among the {} event commands this \
                 copy ships and no read native cycle, so its cycle is not established (type \
                 {}){}",
                list.class.class,
                EVENT_COMMANDS.len(),
                list.type_id,
                list.records[0]
                    .class
                    .unread
                    .map_or_else(String::new, |reason| format!(": {reason}"))
            );
        };
        Ok(Machine {
            commands: list.records,
            program: 0,
            cycle: Some(running),
            frames: 0,
            effects: Vec::new(),
            halted: None,
        })
    }

    /// Start the machine on one page's tagged command list.
    ///
    /// Each record's class comes from its own type tag. A record whose class
    /// body is only priced (the `unread` tail) does not stop the page from
    /// starting: the machine runs up to it and reports it through
    /// [`Machine::halted`]. That also holds for the first record, which then
    /// leaves the page with no cycle and an immediate halt.
    pub fn new_page(page: Page) -> Result<Machine> {
        let mut machine = Machine {
            commands: page.commands,
            program: 0,
            cycle: None,
            frames: 0,
            effects: Vec::new(),
            halted: None,
        };
        if let Some(first) = machine.commands.first() {
            match running_of(first)? {
                Some(running) => machine.cycle = Some(running),
                None => machine.halted = Some(0),
            }
        }
        Ok(machine)
    }

    /// The commands this machine runs.
    pub fn commands(&self) -> &[CommandRecord] {
        &self.commands
    }

    /// The command to run now, or `None` when the list ended.
    pub fn current(&self) -> Option<&CommandRecord> {
        self.cycle.as_ref().and(self.commands.get(self.program))
    }

    /// The record the machine stopped on because it has no measured cycle.
    pub fn halted(&self) -> Option<&CommandRecord> {
        self.halted.and_then(|program| self.commands.get(program))
    }

    /// The cycle method the current command is in.
    pub fn phase(&self) -> Phase {
        match self.cycle.as_ref() {
            Some(Running::Script { cycle, .. }) => cycle.phase(),
            // The native body runs whole in its enter pass.
            Some(Running::Native(_)) => Phase::Enter,
            Some(Running::Wait { .. }) => Phase::Move,
            None => Phase::Done,
        }
    }

    /// Whether the list ended.
    pub fn finished(&self) -> bool {
        self.cycle.is_none()
    }

    /// Frames produced so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Take the effects the frames since the last call applied.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// Run one frame with the player's select edge only.
    pub fn step(&mut self) -> Result<Frame> {
        self.step_with_choice(false, None)
    }

    /// [`Self::step`] with the frame's select edge.
    ///
    /// `confirmed` is the running frame's `InputControl.isSelectAction` — the
    /// action word's BTN1 entry, which the engine sets only on the up→down
    /// transition (`singleton\singleton-inputcontrol.js` `isSelectAction` →
    /// `root.isInputAction(InputType.BTN1)`). It ends a message-like command
    /// that has been waiting (`MessageView.moveMessageView` →
    /// `moveMessageAnalyzer`, whose wait state leaves on that edge).
    pub fn step_with_confirm(&mut self, confirmed: bool) -> Result<Frame> {
        self.step_with_choice(confirmed, None)
    }

    /// [`Self::step_with_confirm`] with a choice selection.
    ///
    /// `selection` is the index the player picked in a `ChoiceShow` list; the
    /// stock body's `_selectItem` calls `root.setSelfSwitch(id, true)` for that
    /// element, which the machine applies as an [`Effect::SelfSwitch`].
    pub fn step_with_choice(&mut self, confirmed: bool, selection: Option<u32>) -> Result<Frame> {
        let Some(record) = self.current() else {
            return Ok(Frame::End);
        };
        let record_index = self.program;
        let type_id = record.type_id;
        let action = match self.cycle.as_mut() {
            Some(Running::Native(native)) => Step::Native(*native),
            Some(Running::Wait { frames, moves }) => {
                *moves += 1;
                let code = if *frames > 1 {
                    *frames -= 1;
                    MOVE_CONTINUE
                } else {
                    MOVE_END
                };
                Step::Wait {
                    code,
                    moves: *moves,
                }
            }
            Some(Running::Script { cycle, body }) => match cycle.phase() {
                Phase::Enter => Step::Enter(!matches!(body, Body::NotEnter)),
                Phase::Move => match body {
                    Body::Message => Step::Move {
                        code: if confirmed { MOVE_END } else { MOVE_CONTINUE },
                        self_switch: None,
                    },
                    Body::Choice(items) => match selection {
                        Some(index) if (index as usize) < items.len() => Step::Move {
                            code: MOVE_END,
                            self_switch: Some(items[index as usize].self_switch),
                        },
                        _ => Step::Move {
                            code: MOVE_CONTINUE,
                            self_switch: None,
                        },
                    },
                    Body::OneMove | Body::NotEnter => Step::Move {
                        code: MOVE_END,
                        self_switch: None,
                    },
                },
                Phase::Done => Step::End,
            },
            None => Step::End,
        };
        match action {
            Step::Native(native) => {
                let effect = native.effect(&self.commands[record_index])?;
                self.frames += 1;
                self.effects.push(effect.clone().into());
                self.advance()?;
                Ok(Frame::Native {
                    record: record_index,
                    type_id,
                    effect,
                })
            }
            Step::Wait { code, moves } => {
                self.frames += 1;
                if code != MOVE_CONTINUE {
                    self.advance()?;
                }
                Ok(Frame::Ran {
                    record: record_index,
                    type_id,
                    phase: Phase::Move,
                    answer: Answer::Move(code),
                    moves,
                })
            }
            Step::Enter(entered) => {
                if entered {
                    let effects = enter_effects(&self.commands[record_index]);
                    self.effects.extend(effects);
                }
                self.frame(Answer::Enter(entered))
            }
            Step::Move {
                code,
                self_switch,
            } => {
                if let Some(index) = self_switch {
                    self.effects.push(Effect::SelfSwitch { index, value: true });
                }
                self.frame(Answer::Move(code))
            }
            Step::End => Ok(Frame::End),
        }
    }

    /// Move past the current command once its cycle ended or its native body
    /// ran, and start the next record's cycle.
    fn advance(&mut self) -> Result<()> {
        self.program += 1;
        self.cycle = match self.commands.get(self.program) {
            None => None,
            Some(next) => match running_of(next)? {
                Some(running) => Some(running),
                None => {
                    self.halted = Some(self.program);
                    None
                }
            },
        };
        Ok(())
    }

    /// The record whose view the event layer draws this frame.
    ///
    /// The enter call builds the view (`MessageShowEventCommand`'s
    /// `_messageView`), so a record still entering has no view, and a record
    /// whose cycle ended is no longer current. The window's own hidden flag
    /// (`MessageViewControl`) is read by the caller, which owns the script
    /// realm.
    pub fn drawn(&self) -> Option<&CommandRecord> {
        (self.phase() == Phase::Move)
            .then(|| self.current())
            .flatten()
    }

    /// Run one cycle call with what the class body answered.
    ///
    /// This is the external-answer path: a caller that evaluates the class
    /// bodies itself hands the answer to the machine. An answer whose phase
    /// does not match the cycle fails by name, and so does a `MoveResult`
    /// outside the engine's vocabulary (both in [`Cycle`]). Once the list ended
    /// the answer is unused and the frame is [`Frame::End`], so a caller can
    /// keep stepping a finished machine.
    pub fn frame(&mut self, answer: Answer) -> Result<Frame> {
        if self.cycle.is_none() {
            return Ok(Frame::End);
        }
        let record = self.program;
        let type_id = self.commands[record].type_id;
        let (phase, moves) = {
            let Some(Running::Script { cycle, .. }) = self.cycle.as_mut() else {
                bail!(
                    "srpgstudio event: record {record} of the {}-command list is EXE-side or a \
                     native wait and takes no ScriptCall answer ({answer:?})",
                    self.commands.len()
                );
            };
            let phase = cycle.phase();
            match (phase, answer) {
                (Phase::Enter, Answer::Enter(entered)) => cycle.entered(entered)?,
                (Phase::Move, Answer::Move(code)) => cycle.moved(code)?,
                (phase, answer) => bail!(
                    "srpgstudio event: record {record} of the {}-command list answered \
                     {answer:?} while its cycle is in {phase:?}",
                    self.commands.len()
                ),
            }
            (phase, cycle.moves())
        };
        self.frames += 1;
        if self
            .cycle
            .as_ref()
            .is_some_and(|cycle| matches!(cycle, Running::Script { cycle, .. } if cycle.phase() == Phase::Done))
        {
            self.advance()?;
        }
        Ok(Frame::Ran {
            record,
            type_id,
            phase,
            answer,
            moves,
        })
    }

    /// Run up to `budget` frames, then report [`Frame::End`] if the list ended.
    ///
    /// This is the boot loop's shape: the caller charges the frames to its tick
    /// and hands the host back when the budget runs out.
    pub fn run(
        &mut self,
        answers: &mut impl FnMut(&CommandRecord, Phase) -> Result<Answer>,
        budget: u32,
    ) -> Result<Vec<Frame>> {
        let mut frames = Vec::new();
        let mut spent = 0u32;
        while spent < budget && !self.finished() {
            let answer = {
                let record = self.current().expect("a live cycle has a record");
                answers(record, self.phase())?
            };
            frames.push(self.frame(answer)?);
            spent += 1;
        }
        if self.finished() {
            frames.push(Frame::End);
        }
        Ok(frames)
    }
}

/// The line the event layer's message window draws for `record`.
///
/// A message-class record carries its text at the command object's `+0xC`
/// (`MessageShow`, `MessageTerop`, `StillMessage`, `MessageScroll`) or at
/// `+0x10` (`MessageTitle`, `InfoWindow`); [`CommandObject::answer`] reads the
/// same cells. The stored NUL the retail lines carry is trimmed. Any other
/// class, or an empty line, draws no message text — a class whose view the port
/// does not build draws nothing rather than a borrowed line.
pub fn message_text(record: &CommandRecord) -> Option<&str> {
    if !matches!(record.type_id, 0 | 2 | 3 | 100 | 101 | 102) {
        return None;
    }
    let text = record.texts().first()?.trim_end_matches('\0');
    (!text.is_empty()).then_some(text)
}
