// SPDX-License-Identifier: MPL-2.0
//! TJS2100 writer for Scripts.compileStorage. Chunk lengths include the header,
//! but the nested TJS2 code objects use payload lengths.
use super::{BYTECODE_SIGNATURE, BytecodeFile};
use crate::error::{Result, TjsError};

struct Writer(Vec<u8>);
fn size(x: impl TryInto<i32>) -> Result<i32> {
    x.try_into()
        .map_err(|_| TjsError::bytecode("TJS2100 field exceeds signed 32-bit range"))
}
impl Writer {
    fn word(&mut self, x: i32) {
        self.0.extend(x.to_le_bytes());
    }
    fn count(&mut self, x: impl TryInto<i32>) -> Result<()> {
        self.word(size(x)?);
        Ok(())
    }
    fn index(&mut self, x: Option<usize>) -> Result<()> {
        self.word(x.map(size).transpose()?.unwrap_or(-1));
        Ok(())
    }
    fn align(&mut self) {
        while self.0.len() % 4 != 0 {
            self.0.push(0);
        }
    }
    fn begin(&mut self, tag: &[u8; 4]) -> usize {
        self.0.extend(tag);
        self.word(0);
        self.0.len()
    }
    fn finish(&mut self, start: usize, header: usize) -> Result<()> {
        let n = size(self.0.len() - start + header)?;
        self.0[start - 4..start].copy_from_slice(&n.to_le_bytes());
        Ok(())
    }
}
impl BytecodeFile {
    /// Serialize a verified program, optionally retaining source position tables.
    pub fn encode(&self, debug: bool) -> Result<Vec<u8>> {
        self.verify()?;
        let mut w = Writer(BYTECODE_SIGNATURE.to_vec());
        w.word(0);
        let data = w.begin(b"DATA");
        let d = &self.data;
        macro_rules! pool {
            ($items:expr) => {{
                w.count($items.len())?;
                for v in &$items {
                    w.0.extend(v.to_le_bytes());
                }
                w.align();
            }};
        }
        pool!(d.bytes);
        pool!(d.shorts);
        pool!(d.integers);
        pool!(d.longs);
        pool!(d.reals);
        w.count(d.strings.len())?;
        for s in &d.strings {
            w.count(s.encode_utf16().count())?;
            for v in s.encode_utf16() {
                w.0.extend(v.to_le_bytes());
            }
            w.align();
        }
        w.count(d.octets.len())?;
        for bytes in &d.octets {
            w.count(bytes.len())?;
            w.0.extend_from_slice(bytes);
            w.align();
        }
        w.finish(data, 8)?;
        let objects = w.begin(b"OBJS");
        w.index(self.top_level)?;
        w.count(self.objects.len())?;
        for o in &self.objects {
            let start = w.begin(b"TJS2");
            w.index(o.parent)?;
            w.count(o.name)?;
            w.word(o.context_type as i32);
            w.count(o.max_variable_count)?;
            w.count(o.variable_reserve_count)?;
            w.count(o.max_frame_count)?;
            w.count(o.func_decl_arg_count)?;
            w.count(o.func_decl_unnamed_arg_array_base)?;
            w.word(
                o.func_decl_collapse_base
                    .map(size)
                    .transpose()?
                    .unwrap_or(-1),
            );
            w.index(o.prop_setter)?;
            w.index(o.prop_getter)?;
            w.index(o.super_class_getter)?;
            let positions = if debug {
                o.source_positions.as_slice()
            } else {
                &[]
            };
            w.count(positions.len())?;
            for p in positions {
                w.count(p.code_pos)?;
            }
            for p in positions {
                w.count(p.source_pos)?;
            }
            pool!(o.code_words);
            w.count(o.data_slots.len())?;
            for v in &o.data_slots {
                w.0.extend((v.ty as i16).to_le_bytes());
                w.0.extend(v.index.to_le_bytes());
            }
            pool!(o.super_class_getter_pointers);
            w.count(o.properties.len())?;
            for p in &o.properties {
                w.count(p.name)?;
                w.count(p.object)?;
            }
            w.finish(start, 0)?;
        }
        w.finish(objects, 8)?;
        w.finish(12, 12)?;
        Ok(w.0)
    }
}

#[test]
fn bytecode_encode_roundtrip() {
    let mut f = crate::compiler::compile_source_to_bytecode(
        "test",
        "function sum(x,y){return x+y;} var v=sum(2,4);",
    )
    .unwrap();
    f.data.strings.push("𠮷あ".to_owned());
    f.data.octets.push(vec![2, 3, 1]);
    f.data.shorts.push(-1002);
    f.data.longs.push(1 << 46);
    f.data.reals.push(0.125);
    let bytes = f.encode(true).unwrap();
    let g = BytecodeFile::parse(&bytes).unwrap();
    assert_eq!(g.objects, f.objects);
    assert_eq!(g.data, f.data);
    let stripped = BytecodeFile::parse(&f.encode(false).unwrap()).unwrap();
    assert!(
        stripped
            .objects
            .iter()
            .all(|o| o.source_positions.is_empty())
    );
    let mut bad = bytes;
    bad[16..20].fill(0);
    assert!(BytecodeFile::parse(&bad).is_err());
}
