//! Town notifications and recruitment. The scripts apply inventory and
//! party changes themselves after these modal calls return.
use super::*;
use crate::gfx::over;
use pages::{Page, put};

fn sheet(e: &mut Engine, name: &str) -> R<Surface> {
    let Some(pic) = e.read_picture(name.as_bytes()) else {
        return e.fault(format!("missing DK4 notice {name}"));
    };
    let slot = e.gfx.surfaces.len();
    e.gfx
        .surfaces
        .push(Surface::new(pic.w as i32, pic.h as i32, 0));
    e.gfx.draw(slot, &pic, 0, 0);
    Ok(e.gfx.surfaces.pop().unwrap())
}

async fn wait(e: &mut Engine, page: Page, sound: &[u8], ms: u64) -> R<bool> {
    page.show(e);
    e.play_effect(sound, 0);
    let start = e.now();
    let result = async {
        loop {
            e.peek().await?;
            if e.now().saturating_sub(start) >= ms
                || e.any_held(&[Key::Ctrl, Key::Enter, Key::Cancel])
            {
                break;
            }
        }
        pages::all_up(e).await
    }
    .await;
    page.close(e);
    result.map(|_| true)
}

// 490fb0 indexes 32-pixel rows after the dialog background.
pub(in crate::games::remakes) async fn joined(e: &mut Engine, p: &Params) -> R<bool> {
    let source = sheet(e, "Dialog11.mmo")?;
    let row = p.n(1);
    if source.w < 520 || source.h < 156 || row > ((source.h - 156) / 32) as u32 {
        return e.fault("DK4 Dialog11 row");
    }
    let mut page = Page::open(e, false);
    page.to.px.fill(0x80000000);
    put(
        &source,
        rect(0, 0, 520, 124),
        &mut page.to,
        (140, 238),
        over,
    );
    put(
        &source,
        rect(0, 124 + 32 * row as i32, 424, 32),
        &mut page.to,
        (188, 298),
        over,
    );
    wait(e, page, b"m52.wav", 6000).await
}

// 470b60 reserves a gap for the count on items 31 through 38.
pub(in crate::games::remakes) async fn item(e: &mut Engine, p: &Params) -> R<bool> {
    let id = p.n(1);
    let count = p.or(2, 1);
    let multiple = (31..=38).contains(&id);
    if id > 42 || multiple && !(1..=16).contains(&count) {
        return Ok(false);
    }
    let message = sheet(e, &format!("item_get{id:02}.mmo"))?;
    let atlas = sheet(e, "item_get.mmo")?;
    if atlas.w < 520 || atlas.h < 424 || message.w < 432 || message.h < 88 {
        return e.fault("DK4 item notice size");
    }
    let mut page = Page::open(e, false);
    let to = &mut page.to;
    put(&atlas, rect(0, 136, 520, 144), to, (140, 240), over);
    put(&atlas, rect(384, 344, 80, 80), to, (148, 274), over);
    let (x, y) = match id {
        0..=14 => (256, 344),
        15..=30 => (192, 344),
        31..=38 => ((id as i32 - 31) * 64, 280),
        39 => (128, 344),
        40 => (320, 344),
        41 => (64, 344),
        _ => (0, 344),
    };
    put(&atlas, rect(x, y, 64, 64), to, (156, 282), over);
    if multiple && count == 1 {
        put(&message, rect(0, 0, 140, 88), to, (224, 272), over);
        put(&message, rect(214, 0, 218, 88), to, (366, 272), over);
    } else {
        put(&message, rect(0, 0, 432, 88), to, (224, 272), over);
        if multiple {
            put(
                &atlas,
                rect(32 * (count as i32 - 1), 0, 32, 36),
                to,
                (372, 296),
                over,
            );
        }
    }
    put(&atlas, rect(0, 36, 520, 64), to, (140, 198), over);
    put(&atlas, rect(0, 100, 520, 36), to, (140, 366), over);
    wait(e, page, b"m53.wav", 5000).await
}

// 492bd0 maps the script's candidate number to the StatusP row.
// 492a50 returns 1 or 2 for a choice and 3 for cancel.
pub(in crate::games::remakes) async fn recruit(e: &mut Engine, p: &Params) -> R<bool> {
    const MEMBERS: [u8; 16] = [5, 6, 9, 8, 12, 11, 14, 15, 17, 18, 20, 21, 22, 23, 25, 26];
    match p.n(1) {
        0 if (1..=16).contains(&p.n(2)) && p.n(3) < 2 => {
            e.own.remakes.dk4.recruits[p.u(3)] = Some(MEMBERS[p.u(2) - 1]);
        }
        1 => {
            let data = e
                .files
                .data(b"StatusP.dat")
                .filter(|s| s.len() >= 28 * 132)
                .ok_or_else(|| Stop::Fault("DK4 StatusP.dat".into()))?;
            let mut labels = vec![];
            let mut results = vec![];
            for (i, slot) in e.own.remakes.dk4.recruits.iter().enumerate() {
                if let Some(id) = slot {
                    let start = (*id as usize - 1) * 132;
                    let name = data[start..start + 32]
                        .split(|&c| c == 0)
                        .next()
                        .unwrap_or_default();
                    labels.push(e.files.decode(name));
                    results.push(i as u32 + 1);
                }
            }
            if labels.is_empty() {
                return e.fault("DK4 empty recruitment list");
            }
            let choice = pages::pick(e, &labels, true).await?;
            e.play_effect(
                if choice.is_some() {
                    b"dk4se011.wav"
                } else {
                    b"dk4se012.wav"
                },
                4,
            );
            e.answer_word(choice.map_or(3, |i| results[i]));
            e.own.remakes.dk4.recruits = [None; 2];
        }
        _ => return Ok(false),
    }
    Ok(true)
}
