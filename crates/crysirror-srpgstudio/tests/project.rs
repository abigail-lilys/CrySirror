//! The project-config block: the six texts, the `ConfigInfo` numeric block and
//! the `UserExtension` words (task 06.11a).
//!
//! The synthetic side builds the block from the grammar [`crysirror_srpgstudio::project`]
//! documents, at two gate values, and truncates it for the failure path. The
//! gated side reads the retail copy only through `SRPG_CENSUS_GAME` and never
//! writes or copies anything under it.

use std::fs::File;
use std::path::{Path, PathBuf};

use crysirror_srpgstudio::archive::sdts::{read_data_section, read_header};
use crysirror_srpgstudio::crypto::{derive_data_schedule, record_material};
use crysirror_srpgstudio::event::DataSection;
use crysirror_srpgstudio::project::{
    EXTENSION_WORD_COUNT, USER_OPTION_SLOTS, decode_project_config, decode_project_ui,
};

/// FNV-1a over the directory text's UTF-8 bytes: retail names stay out of the
/// repository while the pins keep the exact content.
fn text_digest(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The 16-byte key copy a fixture section starts with; the real section
/// carries `system.dat[8..24]` and a fixture only has to be self-consistent.
const MATERIAL: [u8; 16] = [
    0x53, 0x52, 0x50, 0x47, 0x2D, 0x70, 0x72, 0x6F, 0x6A, 0x65, 0x63, 0x74, 0x2D, 0x66, 0x69, 0x78,
];

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect()
}

/// One stored text field: the byte length, then UTF-16LE.
fn text(value: &str) -> Vec<u8> {
    let body = utf16(value);
    let mut bytes = (body.len() as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&body);
    bytes
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_le_bytes()).collect()
}

/// One `0x1FE` record: 13 words, plus one when the tag reaches `0x4D5`.
fn unit_command_entry(tag: u32, seed: u32) -> Vec<u8> {
    let mut bytes = words(&[
        seed,
        seed + 1,
        seed + 2,
        seed + 3,
        seed + 4,
        seed + 5,
        seed + 6,
        seed + 7,
        seed + 8,
        seed + 9,
        seed + 10,
        seed + 11,
        seed + 12,
    ]);
    if tag >= 0x4D5 {
        bytes.extend_from_slice(&(seed + 13).to_le_bytes());
    }
    bytes
}

/// One `0x195` record: two words, one more at the `0x43D` gate, then a `0x1FE`
/// list at the `0x4F3` gate.
fn unit_command_record(tag: u32) -> Vec<u8> {
    let mut bytes = words(&[10, 11]);
    if tag >= 0x43D {
        bytes.extend_from_slice(&12u32.to_le_bytes());
    }
    if tag >= 0x4F3 {
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&unit_command_entry(tag, 0x40));
    }
    bytes
}

/// One extension gate group's open values, distinct per group.
fn gate_values(seed: u32, count: usize) -> Vec<u8> {
    let values: Vec<u32> = (0..count).map(|index| seed + index as u32).collect();
    words(&values)
}

/// The block as loader `0x494160` reads it, for one gate value `tag`.
fn segment(tag: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    // Six texts into `+0x2D8..+0x2EC`.
    for value in ["FixtureWindow", "FixtureGame", "", "FixtureRoll", "", ""] {
        bytes.extend_from_slice(&text(value));
    }
    // `+0x2F0`: eight game options.
    bytes.extend_from_slice(&words(&[1, 0, 1, 0, 0, 1, 0, 1]));
    // `+0x310`: seven max values.
    bytes.extend_from_slice(&words(&[999999, 999999, 20, 8, 250, 200, 50]));
    // `+0x32C`: eleven max parameters at `0x418`, nine plus two defaults below.
    if tag >= 0x418 {
        bytes.extend_from_slice(&words(&[
            9999, 999, 999, 999, 999, 999, 999, 999, 99, 99, 30,
        ]));
    } else {
        bytes.extend_from_slice(&words(&[9999, 999, 999, 999, 999, 999, 999, 999, 99]));
    }
    // `+0x368`: the resolution index (read before the battle block).
    bytes.extend_from_slice(&2u32.to_le_bytes());
    // `+0x358`: four battle values.
    bytes.extend_from_slice(&words(&[5, 1, 40, 20]));
    // `+0x36C`: the `0x4834B0` structure.
    bytes.extend_from_slice(&words(&[1, 2, 3, 4]));
    if tag >= 0x43D {
        bytes.extend_from_slice(&9u32.to_le_bytes());
    }
    // `+0x380`: the `0x195` list.
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&unit_command_record(tag));
    // `+0x384`: the `0x9C4` list.
    bytes.extend_from_slice(&2u32.to_le_bytes());
    bytes.extend_from_slice(&words(&[7, 8]));
    // `+0x388`: the voice-category text and the gated words.
    if tag >= 0x3EA {
        bytes.extend_from_slice(&text("FixtureVoice"));
        bytes.extend_from_slice(&gate_values(0x100, 4));
    }
    let gates: &[(u32, u32, usize)] = &[
        (0x3EE, 0x110, 3),
        (0x3EF, 0x120, 1),
        (0x3F0, 0x130, 1),
        (0x3F1, 0x140, 2),
        (0x3F3, 0x150, 1),
        (0x3F9, 0x160, 1),
        (0x3FB, 0x170, 1),
        (0x3FE, 0x180, 3),
        (0x401, 0x190, 3),
        (0x404, 0x1A0, 1),
        (0x409, 0x1B0, 1),
        (0x40F, 0x1C0, 1),
        (0x413, 0x1D0, 1),
        (0x415, 0x1E0, 1),
        (0x418, 0x1F0, 3),
        (0x42B, 0x200, 2),
        (0x431, 0x210, 3),
        (0x437, 0x220, 1),
        (0x43D, 0x230, 1),
        (0x441, 0x240, 1),
        (0x446, 0x250, 1),
        (0x477, 0x260, 1),
        (0x489, 0x270, 1),
        (0x4A6, 0x280, 1),
        (0x4D2, 0x290, 1),
    ];
    for &(gate, seed, count) in gates {
        if tag >= gate {
            bytes.extend_from_slice(&gate_values(seed, count));
        }
    }
    bytes
}

/// A section carrying `body` at the loaders' cursor (`0x14`).
fn data_section(body: &[u8]) -> anyhow::Result<DataSection> {
    let mut bytes = MATERIAL.to_vec();
    bytes.extend_from_slice(&0xEEu32.to_le_bytes());
    bytes.extend_from_slice(body);
    Ok(DataSection::open(bytes, &MATERIAL)?)
}

#[test]
fn srpg_project_config_decodes_title_and_extension_blocks() -> anyhow::Result<()> {
    // The retail tag (`[0x503268]` = 0x524): every gate is open.
    let section = data_section(&segment(0x524))?;
    let config = decode_project_config(&section, 0x524)?;
    let _: &crysirror_srpgstudio::project::UserExtension = &config.user_extension;
    assert_eq!(config.structure_offset, 0x14);
    assert_eq!(config.window_title, "FixtureWindow");
    assert_eq!(config.game_title, "FixtureGame");
    assert_eq!(config.staff_roll_string, "");
    assert_eq!(
        config.other_texts,
        ["FixtureRoll".to_string(), String::new(), String::new()]
    );
    assert_eq!(config.game_options, [1, 0, 1, 0, 0, 1, 0, 1]);
    assert_eq!(config.max_values, [999999, 999999, 20, 8, 250, 200, 50]);
    assert_eq!(
        config.max_parameters,
        [9999, 999, 999, 999, 999, 999, 999, 999, 99, 99, 30]
    );
    assert_eq!(config.battle_values, [5, 1, 40, 20]);
    assert_eq!(config.resolution_index, 2);
    // The `+0x36C` structure: four words and the gated fifth (`+0x37C`).
    assert_eq!(config.tail_words, [1, 2, 3, 4, 9]);

    // The `UserExtension` words in write order: `+0x38C` starts the run.
    let extension = &config.user_extension;
    assert_eq!(extension.voice_category_name, "FixtureVoice");
    assert_eq!(extension.words.len(), EXTENSION_WORD_COUNT);
    assert_eq!(extension.word(0x38C)?, 0x100);
    assert_eq!(extension.word(0x398)?, 0x103);
    assert_eq!(extension.word(0x39C)?, 0x110);
    assert_eq!(extension.word(0x3E8)?, 0x1D0);
    assert_eq!(extension.word(0x3EC)?, 0x1E0);
    assert_eq!(extension.word(0x3F0)?, 0x1F0);
    assert_eq!(extension.word(0x3FC)?, 0x200);
    assert_eq!(extension.word(0x404)?, 0x210);
    assert_eq!(extension.word(0x428)?, 0x290);
    assert_eq!(extension.word(0x42C)?, 0x280);
    assert!(extension.word(0x388).is_err(), "the voice text is not a word");
    assert!(extension.word(0x430).is_err(), "past the run");

    // The 27 option slots follow `0x4293F0`'s table order, not the run order.
    let options = extension.user_options();
    assert_eq!(options.len(), USER_OPTION_SLOTS);
    assert_eq!(options[0], extension.word(0x390)?);
    assert_eq!(options[13], extension.word(0x3E4)?);
    assert_eq!(options[14], extension.word(0x3E8)?);
    assert_eq!(options[25], extension.word(0x3EC)?);
    assert_eq!(options[26], extension.word(0x428)?);

    // Below every gate (`0x300`): the numeric block still reads, the max
    // parameters fall back to nine words plus the native `0x1E` pair, and the
    // extension takes the native defaults.
    let low = data_section(&segment(0x300))?;
    let low = decode_project_config(&low, 0x300)?;
    assert_eq!(low.window_title, "FixtureWindow");
    assert_eq!(low.max_parameters[8], 99);
    assert_eq!(low.max_parameters[9], 0x1E);
    assert_eq!(low.max_parameters[10], 0x1E);
    // The gated fifth word is `0` below `0x43D` and is not consumed.
    assert_eq!(low.tail_words, [1, 2, 3, 4, 0]);
    assert_eq!(low.user_extension.voice_category_name, "");
    assert_eq!(low.user_extension.word(0x428)?, 0);
    assert_eq!(low.user_extension.word(0x42C)?, 1);
    // `0x3E8` defaults to 1 (`0x413`), and the closed `0x415` branch writes it
    // again; `0x3F0` defaults to 1, the factors to 100, the AI words to 1, the
    // experience rate to 1, the message words to 0.
    assert_eq!(low.user_extension.word(0x3E8)?, 1);
    assert_eq!(low.user_extension.word(0x3F0)?, 1);
    assert_eq!(low.user_extension.word(0x3F4)?, 0);
    assert_eq!(low.user_extension.word(0x3F8)?, 0);
    assert_eq!(low.user_extension.word(0x3FC)?, 100);
    assert_eq!(low.user_extension.word(0x400)?, 100);
    assert_eq!(low.user_extension.word(0x404)?, 1);
    assert_eq!(low.user_extension.word(0x408)?, 1);
    assert_eq!(low.user_extension.word(0x40C)?, 1);
    assert_eq!(low.user_extension.word(0x410)?, 1);
    assert_eq!(low.user_extension.word(0x414)?, 1);
    assert_eq!(low.user_extension.word(0x420)?, 0);
    println!("project_config_fixture=ok");
    Ok(())
}

#[test]
fn srpg_project_config_truncated_section_fails_visibly() {
    let body = segment(0x524);
    // Cut inside the extension: the last word is missing.
    let truncated = &body[..body.len() - 6];
    let section = data_section(truncated).expect("a section long enough for its header");
    let error = decode_project_config(&section, 0x524).expect_err("a truncated block fails");
    let message = format!("{error:#}");
    assert!(
        message.contains("project"),
        "the failure names the project block: {message}"
    );
    assert!(
        message.contains("runs past") || message.contains("truncated"),
        "the failure names the missing bytes: {message}"
    );
    println!("project_config_truncated=named-failure");
}

#[test]
fn srpg_project_config_real_copy_reports_fields() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SRPG_CENSUS_GAME") else {
        // A named skip: the synthetic side above is the port's own evidence;
        // the retail fields are quoted only when the copy is present.
        println!("skipped: SRPG_CENSUS_GAME is not set (retail project config)");
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let section = retail_section(&dir)?;
    let config = decode_project_config(&section, 0x524)?;
    let strings = config
        .texts()
        .iter()
        .filter(|text| !text.trim_end_matches('\0').is_empty())
        .count();
    println!("project_config_strings={strings}");
    println!("user_options={}", USER_OPTION_SLOTS);
    println!("project_config_segment={:#x}", config.structure_offset);
    println!("project_config_max_parameters={}", config.max_parameters.len());
    anyhow::ensure!(strings >= 1, "the retail block carries no text: {strings}");
    anyhow::ensure!(
        config.user_extension.user_options().len() == 27,
        "the option table has 27 slots"
    );
    anyhow::ensure!(
        config.structure_offset > section.cursor(),
        "the retail block sits past the section header: {:#x}",
        config.structure_offset
    );
    println!("project_config_options={:?}", config.game_options);
    println!("project_config_resolution={}", config.resolution_index);
    Ok(())
}

/// The text surface a translation layer binds to: the six project texts
/// (`srpgstudio:data.dts#project:<field>`) and the project UI/text-UI keys
/// (`root.queryUI` / `root.queryTextUI` resolve them by name).
///
/// The keys are the port's own: `data.dts` carries one block, so the key has to
/// name both the container and the stored field, and the text-UI key is the
/// record's own `+0x10`. A key that resolves is a key the acceptance path can
/// address; the battle setup's command list asks for `setupcommand_title`
/// (`scene\scene-battlesetup.js`), so that key has to be one of them.
#[test]
fn srpg_project_text_surface_real_copy_lists_keys() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SRPG_CENSUS_GAME") else {
        println!("skipped: SRPG_CENSUS_GAME is not set (retail text surface)");
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let section = retail_section(&dir)?;
    let config = decode_project_config(&section, 0x524)?;
    // `getWindowTitle`/`getGameTitle`/`getStaffRollString` (`0x428EA0` /
    // `0x428F50` / `0x4290B0`) are the three read getters; the three
    // `other_texts` have no getter yet, so their keys are declared but a
    // translation layer can only bind them once a reader exists.
    let fields = [
        ("window_title", &config.window_title, true),
        ("game_title", &config.game_title, true),
        ("staff_roll_string", &config.staff_roll_string, true),
        ("other_text_0", &config.other_texts[0], false),
        ("other_text_1", &config.other_texts[1], false),
        ("other_text_2", &config.other_texts[2], false),
    ];
    let mut project_chars = 0usize;
    for (field, text, has_getter) in fields {
        let text = text.trim_end_matches('\0');
        project_chars += text.chars().count();
        println!(
            "project_text_key=srpgstudio:data.dts#project:{field} chars={} getter={has_getter}",
            text.chars().count()
        );
    }

    let ui = decode_project_ui(&section)?;
    let mut text_ui_chars = 0usize;
    for record in &ui.text_ui {
        let display = record.display.trim_end_matches('\0');
        text_ui_chars += display.chars().count();
        println!(
            "textui_key=srpgstudio:data.dts#textui:{} chars={}",
            record.key.trim_end_matches('\0'),
            display.chars().count()
        );
    }
    println!("textui_records={}", ui.text_ui.len());
    println!("ui_records={}", ui.ui.len());
    println!("project_text_chars={project_chars}");
    println!("textui_chars={text_ui_chars}");

    anyhow::ensure!(
        project_chars > 0,
        "the retail project block carries no text to bind"
    );
    anyhow::ensure!(
        !ui.text_ui.is_empty(),
        "the retail project carries a text-UI table"
    );
    anyhow::ensure!(
        ui.text_ui
            .iter()
            .all(|record| !record.key.trim_end_matches('\0').is_empty()),
        "every text-UI record carries the key `queryTextUI` resolves"
    );
    // The scene-3 command list's own key: a text surface that cannot address it
    // would leave the battle setup's labels out of every translation pass.
    let key = ui
        .text_ui_record("setupcommand_title")
        .expect("the battle setup command title resolves");
    anyhow::ensure!(
        !key.display.trim_end_matches('\0').is_empty(),
        "the battle setup command title carries a display text"
    );
    // And the UI side, which the map layer's panels resolve: `sortie_panel` is
    // the picture `BattleSetupScene._drawSortieMark` asks for.
    anyhow::ensure!(
        ui.ui_record("sortie_panel").is_some(),
        "the sortie panel picture record resolves"
    );
    Ok(())
}

/// FNV-1a over one record's measured fields, in walk order.
///
/// The digest is the whole-list alignment pin: every record's index, size,
/// the `+0x28` count (the sortie-position count; the earlier walk called it
/// the region count, the bytes are the same), end offset and name enter it, so
/// a port that drifts by one byte anywhere in the 169-record walk changes it.
/// The expected value comes from the independent Python walk (`walk28.py` in
/// `~/.pc2android/analysis/residue`, which reads the same decrypted section).
fn map_record_digest(records: &[crysirror_srpgstudio::map_list::MapRecord]) -> u64 {
    let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100_0000_01B3);
        }
    };
    for record in records {
        eat(&record.index.to_le_bytes());
        eat(&record.width.to_le_bytes());
        eat(&record.height.to_le_bytes());
        eat(&record.sortie_max.to_le_bytes());
        eat(&(record.end as u64).to_le_bytes());
        eat(record.name.as_bytes());
        eat(&[0]);
    }
    hash
}

/// The project block's map-common-event list is addressed the way the project
/// loader reads it: from the map list's end (`0xB91FEE`) through the two
/// class-`0x384` name lists and the class-`0x385` list to the `+0xB0` count
/// word. The count and each element's type-9 block are pinned; a stop would
/// have to name the construct it stopped at and carry its gap.
#[test]
fn srpg_map_common_events_real_copy_measure_the_project_list() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SRPG_CENSUS_GAME") else {
        println!("skipped: SRPG_CENSUS_GAME is not set (retail map-common events)");
        return Ok(());
    };
    let section = retail_section(&PathBuf::from(dir))?;
    let events = crysirror_srpgstudio::map_list::decode_project_events(&section, 0x524)?;
    println!("events_start={:#x}", events.start);
    println!("events_prefix_384={:?}", events.prefix_384);
    println!("events_prefix_385={:?}", events.prefix_385);
    println!("events_at={:#x}", events.at);
    println!("events_count={}", events.count);
    println!("events_walked={}", events.records.len());
    for (ordinal, record) in events.records.iter().enumerate() {
        println!(
            "events_record={} index={} kind={} info={:?}",
            ordinal + 1,
            record.index,
            record.kind,
            record.info
        );
    }
    println!("events_stop_at={:#x}", events.stop_at);
    println!(
        "events_stop={}",
        events.stop.clone().unwrap_or_else(|| "-".to_string())
    );
    anyhow::ensure!(
        events.start == 0xB91FEE,
        "the list starts where the map list ends: {:#x}",
        events.start
    );
    anyhow::ensure!(
        events.prefix_384 == [17, 3],
        "the two 0x384 lists carry 17 and 3 records: {:?}",
        events.prefix_384
    );
    anyhow::ensure!(
        events.prefix_385 == Some(3),
        "the 0x385 list carries 3 records: {:?}",
        events.prefix_385
    );
    anyhow::ensure!(
        events.at == 0xB940FA,
        "the count word sits at the measured offset: {:#x}",
        events.at
    );
    anyhow::ensure!(events.count == 3, "the list declares 3 records");
    anyhow::ensure!(
        events.stop.is_none(),
        "the walk stops at {:#x}: {}",
        events.stop_at,
        events.stop.as_deref().unwrap_or("-")
    );
    anyhow::ensure!(
        events.records.len() == events.count as usize,
        "the walk finishes {} of {} records",
        events.records.len(),
        events.count
    );
    // The three elements and the two cells `EventCommonArray.createArray`
    // filters on: element 1 is an `AUTO` (1) event with `isFirst` clear, and
    // elements 2/3 are `ENDING` (5) events with `isFirst` set — none is the
    // `OPENING` (4) type the battle-setup caller passes, so the filter yields
    // no event and the caller's loops run zero iterations.
    let measured: [(u32, u32, bool); 3] = [(1, 1, false), (2, 5, true), (0, 5, true)];
    for (record, (index, kind, first)) in events.records.iter().zip(measured) {
        anyhow::ensure!(
            record.index == index,
            "the element's list index: {} vs {index}",
            record.index
        );
        anyhow::ensure!(record.kind == 9, "the element is a type-9 event");
        let info = record.info.expect("the type-9 block is read");
        anyhow::ensure!(
            info[0] == kind && (info[1] != 0) == first,
            "the element's block: {:?} vs type {kind} first {first}",
            info
        );
    }
    anyhow::ensure!(
        events.stop_at == 0xB965D2,
        "the three records end at the measured offset: {:#x}",
        events.stop_at
    );
    Ok(())
}

/// The retail map list is addressed at the section's hand-off cursor and walks
/// all 169 records: every record's index, size, `+0x28` count, name and end
/// offset is the one the independent Python walk measures, the first record
/// ends at `0x136C`, and the last ends at `0xB91FEE`. A stop would have to name
/// the construct it stopped at and carry its gap.
#[test]
fn srpg_map_list_real_copy_walks_all_records() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SRPG_CENSUS_GAME") else {
        println!("skipped: SRPG_CENSUS_GAME is not set (retail map list)");
        return Ok(());
    };
    let section = retail_section(&PathBuf::from(dir))?;
    let list = crysirror_srpgstudio::map_list::decode(&section, 0x524)?;
    println!("map_list_at={:#x}", list.at);
    println!("map_list_count={}", list.count);
    println!("map_list_walked={}", list.records.len());
    let mut start = list.at + 4;
    for (ordinal, record) in list.records.iter().enumerate() {
        println!(
            "map_list_record={} at={:#x} end={:#x} index={} {}x{} n={} name={}",
            ordinal + 1,
            start,
            record.end,
            record.index,
            record.width,
            record.height,
            record.sortie_max,
            record.name
        );
        start = record.end;
    }
    println!("map_list_digest={:#018x}", map_record_digest(&list.records));
    println!("map_list_stop_at={:#x}", list.stop_at);
    println!(
        "map_list_stop={}",
        list.stop.clone().unwrap_or_else(|| "-".to_string())
    );
    anyhow::ensure!(
        list.at == section.cursor(),
        "the list starts at the hand-off cursor {:#x}: {:#x}",
        section.cursor(),
        list.at
    );
    anyhow::ensure!(list.count == 169, "the retail list declares 169 records");
    // The whole list, not a prefix: the walk finishes every declared record and
    // reports no stop.
    anyhow::ensure!(
        list.stop.is_none(),
        "the walk stops at {:#x}: {}",
        list.stop_at,
        list.stop.as_deref().unwrap_or("-")
    );
    anyhow::ensure!(
        list.records.len() == list.count as usize,
        "the walk finishes {} of {} records",
        list.records.len(),
        list.count
    );
    anyhow::ensure!(list.complete(), "the list reports complete");
    let first = &list.records[0];
    anyhow::ensure!(first.index == 149, "record 1's index is 149");
    anyhow::ensure!(
        (first.width, first.height) == (20, 15),
        "record 1 is 20x15"
    );
    anyhow::ensure!(first.sortie_max == 5, "record 1 carries 5 sortie positions");
    anyhow::ensure!(
        text_digest(&first.name) == 0x916f_c88f_1d41_1110,
        "record 1's name is the default (pinned by digest): {:#x}",
        text_digest(&first.name)
    );
    anyhow::ensure!(
        first.end == 0x136C,
        "record 1 ends where the copy measures it: {:#x}",
        first.end
    );
    // Record 2 is the first record whose tile text and name are set (`26x22`,
    // both texts pinned by digest), the boundary the earlier port stopped at.
    let second = list
        .record_with_index(90)
        .expect("record 2 (index 90) walks");
    anyhow::ensure!(
        (second.width, second.height) == (26, 22),
        "record 2 is 26x22: {}x{}",
        second.width,
        second.height
    );
    anyhow::ensure!(
        text_digest(&second.tile_text) == 0x1b51_c47f_5f8a_2423,
        "record 2's tile text matches the measured text: {:#x}",
        text_digest(&second.tile_text)
    );
    anyhow::ensure!(
        text_digest(&second.name) == 0x7502_4d1c_68ac_ac5a,
        "record 2's name matches the measured text: {:#x}",
        text_digest(&second.name)
    );
    // The start map is the record `newGame` installs (`+8` index 1, the `OP`
    // map at end `0x4587AC`). Its list cells are the ones the ten
    // `IScriptGameSession` list members answer: the three class-0 object lists
    // at `+0x228`/`+0x230`/`+0x294` (`sub_lists[3..6]`, the enemy/ally/guest
    // lists `0x418A50` and `0x43D400` read) and the six class-`0x1F4` event
    // lists at `+0x238`..`+0x24C`. These counts are what the battle-setup entry
    // walks, so a wrong cell here would surface as a wrong unit list.
    let start = list.record_with_index(1).expect("the start map (index 1) walks");
    println!(
        "map_list_start_lists=sub_lists{:?} tail_events{:?}",
        start.sub_lists, start.tail_events
    );
    anyhow::ensure!(
        start.sub_lists == [4, 4, 1, 1, 0, 0],
        "the start map's six sub-lists are {:?}",
        start.sub_lists
    );
    anyhow::ensure!(
        start.tail_events == [0, 3, 0, 1, 0, 0],
        "the start map's six event lists are {:?}",
        start.tail_events
    );
    // The three class-0 object lists carry their elements, and every cell below
    // is one the `IScriptUnit` wrapper reads: `getName` `+0x40`, `getMapX`
    // `+0x48`, `getMapY` `+0x4C`, `getLv` `+0x50` (`0x42BBB0`, `0x42BE70`,
    // `0x42BED0`, `0x42BD90`). The start map places one enemy and one ally and
    // no guest, which is what `FilterControl.getAliveListArray` walks.
    let enemy = start
        .script_list_units("getEnemyList")
        .expect("the enemy list keeps its elements");
    let ally = start
        .script_list_units("getAllyList")
        .expect("the ally list keeps its elements");
    let guest = start
        .script_list_units("getGuestList")
        .expect("the guest list keeps its elements");
    println!(
        "map_list_start_enemy={:?}",
        enemy.iter().map(|unit| unit.map_x).collect::<Vec<_>>()
    );
    println!("map_list_start_ally={}", ally.len());
    println!("map_list_start_guest={}", guest.len());
    anyhow::ensure!(enemy.len() == 1, "the enemy list holds one unit: {}", enemy.len());
    anyhow::ensure!(ally.is_empty(), "the ally list is empty: {}", ally.len());
    anyhow::ensure!(guest.is_empty(), "the guest list is empty: {}", guest.len());
    let enemy = &enemy[0];
    anyhow::ensure!(
        text_digest(&enemy.name) == 0x3279_f385_17ad_7ab0
            && (enemy.map_x, enemy.map_y) == (10, 9),
        "the enemy unit matches the measured name at 10,9: {:#x}",
        text_digest(&enemy.name)
    );
    anyhow::ensure!(enemy.level == 1, "the enemy unit is level 1: {}", enemy.level);
    anyhow::ensure!(enemy.hp == 23, "the enemy unit's hp cell is 23: {}", enemy.hp);
    anyhow::ensure!(
        enemy.sortie_state == 0 && enemy.alive_state == 0,
        "the enemy unit starts SORTIE/ALIVE: {}/{}",
        enemy.sortie_state,
        enemy.alive_state
    );
    // The record's `+0x58` block is the 20-word item-id array the save writer
    // stores back (`0x475390`); this enemy carries id `16` in the first slot
    // and `-1` in the other nineteen. The player-mode loader zeroes the runtime
    // item pointers (`0x475FDF..0x476005`) and never resolves these ids, so the
    // port keeps the ids as words and answers the null slots.
    anyhow::ensure!(
        enemy.item_ids[0] == 16
            && enemy.item_ids[1..].iter().all(|id| *id == 0xFFFF_FFFF),
        "the enemy unit's item-id block is [16, -1 ..]: {:?}",
        enemy.item_ids
    );
    // The `0x483A10` block's eleven parameter words are the cells
    // `getParamValue` (`0x42CAF0`) answers: MHP 23 matches the hp cell.
    anyhow::ensure!(
        enemy.parameters == [23, 18, 18, 14, 10, 7, 5, 4, 7, 1, 6],
        "the enemy unit's eleven parameter words: {:?}",
        enemy.parameters
    );
    // The class-0 record's `+0x144` `0x9C6` list is the id list the reference
    // list object (`0x4767C0`) stores at `+0x238`, and `getTypeCount`
    // (`0x428220`) counts its nodes. This enemy carries no entry, so
    // `_pushSkillValue`'s loop over `getSkillReferenceList` runs zero times.
    anyhow::ensure!(
        enemy.skill_reference_count == 0,
        "the enemy unit's +0x144 skill-id list is empty: {}",
        enemy.skill_reference_count
    );
    // The record's `+0x134` custom-data text is the object `IScriptUnit.custom`
    // (`0x42D0B0`) answers: the class-0 constructor `0x4767C0` evaluates it
    // through `sys_getObjectFromString` (`0x46F8C0`, called at `0x47696D`) and
    // stores the answer at `+0x1E8` (`0x476975`). This enemy's text is empty —
    // the helper's empty-text branch (`0x46F913`) — so its custom object is the
    // empty one. The walk keeps 2645 non-empty texts over its 3347 place units
    // (`{ OT_EP : { Value:4}\r\n}`, `{stateGuardNo:11\r\n}`), and those answer
    // the named refusal instead of an object the port did not evaluate.
    anyhow::ensure!(
        enemy.custom_script.is_empty(),
        "the OP enemy's +0x134 text is empty: {:?}",
        enemy.custom_script
    );
    let mut place_units = 0usize;
    let mut with_text = 0usize;
    for map in &list.records {
        for units in map.place_units.iter() {
            for unit in units.iter() {
                place_units += 1;
                with_text += usize::from(!unit.custom_script.is_empty());
            }
        }
    }
    anyhow::ensure!(
        (place_units, with_text) == (3347, 2645),
        "the place records carry {with_text} custom texts over {place_units} units"
    );
    // The two cell arrays are the record's `width * height` words; the start map
    // keeps an ascending low-half id (`0x2002_0001`, `0x2002_0002`, ...) and the
    // second array the same word with the high half `0x3002`, so the two arrays
    // differ only in that flag.
    anyhow::ensure!(
        start.cells.len() == (start.width * start.height) as usize,
        "the start map keeps 25*18 cell words: {}",
        start.cells.len()
    );
    anyhow::ensure!(
        start.cells[1] == 0x2002_0001 && start.cells_second[1] == 0x3002_0001,
        "the cell word's low half is the chip id: {:#x}/{:#x}",
        start.cells[1],
        start.cells_second[1]
    );
    // The last record ends the list; the walk ends at the same offset.
    let last = list.records.last().expect("records are non-empty");
    anyhow::ensure!(last.index == 101, "record 169's index is 101");
    anyhow::ensure!(
        (last.width, last.height) == (27, 28),
        "record 169 is 27x28: {}x{}",
        last.width,
        last.height
    );
    anyhow::ensure!(last.sortie_max == 5, "record 169 carries 5 sortie positions");
    anyhow::ensure!(
        text_digest(&last.name) == 0xdbaf_0468_76c4_246f,
        "record 169's name matches the measured text: {:#x}",
        text_digest(&last.name)
    );
    anyhow::ensure!(
        last.end == 0xB91FEE,
        "record 169 ends where the copy measures it: {:#x}",
        last.end
    );
    anyhow::ensure!(
        list.stop_at == last.end,
        "the walk ends at the last record's end {:#x}: {:#x}",
        last.end,
        list.stop_at
    );
    // Every record's measured fields, aligned against the Python walk.
    anyhow::ensure!(
        map_record_digest(&list.records) == 0x2715_7101_3E62_242E,
        "the 169-record digest is the Python walk's: {:#018x}",
        map_record_digest(&list.records)
    );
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

/// One project UI record: `{id, image, graphics, group, display, key}`.
fn ui_record(id: u32, graphics: u32, group: u32, display: &str, key: &str) -> Vec<u8> {
    let mut bytes = words(&[id, 0, graphics, group]);
    bytes.extend_from_slice(&text(display));
    bytes.extend_from_slice(&text(&format!("{key}\0")));
    bytes
}

/// One project text-UI record:
/// `{id, font, color, image group, image, option, display, key}`.
fn text_ui_record(display: &str, key: &str) -> Vec<u8> {
    let mut bytes = words(&[0, 0, 0x0000FF, 0, 0, 2]);
    bytes.extend_from_slice(&text(display));
    bytes.extend_from_slice(&text(&format!("{key}\0")));
    bytes
}

#[test]
fn srpg_project_ui_tables_decode_records() -> anyhow::Result<()> {
    let mut body = (2u32).to_le_bytes().to_vec();
    body.extend_from_slice(&ui_record(0, 0x0001_0000, 8, "cursor", "cursor"));
    body.extend_from_slice(&ui_record(1, 0x0002_0005, 14, "logo", "gamelogo_frame"));
    body.extend_from_slice(&(1u32).to_le_bytes());
    body.extend_from_slice(&text_ui_record("heading", "openingcommand_title"));
    let section = data_section(&body)?;
    let ui = decode_project_ui(&section)?;
    assert_eq!(ui.ui_offset, 0x14);
    assert_eq!(ui.ui.len(), 2);
    let cursor = ui.ui_record("cursor").expect("the first key resolves");
    assert_eq!(cursor.id, 0);
    assert_eq!(cursor.graphics_selector(), 1);
    assert_eq!(cursor.graphics_index(), 0);
    assert_eq!(cursor.group, 8);
    assert_eq!(cursor.display, "cursor");
    let logo = ui.ui_record("gamelogo_frame").expect("the logo key resolves");
    assert_eq!(logo.graphics_selector(), 2, "the resolver's null branch");
    assert_eq!(logo.graphics_index(), 5);
    assert_eq!(logo.group, 14);
    assert!(ui.ui_record("absent").is_none());
    assert_eq!(ui.text_ui.len(), 1);
    let text = ui
        .text_ui_record("openingcommand_title")
        .expect("the text-UI key resolves");
    assert_eq!(text.font, 0);
    assert_eq!(text.color, 0x0000FF);
    assert_eq!(text.color_rgb(), 0xFF0000, "the loader swaps R and B");
    assert_eq!(text.option, 2);
    assert_eq!(text.display, "heading");
    assert!(ui.text_ui_record("absent").is_none());

    // A cut inside the text-UI table fails by name.
    let cut = &body[..body.len() - 4];
    let truncated = data_section(cut)?;
    let error = decode_project_ui(&truncated).expect_err("a truncated table fails");
    let message = format!("{error:#}");
    assert!(message.contains("UI"), "the failure names the tables: {message}");
    println!("project_ui_fixture=ok");
    Ok(())
}

/// One class-0x12E graphics record: `{id, kind, name, category}`.
fn graphics_record(id: u32, kind: u32, name: &str, category: u32) -> Vec<u8> {
    let mut bytes = words(&[id, kind]);
    bytes.extend_from_slice(&text(&format!("{name}\0")));
    bytes.extend_from_slice(&category.to_le_bytes());
    bytes
}

/// One class-0x12E list: the count, then its records.
fn graphics_list(entries: &[(&str, u32, u32)]) -> Vec<u8> {
    let mut bytes = (entries.len() as u32).to_le_bytes().to_vec();
    for (index, (name, kind, category)) in entries.iter().enumerate() {
        bytes.extend_from_slice(&graphics_record(index as u32, *kind, name, *category));
    }
    bytes
}

#[test]
fn srpg_project_graphics_lists_decode_records() -> anyhow::Result<()> {
    use crysirror_srpgstudio::project::{GRAPHICS_LISTS, decode_project_graphics};

    let mut body = Vec::new();
    for group in 0..GRAPHICS_LISTS {
        let name = format!("!picture{group}");
        body.extend_from_slice(&graphics_list(&[(name.as_str(), 0, group as u32)]));
    }
    let section = data_section(&body)?;
    let graphics = decode_project_graphics(&section)?;
    assert_eq!(graphics.structure_offset, Some(0x14));
    assert_eq!(graphics.type0.len(), GRAPHICS_LISTS);
    assert_eq!(graphics.type1.len(), GRAPHICS_LISTS);
    assert!(
        graphics.type1.iter().all(Vec::is_empty),
        "the selector-1 array has no writer (constructor-empty)"
    );
    let record = graphics.record(0, 10, 0).expect("group 10 index 0 resolves");
    assert_eq!(record.id, 0);
    assert_eq!(record.name, "!picture10");
    assert_eq!(record.category, 10);
    assert_eq!(record.kind, 0);
    assert_eq!(record.kind_label(), "png");
    // menu_selectCursor's native answer: the selector-1 list is empty.
    assert!(graphics.record(1, 10, 0).is_none());
    // The index is searched with `movsx` (0x48E786): bit 15 set is negative.
    assert!(graphics.record(0, 10, 0x8000).is_none());
    assert!(graphics.record(0, 10, 1).is_none());
    assert!(graphics.record(0, GRAPHICS_LISTS as u32, 0).is_none());
    assert_eq!(graphics.records(), GRAPHICS_LISTS);
    println!("project_graphics_fixture=ok");
    Ok(())
}

#[test]
fn srpg_project_graphics_absent_section_answers_empty_lists() -> anyhow::Result<()> {
    use crysirror_srpgstudio::project::{GRAPHICS_LISTS, decode_project_graphics};

    // The native constructor (0x45E140) builds fifteen empty class-0x12E lists
    // per selector; a section without the run keeps that shape, and 0x48E740's
    // search answers null instead of failing.
    let section = data_section(&[])?;
    let graphics = decode_project_graphics(&section)?;
    assert_eq!(graphics.structure_offset, None);
    assert_eq!(graphics.type0.len(), GRAPHICS_LISTS);
    assert_eq!(graphics.type1.len(), GRAPHICS_LISTS);
    assert_eq!(graphics.records(), 0);
    assert!(graphics.record(0, 10, 0).is_none());
    assert!(graphics.record(1, 10, 0).is_none());
    println!("project_graphics_absent=constructor-shape");
    Ok(())
}
