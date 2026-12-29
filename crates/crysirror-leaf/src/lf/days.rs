// SPDX-License-Identifier: MPL-2.0
//! The days that lead from script to script. Each has scripts for parts of the day, and
//! in one part of a school day the reader picks a place on the map.

use serde::{Deserialize, Serialize};

/// Flags of the story that the days use.
pub const MONTH: usize = 0;
pub const DAY: usize = 1;
/// The part of the day.
pub const PART: usize = 2;
/// The next part, if a script wants another than the following one.
pub const NEXT: usize = 3;
/// Scripts set it when their part of the day is over.
pub const OVER: usize = 4;
pub const USUAL_NAME: usize = 5;
/// No calendar before the next day.
pub const QUIET: usize = 6;
pub const CLOCK: usize = 7;

pub const FIRST: Date = Date { month: 3, day: 1 };
/// Parts of a day, by the ends of their scripts' names.
const PARTS: [&str; 7] = [
    "MORNING",
    "INTERVAL",
    "LUNCH_BREAK",
    "SCHOOL_HOURS",
    "AFTER_SCHOOL",
    "",
    "NIGHT",
];
pub const MAP: i32 = 5;
pub const NIGHT: i32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Date {
    pub month: i32,
    pub day: i32,
}

/// What a day is, for the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Special {
    /// By the row of its name on the calendar's sheet, and whether it is a holiday.
    Named(i32, bool),
    None,
}

impl Date {
    /// Days since the first of March, of a year in which that is a Monday.
    fn count(self) -> i32 {
        let before = match self.month {
            ..=3 => 0,
            4 => 31,
            _ => 61,
        };
        before + self.day - 1
    }

    /// 0 is Sunday.
    pub fn weekday(self) -> i32 {
        (self.count() + 1).rem_euclid(7)
    }

    fn within(self, first: (i32, i32), last: (i32, i32)) -> bool {
        (first..=last).contains(&(self.month, self.day))
    }

    pub fn special(self) -> Special {
        let one = |month, day| self.within((month, day), (month, day));
        match () {
            () if one(3, 12) => Special::Named(0, false),
            () if one(3, 20) => Special::Named(1, true),
            () if one(3, 24) => Special::Named(2, false),
            () if self.within((3, 25), (4, 7)) => Special::Named(3, false),
            () if one(4, 8) => Special::Named(4, false),
            () if one(4, 29) => Special::Named(5, true),
            () if one(5, 3) => Special::Named(6, true),
            () if one(5, 4) => Special::Named(7, true),
            () if one(5, 5) => Special::Named(8, true),
            () => Special::None,
        }
    }

    /// Whether there is no school: on Sundays, holidays and in spring.
    pub fn free(self) -> bool {
        let holiday = matches!(
            self.special(),
            Special::Named(_, true) | Special::Named(3, _)
        );
        self.weekday() == 0 || holiday
    }

    pub fn next(self) -> Self {
        let days = if self.month == 4 { 30 } else { 31 };
        match self.day < days {
            true => Self {
                day: self.day + 1,
                ..self
            },
            false => Self {
                month: self.month + 1,
                day: 1,
            },
        }
    }

    /// Which of four looks cherry trees have: in blossom, losing it, in bud, or green.
    /// Nothing in early March, when they are bare.
    pub fn blossom(self) -> Option<i32> {
        if self.month < 3 || self.within((3, 1), (3, 15)) {
            None
        } else if self.within((3, 16), (3, 28)) {
            Some(2)
        } else if self.within((3, 29), (4, 15)) {
            Some(0)
        } else if self.within((4, 16), (4, 27)) {
            Some(1)
        } else {
            Some(3)
        }
    }

    /// The script of a part of the day; nothing for the map.
    pub fn script(self, part: i32) -> Option<String> {
        let part = usize::try_from(part)
            .ok()
            .and_then(|part| PARTS.get(part))?;
        let Self { month, day } = self;
        (!part.is_empty()).then(|| format!("EV_{month:02}{day:02}{part}"))
    }
}

/// Where the days lead next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    pub date: Date,
    pub part: i32,
    pub new_day: bool,
}

/// The part after another one. `next` is the part that a script asked for, and `skip` the
/// day that one named for the next morning.
pub fn after(date: Date, part: i32, next: i32, skip: Option<Date>) -> Turn {
    let part = if next < 0 { part + 1 } else { next };
    let mut turn = Turn {
        date,
        part,
        new_day: part > NIGHT,
    };
    if turn.new_day {
        turn.date = skip.unwrap_or_else(|| date.next());
        turn.part = 0;
    }
    // There is no map on free days.
    if turn.part == MAP && turn.date.free() {
        turn.part = NIGHT;
    }
    turn
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(month: i32, day: i32) -> Date {
        Date { month, day }
    }

    #[test]
    fn days_follow_each_other() {
        assert_eq!(date(3, 31).next(), date(4, 1));
        assert_eq!(date(4, 30).next(), date(5, 1));
        assert_eq!(FIRST.weekday(), 1);
        assert_eq!(
            [date(3, 7), date(4, 4), date(5, 9)].map(Date::weekday),
            [0; 3]
        );
        assert_eq!(date(5, 1).weekday(), 6);
        assert!(date(3, 20).free() && date(4, 7).free() && date(5, 5).free());
        assert!(!date(3, 24).free() && !date(4, 8).free() && !date(5, 1).free());
        assert_eq!(date(3, 26).special(), Special::Named(3, false));
    }

    #[test]
    fn parts_lead_to_the_map_and_the_next_day() {
        let turn = |month, day, part| after(date(month, day), part, -1, None);
        assert_eq!(turn(3, 1, 4).part, MAP);
        assert_eq!(turn(3, 7, 4).part, NIGHT, "a Sunday");
        let next = turn(3, 31, NIGHT);
        assert_eq!((next.date, next.part, next.new_day), (date(4, 1), 0, true));
        assert_eq!(after(FIRST, 0, NIGHT, None).part, NIGHT);
        let far = after(FIRST, NIGHT, -1, Some(date(4, 20)));
        assert_eq!((far.date, far.new_day), (date(4, 20), true));
        assert_eq!(FIRST.script(2).as_deref(), Some("EV_0301LUNCH_BREAK"));
        assert_eq!(FIRST.script(MAP), None);
    }

    #[test]
    fn trees_change_their_looks() {
        let looks = [(3, 1), (3, 16), (3, 29), (4, 15), (4, 16), (4, 28), (5, 3)];
        let looks = looks.map(|(month, day)| date(month, day).blossom());
        let expected = [None, Some(2), Some(0), Some(0), Some(1), Some(3), Some(3)];
        assert_eq!(looks, expected);
    }
}
