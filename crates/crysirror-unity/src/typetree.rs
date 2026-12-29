// SPDX-License-Identifier: MPL-2.0
//! Unity recursive and blob type trees and a generic
//! decoder of objects under them, producing [`managed::Fields`].
//!
//! Blob: i32 node count, i32 string buffer size, nodes `{u16 version, u8
//! level, u8 type flags (1 = array), u32 type string offset, u32 name string
//! offset, i32 byte size, i32 index, u32 meta flags[, u64 ref type hash
//! (format ≥ 19)]}`, the local string buffer. Offsets with bit 31 set name
//! Unity's common string table. Meta flag 0x4000 aligns the stream to 4
//! bytes after the field.
mod shader_name;
pub(crate) use shader_name::ShaderName;
use crate::managed::{Fields, Value};
use crate::Reader;
use anyhow::{bail, ensure, Context, Result};

/// Unity's `CommonString` buffer (offsets with bit 31 set).
const COMMON: &str = "AABB\0AnimationClip\0AnimationCurve\0AnimationState\0Array\0Base\0BitField\0bitset\0bool\0char\0ColorRGBA\0Component\0data\0deque\0double\0dynamic_array\0FastPropertyName\0first\0float\0Font\0GameObject\0Generic Mono\0GradientNEW\0GUID\0GUIStyle\0int\0list\0long long\0map\0Matrix4x4f\0MdFour\0MonoBehaviour\0MonoScript\0m_ByteSize\0m_Curve\0m_EditorClassIdentifier\0m_EditorHideFlags\0m_Enabled\0m_ExtensionPtr\0m_GameObject\0m_Index\0m_IsArray\0m_IsStatic\0m_MetaFlag\0m_Name\0m_ObjectHideFlags\0m_PrefabInternal\0m_PrefabParentObject\0m_Script\0m_StaticEditorFlags\0m_Type\0m_Version\0Object\0pair\0PPtr<Component>\0PPtr<GameObject>\0PPtr<Material>\0PPtr<MonoBehaviour>\0PPtr<MonoScript>\0PPtr<Object>\0PPtr<Prefab>\0PPtr<Sprite>\0PPtr<TextAsset>\0PPtr<Texture>\0PPtr<Texture2D>\0PPtr<Transform>\0Prefab\0Quaternionf\0Rectf\0RectInt\0RectOffset\0second\0set\0short\0size\0SInt16\0SInt32\0SInt64\0SInt8\0staticvector\0string\0TextAsset\0TextMesh\0Texture\0Texture2D\0Transform\0TypelessData\0UInt16\0UInt32\0UInt64\0UInt8\0unsigned int\0unsigned long long\0unsigned short\0vector\0Vector2f\0Vector3f\0Vector4f\0m_ScriptingClassIdentifier\0Gradient\0Type*\0int2_storage\0int3_storage\0BoundsInt\0m_CorrespondingSourceObject\0m_PrefabInstance\0m_PrefabAsset\0FileSize\0Hash128\0RenderingLayerMask\0fixed_array\0EntityId\0LoadableObjectId\0LoadableSceneId\0";

/// Bound of nodes in one type tree.
const MAX_NODES: usize = 1 << 20;
/// Bound of decoded array elements (per array).
const MAX_ELEMENTS: usize = 1 << 28;

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct TypeNode {
    pub type_name: String,
    pub name: String,
    pub byte_size: i32,
    pub level: u8,
    pub is_array: bool,
    pub meta_flag: u32,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TypeTree {
    pub nodes: Vec<TypeNode>,
}

fn string_at(local: &[u8], offset: u32) -> Result<String> {
    let (buf, at) = if offset & 0x8000_0000 != 0 { (COMMON.as_bytes(), (offset & 0x7fff_ffff) as usize) } else { (local, offset as usize) };
    ensure!(at < buf.len(), "type tree string offset {offset:#x} outside the table");
    // Common offsets must start a string.
    ensure!(offset & 0x8000_0000 == 0 || at == 0 || buf[at - 1] == 0, "type tree common string offset {at} is not a string start");
    let end = buf[at..].iter().position(|c| *c == 0).context("unterminated type tree string")?;
    Ok(String::from_utf8_lossy(&buf[at..at + end]).into_owned())
}

impl TypeTree {
    /// Recursive formats encode the tree as a preorder traversal with inline strings
    /// and a child count on each node.
    pub(crate) fn read_legacy(r: &mut Reader, node_budget: &mut usize) -> Result<Self> {
        fn read_node(
            r: &mut Reader,
            nodes: &mut Vec<TypeNode>,
            node_budget: &mut usize,
            level: u8,
        ) -> Result<()> {
            ensure!(level < 64, "Unity recursive type tree depth limit");
            ensure!(*node_budget > 0, "Unity recursive type tree node limit");
            *node_budget -= 1;
            let type_name = r.cstring()?;
            let name = r.cstring()?;
            let byte_size = r.i32()?;
            let _index = r.i32()?;
            let flags = r.u32()?;
            let _version = r.i32()?;
            let meta_flag = r.u32()?;
            let children = r.count(26)?;
            ensure!(children <= *node_budget, "Unity recursive type tree node limit");
            nodes.push(TypeNode {
                type_name,
                name,
                byte_size,
                level,
                is_array: flags & 1 != 0,
                meta_flag,
            });
            for _ in 0..children {
                read_node(r, nodes, node_budget, level + 1)?;
            }
            Ok(())
        }

        let mut nodes = Vec::new();
        read_node(r, &mut nodes, node_budget, 0)?;
        Ok(Self { nodes })
    }

    /// The blob layout at the reader (format ≥ 12).
    pub fn read_blob(r: &mut Reader, format: u32) -> Result<Self> {
        Self::read_blob_nodes(r, format, None)
    }

    pub(crate) fn read_blob_nodes(
        r: &mut Reader,
        format: u32,
        mut subtree_indices: Option<&mut Vec<Option<usize>>>,
    ) -> Result<Self> {
        let count = r.count(24)?;
        ensure!(count <= MAX_NODES, "type tree node limit");
        let strings = r.count(1)?;
        let node_size = if format >= 19 { 32 } else { 24 };
        let raw = r.take(count * node_size)?;
        let local = r.take(strings)?;
        let mut nodes = Vec::with_capacity(count);
        for c in raw.chunks_exact(node_size) {
            let u32_at = |i: usize| u32::from_le_bytes(c[i..i + 4].try_into().unwrap());
            if let Some(indices) = subtree_indices.as_mut() {
                let index = if format >= 32 && c[3] & 32 != 0 {
                    Some(usize::try_from(u64::from_le_bytes(c[24..32].try_into()?))?)
                } else {
                    None
                };
                indices.push(index);
            }
            nodes.push(TypeNode {
                level: c[2],
                is_array: c[3] & 1 != 0,
                type_name: string_at(local, u32_at(4))?,
                name: string_at(local, u32_at(8))?,
                byte_size: u32_at(12) as i32,
                meta_flag: u32_at(20),
            });
        }
        ensure!(nodes.first().is_some_and(|n| n.level == 0), "type tree without a root");
        Ok(Self { nodes })
    }

    /// Index after the subtree of `i`.
    fn end(&self, i: usize) -> usize {
        let level = self.nodes[i].level;
        let mut j = i + 1;
        while j < self.nodes.len() && self.nodes[j].level > level {
            j += 1;
        }
        j
    }

    fn children(&self, i: usize) -> Vec<usize> {
        let (level, end) = (self.nodes[i].level, self.end(i));
        (i + 1..end).filter(|&j| self.nodes[j].level == level + 1).collect()
    }

    /// Decode a whole object.
    pub fn decode(&self, bytes: &[u8]) -> Result<Fields> {
        self.decode_with(bytes, &[])
    }

    /// Decode a whole object; `refs` are the file's reference types
    /// (`[SerializeReference]` data of a `ManagedReferencesRegistry`).
    pub fn decode_with(&self, bytes: &[u8], refs: &[RefType]) -> Result<Fields> {
        self.decode_reader(Reader::new(bytes), refs, false)
    }

    pub(crate) fn decode_legacy(&self, bytes: &[u8], big_endian: bool) -> Result<Fields> {
        self.decode_reader(Reader::with_byte_order(bytes, big_endian), &[], true)
    }

    fn decode_reader(&self, mut r: Reader, refs: &[RefType], legacy: bool) -> Result<Fields> {
        let length = r.remaining();
        let v = self.value(&mut r, 0, refs, legacy)?;
        ensure!(r.remaining() == 0, "type tree {} left {} of {} bytes", self.nodes[0].type_name, r.remaining(), length);
        match v {
            Value::Struct(f) => Ok(f),
            other => Ok(Fields(vec![(self.nodes[0].name.clone(), other)])),
        }
    }

    fn value(&self, r: &mut Reader, i: usize, refs: &[RefType], legacy: bool) -> Result<Value> {
        let n = &self.nodes[i];
        let v = if n.is_array && !(legacy && n.type_name == "TypelessData") {
            self.array(r, i, refs, legacy)?
        } else {
            match n.type_name.as_str() {
                "bool" => Value::Bool(r.u8()? != 0),
                "SInt8" => Value::Int(i64::from(r.u8()? as i8)),
                "UInt8" | "char" => Value::Int(i64::from(r.u8()?)),
                "SInt16" | "short" => Value::Int(i64::from(r.i16()?)),
                "UInt16" | "unsigned short" => Value::Int(i64::from(r.u16()?)),
                "BitField" if legacy && n.byte_size == 2 => Value::Int(i64::from(r.u16()?)),
                "SInt32" | "int" | "Type*" => Value::Int(i64::from(r.i32()?)),
                "UInt32" | "unsigned int" => Value::Int(i64::from(r.u32()?)),
                "SInt64" | "long long" | "FileSize" => Value::Int(r.i64()?),
                "UInt64" | "unsigned long long" => Value::Int(r.i64()?),
                "float" => Value::Float(f64::from(r.f32()?)),
                "double" => Value::Float(r.f64()?),
                // PropertyName is a `string` node holding an `int id` in
                // release data; it decodes as that struct below.
                "string" if self.children(i).iter().all(|&k| self.nodes[k].is_array) => {
                    let len = r.count(1)?;
                    let raw = r.take(len)?;
                    // Binary TextAsset payloads are stored as strings.
                    let v = match std::str::from_utf8(raw) {
                        Ok(s) => Value::String(s.to_owned()),
                        Err(_) => Value::Bytes(raw.to_vec()),
                    };
                    if !legacy || self.children(i).iter().any(|&k| self.nodes[k].meta_flag & 0x4000 != 0) {
                        r.align()?;
                    }
                    v
                }
                "TypelessData" => {
                    let len = r.count(1)?;
                    Value::Bytes(r.take(len)?.to_vec())
                }
                "ManagedReferencesRegistry" => registry(r, refs)?,
                // A named wrapper keeps the id apart from inline data.
                "managedReference" => {
                    let [id] = self.children(i)[..] else { anyhow::bail!("managed reference without one id") };
                    Value::Struct(Fields(vec![(MANAGED_REFERENCE.into(), self.value(r, id, refs, legacy)?)]))
                }
                t if t.starts_with("PPtr<") => {
                    Value::PPtr(if legacy { r.pptr()? } else { r.pptr64()? })
                }
                _ => {
                    let kids = self.children(i);
                    // vector/map/set/staticvector wrap one array child.
                    if kids.len() == 1 && self.nodes[kids[0]].is_array {
                        self.value(r, kids[0], refs, legacy)?
                    } else if legacy && kids.is_empty() && n.byte_size > 0 {
                        Value::Bytes(r.take(n.byte_size as usize)?.to_vec())
                    } else {
                        let mut f = Vec::with_capacity(kids.len());
                        for k in kids {
                            f.push((self.nodes[k].name.clone(), self.value(r, k, refs, legacy)?));
                        }
                        Value::Struct(Fields(f))
                    }
                }
            }
        };
        if n.meta_flag & 0x4000 != 0 {
            r.align()?;
        }
        Ok(v)
    }

    fn array(&self, r: &mut Reader, i: usize, refs: &[RefType], legacy: bool) -> Result<Value> {
        let kids = self.children(i);
        ensure!(kids.len() == 2, "type tree array {} without size and data", self.nodes[i].name);
        let n = r.i32()?;
        ensure!(n >= 0 && (n as usize) <= MAX_ELEMENTS, "type tree array size {n}");
        let n = n as usize;
        let elem = &self.nodes[kids[1]];
        let simple = self.end(kids[1]) == kids[1] + 1 && elem.meta_flag & 0x4000 == 0;
        if simple {
            match elem.type_name.as_str() {
                "UInt8" | "SInt8" | "char" => return Ok(Value::Bytes(r.take(n)?.to_vec())),
                "float" => {
                    ensure!(n * 4 <= r.remaining(), "type tree float array exceeds the object");
                    let mut out = Vec::with_capacity(n);
                    for _ in 0..n {
                        out.push(r.f32()?);
                    }
                    return Ok(Value::Floats(out));
                }
                _ => {}
            }
        }
        if elem.byte_size > 0 {
            ensure!(n.saturating_mul(elem.byte_size as usize) <= r.remaining(), "type tree array {} exceeds the object", self.nodes[i].name);
        }
        let mut out = Vec::with_capacity(n.min(1 << 16));
        for _ in 0..n {
            out.push(self.value(r, kids[1], refs, legacy)?);
        }
        Ok(Value::Array(out))
    }
}

/// The only field of a decoded `[SerializeReference]` value: its id in the
/// object's `references` registry.
pub(crate) const MANAGED_REFERENCE: &str = "managed reference";

/// A format ≥ 20 reference type: the managed class and its type tree.
#[derive(Clone, Debug, PartialEq)]
pub struct RefType {
    pub class: String,
    pub namespace: String,
    pub assembly: String,
    pub tree: std::sync::Arc<TypeTree>,
}

/// Structured lookup request for stripped players. The caller may be able
/// to reflect this concrete type from the loaded managed image.
#[derive(Debug)]
pub(crate) struct MissingReference {
    pub class: String,
    pub namespace: String,
    pub assembly: String,
}

impl std::fmt::Display for MissingReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SerializeReference type {}.{} ({}) has no type tree", self.namespace, self.class, self.assembly)
    }
}

impl std::error::Error for MissingReference {}

fn aligned_string(r: &mut Reader) -> Result<String> {
    let len = r.count(1)?;
    let s = String::from_utf8_lossy(r.take(len)?).into_owned();
    r.align()?;
    Ok(s)
}

/// `ManagedReferencesRegistry` (version 2): i32 version, i32 count, then
/// per object `{i64 rid, aligned strings class/namespace/assembly, the data
/// under that reference type's tree}`. Version 1 lists objects until the
/// `Terminus` sentinel type.
fn registry(r: &mut Reader, refs: &[RefType]) -> Result<Value> {
    let version = r.i32()?;
    let mut out = Vec::new();
    let mut entry = |r: &mut Reader, rid: Option<i64>| -> Result<bool> {
        let class = aligned_string(r)?;
        let namespace = aligned_string(r)?;
        let assembly = aligned_string(r)?;
        if class == "Terminus" && namespace == "UnityEngine.DMAT" && assembly == "FAKE_ASM" {
            return Ok(false);
        }
        let data = if class.is_empty() && namespace.is_empty() && assembly.is_empty() {
            Value::Struct(Fields::default())
        } else {
            let t = refs
                .iter()
                .find(|t| t.class == class && t.namespace == namespace && t.assembly == assembly)
                .ok_or_else(|| MissingReference {
                    class: class.clone(), namespace: namespace.clone(), assembly: assembly.clone()
                })?;
            let mut fields = Vec::new();
            for k in t.tree.children(0) {
                fields.push((t.tree.nodes[k].name.clone(), t.tree.value(r, k, refs, false)?));
            }
            Value::Struct(Fields(fields))
        };
        out.push(Value::Struct(Fields(vec![
            ("rid".into(), Value::Int(rid.unwrap_or(out.len() as i64))),
            ("class".into(), Value::String(if namespace.is_empty() { class } else { format!("{namespace}.{class}") })),
            ("assembly".into(), Value::String(assembly)),
            ("data".into(), data),
        ])));
        Ok(true)
    };
    if version == 1 {
        while entry(r, None)? {}
    } else {
        let n = r.count(8)?;
        for _ in 0..n {
            let rid = r.i64()?;
            entry(r, Some(rid))?;
        }
    }
    Ok(Value::Struct(Fields(vec![("version".into(), Value::Int(i64::from(version))), ("RefIds".into(), Value::Array(out))])))
}

/// Unity value-type names whose components read as floats.
pub fn is_float_struct(type_name: &str) -> bool {
    matches!(type_name, "Vector2f" | "Vector3f" | "Vector4f" | "Quaternionf" | "ColorRGBA" | "Rectf" | "Matrix4x4f")
}

#[allow(dead_code)]
fn unsupported(t: &str) -> Result<Value> {
    bail!("type tree type {t} is not decodable")
}

#[cfg(feature = "player")]
#[path = "typetree_inline.rs"]
mod inline;

#[test]
fn managed_references_decode_through_the_registry_of_the_object() -> Result<()> {
    let node = |ty: &str, name: &str, level, is_array| TypeNode {
        type_name: ty.into(), name: name.into(), byte_size: -1, level, is_array, meta_flag: 0,
    };
    let tree = TypeTree { nodes: vec![
        node("MonoBehaviour", "Base", 0, false),
        node("vector", "m_List", 1, false),
        node("Array", "Array", 2, true),
        node("int", "size", 3, false),
        node("managedReference", "data", 3, false),
        node("SInt64", "rid", 4, false),
        node("ManagedReferencesRegistry", "references", 1, false),
    ] };
    let settings = RefType {
        class: "Settings".into(), namespace: "Game".into(), assembly: "Game.Runtime".into(),
        tree: std::sync::Arc::new(TypeTree { nodes: vec![node("Game.Settings", "Base", 0, false), node("int", "level", 1, false)] }),
    };
    let mut bytes = Vec::new();
    bytes.extend(2i32.to_le_bytes());
    for rid in [77i64, 77] { bytes.extend(rid.to_le_bytes()); }
    bytes.extend(2i32.to_le_bytes());
    bytes.extend(1i32.to_le_bytes());
    bytes.extend(77i64.to_le_bytes());
    for s in ["Settings", "Game", "Game.Runtime"] {
        bytes.extend((s.len() as i32).to_le_bytes());
        bytes.extend(s.as_bytes());
        bytes.resize(bytes.len().next_multiple_of(4), 0);
    }
    bytes.extend(9i32.to_le_bytes());
    let fields = tree.decode_with(&bytes, &[settings])?;
    let reference = Value::Struct(Fields(vec![(MANAGED_REFERENCE.into(), Value::Int(77))]));
    assert_eq!(fields.array("m_List").unwrap(), [reference.clone(), reference]);
    let Some([Value::Struct(entry)]) = fields.fields("references").and_then(|r| r.array("RefIds")) else { panic!("one entry") };
    assert_eq!((entry.int("rid"), entry.string("class"), entry.string("assembly")), (Some(77), Some("Game.Settings"), Some("Game.Runtime")));
    assert_eq!(entry.fields("data").and_then(|d| d.int("level")), Some(9));
    // Without the class the object cannot be measured.
    assert!(tree.decode_with(&bytes, &[]).is_err());
    Ok(())
}
