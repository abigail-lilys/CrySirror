use anyhow::{Context, Result, anyhow, bail};
use std::fs;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::native_vm::runtime::globals::SaveSlotState;

pub const SAVE_APPEND_DIR_MAX_LEN: usize = 256;
pub const SAVE_APPEND_NAME_MAX_LEN: usize = 256;
pub const SAVE_TITLE_MAX_LEN: usize = 256;
pub const SAVE_MESSAGE_MAX_LEN: usize = 256;
pub const SAVE_FULL_MESSAGE_MAX_LEN: usize = 256;
pub const SAVE_COMMENT_MAX_LEN: usize = 256;
pub const SAVE_COMMENT2_MAX_LEN: usize = 256;
pub const SAVE_FLAG_MAX_CNT: usize = 256;

pub(crate) const MAX_UNPACKED_BYTES: usize = 128 * 1024 * 1024;
// Host allocation limit for each script-addressable snapshot table.
pub(crate) const MAX_SNAPSHOT_COUNT: usize = 65536;
const SAVE_FIXED_STRING_CNT: usize = 7;
pub const SAVE_HEADER_SIZE: usize =
    10 * 4 + SAVE_FIXED_STRING_CNT * 256 * 2 + SAVE_FLAG_MAX_CNT * 4 + 4;
const LEGACY_SAVE_HEADER_SIZE: usize = SAVE_HEADER_SIZE - 3 * 256 * 2;
const SPLIT_SAVE_HEADER_SIZE: usize = LEGACY_SAVE_HEADER_SIZE + 4;
pub const GLOBAL_SAVE_HEADER_SIZE: usize = 12;
pub const CONFIG_SAVE_HEADER_SIZE: usize = 12;
pub const READ_SAVE_HEADER_SIZE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveKind {
    Normal,
    Quick,
    End,
}

#[derive(Debug, Clone, Copy)]
enum LocalSaveLayout {
    CurrentEnvelope,
    LegacyEnvelope,
    LegacySplit { local_ex_data_size: i32 },
}

impl LocalSaveLayout {
    fn is_legacy(self) -> bool {
        !matches!(self, Self::CurrentEnvelope)
    }

    fn header_size(self) -> usize {
        match self {
            Self::CurrentEnvelope => SAVE_HEADER_SIZE,
            Self::LegacyEnvelope => LEGACY_SAVE_HEADER_SIZE,
            Self::LegacySplit { .. } => SPLIT_SAVE_HEADER_SIZE,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OriginalSaveHeader {
    layout: LocalSaveLayout,
    pub major_version: i32,
    pub minor_version: i32,
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub weekday: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
    pub millisecond: i32,
    pub append_dir: String,
    pub append_name: String,
    pub title: String,
    pub message: String,
    pub full_message: String,
    pub comment: String,
    pub comment2: String,
    pub flag: [i32; SAVE_FLAG_MAX_CNT],
    pub data_size: i32,
}

impl Default for OriginalSaveHeader {
    fn default() -> Self {
        Self {
            layout: LocalSaveLayout::CurrentEnvelope,
            major_version: 1,
            minor_version: 0,
            year: 0,
            month: 0,
            day: 0,
            weekday: 0,
            hour: 0,
            minute: 0,
            second: 0,
            millisecond: 0,
            append_dir: String::new(),
            append_name: String::new(),
            title: String::new(),
            message: String::new(),
            full_message: String::new(),
            comment: String::new(),
            comment2: String::new(),
            flag: [0; SAVE_FLAG_MAX_CNT],
            data_size: 0,
        }
    }
}

impl OriginalSaveHeader {
    /// The split generation addresses a scene by index. Both enveloped
    /// generations store the UTF-16 scene name before line and bytecode PC.
    pub(crate) fn validate_resume_position(&self, stream: &[u8]) -> Result<()> {
        let mut rd = OriginalStreamReader::new(stream);
        if matches!(self.layout, LocalSaveLayout::LegacySplit { .. }) {
            anyhow::ensure!(rd.i32()? >= 0, "negative saved scene index");
        } else {
            anyhow::ensure!(!rd.string()?.is_empty(), "empty saved scene name");
        }
        let _line = rd.i32()?;
        anyhow::ensure!(rd.i32()? >= 0, "negative saved script position");
        Ok(())
    }

    pub fn from_slot(slot: &SaveSlotState, packed_size: usize) -> Self {
        let mut flag = [0i32; SAVE_FLAG_MAX_CNT];
        for (idx, dst) in flag.iter_mut().enumerate() {
            *dst = slot.values.get(&(idx as i32)).copied().unwrap_or(0) as i32;
        }
        Self {
            layout: LocalSaveLayout::CurrentEnvelope,
            major_version: 1,
            minor_version: 0,
            year: slot.year as i32,
            month: slot.month as i32,
            day: slot.day as i32,
            weekday: slot.weekday as i32,
            hour: slot.hour as i32,
            minute: slot.minute as i32,
            second: slot.second as i32,
            millisecond: slot.millisecond as i32,
            append_dir: slot.append_dir.clone(),
            append_name: slot.append_name.clone(),
            title: slot.title.clone(),
            message: slot.message.clone(),
            full_message: slot.full_message.clone(),
            comment: slot.comment.clone(),
            comment2: slot.comment2.clone(),
            flag,
            data_size: packed_size as i32,
        }
    }

    pub fn to_slot(&self) -> SaveSlotState {
        let mut slot = SaveSlotState {
            header_cache_valid: true,
            exist: self.major_version == 1 && self.minor_version == 0,
            year: self.year as i64,
            month: self.month as i64,
            day: self.day as i64,
            weekday: self.weekday as i64,
            hour: self.hour as i64,
            minute: self.minute as i64,
            second: self.second as i64,
            millisecond: self.millisecond as i64,
            append_dir: self.append_dir.clone(),
            append_name: self.append_name.clone(),
            title: self.title.clone(),
            message: self.message.clone(),
            full_message: self.full_message.clone(),
            comment: self.comment.clone(),
            comment2: self.comment2.clone(),
            packed_data_size: self.data_size.max(0) as usize,
            ..Default::default()
        };

        for (idx, value) in self.flag.iter().enumerate() {
            if *value != 0 {
                slot.values.insert(idx as i32, *value as i64);
            }
        }
        slot
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let header_size = match bytes.len() {
            LEGACY_SAVE_HEADER_SIZE => LEGACY_SAVE_HEADER_SIZE,
            SPLIT_SAVE_HEADER_SIZE => SPLIT_SAVE_HEADER_SIZE,
            _ => SAVE_HEADER_SIZE,
        };
        let legacy_header = header_size != SAVE_HEADER_SIZE;
        if bytes.len() < header_size {
            bail!("save header too short: {} < {}", bytes.len(), header_size);
        }
        let mut rd = Reader::new(bytes);
        let major_version = rd.i32()?;
        let minor_version = rd.i32()?;
        let year = rd.i32()?;
        let month = rd.i32()?;
        let day = rd.i32()?;
        let weekday = rd.i32()?;
        let hour = rd.i32()?;
        let minute = rd.i32()?;
        let second = rd.i32()?;
        let millisecond = rd.i32()?;
        let append_dir = if legacy_header {
            String::new()
        } else {
            rd.utf16_fixed(SAVE_APPEND_DIR_MAX_LEN)?
        };
        let append_name = if legacy_header {
            String::new()
        } else {
            rd.utf16_fixed(SAVE_APPEND_NAME_MAX_LEN)?
        };
        let title = rd.utf16_fixed(SAVE_TITLE_MAX_LEN)?;
        let message = rd.utf16_fixed(SAVE_MESSAGE_MAX_LEN)?;
        let full_message = if legacy_header {
            message.clone()
        } else {
            rd.utf16_fixed(SAVE_FULL_MESSAGE_MAX_LEN)?
        };
        let comment = rd.utf16_fixed(SAVE_COMMENT_MAX_LEN)?;
        let comment2 = rd.utf16_fixed(SAVE_COMMENT2_MAX_LEN)?;
        let mut flag = [0i32; SAVE_FLAG_MAX_CNT];
        for dst in &mut flag {
            *dst = rd.i32()?;
        }
        let data_size = rd.i32()?;
        let layout = match header_size {
            SPLIT_SAVE_HEADER_SIZE => LocalSaveLayout::LegacySplit {
                local_ex_data_size: rd.i32()?,
            },
            LEGACY_SAVE_HEADER_SIZE => LocalSaveLayout::LegacyEnvelope,
            _ => LocalSaveLayout::CurrentEnvelope,
        };
        Ok(Self {
            layout,
            major_version,
            minor_version,
            year,
            month,
            day,
            weekday,
            hour,
            minute,
            second,
            millisecond,
            append_dir,
            append_name,
            title,
            message,
            full_message,
            comment,
            comment2,
            flag,
            data_size,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.header_size());
        push_i32(&mut out, self.major_version);
        push_i32(&mut out, self.minor_version);
        push_i32(&mut out, self.year);
        push_i32(&mut out, self.month);
        push_i32(&mut out, self.day);
        push_i32(&mut out, self.weekday);
        push_i32(&mut out, self.hour);
        push_i32(&mut out, self.minute);
        push_i32(&mut out, self.second);
        push_i32(&mut out, self.millisecond);
        if !self.layout.is_legacy() {
            push_utf16_fixed(&mut out, &self.append_dir, SAVE_APPEND_DIR_MAX_LEN);
            push_utf16_fixed(&mut out, &self.append_name, SAVE_APPEND_NAME_MAX_LEN);
        }
        push_utf16_fixed(&mut out, &self.title, SAVE_TITLE_MAX_LEN);
        push_utf16_fixed(&mut out, &self.message, SAVE_MESSAGE_MAX_LEN);
        if !self.layout.is_legacy() {
            push_utf16_fixed(&mut out, &self.full_message, SAVE_FULL_MESSAGE_MAX_LEN);
        }
        push_utf16_fixed(&mut out, &self.comment, SAVE_COMMENT_MAX_LEN);
        push_utf16_fixed(&mut out, &self.comment2, SAVE_COMMENT2_MAX_LEN);
        for v in &self.flag {
            push_i32(&mut out, *v);
        }
        push_i32(&mut out, self.data_size);
        if let LocalSaveLayout::LegacySplit { local_ex_data_size } = self.layout {
            push_i32(&mut out, local_ex_data_size);
        }
        debug_assert_eq!(out.len(), self.header_size());
        out
    }

    fn header_size(&self) -> usize {
        self.layout.header_size()
    }

    pub(crate) fn from_file_prefix(bytes: &[u8], file_len: usize) -> Result<Self> {
        // These layouts all use version 1.0. Validate the complete payload
        // boundary, including both compressed streams in the 3120-byte layout.
        for size in [
            SAVE_HEADER_SIZE,
            LEGACY_SAVE_HEADER_SIZE,
            SPLIT_SAVE_HEADER_SIZE,
        ] {
            if bytes.len() < size {
                continue;
            }
            let header = Self::from_bytes(&bytes[..size])?;
            let extra = match header.layout {
                LocalSaveLayout::LegacySplit { local_ex_data_size } => local_ex_data_size,
                _ => 0,
            };
            if header.data_size < 0 || extra < 0 {
                continue;
            }
            let end = size
                .checked_add(header.data_size as usize)
                .and_then(|end| end.checked_add(extra as usize));
            if end == Some(file_len) {
                return Ok(header);
            }
        }
        bail!("unrecognized or truncated local save layout: file size {file_len}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OriginalGlobalSaveHeader {
    pub major_version: i32,
    pub minor_version: i32,
    pub global_data_size: i32,
}

impl OriginalGlobalSaveHeader {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < GLOBAL_SAVE_HEADER_SIZE {
            bail!(
                "global save header too short: {} < {}",
                bytes.len(),
                GLOBAL_SAVE_HEADER_SIZE
            );
        }
        let mut rd = Reader::new(bytes);
        Ok(Self {
            major_version: rd.i32()?,
            minor_version: rd.i32()?,
            global_data_size: rd.i32()?,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(GLOBAL_SAVE_HEADER_SIZE);
        push_i32(&mut out, self.major_version);
        push_i32(&mut out, self.minor_version);
        push_i32(&mut out, self.global_data_size);
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OriginalConfigSaveHeader {
    pub major_version: i32,
    pub minor_version: i32,
    pub config_data_size: i32,
}

impl OriginalConfigSaveHeader {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < CONFIG_SAVE_HEADER_SIZE {
            bail!(
                "config save header too short: {} < {}",
                bytes.len(),
                CONFIG_SAVE_HEADER_SIZE
            );
        }
        let mut rd = Reader::new(bytes);
        Ok(Self {
            major_version: rd.i32()?,
            minor_version: rd.i32()?,
            config_data_size: rd.i32()?,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(CONFIG_SAVE_HEADER_SIZE);
        push_i32(&mut out, self.major_version);
        push_i32(&mut out, self.minor_version);
        push_i32(&mut out, self.config_data_size);
        out
    }
}

#[derive(Debug, Clone)]
pub struct OriginalLocalSaveEnvelope {
    pub save_id: [u16; 7],
    pub append_dir: String,
    pub append_name: String,
    pub title: String,
    pub message: String,
    pub full_message: String,
    pub local_stream: Vec<u8>,
    pub local_ex_stream: Vec<u8>,
    pub sel_saves: Vec<Arc<OriginalLocalSaveEnvelope>>,
    // Frozen associations for a live RETURN_TO_SEL. These are not fields
    // in write_envelope, nor inferred from an unrelated live slot on load.
    pub(crate) session_inner: Option<Arc<crate::native_vm::runtime::InnerSelections>>,
}

impl OriginalLocalSaveEnvelope {
    /// Seven time words, five UTF-16 lengths and two stream lengths.
    /// Children are serialized only in the root table.
    pub(crate) fn flat_save_bytes(&self) -> usize {
        let strings = [&self.append_dir, &self.append_name, &self.title, &self.message, &self.full_message];
        strings.into_iter().fold(
            (7usize * 2 + 7 * 4).saturating_add(self.local_stream.len()).saturating_add(self.local_ex_stream.len()),
            |n, text| n.saturating_add(text.encode_utf16().count().saturating_mul(2)),
        )
    }

    pub fn from_slot_with_streams(
        slot: &SaveSlotState,
        local_stream: Vec<u8>,
        local_ex_stream: Vec<u8>,
    ) -> Self {
        Self {
            save_id: save_id_from_slot(slot),
            append_dir: slot.append_dir.clone(),
            append_name: slot.append_name.clone(),
            title: slot.title.clone(),
            message: slot.message.clone(),
            full_message: slot.full_message.clone(),
            local_stream,
            local_ex_stream,
            sel_saves: Vec::new(),
            session_inner: None,
        }
    }

    pub fn empty_from_slot(slot: &SaveSlotState) -> Self {
        Self::from_slot_with_streams(slot, Vec::new(), Vec::new())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        write_envelope(&mut out, self, true);
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut rd = Reader::new(bytes);
        read_envelope(&mut rd, true, false)
    }
}

fn save_id_from_slot(slot: &SaveSlotState) -> [u16; 7] {
    fn w(v: i64) -> u16 {
        v.clamp(0, u16::MAX as i64) as u16
    }
    [
        w(slot.year),
        w(slot.month),
        w(slot.day),
        w(slot.hour),
        w(slot.minute),
        w(slot.second),
        w(slot.millisecond),
    ]
}

fn write_envelope(out: &mut Vec<u8>, env: &OriginalLocalSaveEnvelope, include_sel_saves: bool) {
    for v in env.save_id {
        push_u16(out, v);
    }
    push_str_len(out, &env.append_dir);
    push_str_len(out, &env.append_name);
    push_str_len(out, &env.title);
    push_str_len(out, &env.message);
    push_str_len(out, &env.full_message);
    push_i32(out, env.local_stream.len() as i32);
    out.extend_from_slice(&env.local_stream);
    push_i32(out, env.local_ex_stream.len() as i32);
    out.extend_from_slice(&env.local_ex_stream);
    if include_sel_saves {
        push_i32(out, env.sel_saves.len() as i32);
        for child in &env.sel_saves {
            write_envelope(out, child, false);
        }
    }
}

fn read_envelope(
    rd: &mut Reader<'_>,
    include_sel_saves: bool,
    legacy: bool,
) -> Result<OriginalLocalSaveEnvelope> {
    let mut save_id = [0u16; 7];
    for dst in &mut save_id {
        *dst = rd.u16()?;
    }
    let (append_dir, append_name, title, message, full_message) = if legacy {
        Default::default()
    } else {
        (
            rd.str_len()?,
            rd.str_len()?,
            rd.str_len()?,
            rd.str_len()?,
            rd.str_len()?,
        )
    };
    let local_size = usize::try_from(rd.i32()?).context("negative local_size")?;
    let local_stream = rd.take(local_size)?.to_vec();
    let local_ex_size = usize::try_from(rd.i32()?).context("negative local_ex_size")?;
    let local_ex_stream = rd.take(local_ex_size)?.to_vec();
    let mut sel_saves = Vec::new();
    if include_sel_saves {
        let sel_save_cnt = usize::try_from(rd.i32()?).context("negative sel_save_cnt")?;
        // A child has a seven-word ID and two stream lengths at minimum.
        anyhow::ensure!(
            sel_save_cnt <= (rd.data.len() - rd.pos) / 22 && sel_save_cnt <= MAX_SNAPSHOT_COUNT,
            "invalid Siglus selection save count"
        );
        for _ in 0..sel_save_cnt {
            sel_saves.push(Arc::new(read_envelope(rd, false, legacy)?));
        }
    }
    Ok(OriginalLocalSaveEnvelope {
        save_id,
        append_dir,
        append_name,
        title,
        message,
        full_message,
        local_stream,
        local_ex_stream,
        sel_saves,
        session_inner: None,
    })
}

pub struct OriginalStreamWriter {
    data: Vec<u8>,
}

impl Default for OriginalStreamWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl OriginalStreamWriter {
    pub fn new() -> Self {
        Self { data: Vec::new() }
    }

    pub fn into_inner(self) -> Vec<u8> {
        self.data
    }

    pub fn push_i32(&mut self, v: i32) {
        push_i32(&mut self.data, v);
    }

    pub fn push_i64(&mut self, v: i64) {
        push_i64(&mut self.data, v);
    }

    pub fn push_u32(&mut self, v: u32) {
        push_u32(&mut self.data, v);
    }

    pub fn push_u16(&mut self, v: u16) {
        push_u16(&mut self.data, v);
    }

    pub fn push_raw(&mut self, bytes: &[u8]) {
        self.data.extend_from_slice(bytes);
    }

    pub fn position(&self) -> usize {
        self.data.len()
    }

    pub fn push_bool(&mut self, v: bool) {
        self.data.push(if v { 1 } else { 0 });
    }

    pub fn push_padding(&mut self, n: usize) {
        self.data.resize(self.data.len() + n, 0);
    }

    pub fn push_element(&mut self, codes: &[i32]) {
        for idx in 0..31 {
            push_i32(&mut self.data, codes.get(idx).copied().unwrap_or(0));
        }
        push_i32(&mut self.data, codes.len().min(31) as i32);
    }

    pub fn push_empty_element(&mut self) {
        self.push_element(&[]);
    }

    pub fn push_empty_proc(&mut self) {
        self.push_i32(0);
        self.push_empty_element();
        self.push_i32(0);
        self.push_i32(0);
        self.push_bool(false);
        self.push_bool(false);
        self.push_bool(false);
        self.push_i32(0);
    }

    pub fn push_len_bytes(&mut self, bytes: &[u8]) {
        push_i32(&mut self.data, bytes.len() as i32);
        self.data.extend_from_slice(bytes);
    }

    pub fn push_str(&mut self, s: &str) {
        push_str_len(&mut self.data, s);
    }

    pub fn push_fixed_i32_list(&mut self, values: &[i64], fixed_len: usize) {
        let jump_pos = self.data.len();
        push_i32(&mut self.data, 0);
        push_i32(&mut self.data, fixed_len as i32);
        for idx in 0..fixed_len {
            push_i32(&mut self.data, values.get(idx).copied().unwrap_or(0) as i32);
        }
        let end = self.data.len() as i32;
        patch_i32(&mut self.data, jump_pos, end);
    }

    pub fn push_fixed_str_list(&mut self, values: &[String], fixed_len: usize) {
        let jump_pos = self.data.len();
        push_i32(&mut self.data, 0);
        push_i32(&mut self.data, fixed_len as i32);
        for idx in 0..fixed_len {
            push_str_len(
                &mut self.data,
                values.get(idx).map(String::as_str).unwrap_or(""),
            );
        }
        let end = self.data.len() as i32;
        patch_i32(&mut self.data, jump_pos, end);
    }

    pub fn push_extend_i32_list(&mut self, values: &[i64]) {
        push_i32(&mut self.data, values.len() as i32);
        for v in values {
            push_i32(&mut self.data, *v as i32);
        }
    }

    pub fn push_extend_str_list(&mut self, values: &[String]) {
        push_i32(&mut self.data, values.len() as i32);
        for v in values {
            push_str_len(&mut self.data, v);
        }
    }

    pub fn push_tid(&mut self, tid: &[u16; 7]) {
        for v in tid {
            push_u16(&mut self.data, *v);
        }
    }

    pub fn push_empty_fixed_array(&mut self) {
        let jump_pos = self.data.len();
        push_i32(&mut self.data, 0);
        push_i32(&mut self.data, 0);
        let end = self.data.len() as i32;
        patch_i32(&mut self.data, jump_pos, end);
    }

    pub fn push_fixed_items<T, F>(&mut self, values: &[T], write_one: F)
    where
        F: FnMut(&mut OriginalStreamWriter, &T),
    {
        self.push_fixed_iter(values.iter(), write_one);
    }

    pub(crate) fn push_fixed_iter<T>(
        &mut self,
        values: impl ExactSizeIterator<Item = T>,
        mut write_one: impl FnMut(&mut Self, T),
    ) {
        let jump_pos = self.data.len();
        push_i32(&mut self.data, 0);
        push_i32(&mut self.data, values.len() as i32);
        for value in values {
            write_one(self, value);
        }
        let end = self.data.len() as i32;
        patch_i32(&mut self.data, jump_pos, end);
    }

    pub fn push_extend_items<T, F>(&mut self, values: &[T], mut write_one: F)
    where
        F: FnMut(&mut OriginalStreamWriter, &T),
    {
        push_i32(&mut self.data, values.len() as i32);
        for value in values {
            write_one(self, value);
        }
    }

    pub fn push_tid_zero(&mut self) {
        self.push_padding(14);
    }
}

/// Mutually exclusive native local-stream generations. File header sizes alone
/// do not identify these layouts; the VM probes record and array boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NativeLocalLayout {
    #[default]
    Current,
    Legacy,
    Early,
    Indexed,
    ShortElements,
}

impl NativeLocalLayout {
    pub(crate) fn is_indexed(self) -> bool {
        matches!(self, Self::Indexed | Self::ShortElements)
    }

    pub(crate) fn uses_early_records(self) -> bool {
        matches!(self, Self::Early | Self::Indexed | Self::ShortElements)
    }

    pub(crate) fn proc_trailer_bytes(self) -> usize {
        match self {
            Self::ShortElements => 6,
            _ => 7,
        }
    }

    pub(crate) fn indexed_settings_bytes(self) -> usize {
        match self {
            Self::ShortElements => 283,
            Self::Indexed => 303,
            _ => unreachable!("indexed settings require a split-file layout"),
        }
    }

    pub(crate) fn element_capacity(self) -> usize {
        match self {
            Self::ShortElements => 15,
            _ => 31,
        }
    }
}

#[derive(Clone)]
pub struct OriginalStreamReader<'a> {
    // Native 360-byte settings accompany GAN work and wider choice records.
    pub(crate) extended_native: bool,
    rd: Reader<'a>,
    pub(crate) layout: NativeLocalLayout,
}

impl<'a> OriginalStreamReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            rd: Reader::new(data),
            extended_native: false,
            layout: NativeLocalLayout::Current,
        }
    }

    pub fn i32(&mut self) -> Result<i32> {
        self.rd.i32()
    }

    pub fn i64(&mut self) -> Result<i64> {
        self.rd.i64()
    }

    pub fn u16(&mut self) -> Result<u16> {
        self.rd.u16()
    }

    pub fn bool(&mut self) -> Result<bool> {
        Ok(self.rd.u8()? != 0)
    }

    pub fn skip(&mut self, n: usize) -> Result<()> {
        self.rd.take(n).map(|_| ())
    }

    pub fn element(&mut self) -> Result<Vec<i32>> {
        let mut codes = [0i32; 31];
        let capacity = self.layout.element_capacity();
        for dst in &mut codes[..capacity] {
            *dst = self.rd.i32()?;
        }
        let cnt = self.rd.i32()?.clamp(0, capacity as i32) as usize;
        Ok(codes[..cnt].to_vec())
    }

    pub fn skip_element(&mut self) -> Result<()> {
        self.skip((self.layout.element_capacity() + 1) * 4)
    }

    pub fn skip_empty_proc(&mut self) -> Result<()> {
        self.skip(4)?;
        self.skip_element()?;
        self.skip(8)?;
        self.skip(self.layout.proc_trailer_bytes())
    }

    pub fn tid(&mut self) -> Result<[u16; 7]> {
        let mut out = [0u16; 7];
        for v in &mut out {
            *v = self.rd.u16()?;
        }
        Ok(out)
    }

    pub fn take_raw(&mut self, n: usize) -> Result<&'a [u8]> {
        self.rd.take(n)
    }

    pub fn len_bytes(&mut self) -> Result<Vec<u8>> {
        let n = self.rd.i32()?;
        if n < 0 {
            bail!("negative byte length {}", n);
        }
        Ok(self.rd.take(n as usize)?.to_vec())
    }

    pub fn remaining(&self) -> &'a [u8] {
        &self.rd.data[self.rd.pos..]
    }

    /// Called immediately after the window-button disable bytes. Save headers
    /// do not distinguish these layouts. Validate the stack and absolute flag
    /// array boundaries: a voice number can also look like a string length.
    pub(crate) fn detect_local_layout(&mut self) -> Result<()> {
        if self.layout.uses_early_records() {
            return Ok(());
        }
        for legacy in [false, true] {
            if self
                .check_local_layout(legacy, if legacy { 344 } else { 356 })
                .is_ok()
            {
                self.layout = if legacy {
                    NativeLocalLayout::Legacy
                } else {
                    NativeLocalLayout::Current
                };
                return Ok(());
            }
        }
        // Keep existing formats first. The probe also validates all seven
        // absolute flag-array boundaries before selecting this variant.
        if self.check_local_layout(false, 360).is_ok() {
            self.layout = NativeLocalLayout::Current;
            self.extended_native = true;
            return Ok(());
        }
        bail!(
            "unsupported or corrupt local save layout at byte {}",
            self.rd.pos
        )
    }

    /// Probe before the optional full-message string and window buttons.
    /// Early saves omit that string as well as the later font fields.
    pub(crate) fn detect_early_local_layout(&mut self, button_count: usize) {
        let mut probe = self.clone();
        if probe.skip(button_count).is_ok() && probe.check_local_layout(true, 332).is_ok() {
            self.layout = NativeLocalLayout::Early;
        }
    }

    pub(crate) fn check_local_layout(&self, legacy: bool, pod_size: usize) -> Result<()> {
        let mut probe = self.clone();
        if !legacy {
            probe.string()?;
        }
        probe.skip(pod_size)?;
        // Integer stack, string stack, and element-point stack. Bound counts
        // before iterating; this probe must not allocate from untrusted counts.
        for string_stack in [false, true, false] {
            let count = probe.i32()?;
            if count < 0 || count as usize > probe.remaining().len() / 4 {
                bail!("invalid local stack count {count}");
            }
            if string_stack {
                for _ in 0..count {
                    probe.string()?;
                }
            } else {
                probe.skip(count as usize * 4)?;
            }
        }
        probe.skip(12 + 76)?; // Local clocks and system menu POD.
        if probe.layout != NativeLocalLayout::ShortElements {
            probe.string()?; // Fog texture name.
            probe.skip(44 + 8)?; // Fog event and near/far planes.
        }
        for _ in 0..if probe.layout == NativeLocalLayout::ShortElements {
            6
        } else {
            7
        } {
            let jump = probe.i32()?;
            let count = probe.i32()?;
            if count < 0 || count as usize > probe.remaining().len() / 4 {
                bail!("invalid local flag count {count}");
            }
            probe.skip(count as usize * 4)?;
            if jump < 0 || jump as usize != probe.rd.pos {
                bail!("invalid local flag boundary {jump}");
            }
        }
        Ok(())
    }

    pub(crate) fn count(&mut self, min_record_bytes: usize) -> Result<usize> {
        let pos = self.rd.pos;
        let count = self.i32()?;
        anyhow::ensure!(
            count >= 0 && count as usize <= self.remaining().len() / min_record_bytes,
            "invalid record count {count} at byte {pos}"
        );
        Ok(count as usize)
    }

    pub fn string(&mut self) -> Result<String> {
        let pos = self.rd.pos;
        self.rd
            .str_len()
            .with_context(|| format!("string at byte {pos}"))
    }

    fn finish_fixed_array(&mut self, jump: i32) -> Result<()> {
        if jump < 0 {
            bail!("negative fixed-array jump {}", jump);
        }
        let jump = jump as usize;
        if jump > self.rd.data.len() {
            bail!(
                "fixed-array jump out of bounds: jump {}, stream {}",
                jump,
                self.rd.data.len()
            );
        }
        if self.rd.pos > jump {
            bail!(
                "fixed-array reader overran jump: pos {}, jump {}",
                self.rd.pos,
                jump
            );
        }
        self.rd.pos = jump;
        Ok(())
    }

    pub fn fixed_i32_list(&mut self) -> Result<Vec<i64>> {
        let jump = self.rd.i32()?;
        let cnt = self.count(1)?;
        // A byte bound alone cannot predict the heap size of a nested VM
        // record. Grow as records decode instead of reserving the entire list.
        let mut out = Vec::with_capacity(cnt.min(64));
        for _ in 0..cnt {
            out.push(self.rd.i32()? as i64);
        }
        self.finish_fixed_array(jump)?;
        Ok(out)
    }

    pub fn fixed_str_list(&mut self) -> Result<Vec<String>> {
        let jump = self.rd.i32()?;
        let cnt = self.count(1)?;
        // A byte bound alone cannot predict the heap size of a nested VM
        // record. Grow as records decode instead of reserving the entire list.
        let mut out = Vec::with_capacity(cnt.min(64));
        for _ in 0..cnt {
            out.push(self.rd.str_len()?);
        }
        self.finish_fixed_array(jump)?;
        Ok(out)
    }

    pub fn extend_i32_list(&mut self) -> Result<Vec<i64>> {
        let cnt = self.count(1)?;
        // A byte bound alone cannot predict the heap size of a nested VM
        // record. Grow as records decode instead of reserving the entire list.
        let mut out = Vec::with_capacity(cnt.min(64));
        for _ in 0..cnt {
            out.push(self.rd.i32()? as i64);
        }
        Ok(out)
    }

    /// Inspect a uniform array without consuming its absolute end offset.
    /// Empty arrays must end immediately after the count.
    pub(crate) fn fixed_record_size(&self) -> Result<Option<usize>> {
        let mut probe = self.clone();
        let jump = probe.i32()?;
        let count = probe.count(1)?;
        let start = probe.rd.pos;
        probe.finish_fixed_array(jump)?;
        let bytes = probe.rd.pos - start;
        if count == 0 {
            anyhow::ensure!(bytes == 0, "unexpected data after empty array");
            return Ok(None);
        }
        anyhow::ensure!(bytes.is_multiple_of(count), "unequal fixed record sizes");
        Ok(Some(bytes / count))
    }

    /// Try a record layout without reading into the next section. Only
    /// advance the caller when every byte up to the absolute jump is used.
    pub(crate) fn exact_fixed_items<T>(
        &mut self,
        max_count: usize,
        mut read_one: impl FnMut(&mut Self, usize) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut probe = self.clone();
        let end = usize::try_from(probe.i32()?).context("negative fixed-array end")?;
        probe.rd.data = self.rd.data.get(..end).context("fixed-array end beyond stream")?;
        // Disabled slots still count even when their serialized size is zero.
        let count = usize::try_from(probe.i32()?).context("negative fixed-array count")?;
        anyhow::ensure!(count <= max_count, "fixed-array count {count} exceeds {max_count}");
        let mut out = Vec::with_capacity(count.min(64));
        for index in 0..count {
            let offset = probe.rd.pos;
            out.push(read_one(&mut probe, index)
                .with_context(|| format!("item {index} at byte {offset}"))?);
        }
        anyhow::ensure!(probe.rd.pos == end, "array ends at {}, expected {end}", probe.rd.pos);
        self.rd.pos = end;
        Ok(out)
    }

    pub fn fixed_items<T, F>(&mut self, mut read_one: F) -> Result<Vec<T>>
    where
        F: FnMut(&mut OriginalStreamReader<'a>) -> Result<T>,
    {
        let jump = self.rd.i32()?;
        let cnt = self.count(1)?;
        // A byte bound alone cannot predict the heap size of a nested VM
        // record. Grow as records decode instead of reserving the entire list.
        let mut out = Vec::with_capacity(cnt.min(64));
        for _ in 0..cnt {
            out.push(read_one(self)?);
        }
        self.finish_fixed_array(jump)?;
        Ok(out)
    }

    pub fn extend_items<T, F>(&mut self, mut read_one: F) -> Result<Vec<T>>
    where
        F: FnMut(&mut OriginalStreamReader<'a>) -> Result<T>,
    {
        let cnt = self.count(1)?;
        // A byte bound alone cannot predict the heap size of a nested VM
        // record. Grow as records decode instead of reserving the entire list.
        let mut out = Vec::with_capacity(cnt.min(64));
        for _ in 0..cnt {
            out.push(read_one(self)?);
        }
        Ok(out)
    }

    pub fn skip_fixed_items<F>(&mut self, mut skip_one: F) -> Result<()>
    where
        F: FnMut(&mut OriginalStreamReader<'a>) -> Result<()>,
    {
        let jump = self.rd.i32()?;
        let cnt = self.count(1)?;
        for _ in 0..cnt {
            skip_one(self)?;
        }
        self.finish_fixed_array(jump)
    }
}

pub fn save_dir(project_dir: &Path) -> PathBuf {
    if let Some(user) = crate::host_scope::user_root() {
        return user;
    }
    #[cfg(any(feature = "nfs", feature = "smb"))]
    if let Ok(Some(user)) = game_network::fs::user_root(project_dir) {
        return user;
    }
    #[cfg(target_os = "horizon")]
    {
        // An embedded game payload mounts its RomFS read-only, so saves must
        // live on the SD card. Reuse the runtime's SD layout so a game keeps
        // its saves whether it is deployed as loose files or packed in an NSP.
        if project_dir.to_string_lossy().starts_with("romfs:") {
            return PathBuf::from("sdmc:/switch/siglus_rs/game/savedata");
        }
    }
    project_dir.join("savedata")
}

pub fn original_save_no(
    save_cnt: usize,
    quick_save_cnt: usize,
    kind: SaveKind,
    idx: usize,
) -> usize {
    match kind {
        SaveKind::Normal => idx,
        SaveKind::Quick => save_cnt + idx,
        SaveKind::End => save_cnt + quick_save_cnt + idx,
    }
}

pub fn save_file_path_for_no(project_dir: &Path, save_no: usize) -> PathBuf {
    save_dir(project_dir).join(format!("{save_no:04}.sav"))
}

pub fn save_file_path_with_counts(
    project_dir: &Path,
    save_cnt: usize,
    quick_save_cnt: usize,
    kind: SaveKind,
    idx: usize,
) -> PathBuf {
    save_file_path_for_no(
        project_dir,
        original_save_no(save_cnt, quick_save_cnt, kind, idx),
    )
}

pub fn slot_save_no(project_dir: &Path, kind: SaveKind, idx: usize) -> usize {
    let save_cnt = configured_count(project_dir, false);
    let quick_save_cnt = configured_count(project_dir, true);
    original_save_no(save_cnt, quick_save_cnt, kind, idx)
}

pub fn save_file_path(project_dir: &Path, kind: SaveKind, idx: usize) -> PathBuf {
    save_file_path_for_no(project_dir, slot_save_no(project_dir, kind, idx))
}

pub fn thumb_candidate_paths_for_no(project_dir: &Path, save_no: usize) -> [PathBuf; 2] {
    let stem = format!("{save_no:04}");
    let dir = save_dir(project_dir);
    [
        dir.join(format!("{stem}.png")),
        dir.join(format!("{stem}.bmp")),
    ]
}

pub fn thumb_candidate_paths_with_counts(
    project_dir: &Path,
    save_cnt: usize,
    quick_save_cnt: usize,
    kind: SaveKind,
    idx: usize,
) -> [PathBuf; 2] {
    thumb_candidate_paths_for_no(
        project_dir,
        original_save_no(save_cnt, quick_save_cnt, kind, idx),
    )
}

/// The integrated worker reads a single opened version. Header probes
/// request only the native prefix, even for multi-megabyte save streams.
fn read_prefix(reader: &dyn crysirror_core::service::AssetReader, len: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; len];
    let mut pos = 0;
    while pos < len {
        let n = reader.read_at(pos as u64, &mut bytes[pos..])?;
        anyhow::ensure!(n > 0 && n <= len - pos, "short Siglus save read");
        pos += n;
    }
    Ok(bytes)
}

/// Missing is distinct from inaccessible. In particular, a failed read
/// during a swap must never cause deletion of the other side.
pub(crate) fn read_slot_bytes(path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    if let Some((storage, target)) = crate::host_scope::save_target(path)? {
        let reader = match storage.open_read(&target) {
            Ok(reader) => reader,
            Err(crysirror_core::Error::NotFound) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let len = usize::try_from(reader.len()?)?;
        anyhow::ensure!(len <= limit, "Siglus slot size limit");
        return read_prefix(reader.as_ref(), len).map(Some);
    }
    let info = match fs::symlink_metadata(path) {
        Ok(info) => info,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    anyhow::ensure!(
        info.is_file() && info.len() <= limit as u64,
        "invalid Siglus slot file"
    );
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(info.len() + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 == info.len(),
        "Siglus slot size changed during read"
    );
    Ok(Some(bytes))
}

pub(crate) fn remove_slot_file(path: &Path) -> Result<()> {
    if let Some((storage, target)) = crate::host_scope::save_target(path)? {
        storage.remove(&target)?;
    } else {
        fs::remove_file(path)?;
    }
    crate::native_vm::resource::invalidate_game_path_cache(path);
    Ok(())
}

pub(crate) fn save_exists(path: &Path) -> Result<bool> {
    if let Some((storage, target)) = crate::host_scope::save_target(path)? {
        return match storage.open_read(&target) {
            Ok(_) => Ok(true),
            Err(crysirror_core::Error::NotFound) => Ok(false),
            Err(error) => Err(error.into()),
        };
    }
    Ok(crate::native_vm::resource::resolve_windows_case_insensitive_file(path)?.is_some())
}

fn read_user_data(path: &Path) -> Result<Vec<u8>> {
    if let Some((storage, target)) = crate::host_scope::save_target(path)? {
        return Ok(storage.read(&target)?);
    }
    crate::native_vm::resource::read_file_bytes(path)
}

pub fn read_header_from_path(path: &Path) -> Result<OriginalSaveHeader> {
    if let Some((storage, target)) = crate::host_scope::save_target(path)? {
        let reader = storage.open_read(&target)?;
        let len = usize::try_from(reader.len()?)?;
        let prefix = read_prefix(reader.as_ref(), len.min(SAVE_HEADER_SIZE))?;
        return OriginalSaveHeader::from_file_prefix(&prefix, len);
    }
    // Native C_tnm_save_cache::load_cache() reads only
    // sizeof(S_tnm_save_header). Do not pull the packed local-save payload
    // into memory just to answer LOAD_SCENE metadata queries.
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    {
        let mut file = crate::native_vm::resource::open_game_file(path)
            .with_context(|| format!("open save header {}", path.display()))?;
        let file_len = file.metadata()?.len() as usize;
        let mut data = vec![0u8; file_len.min(SAVE_HEADER_SIZE)];
        file.read_exact(&mut data)
            .with_context(|| format!("read save header {}", path.display()))?;
        OriginalSaveHeader::from_file_prefix(&data, file_len)
    }

    // The browser VFS currently exposes whole-file reads only. Preserve that
    // backend while keeping the native path faithful to C_file::read(header).
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        let data = crate::native_vm::resource::read_file_bytes(path)
            .with_context(|| format!("read save header {}", path.display()))?;
        OriginalSaveHeader::from_file_prefix(&data[..data.len().min(SAVE_HEADER_SIZE)], data.len())
    }
}

pub fn read_header(project_dir: &Path, kind: SaveKind, idx: usize) -> Option<OriginalSaveHeader> {
    let path = save_file_path(project_dir, kind, idx);
    read_header_from_path(&path).ok()
}

pub fn read_slot(project_dir: &Path, kind: SaveKind, idx: usize) -> Option<SaveSlotState> {
    read_header(project_dir, kind, idx).map(|h| h.to_slot())
}

pub fn read_slot_from_path(path: &Path) -> Option<SaveSlotState> {
    read_header_from_path(path).ok().map(|h| h.to_slot())
}

/// Complete the encode before publishing. Desktop sessions use the same
/// client save capability as the rest of the runtime.
pub(crate) fn publish_save(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some((storage, target)) = crate::host_scope::save_target(path)? {
        storage.write_atomic(&target, bytes)?;
    } else {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, bytes)?;
    }
    crate::native_vm::resource::invalidate_game_path_cache(path);
    Ok(())
}

/// Only the requested part of the current file may change. In particular,
/// the cached slot may refer to an older file at the same number.
pub(crate) enum HeaderEdit<'a> {
    Comment(&'a str),
    Flags(&'a [i64]),
}

impl HeaderEdit<'_> {
    fn encode(self, header: &OriginalSaveHeader) -> Result<(usize, Vec<u8>)> {
        anyhow::ensure!(
            (header.major_version, header.minor_version) == (1, 0),
            "unsupported Siglus slot version"
        );
        // All three layouts place the two comments and flag table directly
        // before the packed length(s). The split layout has two lengths.
        let sizes = match header.layout {
            LocalSaveLayout::LegacySplit { .. } => 8,
            _ => 4,
        };
        let flags = header.header_size() - sizes - SAVE_FLAG_MAX_CNT * 4;
        let mut bytes = Vec::new();
        let start = match self {
            Self::Comment(text) => {
                push_utf16_fixed(&mut bytes, text, SAVE_COMMENT_MAX_LEN);
                flags - (SAVE_COMMENT_MAX_LEN + SAVE_COMMENT2_MAX_LEN) * 2
            }
            Self::Flags(values) => {
                for &value in values.iter().take(SAVE_FLAG_MAX_CNT) {
                    push_i32(&mut bytes, value as i32);
                }
                flags
            }
        };
        Ok((start, bytes))
    }
}

pub(crate) fn write_header_in_place(path: &Path, edit: HeaderEdit<'_>) -> Result<()> {
    // Native unscoped sessions retain the original rb+ behavior.
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    if crate::host_scope::save_target(path)?.is_none() {
        use std::io::{Seek, SeekFrom};
        let (start, bytes) = edit.encode(&read_header_from_path(path)?)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .with_context(|| format!("open save header for update {}", path.display()))?;
        file.seek(SeekFrom::Start(start as u64))?;
        file.write_all(&bytes)
            .with_context(|| format!("write save header {}", path.display()))?;
        crate::native_vm::resource::invalidate_game_path_cache(path);
        return Ok(());
    }

    // Client storage publishes complete files atomically.
    let limit = MAX_UNPACKED_BYTES.min(crysirror_core::limits::LARGE_ASSET_BYTES as usize);
    let mut data = read_slot_bytes(path, limit)?.context("missing Siglus slot")?;
    let header = OriginalSaveHeader::from_file_prefix(&data, data.len())?;
    let (start, bytes) = edit.encode(&header)?;
    let field = &mut data[start..start + bytes.len()];
    if field == bytes {
        return Ok(());
    }
    field.copy_from_slice(&bytes);
    publish_save(path, &data)
}

pub fn write_local_save_file(
    path: &Path,
    slot: &SaveSlotState,
    env: &OriginalLocalSaveEnvelope,
) -> Result<()> {
    let out = encode_local_save(slot, env)?;
    publish_save(path, &out).with_context(|| format!("write local save {}", path.display()))
}

pub(crate) fn encode_local_save(
    slot: &SaveSlotState,
    env: &OriginalLocalSaveEnvelope,
) -> Result<Vec<u8>> {
    // Refuse a slot that our reader cannot reopen. Count the streams before
    // allocating the combined payload, then include strings and framing.
    anyhow::ensure!(
        env.sel_saves.len() <= MAX_SNAPSHOT_COUNT,
        "too many Siglus selection saves"
    );
    let mut remaining = MAX_UNPACKED_BYTES - 4; // root child count
    for entry in std::iter::once(env).chain(env.sel_saves.iter().map(Arc::as_ref)) {
        remaining = remaining
            .checked_sub(entry.flat_save_bytes())
            .context("Siglus save streams exceed size limit")?;
    }
    let payload = env.to_bytes();
    debug_assert_eq!(payload.len(), MAX_UNPACKED_BYTES - remaining);
    anyhow::ensure!(
        payload.len() <= MAX_UNPACKED_BYTES,
        "Siglus save exceeds size limit"
    );
    let packed = pack_buffer(&payload);
    let header = OriginalSaveHeader::from_slot(slot, packed.len());
    let mut out = header.to_bytes();
    out.extend_from_slice(&packed);

    Ok(out)
}

pub fn write_slot_file(path: &Path, slot: &SaveSlotState) -> Result<()> {
    let env = OriginalLocalSaveEnvelope::empty_from_slot(slot);
    write_local_save_file(path, slot, &env)
}

pub fn read_local_save_file(
    path: &Path,
) -> Result<(OriginalSaveHeader, OriginalLocalSaveEnvelope)> {
    let data = read_user_data(path)
        .with_context(|| format!("read save file {}", path.display()))?;
    parse_local_save(&data)
}

pub(crate) fn parse_local_save(data: &[u8]) -> Result<(OriginalSaveHeader, OriginalLocalSaveEnvelope)> {
    if data.len() < LEGACY_SAVE_HEADER_SIZE {
        bail!("save file too short: {} bytes", data.len());
    }
    let header = OriginalSaveHeader::from_file_prefix(data, data.len())?;
    let env = match header.layout {
        LocalSaveLayout::LegacySplit { local_ex_data_size } => {
            read_split_local_save(data, &header, local_ex_data_size)
        }
        LocalSaveLayout::CurrentEnvelope | LocalSaveLayout::LegacyEnvelope => {
            read_enveloped_local_save(data, &header)
        }
    }
    .with_context(|| format!("decode local save ({:?})", header.layout))?;
    Ok((header, env))
}

fn unpack_local_save_part(data: &[u8], start: usize, size: i32) -> Result<(Vec<u8>, usize)> {
    anyhow::ensure!(size >= 0, "negative local save payload size: {size}");
    let end = start
        .checked_add(size as usize)
        .ok_or_else(|| anyhow!("save data size overflow"))?;
    if end > data.len() {
        bail!("save payload truncated: need {}, have {}", end, data.len());
    }
    Ok((unpack_buffer(&data[start..end])?, end))
}

fn read_enveloped_local_save(
    data: &[u8],
    header: &OriginalSaveHeader,
) -> Result<OriginalLocalSaveEnvelope> {
    let (payload, _) = unpack_local_save_part(data, header.header_size(), header.data_size)?;
    let mut env = read_envelope(&mut Reader::new(&payload), true, header.layout.is_legacy())?;
    if header.layout.is_legacy() {
        env.title = header.title.clone();
        env.message = header.message.clone();
        env.full_message = header.full_message.clone();
    }
    Ok(env)
}

fn read_split_local_save(
    data: &[u8],
    header: &OriginalSaveHeader,
    local_ex_data_size: i32,
) -> Result<OriginalLocalSaveEnvelope> {
    // This generation stores the raw VM and extra streams in separate LZSS
    // blocks, without an envelope or selection snapshots. Metadata is in the header.
    let (local_stream, end) = unpack_local_save_part(data, header.header_size(), header.data_size)
        .context("unpack local stream")?;
    let (local_ex_stream, _) = unpack_local_save_part(data, end, local_ex_data_size)
        .context("unpack local extra stream")?;
    Ok(OriginalLocalSaveEnvelope::from_slot_with_streams(
        &header.to_slot(),
        local_stream,
        local_ex_stream,
    ))
}

pub fn write_global_save_file(project_dir: &Path, global_stream: &[u8]) -> Result<()> {
    let packed = pack_buffer(global_stream);
    let header = OriginalGlobalSaveHeader {
        major_version: 2,
        minor_version: 0,
        global_data_size: packed.len() as i32,
    };
    let path = save_dir(project_dir).join("global.sav");

    let mut out = header.to_bytes();
    out.extend_from_slice(&packed);
    publish_save(&path, &out).with_context(|| format!("write global save {}", path.display()))
}

pub fn read_global_save_file(project_dir: &Path) -> Result<(OriginalGlobalSaveHeader, Vec<u8>)> {
    let path = save_dir(project_dir).join("global.sav");
    let data = read_user_data(&path)
        .with_context(|| format!("read global save file {}", path.display()))?;
    parse_global_save(&data)
}

pub(crate) fn parse_global_save(data: &[u8]) -> Result<(OriginalGlobalSaveHeader, Vec<u8>)> {
    if data.len() < GLOBAL_SAVE_HEADER_SIZE {
        bail!("global save file too short: {} bytes", data.len());
    }
    let header = OriginalGlobalSaveHeader::from_bytes(&data[..GLOBAL_SAVE_HEADER_SIZE])?;
    let size = header.global_data_size.max(0) as usize;
    let end = GLOBAL_SAVE_HEADER_SIZE
        .checked_add(size)
        .ok_or_else(|| anyhow!("global save data size overflow"))?;
    if end > data.len() {
        bail!(
            "global save payload truncated: need {}, have {}",
            end,
            data.len()
        );
    }
    let payload = unpack_buffer(&data[GLOBAL_SAVE_HEADER_SIZE..end])?;
    Ok((header, payload))
}

/// Write the original per-scene read-flag file (`savedata/read.sav`).
///
/// C++ stores every scene row by scene name, followed by the exact byte count
/// and one byte per read flag.  Keeping the scene name is important because
/// scene indices can move when scripts are rebuilt.
pub(crate) fn write_read_save_file(
    project_dir: &Path,
    scene_rows: &[(String, Vec<u8>)],
    retained: &[(String, Vec<u8>)],
) -> Result<()> {
    let count = scene_rows.len() + retained.len();
    anyhow::ensure!(count <= 1_000_000, "too many read flag rows: {count}");
    let mut stream = OriginalStreamWriter::new();
    for (scene_name, flags) in scene_rows.iter().chain(retained) {
        stream.push_str(scene_name);
        stream.push_i32(flags.len().min(i32::MAX as usize) as i32);
        stream.push_raw(flags);
    }
    let packed = pack_buffer(&stream.into_inner());
    let path = save_dir(project_dir).join("read.sav");

    let mut out = Vec::with_capacity(16 + packed.len());
    push_i32(&mut out, 1);
    push_i32(&mut out, 0);
    push_i32(&mut out, packed.len().min(i32::MAX as usize) as i32);
    push_i32(&mut out, count as i32);
    out.extend_from_slice(&packed);
    publish_save(&path, &out).with_context(|| format!("write read save {}", path.display()))
}

/// Read `savedata/read.sav` without assigning rows to current scene indices.
/// The caller performs the original name lookup and exact flag-count check.
pub fn read_read_save_file(project_dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let path = save_dir(project_dir).join("read.sav");
    let data = read_user_data(&path)
        .with_context(|| format!("read read save file {}", path.display()))?;
    parse_read_save(&data)
}

pub(crate) fn parse_read_save(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    if data.len() < 16 {
        bail!("read save header too short: {}", data.len());
    }
    let mut header = Reader::new(&data[..16]);
    let major = header.i32()?;
    let minor = header.i32()?;
    let packed_size = header.i32()?;
    let scene_count = header.i32()?;
    if major != 1 || minor != 0 {
        bail!("unsupported read save version {}.{}", major, minor);
    }
    if packed_size < 0 || scene_count < 0 {
        bail!(
            "invalid read save header: packed_size={} scene_count={}",
            packed_size,
            scene_count
        );
    }
    let end = 16usize
        .checked_add(packed_size as usize)
        .ok_or_else(|| anyhow!("read save size overflow"))?;
    if end > data.len() {
        bail!(
            "read save payload truncated: need {}, have {}",
            end,
            data.len()
        );
    }
    let payload = unpack_buffer(&data[16..end])?;
    let mut rd = OriginalStreamReader::new(&payload);
    // Every row needs at least a string length and a flag count.
    anyhow::ensure!(
        scene_count as usize <= payload.len() / 8 && scene_count <= 1_000_000,
        "invalid read save scene count {scene_count}"
    );
    let mut rows = Vec::with_capacity(scene_count as usize);
    for _ in 0..scene_count as usize {
        let scene_name = rd.string()?;
        let count = rd.i32()?;
        if count < 0 {
            bail!(
                "negative read flag count {} for scene {}",
                count,
                scene_name
            );
        }
        let flags = rd.take_raw(count as usize)?.to_vec();
        rows.push((scene_name, flags));
    }
    Ok(rows)
}

pub fn write_config_save_file(project_dir: &Path, config_stream: &[u8]) -> Result<()> {
    let packed = pack_buffer(config_stream);
    let header = OriginalConfigSaveHeader {
        major_version: 1,
        minor_version: 4,
        config_data_size: packed.len() as i32,
    };
    let path = save_dir(project_dir).join("config.sav");

    let mut out = header.to_bytes();
    out.extend_from_slice(&packed);
    publish_save(&path, &out).with_context(|| format!("write config save {}", path.display()))
}

pub fn read_config_save_file(project_dir: &Path) -> Result<(OriginalConfigSaveHeader, Vec<u8>)> {
    let path = save_dir(project_dir).join("config.sav");
    let data = read_user_data(&path)
        .with_context(|| format!("read config save file {}", path.display()))?;
    parse_config_save(&data)
}

pub(crate) fn parse_config_save(data: &[u8]) -> Result<(OriginalConfigSaveHeader, Vec<u8>)> {
    if data.len() < CONFIG_SAVE_HEADER_SIZE {
        bail!("config save file too short: {} bytes", data.len());
    }
    let header = OriginalConfigSaveHeader::from_bytes(&data[..CONFIG_SAVE_HEADER_SIZE])?;
    if header.major_version != 1 || header.minor_version < 0 {
        bail!(
            "unsupported config save version {}.{}",
            header.major_version,
            header.minor_version
        );
    }
    let size = header.config_data_size.max(0) as usize;
    let end = CONFIG_SAVE_HEADER_SIZE
        .checked_add(size)
        .ok_or_else(|| anyhow!("config save data size overflow"))?;
    if end > data.len() {
        bail!(
            "config save payload truncated: need {}, have {}",
            end,
            data.len()
        );
    }
    let payload = unpack_buffer(&data[CONFIG_SAVE_HEADER_SIZE..end])?;
    Ok((header, payload))
}

pub fn pack_buffer(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + src.len() + src.len().div_ceil(8));
    push_u32(&mut out, 0);
    push_u32(&mut out, src.len() as u32);
    for chunk in src.chunks(8) {
        let mut flag = 0u8;
        for i in 0..chunk.len() {
            flag |= 1u8 << i;
        }
        out.push(flag);
        out.extend_from_slice(chunk);
    }
    let arc_size = out.len() as u32;
    out[0..4].copy_from_slice(&arc_size.to_le_bytes());
    tpc_xor(&mut out);
    out
}

pub fn unpack_buffer(src: &[u8]) -> Result<Vec<u8>> {
    let mut data = src.to_vec();
    tpc_xor(&mut data);
    if data.len() < 8 {
        bail!("lzss payload too short");
    }
    let arc_size = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
    let org_size = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    if arc_size > data.len() {
        bail!("lzss arc_size out of bounds: {} > {}", arc_size, data.len());
    }
    // Two bytes encode at most 17 output bytes. Reject impossible sizes
    // before reserving memory, including on 32-bit console builds.
    anyhow::ensure!(
        arc_size >= 8 && org_size <= (arc_size - 8).saturating_mul(9)
            && org_size <= MAX_UNPACKED_BYTES,
        "invalid Siglus save expansion size {org_size}"
    );
    let mut out = Vec::new();
    out.try_reserve_exact(org_size)?;
    let mut p = 8usize;
    while out.len() < org_size {
        if p >= arc_size {
            bail!("lzss payload ended before output was complete");
        }
        let mut flags = data[p];
        p += 1;
        for _ in 0..8 {
            if out.len() >= org_size {
                break;
            }
            if flags & 1 != 0 {
                if p >= arc_size {
                    bail!("lzss literal out of bounds");
                }
                out.push(data[p]);
                p += 1;
            } else {
                if p + 2 > arc_size {
                    bail!("lzss backref out of bounds");
                }
                let token = u16::from_le_bytes([data[p], data[p + 1]]);
                p += 2;
                let offset = (token >> 4) as usize;
                let len = ((token & 0x0f) as usize) + 2;
                if offset == 0 || offset > out.len() {
                    bail!(
                        "lzss invalid backref offset {} at out {}",
                        offset,
                        out.len()
                    );
                }
                let base = out.len() - offset;
                for i in 0..len {
                    let b = out[base + i];
                    out.push(b);
                    if out.len() >= org_size {
                        break;
                    }
                }
            }
            flags >>= 1;
        }
    }
    Ok(out)
}

pub fn configured_count(project_dir: &Path, quick: bool) -> usize {
    let keys: [&str; 2] = if quick {
        ["#QUICK_SAVE.CNT", "QUICK_SAVE.CNT"]
    } else {
        ["#SAVE.CNT", "SAVE.CNT"]
    };
    configured_usize_any(project_dir, &keys, if quick { 3 } else { 10 }).min(10000)
}

pub fn configured_flag_count(project_dir: &Path) -> usize {
    configured_usize_any(project_dir, &["#FLAG.CNT", "FLAG.CNT"], 1000).min(10000)
}

pub fn configured_mwnd_waku_btn_count(project_dir: &Path) -> usize {
    configured_usize_any(project_dir, &["#WAKU.BTN.CNT", "WAKU.BTN.CNT"], 8).min(256)
}

fn configured_usize_any(_project_dir: &Path, _keys: &[&str], default_value: usize) -> usize {
    default_value
}

fn patch_i32(out: &mut [u8], off: usize, v: i32) {
    out[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn push_i32(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_i64(out: &mut Vec<u8>, v: i64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_str_len(out: &mut Vec<u8>, s: &str) {
    let utf16: Vec<u16> = s.encode_utf16().collect();
    push_i32(out, utf16.len().min(i32::MAX as usize) as i32);
    for ch in utf16 {
        out.extend_from_slice(&ch.to_le_bytes());
    }
}

fn push_utf16_fixed(out: &mut Vec<u8>, s: &str, units: usize) {
    let mut written = 0usize;
    for ch in s.encode_utf16().take(units.saturating_sub(1)) {
        out.extend_from_slice(&ch.to_le_bytes());
        written += 1;
    }
    while written < units {
        out.extend_from_slice(&0u16.to_le_bytes());
        written += 1;
    }
}

#[derive(Clone)]
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| anyhow!("reader overflow"))?;
        if end > self.data.len() {
            bail!(
                "reader out of bounds: need {}, have {}",
                end,
                self.data.len()
            );
        }
        let out = &self.data[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn i32(&mut self) -> Result<i32> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes(b.try_into().unwrap()))
    }

    fn u8(&mut self) -> Result<u8> {
        let b = self.take(1)?;
        Ok(b[0])
    }

    fn u16(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes(b.try_into().unwrap()))
    }

    fn i64(&mut self) -> Result<i64> {
        let b = self.take(8)?;
        Ok(i64::from_le_bytes(b.try_into().unwrap()))
    }

    fn utf16_fixed(&mut self, units: usize) -> Result<String> {
        let bytes = self.take(units * 2)?;
        let mut u16s = Vec::new();
        for i in 0..units {
            let p = i * 2;
            let w = u16::from_le_bytes([bytes[p], bytes[p + 1]]);
            if w == 0 {
                break;
            }
            u16s.push(w);
        }
        Ok(String::from_utf16_lossy(&u16s))
    }

    fn str_len(&mut self) -> Result<String> {
        let offset = self.pos;
        let len = self.i32()?;
        if len < 0 {
            bail!("negative string length {} at byte offset {}", len, offset);
        }
        let len = len as usize;
        let bytes = self.take(len * 2)?;
        let mut u16s = Vec::with_capacity(len);
        for i in 0..len {
            let p = i * 2;
            u16s.push(u16::from_le_bytes([bytes[p], bytes[p + 1]]));
        }
        Ok(String::from_utf16_lossy(&u16s))
    }
}

fn tpc_xor(data: &mut [u8]) {
    for (i, b) in data.iter_mut().enumerate() {
        *b ^= TPC_ANGOU_TABLE[i & 0xff];
    }
}

const TPC_ANGOU_TABLE: [u8; 256] = [
    0x8b, 0xe5, 0x5d, 0xc3, 0xa1, 0xe0, 0x30, 0x44, 0x00, 0x85, 0xc0, 0x74, 0x09, 0x5f, 0x5e, 0x33,
    0xc0, 0x5b, 0x8b, 0xe5, 0x5d, 0xc3, 0x8b, 0x45, 0x0c, 0x85, 0xc0, 0x75, 0x14, 0x8b, 0x55, 0xec,
    0x83, 0xc2, 0x20, 0x52, 0x6a, 0x00, 0xe8, 0xf5, 0x28, 0x01, 0x00, 0x83, 0xc4, 0x08, 0x89, 0x45,
    0x0c, 0x8b, 0x45, 0xe4, 0x6a, 0x00, 0x6a, 0x00, 0x50, 0x53, 0xff, 0x15, 0x34, 0xb1, 0x43, 0x00,
    0x8b, 0x45, 0x10, 0x85, 0xc0, 0x74, 0x05, 0x8b, 0x4d, 0xec, 0x89, 0x08, 0x8a, 0x45, 0xf0, 0x84,
    0xc0, 0x75, 0x78, 0xa1, 0xe0, 0x30, 0x44, 0x00, 0x8b, 0x7d, 0xe8, 0x8b, 0x75, 0x0c, 0x85, 0xc0,
    0x75, 0x44, 0x8b, 0x1d, 0xd0, 0xb0, 0x43, 0x00, 0x85, 0xff, 0x76, 0x37, 0x81, 0xff, 0x00, 0x00,
    0x04, 0x00, 0x6a, 0x00, 0x76, 0x43, 0x8b, 0x45, 0xf8, 0x8d, 0x55, 0xfc, 0x52, 0x68, 0x00, 0x00,
    0x04, 0x00, 0x56, 0x50, 0xff, 0x15, 0x2c, 0xb1, 0x43, 0x00, 0x6a, 0x05, 0xff, 0xd3, 0xa1, 0xe0,
    0x30, 0x44, 0x00, 0x81, 0xef, 0x00, 0x00, 0x04, 0x00, 0x81, 0xc6, 0x00, 0x00, 0x04, 0x00, 0x85,
    0xc0, 0x74, 0xc5, 0x8b, 0x5d, 0xf8, 0x53, 0xe8, 0xf4, 0xfb, 0xff, 0xff, 0x8b, 0x45, 0x0c, 0x83,
    0xc4, 0x04, 0x5f, 0x5e, 0x5b, 0x8b, 0xe5, 0x5d, 0xc3, 0x8b, 0x55, 0xf8, 0x8d, 0x4d, 0xfc, 0x51,
    0x57, 0x56, 0x52, 0xff, 0x15, 0x2c, 0xb1, 0x43, 0x00, 0xeb, 0xd8, 0x8b, 0x45, 0xe8, 0x83, 0xc0,
    0x20, 0x50, 0x6a, 0x00, 0xe8, 0x47, 0x28, 0x01, 0x00, 0x8b, 0x7d, 0xe8, 0x89, 0x45, 0xf4, 0x8b,
    0xf0, 0xa1, 0xe0, 0x30, 0x44, 0x00, 0x83, 0xc4, 0x08, 0x85, 0xc0, 0x75, 0x56, 0x8b, 0x1d, 0xd0,
    0xb0, 0x43, 0x00, 0x85, 0xff, 0x76, 0x49, 0x81, 0xff, 0x00, 0x00, 0x04, 0x00, 0x6a, 0x00, 0x76,
];

#[cfg(test)]
mod local_layout_tests {
    use super::*;

    #[test]
    fn impossible_sizes_fail_before_allocating_native_records() {
        let mut flags = Vec::new();
        for field in [1i32, 0, 8, i32::MAX] {
            flags.extend(field.to_le_bytes());
        }
        flags.extend(pack_buffer(&[]));
        assert!(parse_read_save(&flags).is_err());

        let mut payload = pack_buffer(&[]);
        tpc_xor(&mut payload);
        payload[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        tpc_xor(&mut payload);
        assert!(unpack_buffer(&payload).is_err());

        // Seven ID words and five empty strings precede the stream lengths.
        for field in 0..3 {
            let mut bytes = [0u8; 46];
            bytes[34 + field * 4..38 + field * 4].copy_from_slice(&(-1i32).to_le_bytes());
            assert!(OriginalLocalSaveEnvelope::from_bytes(&bytes).is_err());
        }
    }

    #[test]
    fn resume_position_uses_the_header_generation() {
        let mut h = OriginalSaveHeader::default();
        let mut w = OriginalStreamWriter::new();
        w.push_str("entry");
        w.push_i32(88);
        w.push_i32(4);
        let mut bytes = w.into_inner();
        h.validate_resume_position(&bytes).unwrap();
        bytes.pop();
        assert!(h.validate_resume_position(&bytes).is_err());
        let mut pos = [0u8; 12];
        assert!(h.validate_resume_position(&pos).is_err());
        h.layout = LocalSaveLayout::LegacySplit { local_ex_data_size: 0 };
        h.validate_resume_position(&pos).unwrap();
        for field in [0, 8] {
            pos[field..field+4].copy_from_slice(&(-1i32).to_le_bytes());
            assert!(h.validate_resume_position(&pos).is_err());
            pos[field..field+4].fill(0);
        }
    }

    fn local_prefix(legacy: bool, voice: i32, font: &str) -> (Vec<u8>, usize) {
        let mut w = OriginalStreamWriter::new();
        // Exercise absolute array jumps with a nonzero header length.
        w.push_padding(19);
        let start = w.position();
        if !legacy {
            w.push_str(font);
        }
        w.push_i32(voice);
        w.push_padding(if legacy { 340 } else { 352 });
        w.push_i32(2);
        w.push_i32(-1);
        w.push_i32(123);
        w.push_i32(1);
        w.push_str("stack value");
        w.push_i32(1);
        w.push_i32(0);
        w.push_padding(12 + 76);
        w.push_str("fog");
        w.push_padding(44 + 8);
        for _ in 0..7 {
            w.push_fixed_i32_list(&[1, -1, 3], 3);
        }
        (w.into_inner(), start)
    }

    #[test]
    fn early_local_layout_skips_buttons_and_has_no_message_or_font_string() {
        for button_count in [0, 19, 32] {
            let mut w = OriginalStreamWriter::new();
            w.push_padding(23);
            let start = w.position();
            w.push_padding(button_count);
            w.push_i32(-1); // Current voice, not a string length.
            w.push_padding(328);
            for _ in 0..3 {
                w.push_i32(0);
            }
            w.push_padding(12 + 76);
            w.push_str("");
            w.push_padding(44 + 8);
            for _ in 0..7 {
                w.push_fixed_i32_list(&[3, 5], 2);
            }
            let mut bytes = w.into_inner();
            let mut rd = OriginalStreamReader::new(&bytes);
            rd.skip(start).unwrap();
            rd.detect_early_local_layout(button_count);
            assert!(rd.layout.uses_early_records() && (rd.layout != NativeLocalLayout::Current));
            assert_eq!(rd.remaining().len(), bytes.len() - start);
            rd.skip(button_count).unwrap();
            rd.detect_local_layout().unwrap();
            assert_eq!(rd.i32().unwrap(), -1);

            bytes.pop();
            let mut rd = OriginalStreamReader::new(&bytes);
            rd.skip(start).unwrap();
            rd.detect_early_local_layout(button_count);
            assert!(!rd.layout.uses_early_records());
        }
    }

    #[test]
    fn split_header_loads_both_streams_and_preserves_them_on_metadata_update() {
        let local = vec![17; 2048];
        let extra = vec![3, 7, 0, 9];
        let packed_local = pack_buffer(&local);
        let packed_extra = pack_buffer(&extra);
        let mut header = OriginalSaveHeader {
            layout: LocalSaveLayout::LegacySplit {
                local_ex_data_size: packed_extra.len() as i32,
            },
            data_size: packed_local.len() as i32,
            title: "saved scene".into(),
            message: "saved message".into(),
            year: 2013,
            month: 7,
            day: 26,
            ..Default::default()
        };

        let mut bytes = header.to_bytes();
        assert_eq!(bytes.len(), 3120);
        bytes.extend_from_slice(&packed_local);
        bytes.extend_from_slice(&packed_extra);
        let dir =
            std::env::temp_dir().join(format!("siglus-split-save-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("0001.sav");
        fs::write(&path, &bytes).unwrap();
        let (restored_header, env) = read_local_save_file(&path).unwrap();
        assert_eq!(restored_header.header_size(), 3120);
        assert_eq!(env.title, header.title);
        assert_eq!(env.full_message, header.message);
        assert_eq!(env.save_id[..3], [2013, 7, 26]);
        assert_eq!(env.local_stream, local);
        assert_eq!(env.local_ex_stream, extra);
        write_header_in_place(&path, HeaderEdit::Comment("edited")).unwrap();
        write_header_in_place(&path, HeaderEdit::Flags(&[-2, 41])).unwrap();
        let after = fs::read(&path).unwrap();
        assert_eq!(after.len(), bytes.len());
        assert_eq!(&after[..1064], &bytes[..1064]);
        assert_eq!(&after[1576..2088], &bytes[1576..2088]);
        assert_eq!(&after[2088..2092], &(-2i32).to_le_bytes());
        assert_eq!(&after[2092..2096], &41i32.to_le_bytes());
        assert_eq!(&after[2096..], &bytes[2096..]);
        let (restored_header, env) = read_local_save_file(&path).unwrap();
        assert_eq!(restored_header.comment, "edited");
        assert_eq!(env.local_stream, local);
        assert_eq!(env.local_ex_stream, extra);
        // A missing byte in either stream must not trigger a fallback to a
        // different header and report a misleading LZSS error.
        fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        assert!(
            read_local_save_file(&path)
                .unwrap_err()
                .to_string()
                .contains("truncated local save layout")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn legacy_header_and_envelope_load_and_metadata_update_preserves_payload() {
        // The early native envelope stores only IDs and streams, including its
        // selection snapshots. Text metadata exists only in the 3116-byte header.
        let mut payload = Vec::new();
        for index in 0..2u16 {
            for value in [2022, 6, 6, 18, 24, index, 740] {
                push_u16(&mut payload, value);
            }
            push_i32(&mut payload, 3);
            payload.extend_from_slice(&[index as u8, 7, 9]);
            push_i32(&mut payload, 1024);
            payload.extend_from_slice(&[4, 5]);
            payload.resize(payload.len() + 1022, 0);
            if index == 0 {
                push_i32(&mut payload, 1);
            }
        }
        let packed = pack_buffer(&payload);
        let mut header = Vec::new();
        for value in [1, 0, 2022, 6, 6, 1, 18, 24, 0, 740] {
            push_i32(&mut header, value);
        }
        for value in ["saved scene", "saved message", "comment", "comment2"] {
            push_utf16_fixed(&mut header, value, 256);
        }
        for value in 0..256 {
            push_i32(&mut header, value);
        }
        push_i32(&mut header, packed.len() as i32);
        assert_eq!(header.len(), 3116);
        let mut bytes = header;
        bytes.extend_from_slice(&packed);
        assert!(bytes.len() > SAVE_HEADER_SIZE);
        let dir =
            std::env::temp_dir().join(format!("siglus-early-save-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("0001.sav");
        fs::write(&path, &bytes).unwrap();
        let (header, env) = read_local_save_file(&path).unwrap();
        assert!(header.layout.is_legacy());
        assert_eq!(header.flag[255], 255);
        assert_eq!(env.title, "saved scene");
        assert_eq!(env.full_message, "saved message");
        assert_eq!(env.local_stream, [0, 7, 9]);
        assert_eq!(env.local_ex_stream.len(), 1024);
        assert_eq!(&env.local_ex_stream[..2], &[4, 5]);
        assert_eq!(env.sel_saves.len(), 1);
        assert_eq!(env.sel_saves[0].local_stream, [1, 7, 9]);
        assert_eq!(env.sel_saves[0].save_id[5], 1);
        write_header_in_place(&path, HeaderEdit::Comment("edited")).unwrap();
        write_header_in_place(&path, HeaderEdit::Flags(&[-2, 41])).unwrap();
        let after = fs::read(&path).unwrap();
        assert_eq!(after.len(), bytes.len());
        assert_eq!(&after[..1064], &bytes[..1064]);
        assert_eq!(&after[1576..2088], &bytes[1576..2088]);
        assert_eq!(&after[2088..2092], &(-2i32).to_le_bytes());
        assert_eq!(&after[2092..2096], &41i32.to_le_bytes());
        assert_eq!(&after[2096..], &bytes[2096..]);
        let (header, env) = read_local_save_file(&path).unwrap();
        assert_eq!(header.comment, "edited");
        assert_eq!(env.local_stream, [0, 7, 9]);
        let modern_path = dir.join("0002.sav");
        let slot = SaveSlotState::default();
        let mut modern =
            OriginalLocalSaveEnvelope::from_slot_with_streams(&slot, vec![1, 2], vec![3]);
        modern.full_message = "complete message".to_owned();
        write_local_save_file(&modern_path, &slot, &modern).unwrap();
        let (header, restored) = read_local_save_file(&modern_path).unwrap();
        assert!(!header.layout.is_legacy());
        assert_eq!(restored.full_message, modern.full_message);
        assert_eq!(restored.local_stream, modern.local_stream);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn local_layout_uses_boundaries_not_voice_number_as_string_length() {
        for legacy in [false, true] {
            for voice in [-1, 0, 1, 240] {
                for font in ["", "Test Font"] {
                    let (bytes, start) = local_prefix(legacy, voice, font);
                    let mut rd = OriginalStreamReader::new(&bytes);
                    rd.skip(start).unwrap();
                    let remaining = rd.remaining().len();
                    rd.detect_local_layout().unwrap();
                    assert_eq!((rd.layout != NativeLocalLayout::Current), legacy);
                    assert_eq!(rd.remaining().len(), remaining);
                }
            }
        }
    }

    #[test]
    fn local_layout_rejects_truncated_or_invalid_flag_boundaries() {
        for legacy in [false, true] {
            let (mut bytes, start) = local_prefix(legacy, -1, "");
            let boundary = bytes.len() - 20;
            bytes[boundary..boundary + 4].copy_from_slice(&0i32.to_le_bytes());
            let mut rd = OriginalStreamReader::new(&bytes);
            rd.skip(start).unwrap();
            assert!(rd.detect_local_layout().is_err());
            bytes.truncate(boundary);
            let mut rd = OriginalStreamReader::new(&bytes);
            rd.skip(start).unwrap();
            assert!(rd.detect_local_layout().is_err());
        }
    }
}
