//! `CalcTable`, 32 wide registers, and `Bitarray`.
use super::{Answer, Desk, int, nothing, truth};
use anyhow::ensure;

#[derive(Default)]
pub(super) struct Calc {
    registers: [i64; 32],
    bits: Vec<Option<Bits>>,
}
struct Bits {
    size: i32,
    words: Vec<u32>,
}

impl Calc {
    pub(super) fn table(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let register = |i: usize| -> anyhow::Result<Option<usize>> {
            Ok(usize::try_from(desk.int(i)?).ok().filter(|r| *r < 32))
        };
        match name {
            "Get" => {
                let value = register(0)?.map_or(0, |r| self.registers[r]);
                return int(value.clamp(i32::MIN.into(), i32::MAX.into()) as i32);
            }
            "Init" => {
                if desk.flag(0)? {
                    self.registers = [0; 32];
                }
                return nothing();
            }
            "Run" => {
                ensure_loop(desk.int(0)?)?;
                return nothing();
            }
            "Set" => {
                let value = desk.int(1)?;
                return truth(
                    register(0)?
                        .map(|r| self.registers[r] = value.into())
                        .is_some(),
                );
            }
            "Copy" => {
                let (Some(to), Some(from)) = (register(0)?, register(1)?) else {
                    return truth(false);
                };
                self.registers[to] = self.registers[from];
                return truth(true);
            }
            "Add" | "Sub" | "Mul" | "Div" | "And" | "Or" | "Xor" | "ShiftL" | "ShiftR"
            | "Percent" => {}
            _ => return Ok(None),
        }
        let (Some(to), Some(a), Some(b)) = (register(0)?, register(1)?, register(2)?) else {
            return truth(false);
        };
        let (a, b) = (self.registers[a], self.registers[b]);
        self.registers[to] = match name {
            "Add" => a.wrapping_add(b),
            "Sub" => a.wrapping_sub(b),
            "Mul" => a.wrapping_mul(b),
            "Div" => {
                if b == 0 {
                    log::warn!("System4 CalcTable: division by zero gives 0");
                    0
                } else {
                    a.wrapping_div(b)
                }
            }
            "And" => a & b,
            "Or" => a | b,
            "Xor" => a ^ b,
            "ShiftL" => a.wrapping_shl(b as u32),
            "ShiftR" => a.wrapping_shr(b as u32),
            _ => {
                let v = a.wrapping_mul(b);
                v / 100 + i64::from(desk.flag(3)? && v % 100 != 0)
            }
        };
        truth(true)
    }

    fn find(&mut self, handle: i32) -> Option<&mut Bits> {
        let found = self
            .bits
            .get_mut(usize::try_from(handle).ok()?)
            .and_then(Option::as_mut);
        if found.is_none() {
            log::warn!("System4 Bitarray: no array {handle}");
        }
        found
    }
    pub(super) fn bits(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "Create" => {
                let size = desk.int(0)?;
                ensure_size(size)?;
                let bits = Bits {
                    size,
                    words: vec![0; (size as usize).div_ceil(32)],
                };
                let at = self
                    .bits
                    .iter()
                    .position(Option::is_none)
                    .unwrap_or_else(|| {
                        self.bits.push(None);
                        self.bits.len() - 1
                    });
                self.bits[at] = Some(bits);
                int(at as i32)
            }
            "Numof" => int(self.find(desk.int(0)?).map_or(0, |b| b.size)),
            "GetBit" => {
                let [handle, at] = desk.ints(0)?;
                let bit = self
                    .find(handle)
                    .filter(|b| (0..b.size).contains(&at))
                    .map_or(0, |b| b.words[at as usize / 32] >> (at % 32) & 1);
                int(bit as i32)
            }
            "SetBit" => {
                let [handle, at, bit] = desk.ints(0)?;
                if let Some(b) = self.find(handle).filter(|b| (0..b.size).contains(&at)) {
                    let mask = 1 << (at % 32);
                    let word = &mut b.words[at as usize / 32];
                    *word = if bit != 0 {
                        *word | mask
                    } else {
                        *word & !mask
                    };
                }
                nothing()
            }
            // The names tell what the script does with its own array.
            "GetArray" => {
                let values = desk.array(1)?;
                if let Some(b) = self.find(desk.int(0)?) {
                    for (to, from) in b.words.iter_mut().zip(values) {
                        *to = from as u32;
                    }
                }
                nothing()
            }
            "SetArray" => {
                if let Some(b) = self.find(desk.int(0)?) {
                    let words = b.words.iter().map(|w| *w as i32).collect::<Vec<_>>();
                    desk.set_array(1, &words)?;
                }
                nothing()
            }
            "Free" => {
                let handle = desk.int(0)?;
                if self.find(handle).is_some() {
                    self.bits[handle as usize] = None;
                }
                nothing()
            }
            "FreeAll" => {
                self.bits.clear();
                nothing()
            }
            _ => Ok(None),
        }
    }
}
fn ensure_loop(n: i32) -> anyhow::Result<()> {
    ensure!(
        n == 1,
        "CalcTable runs its table {n} times, which is not known"
    );
    Ok(())
}
fn ensure_size(n: i32) -> anyhow::Result<()> {
    ensure!((0..=64 * 1024 * 1024).contains(&n), "Bitarray size {n}");
    Ok(())
}
