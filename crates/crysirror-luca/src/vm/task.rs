// SPDX-License-Identifier: MPL-2.0
//! Win32 LB_EN named TASK layouts. The index in _TASK is local to the
//! archive. Resolve by name, then consume only the fields of that handler.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Gm,
    GmMeeting,
    BattleRanking,
    BtRankWin,
    MgGsT,
    MgGsN,
    MgGs1,
    MgGs2,
    MgGsE,
    MgGsTK,
    MgHz,
    Lb,
    LbFloor,
    LbOver,
    LbStart,
    LbHeal,
    LbMap,
    ExInfo,
    VcName,
    Tnr,
    Episode,
    Heart,
    Noise0518,
    Noise2513,
    TuAn,
    MojiKm,
    MojiKm9510,
    MojiKm03,
    MojiSs,
    MojiSsFilm,
    MojiBlack,
    MojiBlack2,
    MojiYk,
    World,
    Hamon,
    Sea,
    Gas,
    Rotation,
    Elevator,
    Kama,
    Laser,
    Sword,
    Statue,
    Explosion,
    M134,
    Tokikaze,
    CloseCombat,
    Carnival,
    Hato,
    Final,
    Seen4003,
    Saya,
    Ed00,
    Ed01,
    Ed02,
    Ed04,
    Ed05,
}
#[derive(Debug)]
pub(crate) struct Call {
    pub kind: Kind,
    pub mode: i32,
    pub args: Vec<i32>,
    pub labels: Vec<String>,
}
fn words(data: &[u8]) -> Vec<i32> {
    data.as_chunks::<2>()
        .0
        .iter()
        .map(|&b| i32::from(i16::from_le_bytes(b)))
        .collect()
}
impl Call {
    pub(super) fn parse(name: &str, bytes: &[u8]) -> Result<Self> {
        use Kind::*;
        let mut data = bytes;
        let mut mode = if data.is_empty() {
            0
        } else {
            word(&mut data)? as i16 as i32
        };
        let mut args = words(data);
        let mut labels = vec![];
        let n = bytes.len();
        let kind = match (name, mode, n) {
            ("Gm", _, 2..) | ("BattleRanking", _, _) => {
                let rank = name == "BattleRanking";
                let count = if rank {
                    data = bytes;
                    mode = 0;
                    3
                } else {
                    match mode {
                        -2..=2 | 15 | 21 | 30 | 32 | 220 | 300..=319 | 998 => 0,
                        10 => 2,
                        20 | 205 | 230 => 1,
                        200..=204 | 210 | 400 => 3,
                        _ => bail!("unknown Gm selector {mode}"),
                    }
                };
                args.clear();
                for _ in 0..count {
                    let length = data
                        .iter()
                        .position(|&b| b == 0)
                        .context("unterminated task expression")?;
                    let s = std::str::from_utf8(&data[..length])?.to_owned();
                    data = &data[length + 1..];
                    ensure!(!s.is_empty(), "empty {name} expression");
                    labels.push(s);
                }
                ensure!(data.is_empty(), "trailing {name} expressions");
                if rank { BattleRanking } else { Gm }
            }
            ("GmMeeting", 0..=3, 4) if (0..=6).contains(&args[0]) => GmMeeting,
            ("BtRankWin", -1..=4, 2) => BtRankWin,
            ("MgGsT", 0, 0) | ("MgGsT", -1 | 1 | 3 | 7 | 11, 2) => MgGsT,
            ("MgGsN", 0 | 1 | 3, 6)
                if (1..=3).contains(&args[0]) && matches!(args[1], 0 | 6370..=6387) =>
            {
                MgGsN
            }
            ("MgGs1", 0, 8) => MgGs1,
            ("MgGs1", 1, 10) if matches!(args[3], 0 | 6370..=6387) => MgGs1,
            ("MgGs2", 2, 28) | ("MgGs2", 3, 26) => {
                let header = if mode == 2 { 6 } else { 4 };
                args = words(&data[..header]);
                ensure!(
                    mode != 2 || matches!(args[2], 0 | 6370..=6387),
                    "invalid shooting destination"
                );
                args.extend(data[header..].iter().copied().map(i32::from));
                MgGs2
            }
            ("MgGsE", 0 | 1, 2) => MgGsE,
            ("MgGsTK", _, 0) => MgGsTK,
            ("MgHZ", _, 0) => MgHz,
            ("Lb", _, 0) => Lb,
            ("LbFloorIO", 0 | 1, 6) if args.iter().all(|v| (0..=16).contains(v)) => LbFloor,
            ("LbGameOver", _, _) if n >= 4 && n.is_multiple_of(2) && bytes.ends_with(&[0, 0]) => {
                let codes: Vec<u16> = words(&bytes[..n - 2])
                    .into_iter()
                    .map(|v| v as u16)
                    .collect();
                labels = String::from_utf16(&codes)?
                    .lines()
                    .map(String::from)
                    .collect();
                ensure!(
                    labels.len() == 2 && labels.iter().all(|s| !s.is_empty() && !s.contains('\0')),
                    "invalid replay choices"
                );
                args.clear();
                mode = 0;
                LbOver
            }
            ("LbGameStart", _, 0) => LbStart,
            ("LbKaifuku", _, 0) => LbHeal,
            ("LbEventMap", 0, 0) | ("LbEventMap", 1, 2) => LbMap,
            ("ExInfo", _, 0) => ExInfo,
            ("VcName", -1..=7, 2) => VcName,
            ("Tnr", -1 | 0, 2) => Tnr,
            ("Tnr", 1..=46, 6) if args[0] > 0 => {
                args[1] = args[1] as u16 as i32;
                Tnr
            }
            ("EpisodeIn", 0..=5, 4) if args[0] > 0 => Episode,
            ("Heart", 0, 0) => {
                mode = -1;
                Heart
            }
            ("Heart", 0 | 1 | 3, 4) if args[0] > 0 => Heart,
            ("Noise0518", 0 | 1, 2) => Noise0518,
            ("Noise2513", _, 0) => Noise2513,
            ("TuAn", _, 0) => TuAn,
            ("MojiKm", 1.., 4 | 5) if matches!(data, [0, 4] | [16..=34, 4, 0 | 2 | 4]) => {
                args = data.iter().copied().map(i32::from).collect();
                MojiKm
            }
            ("MojiKm9510", 0 | 2, 4) if (1..=9).contains(&args[0]) => MojiKm9510,
            ("MojiKm9510_03", 0..=3, 2) => MojiKm03,
            ("MojiSs", 0 | 1, 8) if args.iter().all(|v| *v >= 0) => MojiSs,
            ("MojiSsFilm", 0..=3, 2) => MojiSsFilm,
            ("MojiSsKuro", _, 0) => MojiBlack,
            ("MojiSsKuro2", _, 0) => MojiBlack2,
            ("MojiYk", _, 0) => MojiYk,
            ("WorldAnihilation", -1..=9, 2) => World,
            ("Hamon", 0..=4, 2) => Hamon,
            ("Sea", _, 0) => Sea,
            ("Gas", 0, 0) => {
                mode = -1;
                Gas
            }
            ("Gas", 0, 6 | 8) => {
                args = data[..4].iter().copied().map(i32::from).collect();
                args.push(if n == 8 { data[4] as i32 } else { 0 });
                Gas
            }
            ("Gas", 1 | 2, 2) => Gas,
            ("RotationRoom", 0..=2 | 4 | 10 | 20 | 21 | 23 | 25 | 26 | 28, 2) => Rotation,
            ("ElevatorLoop", 0 | 1, 2) => Elevator,
            ("Kama", _, 0) => Kama,
            ("Laser", 0 | 10 | 20, 2) => Laser,
            ("Sword", 0 | 10 | 20, 2) => Sword,
            ("Sekizou", -1 | 0 | 10 | 20 | 23 | 30, 2) => Statue,
            ("Bakuha", _, 0) => Explosion,
            ("M134", -1 | 0, 2) | ("M134", 0, 4) => M134,
            ("TokikazeSentou", 10 | 20 | 30 | 110, 2)
            | ("TokikazeSentou", 40, 6)
            | ("TokikazeSentou", 50 | 70, 4)
            | ("TokikazeSentou", 80, 10) => Tokikaze,
            ("TokikazeKinsetu", 0 | 10 | 20 | 30, 2) => CloseCombat,
            ("MuscleCarnival", -1 | 0, 2) => Carnival,
            ("Hato", 0 | 1, 2) => Hato,
            ("FinalKinniku", 0 | 1, 2) => Final,
            ("Seen4003", _, 0) => Seen4003,
            ("SayaLtB", _, 0) => Saya,
            ("ED00", 9501 | 9504, 2) => Ed00,
            ("ED01", 3 | 5, 2) => Ed01,
            ("ED02", 1 | 2 | 4, 2) => Ed02,
            ("ED04", 11 | 20, 2) => Ed04,
            ("ED05", _, 0) => Ed05,
            _ => bail!("unsupported {name} selector {mode}, {n} bytes"),
        };
        Ok(Self {
            kind,
            mode,
            args,
            labels,
        })
    }
    pub(super) fn evaluate(
        &mut self,
        vm: &Scenario,
        query: &mut dyn FnMut(u16) -> Result<i32>,
    ) -> Result<()> {
        let count = match self.kind {
            Kind::Gm => match self.mode {
                10 | 20 | 205 | 230 => 1,
                200 | 201 => 2,
                400 => 3,
                _ => 0,
            },
            Kind::BattleRanking => 3,
            _ => return Ok(()),
        };
        for expr in self.labels.drain(..).take(count) {
            let mut encoded = Vec::new();
            crate::profile::put_string(&mut encoded, &expr)?;
            let value = expression::read(&mut encoded.as_slice(), &vm.strings, &mut |id| {
                vm.numbers.read_number(id, query)
            })?;
            self.args.push(value);
        }
        Ok(())
    }
}

impl Scenario {
    pub(crate) fn task_write(&mut self, event: &Event, values: &[(u16, i32)]) -> Result<()> {
        ensure!(
            self.owns(event) && matches!(event.task, Some(LbTask::Scene(_))),
            "stale LB task"
        );
        for &(id, value) in values {
            self.numbers.assign(&mut self.system, id, value)?;
        }
        Ok(())
    }
}

// 0x5D6A00 inverts a row-major list into a sparse 20 by 20 grid.
// Each occupied coordinate owns one byte at 6076 + the dense index.
pub(crate) fn room(x: i32, y: i32) -> Option<u16> {
    const ROWS: [u32; 20] = [
        0xefff8, 0xfffc8, 0xfffc8, 0xffff8, 0xfff48, 0xfffc8, 0xfffe8, 0xfff68, 0xffff8, 0xfffe0,
        0xfffe8, 0xfffc8, 0xffdf8, 0xfffc8, 0xf8f48, 0xffc48, 0xffff8, 0x80000, 0x80000, 0x80000,
    ];
    if !(0..20).contains(&x) {
        return None;
    }
    let row = *ROWS.get(y as usize)?;
    let bit = 1u32 << x;
    if row & bit == 0 {
        return None;
    }
    Some(
        (ROWS[..y as usize]
            .iter()
            .map(|v| v.count_ones())
            .sum::<u32>()
            + (row & (bit - 1)).count_ones()) as u16,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_room_indices_are_dense_in_native_order() {
        let cells = (0..20)
            .flat_map(|y| (0..20).filter_map(move |x| room(x, y)))
            .collect::<Vec<_>>();
        assert_eq!(cells, (0..260).collect::<Vec<_>>());
        assert_eq!(room(3, 0), Some(0));
        assert_eq!(room(19, 19), Some(259));
        for (x, y) in [(0, 0), (20, 0), (-1, 0), (3, -1), (3, 20)] {
            assert_eq!(room(x, y), None);
        }
    }

    #[test]
    fn rejects_partial_and_unknown_task_records() {
        for (name, blob) in [
            ("Gm", &[][..]),
            ("Gm", &[231, 3]),
            ("Gm", b"\x14\x00#1"),
            ("Gm", b"\x14\x00#1\x00A"),
            ("LbGameOver", &[0, 0, 0, 0]),
            ("MgGs1", &[1, 0, 0, 0, 0, 0, 1, 0, 1, 0]),
            ("MgGs2", &[2, 0]),
            ("NotInTable", &[]),
        ] {
            assert!(Call::parse(name, blob).is_err(), "{name}: {blob:?}");
        }
        let mut data = [0u8; 28];
        data[0] = 2;
        data[6..8].copy_from_slice(&6388u16.to_le_bytes());
        assert!(Call::parse("MgGs2", &data).is_err());
        data[6..8].copy_from_slice(&6387u16.to_le_bytes());
        let call = Call::parse("MgGs2", &data).unwrap();
        assert_eq!(call.args.len(), 23);
    }
}
