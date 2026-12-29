// SPDX-License-Identifier: MPL-2.0
use super::*;

fn difference(a: &[u16], b: &[u16], whole: bool) -> i32 {
    for (&x, &y) in a.iter().zip(b) {
        if x != y {
            return i32::from(x) - i32::from(y);
        }
    }
    // Whole-string CompareOrdinal first compares m_firstChar, then pairs
    // of UTF-16 units. An odd final pair includes the terminating zero.
    // The indexed overload stops exactly at the end of each slice.
    let shared = a.len().min(b.len());
    if whole && (shared == 0 || shared % 2 == 1) {
        let x = a.get(shared).copied().unwrap_or(0);
        let y = b.get(shared).copied().unwrap_or(0);
        if x != y {
            return i32::from(x) - i32::from(y);
        }
    }
    a.len() as i32 - b.len() as i32
}

impl Runtime {
    pub(in crate::runtime) fn ordinal_compare(&mut self, a: &Value, b: &Value) -> VmResult<i32> {
        if a == b {
            return Ok(0);
        }
        if a.is_null() || b.is_null() {
            return Ok(if a.is_null() { -1 } else { 1 });
        }
        let (a, b) = (a.as_object()?, b.as_object()?);
        self.global_work(self.text_units(a)?.len().min(self.text_units(b)?.len()))?;
        Ok(difference(self.text_units(a)?, self.text_units(b)?, true))
    }

    // Unity 2017.4–2019.4 Mono calls nativeCompareOrdinalEx for the
    // five-argument overload only. It checks count, then both bounds of
    // indexA before indexB. Newer BCLs check negative indices first.
    pub(in crate::runtime) fn has_legacy_ordinal_helper(&self) -> Result<bool> {
        let Some(id) = self.corlib_il else {
            return Ok(false);
        };
        let image = self.assembly(id)?;
        let Some(token) = image.type_def_by_name("System.String") else {
            return Ok(false);
        };
        Ok(image.type_def(token)?.methods.iter().any(|&token| {
            image.method(token).is_ok_and(|m| {
                m.name == "nativeCompareOrdinalEx"
                    && !m.signature.has_this
                    && m.signature.generic_arity == 0
                    && m.signature.params
                        == [
                            TypeSig::String,
                            TypeSig::I4,
                            TypeSig::String,
                            TypeSig::I4,
                            TypeSig::I4,
                        ]
                    && m.signature.return_type == TypeSig::I4
            })
        }))
    }

    pub(in crate::runtime) fn ordinal_compare_range(
        &mut self,
        args: &[Value],
        direct: bool,
    ) -> VmResult<i32> {
        if args[0].is_null() || args[2].is_null() {
            return self.ordinal_compare(&args[0], &args[2]);
        }
        let (a, b) = (args[0].as_object()?, args[2].as_object()?);
        let (i, j, count) = (args[1].as_i32()?, args[3].as_i32()?, args[4].as_i32()?);
        let (na, nb) = (self.text_units(a)?.len(), self.text_units(b)?.len());
        if count < 0 || i as usize > na || j as usize > nb {
            let legacy = direct && self.has_legacy_ordinal_helper()?;
            let parameter = if count < 0 {
                if legacy { "count" } else { "length" }
            } else if i < 0 || (i as usize > na && (legacy || j >= 0)) {
                "indexA"
            } else {
                "indexB"
            };
            return Err(
                self.completion_parameter_error("System.ArgumentOutOfRangeException", parameter)
            );
        }
        let (i, j, count) = (i as usize, j as usize, count as usize);
        let (la, lb) = (count.min(na - i), count.min(nb - j));
        self.global_work(la.min(lb))?;
        Ok(difference(
            &self.text_units(a)?[i..i + la],
            &self.text_units(b)?[j..j + lb],
            false,
        ))
    }
}
