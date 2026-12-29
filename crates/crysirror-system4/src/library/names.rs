//! The same functions under other library names. The sprite engine was renamed
//! with nearly every generation of games, and its sound part moved into a
//! library of its own; what a function does stayed.
use crate::ain::Program;

const SAME: [&[u8]; 5] = [
    b"SACTDX",
    b"StoatSpriteEngine",
    b"ChipmunkSpriteEngine",
    b"KiwiSoundEngine",
    b"LoadCG",
];

// Both use the later draw-method numbering. Only Chipmunk installs
// gfx_set_view_offset. Keep this distinction after alias normalization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpriteEngine {
    Stoat,
    Chipmunk,
}
pub(crate) type SpriteLibraries = std::collections::BTreeMap<usize, SpriteEngine>;

/// Puts the functions of all sprite engines under the name of the first.
pub(crate) fn unify(program: &mut Program) -> SpriteLibraries {
    let engines = program
        .libraries
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            Some((
                i,
                match l.name.as_slice() {
                    b"StoatSpriteEngine" => SpriteEngine::Stoat,
                    b"ChipmunkSpriteEngine" => SpriteEngine::Chipmunk,
                    _ => return None,
                },
            ))
        })
        .collect();
    for library in program
        .libraries
        .iter_mut()
        .filter(|l| SAME.contains(&l.name.as_slice()))
    {
        library.name = b"SACT2".to_vec();
        for f in &mut library.functions {
            // Preserve the native Joypad/scroll booleans and the exact
            // integer coordinate ABI of the final view translation.
            if f.name.starts_with(b"Joypad_Get")
                || matches!(f.name.as_slice(), b"SP_TextScroll" | b"VIEW_SetOffsetPos")
            {
                continue;
            }
            // Later declarations write a truth value where the first had a number.
            for (_, kind) in &mut f.arguments {
                *kind = match *kind {
                    47 => 10,
                    51 => 18,
                    kind => kind,
                };
            }
            if f.return_kind == 47 {
                f.return_kind = 10;
            }
        }
    }
    engines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ain::{HllFunction, Library};

    #[test]
    fn later_engines_answer_to_the_first_name() {
        let f = |name: &str, return_kind, kinds: &[i32]| HllFunction {
            name: name.into(),
            return_kind,
            arguments: kinds.iter().map(|k| (vec![], *k)).collect(),
        };
        let library = |name: &str| Library {
            name: name.into(),
            functions: vec![
                f("SP_SetShow", 47, &[10, 47]),
                f("Joypad_GetDigitalStickStatus", 47, &[10, 51]),
            ],
        };
        let mut p = Program {
            libraries: vec![
                library("StoatSpriteEngine"),
                library("File"),
                library("ChipmunkSpriteEngine"),
                library("SACT2"),
            ],
            ..Default::default()
        };
        assert_eq!(
            unify(&mut p),
            SpriteLibraries::from([(0, SpriteEngine::Stoat), (2, SpriteEngine::Chipmunk)])
        );
        let kinds = |l: usize, f: usize| {
            let f = &p.libraries[l].functions[f];
            (
                f.return_kind,
                f.arguments.iter().map(|a| a.1).collect::<Vec<_>>(),
            )
        };
        assert_eq!(p.libraries[0].name, b"SACT2");
        assert_eq!(
            (kinds(0, 0), kinds(0, 1)),
            ((10, vec![10, 10]), (47, vec![10, 51]))
        );
        assert_eq!(
            (p.libraries[1].name.as_slice(), kinds(1, 0)),
            (&b"File"[..], (47, vec![10, 47]))
        );
    }
}
