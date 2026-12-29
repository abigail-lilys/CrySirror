//! What several titles do in the same way.

use crate::audio::Channel;
use crate::engine::{Engine, Key, Params, R};
use crate::gfx::Rect;

/// Animations are named by two numbers.
pub(super) fn stream(e: &Engine, p: &Params, i: usize) -> Option<usize> {
    let (a, b) = (p.u(i), p.u(i + 1));
    let slot = Some(a.wrapping_mul(10).wrapping_add(b))
        .filter(|&i| a < 100 && b < 10 && i < e.anim.slots.len());
    if slot.is_none() {
        e.note(format!("there is no animation {a}:{b}"));
    }
    slot
}
/// The calls that name an animation, and those for all of them.
pub(super) async fn animation(e: &mut Engine, p: &Params) -> R<bool> {
    let no = p.n(0);
    match no {
        5 => e.anim.stop_all(),
        6 => e.anim.halt_all(),
        7 => e.reload_animations(),
        0..=4 | 8 => {
            let Some(i) = stream(e, p, 1) else {
                return Ok(true);
            };
            match no {
                0 => e.load_animation(i, i),
                1 => e.start_animation(i),
                2 => e.stop_animation(i),
                3 => e.halt_animation(i),
                4 => e.wait_animation(i).await?,
                _ => e.draw_first_cell(i),
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Hide the screen behind a colour, or show it again.
pub(super) fn hide(e: &mut Engine, p: &Params) {
    if p.len() > 1 {
        e.hide(p.n(1));
    } else {
        e.gfx.cover(None);
    }
}
pub(super) async fn fade(e: &mut Engine, p: &Params, ms: u32) -> R {
    if p.len() > 1 {
        e.fade_out(p.n(1), ms, true).await
    } else {
        e.fade_in(ms, true).await
    }
}

/// Count the letters of a text instead of showing it.
pub(super) fn width(e: &Engine, text: &[u8]) -> u32 {
    e.letters(text)
        .iter()
        .map(|l| if l.1 { 2 } else { 1 })
        .sum()
}

/// The area, the surface and the place of a copy.
pub(super) fn ways(p: &Params) -> ((usize, Rect), (usize, i32, i32)) {
    let (x, y) = p.at(6);
    ((p.u(5), p.corners(1)), (p.u(8), x, y))
}

/// Wait for a sound. Shift ends it.
pub(super) async fn hear(e: &mut Engine, c: Channel) -> R {
    while e.playing(c) {
        if e.held(Key::Shift) {
            e.stop_sound(c);
            break;
        }
        e.peek().await?;
    }
    Ok(())
}

/// Draw a picture at its own place or at another one.
pub(super) fn picture_at(e: &mut Engine, name: &[u8], at: Option<(i32, i32)>) {
    if let Some(pic) = e.read_picture(name) {
        let (i, w) = (e.target(), e.p.words.picture);
        let (x, y) = at.unwrap_or((pic.x, pic.y));
        e.gfx.draw(i, &pic, x, y);
        for (i, v) in [x, y, pic.w as i32, pic.h as i32].into_iter().enumerate() {
            e.set_sw(w + i, v as u32);
        }
    }
}
