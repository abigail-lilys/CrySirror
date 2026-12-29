//! Party selection. 492200 initializes twelve slots. 491560 stores
//! the unit number in bits 0..6 and the command mode in bit 7.
use super::*;
use crate::games::pages::{self, Act, Aim};
use crate::gfx::Surface;

const FLAGS: [usize; 28] = [
    0, 132, 134, 136, 123, 124, 125, 104, 126, 915, 106, 107, 105, 108, 109, 110, 112, 111, 113,
    114, 115, 116, 117, 164, 118, 119, 121, 120,
];

fn default_mode(difficulty: u8, side: u8, id: u8) -> u8 {
    if difficulty == 0 && !matches!((side, id), (0, 1) | (1, 3)) && id != 0 {
        id | 128
    } else {
        id
    }
}
fn available(e: &Engine, id: u8) -> bool {
    id == 1 || ((id != 24 || e.m.u8(1102) != 0) && e.m.flag(FLAGS[id as usize - 1]) == 1)
}
fn picture(e: &mut Engine) -> R<Surface> {
    let pic = e
        .read_picture(b"battle_bf.mmo")
        .ok_or_else(|| error("battle_bf.mmo"))?;
    if pic.w < 1616 || pic.h < 992 {
        return Err(error("party selection sheet"));
    }
    let i = e.gfx.surfaces.len();
    e.gfx.surfaces.push(Surface::new(1616, 992, 0));
    e.gfx.draw(i, &pic, 0, 0);
    Ok(e.gfx.surfaces.pop().unwrap())
}
fn portrait(id: u8) -> Rect {
    if id == 0 {
        return rect(360, 80, 88, 68);
    }
    let i = i32::from(id) - 1;
    rect(88 * (i % 18), 856 + 68 * (i / 18), 88, 68)
}
fn card(i: i32) -> Rect {
    rect(12 + 176 * (i % 2), 80 + 80 * (i / 2), 88, 68)
}
fn render(e: &mut Engine, sheet: &mut Surface, n: u8, slots: &[u8; 12], at: usize) {
    let s = e.gfx.surfaces.len();
    e.gfx.surfaces.push(std::mem::take(sheet));
    let name = i32::from(if n > 15 { n - 16 } else { n - 1 });
    for (src, x, y) in [
        (rect(0, 0, 360, 600), 0, 0),
        (rect(360, 564, 316, 36), 12, 556),
        (rect(360, 0, 440, 80), 360, 0),
        (
            rect(404 * (name % 4), 600 + 64 * (name / 4), 404, 64),
            378,
            8,
        ),
        (rect(360, 148, 296, 324), 436, 164),
        (rect(360 + 100 * i32::from(at == 0), 472, 100, 92), 696, 504),
    ] {
        e.gfx.copy(s, src, 0, (x, y));
    }
    for (i, src) in [(38, 656), (39, 912), (40, 1064), (41, 1216)] {
        let r = button(i);
        e.gfx.copy(
            s,
            rect(src, 164 + 52 * i32::from(at == i), r.w, r.h),
            0,
            (r.x, r.y),
        );
    }
    let all = slots.iter().all(|&v| v == 0 || v & 128 != 0);
    e.gfx.copy(
        s,
        rect(
            656 + 84 * i32::from(at == 1),
            400 + 36 * i32::from(!all),
            84,
            36,
        ),
        0,
        (264, 556),
    );
    for (i, &slot) in slots.iter().enumerate() {
        let r = card(i as i32);
        e.gfx.copy(s, portrait(slot & 127), 0, (r.x, r.y));
        if slot != 0 {
            for k in 0..2 {
                let state = if at == 2 + i * 3 + 1 + k {
                    1
                } else if usize::from(slot >> 7) == k {
                    2
                } else {
                    0
                };
                e.gfx.copy(
                    s,
                    rect(520 + 72 * state, 80 + k as i32 * 32, 72, 32),
                    0,
                    (r.x + 88, r.y + k as i32 * 36),
                );
            }
        }
        if at == 2 + i * 3 {
            for y in [r.y - 2, r.y + r.h] {
                e.gfx.fill(0, rect(r.x, y, r.w, 2), 0xffd354);
            }
        }
    }
    *sheet = e.gfx.surfaces.pop().unwrap();
}
async fn change(e: &mut Engine, slots: &mut [u8; 12], i: usize) -> R {
    let Some(data) = e.files.data(b"StatusP.dat").filter(|v| v.len() >= 28 * 132) else {
        return Err(error("StatusP.dat"));
    };
    let ids: Vec<_> = (1..=28u8)
        .filter(|&id| available(e, id) && e.m.u8(2628 + 40 * (id as usize - 1)) == 0)
        .collect();
    let names: Vec<_> = ids
        .iter()
        .map(|id| {
            let start = (*id as usize - 1) * 132;
            let name = data[start..start + 32]
                .split(|&v| v == 0)
                .next()
                .unwrap_or_default();
            let mut label = e.files.decode(name);
            if slots.iter().any(|v| v & 127 == *id) {
                label.insert_str(0, "✓ ");
            }
            label
        })
        .collect();
    if let Some(index) = pages::pick(e, &names, true).await? {
        let id = ids[index];
        if let Some(j) = slots.iter().position(|&v| v & 127 == id) {
            slots.swap(i, j);
        } else {
            slots[i] = default_mode(e.m.u8(1036), e.m.u8(1040), id);
        }
    }
    Ok(())
}

fn button(i: usize) -> Rect {
    match i {
        38 => rect(456, 180, 256, 52),
        39 => rect(508, 248, 152, 52),
        40 => rect(508, 312, 152, 52),
        _ => rect(456, 384, 256, 52),
    }
}

async fn settings(e: &mut Engine) -> R {
    let groups = ["Music", "Effects", "Voice"].map(str::to_owned);
    let levels = ["100%", "75%", "50%", "25%", "Off"].map(str::to_owned);
    if let Some(i) = pages::pick(e, &groups, true).await?
        && let Some(level) = pages::pick(e, &levels, true).await?
    {
        e.set_volume(
            [Channel::Music, Channel::Effect(0), Channel::Voice(0)][i],
            [0, -250, -602, -1204, -5000][level],
        );
    }
    Ok(())
}

impl Stage {
    async fn preview(&mut self, e: &mut Engine) -> R {
        let old = (self.focus, self.yaw);
        let [w, h] = self.field.shape;
        self.focus = [w as f32 / 2., h as f32 / 2.];
        loop {
            self.draw(e)?;
            e.peek().await?;
            if e.any_held(&[Key::Cancel, Key::Enter, Key::Space]) {
                pages::all_up(e).await?;
                e.wait_up(Key::Space).await?;
                break;
            }
            let dx = i32::from(e.held(Key::Right)) - i32::from(e.held(Key::Left));
            let dz = i32::from(e.held(Key::Up)) - i32::from(e.held(Key::Down));
            self.focus[0] = (self.focus[0] + dx as f32 * 0.25).clamp(0., (w - 1) as f32);
            self.focus[1] = (self.focus[1] + dz as f32 * 0.25).clamp(0., (h - 1) as f32);
            self.yaw += e.take_wheel() as f32 * 15.;
        }
        (self.focus, self.yaw) = old;
        Ok(())
    }
    // 4e61f0 builds the victory and defeat conditions from jyo.mmo.
    async fn conditions(&self, e: &mut Engine, n: u8) -> R {
        let pic = e.read_picture(b"jyo.mmo").ok_or_else(|| error("jyo.mmo"))?;
        let idx = e.gfx.surfaces.len();
        e.gfx.surfaces.push(Surface::new(704, 328, 0));
        e.gfx.draw(idx, &pic, 0, 0);
        let stage = if n > 15 { n - 15 } else { n };
        let turns = i32::from(self.field.turn_limit);
        let loss = if e.m.u8(1036) == 0 {
            212
        } else if stage == 1 {
            96
        } else {
            112 + 16 * i32::from(stage >= 4 && available(e, 10))
        };
        let mut put = |src, x, y| e.gfx.copy_masked(idx, src, 0, (214 + x, 136 + y), 0x00ff00);
        put(rect(0, 0, 372, 328), 0, 0);
        put(rect(372 + 32 * (turns / 10 % 10), 0, 32, 36), 188, 16);
        put(rect(372 + 32 * (turns % 10), 0, 32, 36), 216, 16);
        if stage == 16 {
            put(rect(372, 36, 272, 28), 44, 120);
        } else {
            for i in 0..2 {
                put(rect(372, 64 + i * 16, 332, 16), 16, 116 + i * 24);
            }
        }

        put(rect(372, loss, 332, 16), 16, 208);
        put(rect(372, 144, 332, 16), 16, 232);
        if stage != 16 {
            put(rect(372, 160, 332, 16), 16, 256);
        }
        put(rect(372, 176, 60, 36), 156, 284);
        e.gfx.surfaces.pop();
        loop {
            e.peek().await?;
            if e.any_held(&[Key::Cancel, Key::Enter, Key::Space]) {
                break;
            }
        }
        e.wait_up(Key::Space).await?;
        pages::all_up(e).await
    }

    pub(super) async fn deploy(&mut self, e: &mut Engine, n: u8) -> R {
        let mut sheet = picture(e)?;
        let mut slots = [0; 12];
        let mut ids = vec![1, 2, 3];
        for id in [4, 10] {
            if available(e, id) {
                ids.push(id);
            }
        }
        for (slot, id) in slots.iter_mut().zip(ids) {
            *slot = default_mode(e.m.u8(1036), e.m.u8(1040), id);
        }
        let mut areas = vec![rect(696, 504, 100, 92), rect(264, 556, 84, 36)];
        for i in 0..12 {
            let r = card(i);
            areas.extend([
                r,
                rect(r.x + 88, r.y, 72, 32),
                rect(r.x + 88, r.y + 36, 72, 32),
            ]);
        }
        areas.extend((38..=41).map(button));
        let mut aim = Aim::new(e, areas, Some(0));
        pages::all_up(e).await?;
        e.show_cursor(true);
        e.gfx.cover(None);
        loop {
            e.m.put(1178, &slots);
            self.draw(e)?;
            render(e, &mut sheet, n, &slots, aim.at.unwrap_or(usize::MAX));
            match aim.next(e).await? {
                Act::Move => continue,
                Act::Back => {
                    aim.at = Some(0);
                    continue;
                }
                Act::Take => {}
            }
            let Some(index) = aim.at else { continue };
            match index {
                0 => break,
                38 => self.preview(e).await?,
                39 => self.conditions(e, n).await?,
                40 => settings(e).await?,
                41 => {
                    let indices: Vec<_> = (0..12)
                        .filter(|&i| self.field.spawn(200 + i).is_some())
                        .collect();
                    let select: Vec<_> = indices
                        .iter()
                        .map(|&i| format!("{}  ·  {}", i + 1, slots[i as usize] & 127))
                        .collect();
                    if let Some(i) = pages::pick(e, &select, true).await? {
                        change(e, &mut slots, indices[i] as usize).await?;
                    }
                }
                1 => {
                    let bit = if slots.iter().any(|&v| v != 0 && v < 128) {
                        128
                    } else {
                        0
                    };
                    for v in &mut slots {
                        if *v != 0 {
                            *v = (*v & 127) | bit;
                        }
                    }
                }
                _ => {
                    let i = (index - 2) / 3;
                    match (index - 2) % 3 {
                        0 => change(e, &mut slots, i).await?,
                        k if slots[i] != 0 => slots[i] = (slots[i] & 127) | (((k - 1) as u8) << 7),
                        _ => {}
                    }
                }
            }
        }
        for (i, slot) in slots.into_iter().enumerate() {
            let id = slot & 127;
            if id != 0
                && let Some(cell) = self.field.spawn(200 + i as u8)
            {
                self.field.units.push(Unit {
                    enemy: false,
                    id: id.into(),
                    cell,
                });
                e.m.put(2628 + 40 * (id as usize - 1), &[1]);
            }
        }
        if let Some(cell) = self.field.spawn(200) {
            self.focus = cell.map(f32::from);
        }
        self.draw(e)
    }
}

#[test]
fn initial_command_mode_follows_leader_and_difficulty() {
    assert_eq!(default_mode(0, 0, 1), 1);
    assert_eq!(default_mode(0, 0, 3), 131);
    assert_eq!(default_mode(0, 1, 3), 3);
    assert_eq!(default_mode(1, 0, 3), 3);
}
