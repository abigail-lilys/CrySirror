// SPDX-License-Identifier: MPL-2.0
//! Win32 0x515190 case 5B. Selection records and probability columns
//! belong to the installed release. No executable code is loaded or called.
use super::*;
mod round;
mod titles;
use crysirror_core::service::AssetReader;
use crysirror_resource::read_exact_at;

#[derive(Default)]
pub(super) struct Battle {
    source: Option<Arc<dyn AssetReader>>,
    tables: Option<Tables>,
    equipment: Vec<([u8; 3], [String; 2])>,
    descriptions: Vec<[String; 2]>,
    rng: Option<Box<random::Random>>,
}

impl Scenario {
    // Win32 0x57B290 / 0x57B3B0. The miniature and full standing
    // character have separate expression maps and fallback tables.
    pub(crate) fn battle_pose(
        &self,
        side: u16,
        small: bool,
        pose: usize,
        cx: &DecodeContext,
    ) -> Result<u32> {
        let t;
        let tables = match &self.battle.tables {
            Some(t) => t,
            None => {
                t = Tables::read(
                    self.battle
                        .source
                        .as_deref()
                        .context("missing LITBUS_WIN32 battle poses")?,
                    cx,
                )?;
                &t
            }
        };
        let at = |base: usize, i: usize| -> Result<u32> {
            tables
                .poses
                .get((base - 0x7a5ac8) / 4 + i)
                .copied()
                .context("invalid battle pose index")
        };
        let var = |id| self.assigned(id).unwrap_or(0) as usize;
        let actor = var(6168 + side);
        let mood = var(6174 + side);
        ensure!(actor <= 13 && mood <= 6, "invalid battle character or mood");
        let pose = if pose != 6 {
            pose
        } else {
            at(0x7a5cb0, mood)? as usize
        };
        ensure!(pose < 6, "invalid native battle pose");
        if actor == 13 {
            ensure!(var(6042) < 2, "invalid costume");
            return at(if small { 0x7a5b00 } else { 0x7a5ccc }, var(6042));
        }
        let mut id = at(if small { 0x7a5b78 } else { 0x7a5da0 }, actor * 6 + pose)?;
        if id == 0 {
            id = at(
                if small { 0x7a5b10 } else { 0x7a5d38 },
                actor * 2 + usize::from(mood >= 5),
            )?;
        }
        if actor == 8 {
            let variant = *[0, 3, 1, 2]
                .get(var(6037))
                .context("invalid battle costume")?;
            if !small {
                return at(0x7a5cd8, variant * 6 + pose);
            }
            id = id
                .checked_add(variant as u32)
                .context("invalid battle pose")?;
        } else if small && actor == 12 {
            id = id
                .checked_add(var(6049) as u32)
                .context("invalid battle variant")?;
        } else if !small && actor == 5 && var(1003) != 0 {
            id = [10786, 10794, 10810, 10826, 10822, 10798][pose];
        }
        Ok(id)
    }
    // 0x572390 advances the stat and HP counters while the original
    // event still owns the PC. Reject callbacks from a retired battle.
    pub(crate) fn battle_counter(&mut self, event: &Event, id: u16, value: i32) -> Result<()> {
        ensure!(
            self.owns(event)
                && matches!(
                    event.operation,
                    Operation::Native {
                        opcode: crate::profile::LB_BATTLE,
                        ..
                    }
                )
                && matches!(id, 8162 | 8163 | 8188 | 8189 | 8192..=8209),
            "invalid BATTLE counter"
        );
        self.numbers.assign(&mut self.system, id, value)
    }
    pub(crate) fn refresh_battle_bounds(&mut self, event: &Event, side: u16) -> Result<()> {
        ensure!(
            self.owns(event)
                && matches!(
                    event.operation,
                    Operation::Native {
                        opcode: crate::profile::LB_BATTLE,
                        ..
                    }
                ),
            "stale BATTLE refresh"
        );
        let mut writes = vec![];
        round::bounds(
            &|id| self.numbers.values.get(&id).copied().unwrap_or(0),
            side,
            &mut writes,
        )?;
        for (id, value) in writes {
            self.numbers.assign(&mut self.system, id, value)?;
        }
        Ok(())
    }
    pub(crate) fn battle_source(&mut self, source: Arc<dyn AssetReader>) {
        self.battle.source = Some(source);
    }
}

struct Tables {
    stats: Vec<u32>,
    poses: Vec<u32>,
    class: [u8; 14],
}

const START: u32 = 0x8926c0;
const END: u32 = 0x895850 + 7 * 52;

impl Tables {
    fn read(reader: &dyn AssetReader, cx: &DecodeContext) -> Result<Self> {
        cx.check_cancelled()?;
        let mut header = [0; 0x140];
        read_exact_at(reader, 0, &mut header)?;
        ensure!(
            reader.len()? == 5065216
                && header.starts_with(b"MZ")
                && header[60..64] == 0x128u32.to_le_bytes()
                && header[0x128..0x134] == *b"PE\0\0\x4c\x01\x07\0\x14\xe7\xb8\x5a",
            "unknown LITBUS_WIN32 battle table layout"
        );
        let mut bytes = vec![0; (END - START) as usize];
        read_exact_at(reader, 0x4916c0, &mut bytes)?;
        let stats = bytes
            .chunks_exact(4)
            .map(|v| u32::from_le_bytes(v.try_into().unwrap()))
            .collect();
        let mut kinds = [0; 14 * 4];
        read_exact_at(reader, 0x3683b0, &mut kinds)?;
        let mut class = [0; 14];
        for (out, v) in class.iter_mut().zip(kinds.chunks_exact(4)) {
            let n = u32::from_le_bytes(v.try_into()?);
            ensure!(n <= 1, "invalid battle class");
            *out = n as u8;
        }
        cx.check_cancelled()?;
        let mut data = [0u8; 0x420];
        read_exact_at(reader, 0x3a4ac8, &mut data)?;
        let poses = data
            .chunks_exact(4)
            .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
            .collect();
        Ok(Self {
            stats,
            class,
            poses,
        })
    }
    fn row(&self, va: u32, len: usize) -> Result<&[u32]> {
        let offset = ((va.checked_sub(START).context("battle table address")?) / 4) as usize;
        self.stats
            .get(offset..offset + len)
            .context("truncated battle table")
    }

    // 0x5174C0. The last two words are uniqueness scope and weight.
    fn accessory(
        &self,
        n: &numeric::Numbers,
        actor: u16,
        day: usize,
        rng: &mut random::Random,
    ) -> Result<i32> {
        let (start, count) = match actor {
            0 => (0x895850, 7),
            1 => (0x8956e0, 7),
            2 => (0x895508, 9),
            3 => (0x895368, 8),
            4 => (0x895190, 9),
            5 => (0x895058, 6),
            7 => (0x894db0, 13),
            8 => (0x894b08, 13),
            9 => (0x894728, 19),
            10 => (0x894620, 5),
            11 => (0x894348, 14),
            12 => (0x894210, 6),
            _ => return Ok(0),
        };
        let mut candidates = Vec::new();
        let mut total = 0u32;
        for i in 0..count {
            let r = self.row(start + i * 52, 13)?;
            ensure!(r[0] <= 255, "invalid accessory id");
            let taken = |who| {
                [6405, 6420, 6435].iter().any(|base| {
                    n.values.get(&(base + who)).copied().unwrap_or(0) as u8 == r[0] as u8
                })
            };
            if r[1 + day] == 0
                || if r[11] != 0 {
                    (0..15).any(taken)
                } else {
                    taken(actor)
                }
            {
                continue;
            }
            total = total.checked_add(r[12]).context("battle weight overflow")?;
            candidates.push((total, r[0]));
        }
        if total == 0 {
            return Ok(0);
        }
        let roll = rng.next() % total;
        Ok(candidates
            .into_iter()
            .find(|(limit, _)| roll < *limit)
            .context("battle accessory weight")?
            .1 as i32)
    }

    // 0x51AB40 and 0x51B250. Compare inclusively with a draw in
    // 0..=100 before checking the day column. Both shuffles use full range.
    fn deck(
        &self,
        n: &numeric::Numbers,
        actor: usize,
        opponent: usize,
        day: usize,
        rng: &mut random::Random,
    ) -> Result<Vec<i32>> {
        let a = *self.class.get(actor).context("invalid battle actor")?;
        let b = *self
            .class
            .get(opponent)
            .context("invalid battle opponent")?;
        let table = if a == 0 && b == 1 { 0x893ec0 } else { 0x894068 };
        let weights = self.row(table + 28 * actor as u32, 7)?;
        let flag = |id| n.values.get(&id).copied().unwrap_or(0) != 0;
        let mut deck = vec![];
        let draw = |id: u32, deck: &mut Vec<i32>, rng: &mut random::Random| -> Result<()> {
            let row = self.row(START + 48 * id, 12)?;
            let chance = if row[0] <= 6 {
                weights[row[0] as usize]
            } else {
                row[0]
            };
            ensure!(chance <= 100, "invalid battle probability");
            if rng.next() % 101 <= chance && row[day + 1] == 1 && (actor != 10 || row[11] != 0) {
                deck.push(id as i32);
            }
            Ok(())
        };
        for id in 0..97 {
            if (48..56).contains(&id) && !flag(979)
                || id == 81
                || (82..84).contains(&id) && b != 0
                || id == 84
            {
                continue;
            }
            draw(id, &mut deck, rng)?;
        }
        shuffle(&mut deck, rng);
        let limit = match actor {
            5 if flag(991) => {
                if flag(992) {
                    0
                } else {
                    2
                }
            }
            0..=5 => 10,
            _ => 15,
        };
        deck.truncate(limit);
        let extra = match actor {
            0 => 98..111,
            1 => 111..113,
            2 if b == 1 => 114..115,
            2 => 113..114,
            4 => 118..120,
            5 if flag(991) => 122..128,
            5 => 120..122,
            _ => 0..0,
        };
        for id in extra {
            draw(id, &mut deck, rng)?;
        }
        shuffle(&mut deck, rng);
        Ok(deck)
    }
}
fn shuffle(items: &mut [i32], rng: &mut random::Random) {
    for i in 0..items.len() {
        items.swap(i, rng.next() as usize % items.len());
    }
}

impl Battle {
    pub(super) fn route_position(
        &mut self,
        route: u16,
        step: usize,
        cx: &DecodeContext,
    ) -> Result<[i32; 2]> {
        let reader = self
            .source
            .as_deref()
            .context("LBFUNC needs LITBUS_WIN32.exe")?;
        if self.tables.is_none() {
            self.tables = Some(Tables::read(reader, cx)?);
        }
        ensure!(route < 2 && step <= 36, "invalid LBFUNC route");
        let mut position = [0; 2];
        for (out, base) in position.iter_mut().zip([0x39a234u64, 0x39a20c]) {
            let mut byte = [0; 1];
            read_exact_at(
                reader,
                base + step as u64 - 80 * u64::from(route),
                &mut byte,
            )?;
            *out = i32::from(byte[0]);
        }
        Ok(position)
    }
    // 0x56C8DE indexes paired UTF-16 names by the evaluated actor ID.
    pub(super) fn names(&mut self, actor: i32, cx: &DecodeContext) -> Result<[String; 2]> {
        let mut names = [String::new(), String::new()];
        if !(0..15).contains(&actor) {
            return Ok(names);
        }
        let reader = self
            .source
            .as_deref()
            .context("missing LITBUS_WIN32 actor names")?;
        if self.tables.is_none() {
            self.tables = Some(Tables::read(reader, cx)?);
        }
        let mut raw = [0; 8];
        read_exact_at(reader, 0x368770 + actor as u64 * 8, &mut raw)?;
        for (name, address) in names.iter_mut().zip(raw.chunks_exact(4)) {
            let va = u32::from_le_bytes(address.try_into()?);
            ensure!(
                (0x79ac48..=0x7a3010).contains(&va) && va % 2 == 0,
                "invalid battle name address"
            );
            let mut bytes = [0; 128];
            read_exact_at(reader, u64::from(va - 0x401000), &mut bytes)?;
            *name = strings::terminated(&mut bytes.as_slice())?;
        }
        Ok(names)
    }
    fn register(&mut self, selector: u16, mut data: &[u8]) -> Result<()> {
        let mut equipment = vec![];
        let mut descriptions = vec![];
        crate::profile::battle_rows(selector, &mut data, |fields, mut pair| {
            let names = [
                strings::terminated(&mut pair)?,
                strings::terminated(&mut pair)?,
            ];
            if let Some(fields) = fields {
                equipment.push((fields, names));
            } else {
                descriptions.push(names);
            }
            Ok(())
        })?;
        ensure!(data.is_empty(), "extra BTFUNC table bytes");
        if selector == 0 {
            self.equipment = equipment;
        } else {
            self.descriptions = descriptions;
        }
        Ok(())
    }

    pub(super) fn function(
        &mut self,
        game: &Harmonia,
        n: &mut numeric::Numbers,
        mut data: &[u8],
        query: &mut dyn FnMut(u16) -> Result<i32>,
        cx: &DecodeContext,
    ) -> Result<()> {
        let (dest, selector, args) = crate::profile::battle_function(data)?;
        data = args;
        if selector <= 1 {
            return self.register(selector, data);
        }
        if selector == 101 {
            self.ensure_table(game, 0, cx)?;
        }
        if matches!(selector, 100 | 102 | 300) && self.tables.is_none() {
            let reader = self
                .source
                .as_deref()
                .context("BTFUNC requires the installed LITBUS_WIN32.exe beside files/")?;
            self.tables = Some(Tables::read(reader, cx)?);
        }
        // As with RANDOM, use a repeatable seed until startup clock import.
        let rng = self
            .rng
            .get_or_insert_with(|| Box::new(random::Random::new(5489)));
        let value = |id| n.values.get(&id).copied().unwrap_or(0);
        let mut read = |data: &mut &[u8]| n.read_number(word(data)?, query);
        let mut writes = Vec::new();
        match selector {
            100 | 102 => {
                let day = value(6036) as usize;
                ensure!(day < 10, "invalid battle day {day}");
                let t = self.tables.as_ref().context("missing battle tables")?;
                if selector == 100 {
                    let actor = read(&mut data)? as u16;
                    writes.push((dest, t.accessory(n, actor, day, rng)?));
                } else {
                    let side = word(&mut data)?;
                    ensure!(side <= 1, "invalid battle side {side}");
                    let actor = read(&mut data)? as usize;
                    let opponent = read(&mut data)? as usize;
                    let deck = t.deck(n, actor, opponent, day, rng)?;
                    set_deck(&mut writes, side, deck);
                }
            }
            101 => {
                let index = usize::try_from(read(&mut data)?)?;
                let (fields, _) = self
                    .equipment
                    .get(index)
                    .context("invalid BTFUNC equipment")?;
                writes.extend([(6182, i32::from(fields[1])), (6183, i32::from(fields[2]))]);
            }
            104 | 105 => round::prepare(value, rng, &mut writes, selector == 105)?,
            // 0x51D5E0. The tie range uses side zero's maximum for both.
            106 => {
                let hp = [value(8188), value(8189)];
                let max = [value(8190), value(8191)];
                ensure!(
                    max.iter().all(|v| (1..=32767).contains(v)),
                    "invalid maximum battle HP {max:?}"
                );
                let lead = if (hp[0] - hp[1]).abs() < 5 * max[0] / 100 {
                    [0, 0]
                } else if hp[0] >= hp[1] {
                    [1, 2]
                } else {
                    [2, 1]
                };
                for side in 0..2u16 {
                    let j = side as usize;
                    let recent: i32 = (0..4).map(|i| value(8152 + side + i * 2)).sum();
                    let mood = if hp[j] == 0 {
                        6
                    } else {
                        match hp[j] * 100 / max[j] {
                            ..=15 => 5,
                            16..=35 => 4,
                            36..=55 => 3,
                            56..=75 => 2,
                            76..=99 => 1,
                            _ => 0,
                        }
                    };
                    writes.extend([
                        (6170 + side, lead[j]),
                        (6172 + side, i32::from(recent >= 30 * max[j] / 100)),
                        (6174 + side, mood),
                    ]);
                }
            }
            103 | 107 | 108 => {
                let side = value(6226) as u16;
                ensure!(side <= 1, "invalid active battle side {side}");
                let mut deck = if selector == 103 {
                    let delta = read(&mut data)?;
                    let count = value(6254 + side);
                    ensure!((0..=30).contains(&count), "invalid deck length");
                    (0..count as u16)
                        .map(|i| value(22122 + 30 * side + i))
                        .filter(|v| (98..=110).contains(v))
                        .map(|v| {
                            if v == 110 {
                                v
                            } else {
                                v.saturating_add(delta).min(109)
                            }
                        })
                        .collect()
                } else {
                    let mut list = vec![115, 115, 116, 116];
                    if selector == 108 {
                        list.extend([117, 117])
                    }
                    list
                };
                if selector != 103 {
                    shuffle(&mut deck, rng)
                }
                set_deck(&mut writes, side, deck);
            }
            200 => {
                let actors: Vec<_> = (0..13).filter(|i| value(6154 + i) != 0).collect();
                let id = if actors.is_empty() {
                    0
                } else {
                    actors[rng.next() as usize % actors.len()]
                };
                writes.push((dest, i32::from(id)));
            }
            201 => {
                let source = read(&mut data)?;
                let recipient = read(&mut data)?;
                let mode = read(&mut data)?;
                titles::award(
                    source,
                    recipient,
                    mode,
                    value,
                    |limit| rng.next() as usize % limit,
                    &mut writes,
                )?;
            }
            300 => {
                // 0x51587F directly indexes 0x7693B0 with the signed word,
                // without calling the variable reader. Restrict reads to
                // the class table and the three literal indices in SEEN8590.
                let index = word(&mut data)?;
                let tables = self.tables.as_ref().context("missing battle tables")?;
                let class = match index {
                    0..=13 => i32::from(tables.class[usize::from(index)]),
                    6168 | 6197 | 6199 => {
                        let mut bytes = [0; 4];
                        let reader = self.source.as_deref().context("missing battle source")?;
                        read_exact_at(reader, 0x3683b0 + 4 * u64::from(index), &mut bytes)?;
                        i32::from_le_bytes(bytes)
                    }
                    _ => bail!("invalid BTFUNC class index {index}"),
                };
                writes.push((dest, class));
            }
            _ => unreachable!(),
        }
        for (id, v) in writes {
            n.assign(&mut None, variable_id(i64::from(id))?, v)?;
        }
        Ok(())
    }
}
fn set_deck(writes: &mut Vec<(u16, i32)>, side: u16, deck: Vec<i32>) {
    writes.push((6254 + side, deck.len() as i32));
    writes.extend((22122 + side * 30..).zip(deck));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::MemoryAssetReader;

    #[test]
    #[ignore = "requires CRYSIRROR_TEST_LB_EN"]
    fn lb_en_installation_uses_literal_class_indices() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("CRYSIRROR_TEST_LB_EN")?);
        let cx = DecodeContext::new(crysirror_core::state::ClientId(1));
        let reader = |name: &str| -> Result<_> {
            Ok(Arc::new(MemoryAssetReader(
                std::fs::read(root.join(name))?.into(),
            )))
        };
        let cfg =
            serde_json::from_value(serde_json::json!({"dialect":"lb_en","entry":"SEEN8590"}))?;
        let game = Harmonia::direct(reader("files/SCRIPT.PAK")?, &cfg, &cx)?;
        let source = reader("LITBUS_WIN32.exe")?;
        let mut battle = Battle {
            source: Some(source.clone()),
            ..Default::default()
        };
        let mut n = numeric::Numbers::default();
        let strings = strings::Strings::load(&game, &cx)?;
        n.values.insert(8017, 2);
        n.values.insert(8032, 3);
        for mode in [2, 3] {
            let mut popup = Popup::parse(&[mode, 0, 0, 0, 0x71, 0x17])?;
            popup.resolve(&mut battle, &game, &n, &strings, &cx)?;
            assert!(popup.text.iter().all(|line| !line.is_empty()));
            assert_eq!(popup.reset, (mode == 3).then_some(0));
        }
        battle.ensure_table(&game, 0, &cx)?;
        assert_eq!(battle.equipment.len(), 142);
        assert_eq!(battle.descriptions.len(), 746);
        assert_eq!(battle.route_position(0, 1, &cx)?, [15, 3]);
        assert_eq!(battle.route_position(1, 1, &cx)?, [16, 4]);
        for index in [0u16, 13, 6168, 6197, 6199, 6200, u16::MAX] {
            let data = [22001u16, 300, index].map(u16::to_le_bytes).concat();
            let result = battle.function(&game, &mut n, &data, &mut |_| unreachable!(), &cx);
            if index >= 6200 {
                assert!(result.is_err());
                assert!(!n.values.contains_key(&22001));
            } else {
                result?;
                let off = 0x3683b0 + usize::from(index) * 4;
                let expected = i32::from_le_bytes(source.0[off..off + 4].try_into()?);
                assert_eq!(n.values.remove(&22001), Some(expected));
            }
        }
        Ok(())
    }
}

impl Battle {
    // 0x5164A0 case 5E reads the three held slots, then offers either
    // the incoming accessory or an explicit cancel label as row three.
    pub(super) fn accessory_options(
        &mut self,
        game: &Harmonia,
        dest: u16,
        slots: [u8; 3],
        extra: Option<u8>,
        cancel: Option<String>,
        cx: &DecodeContext,
    ) -> Result<Vec<u8>> {
        self.ensure_table(game, 0, cx)?;
        let mut out = dest.to_le_bytes().to_vec();
        for item in slots.into_iter().chain(extra.filter(|i| *i != 141)) {
            if matches!(item, 141 | 255) {
                crate::profile::put_string(&mut out, "")?;
                crate::profile::put_string(&mut out, "")?;
            } else {
                let (_, names) = self
                    .equipment
                    .get(item as usize)
                    .context("bad accessory index")?;
                for s in names {
                    crate::profile::put_string(&mut out, s)?;
                }
            }
        }
        if let Some(label) = cancel {
            crate::profile::put_string(&mut out, &label)?;
            crate::profile::put_string(&mut out, "Cancel")?;
        }
        Ok(out)
    }
    // Direct story entry can bypass initialization of one or both tables.
    fn ensure_table(&mut self, game: &Harmonia, kind: u16, cx: &DecodeContext) -> Result<()> {
        let missing = if kind == 0 {
            self.equipment.is_empty()
        } else {
            self.descriptions.is_empty()
        };
        if missing {
            let name = if kind == 0 { "SEEN8500" } else { "SEEN8501" };
            let id = game
                .scripts
                .resolve(name)
                .with_context(|| format!("missing {name}"))?;
            let bytes = game.chapter(id, cx)?;
            let record = game.record(&bytes, 0)?;
            let mut table = record.operands;
            ensure!(
                record.opcode == crate::profile::LB_BTFUNC
                    && word(&mut table)? == 0
                    && word(&mut table)? == kind,
                "invalid {name} table"
            );
            self.register(kind, table)?;
        }
        Ok(())
    }
}

// Win32 0x558E50. Script strings are UTF-16 pairs, but title and
// equipment references are variables indexing the registered battle rows.
#[derive(Debug)]
pub(crate) struct Popup {
    pub(crate) mode: u16,
    reference: u16,
    item: u16,
    suffix: [String; 2],
    pub(crate) tone: u16,
    pub(crate) text: [String; 2],
    pub(super) reset: Option<u16>,
}
impl Popup {
    pub(super) fn parse(mut data: &[u8]) -> Result<Self> {
        let mode = word(&mut data)?;
        let clear = mode == 5 && data.is_empty();
        let tone = if clear { 0 } else { word(&mut data)? };
        ensure!(tone <= 4 && mode <= 6, "unsupported Popup {mode}/{tone}");
        let reference = if matches!(mode, 1..=3 | 6) {
            word(&mut data)?
        } else {
            0
        };
        let item = if mode == 1 { word(&mut data)? } else { 0 };
        let mut pair = || -> Result<_> {
            Ok([
                strings::terminated(&mut data)?,
                strings::terminated(&mut data)?,
            ])
        };
        let text = if matches!(mode, 2 | 3) || clear {
            Default::default()
        } else {
            pair()?
        };
        let suffix = if mode == 1 {
            pair()?
        } else {
            Default::default()
        };
        ensure!(data.is_empty(), "trailing Popup bytes");
        if mode == 6 {
            ensure!(
                text.iter().all(|s| s.matches("%s").count() == 2),
                "invalid equipment popup"
            );
        }
        Ok(Self {
            mode,
            reference,
            item,
            suffix,
            tone,
            text,
            reset: None,
        })
    }
    pub(super) fn resolve(
        &mut self,
        battle: &mut Battle,
        game: &Harmonia,
        n: &numeric::Numbers,
        strings: &strings::Strings,
        cx: &DecodeContext,
    ) -> Result<()> {
        let value = |id| n.values.get(&id).copied().unwrap_or_default();
        if matches!(self.mode, 0 | 4 | 5) {
            for line in &mut self.text {
                for id in 0..8u16 {
                    for lang in 0..2usize {
                        let marker = format!("$({id},{lang})");
                        if line.contains(&marker) {
                            let index = strings.refs.get(&id).context("missing popup name")?[lang];
                            let name = strings
                                .table
                                .get(&index)
                                .context("missing popup name reference")?;
                            *line = line.replace(&marker, name);
                        }
                    }
                }
                *line = line.replace("$I0{630}", "");
            }
            return Ok(());
        }
        let index = value(self.reference);
        if self.mode == 6 {
            battle.ensure_table(game, 0, cx)?;
            let (_, names) = battle
                .equipment
                .get(index as u8 as usize)
                .context("invalid popup equipment")?;
            for (line, name) in self.text.iter_mut().zip(names) {
                // The first substitution is an inline equipment icon.
                *line = line.replacen("%s", "", 1).replacen("%s", name, 1);
            }
            return Ok(());
        }
        ensure!((0..15).contains(&index), "invalid Popup actor {index}");
        let [jp, en] = battle.names(index, cx)?;
        if self.mode == 1 {
            battle.ensure_table(game, 0, cx)?;
            let (_, equipment) = battle
                .equipment
                .get(value(self.item) as u8 as usize)
                .context("invalid popup accessory")?;
            for (lang, name) in [jp, en].into_iter().enumerate() {
                let join = if lang == 0 { "" } else { " " };
                self.text[lang] = format!(
                    "{name}{}{join}[{}]{}",
                    self.text[lang], equipment[lang], self.suffix[lang]
                );
            }
            return Ok(());
        }
        let actor = index as u16;
        battle.ensure_table(game, 1, cx)?;
        let ids = [value(8017 + actor), value(8032 + actor)];
        let title = |lang: usize| {
            ids.iter()
                .filter(|&&i| (1..=746).contains(&i))
                .map(|&i| battle.descriptions[i as usize - 1][lang].as_str())
                .collect::<Vec<_>>()
                .join(if lang == 0 { "" } else { " " })
        };
        let (j, e) = (title(0), title(1));
        if self.mode == 2 {
            self.text = [
                format!("{jp}は「{j}」の称号を得た"),
                format!("{en} received the title [{e}]."),
            ];
        } else {
            self.reset = Some(actor);
            if j == battle.descriptions[720][0] {
                self.tone = 0;
            } else if j.is_empty() {
                let [j, e] = &battle.descriptions[720];
                self.text = [
                    format!("{jp}は「{j}」の称号を得た"),
                    format!("{en} received the title [{e}]."),
                ];
            } else {
                self.text = [
                    format!("{jp}は「{j}」の称号を返上した"),
                    format!("{en} returned the title [{e}]."),
                ];
            }
        }
        Ok(())
    }
}
