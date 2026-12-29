// SPDX-License-Identifier: MPL-2.0
//! Type trees of MonoBehaviour scripts derived from managed metadata, for
//! player files built without trees whose scripts never occur in a bundle.
//! The assemblies are ECMA-335 images (for IL2CPP players, metadata-only
//! assemblies regenerated from `global-metadata.dat`); no code runs.
//!
//! Unity's serializer rules applied: instance fields that are public or
//! carry `[SerializeField]`/`[SerializeReference]`, are not literal,
//! read-only or `[NonSerialized]`; primitives (1- and 2-byte ones aligned),
//! strings, enums by their underlying type, `UnityEngine.Object` references
//! as PPtrs, `T[]`/`List<T>` as aligned arrays, `[Serializable]` classes and
//! structs inline (generic arguments substituted), `[SerializeReference]`
//! fields as reference ids with the object's `references` registry
//! appended, a depth limit of 10. Unity value types (vectors, curves,
//! gradients, events, …) reuse subtrees found in the [`TreeRegistry`].
use crate::typetree::{TypeNode, TypeTree};
use crate::TreeRegistry;
use anyhow::{bail, Context, Result};
use crysirror_dotnet::{table, Assembly, Token};
use std::collections::HashMap;

#[cfg(feature = "il2cpp-guest")]
pub(crate) mod guest;

const MAX_DEPTH: usize = 10;
const ALIGN: u32 = 0x4000;

/// A resolved field type.
#[derive(Clone, Debug, PartialEq)]
enum Ty {
    Prim(&'static str, bool),
    String,
    Named { asm: usize, row: u32, args: Vec<Ty> },
    /// A type the assemblies do not define (BCL or missing reference).
    External(String),
    Array(Box<Ty>),
    Var(u32),
    Unsupported,
}

pub struct Generator<'a> {
    #[cfg(feature = "il2cpp-guest")]
    reflected: Vec<guest::Class>,
    asms: Vec<Assembly>,
    by_name: HashMap<String, (usize, u32)>,
    /// Attribute type names per (assembly, field row).
    field_attrs: Vec<HashMap<u32, Vec<String>>>,
    harvested: HashMap<String, Vec<TypeNode>>,
    _registry: &'a TreeRegistry,
    /// Per assembly: a class-library image (`mscorlib`, `System*`, …) whose
    /// types Unity never serializes inline, `[Serializable]` or not.
    framework: Vec<bool>,
    /// Unity 2020.1+ serializes closed generic classes and structs; earlier
    /// players skip every generic instance field except `List<T>`.
    generic_instances: bool,
    /// Declared types of `[SerializeReference]` fields met so far.
    referenced: std::cell::RefCell<std::collections::HashSet<Referenced>>,
    /// Unity 2021.2+ identifies references by a 64-bit `rid`; earlier
    /// players number them with a 32-bit `id`.
    stable_references: bool,
}

/// The declared type of a `[SerializeReference]` field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Referenced {
    Type(usize, u32),
    /// `object`, or a type outside the player's assemblies.
    Any,
}

fn prim(t: &str) -> Option<(&'static str, bool)> {
    Some(match t {
        "System.Boolean" => ("bool", true),
        "System.Char" => ("UInt16", true),
        "System.SByte" => ("SInt8", true),
        "System.Byte" => ("UInt8", true),
        "System.Int16" => ("SInt16", true),
        "System.UInt16" => ("UInt16", true),
        "System.Int32" => ("int", false),
        "System.UInt32" => ("unsigned int", false),
        "System.Int64" => ("SInt64", false),
        "System.UInt64" => ("UInt64", false),
        "System.Single" => ("float", false),
        "System.Double" => ("double", false),
        _ => return None,
    })
}

/// Remember the node lists of the engine types inside a class tree. The
/// first list of a type wins.
fn harvest(harvested: &mut HashMap<String, Vec<TypeNode>>, tree: &TypeTree) {
    for (i, n) in tree.nodes.iter().enumerate() {
        if i == 0 || harvested.contains_key(&n.type_name) {
            continue;
        }
        let end = (i + 1..tree.nodes.len()).find(|&j| tree.nodes[j].level <= n.level).unwrap_or(tree.nodes.len());
        // Containers (a single array child) are not the type itself.
        let children = &tree.nodes[i + 1..end];
        if n.is_array || (children.first().is_some_and(|c| c.is_array)
            && children[1..].iter().all(|c| c.level > children[0].level)) {
            continue;
        }
        // ColorRGBA names both Color (floats) and Color32 (packed uint).
        if n.type_name == "ColorRGBA" && children.first().is_some_and(|c| c.name == "rgba") {
            continue;
        }
        // AnimationCurve also names the vector/quaternion curves of
        // clips; scripts serialize float keyframes.
        if n.type_name == "AnimationCurve" && tree.nodes[i..end].iter().any(|k| k.name == "value" && k.type_name != "float") {
            continue;
        }
        harvested.insert(n.type_name.clone(), tree.nodes[i..end].to_vec());
    }
}

/// Unity tree type names of engine value types by C# name.
fn unity_value(t: &str) -> Option<&'static str> {
    Some(match t {
        "UnityEngine.Vector2" => "Vector2f",
        "UnityEngine.Vector3" => "Vector3f",
        "UnityEngine.Vector4" => "Vector4f",
        "UnityEngine.Quaternion" => "Quaternionf",
        "UnityEngine.Color" => "ColorRGBA",
        "UnityEngine.Rect" => "Rectf",
        "UnityEngine.Bounds" => "AABB",
        "UnityEngine.Matrix4x4" => "Matrix4x4f",
        "UnityEngine.LayerMask" => "BitField",
        "UnityEngine.Vector2Int" => "int2_storage",
        "UnityEngine.Vector3Int" => "int3_storage",
        "UnityEngine.BoundsInt" => "BoundsInt",
        "UnityEngine.RectInt" => "RectInt",
        "UnityEngine.Hash128" => "Hash128",
        "UnityEngine.AnimationCurve" => "AnimationCurve",
        "UnityEngine.Gradient" => "Gradient",
        "UnityEngine.RectOffset" => "RectOffset",
        "UnityEngine.GUIStyle" => "GUIStyle",
        "UnityEngine.RenderingLayerMask" => "RenderingLayerMask",
        _ => return None,
    })
}

impl<'a> Generator<'a> {
    pub fn new(asms: Vec<Assembly>, registry: &'a TreeRegistry) -> Result<Self> {
        let mut by_name = HashMap::new();
        let mut field_attrs = Vec::new();
        for (i, a) in asms.iter().enumerate() {
            for r in 1..=a.rows(table::TYPE_DEF) {
                by_name.entry(a.type_name(Token { table: table::TYPE_DEF, row: r })?).or_insert((i, r));
            }
            let mut attrs: HashMap<u32, Vec<String>> = HashMap::new();
            for r in 1..=a.rows(0x0C) {
                let parent = Token::from_u32(a.cell(0x0C, r, 0)?);
                if parent.table != table::FIELD {
                    continue;
                }
                let ctor = Token::from_u32(a.cell(0x0C, r, 1)?);
                let owner = match ctor.table {
                    table::MEMBER_REF => Token::from_u32(a.cell(table::MEMBER_REF, ctor.row, 0)?),
                    table::METHOD_DEF => Token { table: table::TYPE_DEF, row: a.method_owner(ctor.row)? },
                    _ => continue,
                };
                if let Ok(name) = a.type_name(owner) {
                    attrs.entry(parent.row).or_default().push(name);
                }
            }
            field_attrs.push(attrs);
        }
        let mut harvested = HashMap::new();
        for tree in registry.trees() {
            harvest(&mut harvested, tree);
        }
        let framework = vec![false; asms.len()];
        Ok(Self {
            #[cfg(feature = "il2cpp-guest")]
            reflected: Vec::new(),
            asms, by_name, field_attrs, harvested, _registry: registry, framework, generic_instances: true,
            referenced: Default::default(), stable_references: true })
    }

    fn name_of(&self, asm: usize, row: u32) -> String {
        #[cfg(feature = "il2cpp-guest")]
        if asm == guest::IMAGE {
            return self.reflected[row as usize].name.clone();
        }
        self.asms[asm].type_name(Token { table: table::TYPE_DEF, row }).unwrap_or_default()
    }

    fn base_of(&self, asm: usize, row: u32) -> Result<Option<Ty>> {
        #[cfg(feature = "il2cpp-guest")]
        if asm == guest::IMAGE {
            return Ok(self.reflected[row as usize].base.clone());
        }
        let t = Token::from_u32(self.asms[asm].cell(table::TYPE_DEF, row, 3)?);
        if t.row == 0 {
            return Ok(None);
        }
        Ok(Some(self.token_ty(asm, t, &[])?))
    }

    fn token_ty(&self, asm: usize, t: Token, args: &[Ty]) -> Result<Ty> {
        let a = &self.asms[asm];
        match t.table {
            table::TYPE_DEF => Ok(Ty::Named { asm, row: t.row, args: Vec::new() }),
            table::TYPE_REF => {
                let name = a.type_name(t)?;
                if let Some(p) = prim(&name) {
                    return Ok(Ty::Prim(p.0, p.1));
                }
                if name == "System.String" {
                    return Ok(Ty::String);
                }
                Ok(match self.by_name.get(&name) {
                    Some(&(asm, row)) => Ty::Named { asm, row, args: Vec::new() },
                    None => Ty::External(name),
                })
            }
            table::TYPE_SPEC => {
                let sig = a.blob(a.cell(table::TYPE_SPEC, t.row, 0)?)?;
                let mut o = 0;
                self.sig_ty(asm, sig, &mut o, args)
            }
            _ => bail!("type token table {:#x}", t.table),
        }
    }

    fn sig_ty(&self, asm: usize, s: &[u8], o: &mut usize, args: &[Ty]) -> Result<Ty> {
        let e = *s.get(*o).context("signature")?;
        *o += 1;
        let coded = |o: &mut usize| -> Result<Token> {
            let v = crysirror_dotnet::compressed(s, o)?;
            let table = [table::TYPE_DEF, table::TYPE_REF, table::TYPE_SPEC][(v & 3) as usize % 3];
            Ok(Token { table, row: v >> 2 })
        };
        Ok(match e {
            0x02 => Ty::Prim("bool", true),
            0x03 => Ty::Prim("UInt16", true),
            0x04 => Ty::Prim("SInt8", true),
            0x05 => Ty::Prim("UInt8", true),
            0x06 => Ty::Prim("SInt16", true),
            0x07 => Ty::Prim("UInt16", true),
            0x08 => Ty::Prim("int", false),
            0x09 => Ty::Prim("unsigned int", false),
            0x0a => Ty::Prim("SInt64", false),
            0x0b => Ty::Prim("UInt64", false),
            0x0c => Ty::Prim("float", false),
            0x0d => Ty::Prim("double", false),
            0x0e => Ty::String,
            0x11 | 0x12 => {
                let t = coded(o)?;
                self.token_ty(asm, t, args)?
            }
            0x1d => Ty::Array(Box::new(self.sig_ty(asm, s, o, args)?)),
            0x13 => {
                let n = crysirror_dotnet::compressed(s, o)?;
                args.get(n as usize).cloned().unwrap_or(Ty::Var(n))
            }
            0x15 => {
                *o += 1; // CLASS / VALUETYPE
                let t = coded(o)?;
                let base = self.token_ty(asm, t, args)?;
                let n = crysirror_dotnet::compressed(s, o)?;
                let mut targs = Vec::new();
                for _ in 0..n {
                    targs.push(self.sig_ty(asm, s, o, args)?);
                }
                if self.full_name(&base) == "System.Collections.Generic.List`1" && targs.len() == 1 {
                    return Ok(Ty::Array(Box::new(targs.remove(0))));
                }
                match base {
                    Ty::Named { asm, row, .. } => Ty::Named { asm, row, args: targs },
                    Ty::External(name) => Ty::External(format!("{name}<…>")),
                    other => other,
                }
            }
            0x1f | 0x20 => {
                coded(o)?;
                self.sig_ty(asm, s, o, args)?
            }
            _ => Ty::Unsupported,
        })
    }

    fn full_name(&self, t: &Ty) -> String {
        match t {
            Ty::Named { asm, row, .. } => self.name_of(*asm, *row),
            Ty::External(n) => n.clone(),
            _ => String::new(),
        }
    }

    fn is_unity_object(&self, t: &Ty) -> Result<bool> {
        let mut cur = t.clone();
        for _ in 0..64 {
            let name = self.full_name(&cur);
            if name == "UnityEngine.Object" {
                return Ok(true);
            }
            match cur {
                Ty::Named { asm, row, .. } => match self.base_of(asm, row)? {
                    Some(b) => cur = b,
                    None => return Ok(false),
                },
                _ => return Ok(false),
            }
        }
        Ok(false)
    }

    /// Nodes of one field of type `t` at `level`.
    fn field(&self, name: &str, t: &Ty, level: u8, depth: usize, out: &mut Vec<TypeNode>, refs: &mut bool, serialize_ref: bool) -> Result<bool> {
        let node = |type_name: &str, meta: u32, is_array: bool| TypeNode { type_name: type_name.into(), name: name.into(), byte_size: -1, level, is_array, meta_flag: meta };
        if serialize_ref {
            *refs = true;
            let (id, id_name, size) = if self.stable_references { ("SInt64", "rid", 8) } else { ("int", "id", 4) };
            let mut reference = |out: &mut Vec<TypeNode>, name: &str, level: u8| {
                out.push(TypeNode { type_name: "managedReference".into(), name: name.into(), byte_size: size, level, is_array: false, meta_flag: 0 });
                out.push(TypeNode { type_name: id.into(), name: id_name.into(), byte_size: size, level: level + 1, is_array: false, meta_flag: 0 });
            };
            // A list serializes its elements as references.
            let declared = if let Ty::Array(element) = t {
                out.push(node("vector", ALIGN, false));
                out.push(TypeNode { type_name: "Array".into(), name: "Array".into(), byte_size: -1, level: level + 1, is_array: true, meta_flag: ALIGN });
                out.push(TypeNode { type_name: "int".into(), name: "size".into(), byte_size: 4, level: level + 2, is_array: false, meta_flag: 0 });
                reference(out, "data", level + 2);
                element.as_ref()
            } else {
                reference(out, name, level);
                t
            };
            self.referenced.borrow_mut().insert(match declared {
                Ty::Named { asm, row, .. } if self.name_of(*asm, *row) != "System.Object" => Referenced::Type(*asm, *row),
                _ => Referenced::Any,
            });
            return Ok(true);
        }
        match t {
            Ty::Prim(p, align) => out.push(node(p, if *align { ALIGN } else { 0 }, false)),
            Ty::String => out.push(node("string", ALIGN, false)),
            Ty::Array(e) => {
                if matches!(**e, Ty::Array(_)) {
                    return Ok(false);
                }
                let mut elem = Vec::new();
                if !self.field("data", e, level + 2, depth + 1, &mut elem, refs, false)? {
                    return Ok(false);
                }
                // Packed 1- and 2-byte elements: only the array is aligned.
                if matches!(**e, Ty::Prim(..)) || (elem.len() == 1 && elem[0].type_name != "string") {
                    elem[0].meta_flag &= !ALIGN;
                }
                out.push(node("vector", ALIGN, false));
                out.push(TypeNode { type_name: "Array".into(), name: "Array".into(), byte_size: -1, level: level + 1, is_array: true, meta_flag: ALIGN });
                out.push(TypeNode { type_name: "int".into(), name: "size".into(), byte_size: 4, level: level + 2, is_array: false, meta_flag: 0 });
                out.extend(elem);
            }
            Ty::Named { asm, row, args } => {
                let full = self.name_of(*asm, *row);
                if let Some(p) = prim(&full) {
                    out.push(node(p.0, if p.1 { ALIGN } else { 0 }, false));
                    return Ok(true);
                }
                if let Some(base) = self.base_of(*asm, *row)? {
                    if self.full_name(&base) == "System.Enum" {
                        #[cfg(feature = "il2cpp-guest")]
                        if *asm == guest::IMAGE {
                            let repr = self.reflected[*row as usize].repr.as_ref().context("missing enum storage")?;
                            return self.field(name, repr, level, depth, out, refs, false);
                        }
                        let a = &self.asms[*asm];
                        let (fields, _) = a.members(*row)?;
                        for f in fields {
                            if a.string(a.cell(table::FIELD, f, 1)?)? == "value__" {
                                let sig = a.blob(a.cell(table::FIELD, f, 2)?)?;
                                let mut o = 1;
                                return self.field(name, &self.sig_ty(*asm, sig, &mut o, &[])?, level, depth, out, refs, false);
                            }
                        }
                        out.push(node("int", 0, false));
                        return Ok(true);
                    }
                }
                // Color32 is ColorRGBA { unsigned int rgba } (the float
                // ColorRGBA belongs to Color).
                if full == "UnityEngine.Color32" {
                    out.push(node("ColorRGBA", 0, false));
                    out.push(TypeNode { type_name: "unsigned int".into(), name: "rgba".into(), byte_size: 4, level: level + 1, is_array: false, meta_flag: 0 });
                    return Ok(true);
                }
                // Color is the float ColorRGBA; the harvested name may be Color32's.
                if full == "UnityEngine.Color" {
                    out.push(node("ColorRGBA", 0, false));
                    for c in ["r", "g", "b", "a"] {
                        out.push(TypeNode { type_name: "float".into(), name: c.into(), byte_size: 4, level: level + 1, is_array: false, meta_flag: 0 });
                    }
                    return Ok(true);
                }
                // RectOffset is managed by an engine pointer. Its four native
                // padding fields are serialized inline even in stripped players
                // whose assemblies expose no serializable instance fields.
                if full == "UnityEngine.RectOffset" {
                    out.push(node("RectOffset", 0, false));
                    for side in ["m_Left", "m_Right", "m_Top", "m_Bottom"] {
                        out.push(TypeNode { type_name: "int".into(), name: side.into(), byte_size: 4,
                            level: level + 1, is_array: false, meta_flag: 0 });
                    }
                    return Ok(true);
                }
                if let Some(h) = unity_value(&full).and_then(|u| self.harvested.get(u)) {
                    self.splice(name, h, level, out);
                    return Ok(true);
                }
                if native_struct_nodes(&full, name, level, out) {
                    return Ok(true);
                }
                // GUIStyle is serialized natively; without a harvested tree
                // its 2017.4-2019.4 layout is written out here.
                if full == "UnityEngine.GUIStyle" {
                    out.push(node("GUIStyle", 0, false));
                    gui_style_nodes(level + 1, out);
                    return Ok(true);
                }
                if self.is_unity_object(t)? {
                    out.push(node(&format!("PPtr<{}>", full.rsplit(['.', '/']).next().unwrap_or(&full)), 0, false));
                    return Ok(true);
                }
                return self.inline(name, *asm, *row, args, level, depth, out, refs);
            }
            Ty::External(n) => {
                let unity = unity_value(n).map(str::to_owned).unwrap_or_else(|| n.rsplit(['.', '/']).next().unwrap_or(n).to_owned());
                match self.harvested.get(&unity) {
                    Some(h) => self.splice(name, h, level, out),
                    None => return Ok(native_struct_nodes(n, name, level, out)),
                }
            }
            Ty::Var(_) | Ty::Unsupported => return Ok(false),
        }
        Ok(true)
    }

    fn splice(&self, name: &str, h: &[TypeNode], level: u8, out: &mut Vec<TypeNode>) {
        let base = h[0].level;
        for (i, n) in h.iter().enumerate() {
            let mut n = n.clone();
            n.level = n.level - base + level;
            if i == 0 {
                n.name = name.into();
            }
            out.push(n);
        }
    }

    /// Apply the player's serializer rules: class-library types are never
    /// inlined, and generic instances only from Unity 2020.1.
    pub fn unity_rules(mut self, framework: Vec<bool>, generic_instances: bool) -> Self {
        self.framework = framework;
        self.generic_instances = generic_instances;
        self
    }

    /// Engine types no object of the player contains, from this release's
    /// class layouts.
    pub fn engine_layouts(mut self, trees: impl IntoIterator<Item = TypeTree>) -> Self {
        for tree in trees {
            harvest(&mut self.harvested, &tree);
        }
        self
    }

    /// The width of reference ids; see `stable_references`.
    pub fn stable_references(mut self, stable: bool) -> Self {
        self.stable_references = stable;
        self
    }

    /// Trees of every class a `[SerializeReference]` field of the trees
    /// generated so far can hold, including fields of those classes. Player
    /// files name such classes only inside the object data.
    pub fn reference_types(&self) -> Result<Vec<crate::typetree::RefType>> {
        let mut interfaces: HashMap<(usize, u32), Vec<Token>> = HashMap::new();
        for (asm, a) in self.asms.iter().enumerate() {
            for r in 1..=a.rows(0x09) {
                let class = a.cell(0x09, r, 0)?;
                interfaces.entry((asm, class & 0x00ff_ffff)).or_default().push(Token::from_u32(a.cell(0x09, r, 1)?));
            }
        }
        let mut done = std::collections::HashSet::new();
        let mut out = Vec::new();
        loop {
            let declared = self.referenced.borrow().clone();
            let before = done.len();
            for (asm, a) in self.asms.iter().enumerate() {
                if declared.is_empty() || self.framework.get(asm).copied().unwrap_or(false) {
                    continue;
                }
                for row in 1..=a.rows(table::TYPE_DEF) {
                    let flags = a.cell(table::TYPE_DEF, row, 0)?;
                    // Interface 0x20, abstract 0x80, serializable 0x2000.
                    if flags & 0xa0 != 0 || flags & 0x2000 == 0 || done.contains(&(asm, row)) {
                        continue;
                    }
                    let full = self.name_of(asm, row);
                    if full.contains('`')
                        || !(declared.contains(&Referenced::Any) || self.holds(&declared, &interfaces, asm, row, 0)?)
                        || self.is_unity_object(&Ty::Named { asm, row, args: Vec::new() })?
                    {
                        continue;
                    }
                    done.insert((asm, row));
                    let mut nodes = vec![TypeNode { type_name: full.clone(), name: "Base".into(), byte_size: -1, level: 0, is_array: false, meta_flag: 0 }];
                    self.members(asm, row, &[], 1, 0, &mut nodes, &mut false)?;
                    let (namespace, class) = match full.find('/').map_or(full.rfind('.'), |nested| full[..nested].rfind('.')) {
                        Some(dot) => (full[..dot].to_owned(), full[dot + 1..].to_owned()),
                        None => (String::new(), full),
                    };
                    out.push(crate::typetree::RefType { class, namespace, assembly: a.string(a.cell(0x20, 1, 7)?)?.to_owned(), tree: std::sync::Arc::new(TypeTree { nodes }) });
                }
            }
            if done.len() == before && *self.referenced.borrow() == declared {
                return Ok(out);
            }
        }
    }

    /// Whether a declared reference type is this class, a base or an interface.
    fn holds(
        &self, declared: &std::collections::HashSet<Referenced>, interfaces: &HashMap<(usize, u32), Vec<Token>>,
        asm: usize, row: u32, depth: usize,
    ) -> Result<bool> {
        if declared.contains(&Referenced::Type(asm, row)) {
            return Ok(true);
        }
        if depth > 64 {
            return Ok(false);
        }
        for &token in interfaces.get(&(asm, row)).map_or(&[][..], Vec::as_slice) {
            if let Ty::Named { asm, row, .. } = self.token_ty(asm, token, &[])?
                && self.holds(declared, interfaces, asm, row, depth + 1)?
            {
                return Ok(true);
            }
        }
        Ok(match self.base_of(asm, row)? {
            Some(Ty::Named { asm, row, .. }) => self.holds(declared, interfaces, asm, row, depth + 1)?,
            _ => false,
        })
    }

    /// A `[Serializable]` class/struct written inline.
    #[allow(clippy::too_many_arguments)]
    fn inline(&self, name: &str, asm: usize, row: u32, args: &[Ty], level: u8, depth: usize, out: &mut Vec<TypeNode>, refs: &mut bool) -> Result<bool> {
        if depth >= MAX_DEPTH {
            return Ok(false);
        }
        if self.framework.get(asm).copied().unwrap_or(false) || (!args.is_empty() && !self.generic_instances) {
            return Ok(false);
        }
        let flags = match asm {
            #[cfg(feature = "il2cpp-guest")]
            guest::IMAGE => self.reflected[row as usize].flags,
            _ => self.asms[asm].cell(table::TYPE_DEF, row, 0)?,
        };
        // Interface 0x20, abstract 0x80, serializable 0x2000.
        if flags & 0x20 != 0 || flags & 0x80 != 0 || flags & 0x2000 == 0 {
            return Ok(false);
        }
        out.push(TypeNode { type_name: self.name_of(asm, row).rsplit(['.', '/']).next().unwrap_or("").to_owned(), name: name.into(), byte_size: -1, level, is_array: false, meta_flag: 0 });
        self.members(asm, row, args, level + 1, depth + 1, out, refs)?;
        Ok(true)
    }

    /// Serialized fields of a type and its bases (bases first), up to the
    /// Unity base classes.
    #[allow(clippy::too_many_arguments)]
    fn members(&self, asm: usize, row: u32, args: &[Ty], level: u8, depth: usize, out: &mut Vec<TypeNode>, refs: &mut bool) -> Result<()> {
        if let Some(base) = self.base_of(asm, row)? {
            if let Ty::Named { asm: ba, row: br, args: bargs } = &base {
                let bname = self.name_of(*ba, *br);
                if !matches!(bname.as_str(), "UnityEngine.MonoBehaviour" | "UnityEngine.ScriptableObject" | "UnityEngine.Behaviour" | "UnityEngine.Component" | "UnityEngine.Object" | "System.Object" | "System.ValueType") {
                    let bargs: Vec<Ty> = bargs.iter().map(|t| match t {
                        Ty::Var(n) => args.get(*n as usize).cloned().unwrap_or(Ty::Var(*n)),
                        o => o.clone(),
                    }).collect();
                    self.members(*ba, *br, &bargs, level, depth, out, refs)?;
                }
            }
        }
        #[cfg(feature = "il2cpp-guest")]
        if asm == guest::IMAGE {
            for (name, field) in &self.reflected[row as usize].fields {
                let mark = out.len();
                if !self.field(name, field, level, depth, out, refs, self.reflected[row as usize].references.contains(name))? {
                    out.truncate(mark);
                }
            }
            return Ok(());
        }
        let a = &self.asms[asm];
        let (fields, _) = a.members(row)?;
        for f in fields {
            let flags = a.cell(table::FIELD, f, 0)?;
            // Static 0x10, init-only 0x20, literal 0x40, not-serialized 0x80.
            if flags & (0x10 | 0x20 | 0x40 | 0x80) != 0 {
                continue;
            }
            let attrs = self.field_attrs[asm].get(&f).cloned().unwrap_or_default();
            let public = flags & 7 == 6;
            let serialize_ref = attrs.iter().any(|n| n == "UnityEngine.SerializeReference");
            if !(public || serialize_ref || attrs.iter().any(|n| n == "UnityEngine.SerializeField")) {
                continue;
            }
            let fname = a.string(a.cell(table::FIELD, f, 1)?)?.to_owned();
            let sig = a.blob(a.cell(table::FIELD, f, 2)?)?;
            let mut o = 1;
            let ty = self.sig_ty(asm, sig, &mut o, args)?;
            let mark = out.len();
            if !self.field(&fname, &ty, level, depth, out, refs, serialize_ref)? {
                out.truncate(mark);
            }
        }
        Ok(())
    }

    /// The MonoBehaviour tree of a script class (`Ns.Name`, nested
    /// `Outer/Inner`).
    pub fn mono_behaviour(&self, class: &str) -> Result<TypeTree> {
        let &(asm, row) = self.by_name.get(class).with_context(|| format!("script class {class} not in the assemblies"))?;
        let header = self.harvested.get("MonoBehaviour");
        let mut nodes = vec![TypeNode { type_name: "MonoBehaviour".into(), name: "Base".into(), byte_size: -1, level: 0, is_array: false, meta_flag: 0 }];
        let leaf = |t: &str, n: &str, l: u8, m: u32| TypeNode { type_name: t.into(), name: n.into(), byte_size: -1, level: l, is_array: false, meta_flag: m };
        let _ = header;
        nodes.push(leaf("PPtr<GameObject>", "m_GameObject", 1, 0));
        nodes.push(leaf("UInt8", "m_Enabled", 1, ALIGN));
        nodes.push(leaf("PPtr<MonoScript>", "m_Script", 1, 0));
        nodes.push(leaf("string", "m_Name", 1, ALIGN));
        let mut refs = false;
        self.members(asm, row, &[], 1, 0, &mut nodes, &mut refs)?;
        if refs {
            nodes.push(leaf("ManagedReferencesRegistry", "references", 1, 0));
        }
        Ok(TypeTree { nodes })
    }
}

/// Engine structs the native serializer writes although their managed fields
/// are private, for players none of whose engine objects contain one.
fn native_struct_nodes(full: &str, name: &str, level: u8, out: &mut Vec<TypeNode>) -> bool {
    let (ty, element, fields): (_, _, &[&str]) = match full {
        "UnityEngine.Vector2Int" => ("int2_storage", "int", &["x", "y"]),
        "UnityEngine.Vector3Int" => ("int3_storage", "int", &["x", "y", "z"]),
        "UnityEngine.Rect" => ("Rectf", "float", &["x", "y", "width", "height"]),
        "UnityEngine.LayerMask" => ("BitField", "unsigned int", &["m_Bits"]),
        "UnityEngine.RenderingLayerMask" => ("RenderingLayerMask", "unsigned int", &["m_Bits"]),
        "UnityEngine.Hash128" => ("Hash128", "UInt8", &[
            "bytes[0]", "bytes[1]", "bytes[2]", "bytes[3]", "bytes[4]", "bytes[5]", "bytes[6]", "bytes[7]",
            "bytes[8]", "bytes[9]", "bytes[10]", "bytes[11]", "bytes[12]", "bytes[13]", "bytes[14]", "bytes[15]",
        ]),
        _ => return false,
    };
    let size = if element == "UInt8" { 1 } else { 4 };
    let node = |t: &str, n: &str, l: u8, size: i32| TypeNode { type_name: t.into(), name: n.into(), byte_size: size, level: l, is_array: false, meta_flag: 0 };
    out.push(node(ty, name, level, size * fields.len() as i32));
    out.extend(fields.iter().map(|f| node(element, f, level + 1, size)));
    true
}

/// The native GUIStyle player transfer: name, eight GUIStyleStates
/// (background and text colour), four RectOffsets, font and text
/// settings. Bools are packed with alignment after `m_RichText` and
/// `m_StretchHeight`.
fn gui_style_nodes(level: u8, out: &mut Vec<TypeNode>) {
    let leaf = |t: &str, n: &str, l: u8, size: i32, m: u32| TypeNode { type_name: t.into(), name: n.into(), byte_size: size, level: l, is_array: false, meta_flag: m };
    out.push(leaf("string", "m_Name", level, -1, ALIGN));
    for state in ["m_Normal", "m_Hover", "m_Active", "m_Focused", "m_OnNormal", "m_OnHover", "m_OnActive", "m_OnFocused"] {
        out.push(leaf("GUIStyleState", state, level, -1, 0));
        out.push(leaf("PPtr<Texture2D>", "m_Background", level + 1, 12, 0));
        out.push(leaf("ColorRGBA", "m_TextColor", level + 1, 16, 0));
        for c in ["r", "g", "b", "a"] {
            out.push(leaf("float", c, level + 2, 4, 0));
        }
    }
    for offset in ["m_Border", "m_Margin", "m_Padding", "m_Overflow"] {
        out.push(leaf("RectOffset", offset, level, -1, 0));
        for side in ["m_Left", "m_Right", "m_Top", "m_Bottom"] {
            out.push(leaf("int", side, level + 1, 4, 0));
        }
    }
    out.push(leaf("PPtr<Font>", "m_Font", level, 12, 0));
    for n in ["m_FontSize", "m_FontStyle", "m_Alignment"] {
        out.push(leaf("int", n, level, 4, 0));
    }
    out.push(leaf("bool", "m_WordWrap", level, 1, 0));
    out.push(leaf("bool", "m_RichText", level, 1, ALIGN));
    for n in ["m_TextClipping", "m_ImagePosition"] {
        out.push(leaf("int", n, level, 4, 0));
    }
    out.push(leaf("Vector2f", "m_ContentOffset", level, 8, 0));
    for c in ["x", "y"] {
        out.push(leaf("float", c, level + 1, 4, 0));
    }
    for n in ["m_FixedWidth", "m_FixedHeight"] {
        out.push(leaf("float", n, level, 4, 0));
    }
    out.push(leaf("bool", "m_StretchWidth", level, 1, 0));
    out.push(leaf("bool", "m_StretchHeight", level, 1, ALIGN));
}

#[test]
fn harvest_leaf_next_to_array_and_struct_starting_with_array() -> Result<()> {
    let node = |ty: &str, level| TypeNode {
        type_name: ty.into(), name: ty.into(), byte_size: -1,
        level, is_array: ty == "Array", meta_flag: 0,
    };
    let mut registry = TreeRegistry::default();
    registry.by_class.insert(1, std::sync::Arc::new(TypeTree { nodes: vec![
        node("Root", 0), node("Leaf", 1), node("Array", 1),
        node("Container", 1), node("Array", 2), node("size", 3),
        node("Record", 1), node("Array", 2), node("size", 3), node("Tail", 2),
    ] }));
    let g = Generator::new(Vec::new(), &registry)?;
    assert_eq!(g.harvested["Leaf"].len(), 1);
    assert!(!g.harvested.contains_key("Container"));
    assert_eq!(g.harvested["Record"].len(), 4);
    assert_eq!(g.harvested["Tail"].len(), 1);
    Ok(())
}
