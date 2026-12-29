//! Entries of a choice, as the script defines them one by one.

use crate::engine::Engine;
use crate::memory::{MENU_MOST, MENU_NUMBERS, MENU_PLACES};

#[derive(Clone, Debug, Default)]
pub(crate) struct Menu {
    /// Entries are being collected.
    pub ready: bool,
    count: usize,
    /// Slot of each number.
    slots: Vec<(u32, usize)>,
    kept: Option<Box<(Menu, Vec<u8>)>>,
}

impl Engine {
    /// An entry whose code begins here. An empty one keeps no place.
    pub(crate) fn define_choice(&mut self, no: u32, empty: bool) {
        if !self.menu.ready {
            self.m.fill(MENU_PLACES, MENU_MOST * 4, 0);
            self.menu.slots.clear();
            (self.menu.count, self.menu.ready) = (0, true);
        }
        if empty {
            return;
        }
        let slot = self.choice_places().position(|p| p == 0);
        let (Some(slot), true) = (slot, self.menu.count < MENU_MOST) else {
            return self.note("a choice has too many entries");
        };
        self.m
            .put(MENU_NUMBERS + self.menu.count * 4, &no.to_le_bytes());
        self.menu.count += 1;
        let at = (self.sc.base + self.sc.ip) as u32;
        self.m.put(MENU_PLACES + slot * 4, &at.to_le_bytes());
        self.menu.slots.retain(|&(n, _)| n != no);
        self.menu.slots.push((no, slot));
    }
    /// The number of the entry in a slot, in a system word.
    pub(crate) fn choice_number(&mut self, slot: u32) {
        let mut found = self.menu.slots.iter().filter(|(_, s)| *s == slot as usize);
        let no = found.next().map_or(MENU_MOST as u32, |&(no, _)| no);
        self.set_sw(self.p.words.menu_no, no);
    }
    pub(crate) fn keep_choice(&mut self) {
        let raw = self
            .m
            .get(MENU_PLACES, MENU_MOST * 8)
            .unwrap_or(&[])
            .to_vec();
        let mut menu = self.menu.clone();
        menu.kept = None;
        self.menu.kept = Some(Box::new((menu, raw)));
        self.menu.ready = false;
    }
    pub(crate) fn bring_choice_back(&mut self) {
        if let Some(kept) = self.menu.kept.take() {
            self.m.put(MENU_PLACES, &kept.1);
            self.menu = kept.0.clone();
            self.menu.ready = true;
            self.menu.kept = Some(kept);
        }
    }
}
