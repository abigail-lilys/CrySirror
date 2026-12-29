//! Front and back surfaces with a shared script palette and optional RGB pixels.
//!
//! Scripts draw on the shown surface or on a hidden one and copy between
//! them. Fades and the vertical position only change the finished picture.

pub use crysirror_indexed::{Area, Palette, Sheet};
use crysirror_system35::io::Frame;
use crysirror_system35::text::Line;

pub const WIDTH: i32 = 640;
pub const HEIGHT: i32 = 480;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Front,
    Back,
}

pub struct Screen {
    pub front: Sheet,
    pub back: Sheet,
    /// Where pictures and text go, and where copies come from.
    pub target: Side,
    pub source: Side,
    /// The palette the script edits, and the one that is shown.
    pub palette: Palette,
    pub shown: Palette,
    /// Bank that sixteen colour pictures go to.
    pub bank: Option<u8>,
    pub height: i32,
    /// Shown width of the game's own, and the width it is stretched to.
    pub width: (i32, i32),
    pub scroll: i32,
    /// Weight of 255 of the colour that covers the picture.
    pub fade: u8,
    pub fade_white: bool,
    pub dirty: bool,
}

fn first_palette(version: u8) -> Palette {
    let mut p = [[0; 3]; 256];
    for (i, c) in p.iter_mut().enumerate().take(16) {
        // The usual order of bits: blue, red, green.
        let on = |bit: usize, v: u8| if i & bit != 0 { v } else { 0 };
        *c = if i < 8 {
            [on(2, 0xaa), on(4, 0xaa), on(1, 0xaa)]
        } else {
            [on(2, 0xff), on(4, 0xff), on(1, 0xff)]
        };
    }
    p[4] = [0; 3];
    p[7] = [0xdd; 3];
    p[8] = [0x77; 3];
    if version == 1 {
        for i in 0..15 {
            let on = |bit: usize| if i & bit != 0 { 0xff } else { 0 };
            p[16 + i] = [on(2), on(4), on(1)];
        }
    }
    for i in 1..15 {
        p[i * 16 + 15] = [0xff; 3];
    }
    // Seven ramps of eight steps.
    for i in 1..=7usize {
        for j in 0..=7usize {
            let v = (255 * j / 7) as u8;
            let on = |bit: usize| if i & bit != 0 { v } else { 0 };
            p[0xc0 + i * 8 + j] = [on(4), on(2), on(1)];
        }
    }
    p
}

impl Screen {
    pub fn new(version: u8) -> Self {
        let palette = first_palette(version);
        Self {
            front: Sheet::new(0, 0, WIDTH, HEIGHT),
            back: Sheet::new(0, 0, WIDTH, HEIGHT),
            target: Side::Front,
            source: Side::Front,
            palette,
            shown: palette,
            bank: None,
            height: 400,
            width: (WIDTH, WIDTH),
            scroll: 0,
            fade: 0,
            fade_white: false,
            dirty: true,
        }
    }
    pub fn side(&self, side: Side) -> &Sheet {
        match side {
            Side::Front => &self.front,
            Side::Back => &self.back,
        }
    }
    pub fn side_mut(&mut self, side: Side) -> &mut Sheet {
        self.dirty |= side == Side::Front;
        match side {
            Side::Front => &mut self.front,
            Side::Back => &mut self.back,
        }
    }
    pub fn to(&mut self) -> &mut Sheet {
        self.side_mut(self.target)
    }

    pub fn set_color(&mut self, index: u8, mut c: [u8; 3]) {
        if index < 16 {
            // The first bank has four bits for each part.
            c = c.map(|v| (v & 15) * 17);
        }
        self.palette[usize::from(index)] = c;
        self.shown[usize::from(index)] = c;
        self.dirty = true;
    }
    pub fn show_colors(&mut self, from: usize, count: usize) {
        let range = from..(from + count).min(256);
        self.shown[range.clone()].copy_from_slice(&self.palette[range]);
        self.dirty = true;
    }

    /// Copy between or within the surfaces, all but one index.
    pub fn copy(&mut self, from: Side, to: Side, area: Area, dx: i32, dy: i32, clear: Option<u8>) {
        self.dirty |= to == Side::Front;
        match (from, to) {
            (Side::Front, Side::Back) => self.back.draw_but(&self.front, area, dx, dy, clear),
            (Side::Back, Side::Front) => self.front.draw_but(&self.back, area, dx, dy, clear),
            _ => self.side_mut(to).copy_within(area, dx, dy, clear),
        }
    }
    /// The copy of the oldest titles. Places are counted in bytes of a plane.
    pub fn copy_bytes(&mut self, from: i32, to: i32, w: i32, h: i32, sides: (Side, Side)) {
        let area = Area::sized(from % 80 * 8, from / 80, w * 8, h);
        self.copy(sides.0, sides.1, area, to % 80 * 8, to / 80, None);
    }
    /// Fill the area of one colour around a point.
    pub fn paint(&mut self, x: i32, y: i32, color: u8) {
        let height = self.height;
        self.side_mut(Side::Front).paint(x, y, color, height);
    }
    /// Every other pixel white.
    pub fn mesh(&mut self, x: i32, y: i32, w: i32, h: i32) {
        // The original visits pairs of scanlines even for an odd height.
        let rows = h.saturating_add(1) & !1;
        self.side_mut(Side::Front)
            .checkerboard(Area::sized(x, y, w, rows), 255);
    }
    /// A window with its double frame.
    pub fn window(&mut self, a: Area, framed: bool, frame: u8, back: u8) {
        let s = self.side_mut(Side::Front);
        s.fill(a, back);
        if framed {
            s.outline(a.grow(-1), frame);
            s.outline(a.grow(-2), frame);
            s.outline(a.grow(-4), frame);
        }
    }
    pub fn restore(&mut self, cut: &Sheet) {
        self.side_mut(Side::Front)
            .draw(cut, cut.whole(), cut.x, cut.y);
    }

    /// Draw a line of glyphs. Edges take the palette colour that is closest.
    pub fn text(&mut self, line: &Line, x: i32, y: i32, color: u8) {
        let shown = self.shown;
        self.to()
            .coverage(&shown, color, (x, y), (line.w, line.h), &line.coverage);
    }
    /// Draw a character of sixteen rows of two bytes.
    pub fn bitmap(&mut self, side: Side, rows: &[u8; 32], x: i32, y: i32, size: i32, color: u8) {
        self.side_mut(side).bitmap16(rows, x, y, size, color);
    }

    /// The finished picture, when anything changed.
    pub fn frame(&mut self) -> Option<Frame> {
        if !std::mem::take(&mut self.dirty) {
            return None;
        }
        let (own, wide) = self.width;
        let rgba = self.front.rgba(
            &self.shown,
            (own, wide),
            self.height,
            self.scroll,
            if self.fade_white { 255 } else { 0 },
            self.fade,
        )?;
        Some(Frame {
            width: wide as u32,
            height: self.height as u32,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_clip_and_leave_out_one_index() {
        let mut s = Screen::new(3);
        s.front.fill(Area::new(0, 0, 9, 9), 5);
        s.front.set(1, 0, 7);
        s.copy(
            Side::Front,
            Side::Back,
            Area::new(0, 0, 3, 3),
            638,
            478,
            Some(7),
        );
        assert_eq!((s.back.get(638, 478), s.back.get(639, 478)), (5, 0));
        assert_eq!(s.back.get(639, 479), 5);
        // Eight pixels at row 1, column 1 of the byte grid.
        s.copy_bytes(0, 81, 1, 1, (Side::Front, Side::Front));
        assert_eq!((s.front.get(8, 1), s.front.get(9, 1)), (5, 7));
    }

    #[test]
    fn paint_stays_inside_its_colour() {
        let mut s = Screen::new(3);
        s.front.outline(Area::new(10, 10, 20, 20), 9);
        s.paint(15, 15, 4);
        assert_eq!((s.front.get(11, 11), s.front.get(19, 19)), (4, 4));
        assert_eq!((s.front.get(10, 10), s.front.get(21, 15)), (9, 0));
        s.paint(-1, 900, 4);
    }

    #[test]
    fn fades_and_the_position_only_change_the_picture() {
        let mut s = Screen::new(2);
        s.set_color(3, [15, 0, 1]);
        s.front.fill(Area::new(0, 1, 0, 1), 3);
        let at = |f: &Frame, y: usize| f.rgba[y * 640 * 4..][..3].to_vec();
        assert_eq!(at(&s.frame().unwrap(), 1), [255, 0, 17]);
        assert!(s.frame().is_none());
        (s.scroll, s.dirty) = (1, true);
        let f = s.frame().unwrap();
        assert_eq!(at(&f, 0), [255, 0, 17]);
        (s.scroll, s.fade, s.fade_white, s.dirty) = (0, 255, true, true);
        assert_eq!(at(&s.frame().unwrap(), 1), [255; 3]);
        assert_eq!(s.front.get(0, 1), 3);
    }

    #[test]
    fn the_first_palette() {
        let p = first_palette(1);
        assert_eq!(
            (p[1], p[2], p[6]),
            ([0, 0, 0xaa], [0xaa, 0, 0], [0xaa, 0xaa, 0])
        );
        assert_eq!((p[7], p[8], p[12]), ([0xdd; 3], [0x77; 3], [0, 255, 0]));
        assert_eq!((p[17], p[0x1f], p[0xff]), ([0, 0, 255], [255; 3], [255; 3]));
        assert_eq!(first_palette(3)[17], [0; 3]);
        assert_eq!(p[0xc0 + 8 + 7], [0, 0, 255]);
    }
}
