// SPDX-License-Identifier: MPL-2.0
//! Native light probe arrays use fixed buffers. Use CLR layout images so
//! all four lights and all twelve matrix entries survive a value copy.
use super::*;
use crate::managed::Value as Field;
use crysirror_dotnet::clr::TypeHandle;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Ray,
    Cell,
    Set,
    Pair,
    Occlusion,
}
use Row::*;

impl Row {
    fn schema(self) -> (&'static str, &'static str, &'static str, usize) {
        match self {
            Ray => (
                "hullRays",
                "UnityEngine.Vector3",
                "m_Data.m_Tetrahedralization.m_HullRays",
                12,
            ),
            Cell => (
                "tetrahedra",
                "UnityEngine.Tetrahedron",
                "m_Data.m_Tetrahedralization.m_Tetrahedra",
                84,
            ),
            Set => (
                "probeSets",
                "UnityEngine.ProbeSetIndex",
                "m_Data.m_ProbeSets",
                24,
            ),
            Pair => (
                "nonTetrahedralizedProbeSetIndexMap",
                "UnityEngine.LightProbes+Hash128IntPair",
                "m_Data.m_NonTetrahedralizedProbeSetIndexMap",
                24,
            ),
            Occlusion => (
                "bakedLightOcclusion",
                "UnityEngine.LightProbeOcclusion",
                "m_BakedLightOcclusion",
                36,
            ),
        }
    }
    fn layout(self, e: &Engine, vm: &mut Runtime) -> R<(TypeHandle, usize)> {
        let (_, name, _, size) = self.schema();
        let ty = e.managed_type(vm, name)?;
        let n = vm
            .unmanaged_size(&ty)?
            .ok_or_else(|| host("light probe row contains a reference"))?;
        if n != size && !(self == Cell && n == 80) && !(self == Pair && n == 20) {
            return Err(host(format!("unexpected {name} row size {n}")));
        }
        Ok((ty, n))
    }

    fn decode(self, b: &[u8]) -> Field {
        let int = |i: usize| Field::Int(i32::from_ne_bytes(b[i..i + 4].try_into().unwrap()) as i64);
        let float = |i: usize| f32::from_ne_bytes(b[i..i + 4].try_into().unwrap());
        let mut f = Fields::default();
        match self {
            Ray => return Field::Floats(vec![float(0), float(4), float(8)]),
            Cell => {
                for i in 0..4 {
                    f.0.push((format!("indices[{i}]"), int(i * 4)));
                    f.0.push((format!("neighbors[{i}]"), int(16 + i * 4)));
                }
                f.0.push((
                    "matrix".into(),
                    Field::Floats((0..12).map(|i| float(32 + i * 4)).collect()),
                ));
                if b.len() > 80 {
                    f.0.push(("isValid".into(), Field::Bool(b[80] != 0)));
                }
            }
            Set | Pair => {
                let hash = Fields(
                    b[..16]
                        .iter()
                        .enumerate()
                        .map(|(i, &v)| (format!("bytes[{i}]"), Field::Int(v.into())))
                        .collect(),
                );
                if self == Set {
                    f.0.push(("m_Hash".into(), Field::Struct(hash)));
                    f.0.push(("m_Offset".into(), int(16)));
                    f.0.push(("m_Size".into(), int(20)));
                } else {
                    f.0.push(("first".into(), Field::Struct(hash)));
                    f.0.push(("second".into(), int(16)));
                }
            }
            Occlusion => {
                f.0.push((
                    "m_ProbeOcclusionLightIndex".into(),
                    Field::Array((0..4).map(|i| int(i * 4)).collect()),
                ));
                f.0.push((
                    "m_Occlusion".into(),
                    Field::Array(
                        (0..4)
                            .map(|i| Field::Float(float(16 + i * 4) as f64))
                            .collect(),
                    ),
                ));
                f.0.push((
                    "m_OcclusionMaskChannel".into(),
                    Field::Array(
                        b[32..36]
                            .iter()
                            .map(|&x| Field::Int(x as i8 as i64))
                            .collect(),
                    ),
                ));
            }
        }
        Field::Struct(f)
    }

    fn encode(self, v: &Field, n: usize) -> R<Vec<u8>> {
        let bad = || host(format!("invalid {} record", self.schema().1));
        let mut b = Vec::<u8>::with_capacity(n);
        if self == Ray {
            for x in props::floats(Some(v), 3)
                .filter(|x| x.len() == 3)
                .ok_or_else(bad)?
            {
                b.extend(x.to_ne_bytes());
            }
            return Ok(b);
        }
        let Field::Struct(f) = v else {
            return Err(bad());
        };
        match self {
            Cell => {
                for k in ["indices", "neighbors"] {
                    for i in 0..4 {
                        b.extend(
                            (f.int(&format!("{k}[{i}]")).ok_or_else(bad)? as i32).to_ne_bytes(),
                        );
                    }
                }
                for x in props::floats(f.get("matrix"), 12)
                    .filter(|x| x.len() == 12)
                    .ok_or_else(bad)?
                {
                    b.extend(x.to_ne_bytes());
                }
                if n > 80 {
                    b.push(u8::from(f.int("isValid").unwrap_or(1) != 0));
                }
            }
            Set | Pair => {
                let h = f
                    .fields(if self == Set { "m_Hash" } else { "first" })
                    .ok_or_else(bad)?;
                for i in 0..16 {
                    b.push(h.int(&format!("bytes[{i}]")).ok_or_else(bad)? as u8);
                }
                if self == Set {
                    b.extend((f.int("m_Offset").ok_or_else(bad)? as i32).to_ne_bytes());
                    b.extend((f.int("m_Size").ok_or_else(bad)? as i32).to_ne_bytes());
                } else {
                    b.extend((f.int("second").ok_or_else(bad)? as i32).to_ne_bytes());
                }
            }
            Occlusion => {
                let at = |k: &str, i| props::num(array(f, k).get(i)).ok_or_else(bad);
                for i in 0..4 {
                    b.extend((at("m_ProbeOcclusionLightIndex", i)? as i32).to_ne_bytes());
                }
                for i in 0..4 {
                    b.extend((at("m_Occlusion", i)? as f32).to_ne_bytes());
                }
                for i in 0..4 {
                    b.push(at("m_OcclusionMaskChannel", i)? as i8 as u8);
                }
            }
            Ray => unreachable!(),
        }
        b.resize(n, 0);
        Ok(b)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for row in [Ray, Cell, Set, Pair, Occlusion] {
        let (name, _, path, _) = row.schema();
        on(
            vm,
            e,
            LP,
            &[&format!("get_{name}")],
            0,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let (ty, n) = row.layout(e, vm)?;
                let list = props::with_fields(e, id, |f, _| {
                    array(f, path)
                        .iter()
                        .map(|record| {
                            let bytes = row.encode(record, n)?;
                            Ok(vm.native_value_from_image(&ty, &bytes)?)
                        })
                        .collect::<R<Vec<_>>>()
                })??;
                Ok(Some(Value::Object(vm.new_array(ty, list)?)))
            },
        );
        on(
            vm,
            e,
            LP,
            &[&format!("set_{name}")],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let (ty, n) = row.layout(e, vm)?;
                let values = if a[1].is_null() {
                    Vec::new()
                } else {
                    vm.array_values(&a[1])?
                };
                let mut rows = Vec::with_capacity(values.len());
                // Player uses an ordered map of Hash128 pairs. Compare low
                // then high unsigned words. The last entry for a key wins.
                let mut map = std::collections::BTreeMap::new();
                for value in values {
                    let bytes = vm.native_value_image(&ty, &value)?;
                    if bytes.len() != n {
                        return Err(host("probe row layout changed"));
                    }
                    if row == Pair {
                        let lo = u64::from_ne_bytes(bytes[..8].try_into().unwrap());
                        let hi = u64::from_ne_bytes(bytes[8..16].try_into().unwrap());
                        map.insert((lo, hi), row.decode(&bytes));
                    } else {
                        rows.push(row.decode(&bytes));
                    }
                }
                rows.extend(map.into_values());
                props::update_fields(e, id, |f| props::set_field(f, path, Field::Array(rows)))?;
                Ok(None)
            },
        );
    }
}
