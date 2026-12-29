// SPDX-License-Identifier: MPL-2.0
//! Index immutable serialized names, never live instance handles.
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct ShaderIndex {
    next: usize,
    pending: Vec<usize>,
    first: HashMap<String, (usize, i64)>,
}

impl ShaderIndex {
    /// A missing type tree may become available later. Revisit only those
    /// entries preceding the earliest match, in their original order.
    pub(super) fn find(
        &mut self,
        name: &str,
        count: usize,
        mut read: impl FnMut(usize) -> Result<Option<(String, i64)>, ()>,
    ) -> Option<i64> {
        let mut best = self.first.get(name).copied();
        self.pending.retain(|&i| {
            if best.is_some_and(|(at, _)| at <= i) {
                return true;
            }
            let Ok(decoded) = read(i) else { return true };
            if let Some((key, id)) = decoded {
                if key == name {
                    best = Some((i, id));
                }
                let slot = self.first.entry(key).or_insert((i, id));
                if i < slot.0 {
                    *slot = (i, id);
                }
            }
            false
        });
        if let Some((_, id)) = best {
            return Some(id);
        }
        while self.next < count {
            let i = self.next;
            self.next += 1;
            match read(i) {
                Ok(Some((key, id))) => {
                    let found = key == name;
                    self.first.entry(key).or_insert((i, id));
                    if found {
                        return Some(id);
                    }
                }
                Ok(None) => {}
                Err(()) => self.pending.push(i),
            }
        }
        None
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.first.len()
    }
}

#[test]
fn exact_name_misses_do_not_rescan_or_override_the_first_definition() {
    let mut index = ShaderIndex::default();
    let mut seen = Vec::new();
    let mut read = |i| {
        seen.push(i);
        Ok(match i {
            0 => None,
            1 | 3 => Some(("Glass".into(), i as i64)),
            _ => Some(("glass".into(), 42)),
        })
    };
    assert_eq!(index.find("Glass", 4, &mut read), Some(1));
    assert_eq!(index.next, 2);
    assert_eq!(index.find("missing", 4, &mut read), None);
    assert_eq!(seen, [0, 1, 2, 3]);
    for (key, value) in [("Glass", Some(1)), ("glass", Some(42)), ("other", None)] {
        assert_eq!(
            index.find(key, 4, |_| panic!("warm lookup scanned the file")),
            value
        );
    }
}

#[test]
fn shader_index_retries_only_earlier_failures_and_preserves_file_order() {
    let mut index = ShaderIndex::default();
    assert_eq!(
        index.find("A", 4, |i| match i {
            0 | 1 => Err(()),
            2 => Ok(Some(("A".into(), 17))),
            _ => panic!("first lookup should stop early"),
        }),
        Some(17)
    );
    assert_eq!(
        index.find("A", 4, |i| {
            assert_eq!(i, 0);
            Ok(Some(("A".into(), 56)))
        }),
        Some(56)
    );
    assert_eq!(
        index.find("A", 4, |_| panic!("a later retry cannot win")),
        Some(56)
    );
    let mut visited = Vec::new();
    assert_eq!(
        index.find("B", 4, |i| {
            visited.push(i);
            Ok(Some(("C".into(), i as i64)))
        }),
        None
    );
    assert_eq!(visited, [1, 3]);
    assert_eq!(index.find("C", 4, |_| unreachable!()), Some(1));
}
