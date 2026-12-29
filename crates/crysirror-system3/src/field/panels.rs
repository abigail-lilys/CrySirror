//! Numbers, choices of icons, and the other screens of the two map titles.

use super::*;

const NOTHING_CHOSEN: i32 = 80;
const PAPER: u8 = 15;

/// The pointer that arrow keys move, as two planes: ink, and ink with its
/// edge.
type Pointer = [[u16; 16]; 2];

struct Credit {
    /// Blank line, narrow gap, or the column of a text.
    kind: u8,
    text: Vec<u8>,
}

/// What the screens keep, and what they take from the program file.
pub(super) struct Panels {
    /// Pointer and "push" do not change by chance.
    pub fixed: bool,
    digits: Vec<[u8; 16]>,
    small_digits: Vec<[u8; 8]>,
    pointers: Vec<Pointer>,
    pushes: Vec<[u8; 32]>,
    credits: Vec<Credit>,
    icons: [u8; 90],
    icon_pictures: [i32; 3],
    /// The entry chosen last on each kind of screen.
    chosen: [usize; 6],
}

fn rows<const N: usize>(program: &[u8], at: usize, count: usize) -> Vec<[u8; N]> {
    let all = program.get(at..at + count * N).unwrap_or(&[]);
    all.chunks_exact(N)
        .map(|c| std::array::from_fn(|i| c[i]))
        .collect()
}

/// Groups of lines in the credits, and how far each one moves up.
const CREDITS: [(usize, i32); 8] = [
    (15, 292),
    (13, 256),
    (15, 309),
    (13, 256),
    (15, 292),
    (13, 256),
    (14, 274),
    (1, 45),
];
/// Two titles, then the lines with their kind before them.
fn credits(program: &[u8]) -> Option<Vec<Credit>> {
    let mut rest = program.get(0x4896..0x4b95)?;
    let text = |rest: &mut &[u8]| {
        let end = rest.iter().position(|&b| b == 0)?;
        let text = rest[..end].to_vec();
        *rest = &rest[end + 1..];
        Some(text)
    };
    let mut out = Vec::new();
    for column in [21, 32] {
        out.push(Credit {
            kind: column,
            text: text(&mut rest)?,
        });
    }
    for _ in 0..CREDITS.iter().map(|g| g.0).sum() {
        let (&kind, more) = rest.split_first()?;
        rest = more;
        let text = if kind >= 2 {
            text(&mut rest)?
        } else {
            Vec::new()
        };
        out.push(Credit { kind, text });
    }
    rest.is_empty().then_some(out)
}

impl Panels {
    pub fn new(king: bool, program: &[u8]) -> Self {
        let [digits, pointers, count] = if king {
            [0x0c98, 0x2a92, 6]
        } else {
            [0x7f82, 0x30e3, 1]
        };
        let pointers = rows::<64>(program, pointers, count);
        let word = |c: &[u8; 64], i: usize| u16::from_le_bytes([c[i * 2], c[i * 2 + 1]]);
        Self {
            fixed: false,
            digits: rows(program, digits, 10),
            small_digits: if king {
                Vec::new()
            } else {
                rows(program, 0x7f32, 10)
            },
            pointers: pointers
                .iter()
                .map(|c| [0, 16].map(|n| std::array::from_fn(|i| word(c, n + i))))
                .collect(),
            pushes: if king {
                rows(program, 0x08aa, 4)
            } else {
                Vec::new()
            },
            credits: credits(program).filter(|_| king).unwrap_or_default(),
            icons: [0; 90],
            icon_pictures: [0; 3],
            chosen: [1; 6],
        }
    }
    /// The small picture that asks for a key.
    pub fn push(&self, which: usize) -> [u8; 32] {
        let which = if which < 4 { which } else { 0 };
        match self.pushes.get(which) {
            Some(p) if !self.fixed => *p,
            _ => [0; 32],
        }
    }
    fn draw_bits<const N: usize>(to: &mut Sheet, rows: &[u8; N], x: i32, y: i32, color: u8) {
        for (dy, bits) in (0..).zip(rows) {
            for dx in (0..8).filter(|dx| bits & 0x80 >> dx != 0) {
                to.set(x + dx, y + dy, color);
            }
        }
    }
    /// A number with blanks in front, on a field of paper.
    fn number(&self, to: &mut Sheet, value: u16, width: u32, x: i32, y: i32, color: u8, on: bool) {
        let value = if width == 3 { value.min(999) } else { value };
        if on {
            to.fill(Area::sized(x, y, width as i32 * 8, 16), PAPER);
        }
        let value = u32::from(value) % 10u32.pow(width);
        for i in 0..width {
            let unit = 10u32.pow(width - 1 - i);
            if (value >= unit || unit == 1)
                && let Some(rows) = self.digits.get((value / unit % 10) as usize)
            {
                Self::draw_bits(to, rows, x + i as i32 * 8, y, color);
            }
        }
    }
    fn draw_pointer(&self, to: &mut Sheet, which: usize, (x, y): (i32, i32)) {
        let Some([ink, whole]) = self.pointers.get(which) else {
            return;
        };
        for (dy, (ink, whole)) in (0..).zip(ink.iter().zip(whole)) {
            for dx in (0..16).filter(|dx| whole & 0x8000 >> dx != 0) {
                let color = if ink & 0x8000 >> dx != 0 { 15 } else { 0 };
                to.set(x + dx, y + dy, color);
            }
        }
    }
}

// Variables that the program of Gakuen King shows.
const LEVEL: usize = 57;
const LOYALTY: usize = 58;
const TROOPS: usize = 59;
const TROOPS_FULL: usize = 60;
const TROOPS_MOST: usize = 61;
const TROOPS_FREE: usize = 62;
const ATTACK: usize = 63;
const DEFENSE: usize = 64;
const SPECIAL: usize = 65;
const MONEY: usize = 71;
const ENEMY: usize = 72;
const ENEMY_FULL: usize = 73;
const DRAW: usize = 76;

/// Buttons that move soldiers, in steps.
const BUTTONS: [(i32, i32, i32); 6] = [
    (24, 212, 100),
    (56, 212, 10),
    (88, 212, 1),
    (24, 264, -100),
    (56, 264, -10),
    (88, 264, -1),
];

/// One entry of a screen of icons.
struct Icon {
    area: Area,
    id: i32,
    enabled: bool,
}

/// The next entry in a direction. Screen one is a list, three has a grid of
/// seven columns with a strip of six at its right, four has two columns, and
/// seven is a plain grid of seven.
fn neighbor(kind: i32, at: usize, key: u16) -> usize {
    let inside = |yes: bool, to: usize| if yes { to } else { at };
    let grid = |first: usize, columns: usize| {
        let (row, column) = ((at - first) / columns, (at - first) % columns);
        match key {
            key::UP => inside(row > 0, at.wrapping_sub(columns)),
            key::DOWN => inside(row < 8, at + columns),
            key::LEFT => inside(column > 0, at - 1),
            _ => inside(column + 1 < columns, at + 1),
        }
    };
    match (kind, key) {
        (1, key::UP | key::LEFT) => inside(at > 1, at - 1),
        (1, _) => inside(at < 9, at + 1),
        (3, _) if at <= 6 => match key {
            key::UP => inside(at > 1, at - 1),
            key::DOWN => inside(at < 6, at + 1),
            key::LEFT => [13, 27, 34, 48, 55, 69][at - 1],
            _ => at,
        },
        (3, key::RIGHT) if at % 7 == 6 => [1, 1, 2, 3, 3, 4, 5, 5, 6][(at - 7) / 7],
        (3, _) => grid(7, 7),
        (4, _) => grid(1, 2),
        _ => grid(1, 7),
    }
}

impl Field {
    // Numbers.

    pub(super) async fn status(&mut self, e: &mut Engine, what: i32) {
        const NISE: [(usize, i32, i32); 9] = [
            (69, 432, 242),
            (59, 480, 242),
            (70, 432, 260),
            (63, 480, 260),
            (66, 528, 278),
            (67, 576, 278),
            (58, 568, 242),
            (93, 432, 278),
            (92, 480, 278),
        ];
        const KING: [(usize, u32, i32, i32); 5] = [
            (LEVEL, 3, 432, 248),
            (TROOPS, 3, 544, 248),
            (TROOPS_FULL, 3, 584, 248),
            (MONEY, 5, 464, 272),
            (SPECIAL, 2, 594, 272),
        ];
        const PERSON: [(usize, u32, i32, i32); 13] = [
            (LEVEL, 3, 72, 120),
            (LOYALTY, 3, 88, 168),
            (TROOPS, 3, 256, 96),
            (TROOPS_FULL, 3, 296, 96),
            (TROOPS_MOST, 3, 304, 128),
            (ATTACK, 3, 304, 152),
            (DEFENSE, 3, 304, 176),
            (SPECIAL, 2, 312, 200),
            (67, 2, 88, 200),
            (68, 2, 88, 224),
            (69, 2, 88, 248),
            (70, 2, 88, 272),
            (0, 0, 0, 0),
        ];
        match (self.king, what) {
            (false, 3) => {
                for side in [Side::Back, Side::Front] {
                    let to = e.scr.side_mut(side);
                    for (var, x, y) in NISE {
                        self.panels.number(to, e.var[var], 5, x, y, 0, true);
                    }
                }
            }
            (false, 4) => self.person(e, e.scr.target).await,
            (false, _) => {}
            (true, 0) => self.numbers(e, &KING),
            (true, 1) => {
                // A loyalty of 1000 is not told.
                let shown = |f: &&(usize, u32, i32, i32)| f.0 != LOYALTY || e.var[LOYALTY] != 1000;
                let fields: Vec<_> = PERSON[..12].iter().filter(shown).copied().collect();
                self.numbers(e, &fields);
            }
            _ => {
                let from = Area::sized(104, 304, 88, 88);
                e.scr
                    .copy(Side::Back, Side::Front, from, ARROWS.sx, ARROWS.sy, None);
            }
        }
    }
    fn numbers(&self, e: &mut Engine, fields: &[(usize, u32, i32, i32)]) {
        let to = e.scr.side_mut(Side::Front);
        for &(var, width, x, y) in fields {
            self.panels.number(to, e.var[var], width, x, y, 0, true);
        }
    }
    /// All about the hero of Nise Naguri.
    async fn person(&mut self, e: &mut Engine, side: Side) {
        const FIELDS: [(usize, i32, i32); 13] = [
            (69, 168, 80),
            (59, 216, 80),
            (70, 168, 112),
            (63, 216, 112),
            (66, 168, 144),
            (67, 216, 144),
            (58, 112, 48),
            (96, 216, 176),
            (97, 216, 208),
            (60, 320, 96),
            (61, 320, 128),
            (62, 320, 160),
            (68, 304, 192),
        ];
        let to = e.scr.side_mut(side);
        for (var, x, y) in FIELDS {
            self.panels.number(to, e.var[var], 5, x, y, 0, false);
        }
        let target = std::mem::replace(&mut e.scr.target, side);
        let mut texts = std::array::from_fn::<_, 5, _>(|i| e.decode(&e.strings[i]));
        let [name, worn @ ..] = &mut texts;
        let x = 192 - name.chars().count() as i32 * 8;
        e.draw_line(x, 24, name, 16, 0).await;
        for (text, y) in worn.iter().zip([56, 112, 168, 224]) {
            let count = text.chars().count() as i32;
            let mut x = 24 + (((80 - count * 10) / 2) & !1);
            for c in text.chars() {
                e.draw_line(x, y, &c.to_string(), 16, 0).await;
                x += 10;
            }
        }
        e.draw_line(208, 48, "　格闘家　　", 16, 0).await;
        e.scr.target = target;
    }

    // Icons.

    pub(super) async fn icons(&mut self, e: &mut Engine, what: i32, a: i32, b: i32) -> R {
        let p = &mut self.panels;
        match (what, self.king) {
            (1, true) if b == 255 => p.icons.fill(a as u8),
            (1, true) if (1..=63).contains(&b) => p.icons[b as usize] = a as u8,
            (1, false) if b == 255 => {
                p.icons.fill(0);
                p.icons[..11].fill(1);
            }
            (1, false) if b != 10 && (0..89).contains(&b) => {
                let state = &mut p.icons[b as usize];
                if a >> 8 != 0 {
                    *state |= 0x80;
                } else {
                    *state = a as u8;
                }
            }
            (2, true) => {
                let answer = self.choose_card(e, a, b).await;
                e.set_rnd(answer);
            }
            (2, false) => {
                let answer = self.choose_icon(e, a, b).await?;
                e.set_rnd(answer);
                // A mark of kind three holds for one choice.
                let marks = &mut self.panels.icons[..52];
                marks.iter_mut().filter(|s| **s == 3).for_each(|s| *s = 1);
            }
            (3, false) if (1..=3).contains(&a) => p.icon_pictures[a as usize - 1] = b,
            _ => {}
        }
        Ok(())
    }
    /// The screens of Gakuen King: a grid of small cards or of wide ones.
    async fn choose_card(&mut self, e: &mut Engine, kind: i32, picture: i32) -> i32 {
        let wide = kind == 2;
        let (kind, columns, w, h) = if wide {
            (4, 2, 112, 32)
        } else {
            (7, 7, 32, 33)
        };
        e.picture_behind(picture);
        let icons: Vec<Icon> = (0..columns * 9)
            .map(|i| Icon {
                area: Area::sized(
                    376 + i % columns * w,
                    if wide { 8 } else { 7 } + i / columns * 32,
                    w,
                    h,
                ),
                id: i + 1,
                enabled: true,
            })
            .collect();
        let back = e.scr.side_mut(Side::Back);
        for i in &icons {
            match self.panels.icons[i.id as usize] {
                0 => back.fill(i.area, 0),
                2 => (0..3).for_each(|n| back.outline(i.area.grow(-n), 15)),
                _ => {}
            }
        }
        let window = Area::new(368, 0, 631, 303);
        e.scr.copy(Side::Back, Side::Front, window, 368, 0, None);
        let which = e.random(100) as usize;
        let which = match which {
            _ if self.panels.fixed => 5,
            1..=4 => which,
            _ => 1,
        };
        let middle = (w / 2, if wide { 14 } else { 16 });
        self.choose(e, kind, &icons, which, middle).await
    }
    /// The screens of Nise Naguri: what to do, things to carry, and moves.
    async fn choose_icon(&mut self, e: &mut Engine, kind: i32, picture: i32) -> R<i32> {
        let (places, window): (Vec<(Area, i32)>, _) = match kind {
            1 => {
                let left = (0..4).map(|i| (Area::sized(32, 24 + i * 56, 48, 32), i + 1));
                let below = (0..5).map(|i| (Area::sized(40 + i * 64, 248, 48, 40), i + 5));
                (left.chain(below).collect(), VIEW)
            }
            3 => {
                let strip = (0..6).map(|i| (Area::sized(600, 8 + i * 48, 24, 48), i + 1));
                let cell = |i| Area::sized(376 + i % 7 * 32, 8 + i / 7 * 32, 32, 32);
                let grid = (0..63).map(|i| (cell(i), i + 11));
                (strip.chain(grid).collect(), Area::sized(368, 8, 264, 288))
            }
            4 => {
                let cell = |i| Area::sized(376 + i % 2 * 112, 8 + i / 2 * 32, 112, 32);
                let all = (0..18).map(|i| (cell(i), i + 11));
                (all.collect(), Area::sized(376, 8, 248, 288))
            }
            _ => {
                e.missing(&format!("I 2 of kind {kind}"));
                return Ok(NOTHING_CHOSEN);
            }
        };
        // Up to three pictures make the screen, each with its own part.
        let [first, second, third] = self.panels.icon_pictures;
        let all = Area::new(0, 0, 639, 399);
        let own = match kind {
            _ if first != 0 => all,
            1 => Area::sized(0, 304, 624, 95),
            3 => Area::sized(0, 0, 216, 96),
            _ => Area::sized(0, 0, 0, 0),
        };
        let mut parts = vec![(if first != 0 { first } else { picture }, own)];
        if kind != 1 {
            parts.push((third, window));
        } else {
            parts.push((second, window));
        }
        for (page, part) in parts {
            if let Some(s) = self.sheet(e, page)? {
                let from = Area::new(part.sx - s.x, part.sy - s.y, part.ex - s.x, part.ey - s.y);
                // A picture that begins inside the part keeps its place.
                let (x, y) = (part.sx.max(s.x), part.sy.max(s.y));
                let from = Area::new(from.sx.max(0), from.sy.max(0), from.ex, from.ey);
                e.scr.side_mut(Side::Back).draw(&s, from, x, y);
            }
        }
        let mut icons = Vec::new();
        for (area, id) in places {
            let state = self.panels.icons[id as usize];
            let marked = state & 0x80 != 0;
            let back = e.scr.side_mut(Side::Back);
            if state == 0 && kind != 1 {
                back.fill(area, 0);
            } else if marked || (2..=10).contains(&state) {
                let (low, high) = if kind == 4 { (5, 6) } else { (3, 15) };
                for n in 0..3 {
                    let area = Area::new(area.sx, area.sy, area.ex - n, area.ey - n);
                    back.outline(area, low);
                }
                for n in 0..3 {
                    let area = Area::new(area.sx + n, area.sy + n, area.ex - 2, area.ey - 2);
                    back.outline(area, high);
                }
            }
            // Ten and more says how many there are.
            let count = i32::from(state & 0x7f) - 10;
            if count >= 1 || marked && count == 0 {
                let text = count.to_string();
                let x = area.ex - text.len() as i32 * 8;
                for (i, c) in (0..).zip(text.bytes()) {
                    if let Some(rows) = self.panels.small_digits.get(usize::from(c - b'0')) {
                        Panels::draw_bits(back, rows, x + i * 8, area.ey - 7, 0);
                    }
                }
            }
            icons.push(Icon {
                area,
                id,
                enabled: state != 0,
            });
        }
        let (x, y) = (window.sx, window.sy);
        e.scr.copy(Side::Back, Side::Front, window, x, y, None);
        if kind == 1 {
            self.person(e, Side::Front).await;
        }
        let first = icons[0].area;
        let middle = ((first.ex - first.sx) / 2, (first.ey - first.sy) / 2);
        Ok(self.choose(e, kind, &icons, 0, middle).await)
    }

    /// Choose an entry with the pointer or the arrow keys. The keys show the
    /// game's own pointer on the entry.
    async fn choose(
        &mut self,
        e: &mut Engine,
        kind: i32,
        icons: &[Icon],
        which: usize,
        middle: (i32, i32),
    ) -> i32 {
        let slot = (kind as usize - 1).min(5);
        let mut at = self.panels.chosen[slot].clamp(1, icons.len());
        let place = |at: usize| {
            let a = icons[at - 1].area;
            (a.sx + middle.0, a.sy + middle.1)
        };
        let show = |f: &Self, e: &mut Engine, at: usize| {
            let (x, y) = place(at);
            e.move_pointer(x, y);
            hide_pointer(e, true);
            let to = e.scr.side_mut(Side::Front);
            f.panels.draw_pointer(to, which, (x, y));
        };
        show(self, e, at);
        let mut shown = Some(at);
        let mut selected = icons[at - 1].enabled.then_some(at);
        let mut seen = e.pointer();
        let clear = |e: &mut Engine, shown: &mut Option<usize>| {
            if let Some(at) = shown.take() {
                hide_pointer(e, false);
                let (x, y) = place(at);
                let area = Area::sized(x, y, 16, 16);
                e.scr.copy(Side::Back, Side::Front, area, x, y, None);
            }
        };
        let answer = loop {
            let (x, y) = e.pointer();
            if (x, y) != seen {
                seen = (x, y);
                if let Some(old) = shown {
                    let (px, py) = place(old);
                    if (x - px).abs() > 1 || (y - py).abs() > 1 {
                        clear(e, &mut shown);
                    }
                }
                let under = icons.iter().position(|i| i.area.has(x, y));
                at = under.map_or(at, |i| i + 1);
                selected = under.filter(|&i| icons[i].enabled).map(|i| i + 1);
            }
            let k = e.key();
            if k & ARROW_KEYS != 0 {
                clear(e, &mut shown);
                for (way, _, _) in STEPS {
                    if k & way != 0 {
                        at = neighbor(kind, at, way).min(icons.len());
                    }
                }
                selected = icons[at - 1].enabled.then_some(at);
                show(self, e, at);
                (shown, seen) = (Some(at), e.pointer());
                e.release(ARROW_KEYS).await;
                continue;
            }
            let leaves = key::CANCEL | if self.king { key::TAB } else { 0 };
            if k & leaves != 0 {
                // The first screen has an entry for leaving.
                break if kind == 1 { 9 } else { NOTHING_CHOSEN };
            }
            if k & key::ENTER != 0
                && let Some(i) = selected
            {
                break icons[i - 1].id;
            }
            e.frame().await;
        };
        self.panels.chosen[slot] = at;
        clear(e, &mut shown);
        e.release(0xff).await;
        answer
    }

    // Soldiers.

    /// Give soldiers to somebody, or take them back.
    pub(super) async fn troops(&mut self, e: &mut Engine) {
        self.status(e, 1).await;
        e.picture_behind(230);
        let panel = Area::new(16, 192, 367, 294);
        e.scr.copy(Side::Front, Side::Back, panel, 0, 48, None);
        e.show_picture(208, -1);
        e.var[TROOPS_FULL] = e.var[TROOPS];
        self.show_troops(e);
        e.move_pointer(99, 223);
        let button = |e: &mut Engine, i: usize, sx: i32| {
            let (x, y, step) = BUTTONS[i];
            let from = Area::sized(sx, if step < 0 { 24 } else { 4 }, 24, 20);
            e.scr.copy(Side::Back, Side::Front, from, x, y, None);
        };
        const PLAIN: i32 = 480;
        const UNDER: i32 = 504;
        const PRESSED: i32 = 528;
        let mut over: Option<usize> = None;
        loop {
            let (x, y) = e.pointer();
            let now = BUTTONS
                .iter()
                .position(|b| Area::sized(b.0, b.1 + 1, 24, 18).has(x, y));
            if now != over {
                if let Some(i) = over {
                    button(e, i, PLAIN);
                }
                if let Some(i) = now {
                    button(e, i, UNDER);
                }
                over = now;
            }
            let k = e.key();
            if k & key::CANCEL != 0 {
                e.release(key::CANCEL).await;
                break;
            }
            if k & key::ENTER != 0
                && let Some(i) = over
            {
                button(e, i, PRESSED);
                Self::move_troops(e, BUTTONS[i].2);
                self.show_troops(e);
                e.sleep(Engine::ticks(10)).await;
                button(e, i, UNDER);
                e.release(key::ENTER).await;
            } else if k & ARROW_KEYS != 0 {
                let sum = |step: fn(&(u16, i32, i32)) -> i32| {
                    STEPS.iter().filter(|s| k & s.0 != 0).map(step).sum::<i32>()
                };
                let (dx, dy) = (sum(|s| s.1), sum(|s| s.2));
                e.move_pointer((x + dx * 32).clamp(35, 99), (y + dy * 48).clamp(223, 271));
                e.release(ARROW_KEYS).await;
            }
            e.frame().await;
        }
        let kept = Area::sized(0, 48, 352, 103);
        e.scr.copy(Side::Back, Side::Front, kept, 16, 192, None);
    }
    fn show_troops(&self, e: &mut Engine) {
        self.numbers(e, &[(TROOPS, 3, 256, 96), (TROOPS_FULL, 3, 296, 96)]);
        let mut left = i32::from(e.var[TROOPS_FREE]);
        for i in (0..5).rev() {
            let digit = Area::sized(left % 10 * 48, 0, 48, 48);
            left /= 10;
            e.scr
                .copy(Side::Back, Side::Front, digit, 120 + i * 48, 232, None);
        }
    }
    fn move_troops(e: &mut Engine, step: i32) {
        let [full, free, most] =
            [TROOPS_FULL, TROOPS_FREE, TROOPS_MOST].map(|v| i32::from(e.var[v]));
        let room = (most - full).max(0);
        let mut n = step.min(free).min(room).max(-full);
        if full + n == 0 {
            // One has to stay.
            n += 1;
        }
        (e.var[TROOPS_FULL], e.var[TROOPS_FREE]) = ((full + n) as u16, (free - n) as u16);
        e.var[TROOPS] = e.var[TROOPS_FULL];
    }

    // Battles and endings.

    /// Two pictures of each side are put together behind the screen: 0 a
    /// picture, 2 one small part, 7 and 8 the two frames of a side. The others
    /// show a frame.
    pub(super) fn battle(&mut self, e: &mut Engine, what: i32) {
        self.key_mode = 0;
        const W: i32 = 160;
        if what >= 3 {
            self.numbers(
                e,
                &[
                    (LEVEL, 3, 80, 144),
                    (TROOPS, 3, 24, 184),
                    (ATTACK, 3, 96, 208),
                    (DEFENSE, 3, 96, 232),
                    (SPECIAL, 2, 64, 272),
                    (ENEMY, 3, 520, 184),
                    (74, 3, 592, 208),
                    (75, 3, 592, 232),
                ],
            );
            let to = e.scr.side_mut(Side::Front);
            for (full, now, x) in [(TROOPS_FULL, TROOPS, 80), (ENEMY_FULL, ENEMY, 576)] {
                let lost = e.var[full].wrapping_sub(e.var[now]);
                self.panels.number(to, lost, 3, x, 184, 5, true);
            }
        }
        let [column, y, no] = [0, 1, 2].map(|i| i32::from(e.var[DRAW + i]));
        let behind = (Side::Back, Side::Back);
        match what {
            0 => {
                e.place = Some((column * 8, y));
                e.picture_behind(no);
            }
            1 => {
                let area = Area::sized(0, 0, 4 * W, 240);
                e.scr.side_mut(Side::Back).fill(area, 1);
            }
            2 => {
                let from = if no < 40 { (no, 240) } else { (no - 40, 256) };
                let part = Area::sized(from.0 * 16, from.1, 16, 16);
                e.scr.copy(behind.0, behind.1, part, column * 8, y, CLEAR);
            }
            3..=6 => {
                let from = Area::sized((what - 3) * W, 0, W, 240);
                let x = if what < 5 { 152 } else { 328 };
                e.scr.copy(Side::Back, Side::Front, from, x, 32, None);
            }
            7 | 8 => {
                let x = (what - 7) * 2 * W;
                for half in 0..2 {
                    let from = Area::sized(x + half * W, 280, W, 120);
                    for frame in 0..2 {
                        let to = (x + frame * W, half * 120);
                        e.scr.copy(behind.0, behind.1, from, to.0, to.1, None);
                    }
                }
            }
            _ => {}
        }
    }
    /// Show a picture point by point, in the order of a table.
    pub(super) async fn dissolve(&mut self, e: &mut Engine, picture: i32) {
        const POINTS: usize = 6606;
        e.picture_behind(picture);
        let table = e.files.page(&e.pictures, 197);
        let Some(points) = table.as_deref().and_then(|t| t.get(16..16 + POINTS * 2)) else {
            return e.note("the table of points is missing".into());
        };
        for (i, b) in points.chunks_exact(2).enumerate() {
            let at = i32::from(u16::from_le_bytes([b[0], b[1]]));
            let (x, y) = (124 + at % 402, 254 + at / 402);
            let v = e.scr.back.get(x, y);
            e.scr.side_mut(Side::Front).set(x, y, v);
            if i & 0x2f == 0x2f {
                e.sleep(Engine::ticks(1)).await;
            }
        }
    }
    pub(super) async fn credits(&mut self, e: &mut Engine) {
        const TOP: i32 = 72;
        let Some((titles, mut lines)) = self.panels.credits.split_at_checked(2) else {
            return;
        };
        let target = std::mem::replace(&mut e.scr.target, Side::Back);
        let half = e.text.half_width;
        Self::clear_credits(e);
        for (line, (y, narrow)) in titles.iter().zip([(TOP, false), (TOP + 36, true)]) {
            e.text.half_width = narrow;
            let text = e.decode(&line.text);
            e.draw_line(i32::from(line.kind) * 8, y, &text, 16, 15)
                .await;
        }
        Self::roll_credits(e, 127).await;
        e.text.half_width = false;
        for (count, steps) in CREDITS {
            let (group, rest) = lines.split_at(count);
            lines = rest;
            Self::clear_credits(e);
            let mut y = TOP;
            for line in group {
                if line.kind == 1 {
                    y += 2;
                    continue;
                }
                if line.kind >= 2 {
                    let text = e.decode(&line.text);
                    e.draw_line(i32::from(line.kind) * 8, y, &text, 16, 15)
                        .await;
                }
                y += 18;
            }
            Self::roll_credits(e, steps).await;
        }
        (e.text.half_width, e.scr.target) = (half, target);
    }
    fn clear_credits(e: &mut Engine) {
        let area = Area::new(160, 0, 471, 399);
        e.scr.side_mut(Side::Back).fill(area, 0);
    }
    async fn roll_credits(e: &mut Engine, steps: i32) {
        for step in 0..steps {
            let from = Area::sized(160, step, 312, 74);
            e.scr.copy(Side::Back, Side::Front, from, 160, 314, None);
            // Lines that make the edges look round.
            for y in [315, 317, 384, 386] {
                let line = Area::new(160, y, 471, y);
                e.scr.side_mut(Side::Front).fill(line, 0);
            }
            let ticks = if e.key() != 0 { 1 } else { 4 };
            e.sleep(Engine::ticks(ticks)).await;
        }
    }
}
