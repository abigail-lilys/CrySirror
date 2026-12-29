//! Authored AI5 instructions, with no external game files.
mod common;
use common::Setup;
use crysirror_ai5win::profile::Game;
use crysirror_system35::{Stop, io::vk};

#[test]
fn byte_entry_branches_and_original_save_layout() {
    let start = vec![
        4, 0, 0xff, 0xff, // entry byte offset
        0x0a, 0x30, 0x31, 3, 2, 0x32, 3, // two packed flags
        0x0c, 0x41, 0x36, 0x32, 0x22, 3, // A = 6 * 2
        0x0f, 0x41, 0x3c, 0x27, 3, 1, 0x04, 0x1e, 6, b'B', b'.', b'M', b'E', b'S', 6, 0,
        0x05, // invalid if the transfer falls through
    ];
    let second = vec![2, 0, 0x16, 4, 0x21, 0x31, 3, 2, 0x36, 3, 0];
    let mut h = Setup::new(Game::Doukyuusei2)
        .file("DATA/START.MES", start)
        .file("DATA/B.MES", second)
        .run_with_program("nanpa2.exe");
    h.steps(2);
    assert!(h.saves.borrow().is_empty());
    h.press(vk::RETURN);
    let save = h.save("FLAG6");
    assert_eq!(save.len(), 3072);
    assert_eq!(&save[..6], b"B.MES\0");
    assert_eq!(save[32], 0x21);
    assert_eq!(save[0x422], 12);
    assert_eq!(h.end, Some(Stop::Quit));
}

#[test]
fn malformed_script_stops_at_the_failing_byte() {
    for code in [
        vec![2, 0, 0x0c, 65, 0x20],
        vec![2, 0, 0x0f, 49, 3, 1],
        vec![2, 0, 4, 0xff],
    ] {
        let mut h = Setup::new(Game::Doukyuusei2)
            .file("DATA/START.MES", code)
            .run_with_program("nanpa2.exe");
        h.steps(2);
        assert!(matches!(h.end,Some(Stop::Fault(msg)) if msg.contains("START.MES:")));
    }
}

#[test]
fn native_load_restores_variables_and_transfers_to_saved_script() {
    let mut save = vec![0; 3072];
    save[..7].copy_from_slice(b"NEW.MES");
    save[0x422] = 19;
    let mut h = Setup::new(Game::Doukyuusei2)
        .file("DATA/START.MES", vec![2, 0, 4, 0x21, 48, 3, 2, 49, 3, 5])
        .file("FLAG1", save)
        .file("DATA/NEW.MES", vec![2, 0, 4, 0x21, 49, 3, 2, 50, 3, 0])
        .run_with_program("nanpa2.exe");
    h.steps(3);
    assert_eq!(h.end, Some(Stop::Quit));
    let after = h.save("FLAG2");
    assert_eq!(&after[..8], b"NEW.MES\0");
    assert_eq!(after[0x422], 19);
}

fn data_script(bank: u8, more: &[u8]) -> Vec<u8> {
    let mut start = vec![
        2,
        0,
        13,
        64,
        55,
        3,
        48 + bank,
        3,
        4,
        28,
        6,
        b'A',
        b'.',
        b'D',
        b'A',
        b'T',
        6,
        2,
        48,
        3,
    ];
    start.extend_from_slice(more);
    start
}

#[test]
fn field_motion_fires_a_trigger_once_and_honors_blocked_tiles() {
    // A 4 x 3 field. A one-cell actor walks right twice. The second cell
    // blocks movement. The first one is an event with ID 7.
    let mut data = vec![0; 540];
    for (at, n) in [
        (0, 512u16),
        (14, 4),
        (16, 3),
        (40, 190),
        (42, 208),
        (44, 220),
        (46, 64),
        (48, 160),
        (65, 0),
        (67, 1),
        (160, 1),
        (162, 1),
        (164, 1),
        (166, 1),
        (168, 7),
        (170, 65535),
        (190, 232),
        (220, 224),
        (232, 1),
        (234, 1),
        (512, 4),
        (514, 3),
        (528, 0x8000),
    ] {
        data[at..at + 2].copy_from_slice(&n.to_le_bytes());
    }
    data[64] = 3;
    data[80] = 255;
    data[224] = 0x42;
    data[225] = 255;
    let start = data_script(
        1,
        &[
            4, 38, 48, 3, 4, 38, 50, 3, 4, 38, 51, 3, 4, 38, 53, 3, 4, 38, 60, 3, 12, 65, 83,
            3, // A = first event
            4, 38, 60, 3, 12, 66, 83, 3, // B = second event
            4, 38, 56, 3, 2, 48, 3, // S = raw area ID
            4, 33, 49, 3, 2, 48, 3, 0,
        ],
    );
    let mut h = Setup::new(Game::Doukyuusei2)
        .file("DATA/START.MES", start)
        .file("DATA/A.DAT", data)
        .run_with_program("nanpa2.exe");
    h.steps(5);
    assert_eq!(h.end, Some(Stop::Quit));
    let saved = h.save("FLAG0");
    assert_eq!(&saved[0x422..0x426], &[57, 0, 255, 255]);
    assert_eq!(&saved[0x446..0x448], &[7, 0]);
}

#[test]
fn animation_playback_waits_for_the_scripted_delay() {
    // One track, one copy and two idle ticks followed by a stop.
    let mut data = vec![
        21, 0, 1, 3, 0, 8, 9, 0, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 1, 0,
    ];
    data.resize(23 + 528, 0);
    data[27] = 8;
    data[29] = 1;
    let start = data_script(
        2,
        &[
            25, 48, 3, 26, 48, 3, 2, 48, 3, 2, 48, 3, 26, 52, 3, 2, 48, 3, 0,
        ],
    );
    let mut h = Setup::new(Game::Doukyuusei2)
        .file("DATA/START.MES", start)
        .file("DATA/A.DAT", data)
        .run_with_program("nanpa2.exe");
    h.steps(2);
    assert_eq!(h.end, None);
    h.steps(10);
    assert_eq!(h.end, Some(Stop::Quit));
}
