// SPDX-License-Identifier: MPL-2.0
//! `NativeSelectorMatcher` of 6000.7: the complex selectors of one style sheet
//! that match an element, over the sheet's flattened tables.
use super::{layout::i32_at, uir};
use crate::native::{R, Shared, bind::on, math::bool_arg};
use crysirror_dotnet::clr::{Runtime, Value};

/// `VisualElementSelectorData`: {parent, type, name, pseudo states, first
/// class, class count, trigger mask, dependency mask}.
const ELEMENT: usize = 40;
const TRIGGER: usize = 28;
/// `FlattenedSelector`: {first part, pseudo mask, negated mask, relationship
/// with the previous one, u16 part count}.
const SELECTOR: usize = 20;
/// {string id, kind}.
const PART: usize = 8;
/// `SelectorRangeDescriptor`: first selector, ..., four ancestor hashes, u16
/// selector count.
const DESCRIPTOR: usize = 52;
const HASHES: usize = 32;
const SELECTORS: usize = 48;
/// {key, first descriptor, count}, sorted by key.
const KEY: usize = 12;
const DESCENDANT: i32 = 2;

#[derive(Clone)]
struct Element {
    at: usize,
    parent: usize,
    type_id: i32,
    name: i32,
    pseudo: i32,
    classes: Vec<i32>,
}

impl Element {
    fn read(vm: &mut Runtime, at: usize, classes: usize) -> R<Self> {
        let raw = vm.read_native(at, ELEMENT)?;
        let (first, count) = (i32_at(&raw, 20), i32_at(&raw, 24).max(0) as usize);
        let classes = if count == 0 { Vec::new() } else { vm.read_native(classes.wrapping_add_signed(first as isize * 4), count * 4)?.chunks_exact(4).map(|c| i32_at(c, 0)).collect() };
        Ok(Self { at, parent: u64::from_le_bytes(raw[..8].try_into().unwrap()) as usize, type_id: i32_at(&raw, 8), name: i32_at(&raw, 12), pseudo: i32_at(&raw, 16), classes })
    }

    /// Whether a simple selector matches, with the pseudo states whose change
    /// would make it match and those it depends on.
    fn matches(&self, selector: &Selector) -> (bool, i32, i32) {
        let named = selector.parts.iter().all(|&(id, kind)| match kind {
            1 => true,
            2 => id == self.type_id,
            3 => self.classes.contains(&id),
            4 => selector.pseudo != -1 && selector.negated != -1,
            6 => id == self.name,
            _ => false,
        });
        let (mut ok, mut trigger, mut dependency) = (named, 0, 0);
        if named && selector.pseudo != 0 {
            ok = selector.pseudo & self.pseudo == selector.pseudo;
            *(if ok { &mut dependency } else { &mut trigger }) = selector.pseudo;
        }
        if named && selector.negated != 0 {
            ok &= selector.negated & !self.pseudo == selector.negated;
            *(if ok { &mut trigger } else { &mut dependency }) |= selector.negated;
        }
        (ok, trigger, dependency)
    }
}

struct Selector {
    parts: Vec<(i32, i32)>,
    pseudo: i32,
    negated: i32,
    relationship: i32,
}

/// Match right to left; a descendant relationship retries further ancestors.
/// `seen` receives the masks of each element tried.
fn complex(element: &Element, selectors: &[Selector], mut parent: impl FnMut(&Element) -> R<Option<Element>>, mut seen: impl FnMut(&Element, i32, i32)) -> R<bool> {
    let descends = |i: usize| selectors.get(i + 1).is_some_and(|s| s.relationship == DESCENDANT);
    let mut current = Some(element.clone());
    let mut at = selectors.len();
    let mut saved: Option<(Option<Element>, usize)> = None;
    while at > 0 {
        let Some(element) = current else { return Ok(false) };
        let (ok, trigger, dependency) = element.matches(&selectors[at - 1]);
        seen(&element, trigger, dependency);
        if ok {
            let above = parent(&element)?;
            if descends(at - 1) {
                saved = Some((above.clone(), at));
            }
            current = above;
            at -= 1;
        } else if descends(at - 1) {
            current = parent(&element)?;
        } else if let Some((element, index)) = saved.clone() {
            (current, at) = (element, index);
        } else {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The counting Bloom filter over an element's ancestors.
fn may_contain(vm: &mut Runtime, filter: usize, hash: i32) -> R<bool> {
    for slot in [hash & 0x3fff, hash >> 14 & 0x3fff] {
        if vm.read_native(filter + slot as usize, 1)?[0] == 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

struct Sheet {
    parts: usize,
    selectors: usize,
    descriptors: usize,
    keys: usize,
    /// {start, count} of names, types, classes, root and wildcard.
    ranges: [[usize; 2]; 5],
}

impl Sheet {
    fn read(vm: &mut Runtime, core: usize) -> R<Self> {
        let raw = vm.read_native(core, 88)?;
        let at = |i: usize| u64::from_le_bytes(raw[8 * i..8 * i + 8].try_into().unwrap()) as usize;
        let ranges = std::array::from_fn(|i| [0, 4].map(|n| i32_at(&raw, 48 + 8 * i + n).max(0) as usize));
        Ok(Self { parts: at(0), selectors: at(1), descriptors: at(2), keys: at(3), ranges })
    }

    fn lookup(&self, vm: &mut Runtime, table: usize, key: i32) -> R<[usize; 2]> {
        let [start, count] = self.ranges[table];
        let (mut low, mut high) = (start, start + count);
        while low < high {
            let middle = (low + high) / 2;
            let raw = vm.read_native(self.keys + middle * KEY, KEY)?;
            match i32_at(&raw, 0).cmp(&key) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => return Ok([i32_at(&raw, 4).max(0) as usize, i32_at(&raw, 8).max(0) as usize]),
            }
        }
        Ok([0, 0])
    }

    fn selectors(&self, vm: &mut Runtime, first: usize, count: usize) -> R<Vec<Selector>> {
        let raw = vm.read_native(self.selectors + first * SELECTOR, count * SELECTOR)?;
        raw.chunks_exact(SELECTOR)
            .map(|s| {
                let count = usize::from(u16::from_le_bytes([s[16], s[17]]));
                let parts = if count == 0 { Vec::new() } else { vm.read_native(self.parts + i32_at(s, 0) as usize * PART, count * PART)? };
                Ok(Selector {
                    parts: parts.chunks_exact(PART).map(|p| (i32_at(p, 0), i32_at(p, 4))).collect(),
                    pseudo: i32_at(s, 4),
                    negated: i32_at(s, 8),
                    relationship: i32_at(s, 12),
                })
            })
            .collect()
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const NS: &str = "UnityEngine.UIElements.StyleSheets";
    on(vm, e, &format!("{NS}.StyleClassListManager"), &["SetClassIdBasePtr"], 1, true, |e, _, a| {
        uir(e)?.class_ids = a[0].as_native_int()? as usize;
        Ok(None)
    });
    // (element, sheet, ancestor filter, apply masks, root range, matched, statistics)
    on(vm, e, &format!("{NS}.NativeSelectorMatcher"), &["MatchSheetFlat"], 7, true, |e, vm, a| {
        let address = |i: usize| -> R<usize> { Ok(a[i].as_native_int()? as usize) };
        let (filter, out, statistics) = (address(2)?, address(5)?, address(6)?);
        let (apply, root) = (bool_arg(&a[3])?, bool_arg(&a[4])?);
        let classes = uir(e)?.class_ids;
        let element = Element::read(vm, address(0)?, classes)?;
        let sheet = Sheet::read(vm, address(1)?)?;
        let mut candidates = vec![sheet.lookup(vm, 0, element.name)?, sheet.lookup(vm, 1, element.type_id)?];
        for &class in &element.classes {
            candidates.push(sheet.lookup(vm, 2, class)?);
        }
        if root {
            candidates.push(sheet.ranges[3]);
        }
        candidates.push(sheet.ranges[4]);
        let mut masks: Vec<(usize, i32, i32)> = Vec::new();
        let (mut matched, mut tested, mut rejected) = (Vec::new(), 0u32, 0u32);
        for [start, count] in candidates.into_iter().filter(|r| r[1] != 0) {
            let raw = vm.read_native(sheet.descriptors + start * DESCRIPTOR, count * DESCRIPTOR)?;
            'next: for (i, d) in raw.chunks_exact(DESCRIPTOR).enumerate() {
                let count = usize::from(u16::from_le_bytes([d[SELECTORS], d[SELECTORS + 1]]));
                if count > 1 && filter != 0 {
                    for hash in (0..4).map(|h| i32_at(d, HASHES + 4 * h)).take_while(|&h| h != 0) {
                        if !may_contain(vm, filter, hash)? {
                            rejected += 1;
                            continue 'next;
                        }
                    }
                }
                tested += 1;
                let selectors = sheet.selectors(vm, i32_at(d, 0) as usize, count)?;
                let ancestor = |e: &Element| if e.parent == 0 { Ok(None) } else { Element::read(vm, e.parent, classes).map(Some) };
                let seen = |e: &Element, trigger, dependency| {
                    if trigger | dependency != 0 {
                        masks.push((e.at, trigger, dependency));
                    }
                };
                if complex(&element, &selectors, ancestor, seen)? {
                    matched.push((start + i) as i32);
                }
            }
        }
        if apply {
            for (at, trigger, dependency) in masks {
                let raw = vm.read_native(at + TRIGGER, 8)?;
                let raw = [i32_at(&raw, 0) | trigger, i32_at(&raw, 4) | dependency].map(i32::to_le_bytes);
                vm.write_native(at + TRIGGER, raw.as_flattened())?;
            }
        }
        if !matched.is_empty() {
            let raw: Vec<u8> = matched.iter().flat_map(|i| i.to_le_bytes()).collect();
            vm.write_native(out, &raw)?;
        }
        if statistics != 0 {
            // After the time: tested, matched and rejected counts.
            let raw = [tested, matched.len() as u32, rejected].map(u32::to_le_bytes);
            vm.write_native(statistics + 8, raw.as_flattened())?;
        }
        Ok(Some(Value::I32(matched.len() as i32)))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(name: i32, classes: &[i32], pseudo: i32) -> Element {
        Element { at: name as usize, parent: 0, type_id: 0, name, pseudo, classes: classes.to_vec() }
    }

    fn selector(parts: &[(i32, i32)], relationship: i32) -> Selector {
        Selector { parts: parts.to_vec(), pseudo: 0, negated: 0, relationship }
    }

    fn run(chain: &[Element], selectors: &[Selector]) -> bool {
        let parent = |e: &Element| Ok(chain.iter().position(|c| c.name == e.name).and_then(|i| chain.get(i + 1)).cloned());
        complex(&chain[0], selectors, parent, |_, _, _| {}).unwrap()
    }

    #[test]
    fn descendants_retry_ancestors_and_children_do_not() {
        // From the element up: #1 in .5 in .6 in .5 in .7.
        let chain = [element(1, &[], 0), element(2, &[5], 0), element(3, &[6], 0), element(4, &[5], 0), element(8, &[7], 0)];
        let class = |id, relationship| selector(&[(id, 3)], relationship);
        let own = |relationship| selector(&[(1, 6)], relationship);
        assert!(run(&chain, &[class(7, 0), own(DESCENDANT)]));
        assert!(!run(&chain, &[class(7, 0), own(1)]));
        assert!(run(&chain, &[class(5, 0), own(1)]));
        // ".7 > .5 #1" only holds for the outer .5.
        assert!(run(&chain, &[class(7, 0), class(5, 1), own(DESCENDANT)]));
        assert!(!run(&chain, &[class(6, 0), class(7, DESCENDANT), own(DESCENDANT)]));
    }

    #[test]
    fn pseudo_states_report_what_they_wait_for() {
        let hover = Selector { parts: vec![(1, 6), (-1, 4)], pseudo: 2, negated: 0x20, relationship: 0 };
        assert_eq!(element(1, &[], 0).matches(&hover), (false, 2, 0x20));
        assert_eq!(element(1, &[], 2).matches(&hover), (true, 0x20, 2));
        assert_eq!(element(1, &[], 0x22).matches(&hover), (false, 0, 0x22));
        assert_eq!(element(9, &[], 2).matches(&hover), (false, 0, 0));
    }
}
