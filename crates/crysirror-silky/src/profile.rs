use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use crysirror_resource::{pe::PeData, read_all};
use sha2::{Digest, Sha256};

pub(crate) mod scenarios;
pub mod fuyukuru;

const EXE: &str = "5cd4c8839bf90546fa229c05e04d8b7c987c2691bcbdf454374ed7719e7bfa0f";
const START: &str = "2614377a87df6a99153fe839ff735d4ff2148b9f95e3e868a0807e85bcd3a86b";
const MAIN: &str = "ff066f66b0e35ec8bb21fac019fe30a12b2fd01fd68d0ecd695344c8ed4ef2a2";
pub(crate) const TITLE_SCRIPT: &str = "silky/script/MAIN.MES";
pub(crate) const LIBRARY: &str = "4e540005dc5f6b7c4f76ab61d211bc721af15a6c1a88d813535ba280ae289d61";
pub const CANVAS: [u32; 2] = [1280, 720];
pub const BUTTONS: usize = 6;
pub const FACE_ATLAS: &str = "silky/layer/TITLEA_P.AKB";

pub(crate) fn title_module(bytes: Vec<u8>) -> Result<crate::mes::Module> {
    verify_bytes(&bytes, MAIN, "title MES")?;
    crate::mes::Module::parse("MAIN.MES", bytes)
}

pub(crate) fn verify_bytes(bytes: &[u8], digest: &str, name: &str) -> Result<()> {
    ensure!(
        format!("{:x}", Sha256::digest(bytes)) == digest,
        "unreviewed Silky {name} revision"
    );
    Ok(())
}

pub fn verify_executable(bytes: &[u8]) -> Result<()> {
    const ENTRY: &[u8] = b"<StartUp>start.mes</StartUp>";
    verify_bytes(bytes, EXE, "executable")?;
    ensure!(
        bytes.windows(ENTRY.len()).any(|s| s == ENTRY),
        "Silky startup configuration missing"
    );
    Ok(())
}

pub(crate) fn read(storage: &dyn ClientStorage, path: &str, limit: u64) -> Result<Vec<u8>> {
    let reader = storage
        .open_asset(&VfsPath::new(Mount::Asset, path)?)
        .with_context(|| format!("Silky asset {path}"))?;
    read_all(reader.as_ref(), limit)
}

fn le32(bytes: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes
            .get(at..at + 4)
            .context("short Silky record")?
            .try_into()?,
    ))
}

// Offsets in the native MES are relative to the byte following both label tables.
pub(crate) fn code(bytes: &[u8]) -> Result<&[u8]> {
    let count = u64::from(le32(bytes, 0)?) + u64::from(le32(bytes, 4)?);
    bytes
        .get(usize::try_from(8 + 4 * count)?..)
        .context("Silky MES label table exceeds module")
}

pub(crate) fn member(code: &[u8], pc: usize, scope: &str, suffix: &str) -> Result<String> {
    let operand = code
        .get(pc..)
        .and_then(|s| s.strip_prefix(&[0x33]))
        .context("expected Silky MES string instruction")?;
    let end = operand
        .iter()
        .take(128)
        .position(|&b| b == 0)
        .context("unterminated Silky MES resource")?;
    resource_name(&operand[..end], scope, suffix)
}

pub(crate) fn resource_name(raw: &[u8], scope: &str, suffix: &str) -> Result<String> {
    ensure!(raw.len() < 128, "oversized Silky resource name");
    let name = std::str::from_utf8(raw)?.to_ascii_uppercase();
    ensure!(
        name.ends_with(suffix)
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "invalid Silky title resource name"
    );
    Ok(format!("silky/{scope}/{name}"))
}

pub(crate) fn check_asset(path: &str, scope: &str, suffix: &str) -> Result<()> {
    let member = path.rsplit('/').next().context("missing saved asset name")?;
    ensure!(resource_name(member.as_bytes(), scope, suffix)? == path, "invalid saved Silky asset");
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Button {
    pub rect: [u32; 4],
    src: [u32; 2],
}

impl Button {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let [l, t, w, h] = self.rect;
        (l as i32..(l + w) as i32).contains(&x) && (t as i32..(t + h) as i32).contains(&y)
    }
    pub fn uv(&self, row: u32, atlas: [u32; 2]) -> [f32; 4] {
        let [x, y] = self.src;
        let [_, _, w, h] = self.rect;
        let y = y + row * h;
        [
            x as f32 / atlas[0] as f32,
            y as f32 / atlas[1] as f32,
            (x + w) as f32 / atlas[0] as f32,
            (y + h) as f32 / atlas[1] as f32,
        ]
    }
}

fn buttons(area: &[u8], positions: &[u8], sizes: &[u8], atlas: [u32; 2]) -> Result<Vec<Button>> {
    button_group(area, positions, sizes, atlas, 0, BUTTONS)
}

fn button_group(area: &[u8], positions: &[u8], sizes: &[u8], atlas: [u32; 2], first: usize, count: usize) -> Result<Vec<Button>> {
    ensure!(
        le32(area, 0)? as usize == count && area.len() == 4 + 20 * count,
        "Silky title AREA count"
    );
    let mut buttons = vec![None; count];
    for rec in area[4..].chunks_exact(20) {
        let id = (le32(rec, 0)? as usize).checked_sub(first).context("invalid Silky button group")?;
        ensure!(
            id < count && buttons[id].is_none(),
            "invalid Silky title AREA ID"
        );
        let [l, t, r, b] = [le32(rec, 4)?, le32(rec, 8)?, le32(rec, 12)?, le32(rec, 16)?];
        ensure!(
            l < r && t < b && r <= CANVAS[0] && b <= CANVAS[1],
            "Silky title AREA bounds"
        );
        let [w, h] = [le32(sizes, 8 * id)?, le32(sizes, 8 * id + 4)?];
        ensure!(
            [r - l, b - t] == [w, h],
            "Silky AREA and button size disagree"
        );
        let src = [le32(positions, 8 * id)?, le32(positions, 8 * id + 4)?];
        ensure!(
            u64::from(src[0]) + u64::from(w) <= atlas[0].into()
                && u64::from(src[1]) + 4 * u64::from(h) <= atlas[1].into(),
            "Silky title atlas bounds"
        );
        buttons[id] = Some(Button {
            rect: [l, t, w, h],
            src,
        });
    }
    buttons
        .into_iter()
        .map(|b| b.context("missing Silky title button"))
        .collect()
}

fn akb_header<const N: usize>(storage: &dyn ClientStorage, path: &str) -> Result<[u8; N]> {
    let image = storage.open_asset(&VfsPath::new(Mount::Asset, path)?)?;
    let mut head = [0; N];
    let mut offset = 0;
    while offset < head.len() {
        let n = image.read_at(offset as u64, &mut head[offset..])?;
        ensure!(
            n > 0 && n <= head.len() - offset,
            "short AKB header at {path}"
        );
        offset += n;
    }
    ensure!(&head[..4] == b"AKB ", "expected native AKB at {path}");
    Ok(head)
}

pub(crate) fn dimensions(storage: &dyn ClientStorage, path: &str) -> Result<[u32; 2]> {
    let head = akb_header::<8>(storage, path)?;
    Ok([
        u16::from_le_bytes([head[4], head[5]]) as u32,
        u16::from_le_bytes([head[6], head[7]]) as u32,
    ])
}

/// Destination rectangle written by a script-directed AKB surface load.
pub(crate) fn cut_in_bounds(storage: &dyn ClientStorage, path: &str) -> Result<[u32; 4]> {
    check_asset(path, "layer", ".AKB")?;
    cut_in_header_bounds(&akb_header::<32>(storage, path)?)
}

fn cut_in_header_bounds(header: &[u8; 32]) -> Result<[u32; 4]> {
    let size = [u16::from_le_bytes([header[4],header[5]]), u16::from_le_bytes([header[6],header[7]])];
    ensure!(size.map(u32::from) == CANVAS, "cut-in logical canvas does not match the profile");
    let [left, top, right, bottom] = [16, 20, 24, 28].map(|at| u32::from_le_bytes(header[at..at+4].try_into().unwrap()));
    ensure!(left < right && top < bottom && right <= CANVAS[0] && bottom <= CANVAS[1], "invalid cut-in source rectangle");
    Ok([left, top, right-left, bottom-top])
}

#[cfg(test)]
mod cut_in_tests {
    use super::*;

    #[test]
    fn cut_in_blits_only_the_coded_rectangle_of_a_24_bit_canvas() {
        let mut header = [0; 32];
        header[..4].copy_from_slice(b"AKB ");
        header[4..6].copy_from_slice(&1280u16.to_le_bytes());
        header[6..8].copy_from_slice(&720u16.to_le_bytes());
        header[11] = 0xc0;
        for (i, value) in [12u32, 15, 1264, 606].into_iter().enumerate() {
            header[16 + i * 4..20 + i * 4].copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(cut_in_header_bounds(&header).unwrap(), [12, 15, 1252, 591]);
        for right in [12u32, 11, 1281, u32::MAX] {
            header[24..28].copy_from_slice(&right.to_le_bytes());
            assert!(cut_in_header_bounds(&header).is_err());
        }
    }
}

pub struct Area {
    pub id: u32,
    pub rect: [u32; 4],
}
impl Area {
    pub fn hit(&self, x: i32, y: i32) -> bool {
        let [l, t, w, h] = self.rect;
        (l as i32..(l + w) as i32).contains(&x) && (t as i32..(t + h) as i32).contains(&y)
    }
}
pub(crate) fn areas(storage: &dyn ClientStorage, name: &str, digest: &str) -> Result<Vec<Area>> {
    let data = read(storage, &format!("silky/data/{name}.AREA"), 4096)?;
    verify_bytes(&data, digest, name)?;
    let n = le32(&data, 0)? as usize;
    ensure!(n <= 100 && data.len() == 4 + 20 * n, "invalid {name} area");
    let mut result = Vec::with_capacity(n);
    for rec in data[4..].chunks_exact(20) {
        let id = le32(rec, 0)?;
        let [l, t, r, b] = [le32(rec, 4)?, le32(rec, 8)?, le32(rec, 12)?, le32(rec, 16)?];
        ensure!(
            l < r && r <= 1280 && t < b && b <= 720 && !result.iter().any(|a: &Area| a.id == id),
            "invalid {name} rectangle"
        );
        result.push(Area {
            id,
            rect: [l, t, r - l, b - t],
        });
    }
    Ok(result)
}
pub struct Title {
    pub(crate) alternate_cg_data: bool,
    pub(crate) room_maps: crate::room::Maps,
    pub(crate) library: crate::mes::machine::Library,
    pub recall_flag_ids: [u32; 8],
    pub gallery: crate::gallery::Catalogue,
    pub gallery_controls: Vec<Area>,
    pub system_controls: Vec<Area>,
    pub sound_controls: Vec<Area>,
    pub viewer_controls: Vec<Area>,
    pub bonus_controls: Vec<Area>,
    pub music_controls: Vec<Area>,
    pub opening: super::story::Opening,
    pub background: String,
    pub atlas: String,
    pub atlas_size: [u32; 2],
    pub face_atlas_size: [u32; 2],
    pub buttons: Vec<Button>,
}

impl Title {
    // mes boot. Enter the native title controller at a reviewed
    // checkpoint. This does not execute the preceding configuration and splash code.
    pub fn load(storage: &dyn ClientStorage, executable: &str) -> Result<Self> {
        let bytes = read(storage, executable, 8 << 20)?;
        verify_executable(&bytes)?;
        let pe = PeData::parse(&bytes)?;
        let mut recall_flag_ids = [0; 8];
        let flags = pe.rva_slice(0x16e990, 36)?;
        ensure!(le32(flags, 32)? == u32::MAX, "unrecognized recall selector table");
        for (i, id) in recall_flag_ids.iter_mut().enumerate() { *id = le32(flags, i * 4)?; }
        let start = read(storage, "silky/script/START.MES", 1 << 20)?;
        verify_bytes(&start, START, "START.MES")?;
        let start = code(&start)?;
        let library = read(storage, &member(start, 0x3b2, "script", ".LIB")?, 1 << 20)?;
        verify_bytes(&library, LIBRARY, "startup library")?;
        let main = read(storage, &member(start, 0x700, "script", ".MES")?, 1 << 20)?;
        verify_bytes(&main, MAIN, "title MES")?;
        let main = code(&main)?;
        let background = member(main, 0x5d0, "layer", ".AKB")?;
        let atlas = member(main, 0x618, "layer", ".AKB")?;
        ensure!(
            dimensions(storage, &background)? == CANVAS,
            "Silky title canvas mismatch"
        );
        let atlas_size = dimensions(storage, &atlas)?;
        let face_atlas_size = dimensions(storage, FACE_ATLAS)?;
        ensure!(
            face_atlas_size[0] >= 3 * 447 && face_atlas_size[1] >= 2 * 341,
            "Silky title expression atlas bounds"
        );
        let area = read(storage, "silky/data/TITLE.AREA", 1024)?;
        // Preferred-image RVAs for the two tables used by native draw at 0x493010.
        let buttons = buttons(
            &area,
            pe.rva_slice(0x16f3e0, 8 * BUTTONS)?,
            pe.rva_slice(0x16f4a0, 8 * BUTTONS)?,
            atlas_size,
        )?;
        Ok(Self {
            alternate_cg_data: crate::dynamic_cg::alternate_data(storage)?,
            room_maps: crate::room::Maps::load(storage)?,
            library: crate::mes::machine::Library::load(crate::mes::Module::parse("LIBLARY.LIB", library)?)?,
            gallery: crate::gallery::Catalogue::load(&pe)?,
            gallery_controls: areas(
                storage,
                "CGMODE",
                "2ccfb5c0ef16da017cba5ece19fdbfea9011ca6bf3b19d523f1c0923d0bcfaff",
            )?,
            system_controls: areas(
                storage,
                "CONFIG00",
                "3d6690c0a819e5fff85324b2e7a3a0eff6799270b1b3e7bfdffb195c666df21e",
            )?,
            sound_controls: areas(
                storage,
                "CONFIG01",
                "90733d677c9e86b65ff9ed8b23cc53dc98247a79016c34d65aadab3db6414848",
            )?,
            viewer_controls: areas(
                storage,
                "ANNEVIEWER",
                "b781d224640e98ba917ca478ac87f00ed2efc6bfbcca960def71d7f53e6ebe63",
            )?,
            recall_flag_ids,
            bonus_controls: areas(
                storage,
                "TITLE2",
                "dc8de83351dff41a019f56602cabc25e3d0ad5e208c8eb9111be37b3965e3e32",
            )?,
            music_controls: areas(
                storage,
                "SOUNDMODE",
                "d9d8c7ec7a57c06136529e3cc181604b25d0cd11017f4218a78271ac41f0324b",
            )?,
            opening: super::story::Opening::load(storage, main)?,
            background,
            atlas,
            atlas_size,
            face_atlas_size,
            buttons,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mes_operand_is_relative_to_both_label_tables() {
        let mut mes = vec![1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        mes.extend_from_slice(b"\x33title_P.akb\0");
        assert_eq!(
            member(code(&mes).unwrap(), 0, "layer", ".AKB").unwrap(),
            "silky/layer/TITLE_P.AKB"
        );
        assert!(code(&mes[..12]).is_err());
        assert!(member(b"\x33../title.akb\0", 0, "layer", ".AKB").is_err());
    }
    #[test]
    fn area_ids_drive_atlas_selection_and_exclude_far_edges() {
        let mut area = (BUTTONS as u32).to_le_bytes().to_vec();
        for id in (0..BUTTONS as u32).rev() {
            for word in [id, 10 * id, 0, 10 * id + 10, 4] {
                area.extend(word.to_le_bytes());
            }
        }
        let sizes: Vec<_> = (0..BUTTONS)
            .flat_map(|_| [10u32, 4])
            .flat_map(u32::to_le_bytes)
            .collect();
        let positions = vec![0; 8 * BUTTONS];
        let list = buttons(&area, &positions, &sizes, [20, 16]).unwrap();
        assert!(list[1].contains(10, 3));
        assert!(!list[1].contains(20, 3));
        assert_eq!(list[1].uv(2, [20, 16]), [0., 0.5, 0.5, 0.75]);
        assert!(buttons(&area, &positions, &sizes, [20, 15]).is_err());
        area[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert!(buttons(&area, &positions, &sizes, [20, 16]).is_err());
    }
}
