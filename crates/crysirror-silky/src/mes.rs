//! Checked code-relative addresses for Silky's MES/LIB instruction stream.
pub(crate) mod machine;
use crate::profile;
use anyhow::{Context, Result, bail, ensure};

fn string_at<'a>(bytes: &mut &'a [u8]) -> Result<&'a [u8]> {
    let end = bytes
        .iter()
        .take(1024)
        .position(|&c| c == 0)
        .context("unterminated MES text")?;
    let (field, rest) = bytes.split_at(end);
    *bytes = &rest[1..];
    Ok(field)
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Instruction<'a> {
    pub(crate) pc: usize,
    pub(crate) op: u8,
    pub(crate) integer: i32,
    pub(crate) string: &'a [u8],
}

impl Instruction<'_> {
    pub(crate) fn int(self, expected: i32) -> bool {
        self.op == 0x32 && self.integer == expected
    }
}

pub(crate) fn instruction<'a>(
    code: &'a [u8],
    pc: usize,
    cursor: &mut &'a [u8],
) -> Result<Instruction<'a>> {
    let (&op, rest) = cursor.split_first().context("truncated MES instruction")?;
    *cursor = rest;
    let mut ins = Instruction {
        pc,
        op,
        ..Default::default()
    };
    match op {
        10 | 11 | 51 => ins.string = string_at(cursor)?,
        1 | 20 | 21 | 22 | 25 | 26 | 27 | 50 => {
            let (argument, rest) = cursor.split_at_checked(4).context("short MES operand")?;
            ins.integer = i32::from_be_bytes(argument.try_into()?);
            *cursor = rest;
        }
        28 => {
            let (&argument, rest) = cursor.split_first().context("short MES byte")?;
            ins.integer = i32::from(argument);
            *cursor = rest;
        }
        _ => {}
    }
    ensure!(pc < code.len(), "MES instruction outside module");
    Ok(ins)
}

#[derive(Debug)]
pub(crate) struct Module {
    name: String,
    bytes: Vec<u8>,
    body: usize,
    pub(crate) digest: [u8; 32],
    starts: Vec<u32>,
    labels: Vec<u32>,
}

#[derive(Clone, Copy)]
pub(crate) enum ChoiceIndex {
    AfterMarker,
    PrimaryLabel,
}

impl Module {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn parse(name: &str, bytes: Vec<u8>) -> Result<Self> {
        Self::checked(name, bytes, ChoiceIndex::AfterMarker)
    }

    pub(crate) fn checked(name: &str, bytes: Vec<u8>, index: ChoiceIndex) -> Result<Self> {
        ensure!(
            bytes.len() <= 2 << 20,
            "{name}: module exceeds profile limit"
        );
        let code = profile::code(&bytes).with_context(|| format!("{name}: MES header"))?;
        let body = bytes.len() - code.len();
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(&bytes).into();
        let primary_end = 8 + 4 * u32::from_le_bytes(bytes[..4].try_into()?) as usize;
        let secondary: Vec<_> = bytes[primary_end..body].chunks_exact(4)
            .map(|v| u32::from_le_bytes(v.try_into().unwrap())).collect();
        let mut seen_secondary = vec![false; secondary.len()];
        let labels: Vec<u32> = bytes[8..primary_end]
            .chunks_exact(4)
            .map(|v| u32::from_le_bytes(v.try_into().unwrap()))
            .collect();
        let mut starts = Vec::new();
        let mut targets = Vec::new();
        let mut seen = vec![false; labels.len()];
        let mut cursor = code;
        while !cursor.is_empty() {
            let pc = code.len() - cursor.len();
            let op = cursor[0];
            ensure!(
                matches!(op, 0x00..=0x06 | 0x0a..=0x11 | 0x14..=0x1c | 0x32..=0x43),
                "{name}:{pc:#x}: unsupported MES opcode {op:#04x}"
            );
            let ins = instruction(code, pc, &mut cursor)
                .with_context(|| format!("{name}:{pc:#x}: decoding opcode {op:#04x}"))?;
            starts.push(pc as u32);
            match ins.op {
                0x14..=0x16 | 0x1b => targets.push((pc, ins.op, ins.integer)),
                0x1a => {
                    // A marker starts a block and always falls through, even when
                    // the table stores a different, same-numbered primary label.
                    let id = ins.integer as usize;
                    let Some(&offset) = secondary.get(id) else {
                        bail!(
                            "{name}:{pc:#x}: choice {} outside secondary table",
                            ins.integer
                        );
                    };
                    ensure!(!seen_secondary[id], "{name}:{pc:#x}: duplicate choice {id}");
                    let expected = match index {
                        ChoiceIndex::AfterMarker => {
                            ensure!(!cursor.is_empty(), "{name}:{pc:#x}: missing choice body");
                            (code.len() - cursor.len()) as u32
                        }
                        ChoiceIndex::PrimaryLabel => {
                            ensure!(
                                cursor.first() == Some(&0x19),
                                "{name}:{pc:#x}: expected label after choice {id}"
                            );
                            *labels.get(id).with_context(|| {
                                format!("{name}:{pc:#x}: no primary label for choice {id}")
                            })?
                        }
                    };
                    ensure!(
                        offset == expected,
                        "{name}:{pc:#x}: choice {id} points to {offset:#x}, expected {expected:#x}"
                    );
                    seen_secondary[id] = true;
                }
                0x19 => {
                    let id = ins.integer as usize;
                    ensure!(
                        labels.get(id) == Some(&(pc as u32)),
                        "{name}:{pc:#x}: label {} does not match header",
                        ins.integer
                    );
                    seen[id] = true;
                }
                _ => {}
            }
        }
        ensure!(
            seen.iter().chain(&seen_secondary).all(|&present| present),
            "{name}: missing label instruction"
        );
        for (pc, op, target) in targets {
            ensure!(
                target >= 0 && starts.binary_search(&(target as u32)).is_ok(),
                "{name}:{pc:#x}: opcode {op:#04x} targets {target:#x} outside instruction boundaries"
            );
        }
        Ok(Self {
            name: name.to_owned(),
            bytes,
            body,
            digest,
            starts,
            labels,
        })
    }

    pub(crate) fn code(&self) -> &[u8] {
        &self.bytes[self.body..]
    }

    pub(crate) fn label(&self, id: usize) -> Result<usize> {
        self.labels
            .get(id)
            .map(|&pc| pc as usize)
            .with_context(|| format!("{}: no label {id}", self.name))
    }

    pub(crate) fn fetch(&self, pc: usize) -> Result<(Instruction<'_>, usize)> {
        let index = u32::try_from(pc)
            .ok()
            .and_then(|p| self.starts.binary_search(&p).ok())
            .with_context(|| format!("{}:{pc:#x}: invalid instruction PC", self.name))?;
        let end = self
            .starts
            .get(index + 1)
            .map_or(self.code().len(), |&p| p as usize);
        let mut cursor = &self.code()[pc..end];
        let ins = instruction(self.code(), pc, &mut cursor)?;
        Ok((ins, end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(body: &[u8]) -> Vec<u8> {
        [vec![0; 8], body.to_vec()].concat()
    }

    #[test]
    #[ignore = "requires external unpacked Fuyukuru modules"]
    fn installed_indexed_modules() -> Result<()> {
        let mut scenarios = std::collections::BTreeSet::new();
        let mut library = None;
        for entry in std::fs::read_dir(std::env::var("FUYUKURU_SCRIPTS")?)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_ascii_uppercase();
            if name == "_SAMPLE.MES" || !(name.ends_with(".MES") || name.ends_with(".LIB")) {
                continue;
            }
            let module = Module::checked(
                &name,
                std::fs::read(entry.path())?,
                ChoiceIndex::PrimaryLabel,
            )?;
            if name.ends_with(".LIB") {
                assert_eq!(name, "LIBLARY.LIB");
                assert!(library.is_none());
                library = Some(machine::Library::load(module)?);
            } else {
                assert!(scenarios.insert(name));
            }
        }
        let library = library.context("missing LIBLARY.LIB")?;
        assert_eq!(library.registration_count(), 45);
        assert_eq!(scenarios.len() + 1, 58);
        Ok(())
    }

    fn indexed(primary: &[u32], secondary: &[u32], code: &[u8]) -> Vec<u8> {
        let mut bytes = (primary.len() as u32).to_le_bytes().to_vec();
        bytes.extend((secondary.len() as u32).to_le_bytes());
        for pc in primary.iter().chain(secondary) {
            bytes.extend(pc.to_le_bytes());
        }
        bytes.extend(code);
        bytes
    }

    #[test]
    fn secondary_indices_have_one_verified_layout_per_profile() {
        // Choice 0 refers to primary label 0 even though label 1 follows it.
        let code = [0x19, 0, 0, 0, 0, 0x1a, 0, 0, 0, 0, 0x19, 0, 0, 0, 1, 0];
        let fixture = |pc| indexed(&[0, 10], &[pc], &code);
        let primary = |b| Module::checked("test", b, ChoiceIndex::PrimaryLabel);
        assert!(primary(fixture(0)).is_ok());
        assert!(Module::parse("test", fixture(0)).is_err());
        assert!(Module::parse("test", fixture(10)).is_ok());
        assert!(primary(fixture(10)).is_err());
        let mut unknown = code;
        unknown[9] = 2;
        assert!(primary(indexed(&[0, 10], &[0], &unknown)).is_err());
        for bad in [1, 5, 11, 255, u32::MAX] {
            assert!(primary(fixture(bad)).is_err());
            assert!(Module::parse("test", fixture(bad)).is_err());
        }
        let no_label = [0x19, 0, 0, 0, 0, 0x1a, 0, 0, 0, 0, 0];
        assert!(primary(indexed(&[0], &[0], &no_label)).is_err());
        assert!(Module::parse("test", indexed(&[0], &[10], &no_label)).is_ok());
    }

    #[test]
    fn choice_indices_require_unique_markers_and_real_primary_labels() {
        let primary = |b| Module::checked("broken", b, ChoiceIndex::PrimaryLabel);
        let pair = [0x1a, 0, 0, 0, 0, 0x19, 0, 0, 0, 0];
        let mut two = [pair, pair].concat();
        two[19] = 1;
        // Both markers claim the same valid primary address.
        assert!(primary(indexed(&[5, 15], &[5], &two)).is_err());
        two[14] = 1;
        assert!(primary(indexed(&[5, 15], &[5, 15], &two)).is_ok());
        for (labels, choices) in [
            (&[5, 15][..], &[5][..]), // missing secondary for marker 1
            (&[5], &[5, 15]),         // no primary for marker 1
            (&[5, 15], &[5, 15, 0]),  // missing marker
            (&[5, 16], &[5, 16]),     // both tables point inside the label operand
        ] {
            let err = primary(indexed(labels, choices, &two)).unwrap_err();
            assert!(err.to_string().contains("broken"), "{err}");
        }
        for id in [2, u32::MAX] {
            two[11..15].copy_from_slice(&id.to_be_bytes());
            let data = indexed(&[5, 15], &[5, 15], &two);
            assert!(primary(data.clone()).is_err());
            assert!(Module::parse("test", data).is_err());
        }
    }

    #[test]
    fn a_choice_marker_falls_through_in_both_layouts() -> Result<()> {
        use machine::{Event, Library, Machine};
        let lib = Library::load(Module::parse("lib", script(&[0]))?)?;
        let code = [0x19, 0, 0, 0, 0, 0x1a, 0, 0, 0, 0, 0x19, 0, 0, 0, 1, 0];
        for (layout, pc) in [
            (ChoiceIndex::AfterMarker, 10),
            (ChoiceIndex::PrimaryLabel, 0),
        ] {
            let module = Module::checked("choice", indexed(&[0, 10], &[pc], &code), layout)?;
            let mut vm = Machine::new(0);
            assert_eq!(vm.run(&module, &lib, &mut 4)?, Event::End);
            assert_eq!((vm.label, vm.pc), (Some(1), 15));
            vm.prepare_choices()?;
        }
        Ok(())
    }

    #[test]
    fn after_marker_requires_a_following_instruction() {
        let bytes = indexed(&[], &[5], &[0x1a, 0, 0, 0, 0]);
        let err = Module::parse("trailing", bytes).unwrap_err();
        assert!(err.to_string().contains("trailing:0x0"), "{err}");
    }

    #[test]
    fn multiplication_leaves_the_following_bitwise_or_as_an_instruction() {
        let module = Module::parse("expression", script(&[0x36, 0x3d, 0])).unwrap();
        assert_eq!(module.fetch(0).unwrap().1, 1);
        assert_eq!(module.fetch(1).unwrap().0.op, 0x3d);
    }

    #[test]
    fn loaded_addresses_are_code_relative_and_branches_cannot_enter_operands() {
        let mut bytes = vec![1, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0];
        bytes.extend_from_slice(&[0x15, 0, 0, 0, 5, 0x19, 0, 0, 0, 0, 0]);
        let module = Module::parse("fixture", bytes.clone()).unwrap();
        assert_eq!(module.label(0).unwrap(), 5);
        assert_eq!(module.fetch(5).unwrap().1, 10);
        assert!(module.fetch(6).is_err());
        bytes[16] = 4;
        assert!(
            Module::parse("fixture", bytes)
                .unwrap_err()
                .to_string()
                .contains("boundaries")
        );
    }

    #[test]
    fn damaged_operands_and_unknown_instructions_report_module_and_pc() {
        for code in [&[0, 0x32, 1][..], &[0, 0x33, b'a'], &[0, 0xff]] {
            let error = format!("{:#}", Module::parse("broken", script(code)).unwrap_err());
            assert!(error.contains("broken:0x1"), "{error}");
        }
        assert!(Module::parse("bad table", vec![255; 12]).is_err());
    }

    #[test]
    #[ignore = "requires the external Kimaten script catalog"]
    fn installed_original_layout_checks_the_whole_catalog() -> Result<()> {
        let mut checked = 0;
        for entry in std::fs::read_dir(std::env::var("KIMATEN_SCENE_SCRIPTS")?)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_ascii_uppercase();
            if name.ends_with(".MES") || name.ends_with(".LIB") {
                Module::parse(&name, std::fs::read(entry.path())?)?;
                checked += 1;
            }
        }
        assert_eq!(checked, 67);
        Ok(())
    }

    #[test]
    fn installed_story_and_library_validate_when_available() {
        let Some(dir) = std::env::var_os("KIMATEN_SCENE_SCRIPTS") else {
            return;
        };
        for (name, expected) in [("01.MES", 492), ("01_02.MES", 761), ("LIBLARY.LIB", 0)] {
            let data = std::fs::read(std::path::Path::new(&dir).join(name)).unwrap();
            let module = Module::parse(name, data).unwrap();
            assert_eq!(module.labels.len(), expected);
            if name == "01.MES" {
                assert_eq!(module.label(142).unwrap(), 0xa2ee);
                assert_eq!(module.fetch(0xa3c8).unwrap().0.op, 0x18);
            }
        }
    }
}
