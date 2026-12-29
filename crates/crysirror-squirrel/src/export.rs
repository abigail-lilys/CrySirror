// SPDX-License-Identifier: MPL-2.0
use anyhow::{Result, bail};
use serde_json::Value;
use std::collections::BTreeMap;

/// A value crossing the session boundary. Only the VM can export a live
/// receiver or closure from a script. Table keys never identify capabilities.
#[derive(Clone, Debug, PartialEq)]
pub enum Export {
    Null,
    Bool(bool),
    Integer(i64),
    Float(f64),
    String(String),
    Array(Vec<Self>),
    Table(BTreeMap<String, Self>),
    Function(u32),
    Receiver(u32),
}

impl Export {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    /// Legacy JSON bindings can represent closures, but never receiver tickets.
    pub fn into_json(self) -> Result<Value> {
        Ok(match self {
            Self::Null => Value::Null,
            Self::Bool(b) => b.into(),
            Self::Integer(n) => n.into(),
            Self::Float(n) => n.into(),
            Self::String(s) => Value::String(s),
            Self::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(Self::into_json)
                    .collect::<Result<_>>()?,
            ),
            Self::Table(items) => Value::Object(
                items
                    .into_iter()
                    .map(|(k, v)| Ok((k, v.into_json()?)))
                    .collect::<Result<_>>()?,
            ),
            Self::Function(id) => serde_json::json!({"$function": id}),
            Self::Receiver(_) => bail!("host object requires a typed receiver"),
        })
    }
}
