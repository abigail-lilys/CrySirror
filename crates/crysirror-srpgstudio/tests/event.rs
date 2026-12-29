//! Event/data driver tests: the `data.dts` data section, the command-record
//! grammar and the frame machine. Every fixture is hand-built from the grammar
//! `docs/native-api/srpgstudio.md` ("06.7 the data section after the store run")
//! states; no game data is read into the repository and nothing under a copy is
//! written.

use std::cell::RefCell;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use boa_engine::{Context, JsObject, JsValue};
use crysirror_core::path::VfsPath;
use crysirror_core::service::{
    FileSystem, FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec, FontLoadState,
    HostServices, InputFrame,
};
use crysirror_core::state::{ClientId, Command, Rect, Visual};
use crysirror_core::vm::VmYield;
use crysirror_runtime::model::ClientSpec;
use crysirror_runtime::runtime::VmFactory;
use crysirror_srpgstudio::adapter::{ENGINE_ID, Factory, message_view_hidden};
use crysirror_srpgstudio::archive::sdts::{
    DATA_BASE, GROUP_TABLE_LEN, GROUP_TABLE_OFFSET, HEADER_LEN, MAGIC, NAME_LENGTH_OFFSET, VERSION,
    read_data_section, read_header, read_store_run,
};
use crysirror_srpgstudio::census::GAME_DIR_ENV;
use crysirror_srpgstudio::crypto::{
    MATERIAL_DYNAMIC, decrypt_record, derive_data_schedule, record_material,
};
use crysirror_srpgstudio::draw::DrawState;
use crysirror_srpgstudio::event::{
    AccessorAnswer, Answer, COMMAND_CLASSES, COMMAND_RECORD_CLASS, CommandObject, CommandRecord,
    DataSection, Field, Frame, LEAD_SKIP, MESSAGE_SHOW, MOVE_CONTINUE, MOVE_END, Machine, PAGE_CLASS,
    Phase, Value, built_by_factory, command_class, decode_record_list, locate_page_list,
    message_text,
};
use crysirror_srpgstudio::script_js::{Js, SRPG_STUDIO_JS, event_command_object};

/// The 16-byte key copy a fixture section starts with. The real section carries
/// `system.dat[8..24]`; a fixture only has to be self-consistent.
const MATERIAL: [u8; 16] = [
    0xB7, 0x0A, 0xD2, 0x16, 0xC0, 0xAC, 0x83, 0x60, 0xC7, 0x8B, 0xC3, 0xC3, 0xCA, 0x23, 0x84, 0x25,
];

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect()
}

fn utf16z(text: &str) -> Vec<u8> {
    let mut bytes = utf16(text);
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

/// One text field: `u32` byte length and the UTF-16LE bytes.
fn text(value: &str) -> Vec<u8> {
    let body = utf16(value);
    let mut bytes = (body.len() as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&body);
    bytes
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_le_bytes()).collect()
}

/// One record: the `u32` `loadDataList` reads into the object's `+8`, then the
/// class fields in read order.
fn record(index: u32, fields: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = index.to_le_bytes().to_vec();
    for field in fields {
        bytes.extend_from_slice(field);
    }
    bytes
}

/// One class list: `u32 count` and the records in stored order.
fn list(records: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = (records.len() as u32).to_le_bytes().to_vec();
    for record in records {
        bytes.extend_from_slice(record);
    }
    bytes
}

/// A plaintext data section: the key copy, the leading word, then the lists.
///
/// A `0xFF` lead skips one more word, so the fixture carries it.
fn section(lists: &[&[u8]], lead: u32) -> Vec<u8> {
    let mut bytes = MATERIAL.to_vec();
    bytes.extend_from_slice(&lead.to_le_bytes());
    if lead == LEAD_SKIP {
        bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    for list in lists {
        bytes.extend_from_slice(list);
    }
    bytes
}

/// The cursor the loaders receive in a fixture section built with `lead`.
fn lists_start(lead: u32) -> usize {
    if lead == LEAD_SKIP { 0x18 } else { 0x14 }
}

/// Header with the store run at [HEADER_LEN], padded to [HEADER_LEN].
fn header() -> Vec<u8> {
    let mut bytes = vec![0u8; HEADER_LEN as usize];
    bytes[0..4].copy_from_slice(&MAGIC);
    bytes[4..8].copy_from_slice(&VERSION.to_le_bytes());
    bytes[0x08..0x0C].copy_from_slice(&0x524u32.to_le_bytes());
    for index in 0..GROUP_TABLE_LEN {
        let at = GROUP_TABLE_OFFSET as usize + index * 4;
        bytes[at..at + 4].copy_from_slice(&((HEADER_LEN - DATA_BASE) as u32).to_le_bytes());
    }
    let name = utf16z("genndai32W");
    bytes[NAME_LENGTH_OFFSET as usize..NAME_LENGTH_OFFSET as usize + 4]
        .copy_from_slice(&(name.len() as u32).to_le_bytes());
    bytes[0xF4..0xF4 + name.len()].copy_from_slice(&name);
    bytes
}

/// One name-indexed store carrying a single record, so the store run is exact.
fn store() -> Vec<u8> {
    let name = utf16z("base\\base-top.js");
    let data = b"var root = root;";
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&name);
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(data);
    bytes
}

/// A whole `data.dts`: header, one store run, then the encrypted section.
fn container(plaintext: &[u8]) -> Vec<u8> {
    let store = store();
    let mut bytes = header();
    bytes.extend_from_slice(&store);
    // The header's end of the store run is where the section starts.
    let end = (bytes.len() as u64 - DATA_BASE) as u32;
    bytes[0x14..0x18].copy_from_slice(&end.to_le_bytes());
    let stored = decrypt_record(&derive_data_schedule(), plaintext).expect("RC4 is symmetric");
    bytes.extend_from_slice(&stored);
    bytes
}

/// One list whose single record carries hand-picked words and text length, so
/// the truncation and odd-length refusals can be exercised.
fn list_with_text_length(index: u32, values: &[u32], len: u32) -> Vec<u8> {
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&index.to_le_bytes());
    bytes.extend_from_slice(&words(values));
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.extend_from_slice(&utf16("x"));
    bytes
}

/// One tagged command record, as data class 502's `load` (`0x4856D0`) reads it
/// after `loadDataList` stored the list index: type, flag word, the optional
/// label text its high half selects, the condition flag, the command word, then
/// the class's own fields.
fn command(index: u32, type_id: u32, label: Option<&str>, fields: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = words(&[index, type_id]);
    let flags: u32 = if label.is_some() { 1 << 16 } else { 0 };
    bytes.extend_from_slice(&flags.to_le_bytes());
    if let Some(label) = label {
        bytes.extend_from_slice(&text(label));
    }
    bytes.extend_from_slice(&words(&[0, 0]));
    for field in fields {
        bytes.extend_from_slice(field);
    }
    bytes
}

/// One event page, as data class 501's `load` (`0x48A760`) reads it: the list
/// index, the condition flag, then the command list.
fn page(index: u32, commands: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = words(&[index, 0]);
    bytes.extend_from_slice(&list(commands));
    bytes
}

/// One event record's page list and tail (`load` `0x489A20`): the page list,
/// the name text at `+0x58`, eight bytes, the event name at `+0x18`, the text at
/// `+0x1C`, then the following class list's count.
fn page_list(pages: &[Vec<u8>], event_name: &str) -> Vec<u8> {
    let mut bytes = (pages.len() as u32).to_le_bytes().to_vec();
    for page in pages {
        bytes.extend_from_slice(page);
    }
    bytes.extend_from_slice(&text("record-name"));
    bytes.extend_from_slice(&words(&[1, 2]));
    bytes.extend_from_slice(&text(event_name));
    bytes.extend_from_slice(&text("tail"));
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes
}

/// Call one command-object accessor by name.
fn call_method(object: &JsObject, name: &str, ctx: &mut Context) -> anyhow::Result<JsValue> {
    let method = object
        .get(boa_engine::JsString::from(name), ctx)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let callable = method
        .as_callable()
        .unwrap_or_else(|| panic!("{name} is not a method"));
    callable
        .call(&object.clone().into(), &[], ctx)
        .map_err(|error| anyhow::anyhow!("{error}"))
}

/// Every path under `dir`, relative and sorted, for the read-only checks.
fn listing(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    fn walk(base: &Path, at: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(at)? {
            let path = entry?.path();
            if path.is_dir() {
                walk(base, &path, out)?;
            } else {
                out.push(path.strip_prefix(base).unwrap_or(&path).to_path_buf());
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    out.sort();
    Ok(out)
}

/// The files under `dir` modified after `stamp`.
fn newer_than(dir: &Path, stamp: std::time::SystemTime) -> std::io::Result<Vec<PathBuf>> {
    fn walk(at: &Path, stamp: std::time::SystemTime, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(at)? {
            let path = entry?.path();
            if path.is_dir() {
                walk(&path, stamp, out)?;
            } else if path
                .metadata()?
                .modified()
                .map(|modified| modified > stamp)
                .unwrap_or(false)
            {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, stamp, &mut out)?;
    Ok(out)
}

#[test]
fn srpg_event_driver_decodes_data_records() -> anyhow::Result<()> {
    // Type 101 (`MessageTitle`, `0x486AF0`): one text, three words, then 16 bytes.
    let titles = list(&[
        record(7, &[text("新規イベント"), words(&[1, 2, 0]), vec![0u8; 16]]),
        record(8, &[text(""), words(&[0, 0, 0]), vec![0u8; 16]]),
    ]);
    // Type 3 (`StillMessage`, `0x486C50`): two words, a third while the tag
    // reaches 0x40F, then one text.
    let stills = list(&[record(9, &[words(&[3, 4, 5]), text("！？　あれは！！")])]);
    // Type 100 (`MessageScroll`, `0x486A60`): four words then one text.
    let scrolls = list(&[record(10, &[words(&[6, 7, 8, 9]), text("新規スイッチ")])]);
    // Type 0 (`MessageShow`, `0x486A60`): four words then one text.
    let shows = list(&[record(11, &[words(&[11, 0, 4, 2]), text("新規イベント")])]);
    let plaintext = section(&[&titles, &stills, &scrolls, &shows], 238);

    // The section is reached through the container: `payload_end` to the file
    // end, one keystream under `_dynamic`.
    let file = container(&plaintext);
    let mut cursor = Cursor::new(&file);
    let header = read_header(&mut cursor)?;
    let stores = read_store_run(&mut cursor, *header.groups.last().expect("group table"), header.payload_end)?;
    assert_eq!(stores.len(), 1);
    let decrypted = read_data_section(&mut cursor, &header, Some(&derive_data_schedule()))?;
    assert_eq!(decrypted, plaintext, "the section decrypts to the plaintext");
    let without_schedule = read_data_section(&mut cursor, &header, None)
        .expect_err("the section is a keystream without a schedule");
    assert!(without_schedule.to_string().contains("_dynamic") || without_schedule.to_string().contains("key schedule"), "{without_schedule}");

    let opened = DataSection::open(decrypted, &MATERIAL)?;
    assert_eq!(opened.lead(), 238);
    assert_eq!(opened.cursor(), 0x14, "no 0xFF lead, so no skipped word");
    assert_eq!(opened.material(), &MATERIAL);

    let first = opened.command_list(101, 0x524)?;
    assert_eq!(first.class.class, "MessageTitle");
    assert_eq!(first.class.load, 0x486AF0);
    assert_eq!(first.records.len(), 2);
    assert_eq!(first.records[0].index, 7);
    assert_eq!(
        first.records[0].values,
        vec![
            Value::Text("新規イベント".to_string()),
            Value::Word(1),
            Value::Word(2),
            Value::Word(0),
            Value::Bytes(16),
        ]
    );
    assert_eq!(first.records[0].offset, 0x18);
    assert_eq!(first.records[1].index, 8);
    assert_eq!(first.records[1].texts(), vec![""]);
    assert_eq!(first.end, 0x14 + titles.len());

    // The next list starts exactly where the previous one ended.
    let second = decode_record_list(opened.bytes(), first.end, 3, 0x524)?;
    assert_eq!(second.class.class, "StillMessage");
    assert_eq!(second.records.len(), 1);
    assert_eq!(second.records[0].values[2], Value::Word(5));
    assert_eq!(second.records[0].texts(), vec!["！？　あれは！！"]);

    // Below the tag threshold `[0x503268] >= 0x40F` the third word is not part
    // of the record, so such a copy's bytes are two words and the text.
    assert_eq!(command_class(3)?.fields_at(0x300).len(), 3);
    assert_eq!(command_class(3)?.fields_at(0x524).len(), 4);
    let older = section(
        &[&list(&[record(9, &[words(&[3, 4]), text("！？　あれは！！")])])],
        238,
    );
    let ungated = decode_record_list(&older, lists_start(238), 3, 0x300)?;
    assert_eq!(ungated.records[0].words(), vec![3, 4]);
    assert_eq!(ungated.records[0].texts(), vec!["！？　あれは！！"]);
    assert_eq!(
        second.end - first.end,
        ungated.end - lists_start(238) + 4,
        "the gated word is the only difference in length"
    );

    let third = decode_record_list(opened.bytes(), second.end, 100, 0x524)?;
    assert_eq!(third.class.class, "MessageScroll");
    assert_eq!(third.records[0].words(), vec![6, 7, 8, 9]);
    assert_eq!(third.records[0].texts(), vec!["新規スイッチ"]);
    let fourth = decode_record_list(opened.bytes(), third.end, 0, 0x524)?;
    assert_eq!(fourth.class.class, "MessageShow");
    assert_eq!(fourth.class.load, 0x486A60);
    assert_eq!(fourth.records[0].words(), vec![11, 0, 4, 2]);
    assert_eq!(fourth.records[0].texts(), vec!["新規イベント"]);
    assert_eq!(
        fourth.end,
        opened.bytes().len(),
        "the walk lands on the section end"
    );

    // The eight read classes are the ones with a declared field order; the
    // last one is the opening page's command class (0x579), read with the
    // Core gameplay command classes are declared with their native layouts.
    let ids: Vec<u32> = COMMAND_CLASSES.iter().map(|class| class.id).collect();
    for required in [0u32, 1, 2, 3, 100, 101, 102, 103, 200, 203, 300, 301, 302, 303, 1401] {
        assert!(ids.contains(&required), "COMMAND_CLASSES must contain id {required}");
    }
    assert_eq!(
        command_class(0)?.fields,
        &[Field::Word, Field::Word, Field::Word, Field::Word, Field::Text]
    );
    assert_eq!(
        command_class(2)?.fields,
        &[
            Field::Word,
            Field::Word,
            Field::GatedWord,
            Field::GatedWord,
            Field::GatedWord,
            Field::Text,
        ],
        "MessageTerop reads three words under the version gate"
    );
    assert_eq!(command_class(2)?.load, 0x486BC0);
    let erase = command_class(1)?;
    assert_eq!(erase.class, "MessageErase");
    assert_eq!(erase.load, 0x486B80);
    assert_eq!(erase.fields, &[Field::Word, Field::Word, Field::Word]);
    assert_eq!(command_class(100)?.fields.len(), 5);
    assert_eq!(command_class(103)?.unread, None);
    Ok(())
}

#[test]
fn srpg_event_driver_unknown_command_fails_visibly() {
    let bytes = section(&[&list(&[])], 238);

    // An id the factory does not build is the engine's own `no command %d`.
    let unknown = decode_record_list(&bytes, 0x14, 123, 0x524).expect_err("123 is no command");
    assert!(unknown.to_string().contains("no command 123"), "{unknown}");
    assert!(unknown.to_string().contains("0x14"), "the offset: {unknown}");
    assert!(!built_by_factory(123));
    assert!(!built_by_factory(0));

    // Type 200 (`ScreenScroll`) and 103 (`ChoiceShow`) are now decoded in M1.
    assert!(built_by_factory(200));
    let scroll = decode_record_list(&bytes, 0x14, 200, 0x524).expect("ScreenScroll decodes");
    assert_eq!(scroll.class.class, "ScreenScroll");
    assert!(built_by_factory(103));
    let choice = decode_record_list(&bytes, 0x14, 103, 0x524).expect("ChoiceShow decodes");
    assert_eq!(choice.class.class, "ChoiceShow");

    // An unread M2 class (type 1002 `UnitMove`, 0x3EA) is priced by the map
    // walker during decode and refused by name when `Machine::new` tries to run it.
    assert!(built_by_factory(1002));
    let unit_move = list(&[record(1, &[vec![0u8; 76]])]);
    let decoded_move = decode_record_list(&section(&[&unit_move], 238), 0x14, 1002, 0x524)
        .expect("UnitMove is priced by the map walker");
    assert_eq!(decoded_move.records.len(), 1);
    let unread = Machine::new(decoded_move).expect_err("UnitMove stays unread for M2");
    assert!(unread.to_string().contains("UnitMove"), "{unread}");
    assert!(unread.to_string().contains("priced only by the map walker"), "{unread}");

    // `MessageErase` (`type 1`) now executes natively and emits `EraseMessage`.
    let erases = list(&[record(1, &[words(&[0, 0, 0])])]);
    let decoded = decode_record_list(&section(&[&erases], 238), 0x14, 1, 0x524)
        .expect("type 1 decodes");
    assert_eq!(decoded.records.len(), 1);
    let mut machine = Machine::new(decoded).expect("MessageErase has a native cycle");
    machine.step().expect("MessageErase enters cleanly");
    assert_eq!(
        machine.take_effects(),
        vec![crysirror_srpgstudio::event::Effect::EraseMessage]
    );
}

#[test]
fn srpg_event_driver_frames_are_deterministic() -> anyhow::Result<()> {
    // Two commands of type 101: the first takes a `CONTINUE` before its `END`,
    // the second ends on its first move.
    let titles = list(&[
        record(7, &[text("新規イベント"), words(&[1, 2, 0]), vec![0u8; 16]]),
        record(8, &[text("新規スイッチ"), words(&[3, 4, 0]), vec![0u8; 16]]),
    ]);
    let bytes = section(&[&titles], 238);
    let decoded = decode_record_list(&bytes, 0x14, 101, 0x524)?;

    // The answer script: record 7 takes one `CONTINUE` before its `END`, every
    // other command ends on its first move. It is a pure function of the record
    // and the phase sequence, so two machines see the same answers.
    fn scripted() -> impl FnMut(&CommandRecord, Phase) -> anyhow::Result<Answer> {
        let mut continues = 0u32;
        move |command, phase| match phase {
            Phase::Enter => Ok(Answer::Enter(true)),
            Phase::Move if command.index == 7 && continues == 0 => {
                continues += 1;
                Ok(Answer::Move(MOVE_CONTINUE))
            }
            Phase::Move => Ok(Answer::Move(MOVE_END)),
            Phase::Done => anyhow::bail!("a finished cycle takes no call"),
        }
    }

    let mut first = Machine::new(decoded.clone())?;
    assert_eq!(first.current().map(|command| command.index), Some(7));
    assert_eq!(first.phase(), Phase::Enter);
    let trace = first.run(&mut scripted(), 16)?;
    assert_eq!(
        trace,
        vec![
            Frame::Ran {
                record: 0,
                type_id: 101,
                phase: Phase::Enter,
                answer: Answer::Enter(true),
                moves: 0,
            },
            Frame::Ran {
                record: 0,
                type_id: 101,
                phase: Phase::Move,
                answer: Answer::Move(MOVE_CONTINUE),
                moves: 1,
            },
            Frame::Ran {
                record: 0,
                type_id: 101,
                phase: Phase::Move,
                answer: Answer::Move(MOVE_END),
                moves: 1,
            },
            Frame::Ran {
                record: 1,
                type_id: 101,
                phase: Phase::Enter,
                answer: Answer::Enter(true),
                moves: 0,
            },
            Frame::Ran {
                record: 1,
                type_id: 101,
                phase: Phase::Move,
                answer: Answer::Move(MOVE_END),
                moves: 0,
            },
            Frame::End,
        ]
    );
    assert!(first.finished());
    assert_eq!(first.frames(), 5);
    assert_eq!(first.frame(Answer::Enter(true))?, Frame::End, "a finished machine keeps answering its end");

    // A second machine over the same list and the same answers reaches the same
    // frames, byte for byte.
    let mut second = Machine::new(decoded)?;
    assert_eq!(second.run(&mut scripted(), 16)?, trace);
    assert_eq!(second.frames(), first.frames());

    // The budget charges the tick, not the ceiling: two frames, no end yet.
    let mut third = Machine::new(decode_record_list(&bytes, 0x14, 101, 0x524)?)?;
    let budgeted = third.run(&mut scripted(), 2)?;
    assert_eq!(budgeted.len(), 2);
    assert!(!third.finished());
    assert_eq!(third.phase(), Phase::Move);
    assert_eq!(third.run(&mut scripted(), 16)?.last(), Some(&Frame::End));
    assert!(third.finished());

    // A `NOTENTER` answer ends its command at once, with no move call.
    let mut never = Machine::new(decode_record_list(&bytes, 0x14, 101, 0x524)?)?;
    let mut refusing = |_: &CommandRecord, _: Phase| -> anyhow::Result<Answer> {
        Ok(Answer::Enter(false))
    };
    let frames = never.run(&mut refusing, 1)?;
    assert_eq!(frames.len(), 1);
    assert_eq!(never.current().map(|command| command.index), Some(8));

    // An answer whose phase does not match its cycle fails by name.
    let mut mismatched = Machine::new(decode_record_list(&bytes, 0x14, 101, 0x524)?)?;
    let error = mismatched
        .frame(Answer::Move(MOVE_END))
        .expect_err("the cycle is entering");
    assert!(error.to_string().contains("Enter"), "{error}");
    // And so does a `MoveResult` outside the engine's vocabulary.
    let mut outside = Machine::new(decode_record_list(&bytes, 0x14, 101, 0x524)?)?;
    outside.frame(Answer::Enter(true))?;
    let error = outside
        .frame(Answer::Move(7))
        .expect_err("7 is not a MoveResult");
    assert!(error.to_string().contains('7'), "{error}");
    Ok(())
}

#[test]
fn srpg_event_driver_data_key_is_the_documented_one() {
    // `_dynamic` is 8 characters, so `CryptHashData` takes its first 8 UTF-16
    // bytes, exactly as the `_dummy` envelope does.
    let literal: Vec<u8> = "_dynamic".encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect();
    assert_eq!(&literal[..8], &MATERIAL_DYNAMIC);
    let schedule = derive_data_schedule();
    assert_eq!(schedule.key_hex(), "004e8ec9234705fbaeb7452cab2e70e5");
    assert_eq!(schedule.alg, crysirror_srpgstudio::crypto::KeyAlg::Rc4);
    assert!(schedule.mask.is_none(), "the data section carries no mask");
}

#[test]
fn srpg_event_driver_section_self_proof_is_checked() -> anyhow::Result<()> {
    let bytes = section(&[&list(&[])], 238);
    let opened = DataSection::open(bytes.clone(), &MATERIAL).expect("the self-proof holds");
    assert_eq!(opened.lead(), 238);
    assert_eq!(opened.cursor(), 0x14);

    // A different key material means the key or the boundary is wrong, and the
    // error names both sides instead of decoding a keystream.
    let mut wrong = MATERIAL;
    wrong[0] ^= 0xFF;
    let error = DataSection::open(bytes.clone(), &wrong).expect_err("the material must match");
    assert!(error.to_string().contains("system.dat[8..24]"), "{error}");
    assert!(error.to_string().contains("_dynamic"), "{error}");

    // A `0xFF` lead skips one more word before the loaders.
    let skipped = section(
        &[&list(&[record(1, &[text(""), words(&[0, 0, 0]), vec![0u8; 16]])])],
        LEAD_SKIP,
    );
    let skipped = DataSection::open(skipped, &MATERIAL).expect("a 0xFF lead is legal");
    assert_eq!(skipped.lead(), LEAD_SKIP);
    assert_eq!(skipped.cursor(), 0x18);
    assert_eq!(skipped.command_list(101, 0x524)?.records.len(), 1);

    // A section shorter than its hand-off is a named error.
    let short = DataSection::open(bytes[..0x12].to_vec(), &MATERIAL)
        .expect_err("the section must hold its key copy");
    assert!(short.to_string().contains("too short"), "{short}");
    Ok(())
}

#[test]
fn srpg_event_driver_truncated_record_fails_visibly() {
    // A text whose declared length runs past the section (`MessageShow`: 4 words then text).
    let over = section(&[&list_with_text_length(1, &[0, 0, 0, 0], 4096)], 238);
    let error = decode_record_list(&over, lists_start(238), 0, 0x524)
        .expect_err("the text is truncated");
    assert!(error.to_string().contains("runs past the section"), "{error}");

    // A text length that is not a UTF-16LE byte count.
    let odd = section(&[&list_with_text_length(1, &[0, 0, 0, 0], 3)], 238);
    let error = decode_record_list(&odd, lists_start(238), 0, 0x524)
        .expect_err("an odd byte count is not a UTF-16LE length");
    assert!(error.to_string().contains("not a UTF-16LE length"), "{error}");

    // A record cut off before its text length word.
    let cut = section(&[&list(&[record(1, &[words(&[0, 0])])])], 238);
    let error = decode_record_list(&cut[..0x24], lists_start(238), 0, 0x524)
        .expect_err("the record is cut off");
    assert!(error.to_string().contains("truncated"), "{error}");
}

#[test]
fn srpg_list_container_maps_class_before_execution() -> anyhow::Result<()> {
    // Data class ids the container is built from (06.9; the RVAs are in
    // docs/native-api/srpgstudio.md): 501 is a page, 502 a command record.
    assert_eq!(PAGE_CLASS, 0x1F5);
    assert_eq!(COMMAND_RECORD_CLASS, 0x1F6);

    let commands = [
        command(
            1,
            0,
            Some("speaker"),
            &[words(&[10, 0, 5, 2]), text("こんにちは")],
        ),
        command(2, 3, None, &[words(&[1, 2, 3]), text("！？")]),
    ];
    let bytes = section(
        &[&page_list(&[page(7, &commands)], "新規イベント")],
        238,
    );

    let located = locate_page_list(&bytes, lists_start(238), 0x524)?;
    assert_eq!(
        located.offset,
        lists_start(238),
        "the page list is the section's first record"
    );
    assert_eq!(located.list.event_name, "新規イベント");
    assert_eq!(located.list.pages.len(), 1);
    let page = &located.list.pages[0];
    assert_eq!(page.index, 7);
    assert_eq!(page.commands.len(), 2);
    // Each record carries its own type tag: one page maps a `MessageShow` and a
    // `StillMessage` record to their own classes, in stored order.
    assert_eq!(page.commands[0].class.class, "MessageShow");
    assert_eq!(page.commands[0].type_id, 0);
    assert_eq!(page.commands[0].label.as_deref(), Some("speaker"));
    assert_eq!(page.commands[0].words(), vec![10, 0, 5, 2]);
    assert_eq!(page.commands[0].texts(), vec!["こんにちは"]);
    assert_eq!(page.commands[1].class.class, "StillMessage");
    assert_eq!(page.commands[1].type_id, 3);
    assert_eq!(page.commands[1].label, None);

    // The command object of the `MessageShow` record answers its accessors from
    // the record, and refuses the ones whose value source was not read.
    let object = CommandObject::from_record(&page.commands[0]);
    assert_eq!(
        object.answer("getText"),
        AccessorAnswer::Text("こんにちは".into())
    );
    assert_eq!(object.answer("getTextPosValue"), AccessorAnswer::Number(10));
    assert_eq!(object.answer("getSpeakerType"), AccessorAnswer::Number(0));
    assert_eq!(
        object.answer("getFacialExpressionId"),
        AccessorAnswer::Number(2)
    );
    assert!(matches!(
        object.answer("getUnit"),
        AccessorAnswer::Refused(_)
    ));
    assert_eq!(object.answer("getNpc"), AccessorAnswer::Null);

    // The page runs one enter and one move per record, in stored order.
    let mut machine = Machine::new_page(page.clone())?;
    let mut trace = Vec::new();
    while !machine.finished() {
        let answer = match machine.phase() {
            Phase::Enter => Answer::Enter(true),
            Phase::Move => Answer::Move(MOVE_END),
            Phase::Done => break,
        };
        trace.push(machine.frame(answer)?);
    }
    let type_ids: Vec<u32> = trace
        .iter()
        .filter_map(|frame| match frame {
            Frame::Ran { type_id, .. } => Some(*type_id),
            Frame::Native { type_id, .. } => Some(*type_id),
            Frame::End => None,
        })
        .collect();
    assert_eq!(
        type_ids,
        vec![0, 0, 3, 3],
        "each record runs the class its own tag names"
    );
    assert_eq!(machine.frames(), 4);
    assert!(machine.finished());
    assert_eq!(machine.halted(), None);
    Ok(())
}

/// The event layer draws the running `MessageShow` line: one enter call, one
/// move call that keeps the message waiting, and one text visual in the game
/// area's bottom band committed through the frame's draw state.
#[test]
fn srpg_event_layer_draws_the_message_show_line() -> anyhow::Result<()> {
    let commands = [
        command(
            1,
            0,
            Some("speaker"),
            &[words(&[10, 0, 5, 2]), text("こんにちは")],
        ),
        command(2, 3, None, &[words(&[1, 2, 3]), text("！？")]),
    ];
    let bytes = section(&[&page_list(&[page(7, &commands)], "新規イベント")], 238);
    let located = locate_page_list(&bytes, lists_start(238), 0x524)?;
    let mut machine = Machine::new_page(located.list.pages[0].clone())?;

    // The enter call succeeds, and the view it builds is drawn from then on
    // (`MessageShowEventCommand.drawEventCommandCycle`'s `_messageView`).
    let frame = machine.step()?;
    assert!(
        matches!(
            frame,
            Frame::Ran {
                type_id: MESSAGE_SHOW,
                phase: Phase::Enter,
                answer: Answer::Enter(true),
                ..
            }
        ),
        "the port answers the enter boundary: {frame:?}"
    );
    let record = machine.drawn().expect("the entered view is drawn");
    assert_eq!(message_text(record), Some("こんにちは"));

    // The message waits: the move answers CONTINUE, the record stays current
    // and the view keeps drawing.
    let frame = machine.step()?;
    assert!(
        matches!(
            frame,
            Frame::Ran {
                phase: Phase::Move,
                answer: Answer::Move(MOVE_CONTINUE),
                ..
            }
        ),
        "a message waits for the player: {frame:?}"
    );
    assert_eq!(
        machine.drawn().and_then(message_text),
        Some("こんにちは"),
        "the waiting message is still drawn"
    );
    assert!(!machine.finished());

    // The line lands on screen through the frame's draw state: the game area's
    // bottom band, the record's verbatim text and the documented default face
    // the `TextUI.getFont` answer already uses.
    let mut host = Clock {
        clock: 0,
        submitted: Vec::new(),
    };
    let draw = RefCell::new(DrawState::new([640, 480]));
    draw.borrow_mut().begin_frame();
    draw.borrow_mut()
        .draw_message_text(message_text(machine.drawn().expect("drawn")).expect("text"))?;
    assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
    let visuals = draw.borrow();
    assert_eq!(visuals.visuals().len(), 1, "{:?}", visuals.visuals());
    match &visuals.visuals().values().next().expect("one visual").visual {
        Visual::Text(run) => {
            assert_eq!(run.text, "こんにちは");
            assert_eq!(run.font, "srpg-default");
            assert_eq!(run.size_px, 16);
            assert_eq!(
                run.bounds,
                Rect {
                    x: 0,
                    y: 416,
                    width: 640,
                    height: 64
                },
                "the placeholder band is the game area's bottom quarter"
            );
        }
        other => panic!("the message line is text, got {other:?}"),
    }
    assert_eq!(host.submitted.len(), 1, "one visual diff was submitted");
    println!("event_layer_message=こんにちは");
    Ok(())
}

/// A non-message command draws no message text; `StillMessage` draws its own line.
#[test]
fn srpg_event_layer_draws_nothing_for_an_unbuilt_view() -> anyhow::Result<()> {
    let commands = [
        command(1, 200, None, &[words(&[0, 0, 0, 0]), vec![0u8; 16], words(&[0, 0])]),
        command(2, 3, None, &[words(&[1, 2, 3]), text("！？")]),
    ];
    let bytes = section(&[&page_list(&[page(7, &commands)], "新規イベント")], 238);
    let list = crysirror_srpgstudio::event::decode_page_list(&bytes, lists_start(238), 0x524)?;
    let mut machine = Machine::new_page(list.pages[0].clone())?;

    machine.step()?;
    assert_eq!(machine.drawn().and_then(message_text), None);
    assert_eq!(
        machine.take_effects(),
        vec![crysirror_srpgstudio::event::Effect::Command {
            class: "ScreenScroll",
            words: vec![0, 0, 0, 0, 0, 0],
        }]
    );
    let frame = machine.step()?;
    assert!(
        matches!(frame, Frame::Ran { answer: Answer::Enter(true), .. }),
        "StillMessage enters after native ScreenScroll completes: {frame:?}"
    );
    let record = machine.drawn().expect("StillMessage enters its view");
    assert_eq!(record.class.class, "StillMessage");
    assert_eq!(message_text(record), Some("！？"));
    assert_eq!(
        machine.take_effects(),
        vec![crysirror_srpgstudio::event::Effect::Message {
            class: "StillMessage",
            text: "！？".to_string(),
            position: 2,
            speaker: 1,
            facial: 2,
        }]
    );
    let frame = machine.step_with_confirm(true)?;
    assert!(
        matches!(frame, Frame::Ran { answer: Answer::Move(MOVE_END), .. }),
        "confirm ends StillMessage: {frame:?}"
    );
    assert!(machine.finished());
    Ok(())
}

#[test]
fn srpg_event_command_body_evaluates_core_effects() -> anyhow::Result<()> {
    use crysirror_srpgstudio::event::{Effect, SoundEffect, decode_page_list};

    let commands = [
        command(1, 101, None, &[text("序章"), words(&[1, 10, 20]), vec![0u8; 16]]),
        command(2, 300, None, &[words(&[1, 5, 0])]),
        command(3, 301, None, &[words(&[0, 2])]),
        command(4, 302, None, &[words(&[1, 2, 7, 100])]),
        command(5, 303, None, &[words(&[1, 1])]),
        command(6, 1401, None, &[words(&[9, 1, 0])]),
    ];
    let bytes = section(&[&page_list(&[page(1, &commands)], "OP")], 238);
    let list = decode_page_list(&bytes, lists_start(238), 0x524)?;
    let mut machine = Machine::new_page(list.pages[0].clone())?;

    let mut effects = Vec::new();
    for _ in 0..32 {
        if machine.finished() {
            break;
        }
        machine.step_with_confirm(true)?;
        effects.extend(machine.take_effects());
    }
    assert!(machine.finished());
    assert!(effects.contains(&Effect::Title {
        text: "序章".to_string(),
        x: 10,
        y: 20,
        centered: true,
    }));
    assert!(effects.contains(&Effect::Sound(SoundEffect::MusicPlay {
        first: 1,
        reference: 5,
        play_type: 0,
    })));
    assert!(effects.contains(&Effect::Sound(SoundEffect::MusicStop {
        stop_type: 0,
        speed: 2,
    })));
    assert!(effects.contains(&Effect::Sound(SoundEffect::SoundPlay {
        slot: 1,
        first: 2,
        reference: 7,
    })));
    assert!(effects.contains(&Effect::Sound(SoundEffect::SoundStop {
        slot: 1,
        all: true,
    })));
    assert!(effects.contains(&Effect::VictoryMap {
        next_map_id: 9,
        rest_save_type: 1,
        map_victory_displayable: 0,
    }));
    Ok(())
}

/// The layer respects the engine's message-window hidden flag: it is read from
/// the store's own `MessageViewControl` singleton, not from a second copy.
#[test]
fn srpg_event_layer_reads_the_message_view_hidden_state() -> anyhow::Result<()> {
    let mut js = Js::new(&SRPG_STUDIO_JS)?;
    assert!(
        !message_view_hidden(Some(&mut js))?,
        "a store without the unit answers the native initial value"
    );
    assert!(!message_view_hidden(None)?, "no script host answers false");
    js.eval_code(
        "var MessageViewControl = { _isHidden: true, \
         isHidden: function() { return this._isHidden; }, \
         setHidden: function(value) { this._isHidden = value; } };",
    )?;
    assert!(message_view_hidden(Some(&mut js))?, "the hidden flag is read");
    js.eval_code("MessageViewControl.setHidden(false);")?;
    assert!(!message_view_hidden(Some(&mut js))?);
    Ok(())
}

/// The retail section, read only, when `SRPG_CENSUS_GAME` names the copy.
#[test]
fn srpg_event_driver_retail_section_matches_evidence() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os(GAME_DIR_ENV) else {
        eprintln!("srpg_event_driver_retail_section_matches_evidence: {GAME_DIR_ENV} is not set, skipping");
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let system = std::fs::read(dir.join("system.dat"))?;
    let material = record_material(&system)?;
    let mut file = std::fs::File::open(dir.join("data.dts"))?;
    let header = read_header(&mut file)?;
    let section = read_data_section(&mut file, &header, Some(&derive_data_schedule()))?;

    // `610,358,052 - 588,437,894 - 168` bytes of plaintext in this copy.
    assert_eq!(section.len(), 21_919_990);
    let section = DataSection::open(section, &material)?;
    assert_eq!(section.lead(), 238, "the leading word of this copy");
    assert_eq!(section.cursor(), 0x14);

    // The plaintext carries the copy's default records and scenario text, which
    // is what makes the `_dynamic` key the right one.
    for anchor in ["新規マップ", "新規スイッチ", "新規イベント"] {
        let needle = utf16(anchor);
        assert!(
            section
                .bytes()
                .windows(needle.len())
                .any(|window| window == needle),
            "{anchor} is in the plaintext"
        );
    }
    // The page list the container addresses (06.9): the scan starts at the
    // loaders' cursor and accepts only a structurally complete list.
    let located = locate_page_list(section.bytes(), section.cursor(), 0x524)?;
    assert!(
        !located.list.pages.is_empty(),
        "the addressed list holds a page"
    );
    eprintln!(
        "srpg_event_driver_retail_section_matches_evidence: {} plaintext bytes, lead {}, \
         loaders start at {:#x}; the first page list is at {:#x} ({} page(s), event {:?}, \
         page 0 carries {} command(s))",
        section.bytes().len(),
        section.lead(),
        section.cursor(),
        located.offset,
        located.list.pages.len(),
        located.list.event_name,
        located.list.pages[0].commands.len()
    );
    Ok(())
}

/// A host that answers the clock, records the submitted commands and publishes
/// every requested face as itself: these gated checks measure boot and the
/// parked session, not the face policy, which `tests/title.rs` measures.
struct Clock {
    clock: u64,
    submitted: Vec<Command>,
}

/// The permissive face catalogue of [`Clock`].
struct AnyFace;

impl FontLibrary for AnyFace {
    fn begin(&self, _: FontLoadSpec) -> crysirror_core::Result<FontJob> {
        Err(crysirror_core::Error::Unsupported(
            "event fixture font registration",
        ))
    }
    fn status(&self, _: FontJob) -> crysirror_core::Result<FontLoadState> {
        Err(crysirror_core::Error::Unsupported(
            "event fixture font status",
        ))
    }
    fn is_loaded(&self, _: &str) -> crysirror_core::Result<bool> {
        Ok(false)
    }
    fn release_job(&self, _: FontJob) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn release_font(&self, _: FontHandle) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn resolve(&self, _: &str) -> crysirror_core::Result<Option<FontInfo>> {
        Ok(None)
    }
    fn resolve_alias(&self, name: &str) -> crysirror_core::Result<Option<String>> {
        Ok(Some(name.to_string()))
    }
}

impl FileSystem for Clock {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::NotFound)
    }
    fn write_atomic(
        &mut self,
        _client: ClientId,
        _path: &VfsPath,
        _data: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

struct EmptyStorage;
impl crysirror_core::service::ClientStorage for EmptyStorage {
    fn read(&self, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::NotFound)
    }
    fn write_atomic(&self, _path: &VfsPath, _data: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn remove(&self, _path: &VfsPath) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn list(
        &self,
        _mount: crysirror_core::path::Mount,
        _dir: &str,
    ) -> crysirror_core::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

impl HostServices for Clock {
    fn submit(
        &mut self,
        _client: ClientId,
        commands: &[Command],
    ) -> crysirror_core::Result<()> {
        self.submitted.extend(commands.iter().cloned());
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        self.clock
    }
    fn font_library(
        &mut self,
        _client: ClientId,
    ) -> crysirror_core::Result<std::sync::Arc<dyn FontLibrary>> {
        Ok(std::sync::Arc::new(AnyFace))
    }
    fn storage(
        &mut self,
        _client: ClientId,
    ) -> crysirror_core::Result<std::sync::Arc<dyn crysirror_core::service::ClientStorage>> {
        Ok(std::sync::Arc::new(EmptyStorage))
    }
}

/// The port's own boot path on the retail copy, read only: the data section is
/// decrypted through `SrpgVm::step`, its key copy checked and the first event
/// page addressed. The step that finishes boot continues into the frame driver:
/// `ScriptCall_Setup` and `ScriptCall_Enter` now run (the session object answers
/// the map layer's simulator request), and `ScriptCall_Draw` stops at
/// `root.queryUI` because the project UI table is not decoded yet — the stop is
/// asserted by name instead of being swallowed.
#[test]
fn srpg_event_driver_port_boots_the_retail_section_when_gated() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os(GAME_DIR_ENV) else {
        eprintln!("srpg_event_driver_port_boots_the_retail_section_when_gated: {GAME_DIR_ENV} is not set, skipping");
        return Ok(());
    };
    let spec: ClientSpec = serde_json::from_value(serde_json::json!({
        "name": "game",
        "adapter": ENGINE_ID,
        "game": "local-installed",
        "config": {"game_dir": PathBuf::from(dir), "screen": [640, 480]},
    }))?;
    let mut vm = Factory.create(ClientId(1), &spec)?;
    let mut host = Clock { clock: 0, submitted: Vec::new() };
    let mut stopped = None;
    for _ in 0..4_096 {
        let input = InputFrame {
            buttons_down: 0,
            buttons_pressed: 0,
            pointer_x: 0,
            pointer_y: 0,
        };
        match vm.step(&mut host, input, 32) {
            Ok(_) => host.clock += 16,
            Err(error) => {
                stopped = Some(error.to_string());
                break;
            }
        }
    }
    assert!(!vm.preparation_pending(), "boot finished even though the frame stopped");

    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    assert_eq!(diagnostics["units"], 255);
    assert_eq!(diagnostics["evaluated"], 254);
    assert_eq!(diagnostics["data_section_bytes"], 21_919_990);
    assert_eq!(diagnostics["data_lead"], 238);
    assert_eq!(diagnostics["data_cursor"], 0x14);
    assert!(
        diagnostics["event_page"].as_u64().is_some(),
        "the container addressed a page list: {diagnostics}"
    );
    assert!(
        diagnostics["event_commands"].as_u64().unwrap_or(0) > 0,
        "the addressed page carries commands: {diagnostics}"
    );
    // 06.10's frame driver enters the title scene; the project UI/text-UI
    // tables, the graphics-list search and the input action family are
    // answered, so the empty-input title frame settles instead of naming an
    // unsupplied member. A stop would name its member, so it is not swallowed.
    assert!(
        stopped.is_none(),
        "the empty-input title frame settles; the stop names its member: {stopped:?}"
    );
    Ok(())
}

/// `root.getEventCommandObject()` on a real record, and the session's first
/// frame boundary. The copy is read only; the path list and the modification
/// times bracket every read.
#[test]
fn srpg_event_command_object_answers_from_real_record() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os(GAME_DIR_ENV) else {
        eprintln!(
            "srpg_event_command_object_answers_from_real_record: {GAME_DIR_ENV} is not set, skipping"
        );
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let stamp = std::time::SystemTime::now();
    let before = listing(&dir)?;

    let system = std::fs::read(dir.join("system.dat"))?;
    let material = record_material(&system)?;
    let mut file = std::fs::File::open(dir.join("data.dts"))?;
    let header = read_header(&mut file)?;
    let section = read_data_section(&mut file, &header, Some(&derive_data_schedule()))?;
    let section = DataSection::open(section, &material)?;

    // The container's real page list, its first page, and a `MessageShow`
    // record of that page.
    let located = locate_page_list(section.bytes(), section.cursor(), 0x524)?;
    let page = located
        .list
        .pages
        .first()
        .expect("the located list holds a page");
    assert!(!page.commands.is_empty(), "the page carries commands");
    let record = page
        .commands
        .iter()
        .find(|record| record.type_id == 0)
        .expect("the page carries a MessageShow record");
    let command = CommandObject::from_record(record);

    // Every accessor of the type's interface either answers or throws with its
    // own name and the recorded reason; none reads as undefined.
    let mut ctx = Context::default();
    let value = event_command_object(&command, &mut ctx)?;
    let object = value
        .as_object()
        .expect("the command object is an object");
    for accessor in command.accessors() {
        match command.answer(accessor) {
            AccessorAnswer::Refused(reason) => {
                let error = call_method(&object, accessor, &mut ctx)
                    .expect_err("a refused accessor throws")
                    .to_string();
                assert!(error.contains(accessor), "{error}");
                assert!(error.contains(reason), "{error}");
            }
            _ => {
                call_method(&object, accessor, &mut ctx)
                    .unwrap_or_else(|error| panic!("{accessor} answers: {error}"));
            }
        }
    }
    let text = call_method(&object, "getText", &mut ctx)?;
    assert_eq!(
        text.to_string(&mut ctx)
            .map_err(|error| anyhow::anyhow!("{error}"))?
            .to_std_string_escaped(),
        command.text.trim_end_matches('\0'),
        "getText answers the record's text"
    );

    // The page runs at least one enter and one move of a real record.
    let mut machine = Machine::new_page(page.clone())?;
    let mut frames = 0u32;
    while !machine.finished() && frames < 64 {
        if machine
            .current()
            .is_some_and(|record| record.class.cycle.is_none() && record.class.native.is_some())
        {
            machine.step_with_confirm(true)?;
        } else {
            let answer = match machine.phase() {
                Phase::Enter => Answer::Enter(true),
                Phase::Move => Answer::Move(MOVE_END),
                Phase::Done => break,
            };
            machine.frame(answer)?;
        }
        frames += 1;
    }
    assert!(frames > 0, "a real record ran at least one cycle call");
    eprintln!(
        "event_command={}:record {} at {:#x}, text {:?}, textPos {}, speaker {}, facial {}",
        command.class.class,
        command.index,
        record.offset,
        command.text,
        command.words.first().copied().unwrap_or(0),
        command.words.get(1).copied().unwrap_or(0),
        command.words.get(3).copied().unwrap_or(0),
    );

    // The session hands the host its first real frame boundary and then runs
    // the page; it no longer parks at boot. 06.10's frame driver continues the
    // step into the title scene: Setup and Enter run, and the title draw layer
    // stops at `root.queryUI` because the project UI table is not decoded, so
    // the stop is asserted by name instead of being swallowed.
    let spec: ClientSpec = serde_json::from_value(serde_json::json!({
        "name": "game",
        "adapter": ENGINE_ID,
        "game": "local-installed",
        "config": {"game_dir": dir, "screen": [640, 480]},
    }))?;
    let mut vm = Factory.create(ClientId(2), &spec)?;
    let mut host = Clock { clock: 0, submitted: Vec::new() };
    let mut boundary = None;
    let mut idle = false;
    let mut stopped = None;
    for _ in 0..4_096 {
        let input = InputFrame {
            buttons_down: 0,
            buttons_pressed: 0,
            pointer_x: 0,
            pointer_y: 0,
        };
        match vm.step(&mut host, input, 32) {
            Ok(yielded) => {
                if boundary.is_none() {
                    if let VmYield::WaitUntil(due) = yielded {
                        boundary = Some(due);
                    }
                }
                if yielded == VmYield::WaitForInput {
                    idle = true;
                    break;
                }
                host.clock += 16;
            }
            Err(error) => {
                stopped = Some(error.to_string());
                break;
            }
        }
    }
    // The title's stock draw layer stops the first frame by member name
    // (`root.queryUI` for the project UI table); before that the boot itself
    // yields budget or boundary yields.
    if let Some(stopped) = stopped {
        assert!(stopped.contains("ScriptCall_Draw"), "{stopped}");
        assert!(
            stopped.contains("root.queryUI"),
            "the stop names the unanswered member: {stopped}"
        );
    } else {
        let boundary = boundary.expect("the session hands a frame boundary");
        assert!(idle, "the page ends and the session waits for the player");
        eprintln!("frame_boundary=WaitUntil({boundary}ms)");
    }

    let after = listing(&dir)?;
    assert_eq!(before, after, "the copy's path list is unchanged");
    let touched = newer_than(&dir, stamp)?;
    assert!(
        touched.is_empty(),
        "no file under the copy was written: {touched:?}"
    );
    Ok(())
}

/// The event layer on the retail copy's first addressed page: the opening
/// event's first command is the `MessageShow` whose text field sits at
/// `0xB140` (the `#rec:b140` line), and the layer's step hands exactly that
/// text to the draw side. Read only; the copy is never written.
#[test]
fn srpg_event_layer_draws_the_retail_message_line_when_gated() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os(GAME_DIR_ENV) else {
        eprintln!(
            "srpg_event_layer_draws_the_retail_message_line_when_gated: {GAME_DIR_ENV} is not \
             set, skipping"
        );
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let system = std::fs::read(dir.join("system.dat"))?;
    let material = record_material(&system)?;
    let mut file = std::fs::File::open(dir.join("data.dts"))?;
    let header = read_header(&mut file)?;
    let section = read_data_section(&mut file, &header, Some(&derive_data_schedule()))?;
    let section = DataSection::open(section, &material)?;
    let located = locate_page_list(section.bytes(), section.cursor(), 0x524)?;

    // The addressed page list is the opening event; its first page starts with
    // the b140 line.
    let page = located.list.pages.first().expect("the list holds a page");
    let first = page.commands.first().expect("the page carries a command");
    assert_eq!(first.class.class, "MessageShow");
    assert_eq!(
        first.offset, 0xB11C,
        "the first record of the addressed page"
    );
    assert_eq!(
        first.offset + 0x24,
        0xB140,
        "the record's text field sits at the b140 line's offset (no label text, four words)"
    );
    let text = message_text(first).expect("the MessageShow carries its line");
    assert_eq!(
        text, "やめて――ッ！！",
        "the record's line is the copy's opening message"
    );

    // The message view is drawn once the enter call built it, and the move
    // keeps the message waiting.
    let mut machine = Machine::new_page(page.clone())?;
    machine.step()?;
    let drawn = machine.drawn().expect("the entered view is drawn");
    assert_eq!(message_text(drawn), Some(text));
    let frame = machine.step()?;
    assert!(matches!(
        frame,
        Frame::Ran {
            answer: Answer::Move(MOVE_CONTINUE),
            ..
        }
    ));
    assert_eq!(machine.drawn().and_then(message_text), Some(text));

    eprintln!(
        "event_layer_retail: page list {:#x} ({:?}), page 0 carries {} command(s); first record \
         {} type {} at {:#x}, text {:?}",
        located.offset,
        located.list.event_name,
        page.commands.len(),
        first.class.class,
        first.type_id,
        first.offset,
        text
    );
    Ok(())
}
