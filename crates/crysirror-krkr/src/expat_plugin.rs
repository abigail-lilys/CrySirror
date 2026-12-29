// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! expat.dll facade (wamsoft/expat 25f4b446 Main.cpp): the `XMLParser`
//! class over the shared expat-shaped `crysirror_resource::xml_sax` events.
//!
//! The callback target is the constructor's object argument, else `parse`'s
//! second argument, else the parser object itself. As `initHandlers` does,
//! only the handlers the target has when a parse begins are connected;
//! markup without a connected handler goes to `defaultHandler` /
//! `defaultHandlerExpand` when one exists. A script exception thrown from a
//! callback leaves `parse`. Each parse is a complete document in UTF-8 (the
//! native resets the parser to UTF-8 before every parse).
use crate::natives::{Rt, has_member, methods, native_class, this_of};
use crysirror_resource::xml_sax::{self, SaxEvent, SaxPosition};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{NativePropertyAccess, ObjectHandle, Variant},
};

const TARGET: &str = "__crysirror_xml_target";

/// The last parse's error code and position, per parser object.
#[derive(Clone, Copy)]
pub(crate) struct Outcome {
    error: i64,
    message: Option<&'static str>,
    position: SaxPosition,
}

fn outcome(rt: &Rt, h: ObjectHandle) -> Outcome {
    rt.host().expat.get(&h.0).copied().unwrap_or(Outcome {
        error: 0,
        message: None,
        // A parser that has not parsed has no event pointer.
        position: SaxPosition { byte_index: -1, line: 1, column: 0 },
    })
}

fn target(rt: &Rt, this: ObjectHandle, explicit: Option<&Variant>) -> ObjectHandle {
    if let Some(h) = rt.object_member(this, TARGET).object_handle() {
        return h;
    }
    match explicit {
        Some(v @ (Variant::Object(_) | Variant::Closure(_))) => v.object_handle().unwrap_or(this),
        _ => this,
    }
}

const HANDLERS: [&str; 9] = [
    "startElement",
    "endElement",
    "characterData",
    "processingInstruction",
    "comment",
    "startCdataSection",
    "endCdataSection",
    "defaultHandler",
    "defaultHandlerExpand",
];

fn run(rt: &mut Rt, this: ObjectHandle, input: &[u8], explicit: Option<&Variant>) -> Result<Variant> {
    let target = target(rt, this, explicit);
    let connected: Vec<bool> = HANDLERS.iter().map(|n| has_member(rt, target, n)).collect();
    let on = |name: &str| connected[HANDLERS.iter().position(|n| *n == name).unwrap()];
    // `XML_SetDefaultHandler` and `XML_SetDefaultHandlerExpand` share one slot;
    // the later registration (Expand) wins.
    let default = if on("defaultHandlerExpand") {
        Some("defaultHandlerExpand")
    } else if on("defaultHandler") {
        Some("defaultHandler")
    } else {
        None
    };
    let result = xml_sax::parse(input);
    let call = |rt: &mut Rt, name: &str, args: Vec<Variant>| -> Result<()> {
        let method = rt.object_member(target, name);
        if matches!(method, Variant::Void) {
            return Err(TjsError::runtime(format!("can't get member:{name}")));
        }
        rt.call_object_method(target, name, args).map(|_| ())
    };
    let s = |text: String| Variant::String(text.into());
    for item in result.items {
        let (name, args) = match item.event {
            SaxEvent::StartElement { name, attributes } if on("startElement") => {
                let d = rt.alloc_dictionary_object();
                for (k, v) in attributes {
                    rt.set_object_member(d, &k, s(v));
                }
                ("startElement", vec![s(name), Variant::Object(d)])
            }
            SaxEvent::EndElement { name } if on("endElement") => ("endElement", vec![s(name)]),
            SaxEvent::CharacterData(text) if on("characterData") => ("characterData", vec![s(text)]),
            SaxEvent::ProcessingInstruction { target, data } if on("processingInstruction") => {
                ("processingInstruction", vec![s(target), s(data)])
            }
            SaxEvent::Comment(text) if on("comment") => ("comment", vec![s(text)]),
            SaxEvent::StartCdata if on("startCdataSection") => ("startCdataSection", vec![]),
            SaxEvent::EndCdata if on("endCdataSection") => ("endCdataSection", vec![]),
            _ => match default {
                Some(handler) if !item.raw.is_empty() => (handler, vec![s(item.raw)]),
                _ => continue,
            },
        };
        call(rt, name, args)?;
    }
    let ok = result.error.is_none();
    let state = Outcome {
        error: result.error.map_or(0, |e| e as i64),
        message: result.error.map(|e| e.message()),
        position: result.position,
    };
    rt.host_mut().expat.insert(this.0, state);
    Ok(Variant::Integer(i64::from(ok)))
}

pub(crate) fn install(rt: &mut Rt) {
    let class = native_class(rt, "XMLParser", |rt, t, a| {
        let this = this_of(rt, t, "XMLParser")?;
        if let Some(v @ (Variant::Object(_) | Variant::Closure(_))) = a.first() {
            rt.set_object_member(this, TARGET, Variant::Object(v.object_handle().unwrap()));
        }
        Ok(Variant::Void)
    });
    methods(rt, class, &[
        ("parse", |rt, t, a| {
            let this = this_of(rt, t, "XMLParser.parse")?;
            let text = a.first().ok_or_else(TjsError::bad_param_count)?.to_tjs_string()?;
            run(rt, this, text.as_bytes(), a.get(1))
        }),
        ("parseStorage", |rt, t, a| {
            let this = this_of(rt, t, "XMLParser.parseStorage")?;
            let name = a.first().ok_or_else(TjsError::bad_param_count)?.to_tjs_string()?;
            let bytes = rt
                .read_storage_binary(&name, "")
                .map_err(|_| TjsError::runtime(format!("cannot open : {name}")))?;
            run(rt, this, &bytes, a.get(1))
        }),
    ]);
    type Get = fn(&Outcome) -> Variant;
    let properties: [(&str, Get); 6] = [
        ("errorCode", |o| Variant::Integer(o.error)),
        ("errorString", |o| Variant::String(o.message.unwrap_or("").to_string().into())),
        ("currentByteIndex", |o| Variant::Integer(o.position.byte_index)),
        ("currentLineNumber", |o| Variant::Integer(o.position.line as i64)),
        ("currentColumnNumber", |o| Variant::Integer(o.position.column as i64)),
        ("currentByteCount", |_| Variant::Integer(0)),
    ];
    for (name, get) in properties {
        rt.register_object_native_property_with_access(
            class,
            name,
            NativePropertyAccess::ReadOnly,
            move |rt, t| {
                let this = this_of(rt, t, "XMLParser")?;
                Ok(get(&outcome(rt, this)))
            },
            |_, _, _| Ok(()),
        );
    }
}
