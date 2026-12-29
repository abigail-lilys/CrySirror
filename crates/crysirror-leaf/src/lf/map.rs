// SPDX-License-Identifier: MPL-2.0
//! The map where the reader picks whom to meet: five fields next to each other, in which
//! people stand at their places. Where that is stands in the game's own program; without
//! it people are cards in rows.

use super::{
    WIDTH,
    days::Date,
    engine::Meeting,
    stage::{WHOLE, picture},
    tables::{FIELDS, Place},
};
use crate::scene::{Asset, Layer, Paint, Sizes};

/// The first field; it shows even with no one there.
const FIRST: i32 = 1;
/// A field on the screen.
const FIELD: [f32; 2] = [80.0, 76.0];
/// Milliseconds from one field to the next.
const TURN: u64 = 267;
/// The label of a place, next to the person.
const LABEL: [f32; 4] = [20.0, -118.0, 130.0, 118.0];
const ARROW: [f32; 2] = [56.0, 122.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub field: i32,
    /// The field before, whether the next one comes from the right, and since when.
    turning: Option<(i32, bool, u64)>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            field: FIRST,
            turning: None,
        }
    }
}

/// Where someone stands: the field and the place on the screen. Some share a spot, and
/// make room for each other.
pub fn spots(places: &[Place], meetings: &[Meeting]) -> Vec<(i32, [f32; 2])> {
    let mut taken: Vec<Place> = Vec::new();
    let spot = |meeting: &Meeting| {
        let place = usize::try_from(meeting.place).ok();
        let place = place.and_then(|place| places.get(place));
        let place = place.copied().unwrap_or(Place {
            field: FIRST,
            at: [400, 300],
        });
        let before = taken.iter().filter(|other| **other == place).count();
        taken.push(place);
        let [x, y] = place.at.map(|value| value as f32);
        let at = match before {
            0 => [x, y],
            1 => [x - 200.0, y],
            2 => [x + 200.0, y],
            _ => [x - 100.0, y + 160.0],
        };
        (place.field, at)
    };
    meetings.iter().map(spot).collect()
}

/// What to point at for someone at a spot.
pub fn label([x, y]: [f32; 2]) -> [f32; 4] {
    let [left, top, w, h] = LABEL;
    [x + left, y + top, w, h]
}

/// The arrow at the left or the right side.
pub fn arrow(right: bool) -> [f32; 4] {
    let x = if right {
        WIDTH - FIELD[0]
    } else {
        FIELD[0] - ARROW[0]
    };
    [x, 239.0, ARROW[0], ARROW[1]]
}

/// The part of the arrows' image; pointed at, it is further to the right.
pub fn arrow_part(right: bool, pointed: bool) -> [f32; 2] {
    let column = f32::from(u8::from(right)) + 2.0 * f32::from(u8::from(pointed));
    [column * ARROW[0], 0.0]
}

/// The image of a field. Two of them have cherry trees.
fn field_image(field: i32, date: Date) -> String {
    let look = match (field, date.month, date.day) {
        (1 | 4, 3, ..=15) => 4,
        (1 | 4, 3, 16..=28) | (1 | 4, 4, 16..=27) => 2,
        (1 | 4, 3, _) | (1 | 4, 4, ..=15) => 0,
        (1 | 4, ..) => 3,
        _ => 0,
    };
    format!("map1{field}{look}.tga")
}

impl View {
    /// Turns to another field with someone on it: to the left the one with the next
    /// number, which comes from the right.
    pub fn turn(&mut self, left: bool, spots: &[(i32, [f32; 2])], now: u64) {
        let step = if left { 1 } else { FIELDS - 1 };
        let old = self.field;
        for _ in 0..FIELDS {
            self.field = (self.field + step) % FIELDS;
            if self.field == FIRST || spots.iter().any(|(field, _)| *field == self.field) {
                break;
            }
        }
        if self.field != old {
            self.turning = Some((old, left, now));
        }
    }

    /// How far the field on its way is, or nothing when it is there.
    fn way(&self, now: u64) -> Option<(i32, bool, f32)> {
        let (old, right, start) = self.turning?;
        let t = now.saturating_sub(start) as f32 / TURN as f32;
        (t < 1.0).then_some((old, right, t))
    }

    pub fn turns(&self, now: u64) -> bool {
        self.way(now).is_some()
    }

    pub fn wanted(&self, date: Date, out: &mut Vec<Asset>) {
        let old = self.turning.map(|(old, ..)| old);
        let fields = [Some(self.field), old].into_iter().flatten();
        out.extend(fields.map(|field| picture("grp", field_image(field, date))));
        out.extend(["map000.tga", "map010.tga"].map(|name| picture("grp", name.into())));
    }

    /// The fields; people come on top.
    pub fn layers(&self, date: Date, now: u64, sizes: Sizes) -> Vec<Layer> {
        let show = |name: String, x: f32, y: f32| {
            let asset = picture("grp", name);
            let [width, height] = sizes(&asset)?;
            let part = [0.0, 0.0, width, height];
            Some(Layer::new(
                [x, y, width, height],
                Paint::Image { asset, part },
            ))
        };
        let mut out = vec![Layer::fill(WHOLE, [16, 22, 34], 1.0)];
        out.extend(show("map000.tga".to_owned(), 0.0, 0.0));
        let field = |field: i32, x: f32| show(field_image(field, date), FIELD[0] + x, FIELD[1]);
        let Some((old, right, t)) = self.way(now) else {
            out.extend(field(self.field, 0.0));
            return out;
        };
        let side = if right { WIDTH } else { -WIDTH };
        let left = (1.0 - t) * (1.0 - t);
        out.extend(field(old, side * (left - 1.0)));
        out.extend(field(self.field, side * left));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_turn_to_where_someone_is() {
        let spots = [(0, [100.0; 2]), (3, [200.0; 2])];
        let mut view = View::default();
        view.turn(true, &spots, 0);
        assert_eq!(
            (view.field, view.turns(100), view.turns(300)),
            (3, true, false)
        );
        view.turn(true, &spots, 0);
        assert_eq!(view.field, 0);
        view.turn(true, &spots, 0);
        assert_eq!(view.field, 1);
        view.turn(false, &spots, 0);
        assert_eq!(view.field, 0);
        view.turn(false, &[], 0);
        assert_eq!(view.field, 1);
    }

    #[test]
    fn trees_on_the_map_follow_the_days() {
        let look = |month, day| field_image(4, Date { month, day });
        assert_eq!(look(3, 15), "map144.tga");
        assert_eq!(look(3, 29), "map140.tga");
        assert_eq!(look(4, 20), "map142.tga");
        assert_eq!(look(5, 1), "map143.tga");
        assert_eq!(field_image(2, Date { month: 5, day: 1 }), "map120.tga");
    }
}
