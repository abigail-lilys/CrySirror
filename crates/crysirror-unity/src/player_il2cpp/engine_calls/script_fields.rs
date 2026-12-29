// SPDX-License-Identifier: MPL-2.0
//! Instance field lookup for deserializing scripts into one IL2CPP domain.
//! A class pointer identifies an inflated class, including its type arguments.
//! Keep layouts on the bridge, never across players or with instance values.
use super::{GuestBridge, HashMap, HashSet, Machine, Rc, Res, Stop};
use crysirror_guest_x64::il2cpp::FieldInfo;

#[derive(Default)]
pub(super) struct Layouts(HashMap<u64, Rc<Layout>>);

pub(super) struct Layout {
    declared: HashMap<String, (u64, u64)>,
    parent: Option<Rc<Layout>>,
}

impl Layout {
    pub(super) fn get(&self, name: &str) -> Option<&(u64, u64)> {
        let mut current = Some(self);
        while let Some(layout) = current {
            if let Some(entry) = layout.declared.get(name) {
                return Some(entry);
            }
            current = layout.parent.as_deref();
        }
        None
    }
}

impl Layouts {
    fn resolve(
        &mut self,
        class: u64,
        mut reflect: impl FnMut(u64) -> Res<(Vec<FieldInfo>, Option<u64>)>,
    ) -> Res<Rc<Layout>> {
        if let Some(layout) = self.0.get(&class) {
            return Ok(layout.clone());
        }
        let mut pending = Vec::new();
        let mut seen = HashSet::new();
        let mut current = Some(class);
        let mut parent = None;
        while let Some(ptr) = current {
            if let Some(base) = self.0.get(&ptr) {
                parent = Some(base.clone());
                break;
            }
            if !seen.insert(ptr) {
                return Err(Stop::Error("cyclic IL2CPP script inheritance".into()));
            }
            let (fields, base) = reflect(ptr)?;
            let mut declared = HashMap::new();
            for field in fields {
                if field.flags & 0x10 == 0 {
                    declared
                        .entry(field.name)
                        .or_insert((u64::from(field.offset), field.ty));
                }
            }
            pending.push((ptr, declared));
            current = base;
        }
        // Publish only after all queries succeeded. Share base layouts across
        // subclasses, but keep hidden fields on the declaring class.
        for (ptr, declared) in pending.into_iter().rev() {
            let layout = Rc::new(Layout { declared, parent });
            self.0.insert(ptr, layout.clone());
            parent = Some(layout);
        }
        Ok(parent.expect("uncached leaf was reflected"))
    }
}

impl GuestBridge {
    pub(super) fn script_layout(&self, m: &mut Machine, class: u64) -> Res<Rc<Layout>> {
        self.script_fields.borrow_mut().resolve(class, |ptr| {
            Ok((self.guest.fields(m, ptr)?, self.guest.class_parent(m, ptr)?))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, offset: u32, ty: u64, flags: u32) -> FieldInfo {
        FieldInfo {
            ptr: 0,
            name: name.into(),
            offset,
            ty,
            flags,
        }
    }

    #[test]
    fn inflated_layouts_share_bases_without_aliasing_hidden_or_static_fields() {
        let mut cache = Layouts::default();
        let mut queried = vec![];
        let mut reflect = |ptr| {
            queried.push(ptr);
            Ok(match ptr {
                1 => (vec![field("id", 16, 9, 0), field("base", 24, 8, 0)], None),
                2 => (
                    vec![field("id", 32, 10, 0), field("base", 0, 1, 16)],
                    Some(1),
                ),
                3 => (vec![field("id", 40, 11, 0)], Some(1)),
                _ => unreachable!(),
            })
        };
        let a = cache.resolve(2, &mut reflect).unwrap();
        let b = cache.resolve(3, &mut reflect).unwrap();
        let again = cache.resolve(2, &mut reflect).unwrap();
        assert!(Rc::ptr_eq(&a, &again));
        assert_eq!(queried, [2, 1, 3]);
        assert_eq!(a.get("base"), Some(&(24, 8)));
        assert_eq!(a.get("id"), Some(&(32, 10)));
        assert_eq!(b.get("id"), Some(&(40, 11)));
        assert_eq!(b.get("missing"), None);
        let other = Layouts::default()
            .resolve(2, |_| Ok((vec![], None)))
            .unwrap();
        assert!(other.get("id").is_none());
    }

    #[test]
    fn failed_parent_queries_and_cycles_never_publish_a_partial_layout() {
        let mut cache = Layouts::default();
        assert!(
            cache
                .resolve(1, |ptr| match ptr {
                    1 => Ok((vec![], Some(2))),
                    _ => Err(Stop::Error("reflection failed".into())),
                })
                .is_err()
        );
        assert!(cache.resolve(1, |ptr| Ok((vec![], Some(3 - ptr)))).is_err());
        assert!(cache.0.is_empty());
        let valid = cache
            .resolve(1, |_| Ok((vec![field("count", 16, 7, 0)], None)))
            .unwrap();
        assert_eq!(valid.get("count"), Some(&(16, 7)));
    }
}
