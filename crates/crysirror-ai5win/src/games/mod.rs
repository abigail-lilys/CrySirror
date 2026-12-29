//! The titles. Each has its own numbers of system and utility calls.

pub(crate) mod aiwin;
mod classic;
mod colors;
mod datsuijan2;
mod doukyuusei;
mod doukyuusei2;
mod dungeon;
mod ime;
mod isaku;
mod kakyuusei;
mod modern;
mod pages;
mod profiles;
mod refrain_blue;
pub(crate) mod remakes;
mod shared;

pub use profiles::{nonomura, profile};

use crate::anim::Drawn;
use crate::engine::{Engine, Params, R};
use crate::memory::{DATA, MAP, MENU_NUMBERS, MENU_PLACES, PALETTE};
use crate::profile::{Game, NONE};

/// State that only one title has.
#[derive(Default)]
pub(crate) struct Own {
    pub aiwin: aiwin::Aiwin,
    pub classic: classic::Classic,
    pub isaku: isaku::Isaku,
    pub doukyuusei: doukyuusei::Doukyuusei,
    pub doukyuusei2: doukyuusei2::Doukyuusei2,
    pub kakyuusei: kakyuusei::Kakyuusei,
    pub modern: modern::Modern,
    pub refrain: refrain_blue::Refrain,
    pub datsuijan2: datsuijan2::Datsuijan2,
    pub remakes: remakes::Remakes,
    pub ime: ime::Ime,
    /// Steps of the music, the effects and the voices that the script chose.
    pub volume: [u32; 3],
    /// Flags of the script from before a choice.
    pub choice_flags: u16,
    pub town: crate::map::Town,
}

/// Fill the variables before the first script runs.
pub(crate) fn prepare(e: &mut Engine) {
    e.own = Own {
        volume: [4; 3],
        ..Own::default()
    };
    let w = e.p.words;
    let (width, height) = e.gfx.view;
    for (i, v) in [0, 0, width, height].into_iter().enumerate() {
        if w.text != NONE {
            e.set_sw(w.text + i, v as u32);
        }
    }
    if w.font != NONE {
        for i in [w.font, w.font + 1, w.char_space, w.line_space] {
            e.set_sw(i, 16);
        }
    }
    e.set_sl(e.p.longs.picture, 0x2_0000);
    match e.p.family {
        Game::Yuno | Game::YunoEnglish | Game::Shangrlia | Game::Shangrlia2 => classic::prepare(e),
        Game::Isaku => isaku::prepare(e),
        Game::Doukyuusei => doukyuusei::prepare(e),
        Game::Doukyuusei2 => doukyuusei2::prepare(e),
        Game::Kakyuusei => kakyuusei::prepare(e),
        g if modern::has(g) => modern::prepare(e),
        Game::RefrainBlue => refrain_blue::prepare(e),
        g if datsuijan2::has(g) => datsuijan2::prepare(e),
        g if remakes::has(g) => remakes::prepare(e),
        g if aiwin::has(g) => aiwin::prepare(e),
        _ => {}
    }
    if e.p.game == Game::Nonomura {
        let indexed = e.p.depth == crate::gfx::Depth::Indexed;
        let (back, front, mask) = if indexed { (7, 15, 8) } else { (0, 0x7fff, 0) };
        e.set_sw(w.flags, (0x27 | e.p.flags.load_palette).into());
        for (i, v) in [
            (w.back, back),
            (w.front, front),
            (w.mask, mask),
            (w.weight, 1),
        ] {
            e.set_sw(i, v);
        }
        (e.text.back, e.text.front) = (back, front);
    }
    restore(e);
    if w.font != NONE {
        e.use_font();
    }
}

/// Addresses in the system variables are not those of the save.
pub(crate) fn restore(e: &mut Engine) {
    let (l, at) = (e.p.longs, e.p.layout);
    if let Some(p) = at.pointer {
        e.m.put(p, &(at.system_words as u32).to_le_bytes());
    }
    for (i, v) in [
        (l.memory, 0),
        (l.file, DATA),
        (l.palette, PALETTE),
        (l.menu_places, MENU_PLACES),
        (l.menu_numbers, MENU_NUMBERS),
        (l.map_data, MAP),
    ] {
        e.set_sl(i, v as u32);
    }
    e.set_sw(e.p.words.heap, at.heap as u32);
    match e.p.family {
        _ if e.p.game == Game::Nonomura => {}
        Game::Isaku => isaku::restore(e),
        Game::Doukyuusei => e.turn(e.p.flags.log_on, true),
        Game::Doukyuusei2 => doukyuusei2::restore(e),
        Game::Kakyuusei => kakyuusei::restore(e),
        g if modern::has(g) => modern::restore(e),
        Game::RefrainBlue => refrain_blue::restore(e),
        g if datsuijan2::has(g) => datsuijan2::restore(e),
        g if remakes::has(g) => remakes::restore(e),
        g if aiwin::has(g) => aiwin::restore(e),
        _ => {}
    }
}

/// System calls. False when the title has no call of this number.
pub(crate) async fn system(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match e.p.family {
        Game::Yuno if no == 4 && e.p.game == Game::Nonomura => {
            if p.n(0) != 13 {
                return e.common_save(p);
            }
            e.set_save_script(&crate::save::file(p.n(1)), p.s(2));
            Ok(true)
        }
        Game::Yuno | Game::YunoEnglish | Game::Shangrlia | Game::Shangrlia2 => {
            classic::system(e, no, p).await
        }
        Game::Isaku => isaku::system(e, no, p).await,
        Game::Doukyuusei => doukyuusei::system(e, no, p).await,
        Game::Doukyuusei2 => doukyuusei2::system(e, no, p).await,
        Game::Kakyuusei => kakyuusei::system(e, no, p).await,
        g if modern::has(g) => modern::system(e, no, p).await,
        Game::RefrainBlue => refrain_blue::system(e, no, p).await,
        g if datsuijan2::has(g) => datsuijan2::system(e, no, p).await,
        g if remakes::has(g) => remakes::system(e, no, p).await,
        _ => Ok(false),
    }
}
/// Utility calls. The number is also the first value.
pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    if e.p.generic {
        return Ok(false);
    }
    match e.p.family {
        Game::Yuno | Game::YunoEnglish => classic::util(e, no, p).await,
        Game::Shangrlia | Game::Shangrlia2 => classic::util_shangrlia(e, no, p).await,
        Game::Isaku => isaku::util(e, no, p).await,
        Game::Doukyuusei => doukyuusei::util(e, no, p).await,
        Game::Doukyuusei2 => doukyuusei2::util(e, no, p).await,
        Game::Kakyuusei => kakyuusei::util(e, no, p).await,
        g if modern::has(g) => modern::util(e, no, p).await,
        Game::RefrainBlue => refrain_blue::util(e, no, p).await,
        g if datsuijan2::has(g) => datsuijan2::util(e, no, p).await,
        g if remakes::has(g) => remakes::util(e, no, p).await,
        g if aiwin::has(g) => aiwin::util(e, no, p).await,
        _ => Ok(false),
    }
}
/// Show a text of the script.
pub(crate) async fn draw(e: &mut Engine, text: &[u8], _wide: bool) -> R {
    match e.p.family {
        Game::YunoEnglish => classic::draw_english(e, text).await,
        Game::Shangrlia | Game::Shangrlia2 => classic::draw_simple(e, text).await,
        Game::Isaku => isaku::draw(e, text).await,
        Game::Doukyuusei => doukyuusei::draw(e, text).await,
        Game::AiShimai => modern::draw(e, text).await,
        g if remakes::has(g) => remakes::draw(e, text).await,
        g if aiwin::has(g) => aiwin::draw(e, text).await,
        _ => e.draw_text(text).await,
    }
}
/// Called once per host step.
pub(crate) async fn update(e: &mut Engine) -> R {
    match e.p.family {
        Game::Yuno | Game::YunoEnglish => classic::update(e),
        Game::Isaku => isaku::update(e).await?,
        Game::Doukyuusei2 => doukyuusei2::update(e),
        Game::Kakyuusei => kakyuusei::update(e),
        g if modern::has(g) => modern::update(e),
        g if remakes::has(g) => remakes::update(e),
        g if aiwin::has(g) => aiwin::update(e).await?,
        _ => {}
    }
    Ok(())
}
/// A choice begins or ends.
pub(crate) fn choice(e: &mut Engine, begins: bool) {
    if matches!(e.p.family, Game::Doukyuusei2 | Game::Kakyuusei) {
        doukyuusei2::choice(e, begins);
    }
}

/// Whether the title reads its text statements itself.
pub(crate) fn has_own_text(e: &Engine) -> bool {
    e.p.family == Game::RefrainBlue
}
pub(crate) async fn text(e: &mut Engine, byte: u8, wide: bool) -> R {
    refrain_blue::text(e, Some(byte), wide).await
}
pub(crate) use refrain_blue::{bare, line};

/// Whether the title lets the player choose in its own way.
pub(crate) fn has_own_choice(e: &Engine) -> bool {
    datsuijan2::has(e.p.family)
}
pub(crate) use datsuijan2::choose;
pub(crate) fn keep_procedures(e: &mut Engine) {
    if remakes::has(e.p.family) {
        remakes::keep_procedures(e)
    } else {
        datsuijan2::keep_procedures(e)
    }
}
pub(crate) fn bring_procedures(e: &mut Engine) {
    if remakes::has(e.p.family) {
        remakes::bring_procedures(e)
    } else {
        datsuijan2::bring_procedures(e)
    }
}

/// Whether animations change colours, and the change itself.
pub(crate) fn has_animation_colors(e: &Engine) -> bool {
    matches!(e.p.family, Game::Doukyuusei2 | Game::Shuusaku)
}
pub(crate) fn animation_colors(e: &mut Engine, place: usize) {
    if e.p.family == Game::Doukyuusei2 {
        let colors = doukyuusei2::file_colors(e, place);
        e.gfx.set_palette(&colors, 0);
    } else if e.p.family == Game::Shuusaku {
        aiwin::animation_colors(e, place);
    }
}
/// An animation has drawn over a part of a surface.
pub(crate) fn after_animation(e: &mut Engine, d: Drawn) {
    match e.p.family {
        Game::Doukyuusei => doukyuusei::after_animation(e, d),
        Game::Kakyuusei => kakyuusei::after_animation(e, d),
        _ => {}
    }
}
