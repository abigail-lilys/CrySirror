// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Documentation contracts: the mode/profile record and the behaviour inventory
//! against the reference.
//!
//! The inventory check is the one non-vacuous guard here: `rules::BEHAVIOURS` is
//! the single truth for `docs/native-api/pasture.md` §4, so every §4 row must name
//! exactly the behaviour row it belongs to, by anchor and by name. Rows that
//! share an anchor (`0x6240`, `0x24e33`, `0x42c9f`, `0x1240`, `0x19520`) and the
//! two rows whose anchor is a census rather than a code site are exactly the
//! cases a positional check alone would let drift.

use crysirror_pasture::{rules, save, text};
use std::path::{Path, PathBuf};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(relative: &str) -> String {
    let path = repository().join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

/// One `docs/native-api/pasture.md` §4 row: the behaviour cell and its anchors.
struct Row {
    table: String,
    cell: String,
    anchors: Vec<u32>,
}

/// Every row of the §4.1–§4.4 tables, in document order.
fn inventory_rows(document: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut table: Option<String> = None;
    for line in document.lines() {
        let line = line.trim();
        if let Some(heading) = line.strip_prefix("### ") {
            let name = heading.split_whitespace().next().unwrap_or_default().to_owned();
            table = matches!(name.as_str(), "4.1" | "4.2" | "4.3" | "4.4").then_some(name);
            continue;
        }
        if line.starts_with("## ") {
            table = None;
            continue;
        }
        let Some(current) = &table else { continue };
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() < 3 || cells[0].eq_ignore_ascii_case("behaviour") {
            continue;
        }
        if cells[0].chars().all(|unit| unit == '-' || unit == ':') {
            continue;
        }
        rows.push(Row {
            table: current.clone(),
            cell: cells[0].to_owned(),
            anchors: anchors(cells[1]),
        });
    }
    rows
}

/// Every `0x`-prefixed address in one anchor cell.
fn anchors(cell: &str) -> Vec<u32> {
    let mut found = Vec::new();
    let mut rest = cell;
    while let Some(at) = rest.find("0x").or_else(|| rest.find("0X")) {
        rest = &rest[at + 2..];
        let digits: String = rest
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .collect();
        if digits.is_empty() {
            continue;
        }
        if let Ok(value) = u32::from_str_radix(&digits, 16) {
            found.push(value);
        }
        rest = &rest[digits.len()..];
    }
    found
}

/// A cell reduced to lowercase ASCII letters and digits.
fn normalised(cell: &str) -> String {
    cell.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|unit| unit.to_ascii_lowercase())
        .collect()
}

/// Whether every hyphen-separated word of a behaviour name occurs in the cell.
fn names_the_behaviour(name: &str, cell: &str) -> bool {
    let text = normalised(cell);
    name.split('-').all(|word| text.contains(word))
}

#[test]
fn test_readme_records_logic_port_mode_and_profile() {
    let readme = read("crates/crysirror-pasture/README.md");
    assert!(
        readme.contains("Onboarding mode: logic port"),
        "the README states the onboarding mode"
    );
    assert!(
        readme.contains(text::PROFILE_ID),
        "the README names the profile the RVA tables are bound to"
    );
    assert!(
        readme.contains(text::PROFILE_EXE_SHA256),
        "the README carries the measured identity digest"
    );
    for heading in [
        "## Entry",
        "## Profile",
        "## Mounts",
        "## Writable namespace",
        "## Encoding policy",
        "## Limits",
        "## Platform matrix",
    ] {
        assert!(
            readme.contains(heading),
            "the README is missing the {heading} section"
        );
    }
    assert!(
        readme.contains("Mount::Save"),
        "the README names the writable namespace"
    );
    assert!(
        readme.contains("UTF-16LE"),
        "the README states the encoding policy"
    );
    assert_eq!(
        save::snapshot_schema(),
        1,
        "the README's save section describes schema 1"
    );
}

#[test]
fn test_behaviour_inventory_covers_all_profile_rows() {
    let document = read("docs/native-api/pasture.md");
    let rows = inventory_rows(&document);
    assert_eq!(
        rows.len(),
        rules::BEHAVIOURS.len(),
        "the §4 tables and BEHAVIOURS hold the same number of rows"
    );
    let sizes: Vec<usize> = ["4.1", "4.2", "4.3", "4.4"]
        .iter()
        .map(|table| rows.iter().filter(|row| &row.table == table).count())
        .collect();
    assert_eq!(sizes, vec![6, 5, 5, 11], "the four §4 tables keep their rows");

    for (index, row) in rows.iter().enumerate() {
        // A row is identified by its anchor *and* its name: the anchor set says
        // which code sites the row is about, the name says which behaviour row
        // claims it. Both must select this row and only this row, which is what
        // keeps the rows that share an anchor from being swapped.
        let named: Vec<usize> = rules::BEHAVIOURS
            .iter()
            .enumerate()
            .filter(|(_, behaviour)| {
                let anchored = if row.anchors.is_empty() {
                    behaviour.rva == 0
                } else {
                    row.anchors.contains(&behaviour.rva)
                };
                anchored && names_the_behaviour(behaviour.name, &row.cell)
            })
            .map(|(index, _)| index)
            .collect();
        assert_eq!(
            named,
            vec![index],
            "§{} row {} ({}) must be exactly BEHAVIOURS[{}] ({} at {:#x}), matched {:?}",
            row.table,
            index + 1,
            row.cell,
            index,
            rules::BEHAVIOURS[index].name,
            rules::BEHAVIOURS[index].rva,
            named
                .iter()
                .map(|found| rules::BEHAVIOURS[*found].name)
                .collect::<Vec<_>>()
        );
    }

    // The two rows whose anchor is a census carry no code site, and every other
    // row does: that asymmetry is what the `rva: 0` marker means.
    let census = rules::BEHAVIOURS
        .iter()
        .filter(|behaviour| behaviour.rva == 0)
        .map(|behaviour| behaviour.name)
        .collect::<Vec<_>>();
    assert_eq!(census, vec!["utf16-string-pool", "fixed-width-wrapping"]);
    let unanchored = rows
        .iter()
        .filter(|row| row.anchors.is_empty())
        .count();
    assert_eq!(unanchored, census.len(), "only the census rows lack an anchor");
}
