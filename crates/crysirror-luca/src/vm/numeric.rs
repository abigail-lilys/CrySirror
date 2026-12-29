// SPDX-License-Identifier: MPL-2.0
//! Common word and expression commands at 0x187780.
use super::*;

fn offset(data: &mut &[u8]) -> Result<i64> {
    let n = if data.is_empty() {
        0
    } else {
        word(data)? as i16
    };
    ensure!(data.is_empty(), "trailing LUCA numeric operands");
    Ok(i64::from(n))
}

fn base(
    data: &mut &[u8],
    indexed: bool,
    strings: &strings::Strings,
    lookup: &mut dyn FnMut(u16) -> Result<i32>,
) -> Result<i64> {
    let n = i64::from(word(data)? as i16);
    Ok(if indexed && n < 0 {
        i64::from(expression::read(data, strings, lookup)?) - n
    } else {
        n
    })
}

#[derive(Default)]
pub(super) struct Numbers {
    lb_en: bool,
    pub(super) values: BTreeMap<u16, i32>,
    random: Option<Box<random::Random>>,
}

impl Numbers {
    pub(super) fn new(lb_en: bool) -> Self {
        Self {
            lb_en,
            ..Default::default()
        }
    }

    pub(super) fn read_number(
        &self,
        id: u16,
        query: &mut dyn FnMut(u16) -> Result<i32>,
    ) -> Result<i32> {
        if self.lb_en && matches!(id, 24005 | 24006) {
            let get = |k| self.values.get(&k).copied().unwrap_or(0);
            let (x, y) = (get(6073), get(6074));
            if !(0..20).contains(&x) || !(0..20).contains(&y) {
                return Ok(0);
            }
            let room = super::task::room(x, y).map(i32::from).unwrap_or(-1);
            return Ok(if id == 24005 {
                room
            } else {
                get((6076 + room) as u16)
            });
        }
        match self.values.get(&id) {
            Some(&n) => Ok(n),
            None => query(id),
        }
    }

    pub(super) fn execute(
        &mut self,
        system: &mut Option<crate::save::SystemData>,
        opcode: u8,
        mut data: &[u8],
        strings: &strings::Strings,
        budget: &mut usize,
        query: &mut dyn FnMut(u16) -> Result<i32>,
    ) -> Result<()> {
        let mut lookup = |id| self.read_number(id, query);
        // MUL, DIV and MOD have no leading index expression. All the
        // arithmetic cases can carry a trailing signed displacement.
        let first = base(
            &mut data,
            !matches!(opcode, 5..=7 | 14),
            strings,
            &mut lookup,
        )?;
        if opcode == 0x0d {
            let start = variable_id(first)?;
            if !data.is_empty() {
                let end = variable_id(first + data.len() as i64 - 1)?;
                ensure!(
                    end < 24000 || start >= 26000,
                    "SET overlaps LUCA host variables"
                );
            }
            *budget = budget
                .checked_sub(data.len())
                .context("LUCA bulk write limit")?;
            for (id, &byte) in (start..).zip(data) {
                self.assign(system, id, i32::from(byte))?;
            }
            return Ok(());
        }
        if opcode == 0x0e {
            let last = i64::from(word(&mut data)? as i16);
            let value = offset(&mut data)? as i32;
            if first <= last {
                ensure!(
                    last < 24000 || first >= 26000,
                    "FLAGCLR overlaps LUCA host variables"
                );
                *budget = budget
                    .checked_sub((last - first + 1) as usize)
                    .context("LUCA bulk write limit")?;
                for id in variable_id(first)?..=variable_id(last)? {
                    self.assign(system, id, value)?;
                }
            }
            return Ok(());
        }
        let rhs = if opcode == 1 {
            i32::from(word(&mut data)? as i16)
        } else {
            expression::read(&mut data, strings, &mut lookup)?
        };
        let limit = if opcode == 10 {
            expression::read(&mut data, strings, &mut lookup)?
        } else {
            rhs
        };
        let address = first + offset(&mut data)?;
        if opcode == 0 && address == 0 {
            return Ok(());
        }
        let id = variable_id(address)?;
        let value = match opcode {
            0 | 1 => rhs,
            3 => lookup(id)?.wrapping_add(rhs),
            4 => lookup(id)?.wrapping_sub(rhs),
            5 => lookup(id)?.wrapping_mul(rhs),
            6 | 7 if rhs == 0 => 0,
            6 => lookup(id)?.wrapping_div(rhs),
            7 => lookup(id)?.wrapping_rem(rhs),
            8 => lookup(id)? & rhs,
            9 => lookup(id)? | rhs,
            10 if rhs == limit => rhs,
            10 => {
                let lo = i64::from(rhs.min(limit));
                let span = i64::from(rhs.max(limit)) - lo + 1;
                // The original draws its seed from a performance counter.
                // Keep headless playback repeatable like the stage effects.
                let rng = self
                    .random
                    .get_or_insert_with(|| Box::new(random::Random::new(5489)));
                (lo + i64::from(rng.next()) % span) as i32
            }
            _ => unreachable!(),
        };
        self.assign(system, id, value)
    }

    pub(super) fn assign(
        &mut self,
        system: &mut Option<crate::save::SystemData>,
        id: u16,
        value: i32,
    ) -> Result<()> {
        // 0x101CC0 clamps before storing. The FHD startup at 0x8C48F
        // uses signed local bytes/words and unsigned system words.
        let value = match id / 2000 {
            0 | 6 | 13 => value.clamp(0, 1),
            1 => value.clamp(0, 3),
            2 => value.clamp(0, 7),
            // 0x44BC80 stores the low byte. 0x44BC20 zero extends
            // accessory slots except the signed empty sentinel.
            3 if self.lb_en => {
                let byte = value as i8;
                if (6405..=6450).contains(&id) && byte != -1 {
                    i32::from(byte as u8)
                } else {
                    i32::from(byte)
                }
            }
            3 => value.clamp(-128, 127),
            4 => value.clamp(-32768, 32767),
            7 | 14 => value.clamp(0, 255),
            8 | 15 => value.clamp(0, 65535),
            12 => bail!("cannot assign LUCA host variable {id}"),
            _ => value,
        };
        if (12001..=12013).contains(&id)
            && let Some(system) = system
        {
            system.assign(id, value as i16)?;
        }
        self.values.insert(id, value);
        Ok(())
    }
}
