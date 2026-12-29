// SPDX-License-Identifier: MPL-2.0
//! GDS1 sections contain file-relative records, resource-relative records
//! and guest addresses. Never convert any of these to native pointers.
use anyhow::{Context, Result, bail, ensure};
use crysirror_x86::{Bus, Cpu, EAX, ESP, Stop};
use std::collections::BTreeMap;

fn range(buf: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    buf.get(at..)
        .and_then(|s| s.get(..len))
        .context("GDE record outside section")
}
fn word(buf: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(range(buf, at, 4)?.try_into()?))
}
fn names(data: &[u8], ids: Option<&[u8]>) -> Result<BTreeMap<String, u32>> {
    let count = word(data, 0)? as usize;
    ensure!(count <= 65536, "GDE symbol count");
    let mut out = BTreeMap::new();
    let mut pos = 4;
    for i in 0..count {
        let bytes = data.get(pos..).context("missing GDE symbol")?;
        let n = bytes
            .iter()
            .position(|&b| b == 0)
            .context("unterminated GDE name")?;
        ensure!((1..=512).contains(&n), "bad GDE symbol length");
        let key = encoding_rs::SHIFT_JIS
            .decode_without_bom_handling_and_without_replacement(&bytes[..n])
            .context("invalid GDE name")?
            .to_ascii_uppercase();
        pos += n + 1;
        let id = match ids {
            Some(t) => word(t, 4 * i)?,
            None => {
                let id = word(data, pos)?;
                pos += 4;
                id
            }
        };
        ensure!(out.insert(key, id).is_none(), "duplicate GDE symbol");
    }
    Ok(out)
}

pub(super) struct Script {
    pub bytes: Vec<u8>,
    labels: Vec<usize>,
}
impl Script {
    pub fn parse(d: &[u8]) -> Result<Self> {
        let n = word(d, 0)? as usize;
        ensure!(n < 65536, "GDE label count");
        let bytes = d.get(8 + n * 8..).context("GDE text offset")?;
        // Label zero is the exit handler, stored before the numbered records.
        let mut labels = Vec::with_capacity(n + 1);
        let exit = word(d, 4)? as usize;
        ensure!(exit <= bytes.len(), "GDE exit label outside script");
        labels.push(exit);
        for i in 0..n {
            let pos = word(d, 12 + i * 8)? as usize;
            ensure!(pos <= bytes.len(), "GDE label outside script");
            labels.push(pos);
        }
        Ok(Self {
            bytes: bytes.to_vec(),
            labels,
        })
    }
    pub fn jump(&self, label: i32) -> Result<usize> {
        ensure!(label >= 0, "invalid GDS label {label}");
        self.labels
            .get(label as usize)
            .copied()
            .with_context(|| format!("missing GDS label {label}"))
    }
}

pub(super) struct Module {
    pub audio: crysirror_core::vfs::MemoryProvider,
    pub scripts: BTreeMap<i32, Script>,
    pub voices: BTreeMap<i32, Script>,
    pub menu: BTreeMap<String, Vec<u8>>,
    pub flags: Flags,
}
impl Module {
    pub fn parse(data: &[u8]) -> Result<Self> {
        ensure!(crate::is_gds1(data), "expected GDS 1 execution image");
        let n = word(data, 64)? as usize;
        ensure!((1..=4096).contains(&n), "GDE directory count");
        let mut directory = BTreeMap::new();
        for e in range(data, 68, 16 * n)?.chunks_exact(16) {
            if e.iter().all(|&b| b == 0) {
                continue;
            }
            let start = word(e, 0)? as usize;
            ensure!(
                start >= 68 + 16 * n && word(e, 12)? == 0,
                "unsupported GDE section layout"
            );
            let section = range(data, start, word(e, 4)? as usize)?;
            ensure!(
                directory.insert(word(e, 8)?, section).is_none(),
                "duplicate GDE section"
            );
        }
        let section = |key: u32| {
            directory
                .get(&key)
                .copied()
                .with_context(|| format!("missing GDE section {key:#x}"))
        };
        let funcs = names(section(0x300)?, Some(section(0x301)?))?;
        let vars = names(section(0x302)?, Some(section(0x303)?))?;
        ensure!(
            ["MAIN", "TEXTSECTION", "CLW:SETEVENT", "CLW:SETBS"]
                .iter()
                .all(|&k| funcs.contains_key(k)),
            "unsupported GDE scenario dialect (expected CLW)"
        );
        let data_offset = (word(section(0)?, 4)? as usize)
            .checked_mul(4)
            .context("GDE import overflow")?;
        ensure!(data_offset <= 65536, "GDE import table too large");
        let base = data_offset.next_multiple_of(16);
        let mut mem = vec![0; base];
        mem.extend_from_slice(section(1)?);
        let code = mem.len();
        mem.extend_from_slice(section(2)?);
        let end = mem.len();
        mem.resize(end + 16384, 0);
        let flags = Flags {
            control_down: false,
            vars,
            funcs,
            mem,
            base,
            code,
            end,
        };
        let ids = names(section(0x200)?, None)?;
        let (records, payload) = (section(0x201)?, section(0x203)?);
        let mut scripts = BTreeMap::new();
        let mut voices = BTreeMap::new();
        let mut menu = BTreeMap::new();
        let mut left = payload.len();
        let mut audio = crysirror_core::vfs::MemoryProvider::new();
        for (name, index) in ids {
            let rec = range(
                records,
                (index as usize)
                    .checked_mul(16)
                    .context("GDE index overflow")?,
                16,
            )?;
            let d = range(payload, word(rec, 0)? as usize, word(rec, 4)? as usize)?;
            if let Some(s) = name
                .strip_prefix("ID_SC")
                .and_then(|s| s.strip_suffix("_TXT"))
            {
                left = left
                    .checked_sub(d.len())
                    .context("GDE resource expansion")?;
                let id = s.parse::<i32>()?;
                ensure!(
                    scripts.insert(id, Script::parse(d)?).is_none(),
                    "duplicate scenario {id}"
                );
            } else if let Some(n) = name
                .strip_prefix("ID_SV")
                .and_then(|x| x.strip_suffix("_TXT"))
            {
                left = left
                    .checked_sub(d.len())
                    .context("voice template expansion")?;
                ensure!(
                    voices.insert(n.parse()?, Script::parse(d)?).is_none(),
                    "duplicate GDE voice template"
                );
            } else if name == "ID_MAP_BMP" || name.starts_with("ID_WTCUR") && name.ends_with("_BMP")
            {
                left = left.checked_sub(d.len()).context("GDE bitmap expansion")?;
                ensure!(
                    d.starts_with(b"BM") && d.len() <= 4 << 20,
                    "invalid GDS bitmap"
                );
                menu.insert(name, d.to_vec());
            } else if let Some(track) = name
                .strip_prefix("ID_LW")
                .and_then(|s| s.strip_suffix("88_MID"))
            {
                left = left.checked_sub(d.len()).context("GDE audio expansion")?;
                let n = track.parse::<u32>()?;
                audio.insert(&format!("{n}.mid"), d.to_vec())?;
            } else if matches!(
                name.as_str(),
                "IDB_BOOT_CAPTION" | "IDB_MAIDEN_PLAY" | "IDB_LOG_OUT"
            ) {
                ensure!(
                    d.len() <= 1024 * 1024 && d.starts_with(b"BM"),
                    "invalid menu bitmap"
                );
                menu.insert(name, d.to_vec());
            }
        }
        ensure!(
            scripts.contains_key(&1) && scripts.contains_key(&2),
            "missing CLW entry scenarios"
        );
        Ok(Self {
            scripts,
            voices,
            menu,
            flags,
            audio,
        })
    }
}

// The original flag procedures use an image-relative ESI of zero. Calls
// receive their arguments at ESP+4, with a private stack and no imports.
pub(super) struct Flags {
    pub(super) control_down: bool,
    vars: BTreeMap<String, u32>,
    funcs: BTreeMap<String, u32>,
    mem: Vec<u8>,
    base: usize,
    code: usize,
    end: usize,
}
impl Bus for Flags {
    fn read(&mut self, a: u32, out: &mut [u8]) -> Result<(), ()> {
        if (a as usize) < self.base {
            return Err(());
        }
        out.copy_from_slice(
            self.mem
                .get(a as usize..)
                .and_then(|s| s.get(..out.len()))
                .ok_or(())?,
        );
        Ok(())
    }
    fn write(&mut self, a: u32, v: &[u8]) -> Result<(), ()> {
        let i = a as usize;
        if i < self.base || (i < self.end && i.saturating_add(v.len()) > self.code) {
            return Err(());
        }
        self.mem
            .get_mut(i..)
            .and_then(|s| s.get_mut(..v.len()))
            .ok_or(())?
            .copy_from_slice(v);
        Ok(())
    }
}
impl Flags {
    pub fn address(&self, name: &str, index: i32) -> Result<u32> {
        let cap = match name {
            "L" => 100,
            "F" | "S" | "M" => 1000,
            _ => bail!("unknown GDE variable {name}"),
        };
        ensure!((0..cap).contains(&index), "GDE variable index {index}");
        let addr = self
            .vars
            .get(name)
            .context("missing GDE variable")?
            .checked_add(4 * index as u32)
            .context("GDE address overflow")?;
        ensure!(
            (self.base..self.code.saturating_sub(3)).contains(&(addr as usize)),
            "GDE variable outside data"
        );
        Ok(addr)
    }
    pub fn symbol(&self, name: &str) -> Result<u32> {
        self.vars
            .get(name)
            .or_else(|| self.funcs.get(name))
            .copied()
            .with_context(|| format!("unknown GDS symbol {name}"))
    }
    pub fn method(&self, address: i32) -> Result<&str> {
        self.funcs
            .iter()
            .find_map(|(k, &v)| {
                (v == address as u32)
                    .then(|| k.strip_prefix("CLW:"))
                    .flatten()
            })
            .context("this_call requires a CLW export")
    }
    pub fn check_data(&self, a: u32) -> Result<u32> {
        ensure!(
            (self.base..self.code.saturating_sub(3)).contains(&(a as usize)),
            "invalid GDE data reference"
        );
        Ok(a)
    }
    // The compiler embeds each SelectInfo caption between a near jump
    // and its target. Resolve the captions from this installation only.
    pub fn captions(&self) -> Result<Vec<String>> {
        let start = self.symbol("CLW:SELECTINFO")? as usize;
        let end = self
            .funcs
            .values()
            .map(|&x| x as usize)
            .filter(|&v| v > start)
            .min()
            .unwrap_or(self.end)
            .min(self.end);
        let mut at = start;
        let mut out = Vec::new();
        while at + 5 < end && out.len() < 8 {
            if self.mem[at] == 0xe9 {
                let length = word(&self.mem, at + 1)? as usize;
                let first = at + 5;
                if (2..=128).contains(&length)
                    && first + length <= end
                    && self.mem[first + length - 1] == 0
                {
                    let data = &self.mem[first..first + length - 1];
                    if data.iter().all(|&c| c >= 32) {
                        out.push(
                            encoding_rs::SHIFT_JIS
                                .decode_without_bom_handling_and_without_replacement(data)
                                .context("bad CLW choice")?
                                .into_owned(),
                        );
                        at = first + length;
                        continue;
                    }
                }
            }
            at += 1;
        }
        ensure!(out.len() == 8, "missing CLW SelectInfo captions");
        Ok(out)
    }
    pub fn get(&self, a: u32) -> Result<i32> {
        Ok(word(&self.mem, a as usize)? as i32)
    }
    pub fn set(&mut self, a: u32, n: i32) -> Result<()> {
        self.write(a, &n.to_le_bytes())
            .map_err(|_| anyhow::anyhow!("bad flag address"))
    }
    pub fn clear(&mut self, banks: &str) -> Result<()> {
        for b in banks.chars() {
            let count = if b == 'L' { 100 } else { 1000 };
            let a = self.address(&b.to_string(), 0)? as usize;
            self.address(&b.to_string(), count - 1)?;
            self.mem[a..a + count as usize * 4].fill(0);
        }
        Ok(())
    }
    pub fn call(&mut self, name: &str, args: &[i32]) -> Result<i32> {
        let n = match name {
            "INC" | "DEC" | "CLR" => 1,
            "BSET" | "BRESET" | "BCHK" | "COUNTBIT" => 2,
            _ => bail!("unsupported flag export {name}"),
        };
        let args = if n == 1 && args.len() == 2 && args[1] == 0 {
            &args[..1]
        } else {
            args
        };
        ensure!(args.len() == n, "{name} expected {n} arguments");
        let mut cpu = Cpu::default();
        cpu.eip = *self
            .funcs
            .get(name)
            .with_context(|| format!("no export {name}"))?;
        ensure!(
            (self.code..self.end).contains(&(cpu.eip as usize)),
            "export outside GDE code"
        );
        cpu.regs[ESP] = self.mem.len() as u32;
        const END: u32 = u32::MAX;
        for arg in args.iter().rev().map(|&v| v as u32).chain([END]) {
            cpu.push(self, arg)
                .map_err(|_| anyhow::anyhow!("GDS stack"))?;
        }
        let code = self.code..self.end;
        let stop = cpu.run(self, 8192, &|pc| !code.contains(&(pc as usize)));
        ensure!(stop == Stop::Trap(END), "GDE {name} failed {stop:x?}");
        Ok(cpu.regs[EAX] as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::super::scenario::{Action, Scene};
    use super::*;

    fn sample(script: &[u8], label: usize) -> Module {
        // A tiny authored guest export: increment *(esp+4), then return.
        let code = [0x8b, 0x44, 0x24, 4, 0xff, 0x00, 0xc3];
        let mut mem = vec![0; 16016];
        mem.extend(code);
        let end = mem.len();
        mem.resize(end + 256, 0);
        let flags = Flags {
            control_down: false,
            vars: [
                ("F".to_string(), 16),
                ("L".to_string(), 4016),
                ("M".to_string(), 8016),
                ("S".to_string(), 12016),
            ]
            .into(),
            funcs: [("INC".to_string(), 16016)].into(),
            mem,
            base: 16,
            code: 16016,
            end,
        };
        Module {
            flags,
            scripts: [(
                1,
                Script {
                    bytes: script.to_vec(),
                    labels: vec![0, label],
                },
            )]
            .into(),
            audio: Default::default(),
            voices: Default::default(),
            menu: Default::default(),
        }
    }
    #[test]
    fn midi_control_and_palette_flags() {
        let mut m = sample(b"@CLW:PlayMidi(-1)@CLW:PlayMidi(0)@CLW:PauseMidi@CLW:RestartMidi@CLW:FadePalette(0,256,100)@CLW:FadePaletteBrightness(0,-256,250,0)@CLW:FadePaletteBrightness(0,-256,250,1)@CLW:FadePalette_M(0,-256,450)@CLW:Fade_M()@CLW:StopMidi", 0);
        let mut scene = Scene::default();
        scene.start(&mut m, 1).unwrap();
        let mut step = || scene.step(&mut m).unwrap();
        assert!(matches!(step(), Action::Continue));
        assert!(matches!(step(), Action::Midi(Some(0))));
        assert!(matches!(step(), Action::PauseMidi(true)));
        assert!(matches!(step(), Action::PauseMidi(false)));
        assert!(matches!(step(), Action::Brightness(0, 256, 100, false)));
        assert!(matches!(step(), Action::Brightness(0, -256, 250, false)));
        assert!(matches!(step(), Action::Brightness(0, -256, 250, true)));
        assert!(matches!(step(), Action::Brightness(0, -256, 450, true)));
        assert!(matches!(step(), Action::FadeMusic));
        assert!(matches!(step(), Action::Midi(None)));
    }
    #[test]
    fn branch_uses_original_choice_ordinals() {
        let source=b"@;@EXIT\r\n@SelectCase(address S(0),this_res,1,1)\r\nfirst\r\nsecond\r\nEnd\r\n@IF(CMP(S(0),2,0),1)@EXIT@INC(address F(2))ok@Pause";
        let offset = source.windows(4).position(|s| s == b"@INC").unwrap();
        let mut m = sample(source, offset);
        let mut scene = Scene::default();
        scene.start(&mut m, 1).unwrap();
        assert!(matches!(scene.step(&mut m).unwrap(), Action::Continue));
        assert!(matches!(scene.step(&mut m).unwrap(), Action::Wait));
        assert_eq!(scene.options, vec![(2, "second".to_owned())]);
        scene.choose(&mut m.flags, false).unwrap();
        for _ in 0..3 {
            assert!(matches!(scene.step(&mut m).unwrap(), Action::Continue));
        }
        assert!(matches!(scene.step(&mut m).unwrap(), Action::Wait));
        assert_eq!(scene.message, "ok");
        assert_eq!(m.flags.get(m.flags.address("F", 2).unwrap()).unwrap(), 1);
    }
    #[test]
    fn guest_has_no_import_or_code_write_access() {
        let mut m = sample(b"", 0);
        let f = &mut m.flags;
        assert!(f.address("L", 100).is_err());
        assert!(f.address("F", -1).is_err());
        assert!(f.call("INC", &[0]).is_err());
        assert!(f.call("INC", &[f.code as i32]).is_err());
        assert!(f.call("MAIN", &[]).is_err());
        assert!(f.call("INC", &[]).is_err());
    }
    #[test]
    fn call_and_exit_resume_after_call() {
        let mut m = sample(b"@CALL(1)done@Pause@SET(address F(0),ADD(2,3))@EXIT", 18);
        let mut s = Scene::default();
        s.start(&mut m, 1).unwrap();
        for _ in 0..4 {
            assert!(matches!(s.step(&mut m).unwrap(), Action::Continue));
        }
        assert_eq!(s.message, "done");
        assert_eq!(m.flags.get(16).unwrap(), 5);
    }
    #[test]
    fn bad_directory_is_rejected_before_reading_sections() {
        let mut bytes =
            b"Entis\x1a\0\0\0\x01\0\xff\0\0\0\0Game Development System Execute-File\0".to_vec();
        bytes.resize(64, 0);
        assert!(crate::is_gds1(&bytes));
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(u32::MAX.to_le_bytes());
        bytes.extend(4u32.to_le_bytes());
        bytes.resize(84, 0);
        assert!(Module::parse(&bytes).is_err());
        bytes[9] = 2;
        assert!(!crate::is_gds1(&bytes));
    }

    #[test]
    fn expression_sign_bitwise_indirection_and_receiver() {
        let mut m=sample(b"@SET(address F(0),CMP(1,4,-12))@SET(address F(1),OR(NOT(LOAD(address F(0))),MUL(NEG(SUB(2,5)),DIV(10,2))))@THIS_CALL(THIS,address CLW:DISABLEEXIT)@CLW:EnableExit",0);
        m.flags.funcs.insert("CLW:DISABLEEXIT".into(), 16016);
        let mut s = Scene::default();
        s.start(&mut m, 1).unwrap();
        for _ in 0..3 {
            s.step(&mut m).unwrap();
        }
        assert_eq!(m.flags.get(16).unwrap(), -1);
        assert_eq!(m.flags.get(20).unwrap(), 15);
        assert!(s.exit_disabled);
        s.step(&mut m).unwrap();
        assert!(!s.exit_disabled);
    }
    #[test]
    fn native_slot_roundtrip_and_reject_truncation() {
        let mut m = sample(b"@CLW:MapToProduct(0,address F(916))@Pause", 0);
        let mut s = Scene::default();
        s.start(&mut m, 1).unwrap();
        for k in ["F", "S", "M", "L"] {
            m.flags.set(m.flags.address(k, 1).unwrap(), 1234).unwrap();
        }
        assert!(matches!(s.step(&mut m).unwrap(), Action::Wait));
        s.cursor = 15;
        s.choose(&mut m.flags, false).unwrap();
        assert!(matches!(s.step(&mut m).unwrap(), Action::Transfer));
        let job = s.transfer.take().unwrap();
        assert_eq!(job.slot, 15);
        let bytes = job.data.unwrap();
        assert_eq!(bytes.len(), 14464);
        for offset in [4, 404, 4404, 8404] {
            assert_eq!(word(&bytes, offset).unwrap(), 1234);
        }
        m.flags.clear("FLMS").unwrap();
        assert!(s.restore(&mut m, &bytes[..14463]).is_err());
        assert_eq!(m.flags.get(20).unwrap(), 0);
        s.restore(&mut m, &bytes).unwrap();
        assert_eq!((s.id, s.pc), (1, 0));
        for k in ["F", "S", "M", "L"] {
            assert_eq!(
                m.flags.get(m.flags.address(k, 1).unwrap()).unwrap(),
                if k == "L" { 0 } else { 1234 }
            );
        }
    }
    #[test]
    fn map_mask_and_backlog() {
        let mut m=sample(b"@CLW:MapView()@GetHistory(address F(5),0)now@Pause@SelectCase(address S(34),this_res,0,0)\n1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\nFile\nEND\n",0);
        let mut s = Scene::default();
        s.start(&mut m, 1).unwrap();
        m.flags.set(m.flags.address("M", 34).unwrap(), 5).unwrap();
        s.step(&mut m).unwrap();
        assert!(s.map);
        assert_eq!(s.options.len(), 12);
        s.choose(&mut m.flags, false).unwrap();
        assert_eq!(m.flags.get(m.flags.address("S", 34).unwrap()).unwrap(), 2);
        for _ in 0..3 {
            s.step(&mut m).unwrap();
        }
        assert_eq!(s.backlog[0], "now");
        assert_eq!(m.flags.get(m.flags.address("F", 5).unwrap()).unwrap(), 1);
    }
    #[test]
    #[ignore = "requires owner-supplied GDS_SAMPLE installation"]
    fn local_clw_dispatch() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("GDS_SAMPLE")?);
        let mut m = Module::parse(&std::fs::read(root.join("luvwave.gde"))?)?;
        assert_eq!(m.flags.captions()?.len(), 8);
        let mut s = Scene::default();
        s.start(&mut m, 9999)?;
        for _ in 0..512 {
            if matches!(s.step(&mut m)?, Action::Wait | Action::Voice(_)) {
                break;
            }
        }
        assert_eq!((s.id, s.pauses), (1, 1));
        assert_eq!(m.flags.get(m.flags.address("M", 34)?)?, 2016);
        s.start(&mut m, 24)?;
        for _ in 0..20 {
            if matches!(s.step(&mut m)?, Action::Wait) {
                break;
            }
        }
        assert!(s.map);
        assert_eq!(
            s.options.iter().map(|x| x.0).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 12, 13, 14]
        );
        Ok(())
    }

    #[test]
    fn malformed_branch_is_diagnosed_without_losing_next_statement() -> Result<()> {
        let mut m = sample(b"@GOTO(90)@SET(L(0), ADD(\n@SET(address L(1),07h)@Pause", 0);
        let mut s = Scene::default();
        s.start(&mut m, 1)?;
        assert!(matches!(s.step(&mut m)?, Action::Notice(_)));
        assert!(matches!(s.step(&mut m)?, Action::Notice(_)));
        s.step(&mut m)?;
        assert_eq!(m.flags.get(m.flags.address("L", 1)?)?, 7);
        assert!(matches!(s.step(&mut m)?, Action::Wait));
        Ok(())
    }

    #[test]
    fn attach_after_create_and_update_cast_in_place() -> Result<()> {
        let mut m=sample(b"@CLW:CreateAddGraphic(151,0,100,0)@CLW:AttachAddGraphic()@CLW:MoveAddGraphic(0,-5)@CLW:SetBS(201)@CLW:SetBS(301)@CLW:SetBS(207)@CLW:RemoveBustshotR()",0);
        let mut s = Scene::default();
        s.start(&mut m, 1)?;
        assert!(matches!(s.step(&mut m)?, Action::Image(3, _)));
        assert!(s.overlay_hidden);
        s.step(&mut m)?;
        assert!(!s.overlay_hidden);
        assert!(matches!(s.step(&mut m)?, Action::Scroll([0, 95], 0)));
        for (slot, id) in [(1, 201), (2, 301), (1, 207)] {
            assert!(matches!(s.step(&mut m)?, Action::Continue));
            if slot == 2 {
                assert!(matches!(s.step(&mut m)?, Action::Shift(0)));
            }
            assert!(
                matches!(s.step(&mut m)?,Action::Image(n,path) if n==slot && path.ends_with(&format!("b_{id:04}.svc")))
            );
        }
        assert_eq!([s.position(0)?, s.position(1)?], [256, 512]);
        assert!(matches!(s.step(&mut m)?, Action::Remove(2)));
        assert_eq!([s.position(0)?, s.position(1)?], [256, -1]);
        Ok(())
    }

    #[test]
    fn cast_identity_reuse_and_side_removal() -> Result<()> {
        let mut m=sample(b"@CLW:SetBS(10)@CLW:SetBS(1001)@CLW:SetBS(1001)@CLW:SetBS(11)@CLW:RMVL()@CLW:SetBS(12)@CLW:RMVR()@CLW:RTOL(1)@CLW:RTOL(0)@Pause",0);
        let mut s = Scene::default();
        s.start(&mut m, 1)?;
        for name in ["b_10.svc", "b_1001.svc"] {
            assert!(matches!(s.step(&mut m)?, Action::Continue));
            assert!(matches!(s.step(&mut m)?,Action::Image(1,f) if f.ends_with(name)));
        }
        assert!(matches!(s.step(&mut m)?, Action::Continue));
        assert!(s.queue.is_empty());
        assert!(matches!(s.step(&mut m)?, Action::Continue));
        assert!(matches!(s.step(&mut m)?, Action::Shift(0)));
        assert!(matches!(s.step(&mut m)?, Action::Image(2, _)));
        assert!(matches!(s.step(&mut m)?, Action::Remove(1)));
        assert!(matches!(s.step(&mut m)?, Action::Continue));
        assert!(matches!(s.step(&mut m)?, Action::Shift(1)));
        assert!(matches!(s.step(&mut m)?, Action::Image(1, _)));
        assert_eq!([s.position(0)?, s.position(1)?], [512, 256]);
        assert!(matches!(s.step(&mut m)?, Action::Remove(1)));
        for _ in 0..2 {
            assert!(matches!(s.step(&mut m)?, Action::Continue));
        }
        assert_eq!([s.position(0)?, s.position(1)?], [-1, 256]);
        Ok(())
    }

    #[test]
    fn explicit_position_and_replacement_policy() -> Result<()> {
        let mut m=sample(b"@CLW:Decide(201,0)@CLW:Decide(301,0)@CLW:SETOPBS(401)@CLW:SetBS(501)@CLW:RMVALL()@CLW:SetBS(201)@CLW:SetBS(301)@CLW:SetBS(401)@CLW:SetBS(501)",0);
        let mut s = Scene::default();
        s.start(&mut m, 1)?;
        for (slot, position) in [(1, 0), (1, 0), (2, 2), (1, 512)] {
            s.step(&mut m)?;
            assert!(matches!(s.step(&mut m)?,Action::Image(i,_) if i==slot));
            assert_eq!(s.position(slot as i32 - 1)?, position);
        }
        assert!(matches!(s.step(&mut m)?, Action::RemoveActors));
        for i in [1, 2, 1, 2] {
            s.step(&mut m)?;
            let mut a = s.step(&mut m)?;
            if matches!(a, Action::Shift(_)) {
                a = s.step(&mut m)?;
            }
            assert!(matches!(a, Action::Image(k,_) if k==i));
        }
        assert_eq!([s.position(0)?, s.position(1)?], [256, 512]);
        Ok(())
    }

    #[test]
    #[ignore = "requires owner-supplied GDS_SAMPLE installation"]
    fn local_clw_section_247_right_to_left() -> Result<()> {
        use super::super::scenario::{RightToLeft, actor_left};
        let root = std::path::PathBuf::from(std::env::var("GDS_SAMPLE")?);
        let mut m = Module::parse(&std::fs::read(root.join("luvwave.gde"))?)?;
        let mut s = Scene::default();
        s.start(&mut m, 247)?;
        let start = b"@CLW:SetBS(10)";
        s.pc = m.scripts[&247]
            .bytes
            .windows(start.len())
            .rposition(|b| b.eq_ignore_ascii_case(start))
            .context("missing SetBS")?;
        assert!(matches!(s.step(&mut m)?, Action::Continue));
        let Action::Image(1, file) = s.step(&mut m)? else {
            bail!("missing bustshot")
        };
        let data = std::fs::read(root.join(file))?;
        let width = i32::from_le_bytes(data[88..92].try_into()?);
        let start_x = actor_left(s.position(0)?, width);
        assert_eq!((width, start_x), (155, 435));
        assert!(matches!(
            s.step(&mut m)?,
            Action::Brightness(-256, 0, 1000, false)
        ));
        assert!(matches!(s.step(&mut m)?, Action::Continue));
        assert!(matches!(s.step(&mut m)?, Action::Shift(0)));
        let motion = RightToLeft {
            slot: 0,
            start_x,
            started: 0,
        };
        assert_eq!(
            [0, 250, 500, 505].map(|t| motion.left(t)),
            [435, 243, 51, 51]
        );
        assert_eq!(s.position(0)?, 256);
        Ok(())
    }

    #[test]
    fn pause_return_runs_exit_handler_and_skips_save_interlude() -> Result<()> {
        let mut m = sample(b"@Pause@CLW:Fade(1)@EXIT", 0);
        let mut section = m.scripts.remove(&1).unwrap();
        section.labels[0] = b"@Pause".len();
        m.scripts.insert(1001, section);
        m.scripts.insert(
            3009,
            Script {
                bytes: vec![],
                labels: vec![0],
            },
        );
        let mut s = Scene::default();
        s.start(&mut m, 1001)?;
        s.next = Some(3009);
        let flag = m.flags.address("F", 999)?;
        m.flags.set(flag, 1)?;
        assert!(matches!(s.step(&mut m)?, Action::Wait));
        s.pause_menu(true);
        s.cursor = 2;
        s.choose(&mut m.flags, false)?;
        assert_eq!(m.flags.get(flag)?, 0);
        assert!(matches!(
            s.step(&mut m)?,
            Action::Brightness(0, -256, 1000, false)
        ));
        assert!(matches!(s.step(&mut m)?, Action::Menu));
        Ok(())
    }

    #[test]
    fn pause_menu_and_cancellation_keep_wait_and_mask() -> Result<()> {
        let mut m = sample(
            b"@CLW:DisableExit()@CLW:PauseMenu()@CLW:EnableExit()@Pause",
            0,
        );
        let mut s = Scene::default();
        s.start(&mut m, 1)?;
        assert!(matches!(s.step(&mut m)?, Action::Continue));
        assert!(matches!(s.step(&mut m)?, Action::Wait));
        assert_eq!(s.options.len(), 2);
        s.choose(&mut m.flags, true)?;
        assert!(!s.waiting);
        assert!(matches!(s.step(&mut m)?, Action::Continue));
        assert!(matches!(s.step(&mut m)?, Action::Wait));
        s.pause_menu(true);
        assert_eq!(s.options.len(), 3);
        s.choose(&mut m.flags, false)?;
        assert!(s.text_hidden && s.waiting);
        s.close_view();
        assert!(s.waiting && !s.text_hidden);
        s.pause_menu(true);
        s.cursor = 1;
        s.choose(&mut m.flags, false)?;
        assert_eq!(s.options.len(), 16);
        s.choose(&mut m.flags, true)?;
        assert!(s.waiting && s.transfer.is_none() && s.options.is_empty());
        s.slots(false, Some(m.flags.address("F", 916)?), false);
        s.choose(&mut m.flags, true)?;
        assert_eq!(m.flags.get(m.flags.address("F", 916)?)?, -1);
        Ok(())
    }

    #[test]
    #[ignore = "requires owner-supplied GDS_SAMPLE installation"]
    fn local_clw_section_paths() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("GDS_SAMPLE")?);
        let mut m = Module::parse(&std::fs::read(root.join("luvwave.gde"))?)?;
        // Explore section-local control flow. There is no host or media
        // decode here. Seeded choices do not prove every path reachable.
        for id in m.scripts.keys().copied().collect::<Vec<_>>() {
            if !m.scripts[&id].bytes.contains(&b'@') {
                continue;
            }
            for seed in 0..3 {
                let mut s = Scene::default();
                s.start(&mut m, id)?;
                for _ in 0..3000 {
                    let pc = s.pc;
                    s.clock = 567;
                    match s
                        .step(&mut m)
                        .with_context(|| format!("SC{id} byte {pc}"))?
                    {
                        Action::Wait | Action::Voice(_) => {
                            if s.modal.is_some() {
                                break;
                            }
                            if s.options.is_empty() {
                                s.message.clear();
                                s.waiting = false;
                            } else {
                                s.cursor = seed % s.options.len();
                                s.choose(&mut m.flags, false)?;
                            }
                        }
                        Action::Reset | Action::Menu | Action::Transfer => break,
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires owner-supplied GDS_SAMPLE installation"]
    fn local_clw_method_dispatch() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("GDS_SAMPLE")?);
        let mut m = Module::parse(&std::fs::read(root.join("luvwave.gde"))?)?;
        // Invoke each export independently with valid argument shapes.
        // The constructor/destructor belong to TextSection.
        let mut n = 0;
        for key in m
            .flags
            .funcs
            .keys()
            .filter_map(|s| s.strip_prefix("CLW:").map(str::to_owned))
            .collect::<Vec<_>>()
        {
            let args = match key.as_str() {
                "CLW" | "~CLW" => continue,
                "MAPVIEW" => {
                    n += 1;
                    continue;
                } // exercised in local_clw_dispatch
                "GETHISTORY" => "address F(0),0",
                "GETRANDOM" => "address F(0),12",
                "SELECTINFO" => "address S(44),248",
                "MAPTOPRODUCT" => "0,address F(916)",
                "SETBGTRANSPARENCY" | "FADEPALETTEBRIGHTNESS" => "0,256,50,0",
                "FADEPALETTE" | "FADEPALETTE_M" => "0,256,10",
                "CREATEADDGRAPHIC" => "1,0,0,0",
                "FADESCROLLLAYER" => "3,0,0,10",
                "ANMCHIP" | "PLAYWAVE" | "SETBG" => "1,0,1",
                "PLAYPARA" => "1,10,0,2",
                "READBUSTSHOT" => "1,2,0",
                "SCROLLADDGRAPHIC" => "0,100,10",
                "DECIDE" | "ADDGRAPHIC" | "MOVEADDGRAPHIC" | "GETEVENTGRAPHIC" => "1,0",
                "GETPOSITION" | "RTOL" | "MOVIE" | "ATTACHADDGRAPHIC" => "0",
                "FADE"
                | "SETBS"
                | "SETOPBS"
                | "BGSWITCH"
                | "SETEVENT"
                | "CHANGEBG"
                | "CHANGEBG_M"
                | "SETITEM"
                | "MESSAGEREFLESH"
                | "PRODUCT"
                | "PRODUCTMENU"
                | "SCRMSG"
                | "PLAYMIDI"
                | "PLAYWAV"
                | "PLAYWAVLOOP"
                | "SETENGLISHMODE"
                | "SETNEXTTEXTRESOURCE"
                | "TEXTSWITCH" => "1",
                _ => "",
            };
            let mut s = Scene::default();
            s.start(&mut m, 1)?;
            m.scripts.get_mut(&1).unwrap().bytes =
                format!("@CLW:ChangeBG(1)@CLW:{key}({args})").into_bytes();
            s.step(&mut m)?;
            s.queue.clear();
            let a = s.step(&mut m).with_context(|| key.clone())?;
            assert!(!matches!(a, Action::Notice(_)), "{key}");
            if key == "SELECTINFO" {
                assert_eq!(s.options.iter().map(|v| v.0).collect::<Vec<_>>(), [1, 2, 3]);
            }
            if key == "SETGAMECLEAR" {
                assert_eq!(s.transfer.as_ref().unwrap().slot, 16);
                assert_eq!(m.flags.get(m.flags.address("F", 299)?)?, 1);
            }
            n += 1;
        }
        assert_eq!(n, 84);
        Ok(())
    }
}
