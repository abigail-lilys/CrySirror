// SPDX-License-Identifier: MPL-2.0
//! Release-only layout changes for players with stripped type trees.
//! See gen_release_layouts.py for the field dictionary and change points.
use super::{TypeNode, TypeTree};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Version(u16, u16, u16, u8, u16);

impl Version {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, '.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let tail = parts.next()?;
        let at = tail.find(|c: char| c.is_ascii_alphabetic())?;
        let patch = tail[..at].parse().ok()?;
        let stage = match tail.as_bytes()[at] {
            b'a' => 0,
            b'b' => 1,
            b'f' => 3,
            b'p' => 4,
            _ => return None,
        };
        let build = tail[at + 1..].parse().ok()?;
        Some(Self(major, minor, patch, stage, build))
    }

    fn supported(self) -> bool {
        matches!(
            (self.0, self.1),
            (5, 0..=6) | (2017..=2019, 1..=4) | (2020..=2022, 1..=3) | (2023, 1..=3) | (6000, _)
        )
    }
}

struct Catalog {
    fields: Vec<&'static str>,
    changes: Vec<(i32, Version, Option<usize>)>,
}

fn catalog() -> &'static Catalog {
    static DATA: OnceLock<Catalog> = OnceLock::new();
    DATA.get_or_init(|| {
        let (fields, versions) = include_str!("release.tsv")
            .split_once("#versions\n")
            .unwrap();
        Catalog {
            fields: fields.lines().collect(),
            changes: versions
                .lines()
                .map(|row| {
                    let mut it = row.split('\t');
                    let id = it.next().unwrap().parse().unwrap();
                    let version = Version::parse(it.next().unwrap()).unwrap();
                    let index = it.next().unwrap();
                    (id, version, (index != "-1").then(|| index.parse().unwrap()))
                })
                .collect(),
        }
    })
}

impl Catalog {
    // The generator emits children before parents. Expand just the selected
    // class, never the other versions or unused classes in the dictionary.
    fn append(&self, index: usize, level: u8, nodes: &mut Vec<TypeNode>) {
        let mut it = self.fields[index].split('\t');
        let ty = it.next().unwrap();
        nodes.push(TypeNode {
            level,
            type_name: ty.into(),
            name: it.next().unwrap().into(),
            byte_size: it.next().unwrap().parse().unwrap(),
            meta_flag: it.next().unwrap().parse().unwrap(),
            is_array: ty == "Array",
        });
        for child in it {
            let child = child.parse().unwrap();
            debug_assert!(child < index);
            self.append(child, level + 1, nodes);
        }
    }

    fn tree(&self, root: usize) -> TypeTree {
        let mut nodes = Vec::new();
        self.append(root, 0, &mut nodes);
        TypeTree { nodes }
    }
}

pub(crate) fn layout(version: &str, class: i32) -> Option<TypeTree> {
    let v = Version::parse(version)?;
    if !v.supported() {
        return None;
    }
    let db = catalog();
    let end = db
        .changes
        .partition_point(|&(id, since, _)| (id, since) <= (class, v));
    let &(id, _, root) = db.changes.get(end.checked_sub(1)?)?;
    if id != class {
        return None;
    }
    Some(db.tree(root?))
}

pub(super) fn extend(
    version: &str,
    trees: &mut Vec<(i32, TypeTree)>,
    wanted: impl Fn(i32) -> bool,
    inherit: bool,
) {
    let Some(v) = Version::parse(version).filter(|v| v.supported()) else {
        return;
    };
    let db = catalog();
    for changes in db.changes.chunk_by(|a, b| a.0 == b.0) {
        let id = changes[0].0;
        if !wanted(id) {
            continue;
        }
        if let Some(index) = trees.iter().position(|(class, _)| *class == id) {
            if !inherit {
                continue;
            }
            trees.swap_remove(index);
        }
        if let Some((_, _, Some(root))) = changes.iter().rev().find(|c| c.1 <= v) {
            trees.push((id, db.tree(*root)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unity_6_players_have_scene_classes() {
        for version in ["6000.0.0f1", "6000.3.5f1", "6000.7.0f1"] {
            for class in [1, 4, 20, 23, 33, 43, 82, 114, 198, 218, 1839735485] {
                assert_eq!(layout(version, class).is_some(), class != 114, "{version} class {class}");
            }
        }
        // Sprites carry scriptable objects from 6000.0 on.
        let has = |v: &str| layout(v, 213).unwrap().nodes.iter().any(|n| n.name == "m_ScriptableObjects");
        assert!(!has("2022.3.0f1") && has("6000.0.0f1"));
    }

    #[test]
    fn validate_all_release_changes() {
        let db = catalog();
        assert!(
            db.changes
                .windows(2)
                .all(|x| (x[0].0, x[0].1) < (x[1].0, x[1].1))
        );
        for &(class, _, root) in &db.changes {
            assert_ne!(class, 114);
            if let Some(root) = root {
                let tree = db.tree(root);
                assert_eq!(tree.nodes[0].name, "Base");
                assert!(tree.nodes.iter().all(|node| node.level < 64));
            }
        }
        assert!(Version::parse("2019.4.10f1") > Version::parse("2019.4.9f1"));
        assert!(Version::parse("5.6.0p1") > Version::parse("5.6.0f3"));
        for v in ["", "2017.3", "2017.3.1f1junk", "4.7.2f1"] {
            assert!(layout(v, 20).is_none());
        }
    }
}
