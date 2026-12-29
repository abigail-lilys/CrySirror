// SPDX-License-Identifier: MPL-2.0
//! Shader.Find only needs m_ParsedForm.m_Name for an unregistered shader.
//! Compile that type tree's wire layout once per scan, including the fields
//! after the name. Do not instantiate nested vectors or copy program blobs.
//! Unrecognized layouts or failed bounds checks fall back to normal decoding.
use super::*;

pub(crate) struct ShaderName(Vec<Op>);
enum Op {
    Skip(usize),
    Align,
    Array(usize),
    Repeat(Vec<Op>),
    Name,
}

impl ShaderName {
    pub(crate) fn compile(tree: &TypeTree) -> Option<Self> {
        let root = tree.nodes.first()?;
        if root.type_name != "Shader" || root.is_array {
            return None;
        }
        let parsed = tree
            .children(0)
            .into_iter()
            .find(|&i| tree.nodes[i].name == "m_ParsedForm")?;
        if tree.nodes[parsed].type_name != "SerializedShader" || tree.nodes[parsed].is_array {
            return None;
        }
        let name = tree
            .children(parsed)
            .into_iter()
            .find(|&i| tree.nodes[i].name == "m_Name")?;
        let mut ops = Vec::new();
        layout(tree, 0, name, &mut ops)?;
        (ops.iter().filter(|op| matches!(op, Op::Name)).count() == 1).then_some(Self(ops))
    }

    pub(crate) fn read(&self, bytes: &[u8]) -> Result<String> {
        let mut r = Reader::new(bytes);
        let mut name = None;
        walk(&self.0, &mut r, &mut name)?;
        ensure!(r.remaining() == 0, "trailing shader data");
        name.context("missing shader name")
    }
}

fn skip(ops: &mut Vec<Op>, n: usize) {
    if let Some(Op::Skip(prev)) = ops.last_mut() {
        *prev += n;
    } else {
        ops.push(Op::Skip(n));
    }
}

fn layout(t: &TypeTree, i: usize, name: usize, ops: &mut Vec<Op>) -> Option<()> {
    let n = &t.nodes[i];
    if n.level > 96 {
        return None;
    }
    if n.is_array {
        let [_, data] = t.children(i)[..] else {
            return None;
        };
        let mut elem = Vec::new();
        layout(t, data, name, &mut elem)?;
        ops.push(match elem[..] {
            [Op::Skip(width)] => Op::Array(width),
            [] => return None,
            _ => Op::Repeat(elem),
        });
    } else {
        match n.type_name.as_str() {
            "bool" | "SInt8" | "UInt8" | "char" => skip(ops, 1),
            "SInt16" | "UInt16" | "short" | "unsigned short" => skip(ops, 2),
            "SInt32" | "UInt32" | "int" | "unsigned int" | "float" | "Type*" => skip(ops, 4),
            "SInt64" | "UInt64" | "long long" | "unsigned long long" | "FileSize" | "double" => {
                skip(ops, 8)
            }
            s if s.starts_with("PPtr<") => skip(ops, 12),
            "TypelessData" => ops.push(Op::Array(1)),
            "string" if t.children(i).iter().all(|&k| t.nodes[k].is_array) => {
                ops.push(if i == name { Op::Name } else { Op::Array(1) });
                ops.push(Op::Align);
            }
            "ManagedReferencesRegistry" | "managedReference" => return None,
            _ => {
                let children = t.children(i);
                if children.is_empty() {
                    return None;
                }
                for child in children {
                    layout(t, child, name, ops)?;
                }
            }
        }
    }
    if n.meta_flag & 0x4000 != 0 && !matches!(ops.last(), Some(Op::Align)) {
        ops.push(Op::Align);
    }
    Some(())
}

fn walk(ops: &[Op], r: &mut Reader, name: &mut Option<String>) -> Result<()> {
    for op in ops {
        match op {
            Op::Skip(n) => {
                r.take(*n)?;
            }
            Op::Align => r.align()?,
            Op::Array(width) => {
                let n = r.count(*width)?;
                ensure!(n <= MAX_ELEMENTS, "shader array size");
                r.take(n * width)?;
            }
            Op::Repeat(item) => {
                let n = r.count(1)?;
                ensure!(n <= MAX_ELEMENTS, "shader array count");
                for _ in 0..n {
                    walk(item, r, name)?;
                }
            }
            Op::Name => {
                let n = r.count(1)?;
                *name = Some(std::str::from_utf8(r.take(n)?)?.to_owned());
            }
        }
    }
    Ok(())
}
