// SPDX-License-Identifier: MPL-2.0
//! Cotopha InputFilter mappings and its bounded, press-only event FIFO.
use crate::image::Text;
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, VecDeque};
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Event {
    pub device: i32,
    pub number: i32,
    pub key: i32,
    pub command: Text,
}
impl Event {
    pub fn press(device: i32, key: i32) -> Self {
        Self {
            device,
            number: 0,
            key,
            command: "".into(),
        }
    }
    fn parse(node: roxmltree::Node<'_, '_>) -> Result<Self> {
        let device = match node.attribute("device").unwrap_or("keyboard") {
            "keyboard" => 0,
            "mouse" => 1,
            "joystick" => 2,
            "command" => 3,
            "signal" => 4,
            other => bail!("unknown input device {other}"),
        };
        let number = node.attribute("device_number").unwrap_or("0").parse()?;
        let command = node.attribute("command").unwrap_or("").into();
        let text = node.attribute("key").unwrap_or("").trim();
        let key = if let Some(i) = ["up", "down", "left", "right"]
            .iter()
            .position(|&k| k == text)
        {
            if device == 2 {
                i as i32
            } else {
                [38, 40, 37, 39][i]
            }
        } else if let Some((kind, num)) = text.split_once(':') {
            let num = num.trim();
            let number = || -> Result<i32> {
                Ok(
                    if let Some(hex) = num.strip_prefix("0x").or_else(|| num.strip_suffix('H')) {
                        i32::from_str_radix(hex, 16)?
                    } else {
                        num.parse()?
                    },
                )
            };
            match kind.trim() {
                "code" => number()?,
                "ascii" => num.chars().next().context("empty ascii key")? as i32,
                "button" => number()?.checked_add(4).context("input key overflow")?,
                _ => bail!("invalid input key"),
            }
        } else {
            ensure!(device >= 3, "missing key");
            0
        };
        Ok(Self {
            device,
            number,
            key,
            command,
        })
    }
}
#[derive(Default)]
pub(crate) struct Filter {
    pub window: Option<std::sync::Weak<u32>>,
    pub active: bool,
    mappings: BTreeMap<Event, Event>,
    limit: usize,
    events: VecDeque<Event>,
    held: BTreeMap<(i32, i32), (i32, i32)>,
    counts: BTreeMap<(i32, i32), i32>,
}
impl Filter {
    pub fn load(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() <= 1024 * 1024, "input map too large");
        let xml = if let Some(data) = bytes.strip_prefix(&[255, 254]) {
            ensure!(data.len() % 2 == 0, "truncated input map");
            String::from_utf16(
                &data
                    .chunks_exact(2)
                    .map(|p| u16::from_le_bytes([p[0], p[1]]))
                    .collect::<Vec<_>>(),
            )?
        } else {
            std::str::from_utf8(bytes)?.to_owned()
        };
        let doc = roxmltree::Document::parse_with_options(
            &xml,
            roxmltree::ParsingOptions {
                nodes_limit: 16384,
                ..Default::default()
            },
        )?;
        let root = doc.root_element();
        ensure!(root.has_tag_name("filter"), "expected filter");
        let mut mappings = BTreeMap::new();
        for a in root.children().filter(|n| n.has_tag_name("key_assign")) {
            let event = |tag: &str| {
                Event::parse(
                    a.children()
                        .find(|n| n.has_tag_name(tag))
                        .context("incomplete key assignment")?,
                )
            };
            mappings.insert(event("input")?, event("output")?);
        }
        self.mappings = mappings;
        Ok(())
    }
    pub fn set(&mut self, key: Event, target: Option<Event>) -> Result<()> {
        if let Some(target) = target {
            ensure!(
                self.mappings.len() < 16384 || self.mappings.contains_key(&key),
                "input mapping limit"
            );
            self.mappings.insert(key, target);
        } else {
            self.mappings.remove(&key);
        }
        Ok(())
    }
    pub fn mapped(&self, event: &Event) -> Event {
        self.mappings.get(event).unwrap_or(event).clone()
    }
    pub fn clear(&mut self) {
        self.mappings.clear();
    }
    pub fn flush(&mut self, n: i64) -> Result<()> {
        ensure!(n <= 4096, "input queue limit");
        self.limit = n.max(0) as usize;
        self.events.clear();
        Ok(())
    }
    pub fn press(&mut self, event: &Event) {
        if !self.active {
            return;
        }
        let mapped = self.mapped(event);
        if mapped.device == 2 && (0..36).contains(&mapped.key) {
            let joy = (mapped.number, mapped.key);
            self.held.insert((event.device, event.key), joy);
            let n = self.counts.entry(joy).or_default();
            *n = n.saturating_add(1);
        }
        if self.limit == 0 {
            return;
        }
        if self.events.len() == self.limit {
            self.events.pop_front();
        }
        self.events.push_back(mapped);
    }
    pub fn release(&mut self, device: i32, key: i32) {
        self.held.remove(&(device, key));
    }
    pub fn joy(&self, number: i32, key: i32, held: bool) -> i64 {
        if held {
            -i64::from(self.held.values().any(|v| *v == (number, key)))
        } else {
            self.counts
                .get(&(number, key))
                .copied()
                .unwrap_or_default()
                .into()
        }
    }
    pub fn reset_joy(&mut self, number: i32, key: i32, held: bool) {
        let keep = |&(n, k): &(i32, i32)| n != number || ((0..36).contains(&key) && k != key);
        if held {
            self.held.retain(|_, v| keep(v));
        } else {
            self.counts.retain(|k, _| keep(k));
        }
    }
    pub fn pop(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
}
