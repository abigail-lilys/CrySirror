// SPDX-License-Identifier: MPL-2.0
//! The engine's system files (`sub_467F8C` writes, boot reads):
//!
//! - `yu-ris.dat`: a 0x3FC-byte block whose +0x100 dwords are the eight
//!   options; each is clamped on read (missing or zero becomes 1). The
//!   engine refuses to start without it and the game's encrypted launcher
//!   writes it, so its first-run values are unknown. Since option 1 is
//!   silence for both volumes, a missing file starts from CrySirror's
//!   [`FIRST_RUN`] block instead, which the options screen can change.
//! - `save/pk.dat`: the yst.dat script count, then 0x400 kidoku bytes per
//!   script.
//! - `save/save000.dat`: raw storage of `@01003` (0x40), `@01010` (0x60),
//!   `@01016` (0x1000), `@01018` (0x40) and `@01019` (0x40).
use super::vm::Machine;
use anyhow::{Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::HostServices,
};

pub(super) const CONFIG_SIZE: usize = 0x3FC;
const OPTIONS_AT: usize = 0x100;
/// Upper clamp per option (`sub_467D74`).
const OPTION_MAX: [i32; 8] = [5, 5, 5, 3, 2, 2, 2, 2];
/// CrySirror's first-run options (not the launcher's): full music and
/// voice/effect volume, middle text speed, normal animation, gothic face,
/// windowed, right click hides the window, skip read text only.
const FIRST_RUN: [i32; 8] = [5, 5, 3, 2, 1, 2, 1, 2];
pub(super) const SYSTEM_GLOBALS: [(u32, usize); 5] = [(1003, 0x40), (1010, 0x60), (1016, 0x1000), (1018, 0x40), (1019, 0x40)];

fn path(name: &str) -> Result<VfsPath> {
    Ok(VfsPath::new(Mount::Save, name)?)
}

impl Machine {
    /// Boot: options, kidoku and system globals, then `@01007/@01008`.
    pub fn load_system(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let storage = host.storage(self.id)?;
        let mut config = vec![0u8; CONFIG_SIZE];
        if storage.exists(&path("yu-ris.dat")?) {
            let b = storage.read(&path("yu-ris.dat")?)?;
            let n = b.len().min(CONFIG_SIZE);
            config[..n].copy_from_slice(&b[..n]);
        } else {
            for (k, v) in FIRST_RUN.iter().enumerate() {
                let at = OPTIONS_AT + 4 * k;
                config[at..at + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        for (k, max) in OPTION_MAX.iter().enumerate() {
            let at = OPTIONS_AT + 4 * k;
            let v = i32::from_le_bytes(config[at..at + 4].try_into()?);
            self.options[k] = if v > 0 { v.min(*max) } else { 1 };
        }
        self.config_block = config;
        if storage.exists(&path("save/pk.dat")?) {
            let b = storage.read(&path("save/pk.dat")?)?;
            ensure!(b.len() >= 4, "save/pk.dat is truncated");
            let count = u32::from_le_bytes(b[..4].try_into()?) as usize;
            ensure!(count < 512 && b.len() >= 4 + count * 0x400, "save/pk.dat size does not match its count");
            self.kidoku.clear();
            for j in 0..count {
                let bits = &b[4 + j * 0x400..4 + (j + 1) * 0x400];
                if bits.iter().any(|&x| x != 0) {
                    self.kidoku.insert(j as u32, bits.to_vec());
                }
            }
        }
        if storage.exists(&path("save/save000.dat")?) {
            let b = storage.read(&path("save/save000.dat")?)?;
            let mut at = 0;
            for (id, n) in SYSTEM_GLOBALS {
                // A short file leaves the rest as declared, like `_read`.
                let end = (at + n).min(b.len());
                if end > at {
                    self.set_global_bytes(id, &b[at..end])?;
                }
                at += n;
            }
        }
        self.select_face(host)?;
        self.bgm_gain = self.music_gain();
        let (anim, music) = (self.options[3], self.options[0]);
        for (id, v) in [(1007, anim), (1008, music)] {
            let first = super::expr::unflatten(self.store.dims(id)?, 0);
            self.store.assign(id, &first, 0, i64::from(v), f64::from(v))?;
        }
        Ok(())
    }

    /// Option 5 of `sub_467D74`: 標準ゴシック (weight 400) or 標準明朝
    /// (weight 700), which Windows substitutes with ＭＳ ゴシック/ＭＳ 明朝.
    pub(super) fn select_face(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let (names, bold) = if self.options[4] == 2 {
            (["標準明朝", "ＭＳ 明朝"], true)
        } else {
            (["標準ゴシック", "ＭＳ ゴシック"], false)
        };
        let library = host.font_library(self.id)?;
        let mut alias = None;
        for n in names {
            if let Some(a) = library.resolve_alias(n)? {
                alias = Some(a);
                break;
            }
        }
        let alias = match alias {
            Some(a) => a,
            None => {
                host.append_log(self.id, &format!("YU-RIS face {} has no published alias; using the host default", names[0]))?;
                "default".to_string()
            }
        };
        self.face = (alias, bold);
        self.redraw = true;
        Ok(())
    }

    /// `32·(2·option − 2)` of 256: the engine's DirectSound level for a
    /// 1..5 option (1 is silent).
    pub(super) fn effect_gain(&self, option: usize) -> f32 {
        (self.options[option] - 1).clamp(0, 4) as f32 / 4.0
    }
    /// `@01011(music option) / 256`: the BGM player volume.
    pub(super) fn music_gain(&self) -> f32 {
        let o = i64::from(self.options[0]);
        let v = self.store.int(1011, &[o]).unwrap_or(i64::from(32 * (2 * self.options[0] - 2)));
        v.clamp(0, 256) as f32 / 256.0
    }

    /// `sub_467F8C`: write all three system files.
    pub fn save_system(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut config = std::mem::take(&mut self.config_block);
        config.resize(CONFIG_SIZE, 0);
        for (k, v) in self.options.iter().enumerate() {
            let at = OPTIONS_AT + 4 * k;
            config[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        let count = self.project.count as usize;
        let mut pk = Vec::with_capacity(4 + count * 0x400);
        pk.extend((count as u32).to_le_bytes());
        for j in 0..count {
            match self.kidoku.get(&(j as u32)) {
                Some(bits) => pk.extend(&bits[..0x400]),
                None => pk.extend([0u8; 0x400]),
            }
        }
        let mut system = Vec::new();
        for (id, n) in SYSTEM_GLOBALS {
            system.extend(self.global_bytes(id, n));
        }
        let storage = host.storage(self.id)?;
        storage.write_atomic(&path("yu-ris.dat")?, &config)?;
        storage.write_atomic(&path("save/pk.dat")?, &pk)?;
        storage.write_atomic(&path("save/save000.dat")?, &system)?;
        self.config_block = config;
        Ok(())
    }

    /// Little-endian dwords of a global's storage, `n` bytes long (cells
    /// past the declared size read as zero, like the engine's raw write).
    pub(super) fn global_bytes(&self, id: u32, n: usize) -> Vec<u8> {
        let dims = self.store.dims(id).map(|d| d.to_vec()).unwrap_or_default();
        let cells: usize = dims.iter().map(|&d| d as usize).product::<usize>().max(1);
        let mut out = Vec::with_capacity(n);
        for i in 0..n / 4 {
            let v = if i < cells { self.store.int(id, &super::expr::unflatten(&dims, i)).unwrap_or(0) as i32 } else { 0 };
            out.extend(v.to_le_bytes());
        }
        out
    }

    /// The reverse of [`Machine::global_bytes`].
    pub(super) fn set_global_bytes(&mut self, id: u32, bytes: &[u8]) -> Result<()> {
        let dims = self.store.dims(id)?.to_vec();
        let cells: usize = dims.iter().map(|&d| d as usize).product::<usize>().max(1);
        for (i, c) in bytes.chunks_exact(4).enumerate().take(cells) {
            let v = i32::from_le_bytes(c.try_into()?);
            self.store.assign(id, &super::expr::unflatten(&dims, i), 0, i64::from(v), f64::from(v))?;
        }
        Ok(())
    }
}
