// SPDX-License-Identifier: MPL-2.0
//! Host-surface inventory and dispatch tests.
//!
//! The inventory is compile-time data read out of one retail copy, so these
//! tests need no game directory: they check the rows against each other, the
//! vocabulary, the gap list and the dispatch contract. The two
//! project-config objects (06.11b) are checked synthetically; the one gated
//! test reads the retail copy only through `SRPG_CENSUS_GAME` and skips with a
//! named line when the variable is unset.

use std::cell::RefCell;
use std::fs::File;
use std::path::{Path, PathBuf};

use boa_engine::{Context, JsValue};
use crysirror_core::path::VfsPath;
use crysirror_core::service::{FileSystem, HostServices};
use crysirror_core::state::{ClientId, Command};
use crysirror_core::Error;
use crysirror_srpgstudio::archive::sdts::{read_data_section, read_header, read_store_run};
use crysirror_srpgstudio::crypto::{derive_data_schedule, record_material};
use crysirror_srpgstudio::event::{self, Cycle, DataSection, MOVE_CONTINUE, MOVE_END, MOVE_SELECT, Phase};
use crysirror_srpgstudio::host_api::{
    self, DOCUMENTED_UNCHECKED, EvidenceClass, HOOKS, Hook, ROOT_MEMBERS, ResultClass, RootMember,
    GAP_DENOMINATOR, GAP_ROOT_OPEN, Status, Variant, call_hook, call_root,
};
use crysirror_srpgstudio::project::{
    EXTENSION_FIRST_OFFSET, EXTENSION_WORD_COUNT, ProjectConfig, UserExtension,
    decode_project_config,
};
use crysirror_srpgstudio::script_js::{Js, RootDispatch, SRPG_STUDIO_JS, config_info, user_extension};

/// The gap list the open rows point at.

fn handled_member() -> &'static RootMember {
    ROOT_MEMBERS
        .iter()
        .find(|member| {
            member.status == Status::Handled
                && member.result == ResultClass::Number
                && member.args == &[0]
        })
        .expect("at least one number-returning root member carries a complete contract")
}

fn open_member() -> &'static RootMember {
    ROOT_MEMBERS
        .iter()
        .find(|member| member.status == Status::Open)
        .expect("at least one root member is open")
}

fn hook_row(name: &str) -> &'static Hook {
    HOOKS
        .iter()
        .find(|hook| hook.name == name)
        .unwrap_or_else(|| panic!("{name} is listed"))
}


/// The map-record fields a fixture leaves at their empty/zero value, so each
/// test literal names only the cells it measures.
fn empty_map_record() -> crysirror_srpgstudio::map_list::MapRecord {
    crysirror_srpgstudio::map_list::MapRecord {
        index: 0,
        width: 0,
        height: 0,
        sortie_max: 0,
        sortie_positions: Vec::new(),
        chapter: 0,
        color_id: 0,
        battle_setup_displayable: 0,
        map_type: 0,
        map_scroll: 0,
        fixed_background: (0, crysirror_srpgstudio::sound::UNSET_REFERENCE),
        cells: Vec::new(),
        cells_second: Vec::new(),
        tile_text: String::new(),
        custom_script: String::new(),
        kind: 0,
        style: 0x20000,
        name: String::new(),
        description: String::new(),
        sub_lists: [0; 6],
        place_units: [Vec::new(), Vec::new(), Vec::new()],
        tail_events: [0; 6],
        events: Default::default(),
        local_switches: Vec::new(),
        reinforcements: Vec::new(),
        force_sorties: Vec::new(),
        sortie_aggregation: Vec::new(),
        victory_conditions: Vec::new(),
        defeat_conditions: Vec::new(),
        shop_data: Vec::new(),
        tail_units: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0,
    }
}

#[test]
fn srpg_root_call_dispatches_listed_member() {
    let member = handled_member();
    assert_eq!(member.status, Status::Handled);
    assert_eq!(member.result, ResultClass::Number);
    assert_eq!(member.args, &[0], "{} takes no argument", member.name);

    let seen: RefCell<Vec<String>> = RefCell::new(Vec::new());
    let answered = call_root(member.name, &[], &mut |row, args| {
        seen.borrow_mut()
            .push(format!("{}({})", row.name, args.len()));
        Ok(Variant::Number(640.0))
    })
    .expect("a listed member with a complete contract dispatches");
    assert_eq!(answered, Variant::Number(640.0));
    assert_eq!(seen.into_inner(), vec![format!("{}(0)", member.name)]);

    // Every handled row is reachable, and every open row refuses by name, so the
    // dispatch is not a two-row special case.
    let handled = ROOT_MEMBERS
        .iter()
        .filter(|member| member.status == Status::Handled)
        .count();
    assert_eq!(
        handled, 93,
        "the 98 exercised rows split into 93 answered rows (including 05.5's \
         gameplay-core scene/map/draw/layout/query/input/preference members) and \
         5 M2 non-gameplay rows (getDataEditor, getGlobalCustomRenderer, \
         getObjectGenerator, getResourceProfiler, getVideoManager)"
    );
    for member in ROOT_MEMBERS.iter().filter(|m| m.status == Status::Open) {
        let message = call_root(member.name, &vec![Variant::Undefined; 9], &mut |_, _| {
            panic!("an open member must not reach the adapter")
        })
        .expect_err("open members refuse")
        .to_string();
        assert!(message.contains(member.name), "{message}");
    }
}

#[test]
fn srpg_root_members_cover_exercised_surface() {
    // 06.8: the surface the 255 units exercise, walked row by row under a
    // synthetic session. Every `Handled` row answers with the class the type
    // library declares, every `OriginalNoop` row answers `undefined` without
    // reaching the caller, and every `Open` row fails with its own name and its
    // recorded debt. The answer callback stands in for the adapter's session, so
    // the test needs no game copy and no device.
    let mut handled = 0;
    let mut open = 0;
    let mut noop = 0;
    for member in ROOT_MEMBERS {
        let arity = member.args[0];
        let args = vec![Variant::Number(1.0); arity];
        let reached = RefCell::new(0_u32);
        let answer = |_row: &'static RootMember, _args: &[Variant]| -> anyhow::Result<Variant> {
            Ok(match member.result {
                ResultClass::Undefined => Variant::Undefined,
                ResultClass::Boolean => Variant::Boolean(true),
                ResultClass::Number => Variant::Number(1.0),
                ResultClass::Text => Variant::Text("text".into()),
                ResultClass::Object => Variant::Handle(1),
                ResultClass::Unknown => panic!("{} declares no class", member.name),
            })
        };
        let mut answer = |row: &'static RootMember, args: &[Variant]| {
            *reached.borrow_mut() += 1;
            answer(row, args)
        };
        let outcome = call_root(member.name, &args, &mut answer);
        match member.status {
            Status::Handled => {
                handled += 1;
                let answered =
                    outcome.unwrap_or_else(|error| panic!("{} answers: {error}", member.name));
                assert_eq!(
                    answered.class(),
                    member.result,
                    "{} answers the class the type library declares",
                    member.name
                );
                assert_eq!(*reached.borrow(), 1, "{} reaches the session", member.name);
            }
            Status::OriginalNoop => {
                noop += 1;
                assert_eq!(
                    outcome.unwrap_or_else(|error| panic!("{} answers: {error}", member.name)),
                    Variant::Undefined,
                    "{} provably does nothing",
                    member.name
                );
                assert_eq!(*reached.borrow(), 0, "{} never reaches the session", member.name);
            }
            Status::Open => {
                open += 1;
                let message = outcome
                    .map(|value| panic!("{} answered {value:?} while it is Open", member.name))
                    .expect_err("an Open row refuses")
                    .to_string();
                assert!(message.contains(member.name), "{message}");
                assert!(message.contains(GAP_ROOT_OPEN), "{message}");
                assert_eq!(*reached.borrow(), 0, "{} must not reach the session", member.name);
            }
        }
    }

    // The rows are the whole exercised surface, so the three statuses account
    // for every row of the table and none is skipped by the walk above.
    assert_eq!(handled + open + noop, ROOT_MEMBERS.len());
    assert_eq!(
        handled,
        ROOT_MEMBERS
            .iter()
            .filter(|member| member.status == Status::Handled)
            .count(),
        "the walk visits every handled row"
    );
    // The 98 exercised rows split into the 66 the type library and the handler
    // bodies establish and the 32 whose handler step leaves the port (a
    // renderer, a scene driver, an object graph or an input device). The
    // numbers are the table's, not a target.
    assert_eq!(open, 5, "M2 rows reserved for non-gameplay modules");
    assert_eq!(handled, 93, "rows the type library and the handler establish");
}

/// The class a `Long` return declares, spelled once for the table check below.
const LONG: ResultClass = ResultClass::Number;

#[test]
fn srpg_root_classes_match_the_decomposed_type_library() {
    // The type library is the only source of a row's class, so every row names
    // the FUNCDESC it came from and none is left classless.
    let mut numbers = 0;
    let mut booleans = 0;
    let mut objects = 0;
    let mut undefined = 0;
    let mut text = 0;
    for member in ROOT_MEMBERS {
        assert!(
            member.statically.contains("type library IRootItem slot "),
            "{} names its FUNCDESC",
            member.name
        );
        match member.result {
            ResultClass::Unknown => panic!("{} is classless", member.name),
            LONG => numbers += 1,
            ResultClass::Boolean => booleans += 1,
            ResultClass::Object => objects += 1,
            ResultClass::Text => text += 1,
            ResultClass::Undefined => undefined += 1,
        }
    }
    assert!(numbers > 20, "{numbers} rows answer a long");
    assert_eq!(
        numbers + booleans + objects + text + undefined,
        ROOT_MEMBERS.len()
    );
}

#[test]
fn srpg_hook_call_round_trips_variants() {
    // One case per declared shape: none, one, two, three and four parameters,
    // carrying every variant shape the boundary models.
    let cases: Vec<(&str, Vec<Variant>, Variant)> = vec![
        ("Setup", vec![], Variant::Undefined),
        (
            "EraseMessage",
            vec![Variant::Text("text".into())],
            Variant::Undefined,
        ),
        (
            "CheckItem",
            vec![Variant::Handle(7), Variant::Handle(9)],
            Variant::Boolean(false),
        ),
        (
            "Draw",
            vec![
                Variant::Number(2.0),
                Variant::Number(0.0),
                Variant::Number(200.0),
            ],
            Variant::Undefined,
        ),
        (
            "GetUnitMoveCource",
            vec![
                Variant::Handle(3),
                Variant::Number(11.0),
                Variant::Number(4.0),
                Variant::Boolean(true),
            ],
            Variant::Handle(21),
        ),
    ];

    for (name, args, answer) in cases {
        let row = hook_row(name);
        assert_eq!(row.args.len(), args.len(), "{name} parameter count");
        let received: RefCell<Option<Vec<Variant>>> = RefCell::new(None);
        let value = call_hook(name, &args, &mut |hook, passed| {
            assert_eq!(hook.name, name, "the row travels with the call");
            *received.borrow_mut() = Some(passed.to_vec());
            Ok(answer.clone())
        })
        .unwrap_or_else(|error| panic!("{name} dispatches: {error}"));
        assert_eq!(value, answer, "{name} answer round-trips");
        assert_eq!(
            received.into_inner(),
            Some(args),
            "{name} arguments round-trip"
        );
    }
}

#[test]
fn srpg_evidence_classes_are_listed_per_member() {
    // Each row carries the three columns separately: the documented one is the
    // marker for "not consulted", the static one names the bytes, and the
    // inferred one states the reading.
    for member in ROOT_MEMBERS {
        assert_eq!(member.documented, DOCUMENTED_UNCHECKED, "{}", member.name);
        assert!(
            member.statically.len() > 20,
            "{} must name its static evidence",
            member.name
        );
        assert!(
            member.inferred.len() > 20,
            "{} must state the reading it leaves",
            member.name
        );
        assert_eq!(member.primary, EvidenceClass::Static, "{}", member.name);
    }
    for hook in HOOKS {
        assert_eq!(hook.documented, DOCUMENTED_UNCHECKED, "{}", hook.name);
        assert!(hook.statically.contains("ScriptCall_"), "{}", hook.name);
        assert!(!hook.inferred.is_empty(), "{}", hook.name);
        assert_eq!(hook.primary, EvidenceClass::Static, "{}", hook.name);
    }

    // The vocabulary has exactly three classes and no row rests on the
    // documented one, because no official reference was consulted.
    let classes = [
        EvidenceClass::Documented,
        EvidenceClass::Static,
        EvidenceClass::Inferred,
    ];
    assert_eq!(classes.len(), 3);
}

#[test]
fn srpg_open_api_names_its_gap() {
    for member in ROOT_MEMBERS.iter().filter(|m| m.status == Status::Open) {
        assert!(!member.gap.is_empty(), "{} has no gap", member.name);
    }
    for row in HOOKS.iter().filter(|h| h.status == Status::Open) {
        assert!(!row.gap.is_empty(), "{} has no gap", row.name);
    }
    for member in ROOT_MEMBERS.iter().filter(|m| m.status != Status::Open) {
        assert!(member.gap.is_empty(), "{} is not open", member.name);
    }
    for row in HOOKS.iter().filter(|h| h.status != Status::Open) {
        assert!(row.gap.is_empty(), "{} is not open", row.name);
    }

    for command in event::EVENT_COMMANDS {
        assert!(
            command.unit.starts_with("eventcommand\\"),
            "{}",
            command.class
        );
    }
}

#[test]
fn srpg_unlisted_root_member_fails_with_name() {
    let called = RefCell::new(0_u32);
    let message = call_root("getCurrentSessionX", &[], &mut |_, _| {
        *called.borrow_mut() += 1;
        Ok(Variant::Undefined)
    })
    .expect_err("an unlisted member must not dispatch")
    .to_string();
    assert!(message.contains("getCurrentSessionX"), "{message}");
    assert!(message.contains("ROOT_MEMBERS"), "{message}");
    assert!(message.contains(host_api::DENOMINATOR), "{message}");
    assert_eq!(*called.borrow(), 0, "the adapter must not be reached");

    // An open member is listed, so its refusal names the debt instead.
    let open = open_member();
    let message = call_root(open.name, &[], &mut |_, _| {
        panic!("an open member must not reach the adapter")
    })
    .expect_err("open members refuse")
    .to_string();
    assert!(message.contains(open.name), "{message}");
    assert!(message.contains(GAP_ROOT_OPEN), "{message}");

    // The declared class is enforced against the answer, not just documented.
    let member = handled_member();
    let message = call_root(member.name, &[], &mut |_, _| Ok(Variant::Handle(1)))
        .expect_err("a handle is not the declared number")
        .to_string();
    assert!(message.contains(member.name), "{message}");
    assert!(message.contains("number"), "{message}");
    assert!(message.contains("object"), "{message}");

    // Argument counts the units never use are refused.
    let message = call_root(member.name, &[Variant::Number(1.0)], &mut |_, _| {
        Ok(Variant::Number(0.0))
    })
    .expect_err("this member is called with no argument everywhere")
    .to_string();
    assert!(message.contains("[0]"), "{message}");
}

#[test]
fn srpg_inventory_has_no_partial_rows() {
    // Every row states one of three statuses; `Partial` does not exist, so a
    // half-established contract cannot be published as work in progress.
    for member in ROOT_MEMBERS {
        // The decomposed type library fixes every row's class, so no row states
        // `Unknown`: what an `Open` row lacks is the answer's source, not the
        // shape of the answer.
        assert_ne!(
            member.result,
            ResultClass::Unknown,
            "{} states the class its FUNCDESC declares",
            member.name
        );
        if member.status == Status::OriginalNoop {
            assert_eq!(member.result, ResultClass::Undefined, "{}", member.name);
        }
        assert!(!format!("{:?}", member.status).contains("Partial"));
    }
    for row in HOOKS {
        assert!(!format!("{:?}", row.status).contains("Partial"));
        if row.status == Status::Open {
            assert!(row.args.is_empty(), "{} has no established shape", row.name);
        }
    }
    let statuses = [Status::Handled, Status::Open, Status::OriginalNoop];
    assert_eq!(statuses.len(), 3);
    assert_eq!(
        HOOKS
            .iter()
            .filter(|h| h.status == Status::OriginalNoop)
            .count(),
        2,
        "the two empty retail defaults"
    );
}

#[test]
fn srpg_host_inventory_has_unique_ids() {
    // Names are unique inside each namespace and never shared across them: the
    // engine keeps `root.*`, `ScriptCall_*` and the command classes apart.
    let mut members: Vec<&str> = ROOT_MEMBERS.iter().map(|m| m.name).collect();
    let mut hooks: Vec<&str> = HOOKS.iter().map(|h| h.name).collect();
    let mut classes: Vec<&str> = event::EVENT_COMMANDS.iter().map(|c| c.class).collect();
    for names in [&members, &hooks, &classes] {
        let unique: std::collections::BTreeSet<&&str> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "duplicate id in {names:?}");
    }
    let unique_members = members.len();
    let unique_hooks = hooks.len();
    let unique_classes = classes.len();
    members.sort_unstable();
    hooks.sort_unstable();
    classes.sort_unstable();
    for member in &members {
        assert!(
            !hooks.contains(member),
            "{member} is both a member and a hook"
        );
        assert!(
            !classes.contains(member),
            "{member} is both a member and a class"
        );
    }
    for hook in &hooks {
        assert!(!classes.contains(hook), "{hook} is both a hook and a class");
    }

    // The counts are the frozen census numbers of one retail copy. The 06.1
    // probe reported 101 members; three of those matches sit in comment text,
    // so the exercised surface is 98 (see the module note and the register).
    assert_eq!(
        unique_members, 98,
        "root members exercised by the 255 units"
    );
    assert_eq!(unique_hooks, 27, "ScriptCall_* globals in .rdata");
    assert_eq!(unique_classes, 32, "eventcommand units in the store");
}

#[test]
fn srpg_hook_call_enforces_declared_parameter_count() {
    let message = call_hook("CheckItem", &[Variant::Handle(1)], &mut |_, _| {
        panic!("a wrong count must not reach the script host")
    })
    .expect_err("CheckItem takes unit and item")
    .to_string();
    assert!(message.contains("ScriptCall_CheckItem"), "{message}");
    assert!(message.contains("unit"), "{message}");
    assert!(message.contains("item"), "{message}");

    let message = call_hook("Save", &[], &mut |_, _| {
        panic!("a missing path must not reach the script host")
    })
    .expect_err("ScriptCall_Save carries the path 0x416DF0 built")
    .to_string();
    assert!(message.contains("ScriptCall_Save"), "{message}");
    assert!(message.contains("path"), "{message}");

    call_hook("Save", &[Variant::Text("save00.sav".into())], &mut |_, _| {
        Ok(Variant::Undefined)
    })
    .expect("ScriptCall_Save takes one path");

    let message = call_hook("NotAHook", &[], &mut |_, _| Ok(Variant::Undefined))
        .expect_err("an unlisted hook has no row")
        .to_string();
    assert!(message.contains("ScriptCall_NotAHook"), "{message}");
}

#[test]
fn srpg_event_cycle_runs_enter_then_move() {
    let mut cycle = Cycle::start("ChoiceShowEventCommand").expect("the class is shipped");
    assert_eq!(cycle.phase(), Phase::Enter);
    assert_eq!(cycle.phase().method(), Some("enterEventCommandCycle"));
    assert_eq!(cycle.moves(), 0);

    cycle
        .entered(true)
        .expect("EnterResult.OK lets the command move");
    assert_eq!(cycle.phase(), Phase::Move);
    assert_eq!(cycle.phase().method(), Some("moveEventCommandCycle"));

    cycle
        .moved(MOVE_CONTINUE)
        .expect("CONTINUE asks for another move");
    assert_eq!(cycle.phase(), Phase::Move);
    assert_eq!(cycle.moves(), 1);

    cycle.moved(MOVE_END).expect("END finishes the command");
    assert_eq!(cycle.phase(), Phase::Done);
    assert_eq!(cycle.phase().method(), None);

    // EnterResult.NOTENTER ends the command without a move.
    let mut skipped = Cycle::start("TrophyChangeEventCommand").expect("the class is shipped");
    skipped
        .entered(false)
        .expect("NOTENTER is a normal outcome");
    assert_eq!(skipped.phase(), Phase::Done);
    assert_eq!(skipped.moves(), 0);

    // SELECT and CANCEL are boundaries too.
    for code in [MOVE_SELECT, event::MOVE_CANCEL] {
        let mut cycle = Cycle::start("MessageShowEventCommand").expect("shipped");
        cycle.entered(true).expect("entered");
        cycle.moved(code).expect("a boundary ends the command");
        assert_eq!(cycle.phase(), Phase::Done, "{code}");
    }
}

#[test]
fn srpg_event_cycle_rejects_unknown_class_and_move_code() {
    let message = Cycle::start("TeleportEventCommand")
        .expect_err("this copy ships no such class")
        .to_string();
    assert!(message.contains("TeleportEventCommand"), "{message}");
    assert!(message.contains("no command"), "{message}");

    let mut cycle = Cycle::start("GoldChangeEventCommand").expect("shipped");
    let message = cycle
        .moved(MOVE_CONTINUE)
        .expect_err("move before enter has no contract")
        .to_string();
    assert!(message.contains("GoldChangeEventCommand"), "{message}");
    assert!(message.contains("Enter"), "{message}");

    cycle.entered(true).expect("entered");
    let message = cycle
        .moved(123)
        .expect_err("123 is not a MoveResult value")
        .to_string();
    assert!(message.contains("123"), "{message}");
    assert!(message.contains("MoveResult"), "{message}");
}

/// The 06.11b fixture block: distinct words so an answer proves its field, a
/// stored title with the trailing NUL the retail loader keeps, and one cleared
/// boolean word so a TRUE-only reading cannot pass.
fn fixture_config() -> ProjectConfig {
    let mut words = [0u32; EXTENSION_WORD_COUNT];
    for (index, word) in words.iter_mut().enumerate() {
        *word = 100 + index as u32;
    }
    let displayable = ((0x3E4 - EXTENSION_FIRST_OFFSET) / 4) as usize;
    words[displayable] = 0;
    ProjectConfig {
        structure_offset: 0,
        window_title: "Window\0".to_string(),
        game_title: "Game".to_string(),
        staff_roll_string: String::new(),
        other_texts: ["Roll".to_string(), String::new(), String::new()],
        game_options: [1, 0, 1, 0, 0, 1, 0, 1],
        max_values: [999999, 999999, 20, 8, 250, 200, 50],
        max_parameters: [9999, 999, 999, 999, 999, 999, 999, 999, 99, 99, 30],
        battle_values: [5, 1, 40, 20],
        resolution_index: 1,
        tail_words: [0; 5],
        user_extension: UserExtension {
            voice_category_name: "Voice\0".to_string(),
            words,
        },
    }
}

/// Answers only the two project-config members, from one decoded block.
struct ConfigDispatch {
    config: ProjectConfig,
}

impl RootDispatch for ConfigDispatch {
    fn call_root(
        &mut self,
        _host: &mut dyn HostServices,
        member: &str,
        _args: &[JsValue],
    ) -> anyhow::Result<JsValue> {
        anyhow::bail!("srpgstudio: root.{member} is not answered by the config fixture")
    }

    fn call_root_object(
        &mut self,
        _host: &mut dyn HostServices,
        member: &str,
        _args: &[JsValue],
        ctx: &mut Context,
    ) -> Option<anyhow::Result<JsValue>> {
        match member {
            "getConfigInfo" => Some(config_info(&self.config, ctx)),
            "getUserExtension" => Some(user_extension(&self.config.user_extension, ctx)),
            _ => None,
        }
    }
}

/// The host the object evaluations are lent; nothing is read or submitted.
struct ConfigHost;

impl FileSystem for ConfigHost {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::NotFound)
    }
    fn write_atomic(
        &mut self,
        _client: ClientId,
        _path: &VfsPath,
        _data: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(Error::ReadOnly)
    }
}

impl HostServices for ConfigHost {
    fn submit(&mut self, _client: ClientId, _commands: &[Command]) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        0
    }
}

/// A script host with the two config members registered over the fixture.
fn config_js() -> anyhow::Result<Js> {
    let mut js = Js::new(&SRPG_STUDIO_JS)?;
    js.set_dispatch(Box::new(ConfigDispatch {
        config: fixture_config(),
    }));
    for member in ["getConfigInfo", "getUserExtension"] {
        js.register_root(member)?;
    }
    Ok(js)
}

#[test]
fn srpg_config_info_answers_declared_members() -> anyhow::Result<()> {
    // The eight `IScriptConfigInfo` members (vtable 0x4DEF94 slots 7..14):
    // texts verbatim, bounded indexes with the native out-of-range 0, and
    // `isGameOptionOn` refusing an index the native handler reads unbounded.
    let mut js = config_js()?;
    let _: &crysirror_srpgstudio::script_js::Js = &js;
    let mut host = ConfigHost;
    let mut scope = js.host(&mut host);

    let length = scope.eval_code("root.getConfigInfo().getWindowTitle().length")?;
    assert_eq!(length.as_number(), Some(7.0), "the stored NUL stays in the text");
    let title = scope.eval_code("root.getConfigInfo().getWindowTitle() === 'Window\\u0000'")?;
    assert_eq!(title.as_boolean(), Some(true));
    let game = scope.eval_code("root.getConfigInfo().getGameTitle() === 'Game'")?;
    assert_eq!(game.as_boolean(), Some(true));
    let staff = scope.eval_code("root.getConfigInfo().getStaffRollString() === ''")?;
    assert_eq!(staff.as_boolean(), Some(true));

    for (index, expected) in [(0, 999999.0), (6, 50.0)] {
        let value = scope.eval_code(&format!("root.getConfigInfo().getMaxValue({index})"))?;
        assert_eq!(value.as_number(), Some(expected), "getMaxValue({index})");
    }
    for index in [7, -1] {
        let value = scope.eval_code(&format!("root.getConfigInfo().getMaxValue({index})"))?;
        assert_eq!(value.as_number(), Some(0.0), "idx {index} is past the bound");
    }
    let value = scope.eval_code("root.getConfigInfo().getMaxParameter(10)")?;
    assert_eq!(value.as_number(), Some(30.0));
    let value = scope.eval_code("root.getConfigInfo().getMaxParameter(11)")?;
    assert_eq!(value.as_number(), Some(0.0));
    let value = scope.eval_code("root.getConfigInfo().getBattleValue(3)")?;
    assert_eq!(value.as_number(), Some(20.0));
    let value = scope.eval_code("root.getConfigInfo().getBattleValue(4)")?;
    assert_eq!(value.as_number(), Some(0.0));

    let options = scope.eval_code(
        "(function(){ var answer = []; for (var i = 0; i < 8; i++) { \
           answer.push(root.getConfigInfo().isGameOptionOn(i)); } \
           return answer.join(','); })() === 'true,false,true,false,false,true,false,true'",
    )?;
    assert_eq!(options.as_boolean(), Some(true));
    let refused = scope
        .eval_code("root.getConfigInfo().isGameOptionOn(8)")
        .expect_err("the native read is unbounded; the port answers only 0..=7");
    let message = refused.to_string();
    assert!(message.contains("isGameOptionOn"), "{message}");
    assert!(message.contains("0..=7"), "{message}");
    let resolution = scope.eval_code("root.getConfigInfo().getResolutionIndex()")?;
    assert_eq!(resolution.as_number(), Some(1.0));
    Ok(())
}

#[test]
fn srpg_user_extension_answers_declared_members() -> anyhow::Result<()> {
    // The 33 `IScriptUserExtension` members (vtable 0x4DF144 slots 7..39):
    // the voice text, eight named numbers, the named booleans, the 27-slot
    // `isUserOptionOn` table with the native bound, the constant TRUE and the
    // one member whose list is not decoded.
    let mut js = config_js()?;
    let mut host = ConfigHost;
    let mut scope = js.host(&mut host);

    let voice = scope.eval_code("root.getUserExtension().getVoiceCategoryName().length")?;
    assert_eq!(voice.as_number(), Some(6.0), "the voice text keeps its NUL");

    for (member, expected) in [
        ("getVoiceExtIndex", 100.0),
        ("getCriticalFactor", 105.0),
        ("getEffectiveFactor", 106.0),
        ("getSupportRange", 108.0),
        ("getExperienceRate", 140.0),
        ("getDemoMapId", 117.0),
        ("getLowExperienceFactor", 128.0),
        ("getHighExperienceFactor", 129.0),
    ] {
        let value = scope.eval_code(&format!("root.getUserExtension().{member}()"))?;
        assert_eq!(value.as_number(), Some(expected), "{member}");
    }

    for (member, expected) in [
        ("isMotionGraphicsEnabled", true),
        ("isWeaponInfinity", true),
        ("isMessageUnitNameDisplayable", false),
        ("isAllyBattleFixed", true),
        ("isTurnDamageFinishAllowed", true),
    ] {
        let value = scope.eval_code(&format!("root.getUserExtension().{member}()"))?;
        assert_eq!(value.as_boolean(), Some(expected), "{member}");
    }

    // The 27-slot table (`0x4293F0`) in its own order; slot 13 is the cleared
    // `+0x3E4` word, and slots 25/26 come from `+0x3EC`/`+0x428`, not from the
    // run's next offsets.
    for (index, expected) in [(0, true), (13, false), (25, true), (26, true)] {
        let value = scope.eval_code(&format!("root.getUserExtension().isUserOptionOn({index})"))?;
        assert_eq!(value.as_boolean(), Some(expected), "isUserOptionOn({index})");
    }
    for index in [27, -1] {
        let value = scope.eval_code(&format!("root.getUserExtension().isUserOptionOn({index})"))?;
        assert_eq!(value.as_boolean(), Some(false), "idx {index} is past the bound");
    }

    let counter = scope.eval_code("root.getUserExtension().isCounterattackAllowed()")?;
    assert_eq!(counter.as_boolean(), Some(true), "0x429680 reads no field");

    let refused = scope
        .eval_code("root.getUserExtension().isUnitCommandMovable(1)")
        .expect_err("the +0x298 list is not decoded");
    let message = refused.to_string();
    assert!(message.contains("isUnitCommandMovable"), "{message}");
    assert!(message.contains("Open"), "{message}");
    assert!(message.contains("0x298"), "{message}");
    Ok(())
}

#[test]
fn srpg_config_object_undeclared_member_fails_with_name() {
    // A name outside the declared member table is refused by the object's
    // `get` trap with the interface's name, so a typo cannot read as
    // `undefined` and be mistaken for an answered value.
    let mut js = config_js().expect("script host");
    let mut host = ConfigHost;
    let mut scope = js.host(&mut host);
    let refused = scope
        .eval_code("root.getConfigInfo().getUndeclaredMember()")
        .expect_err("IScriptConfigInfo does not declare getUndeclaredMember");
    let message = refused.to_string();
    assert!(message.contains("IScriptConfigInfo"), "{message}");
    assert!(message.contains("getUndeclaredMember"), "{message}");

    let refused = scope
        .eval_code("root.getUserExtension().getUndeclaredMember()")
        .expect_err("IScriptUserExtension does not declare getUndeclaredMember");
    let message = refused.to_string();
    assert!(message.contains("IScriptUserExtension"), "{message}");
    assert!(message.contains("getUndeclaredMember"), "{message}");
}

#[test]
fn srpg_config_objects_answer_through_retail_setup() -> anyhow::Result<()> {
    // ScriptCall_Setup runs `SetupControl.setup()`, whose
    // `DataConfig.initSingleton` (`singleton\singleton-wrapper.js`) reads both
    // interfaces member by member: eight game options, 27 user options, seven
    // max values, 11 max parameters, four battle values and the named
    // extension getters. This runs that store function against the retail
    // units and the decoded block; the frame driver does not reach
    // ScriptCall_Setup yet, so the store's own caller is used. Read only.
    let Some(dir) = std::env::var_os("SRPG_CENSUS_GAME") else {
        eprintln!("skipped: SRPG_CENSUS_GAME is not set (retail config objects)");
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let section = retail_section(&dir)?;
    let config = decode_project_config(&section, 0x524)?;

    let mut file = File::open(dir.join("data.dts"))?;
    let header = read_header(&mut file)?;
    let run_start = *header.groups.last().expect("the SDTS group table");
    let stores = read_store_run(&mut file, run_start, header.payload_end)?;
    let scripts = stores
        .iter()
        .find(|store| {
            store
                .records
                .iter()
                .any(|record| record.name.to_ascii_lowercase().ends_with(".js"))
        })
        .expect("the script store");

    let mut js = Js::new(&SRPG_STUDIO_JS)?;
    js.set_dispatch(Box::new(ConfigDispatch {
        config: config.clone(),
    }));
    for member in ["getConfigInfo", "getUserExtension"] {
        js.register_root(member)?;
    }
    let mut host = ConfigHost;
    let mut scope = js.host(&mut host);
    let report = scope.load_store(scripts, &mut file)?;
    anyhow::ensure!(
        report.units == 255,
        "the retail store carries {} units",
        report.units
    );
    scope.eval_code("DataConfig.initSingleton()")?;

    let options: Vec<&str> = config
        .game_options
        .iter()
        .map(|word| if *word != 0 { "true" } else { "false" })
        .collect();
    let options = options.join(",");
    let answered = scope.eval_code(&format!(
        "DataConfig._gameOptionArray.join(',') === '{options}'"
    ))?;
    anyhow::ensure!(
        answered.to_boolean(),
        "the eight game options answer the decoded words: {options}"
    );

    let values: Vec<String> = config.max_values.iter().map(u32::to_string).collect();
    let values = values.join(",");
    let answered = scope.eval_code(&format!(
        "DataConfig._maxValueArray.join(',') === '{values}'"
    ))?;
    anyhow::ensure!(
        answered.to_boolean(),
        "the seven max values answer the decoded words: {values}"
    );

    let parameters: Vec<String> = config.max_parameters.iter().map(u32::to_string).collect();
    let parameters = parameters.join(",");
    let answered = scope.eval_code(&format!(
        "DataConfig._maxParameterArray.join(',') === '{parameters}'"
    ))?;
    anyhow::ensure!(
        answered.to_boolean(),
        "the eleven max parameters answer the decoded words: {parameters}"
    );

    let battles: Vec<String> = config.battle_values.iter().map(u32::to_string).collect();
    let battles = battles.join(",");
    let answered = scope.eval_code(&format!(
        "DataConfig._battleValueArray.join(',') === '{battles}'"
    ))?;
    anyhow::ensure!(
        answered.to_boolean(),
        "the four battle values answer the decoded words: {battles}"
    );

    let user_options: Vec<&str> = config
        .user_extension
        .user_options()
        .iter()
        .map(|word| if *word != 0 { "true" } else { "false" })
        .collect();
    let user_options = user_options.join(",");
    let answered = scope.eval_code(&format!(
        "DataConfig._userOptionArray.join(',') === '{user_options}'"
    ))?;
    anyhow::ensure!(
        answered.to_boolean(),
        "the 27 user options answer the decoded table: {user_options}"
    );

    let extension = &config.user_extension;
    let voice_length = extension.voice_category_name.encode_utf16().count();
    let scalar = format!(
        "DataConfig._criticalFactor === {} && DataConfig._effectiveFactor === {} && \
         DataConfig._supportRange === {} && DataConfig._demoMapId === {} && \
         DataConfig._voiceExtIndex === {} && DataConfig._lowExperienceFactor === {} && \
         DataConfig._highExperienceFactor === {} && DataConfig._isDemoMapSoundEnabled === {} && \
         DataConfig._voiceCategoryName.length === {voice_length}",
        extension.word(0x3A0)? as i32,
        extension.word(0x3A4)? as i32,
        extension.word(0x3AC)? as i32,
        extension.word(0x3D0)? as i32,
        extension.word(0x38C)? as i32,
        extension.word(0x3FC)? as i32,
        extension.word(0x400)? as i32,
        extension.word(0x3B0)? != 0,
    );
    let answered = scope.eval_code(&scalar)?;
    anyhow::ensure!(
        answered.to_boolean(),
        "the named extension members answer the decoded words: {scalar}"
    );

    // 8 options + 7 max values + 11 max parameters + 4 battle values + 27 user
    // options + 8 named numbers + the voice text + the demo-map sound flag.
    let answers = 8 + 7 + 11 + 4 + 27 + 8 + 1 + 1;
    println!("config_info_answers={answers}");
    Ok(())
}

/// Decrypt the retail data section (`data.dts` + `system.dat`), read only.
fn retail_section(dir: &Path) -> anyhow::Result<DataSection> {
    let system_path = dir.join("system.dat");
    let system = std::fs::read(&system_path)
        .map_err(|error| anyhow::anyhow!("cannot read {}: {error}", system_path.display()))?;
    let material = record_material(&system)?;
    let path = dir.join("data.dts");
    let mut file = File::open(&path)
        .map_err(|error| anyhow::anyhow!("cannot open {}: {error}", path.display()))?;
    let header = read_header(&mut file)?;
    let plaintext = read_data_section(&mut file, &header, Some(&derive_data_schedule()))?;
    Ok(DataSection::open(plaintext, &material)?)
}

/// Calls one script-visible method of a native object.
fn call_script_method(
    object: &boa_engine::JsObject,
    name: &str,
    args: &[JsValue],
    ctx: &mut Context,
) -> anyhow::Result<JsValue> {
    let method = object
        .get(boa_engine::JsString::from(name), ctx)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let callable = method
        .as_callable()
        .unwrap_or_else(|| panic!("{name} is not a method"));
    callable
        .call(&object.clone().into(), args, ctx)
        .map_err(|error| anyhow::anyhow!("{error}"))
}

#[test]
fn srpg_base_data_difficulty_list_answers_empty() -> anyhow::Result<()> {
    // `IScriptBaseData::getDifficultyList` (dispatch vtable 0x003C) reads the
    // base-data cell +0x3C, which the section walker fills with data class 201
    // (`loadDataList(0xC9)` at 0x494287). The class-201 record grammar is
    // decoded (0x47B960: index, one text, one 0xCA sub-list; 0x47B9E0 and the
    // fixed 0x4747C0 block at tag 0x524), and the exhaustive record-grammar
    // scan of this copy's section finds no record run, so the list answers as
    // an empty container: getCount 0, getData/getDataFromId null. The three
    // unread member bodies still refuse by name
    // (`base data lists`, docs/native-api/srpgstudio.md).
    let mut ctx = Context::default();
    let value = crysirror_srpgstudio::script_js::base_data(&[], None, None, &mut ctx)?;
    let base = value.as_object().expect("the base-data object");

    let layouts = call_script_method(&base, "getCommandLayoutList", &[JsValue::from(0)], &mut ctx)?;
    let layouts = layouts.as_object().expect("the layout list is an object");
    let count = call_script_method(&layouts, "getCount", &[], &mut ctx)?;
    assert_eq!(count.as_number(), Some(0.0), "no layout lists: count 0");

    // The stock `DifficultyFlowEntry._createDifficultyArray` reads `getCount`
    // and `getData(i)`; both answer the decoded empty container.
    let difficulty = call_script_method(&base, "getDifficultyList", &[], &mut ctx)?;
    let difficulty = difficulty.as_object().expect("the difficulty list is an object");
    let count = call_script_method(&difficulty, "getCount", &[], &mut ctx)?;
    assert_eq!(count.as_number(), Some(0.0), "the class-201 list is empty");
    for member in ["getData", "getDataFromId"] {
        let answer = call_script_method(&difficulty, member, &[JsValue::from(0)], &mut ctx)?;
        assert!(answer.is_null(), "{member}(0) answers null on the empty list");
    }
    for member in ["getCollectionData", "getCollectionDataFromId", "exchangeUnit"] {
        let error = call_script_method(&difficulty, member, &[JsValue::from(0)], &mut ctx)
            .expect_err("an unread member body refuses by name");
        let message = error.to_string();
        assert!(message.contains(member), "{message}");
        assert!(
            message.contains("base data lists"),
            "{message}"
        );
    }
    Ok(())
}

#[test]
fn srpg_scene_controller_initialize_meta_session_takes_the_title_gate() -> anyhow::Result<()> {
    // `IScriptSceneController` member 0 (type-library order, wrapper vtable
    // 0x4DFFA8 slot 7). Handler 0x438F50 reads the base scene record's type at
    // [0x502FB4]+0x56FB8 and only calls 0x416360 when it is the title (0);
    // 0x416360 stores the difficulty's id at [0x502FB4]+4, the cell
    // `MetaSession.getDifficulty` (0x425080) matches the runtime difficulty
    // records against. The port stores the selection in the meta session
    // (`docs/native-api/srpgstudio.md`).
    let mut ctx = Context::default();
    ctx.eval(boa_engine::Source::from_bytes(
        crysirror_srpgstudio::script_js::META_SESSION_JS.as_bytes(),
    ))
    .map_err(|error| anyhow::anyhow!("{error}"))?;
    let controller = crysirror_srpgstudio::script_js::scene_controller(
        0,
        crysirror_srpgstudio::script_js::NewGameStart::default(),
        &mut ctx,
    )?;
    ctx.global_object()
        .set(
            boa_engine::JsString::from("__title_controller"),
            controller,
            false,
            &mut ctx,
        )
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    // Positive: the title gate stores the chosen difficulty and the meta
    // session answers the same object back (the stock call face is
    // `root.getSceneController().initializeMetaSession(difficulty)` followed
    // by `root.getMetaSession().getDifficulty()`).
    let stored = ctx
        .eval(boa_engine::Source::from_bytes(
            b"var chosen = { difficultyOption: 4 }; \
              __title_controller.initializeMetaSession(chosen); \
              __p2a_metaSession.getDifficulty() === chosen",
        ))
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(stored.as_boolean(), Some(true), "the selection is stored");
    // The stock `_startSession(0)` passes the empty list's `getData(0)` — null
    // — and the meta session then answers null (the native id-0 fallback onto
    // the first runtime record is not modeled; the runtime difficulty table
    // is not decoded).
    let nulled = ctx
        .eval(boa_engine::Source::from_bytes(
            b"__title_controller.initializeMetaSession(null); \
              __p2a_metaSession.getDifficulty() === null",
        ))
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(nulled.as_boolean(), Some(true), "null is stored as null");
    // Negative: a base scene that is not the title (6 is the battle-setup
    // scene `newGame` pushes) never reaches 0x416360, so the selection stays
    // untouched.
    let kept = ctx
        .eval(boa_engine::Source::from_bytes(
            b"var kept = { difficultyOption: 2 }; \
              __title_controller.initializeMetaSession(kept); \
              __p2a_metaSession.getDifficulty() === kept",
        ))
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(kept.as_boolean(), Some(true));
    let controller = crysirror_srpgstudio::script_js::scene_controller(
        6,
        crysirror_srpgstudio::script_js::NewGameStart::default(),
        &mut ctx,
    )?;
    ctx.global_object()
        .set(
            boa_engine::JsString::from("__other_controller"),
            controller,
            false,
            &mut ctx,
        )
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let bypassed = ctx
        .eval(boa_engine::Source::from_bytes(
            b"__other_controller.initializeMetaSession({ difficultyOption: 1 }); \
              __p2a_metaSession.getDifficulty() === kept",
        ))
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(
        bypassed.as_boolean(),
        Some(true),
        "the non-title base scene is a no-op"
    );
    Ok(())
}

#[test]
fn srpg_base_data_point_shop_answers_the_empty_shop() -> anyhow::Result<()> {
    // `ClearPointFlowEntry._isScreenDisplayable` (`scene-title.js:956`) reads
    // `root.getBaseData().getPointShop()` and then `getShopItemArray().length`.
    // `getPointShop` is member 40 of `IScriptBaseData` (implementation
    // `0x428D60`): it wraps the static record `0x5105A0` — data class `0xE1`,
    // ctor `0x47C850`, loader `0x47C8B0` — in an `IScriptShopData` object
    // (wrapper vtable `0x4E07EC`). The record lives in the zero-filled tail of
    // `.data` and only that ctor writes it: it clears `+0x10..+0x38` and copies
    // project `+0x438`/`+0x430` into `+0x20`/`+0x24`. The item and inventory
    // blobs `+0x18`/`+0x1C` therefore stay zero, so both arrays are empty on
    // this copy — `base data lists` records the two members
    // whose record sources stay unread.
    let mut ctx = Context::default();
    let value = crysirror_srpgstudio::script_js::base_data(&[], None, None, &mut ctx)?;
    let base = value.as_object().expect("the base-data object");
    let shop = call_script_method(&base, "getPointShop", &[], &mut ctx)?;
    let shop = shop.as_object().expect("the shop-data object");
    for name in ["getShopItemArray", "getInventoryNumberArray"] {
        let array = call_script_method(&shop, name, &[], &mut ctx)?;
        let object = array.as_object().expect("an array object");
        assert!(object.is_array(), "{name} answers a real array");
        let length = object
            .get(boa_engine::JsString::from("length"), &mut ctx)
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        assert_eq!(length.as_number(), Some(0.0), "{name} is empty");
    }
    for name in ["getShopLayout", "isShopDisplayable"] {
        let error = call_script_method(&shop, name, &[], &mut ctx)
            .expect_err("an unread member body refuses by name");
        let message = error.to_string();
        assert!(message.contains(name), "{message}");
        assert!(
            message.contains("base data lists"),
            "{message}"
        );
    }
    Ok(())
}

#[test]
fn srpg_base_data_map_list_refuses_without_a_section() -> anyhow::Result<()> {
    // `singleton\singleton-rendercontrol.js:1274/1285` reads
    // `root.getBaseData().getMapList()` and then `list.getDataFromId(mapId)` /
    // `mapInfo.getName()`. The list is project `+0xA0`, a class-`0x190`
    // `loadDataList` (`0x494CE0` -> `0x48F120`), the record is the `0x320`-byte
    // object of factory case `0x48D7D7` (ctor `0x47F270`) and its loader is
    // `0x47FA80`. Without a decrypted section there is no list to answer, so the
    // member refuses by name; `srpg_map_list_answers_walked_records` covers the
    // decoded path.
    let mut ctx = Context::default();
    let value = crysirror_srpgstudio::script_js::base_data(&[], None, None, &mut ctx)?;
    let base = value.as_object().expect("the base-data object");
    let error = call_script_method(&base, "getMapList", &[], &mut ctx)
        .expect_err("the project map list is not decoded without a section");
    let message = error.to_string();
    assert!(message.contains("getMapList"), "{message}");
    assert!(
        message.contains("scene table"),
        "{message}"
    );
    assert!(message.contains("project +0xA0"), "{message}");
    assert!(
        message.contains("cannot be read without it"),
        "{message}"
    );
    Ok(())
}

#[test]
fn srpg_map_list_answers_walked_records() -> anyhow::Result<()> {
    // A list whose walk finished two records: the member answers the list and
    // `getDataFromId` answers each record; an id the walk did not reach fails by
    // name, because `0x45A730` would have compared it against every record's `+8`.
    let list = crysirror_srpgstudio::map_list::MapList {
        at: 0x14,
        count: 169,
        records: vec![
            crysirror_srpgstudio::map_list::MapRecord {
                index: 149,
                width: 20,
                height: 15,
                sortie_max: 5,
                sortie_positions: vec![],
                chapter: 1,
                battle_setup_displayable: 1,
                map_type: 0,
                map_scroll: 1,
                cells: vec![0; 300],
                cells_second: vec![0; 300],
                tile_text: String::new(),
                custom_script: String::new(),
                kind: 0,
                style: 0x20000,
                name: "map_new".to_string(),
                description: String::new(),
                sub_lists: [3, 3, 1, 0, 0, 0],
                place_units: [Vec::new(), Vec::new(), Vec::new()],
                tail_events: [0, 0, 0, 0, 0, 0],
        events: Default::default(),
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
                end: 0x136C,
                ..empty_map_record()
            },
            crysirror_srpgstudio::map_list::MapRecord {
                index: 90,
                width: 26,
                height: 22,
                sortie_max: 0,
                sortie_positions: vec![],
                chapter: 2,
                battle_setup_displayable: 0,
                map_type: 1,
                map_scroll: 0,
                cells: vec![0; 572],
                cells_second: vec![0; 572],
                tile_text: "tile_text_probe".to_string(),
                custom_script: String::new(),
                kind: 0,
                style: 0x20000,
                name: "map_name_probe".to_string(),
                description: String::new(),
                sub_lists: [4, 4, 1, 0, 0, 0],
                place_units: [Vec::new(), Vec::new(), Vec::new()],
                tail_events: [0, 0, 0, 0, 0, 0],
        events: Default::default(),
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
                end: 0x2000,
                ..empty_map_record()
            },
        ],
        stop: Some(
            "map record 3 of 169 at 0x2000: a named stop".to_string(),
        ),
        stop_at: 0x2000,
    };
    let decoded = Ok(list);
    let mut ctx = Context::default();
    let value = crysirror_srpgstudio::script_js::base_data(&[], Some(&decoded), None, &mut ctx)?;
    let base = value.as_object().expect("the base-data object");
    let returned = call_script_method(&base, "getMapList", &[], &mut ctx)
        .expect("the walked list answers");
    let list_object = returned.as_object().expect("the list is an object");
    let found = call_script_method(&list_object, "getDataFromId", &[149.into()], &mut ctx)
        .expect("record 1 is walked");
    let record = found.as_object().expect("the record is an object");
    let name = call_script_method(&record, "getName", &[], &mut ctx)?;
    assert_eq!(
        name.to_string(&mut ctx)
            .map_err(|error| anyhow::anyhow!("{error}"))?
            .to_std_string_escaped(),
        "map_new"
    );
    let width = call_script_method(&record, "getWidth", &[], &mut ctx)?;
    assert_eq!(
        width
            .to_number(&mut ctx)
            .map_err(|error| anyhow::anyhow!("{error}"))?,
        20.0
    );
    let error = call_script_method(&list_object, "getDataFromId", &[1.into()], &mut ctx)
        .expect_err("start map 1 is not among the walked records");
    let message = error.to_string();
    assert!(message.contains("getDataFromId(1)"), "{message}");
    assert!(message.contains("walk did not reach"), "{message}");
    Ok(())
}

#[test]
fn srpg_scene_controller_new_game_names_the_branch_the_project_selects() -> anyhow::Result<()> {
    // `newGame` is member 1 of `IScriptSceneController` (handler `0x438F80` →
    // `0x416530`). The handler stores project `+0x374` and forks on project
    // `+0x37C`: non-zero enters the rest scene (6) after setting the session
    // mode cell `+0x56FA8` to 2; zero prepares the start map (`0x418A50` →
    // `0x45A730`, project map list `+0xA0`) and enters scene 3 (BATTLESETUP).
    // The rest branch answers its named stop; the map branch runs when the walk
    // finished the record, and hands the install to the driver through
    // `take_new_game_request`.
    let mut ctx = Context::default();
    let map_branch = crysirror_srpgstudio::script_js::scene_controller(
        0,
        crysirror_srpgstudio::script_js::NewGameStart {
            start_map: 1,
            rest_entry: 0,
            start_map_walked: true,
            map_count: 169,
            map_walked: 169,
        },
        &mut ctx,
    )?;
    let object = map_branch.as_object().expect("the scene controller");
    assert!(
        !crysirror_srpgstudio::script_js::take_new_game_request(),
        "no request is pending before the call"
    );
    let returned = call_script_method(&object, "newGame", &[], &mut ctx)
        .expect("the start-map branch runs: the walk finished the record");
    assert!(
        returned.is_undefined(),
        "newGame answers undefined: {returned:?}"
    );
    assert!(
        crysirror_srpgstudio::script_js::take_new_game_request(),
        "the install and the scene-3 dispatch are the driver's work"
    );
    assert!(
        !crysirror_srpgstudio::script_js::take_new_game_request(),
        "the request is drained once"
    );

    // A walk that does not carry the id cannot install anything: the call names
    // the lookup instead of pushing a scene this copy's engine never enters.
    let missing = crysirror_srpgstudio::script_js::scene_controller(
        0,
        crysirror_srpgstudio::script_js::NewGameStart {
            start_map: 1,
            rest_entry: 0,
            start_map_walked: false,
            map_count: 169,
            map_walked: 169,
        },
        &mut ctx,
    )?;
    let object = missing.as_object().expect("the scene controller");
    let error = call_script_method(&object, "newGame", &[], &mut ctx)
        .expect_err("the walk does not carry start map 1");
    let message = error.to_string();
    assert!(message.contains("start map 1"), "{message}");
    assert!(message.contains("169 of 169"), "{message}");
    assert!(message.contains("none carries id 1"), "{message}");
    assert!(
        !crysirror_srpgstudio::script_js::take_new_game_request(),
        "a refused call requests nothing"
    );

    let rest_branch = crysirror_srpgstudio::script_js::scene_controller(
        0,
        crysirror_srpgstudio::script_js::NewGameStart {
            start_map: 1,
            rest_entry: 7,
            ..Default::default()
        },
        &mut ctx,
    )?;
    let object = rest_branch.as_object().expect("the scene controller");
    let error = call_script_method(&object, "newGame", &[], &mut ctx)
        .expect_err("the rest-area tables are not decoded");
    let message = error.to_string();
    assert!(message.contains("+0x37C is 0x7"), "{message}");
    assert!(message.contains("rest scene (6)"), "{message}");
    assert!(message.contains("+0x56FA8"), "{message}");
    Ok(())
}

#[test]
fn srpg_session_map_info_answers_the_record_cells_the_battlesetup_frame_reads() -> anyhow::Result<()> {
    // `session.getCurrentMapInfo()` answers null before `newGame` installs a
    // map (the stock `CurrentMap.prepareMap` null branch), and after the
    // install it answers the map-info object built over the `0x320`-byte map
    // record: each member answers the record cell its native getter reads, and
    // a member whose cell or list is not decoded still fails by name.
    let mut ctx = Context::default();
    let value = crysirror_srpgstudio::script_js::game_session(None, None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    let map = call_script_method(&session, "getCurrentMapInfo", &[], &mut ctx)?;
    assert!(map.is_null(), "no map is installed yet: {map:?}");

    let record = crysirror_srpgstudio::map_list::MapRecord {
        index: 1,
        width: 20,
        height: 15,
        sortie_max: 2,
        sortie_positions: vec![(3, 4), (5, 6)],
        chapter: 1,
        battle_setup_displayable: 0,
        map_type: 0,
        map_scroll: 0,
        cells: vec![0; 300],
        cells_second: vec![0; 300],
        tile_text: String::new(),
        custom_script: String::new(),
        kind: 0,
        style: 0x20000,
        name: "map_new".to_string(),
        description: String::new(),
        sub_lists: [3, 3, 1, 0, 0, 2],
        place_units: [Vec::new(), Vec::new(), Vec::new()],
        tail_events: [0, 0, 0, 0, 0, 0],
        events: Default::default(),
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0x136C,
        ..empty_map_record()
    };
    let value = crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    let map = call_script_method(&session, "getCurrentMapInfo", &[], &mut ctx)?;
    let map = map.as_object().expect("the installed map answers an object");

    // `CurrentMap.prepareMap` bounds the division area by the two size cells
    // (`singleton\singleton-currentmap.js:15/16`), and `0x445B50` bounds a chip
    // index by `[+0x24]*[+0x20]`: the answered numbers are the record's own
    // `+0x20`/`+0x24`, not a copy this port keeps beside them.
    let width = call_script_method(&map, "getMapWidth", &[], &mut ctx)?;
    assert_eq!(width.as_number(), Some(20.0), "{width:?}");
    let height = call_script_method(&map, "getMapHeight", &[], &mut ctx)?;
    assert_eq!(height.as_number(), Some(15.0), "{height:?}");
    // The remaining answered cells: `+8`, `+0x18`, `+0x2C`, `+0x28`, the two
    // `+0x30` words, `+0x1C4`, `+0x1C0 != 0` and `+0x1C8 != 0`.
    let id = call_script_method(&map, "getId", &[], &mut ctx)?;
    assert_eq!(id.as_number(), Some(1.0), "{id:?}");
    let name = call_script_method(&map, "getName", &[], &mut ctx)?;
    assert_eq!(
        name.as_string().map(|text| text.to_std_string_escaped()),
        Some("map_new".to_string())
    );
    let map_name = call_script_method(&map, "getMapName", &[], &mut ctx)?;
    assert_eq!(
        map_name.as_string().map(|text| text.to_std_string_escaped()),
        Some(String::new()),
        "the tile text is the record's +0x28C"
    );
    let chapter = call_script_method(&map, "getChapterNumber", &[], &mut ctx)?;
    assert_eq!(chapter.as_number(), Some(1.0), "{chapter:?}");
    let sortie = call_script_method(&map, "getSortieMaxCount", &[], &mut ctx)?;
    assert_eq!(sortie.as_number(), Some(2.0), "{sortie:?}");
    for (member, expected) in [
        ("getSortiePosX", (3.0, 5.0)),
        ("getSortiePosY", (4.0, 6.0)),
    ] {
        for (slot, answer) in [0, 1].into_iter().zip([expected.0, expected.1]) {
            let value = call_script_method(
                &map,
                member,
                &[JsValue::from(f64::from(slot))],
                &mut ctx,
            )?;
            assert_eq!(value.as_number(), Some(answer), "{member}({slot}): {value:?}");
        }
        // `0x43EED8`: an index outside `0..[+0x28]` answers `-1`, so the call
        // site cannot read past the block the loader copied.
        for outside in [2, -1] {
            let value = call_script_method(
                &map,
                member,
                &[JsValue::from(f64::from(outside))],
                &mut ctx,
            )?;
            assert_eq!(value.as_number(), Some(-1.0), "{member}({outside}): {value:?}");
        }
    }
    let map_type = call_script_method(&map, "getMapType", &[], &mut ctx)?;
    assert_eq!(map_type.as_number(), Some(0.0), "{map_type:?}");
    let displayable = call_script_method(&map, "isBattleSetupScreenDisplayable", &[], &mut ctx)?;
    assert_eq!(displayable.as_boolean(), Some(false), "{displayable:?}");
    let scroll = call_script_method(&map, "isMapScroll", &[], &mut ctx)?;
    assert_eq!(scroll.as_boolean(), Some(false), "{scroll:?}");

    // The members whose cell or list is not decoded refuse through the same
    // trap, naming the member, the installed record and the map-info debt: no
    // unlisted name may answer a zero or `undefined`.
    for member in ["getNoSuchMapMember"] {
        let error = call_script_method(&map, member, &[], &mut ctx)
            .expect_err("an undecoded member refuses by name");
        let message = error.to_string();
        assert!(
            message.contains(&format!("IScriptMapInfo.{member}")),
            "{message}"
        );
        assert!(message.contains("record index 1"), "{message}");
        assert!(message.contains("20x15"), "{message}");
    }
    Ok(())
}

#[test]
fn srpg_session_draw_members_take_the_native_argument_shapes() -> anyhow::Result<()> {
    // `MapLayer` calls the three map draw entries as `drawMapSet(0, 0)` (`:192`),
    // `drawMapGrid(0x0, 64)` (`:194`) and `drawUnitSet(true, true, true, i, i2)`
    // (`:215`). The argument shape is the native one in every state, so a
    // drifting call site is told by name instead of silently drawing nothing.
    //
    // What each entry then does is its own guard, not a blanket zero:
    // - `drawMapSet` blits nothing until map state 0 is set: `0x403FC0` returns
    //   when `[0x502FB4]+0x268` is clear (`0x403FCE`, again at `0x4060F4`), and
    //   `setMapState` is that word's only writer (`0x43E01A`, index 0). Clear is
    //   the native early return and answers `undefined`; set means the record's
    //   cells would go through the chip lists at `[0x503270]+0x490`/`+0x4D0`,
    //   which stay undecoded, so that state names them instead of presenting an
    //   empty map.
    // - `drawMapGrid` has no state gate: `0x43DDD0` draws the cell grid with
    //   the call's colour/alpha arguments whenever a record is installed, so an
    //   installed record names the undecoded cell size and scroll origin.
    // - `drawUnitSet` over the record's empty unit lists is the native empty
    //   loop and answers `undefined`; a non-empty list names the unit chip
    //   graphics block `[0x503270]+0x4D0` whose class-0x12C records this copy
    //   does not carry (a separate test pins that message).
    crysirror_srpgstudio::script_js::reset_session_scalars();
    let mut ctx = Context::default();
    let record = crysirror_srpgstudio::map_list::MapRecord {
        index: 1,
        width: 20,
        height: 15,
        sortie_max: 0,
        sortie_positions: vec![],
        chapter: 1,
        battle_setup_displayable: 1,
        map_type: 0,
        map_scroll: 1,
        cells: vec![0; 300],
        cells_second: vec![0; 300],
        tile_text: String::new(),
        custom_script: String::new(),
        kind: 0,
        style: 0x20000,
        name: "map_new".to_string(),
        description: String::new(),
        sub_lists: [0, 0, 0, 0, 0, 0],
        place_units: [Vec::new(), Vec::new(), Vec::new()],
        tail_events: [0, 0, 0, 0, 0, 0],
        events: Default::default(),
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0x136C,
        ..empty_map_record()
    };
    let calls: [(&str, &[f64]); 3] = [
        ("drawMapSet", &[0.0, 0.0]),
        ("drawMapGrid", &[0.0, 64.0]),
        ("drawUnitSet", &[1.0, 1.0, 1.0, 0.0, 0.0]),
    ];
    for (member, args) in calls {
        let args: Vec<JsValue> = args.iter().copied().map(JsValue::from).collect();
        for installed in [false, true] {
            let value = crysirror_srpgstudio::script_js::game_session(
                installed.then_some(&record),
                None,
                &mut ctx,
            )?;
            let session = value.as_object().expect("the session object");
            // With no record every entry is the native early return; with one,
            // only the grid draws without the map-state gate, and only the map
            // blit draws once `setMapState(0, -1)` has set it.
            let draws = installed && member == "drawMapGrid";
            let answer = call_script_method(&session, member, &args, &mut ctx);
            if draws {
                let message = answer
                    .expect_err("an installed record's grid needs a lent draw state")
                    .to_string();
                assert!(message.contains("draw"), "{message}");
                assert!(message.contains("no draw state lent"), "{message}");
            } else {
                let answer = answer?;
                assert!(
                    answer.is_undefined(),
                    "{member} with installed={installed}: {answer:?}"
                );
            }
            let short = &args[..args.len() - 1];
            let error = call_script_method(&session, member, short, &mut ctx)
                .expect_err("the native argument count is enforced");
            let message = error.to_string();
            assert!(message.contains(member), "{message}");
            assert!(message.contains("argument(s)"), "{message}");
        }
    }
    // `setMapState(0, -1)` is the one writer of the map blitter's gate
    // (`0x43E000` stores `value == -1`), and `isMapState` answers the word the
    // native writes (`0x43E030`: `-1` clear, `0` set).
    crysirror_srpgstudio::script_js::reset_session_scalars();
    let value = crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    let zero = [JsValue::from(0.0)];
    let state = |ctx: &mut Context| -> anyhow::Result<Option<f64>> {
        Ok(call_script_method(&session, "isMapState", &zero, ctx)?.as_number())
    };
    assert_eq!(state(&mut ctx)?, Some(-1.0), "a fresh host starts clear");
    call_script_method(
        &session,
        "setMapState",
        &[JsValue::from(0.0), JsValue::from(-1.0)],
        &mut ctx,
    )?;
    assert_eq!(state(&mut ctx)?, Some(0.0), "setMapState(0, -1) sets word 0");
    // An index above `8` is outside the array: the setter ignores it
    // (`0x43E009`) and the getter answers `-1` (`0x43E05A`).
    call_script_method(
        &session,
        "setMapState",
        &[JsValue::from(9.0), JsValue::from(-1.0)],
        &mut ctx,
    )?;
    let answer = call_script_method(&session, "isMapState", &[JsValue::from(9.0)], &mut ctx)?;
    assert_eq!(answer.as_number(), Some(-1.0), "index 9 is outside the array");
    // The compare is on the 16-bit word (`0x43E012`), so `0` clears it again.
    call_script_method(
        &session,
        "setMapState",
        &[JsValue::from(0.0), JsValue::from(0.0)],
        &mut ctx,
    )?;
    assert_eq!(state(&mut ctx)?, Some(-1.0), "a zero argument clears word 0");
    // With word 0 set, the record's cell arrays reach the chip drawing; the
    // member now DRAWS through the lent frame state, so a direct call outside
    // a frame refuses by name (the drawing itself is pinned by the title
    // map-chip tests that lend a DrawState).
    call_script_method(
        &session,
        "setMapState",
        &[JsValue::from(0.0), JsValue::from(-1.0)],
        &mut ctx,
    )?;
    let error = call_script_method(
        &session,
        "drawMapSet",
        &[JsValue::from(0.0), JsValue::from(0.0)],
        &mut ctx,
    )
    .expect_err("a direct draw call outside a frame refuses by name");
    let message = error.to_string();
    assert!(message.contains("draw state lent"), "{message}");
    Ok(())
}

#[test]
fn srpg_session_draw_unit_set_names_the_state_it_cannot_draw_from() -> anyhow::Result<()> {
    // `session.drawUnitSet(flag, flag, flag, index, index2)` is the unit
    // renderer body `0x43DF90` (five declared arguments; the dispatch pushes
    // `argc` plus the arguments and the body pops `argc + 5`). It publishes the
    // two animation indices at `session+0x56F4C`/`+0x56F50` and runs
    // `0x404190`, whose per-unit placement is
    // `[session+0xF08] * map_x - scroll_x + +0x29C`, and whose chip lookup
    // `0x48E660` reads the class record's `+0x10`/`+0x14` graphics pair (with
    // the unit's `+0xE8` keyword substituted by `0x405D10`) against the unit
    // chip block `[0x503270]+0x490` list 1. A call with no lent frame state, an
    // undecoded sheet set or a class list that cannot resolve the unit names
    // exactly that construct instead of drawing a unit layer from nothing.
    use crysirror_srpgstudio::map_list::PlaceUnit;
    let unit = PlaceUnit {
        index: 0,
        name: "unit_name_probe".to_string(),
        description: "test_desc".to_string(),
        map_x: 10,
        map_y: 9,
        level: 1,
        word_54: 0,
        unit_type: 4,
        importance: 7,
        import_src_id: 0xFFFF_FFFF,
        original_motion_color: 0,
        hp: 21,
        exp: 22,
        sortie_state: 0,
        alive_state: 0,
        wait: 0,
        invisible: 0,
        immortal: 0,
        injury: 0,
        action_stop: 0,
        class_up_count: 0,
        item_ids: [0xFFFF_FFFF; 20],
        parameters: [21, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        skill_reference_count: 0,
        custom_script: String::new(),
    };
    let mut ctx = Context::default();
    let mut record = crysirror_srpgstudio::map_list::MapRecord {
        index: 1,
        width: 25,
        height: 18,
        sortie_max: 0,
        sortie_positions: vec![],
        chapter: 1,
        battle_setup_displayable: 1,
        map_type: 0,
        map_scroll: 1,
        cells: vec![0; 450],
        cells_second: vec![0; 450],
        tile_text: "OP".to_string(),
        custom_script: String::new(),
        kind: 0,
        style: 0x20000,
        name: "OP".to_string(),
        description: String::new(),
        sub_lists: [0, 0, 0, 1, 0, 0],
        place_units: [vec![unit.clone()], Vec::new(), Vec::new()],
        tail_events: [0; 6],
        events: Default::default(),
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0x4587AC,
        ..empty_map_record()
    };
    let value = crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    let args: Vec<JsValue> = [1.0, 1.0, 1.0, 0.0, 0.0]
        .iter()
        .copied()
        .map(JsValue::from)
        .collect();
    // A direct call outside a frame refuses by name: the chip cells are pushed
    // into the lent frame state, not into a private one.
    let error = call_script_method(&session, "drawUnitSet", &args, &mut ctx)
        .expect_err("a direct draw call outside a frame refuses by name");
    let message = error.to_string();
    assert!(message.contains("draw state lent"), "{message}");
    // With a lent frame state but no decoded unit chip sheets, the member names
    // the sheet set it cannot slice.
    let draw = std::rc::Rc::new(std::cell::RefCell::new(
        crysirror_srpgstudio::draw::DrawState::new([640, 480]),
    ));
    draw.borrow_mut()
        .set_map_chip_size(crysirror_srpgstudio::map_chip::DEFAULT_CHIP_SIZE);
    let error = {
        let _lend = crysirror_srpgstudio::draw::lend(std::rc::Rc::clone(&draw));
        let value =
            crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
        let session = value.as_object().expect("the session object");
        call_script_method(&session, "drawUnitSet", &args, &mut ctx)
            .expect_err("an undecoded sheet set fails by name")
    };
    let message = error.to_string();
    assert!(message.contains("unit char-chip sheets"), "{message}");
    assert!(message.contains("unit chip"), "{message}");
    // The unit's class resolves through the class list; with none loaded the
    // member names that list, the way the native head-node fallback cannot be
    // reconstructed.
    let error = {
        draw.borrow_mut().install_unit_chip_sheets(Some(Vec::new()));
        let _lend = crysirror_srpgstudio::draw::lend(std::rc::Rc::clone(&draw));
        let value =
            crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
        let session = value.as_object().expect("the session object");
        call_script_method(&session, "drawUnitSet", &args, &mut ctx)
            .expect_err("an unresolved class fails by name")
    };
    let message = error.to_string();
    assert!(message.contains("class id 0"), "{message}");
    assert!(message.contains("class list"), "{message}");
    // An empty unit list is still the native empty loop and draws nothing,
    // whatever the sheet state is.
    record.place_units.clone_from(&[Vec::new(), Vec::new(), Vec::new()]);
    let value = crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    let answer = call_script_method(&session, "drawUnitSet", &args, &mut ctx)?;
    assert!(answer.is_undefined(), "the empty list draws nothing: {answer:?}");
    Ok(())
}


    #[test]
fn srpg_session_terrain_member_keeps_the_native_null_arms_and_names_the_chip_lists(
) -> anyhow::Result<()> {
// `session.getTerrainFromPos(x, y, flag)` is `IScriptGameSession` slot 24
    // (`0x43D8E0`): the body reads the third argument as a `VARIANT_BOOL`
    // (`cmp word [ebp+0x14], -1`), calls `0x403990(x, y, flag, 0, 0)` and
    // answers `[record+0x114]` (AddRef through vtable slot 1). The helper's own
    // early returns are the null answers: no installed record
    // (`[0x502FB4]+0x264` at `0x4039A8`), a negative coordinate
    // (`0x4039B5`/`0x4039C0`) and a coordinate past the record's `+0x20`/`+0x24`
    // size (`0x4039CD`/`0x4039D5`). An in-bounds cell resolves through the
    // class-`0x12C` chip lists at `[0x503270]+0x490`/`+0x4D0` and the terrain
    // tables at `+0x210`/`+0x214` (`0x48ED80`), which stay undecoded, so that
    // state names them instead of inventing a terrain.
    crysirror_srpgstudio::script_js::reset_session_scalars();
    let mut ctx = Context::default();
    let flags = JsValue::from(true);
    // No installed record: the helper's first guard.
    let value = crysirror_srpgstudio::script_js::game_session(None, None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    let answer = call_script_method(
        &session,
        "getTerrainFromPos",
        &[JsValue::from(0.0), JsValue::from(0.0), flags.clone()],
        &mut ctx,
    )?;
    assert!(answer.is_null(), "no map answers null: {answer:?}");
    // A record whose two arrays differ, so the flag's array choice is visible.
    let mut record = crysirror_srpgstudio::map_list::MapRecord {
        index: 1,
        width: 20,
        height: 15,
        sortie_max: 0,
        sortie_positions: vec![],
        chapter: 1,
        battle_setup_displayable: 1,
        map_type: 0,
        map_scroll: 1,
        cells: vec![0; 300],
        cells_second: vec![0; 300],
        tile_text: String::new(),
        custom_script: String::new(),
        kind: 0,
        style: 0x20000,
        name: "map_new".to_string(),
        description: String::new(),
        sub_lists: [0, 0, 0, 0, 0, 0],
        place_units: [Vec::new(), Vec::new(), Vec::new()],
        tail_events: [0, 0, 0, 0, 0, 0],
        events: Default::default(),
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0x136C,
        ..empty_map_record()
    };
    record.cells_second[2 * 20 + 1] = 0x2002_0100;
    let value = crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    // The native bounds: `x <= width - 1` and `y <= height - 1` after the
    // negative test, so both edges are the helper's null.
    for (x, y) in [(-1.0, 0.0), (0.0, -1.0), (20.0, 0.0), (0.0, 15.0)] {
        let answer = call_script_method(
            &session,
            "getTerrainFromPos",
            &[JsValue::from(x), JsValue::from(y), flags.clone()],
            &mut ctx,
        )?;
        assert!(
            answer.is_null(),
            "({x}, {y}) is outside the map and answers null: {answer:?}"
        );
    }
    // An in-bounds cell names the undecoded chip and terrain tables, and the
    // flag selects `+0x224` (`true`) or `+0x220` (`false`).
    let error = call_script_method(
        &session,
        "getTerrainFromPos",
        &[JsValue::from(1.0), JsValue::from(2.0), flags.clone()],
        &mut ctx,
    )
    .expect_err("an in-bounds cell names the decoder's own error arm");
    let message = error.to_string();
    assert!(message.contains("getTerrainFromPos(1, 2, true)"), "{message}");
    assert!(message.contains("0x20020100"), "{message}");
    assert!(message.contains("+0x490"), "{message}");
    assert!(message.contains("chip 2"), "{message}");
    assert!(message.contains("+0x214 is empty"), "{message}");
    assert!(message.contains("0x48EE52"), "{message}");
    assert!(message.contains("map scene"), "{message}");
    let error = call_script_method(
        &session,
        "getTerrainFromPos",
        &[JsValue::from(1.0), JsValue::from(2.0), JsValue::from(false)],
        &mut ctx,
    )
    .expect_err("the false flag reads the +0x220 array");
    let message = error.to_string();
    assert!(message.contains("getTerrainFromPos(1, 2, false)"), "{message}");
    assert!(message.contains("0x00000000"), "{message}");
    assert!(message.contains("chip 0"), "{message}");
    // The native argument count is enforced before any cell is read.
    let error = call_script_method(
        &session,
        "getTerrainFromPos",
        &[JsValue::from(1.0), JsValue::from(2.0)],
        &mut ctx,
    )
    .expect_err("the native argument count is enforced");
    let message = error.to_string();
    assert!(message.contains("getTerrainFromPos"), "{message}");
    assert!(message.contains("argument(s)"), "{message}");
    Ok(())
}

#[test]
fn srpg_session_stores_the_two_words_the_battlesetup_entry_sets() -> anyhow::Result<()> {
    // `scene\scene-battlesetup.js:111` stores `session.setStartEndType(
    // StartEndType.NONE)` and `singleton\singleton-currentmap.js:170` stores
    // `session.setMapBoundaryValue(1)`. The native cells are
    // `[0x502FB4]+0x56F70` (`0x43D7C0` stores the word, `0x43D7A0` reads it) and
    // `[0x502FB4]+0x4F200` (`0x43D690` stores `max(value, 0)`, `0x43D670` reads
    // it). The constructor's values are measured: `0x402305` writes `7`
    // (`StartEndType.NONE`) and `0x401251` writes `0`.
    crysirror_srpgstudio::script_js::reset_session_scalars();
    let mut ctx = Context::default();
    let value = crysirror_srpgstudio::script_js::game_session(None, None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    for (member, expected) in [("getStartEndType", 7.0), ("getMapBoundaryValue", 0.0)] {
        let answer = call_script_method(&session, member, &[], &mut ctx)?;
        assert_eq!(answer.as_number(), Some(expected), "{member} at start-up");
    }
    // The setter stores the argument (`0x43D7C0` has no range check).
    for (setter, getter, argument, expected) in [
        ("setStartEndType", "getStartEndType", 9.0, 9.0),
        ("setMapBoundaryValue", "getMapBoundaryValue", 2.0, 2.0),
        // `0x43D690` clamps a negative argument to `0` (`cmovg`).
        ("setMapBoundaryValue", "getMapBoundaryValue", -4.0, 0.0),
    ] {
        call_script_method(&session, setter, &[JsValue::from(argument)], &mut ctx)?;
        let answer = call_script_method(&session, getter, &[], &mut ctx)?;
        assert_eq!(answer.as_number(), Some(expected), "{setter}({argument})");
    }
    // A fresh host re-seeds the constructor's values, so one playthrough cannot
    // inherit the previous one's words.
    crysirror_srpgstudio::script_js::reset_session_scalars();
    let value = crysirror_srpgstudio::script_js::game_session(None, None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    let answer = call_script_method(&session, "getStartEndType", &[], &mut ctx)?;
    assert_eq!(answer.as_number(), Some(7.0), "a new host starts at NONE");
    // A session with no installed map answers null for every list member: the
    // native bodies compare `[0x502FB4]+0x264` before the list read and write a
    // null out-parameter (`0x43D3A9`..`0x43D3B0`).
    for member in [
        "getEnemyList",
        "getAllyList",
        "getGuestList",
        "getPlaceEventList",
        "getOpeningEventList",
    ] {
        let answer = call_script_method(&session, member, &[], &mut ctx)?;
        assert!(answer.is_null(), "{member} is null without a map: {answer:?}");
    }
    Ok(())
}

#[test]
fn srpg_session_lists_answer_the_record_cells_the_entry_reads() -> anyhow::Result<()> {
    // Every list member is one record cell, and the answer is the script
    // engine's generic list object (`0x423E20`), which `AllUnitList.*` walks
    // with `getCount`/`getData` (`singleton\singleton-unitlist.js:65`). The
    // counts below are the cells the loader writes: the three class-0 object
    // lists at `+0x228`/`+0x230`/`+0x294` (`sub_lists[3..6]`) and the six
    // class-`0x1F4` event lists at `+0x238`..`+0x24C` (`0x47FF3C..0x47FF9E`).
    let mut ctx = Context::default();
    let record = crysirror_srpgstudio::map_list::MapRecord {
        index: 1,
        width: 20,
        height: 15,
        sortie_max: 0,
        sortie_positions: vec![],
        chapter: 1,
        battle_setup_displayable: 1,
        map_type: 0,
        map_scroll: 1,
        cells: vec![0; 300],
        cells_second: vec![0; 300],
        tile_text: String::new(),
        custom_script: String::new(),
        kind: 0,
        style: 0x20000,
        name: "map_new".to_string(),
        description: String::new(),
        sub_lists: [0, 0, 0, 0, 0, 0],
        place_units: [Vec::new(), Vec::new(), Vec::new()],
        tail_events: [3, 4, 5, 6, 7, 8],
        events: Default::default(),
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0x136C,
        ..empty_map_record()
    };
    let expected: [(&str, f64, &str); 6] = [
        ("getPlaceEventList", 3.0, "+0x238"),
        ("getAutoEventList", 4.0, "+0x23C"),
        ("getTalkEventList", 5.0, "+0x240"),
        ("getOpeningEventList", 6.0, "+0x244"),
        ("getEndingEventList", 7.0, "+0x248"),
        ("getCommunicationEventList", 8.0, "+0x24C"),
    ];
    for (member, count, _offset) in expected {
        let value = crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
        let session = value.as_object().expect("the session object");
        let list = call_script_method(&session, member, &[], &mut ctx)?;
        let list = list.as_object().expect("a list object");
        let answer = call_script_method(&list, "getCount", &[], &mut ctx)?;
        assert_eq!(answer.as_number(), Some(count), "{member} count");
        // All six event lists retain their walked elements; this fixture declares
        // `count` entries in `tail_events` while retaining none in `events`, so
        // `getData(0)` refuses by name rather than fabricating an element.
        let error = call_script_method(&list, "getData", &[JsValue::from(0.0)], &mut ctx)
            .expect_err("a missing event element is not fabricated");
        let message = error.to_string();
        assert!(message.contains(member), "{message}");
        assert!(
            message.contains(&format!("declares {} element(s)", count as usize)),
            "{message}"
        );
        assert!(message.contains("does not fabricate"), "{message}");
        // A name outside the list's two members fails by name.
        let error = call_script_method(&list, "getDataArray", &[], &mut ctx)
            .expect_err("the list declares only getCount/getData");
        assert!(
            error.to_string().contains("does not declare \"getDataArray\""),
            "{error}"
        );
    }
    Ok(())
}

#[test]
fn srpg_opening_event_element_answers_the_battle_setup_members() -> anyhow::Result<()> {
    // `EventChecker._checkEvent` (`utility\utility-event.js`) reads
    // `getExecutedMark()`/`isEvent()`, then `CapsuleEvent` reads
    // `getAssociateRecollectionEvent()`, `setExecutedMark(...)`,
    // `useCachedEventPage(true)` and `startEvent()`. The element below is the
    // `0x1F4` record's measured shape: id `+8 = 0`, type `+0x20 = 4` (`OPENING`),
    // enable `+0x5C = 1`, recollection pair `+0x50`/`+0x54 = 0`, one
    // condition-free page with command type `0x579` (the retail start map's
    // element, `0x44ABBA`).
    crysirror_srpgstudio::script_js::reset_opening_event_state();
    let mut ctx = Context::default();
    let record = crysirror_srpgstudio::map_list::MapRecord {
        index: 1,
        width: 20,
        height: 15,
        sortie_max: 0,
        sortie_positions: vec![],
        chapter: 1,
        battle_setup_displayable: 1,
        map_type: 0,
        map_scroll: 1,
        cells: vec![0; 300],
        cells_second: vec![0; 300],
        tile_text: String::new(),
        custom_script: String::new(),
        kind: 0,
        style: 0x20000,
        name: "OP".to_string(),
        description: String::new(),
        sub_lists: [0, 0, 0, 1, 0, 0],
        place_units: [Vec::new(), Vec::new(), Vec::new()],
        tail_events: [0, 0, 0, 1, 0, 0],
        events: [
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![crysirror_srpgstudio::map_list::MapEvent {
            id: 0,
            kind: 4,
            enabled: 1,
            recollection_gate: 0,
            recollection_id: 0,
            pages: vec![crysirror_srpgstudio::map_list::MapEventPage {
                index: 0,
                condition: 0,
                condition_data: None,
                commands: vec![crysirror_srpgstudio::map_list::MapEventCommand {
                    index: 0,
                    type_id: 0x579,
                    words: Some(vec![0, 0, 0]),
                    offset: 0,
                }],
                offset: 0,
            }],
        }],
            Vec::new(),
            Vec::new(),
        ],
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0x4587AC,
        ..empty_map_record()
    };
    let value = crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    let list = call_script_method(&session, "getOpeningEventList", &[], &mut ctx)?;
    let list = list.as_object().expect("a list object");
    let count = call_script_method(&list, "getCount", &[], &mut ctx)?;
    assert_eq!(count.as_number(), Some(1.0), "the +0x244 count");
    let event = call_script_method(&list, "getData", &[JsValue::from(0.0)], &mut ctx)?;
    let event = event.as_object().expect("an element object");
    // A fresh element answers `FREE` (0): the install `0x418D80` seeds every
    // registry node with `+0xC = 0` and `0x415EC0` reads that cell.
    let mark = call_script_method(&event, "getExecutedMark", &[], &mut ctx)?;
    assert_eq!(mark.as_number(), Some(0.0), "a fresh event is FREE");
    // `0x416200`: the `+0x5C` gate is set and the one page has no condition.
    let is_event = call_script_method(&event, "isEvent", &[], &mut ctx)?;
    assert_eq!(is_event.as_boolean(), Some(true));
    // `0x443B5F`: a zero `+0x50` answers null before the table is touched.
    let reco = call_script_method(&event, "getAssociateRecollectionEvent", &[], &mut ctx)?;
    assert!(reco.is_null());
    call_script_method(&event, "setExecutedMark", &[JsValue::from(1.0)], &mut ctx)?;
    let mark = call_script_method(&event, "getExecutedMark", &[], &mut ctx)?;
    assert_eq!(mark.as_number(), Some(1.0), "setExecutedMark stores EXECUTED");
    call_script_method(&event, "useCachedEventPage", &[JsValue::from(true)], &mut ctx)?;
    // `startEvent` selects the measured page and queues it for the frame
    // driver (the native pushes the page's list to the machine inside the
    // call; a JS native cannot re-enter the hook runner).
    let started = call_script_method(&event, "startEvent", &[], &mut ctx)?;
    assert!(started.is_undefined(), "startEvent answers nothing: {started:?}");
    let queued = crysirror_srpgstudio::script_js::take_opening_event_start();
    assert_eq!(queued.len(), 1, "the selected page is queued for the driver");
    assert_eq!(queued[0].index, 0, "the measured page index");
    assert_eq!(queued[0].commands.len(), 1, "the measured command");
    assert_eq!(queued[0].commands[0].type_id, 0x579, "the opening command class");
    assert_eq!(
        queued[0].commands[0].words.as_deref(),
        Some(&[0, 0, 0][..]),
        "the 0x486B80 three-word body rides with the page"
    );
    // An index past the count is the native `getData` miss (`0x438AC0`).
    let miss = call_script_method(&list, "getData", &[JsValue::from(1.0)], &mut ctx)?;
    assert!(miss.is_null(), "an index past the count answers null");
    // A member outside the measured six fails by name.
    let error = call_script_method(&event, "getId", &[], &mut ctx)
        .expect_err("the element answers only the measured members");
    assert!(
        error.to_string().contains("does not declare \"getId\""),
        "{error}"
    );
    Ok(())
}
#[test]
fn srpg_session_lists_answer_the_class_0_units_the_unit_getters_read() -> anyhow::Result<()> {
    // The three class-0 unit lists answer elements, not a refusal. The answer is
    // the `IScriptUnit` wrapper (typelib table `0x14E044`, vtable `0x4DFB04`,
    // `[wrapper+4]` = the class-0 record), so each answered member returns the
    // cell its own body reads; an index past the retained elements is the
    // engine's own null (`0x438AC0`'s miss arm).
    use crysirror_srpgstudio::map_list::PlaceUnit;
    let unit = PlaceUnit {
        index: 0,
        name: "unit_name_probe".to_string(),
        description: "test_desc".to_string(),
        map_x: 10,
        map_y: 9,
        level: 1,
        word_54: 0,
        unit_type: 4,
        importance: 7,
        import_src_id: 0xFFFF_FFFF,
        original_motion_color: 0x1020_3040,
        hp: 21,
        exp: 22,
        sortie_state: 0,
        alive_state: 0,
        wait: 0,
        invisible: 1,
        immortal: 0,
        injury: 1,
        action_stop: 0,
        class_up_count: 3,
        item_ids: [0xFFFF_FFFF; 20],
        parameters: [21, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        skill_reference_count: 3,
        custom_script: String::new(),
    };
    let mut ctx = Context::default();
    let record = crysirror_srpgstudio::map_list::MapRecord {
        index: 1,
        width: 25,
        height: 18,
        sortie_max: 0,
        sortie_positions: vec![],
        chapter: 1,
        battle_setup_displayable: 1,
        map_type: 0,
        map_scroll: 1,
        cells: vec![0; 450],
        cells_second: vec![0; 450],
        tile_text: "OP".to_string(),
        custom_script: String::new(),
        kind: 0,
        style: 0x20000,
        name: "OP".to_string(),
        description: String::new(),
        sub_lists: [0, 0, 0, 1, 0, 0],
        place_units: [vec![unit.clone()], Vec::new(), Vec::new()],
        tail_events: [0; 6],
        events: Default::default(),
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0x4587AC,
        ..empty_map_record()
    };
    let value = crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    let list = call_script_method(&session, "getEnemyList", &[], &mut ctx)?;
    let list = list.as_object().expect("a list object");
    let count = call_script_method(&list, "getCount", &[], &mut ctx)?;
    assert_eq!(count.as_number(), Some(1.0), "the enemy list count");
    let element = call_script_method(&list, "getData", &[JsValue::from(0.0)], &mut ctx)?;
    let element = element.as_object().expect("a unit object");
    let numbers: [(&str, f64); 11] = [
        ("getUnitType", 4.0),
        ("getImportance", 7.0),
        ("getOriginalMotionColor", 270_544_960.0),
        ("getMapX", 10.0),
        ("getMapY", 9.0),
        ("getLv", 1.0),
        ("getHp", 21.0),
        ("getExp", 22.0),
        ("getAliveState", 0.0),
        ("getSortieState", 0.0),
        ("getClassUpCount", 3.0),
    ];
    for (member, expected) in numbers {
        let answer = call_script_method(&element, member, &[], &mut ctx)?;
        assert_eq!(answer.as_number(), Some(expected), "{member}");
    }
    for (member, expected) in [("isWait", false), ("isInvisible", true), ("isInjury", true)] {
        let answer = call_script_method(&element, member, &[], &mut ctx)?;
        assert_eq!(answer.as_boolean(), Some(expected), "{member}");
    }
    for (member, expected) in [("getName", "unit_name_probe"), ("getDescription", "test_desc")] {
        let answer = call_script_method(&element, member, &[], &mut ctx)?;
        let text = answer
            .to_string(&mut ctx)
            .map_err(|error| anyhow::anyhow!("{error}"))?
            .to_std_string_escaped();
        assert_eq!(text, expected, "{member}");
    }
    // The two parameter/item members the opening-event chain reads. `getParamValue`
    // (`0x42CAF0`) answers `+0xC + i*4` for `i <= 0xA`; `getItem` (`0x42C3B0`)
    // answers the runtime pointer the player loader zeroed, i.e. null for every
    // slot up to `0x13`.
    let parameters = [21u32, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    for (index, expected) in parameters.iter().enumerate() {
        let answer = call_script_method(&element, "getParamValue", &[JsValue::from(index)], &mut ctx)?;
        assert_eq!(
            answer.as_number(),
            Some(f64::from(*expected)),
            "getParamValue({index}) reads +0xC + i*4"
        );
    }
    let beyond = call_script_method(&element, "getParamValue", &[JsValue::from(11)], &mut ctx)?;
    assert_eq!(beyond.as_number(), Some(0.0), "an index past 0xA reads 0");
    for index in [0.0, 19.0, 20.0] {
        let answer = call_script_method(&element, "getItem", &[JsValue::from(index)], &mut ctx)?;
        assert!(answer.is_null(), "getItem({index}) is the null slot: {answer:?}");
    }
    let saved = call_script_method(&element, "saveMhp", &[JsValue::from(23.0)], &mut ctx)?;
    assert!(saved.is_undefined(), "saveMhp has no backing cell: {saved:?}");
    // `getSkillReferenceList` (`0x42D2F0`, `IScriptUnit` slot 45) answers the
    // `IScriptReferenceList` the class-0 constructor builds at `element+0x1B4`;
    // its `getTypeCount` (`0x428220`) counts the element's `+0x144` `0x9C6`
    // list, the count the walk keeps. The element answer resolves the id in the
    // class-4 (skill) data list, which is not decoded, so it refuses by name.
    let skills = call_script_method(&element, "getSkillReferenceList", &[], &mut ctx)?;
    let skills = skills.as_object().expect("a reference-list object");
    let skill_count = call_script_method(&skills, "getTypeCount", &[], &mut ctx)?;
    assert_eq!(
        skill_count.as_number(),
        Some(3.0),
        "getTypeCount answers the measured +0x144 list count"
    );
    let error = call_script_method(&skills, "getTypeData", &[JsValue::from(0.0)], &mut ctx)
        .expect_err("the class-4 skill record and its +0x1A8 wrapper are not decoded");
    let message = error.to_string();
    assert!(
        message.contains("getTypeData")
            && message.contains("skill reference list"),
        "{message}"
    );
    // An index past the retained elements is null, not an invented unit.
    let missing = call_script_method(&list, "getData", &[JsValue::from(1.0)], &mut ctx)?;
    assert!(missing.is_null(), "getData(1) is null: {missing:?}");
    // `getTurnStateList` (`0x42D320`, `IScriptUnit` vtable slot 85) wraps the
    // unit record's `+0x24C` `0x271D` (TURNSTATEDATA) list in a fresh
    // `CScriptDataList`. The class-0 initializer `0x474A60` creates the list
    // empty and the map walk never enters the player-mode tail that fills it
    // (`0x475E58` gate on `0x476310`), so `getCount` (`0x438EC0`) answers 0 and
    // `getData(i)` (`0x438920`) is the native miss arm's null (`0x43898F`).
    let states = call_script_method(&element, "getTurnStateList", &[], &mut ctx)?;
    let states = states.as_object().expect("a data-list object");
    let state_count = call_script_method(&states, "getCount", &[], &mut ctx)?;
    assert_eq!(
        state_count.as_number(),
        Some(0.0),
        "the turn-state list is the empty 0x271D list"
    );
    for index in [0.0, 1.0] {
        let answer =
            call_script_method(&states, "getData", &[JsValue::from(index)], &mut ctx)?;
        assert!(
            answer.is_null(),
            "getData({index}) is the native miss arm's null: {answer:?}"
        );
    }
    // `getUnitStyle` (`0x42D5B0`) builds the `IScriptUnitStyle` wrapper over the
    // same element. The fusion getters read the cells the class-0 initializer
    // writes: `+0x274 = -1`, `+0x278 = -2`, `+0x27C = -2` (`0x48C89C..0x48C8B0`)
    // and the fusion-attack id `+0x1BC = -2` (`0x48C914`). Only
    // `startFusionAttack` (`0x434C70`) rewrites `+0x1BC`; nothing on the
    // battle-setup walk does, so `getFusionAttackData` (`0x434CB0`) misses its
    // lookup and answers null. `FusionControl.getLastValue` is the caller: the
    // parameter read asks it after `getFusionData()` answers null. The
    // metamorphoze getter (`0x434D20`, vtable slot 18) reads `+0x280 = -2`
    // (`0x48C8BA`) and answers null from that sentinel arm (`0x434D5F`); only
    // the interface's own `setMetamorphozeData` (`0x434D90`) rewrites the cell
    // and `clearMetamorphozeData` (`0x434DC0`) restores `-2`, so
    // `MetamorphozeControl.getLastValue` gets null too.
    let style = call_script_method(&element, "getUnitStyle", &[], &mut ctx)?;
    let style = style.as_object().expect("a unit-style object");
    for member in [
        "getFusionChild",
        "getFusionParent",
        "getFusionData",
        "getFusionAttackData",
        "getMetamorphozeData",
    ] {
        let answer = call_script_method(&style, member, &[], &mut ctx)?;
        assert!(
            answer.is_null(),
            "{member} answers the initializer's sentinel as null: {answer:?}"
        );
    }
    // `custom` is the `IScriptUnit` data property `0x42D0B0` answers from the
    // element's `+0x1E8` cache: the class-0 constructor `0x4767C0` passed the
    // record's `+0x134` text to `sys_getObjectFromString` (`0x476964..0x47696D`)
    // and stored the result (`0x476975`). The helper parses the empty string on
    // its null/empty branch (`0x46F913`), so this fixture's empty text answers
    // the empty object.
    let custom = element
        .get(boa_engine::JsString::from("custom"), &mut ctx)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let custom = custom.as_object().expect("the empty custom object");
    let keys = custom
        .own_property_keys(&mut ctx)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    assert!(
        keys.is_empty(),
        "an empty +0x134 text answers an object with no keys: {keys:?}"
    );
    // A text that is not empty keeps a named refusal: this port does not run a
    // record's custom-data text, and the refusal sits on the property itself so
    // that `OT_SetNowEP`'s `unit.custom.tmpNowEp = …` cannot land on a throwaway
    // object and be lost.
    let mut scripted = unit.clone();
    scripted.custom_script = "({\"OT_EP\":{\"Use\":50}})".to_string();
    let mut scripted_record = record.clone();
    scripted_record.place_units = [vec![scripted], Vec::new(), Vec::new()];
    let value = crysirror_srpgstudio::script_js::game_session(Some(&scripted_record), None, &mut ctx)?;
    let scripted_session = value.as_object().expect("the session object");
    let scripted_list = call_script_method(&scripted_session, "getEnemyList", &[], &mut ctx)?;
    let scripted_list = scripted_list.as_object().expect("a list object");
    let scripted_element =
        call_script_method(&scripted_list, "getData", &[JsValue::from(0.0)], &mut ctx)?;
    let scripted_element = scripted_element.as_object().expect("a unit object");
    let error = scripted_element
        .get(boa_engine::JsString::from("custom"), &mut ctx)
        .expect_err("a non-empty +0x134 text is not evaluated by this port");
    let message = error.to_string();
    assert!(
        message.contains("IScriptUnit.custom")
            && message.contains("0x46F8C0")
            && message.contains("unit custom"),
        "{message}"
    );
    // The class object reads the element's `+0x54` id through the class list
    // at `[0x503270]+0x1FC`, which `root.getBaseData()` publishes. This
    // fixture builds a session over a map record only, so no base data was
    // published: the member refuses by name instead of answering from a class
    // list it does not hold. The class record's
    // three parameter tables are decoded (`crysirror_srpgstudio::class_list`);
    // the answer needs the publish, not more decode.
    let error = call_script_method(&element, "getClass", &[], &mut ctx)
        .expect_err("a unit member with no published class list is not answered");
    let message = error.to_string();
    assert!(message.contains("getClass"), "{message}");
    assert!(
        message.contains("base-data class list")
            && message.contains("class list"),
        "{message}"
    );
    // With the class list published, `unit.getClass()` answers the class object
    // and `getSkillReferenceList` (`0x42DBB0`, `CScriptClass` vtable slot 21)
    // answers the `IScriptReferenceList` the binder `0x4778D0` builds at
    // `record+0x154`: `+0x238` = the record's `+0x58` `0x9C6` id list,
    // `+0x234` = the class-4 (skill) data list and `+0x23C = 4`. `getTypeCount`
    // (`0x428220`) counts the `+0x238` nodes, so the fixture's three `+0x58`
    // ids answer `3`; `getTypeData` resolves them in the class-4 data list,
    // which is not decoded, so it refuses by name. The member is not in the
    // `IScriptClass` typelib table (`0x14EC5C`): the wrapper implements more
    // than the table names, and retail calls the member on a class object
    // (`singleton\singleton-skillcontrol.js:280`).
    {
        use crysirror_srpgstudio::class_list::{
            ClassList, ClassRecord, ParameterTable, PrototypeInfo,
        };
        let empty = ParameterTable {
            present: 1,
            values: [0; 11],
        };
        let record = ClassRecord {
            index: 0,
            class_type: 0,
            tag: 0,
            word_28: 0,
            motion: (0, 0x20000),
            max_lv: (1, 1),
            word_50: 0,
            word_64: 0,
            word_100: 0xFFFF_FFFF,
            word_138: 1,
            graphics: (0, 0x20000),
            name: "test_desc".to_string(),
            description: String::new(),
            text_130: String::new(),
            text_13c: String::new(),
            base: empty,
            growth: empty,
            maximum: [0; 11],
            growth_104: empty,
            prototype: PrototypeInfo {
                graphics: (0, 0x20000),
                name: String::new(),
                description: String::new(),
                parameters: [0; 11],
                tables: Vec::new(),
            },
            references: Vec::new(),
            list_58: vec![7, 8, 9],
            list_5c: Vec::new(),
            list_60: Vec::new(),
            list_c4: [Vec::new(), Vec::new(), Vec::new()],
            event_count: 0,
            at: 0,
            size: 0,
        };
        let class_list = ClassList {
            at: 0,
            count: 1,
            records: vec![record],
            end: 0,
            unit_list_at: 0,
            unit_count: 0,
        };
        let published = Ok(class_list);
        crysirror_srpgstudio::script_js::base_data(&[], None, Some(&published), &mut ctx)?;
        let class = call_script_method(&element, "getClass", &[], &mut ctx)?;
        let class = class.as_object().expect("a class object");
        let skills = call_script_method(&class, "getSkillReferenceList", &[], &mut ctx)?;
        let skills = skills.as_object().expect("a class reference-list object");
        let count = call_script_method(&skills, "getTypeCount", &[], &mut ctx)?;
        assert_eq!(
            count.as_number(),
            Some(3.0),
            "getTypeCount answers the class record's +0x58 list count"
        );
        let error = call_script_method(&skills, "getTypeData", &[JsValue::from(0.0)], &mut ctx)
            .expect_err("the class-4 skill record and its +0x1A8 wrapper are not decoded");
        let message = error.to_string();
        assert!(
            message.contains("getTypeData")
                && message.contains("+0x58")
                && message.contains("skill reference list"),
            "{message}"
        );
    }
    Ok(())
}

#[test]
fn srpg_meta_session_total_player_list_is_the_empty_data_list() -> anyhow::Result<()> {
    // `PlayerList.getMainList()` is `root.getMetaSession().getTotalPlayerList()`
    // (`singleton\singleton-unitlist.js:98`) and every `AllUnitList.*` reader
    // walks the answer with `getCount`/`getData`. The stock `EnemyList`/
    // `AllyList` fallback builds `StructureBuilder.buildDataList()` with an
    // empty `setDataArray` (`:120`/`:144`), which is the shape a new session
    // with no unit answers. The fixture below is that builder
    // (`singleton\singleton-struct.js:466`); it stands in for the stock unit so
    // the port's own unit can be read without the retail store.
    let mut ctx = Context::default();
    ctx.eval(boa_engine::Source::from_bytes(
        b"var StructureBuilder = {
            buildDataList: function () {
              return {
                _arr: null,
                setDataArray: function (arr) { this._arr = arr; },
                getCount: function () { return this._arr.length; },
                getData: function (index) { return this._arr[index]; }
              };
            }
          };",
    ))
    .map_err(|error| anyhow::anyhow!("{error}"))?;
    ctx.eval(boa_engine::Source::from_bytes(
        crysirror_srpgstudio::script_js::META_SESSION_JS.as_bytes(),
    ))
    .map_err(|error| anyhow::anyhow!("{error}"))?;
    let meta = crysirror_srpgstudio::script_js::meta_session(&mut ctx)?;
    let meta = meta.as_object().expect("the meta session");
    let list = call_script_method(&meta, "getTotalPlayerList", &[], &mut ctx)?;
    let list = list.as_object().expect("a list object, not a bare array");
    assert!(!list.is_array(), "the DataList shape is an object");
    let count = call_script_method(&list, "getCount", &[], &mut ctx)?;
    assert_eq!(count.as_number(), Some(0.0), "no unit before a save loads");
    let first = call_script_method(&list, "getData", &[JsValue::from(0)], &mut ctx)?;
    assert!(first.is_undefined(), "index 0 beyond the empty list: {first:?}");
    // The list is rebuilt per call, like the native member's fresh wrapper.
    let again = call_script_method(&meta, "getTotalPlayerList", &[], &mut ctx)?;
    assert!(
        !again.strict_equals(&JsValue::from(list.clone())),
        "each read answers its own list object"
    );
    Ok(())
}

#[test]
fn srpg_session_map_info_answers_the_decoded_lists() -> anyhow::Result<()> {
    // The 2026-12-12 batch: every remaining `IScriptMapInfo` member answers
    // its record list instead of refusing, and `setSwitch` writes the switch
    // cell the native `setSwitch` writes.
    crysirror_srpgstudio::script_js::reset_session_scalars();
    let mut ctx = Context::default();
    let record = crysirror_srpgstudio::map_list::MapRecord {
        index: 1,
        width: 20,
        height: 15,
        sortie_max: 0,
        sortie_positions: vec![],
        chapter: 1,
        color_id: 2,
        battle_setup_displayable: 1,
        map_type: 0,
        map_scroll: 1,
        fixed_background: (0x12, 0x34),
        cells: vec![0; 300],
        cells_second: vec![0; 300],
        tile_text: String::new(),
        custom_script: String::new(),
        kind: 0,
        style: 0x20000,
        name: "OP".to_string(),
        description: "説明".to_string(),
        sub_lists: [1, 1, 1, 0, 0, 0],
        place_units: [Vec::new(), Vec::new(), Vec::new()],
        tail_events: [0; 6],
        events: Default::default(),
        local_switches: vec![crysirror_srpgstudio::map_list::LocalSwitch {
            index: 7,
            icon: (0x10, 0x20),
            name: "スイッチ".to_string(),
            description: "説明".to_string(),
            on: 1,
        }],
        reinforcements: vec![crysirror_srpgstudio::map_list::ReinforcementPos {
            index: 0,
            x: 3,
            y: 4,
            pages: vec![crysirror_srpgstudio::map_list::ReinforcementPage {
                source_unit_id: 0,
                direction: 1,
                start_turn: 2,
                end_turn: 3,
                turn_type: 4,
                force: 0,
                relative_turn: 0,
                condition: 0,
            }],
        }],
        force_sorties: vec![crysirror_srpgstudio::map_list::ForceSortie {
            unit_id: 9,
            number: 2,
        }],
        sortie_aggregation: vec![0x9C6],
        victory_conditions: vec!["勝利".to_string()],
        defeat_conditions: vec!["敗北".to_string()],
        shop_data: vec![crysirror_srpgstudio::map_list::ShopData {
            index: 0,
            layout_id: 0x33,
            command_count: 0,
        }],
        tail_units: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0x136C,
        ..empty_map_record()
    };
    let value = crysirror_srpgstudio::script_js::game_session(Some(&record), None, &mut ctx)?;
    let session = value.as_object().expect("the session object");
    let map = call_script_method(&session, "getCurrentMapInfo", &[], &mut ctx)?;
    let map = map.as_object().expect("the installed map answers an object");

    let description = call_script_method(&map, "getDescription", &[], &mut ctx)?;
    assert_eq!(
        description
            .as_string()
            .map(|text| text.to_std_string_escaped()),
        Some("説明".to_string())
    );
    let background = call_script_method(&map, "getFixedBackgroundImage", &[], &mut ctx)?;
    let background = background.as_object().expect("the fixed background is a handle");
    let null = call_script_method(&background, "isNullHandle", &[], &mut ctx)?;
    assert_eq!(null.as_boolean(), Some(false));

    let count = call_script_method(&map, "getReinforcementPosCount", &[], &mut ctx)?;
    assert_eq!(count.as_number(), Some(1.0));
    let pos = call_script_method(&map, "getReinforcementPos", &[JsValue::from(0.0)], &mut ctx)?;
    let pos = pos.as_object().expect("the position object");
    let x = call_script_method(&pos, "getX", &[], &mut ctx)?;
    assert_eq!(x.as_number(), Some(3.0));
    let pages = call_script_method(&pos, "getPageCount", &[], &mut ctx)?;
    assert_eq!(pages.as_number(), Some(1.0));
    let page = call_script_method(&pos, "getPage", &[JsValue::from(0.0)], &mut ctx)?;
    let page = page.as_object().expect("the page object");
    let direction = call_script_method(&page, "getDirectionType", &[], &mut ctx)?;
    assert_eq!(direction.as_number(), Some(1.0));

    let count = call_script_method(&map, "getForceSortieCount", &[], &mut ctx)?;
    assert_eq!(count.as_number(), Some(1.0));
    let sortie = call_script_method(&map, "getForceSortie", &[JsValue::from(0.0)], &mut ctx)?;
    let sortie = sortie.as_object().expect("the sortie object");
    let number = call_script_method(&sortie, "getNumber", &[], &mut ctx)?;
    assert_eq!(number.as_number(), Some(2.0));

    let switches = call_script_method(&map, "getLocalSwitchTable", &[], &mut ctx)?;
    let switches = switches.as_object().expect("the switch list");
    let count = call_script_method(&switches, "getCount", &[], &mut ctx)?;
    assert_eq!(count.as_number(), Some(1.0));
    let switch = call_script_method(&switches, "getData", &[JsValue::from(0.0)], &mut ctx)?;
    let switch = switch.as_object().expect("the switch object");
    let name = call_script_method(&switch, "getSwitchName", &[], &mut ctx)?;
    assert_eq!(
        name.as_string().map(|text| text.to_std_string_escaped()),
        Some("スイッチ".to_string())
    );
    call_script_method(&switch, "setSwitch", &[JsValue::from(false)], &mut ctx)?;
    let on = call_script_method(&switch, "isSwitchOn", &[], &mut ctx)?;
    assert_eq!(on.as_boolean(), Some(false), "setSwitch writes +0x20");

    let victory = call_script_method(&map, "getVictoryCondition", &[], &mut ctx)?;
    let victory = victory.as_object().expect("the victory list");
    let text = call_script_method(&victory, "getData", &[JsValue::from(0.0)], &mut ctx)?;
    assert_eq!(
        text.as_string().map(|text| text.to_std_string_escaped()),
        Some("勝利".to_string())
    );
    let shops = call_script_method(&map, "getShopDataList", &[], &mut ctx)?;
    let shops = shops.as_object().expect("the shop list");
    let shop = call_script_method(&shops, "getData", &[JsValue::from(0.0)], &mut ctx)?;
    let shop = shop.as_object().expect("the shop object");
    let id = call_script_method(&shop, "getId", &[], &mut ctx)?;
    assert_eq!(id.as_number(), Some(0.0));
    let aggregation = call_script_method(&map, "getSortieAggregation", &[], &mut ctx)?;
    let aggregation = aggregation.as_object().expect("the aggregation object");
    let objects = call_script_method(&aggregation, "getObjectCount", &[], &mut ctx)?;
    assert_eq!(objects.as_number(), Some(1.0));
    let color = call_script_method(&map, "getMapColorIndex", &[], &mut ctx)?;
    assert_eq!(color.as_number(), Some(0.0), "no project colour table published");
    Ok(())
}
