// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! wtnbgo/saveStruct Main.cpp at f03a81a46018d89d20d1e4614006fc502fd12d2c.
use super::*;
use crate::plugin_ports::scripts_ex::is_hidden_member;
use crysirror_tjs2::runtime::ObjectHandle;

const INDENT: i64 = 1;
const CONST: i64 = 2;
const SORT: i64 = 4;
const HIDDEN: i64 = 8;
const NO_PREFIX: i64 = 1024;
const NO_ARRAY_INDENT: i64 = 2048;

struct Writer {
    text: String,
    newline: &'static str,
    flags: i64,
    stack: Vec<ObjectHandle>,
}
impl Writer {
    fn push(&mut self, text: &str) -> Result<()> {
        if self.text.len().saturating_add(text.len()) > text_storage::MAX_TEXT_BYTES {
            return Err(error("saveStruct2 text size limit"));
        }
        self.text.push_str(text);
        Ok(())
    }
    fn line(&mut self, indent: usize) -> Result<()> {
        self.push(self.newline)?;
        self.push(&" ".repeat(indent))
    }
    fn value(&mut self, rt: &Rt, value: &Variant, depth: usize) -> Result<()> {
        if let Some(literal) = rt.scalar_expression(value) {
            if self.flags & (CONST | NO_PREFIX) == 0 {
                match value {
                    Variant::Integer(_) => self.push("int ")?,
                    Variant::Real(_) => self.push("real ")?,
                    _ => {}
                }
            }
            return self.push(&literal);
        }
        let Some(h) = value.object_handle() else {
            return self.push("null");
        };
        if self.stack.len() >= 64 || self.stack.contains(&h) {
            return Err(error("saveStruct2 cyclic or too deeply nested object"));
        }
        self.stack.push(h);
        if self.flags & CONST != 0 {
            self.push("(const)")?;
        }
        let array = rt.array_elements(h);
        let indent =
            self.flags & INDENT != 0 && (array.is_none() || self.flags & NO_ARRAY_INDENT == 0);
        let child = depth + usize::from(indent);
        let mut nonempty = false;
        self.push(if array.is_some() { "[" } else { "%[" })?;
        if let Some(items) = array {
            for item in items {
                if nonempty {
                    self.push(",")?;
                }
                if indent {
                    self.line(child)?;
                }
                self.value(rt, item, child)?;
                nonempty = true;
            }
        } else {
            let mut members = rt.object_members(h);
            if self.flags & SORT != 0 {
                members.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            }
            for (key, item) in members {
                if self.flags & HIDDEN == 0 && is_hidden_member(rt, h, &key) {
                    continue;
                }
                if nonempty {
                    self.push(",")?;
                }
                if indent || nonempty {
                    self.line(child)?;
                }
                self.value(rt, &Variant::String(key), child)?;
                self.push("=>")?;
                self.value(rt, &item, child)?;
                nonempty = true;
            }
        }
        if nonempty && indent {
            self.line(depth)?;
        }
        self.stack.pop();
        self.push("]")
    }
}

pub(super) fn invoke(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: &[Variant],
    class: &str,
    method: &str,
) -> Result<Variant> {
    let file = method == "saveStruct2";
    let (root, index) = if class == "Scripts" {
        (
            args.first().ok_or_else(TjsError::bad_param_count)?.clone(),
            1,
        )
    } else {
        let target = this_of(rt, this, method)?;
        if class == "Array" && rt.array_elements(target).is_none() {
            return Err(TjsError::invalid_param());
        }
        (Variant::Object(target), if file { 2 } else { 0 })
    };
    let mut writer = Writer {
        text: String::new(),
        stack: Vec::new(),
        newline: if int(args, index, i64::from(!file))? == 1 {
            "\n"
        } else {
            "\r\n"
        },
        flags: int(args, index + 1, 0)?,
    };
    writer.value(rt, &root, 0)?;
    if !file {
        return Ok(Variant::String(writer.text));
    }
    let name = string(args, 0, method)?;
    let encoding = if int(args, 1, 0)? != 0 {
        TextEncoding::Utf8
    } else {
        TextEncoding::Cp932
    };
    let bytes = text_storage::encode_text(&writer.text, encoding).map_err(error)?;
    crate::binary_stream::commit(rt, &name, &bytes)?;
    Ok(Variant::Void)
}
