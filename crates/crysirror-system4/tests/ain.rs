use crysirror_system4::ain::{decode, Program};
use std::io::Write;
fn word(out: &mut Vec<u8>, n: u32) {
    out.extend(n.to_le_bytes());
}
fn minimal() -> Vec<u8> {
    let mut b = b"VERS".to_vec();
    word(&mut b, 5);
    b.extend(b"CODE");
    word(&mut b, 2);
    b.extend([0x2f, 0]);
    b.extend(b"FUNC");
    word(&mut b, 1);
    word(&mut b, 0);
    b.extend(b"main\0");
    for n in [0, 0, u32::MAX, 0, 0, 0] {
        word(&mut b, n);
    }
    b.extend(b"MAIN");
    word(&mut b, 0);
    b
}
#[test]
fn program_preserves_native_strings_addresses_and_envelope_profiles() {
    let plain = minimal();
    let p = Program::parse(&plain).unwrap();
    assert_eq!(p.version, 5);
    assert_eq!(p.functions[0].name, b"main");
    assert_eq!(p.code, [0x2f, 0]);
    assert_eq!(p.validate_code_layout().unwrap(), 1);
    assert_eq!(crysirror_system4::opcodes::layout(0x62), Some(("EOF", 1)));
    assert_eq!(crysirror_system4::opcodes::layout(0x59), Some(("MSG", 1)));
    assert_eq!(p.functions[0].return_structure, -1);
    assert!(!p.scenario_label_section);
    let mut with_empty_labels = plain.clone();
    with_empty_labels.extend(b"SLBL\0\0\0\0");
    let labelled = Program::parse(&with_empty_labels).unwrap();
    assert!(labelled.scenario_label_section && labelled.labels.is_empty());
    let mut encrypted = plain.clone();
    crysirror_resource::legacy_stream::mt19937_1998_xor(&mut encrypted, 0x5d3e3);
    assert_eq!(decode(&encrypted).unwrap(), plain);
    assert_eq!(Program::parse(&encrypted).unwrap().functions[0].address, 0);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&plain).unwrap();
    let body = z.finish().unwrap();
    let mut ai2 = b"AI2\0\0\0\0\0".to_vec();
    word(&mut ai2, plain.len() as u32);
    word(&mut ai2, body.len() as u32);
    ai2.extend(body);
    assert_eq!(Program::parse(&ai2).unwrap().main, 0);
    ai2.push(0);
    assert!(Program::parse(&ai2).is_err());
}
#[test]
fn truncated_duplicate_unknown_and_excessive_sections_fail() {
    let b = minimal();
    for end in 0..b.len() {
        assert!(Program::parse(&b[..end]).is_err(), "prefix {end}");
    }
    let mut duplicate = b.clone();
    duplicate.extend(b"MAIN\0\0\0\0");
    assert!(Program::parse(&duplicate)
        .unwrap_err()
        .to_string()
        .contains("duplicate"));
    let mut unknown = b.clone();
    unknown.extend(b"NOPE");
    assert!(Program::parse(&unknown)
        .unwrap_err()
        .to_string()
        .contains("unsupported AIN section"));
    let mut huge = b"VERS\x05\0\0\0FUNC".to_vec();
    word(&mut huge, u32::MAX);
    assert!(Program::parse(&huge).is_err());
}
/// One function with a parameter, one global, one message and a string.
fn versioned(version: u32) -> Vec<u8> {
    let mut b = b"VERS".to_vec();
    word(&mut b, version);
    b.extend(b"CODE");
    word(&mut b, 2);
    b.extend([0x2f, 0]);
    b.extend(b"FUNC");
    word(&mut b, 1);
    word(&mut b, 0);
    b.extend(b"main\0");
    if (2..7).contains(&version) {
        word(&mut b, 1);
    }
    for n in [10, u32::MAX, 2, 2] {
        word(&mut b, n);
    }
    if version > 1 {
        word(&mut b, 77);
    }
    for (name, kind) in [(&b"a\0"[..], 10), (b"s\0", 12)] {
        b.extend(name);
        for n in [kind, u32::MAX, 0] {
            word(&mut b, n);
        }
        if version >= 8 {
            word(&mut b, 1);
            if kind == 12 {
                b.extend(b"text\0");
            } else {
                word(&mut b, 9);
            }
        }
    }
    b.extend(b"GLOB");
    word(&mut b, 1);
    b.extend(b"g\0");
    for n in [10, u32::MAX, 0] {
        word(&mut b, n);
    }
    if version >= 5 {
        word(&mut b, 3);
    }
    b.extend(b"MAIN");
    word(&mut b, 0);
    if version >= 6 {
        b.extend(b"MSG1");
        word(&mut b, 1);
        word(&mut b, 0);
        word(&mut b, 3);
        b.extend(b"abc".iter().enumerate().map(|(i, c)| c.wrapping_add(i as u8).wrapping_add(0x60)));
    } else {
        b.extend(b"MSG0");
        word(&mut b, 1);
        b.extend(b"abc\0");
    }
    b
}
#[test]
fn programs_of_versions_0_to_10_are_read() {
    for version in 0..=10 {
        let p = Program::parse(&versioned(version)).unwrap();
        assert_eq!(p.version, version);
        assert_eq!(p.functions[0].variables.len(), 2);
        assert_eq!(p.functions[0].variables[1].kind, 12);
        assert_eq!(p.functions[0].is_label, (2..7).contains(&version));
        assert_eq!(p.functions[0].crc, if version > 1 { 77 } else { 0 });
        assert_eq!(p.globals[0].group, (version >= 5).then_some(3));
        assert_eq!(p.messages, [b"abc".to_vec()]);
        assert_eq!(p.keeps_receiver, version >= 6);
    }
    assert!(Program::parse(&versioned(11)).is_err());
}
#[test]
#[ignore = "reads owner-installed AIN at runtime; no game files committed"]
fn owner_rance7_program() {
    let bytes = std::fs::read(std::env::var("CRYSIRROR_TEST_AIN").unwrap()).unwrap();
    let p = Program::parse(&bytes).unwrap();
    println!("version={} code={} functions={} globals={} structures={} strings={} messages={} libraries={} main={} main_name={}",p.version,p.code.len(),p.functions.len(),p.globals.len(),p.structures.len(),p.strings.len(),p.messages.len(),p.libraries.len(),p.main,String::from_utf8_lossy(&p.functions[p.main as usize].name));
    let count = p.validate_code_layout().unwrap();
    println!(
        "instructions={count} main_pc={:#x}",
        p.functions[p.main as usize].address
    );
    let mut pc = p.functions[p.main as usize].address;
    for _ in 0..12 {
        let i = p.instruction(pc).unwrap();
        println!("{:#x} {} {:?}", i.pc, i.name, i.arguments);
        pc = i.next;
    }
    assert_eq!(p.version, 5);
    assert!(!p.messages.is_empty());
}
#[test]
fn the_texts_tell_the_encoding_and_later_versions_are_named() {
    use crysirror_system4::code_page::CodePage;
    let with = |text: &[u8]| {
        let mut b = minimal();
        b.extend(b"MSG0");
        word(&mut b, 1);
        b.extend(text);
        b.push(0);
        Program::parse(&b).unwrap().code_page
    };
    assert_eq!(with(&encoding_rs::SHIFT_JIS.encode("戦国ランスは攻撃した。").0), CodePage::ShiftJis);
    assert_eq!(with(&encoding_rs::GBK.encode("战国兰斯发动了攻击。").0), CodePage::Gbk);
    let mut later = b"VERS".to_vec();
    word(&mut later, 14);
    assert!(Program::parse(&later).unwrap_err().to_string().contains("AIN version 14"));
}
