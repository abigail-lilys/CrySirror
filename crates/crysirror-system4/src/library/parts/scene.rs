//! The table of parts: where each stands, what it belongs to, and which is above
//! which.
use super::{
    faces::{Body, Face},
    motion::Motion,
    widgets::Kind,
};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;

/// Looks of a part: at rest, with the pointer on it, and pressed.
pub(super) const LOOKS: usize = 3;
/// The controller of parts that stay when a script clears the screen.
pub(super) const OVERLAY: i32 = 10_000;
/// Numbers that the engine gives out itself begin here.
const FREE: i32 = 1_000_001_000;

/// What a part has of its own, or with everything it belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Params {
    pub(super) z: i32,
    pub(super) at: [i32; 2],
    pub(super) show: bool,
    pub(super) alpha: u8,
    pub(super) scale: [f32; 2],
    /// Degrees about the three axes.
    pub(super) turn: [f32; 3],
    pub(super) add: [u8; 3],
    pub(super) multiply: [u8; 3],
    /// The part whose shape cuts this one out; 0 is none.
    pub(super) clipper: i32,
}
impl Params {
    pub(super) const fn new(z: i32) -> Self {
        Self {
            z,
            at: [0, 0],
            show: true,
            alpha: 255,
            scale: [1.0, 1.0],
            turn: [0.0; 3],
            add: [0; 3],
            multiply: [255; 3],
            clipper: 0,
        }
    }
    /// These values for something that belongs to `parent`.
    fn under(&self, parent: &Self) -> Self {
        let share = |a: u8, b: u8| (f32::from(a) * (f32::from(b) / 255.0)) as u8;
        Self {
            z: parent.z.saturating_add(self.z),
            at: [0, 1].map(|i| parent.at[i].saturating_add(self.at[i])),
            show: parent.show && self.show,
            alpha: share(parent.alpha, self.alpha),
            scale: [0, 1].map(|i| parent.scale[i] * self.scale[i]),
            turn: [0, 1, 2].map(|i| parent.turn[i] + self.turn[i]),
            add: [0, 1, 2].map(|i| parent.add[i].saturating_add(self.add[i])),
            multiply: [0, 1, 2].map(|i| share(parent.multiply[i], self.multiply[i])),
            clipper: if self.clipper != 0 {
                self.clipper
            } else {
                parent.clipper
            },
        }
    }
}
pub(super) type Rect = [i32; 4];

/// One of nine places in a box, from the upper left to the lower right.
pub(super) fn align([w, h]: [i32; 2], mode: i32) -> [i32; 2] {
    let part = |i: i32, n: i32| [0, n / 2, n][i as usize];
    if (1..=9).contains(&mode) {
        [part((mode - 1) % 3, w), part((mode - 1) / 3, h)]
    } else {
        [0, 0]
    }
}

#[derive(Debug)]
pub(super) struct Part {
    pub(super) kind: Kind,
    pub(super) look: usize,
    pub(super) faces: [Face; LOOKS],
    pub(super) own: Params,
    /// With everything it belongs to, as of the last update.
    pub(super) all: Params,
    pub(super) parent: Option<i32>,
    pub(super) children: Vec<i32>,
    /// A parent that is taken over at the next update.
    pub(super) wants: Option<i32>,
    dirty: bool,
    /// Its place among parts of the same height.
    pub(super) turn: u32,
    key: [i32; 2],
    pub(super) controller: i32,
    pub(super) delegate: i32,
    pub(super) deform: i32,
    pub(super) clickable: bool,
    pub(super) pass_cursor: bool,
    pub(super) locked: bool,
    pub(super) want_save: bool,
    pub(super) draggable: bool,
    /// Sounds by number for the pointer coming on, a click, and by name for each look.
    pub(super) sounds: [i32; 2],
    pub(super) sound_names: [Vec<u8>; LOOKS],
    pub(super) origin: i32,
    /// Shown only while the pointer is on this one, and the other way round.
    pub(super) linked_to: Option<i32>,
    pub(super) linked_from: Option<i32>,
    /// Shown only while this check box is on; 0 is none.
    pub(super) check_link: i32,
    pub(super) hovered: bool,
    pub(super) hover_time: i32,
    pub(super) filter: i32,
    /// Hidden together with the message window.
    pub(super) window: bool,
    /// Top, bottom, left, right.
    pub(super) margin: [i32; 4],
    pub(super) motions: Vec<Motion>,
}
impl Part {
    fn new(controller: i32) -> Self {
        Self {
            kind: Kind::Picture,
            look: 0,
            faces: Default::default(),
            own: Params::new(1),
            all: Params::new(1),
            parent: None,
            children: Vec::new(),
            wants: None,
            dirty: false,
            turn: 0,
            key: [0, 0],
            controller,
            delegate: -1,
            deform: 0,
            clickable: false,
            pass_cursor: false,
            locked: false,
            want_save: true,
            draggable: false,
            sounds: [-1; 2],
            sound_names: Default::default(),
            origin: 1,
            linked_to: None,
            linked_from: None,
            check_link: 0,
            hovered: false,
            hover_time: 0,
            filter: 0,
            window: false,
            margin: [0; 4],
            motions: Vec::new(),
        }
    }
    pub(super) fn measure(&mut self) {
        for face in &mut self.faces {
            face.measure(self.origin);
        }
    }
    /// Gives a look its size in the layout.
    pub(super) fn resize(&mut self, look: usize, size: [i32; 2]) {
        self.faces[look].size = size;
        self.faces[look].measure(self.origin);
    }
    /// Cuts a rectangle out of a look; places before the picture change nothing.
    pub(super) fn cut(&mut self, look: usize, area: Rect) {
        if area[0] >= 0 && area[1] >= 0 {
            self.faces[look].area = area;
            self.faces[look].measure(self.origin);
        }
    }
    /// A look of a plain part. Anything else becomes a plain part first.
    pub(super) fn face(&mut self, look: usize) -> &mut Face {
        if !matches!(self.kind, Kind::Picture) {
            self.become_kind(Kind::Picture);
        }
        &mut self.faces[look]
    }
    pub(super) fn become_kind(&mut self, kind: Kind) {
        self.kind = kind;
        self.faces = Default::default();
        self.measure();
    }
    /// Changes to a look, or to the nearest one below that has something to show.
    pub(super) fn set_look(&mut self, mut look: usize) {
        if self.kind.scroll().is_some() || self.locked && matches!(self.kind, Kind::Picture) {
            return;
        }
        while look > 0 && matches!(self.faces[look].body, Body::None) {
            look -= 1;
        }
        self.look = look;
    }
}

/// Which stacks of parts are hidden, and which one new parts go to.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Controllers {
    pub(super) hidden: Vec<bool>,
    pub(super) active: i32,
}
#[derive(Debug, Default)]
pub(super) struct Scene {
    parts: BTreeMap<i32, Part>,
    /// Numbers from the lowest to the highest part.
    pub(super) order: Vec<i32>,
    dirty: Vec<i32>,
    pub(super) controllers: Controllers,
    /// Whether the game has controllers at all.
    pub(super) stacked: bool,
    /// The place of everything without a parent.
    pub(super) root: [i32; 2],
    turns: u32,
    next_free: i32,
    /// Numbers of parts that are gone, for whoever refers to them.
    pub(super) gone: Vec<i32>,
}
impl Scene {
    pub(super) fn get(&self, number: i32) -> Option<&Part> {
        self.parts.get(&number)
    }
    pub(super) fn all_mut(&mut self) -> impl Iterator<Item = (i32, &mut Part)> {
        self.parts.iter_mut().map(|(n, part)| (*n, part))
    }
    pub(super) fn get_mut(&mut self, number: i32) -> Option<&mut Part> {
        self.parts.get_mut(&number)
    }
    pub(super) fn len(&self) -> usize {
        self.parts.len()
    }
    /// A part, which comes into being when it is first named.
    pub(super) fn part(&mut self, number: i32) -> &mut Part {
        if !self.parts.contains_key(&number) {
            self.parts
                .insert(number, Part::new(self.controllers.active));
            self.place(number);
        }
        self.parts.get_mut(&number).expect("just put there")
    }
    pub(super) fn free_number(&mut self) -> i32 {
        self.next_free = self.next_free.max(FREE);
        while self.parts.contains_key(&self.next_free) {
            self.next_free += 1;
        }
        self.next_free += 1;
        self.next_free - 1
    }
    fn key(&self, part: &Part) -> [i32; 2] {
        if self.stacked {
            [part.controller, part.all.z]
        } else {
            [part.all.z, 0]
        }
    }
    /// Puts a part above all others of its height.
    pub(super) fn place(&mut self, number: i32) {
        let Some(part) = self.parts.get(&number) else {
            return;
        };
        let key = self.key(part);
        self.order.retain(|n| *n != number);
        let at = self
            .order
            .partition_point(|n| self.parts.get(n).is_some_and(|p| p.key <= key));
        self.order.insert(at, number);
        self.turns += 1;
        let turn = self.turns;
        let part = self.parts.get_mut(&number).expect("a known part");
        (part.key, part.turn) = (key, turn);
    }
    /// Has a part and all that belong to it worked out again at the next update.
    pub(super) fn touch(&mut self, number: i32) {
        if let Some(part) = self.parts.get_mut(&number).filter(|p| !p.dirty) {
            part.dirty = true;
            self.dirty.push(number);
        }
    }
    fn above(&self, part: &Part) -> Params {
        let root = Params {
            at: self.root,
            ..Params::new(0)
        };
        part.parent
            .and_then(|p| self.parts.get(&p))
            .map_or(root, |p| p.all)
    }
    /// Changes something of a part, which holds at once for all that belong to it.
    pub(super) fn change(&mut self, number: i32, change: impl FnOnce(&mut Params)) {
        let part = self.part(number);
        let before = part.own;
        change(&mut part.own);
        if part.own != before {
            self.spread(number);
        }
    }
    /// Works out a part and all below it from its parent.
    fn spread(&mut self, number: i32) {
        let mut open = vec![number];
        while let Some(number) = open.pop() {
            let Some(part) = self.parts.get(&number) else {
                continue;
            };
            let all = part.own.under(&self.above(part));
            open.extend(part.children.iter().rev());
            let part = self.parts.get_mut(&number).expect("a known part");
            part.all = all;
            let part = &self.parts[&number];
            if self.key(part) != part.key {
                self.place(number);
            }
        }
    }
    pub(super) fn move_root(&mut self, at: [i32; 2]) {
        self.root = at;
        let roots = self
            .parts
            .iter()
            .filter(|(_, p)| p.parent.is_none())
            .map(|(n, _)| *n)
            .collect::<Vec<_>>();
        for number in roots {
            self.spread(number);
        }
    }
    /// Makes a part belong to another, except where that would close a circle.
    pub(super) fn adopt(&mut self, child: i32, parent: i32) -> bool {
        let mut at = Some(parent);
        while let Some(number) = at {
            if number == child {
                log::warn!("System4 parts: {child} cannot belong to {parent}, which belongs to it");
                return false;
            }
            at = self.parts.get(&number).and_then(|p| p.parent);
        }
        if !self.parts.contains_key(&child) || !self.parts.contains_key(&parent) {
            return false;
        }
        self.leave(child);
        self.part(child).parent = Some(parent);
        self.part(child).wants = None;
        self.part(parent).children.push(child);
        if matches!(self.part(parent).kind, Kind::Layout(_)) {
            self.touch(parent);
        }
        true
    }
    fn leave(&mut self, child: i32) {
        if let Some(parent) = self.parts.get_mut(&child).and_then(|p| p.parent.take())
            && let Some(parent) = self.parts.get_mut(&parent)
        {
            parent.children.retain(|n| *n != child);
        }
    }
    /// Takes over new parents and works out all that changed.
    pub(super) fn update(&mut self) {
        let mut rounds = 0;
        while !self.dirty.is_empty() && rounds < 100_000 {
            rounds += 1;
            let number = self.dirty.remove(0);
            let Some(part) = self.parts.get_mut(&number) else {
                continue;
            };
            part.dirty = false;
            if let Some(parent) = part.wants.take().filter(|n| *n >= 0) {
                self.adopt(number, parent);
            }
            // Whoever is above it does this one too.
            let mut above = self.parts.get(&number).and_then(|p| p.parent);
            let mut covered = false;
            while let Some(part) = above.and_then(|n| self.parts.get(&n)) {
                covered |= part.dirty;
                above = part.parent;
            }
            if !covered {
                self.settle(number, 0);
            }
        }
    }
    fn settle(&mut self, number: i32, depth: usize) {
        let Some(part) = self.parts.get(&number).filter(|_| depth < 256) else {
            return;
        };
        let all = part.own.under(&self.above(part));
        let part = self.parts.get_mut(&number).expect("a known part");
        part.all = all;
        if std::mem::take(&mut part.dirty) {
            self.dirty.retain(|n| *n != number);
        }
        let part = &self.parts[&number];
        if self.key(part) != part.key {
            self.place(number);
        }
        super::widgets::lay_out(self, number);
        for child in self.parts[&number].children.clone() {
            self.settle(child, depth + 1);
        }
    }
    pub(super) fn release(&mut self, number: i32) {
        self.leave(number);
        let Some(part) = self.parts.remove(&number) else {
            return;
        };
        for child in part.children {
            self.part(child).parent = None;
            self.touch(child);
        }
        self.order.retain(|n| *n != number);
        self.dirty.retain(|n| *n != number);
        self.gone.push(number);
    }
    pub(super) fn release_all(&mut self) {
        self.gone.extend(std::mem::take(&mut self.order));
        self.parts.clear();
        self.dirty.clear();
    }
    /// Whether a part can be seen, by all that has a say in it.
    pub(super) fn visible(&self, number: i32, windows: bool) -> bool {
        let Some(part) = self.parts.get(&number).filter(|p| p.all.show) else {
            return false;
        };
        let stack = usize::try_from(part.controller)
            .ok()
            .and_then(|n| self.controllers.hidden.get(n));
        if self.stacked && stack == Some(&true) {
            return false;
        }
        let mut at = Some(part);
        while let Some(part) = at {
            let link = self
                .parts
                .get(&part.check_link)
                .filter(|_| part.check_link != 0);
            let off = link.is_some_and(|l| matches!(&l.kind, Kind::Check(c) if !c.on));
            if part.window && !windows || off {
                return false;
            }
            at = part.parent.and_then(|n| self.parts.get(&n));
        }
        true
    }
    /// The place of a look on the screen.
    pub(super) fn hitbox(&self, number: i32, look: usize) -> Rect {
        let Some(part) = self.parts.get(&number) else {
            return [0; 4];
        };
        let from = part
            .parent
            .and_then(|p| self.parts.get(&p))
            .map_or([0, 0], |p| p.all.at);
        let [x, y, w, h] = part.faces[look].hitbox;
        let [sx, sy] = part.all.scale;
        let scaled = |n: i32, s: f32| (n as f32 * s).round() as i32;
        [
            part.own.at[0]
                .saturating_add(from[0])
                .saturating_add(scaled(x, sx)),
            part.own.at[1]
                .saturating_add(from[1])
                .saturating_add(scaled(y, sy)),
            scaled(w, sx),
            scaled(h, sy),
        ]
    }
    pub(super) fn hit(&self, number: i32, look: usize, [px, py]: [i32; 2]) -> bool {
        let [x, y, w, h] = self.hitbox(number, look).map(i64::from);
        (x..x + w).contains(&px.into()) && (y..y + h).contains(&py.into())
    }

    /// Whether this number names a controller and not a part.
    pub(super) fn is_controller(&self, number: i32) -> bool {
        self.stacked && usize::try_from(number).is_ok_and(|n| n < self.controllers.hidden.len())
    }
    /// The controller that is meant: the one given, when there is one, or the active one.
    fn meant(&self, id: i32) -> i32 {
        if id >= 0 && (id as usize) < self.controllers.hidden.len() {
            id
        } else {
            self.controllers.active
        }
    }
    pub(super) fn add_controller(&mut self, id: i32) -> Result<i32> {
        let top = self.controllers.hidden.len() as i32 - 1;
        ensure!(
            top < 0 || self.meant(id) == top,
            "a controller above {}, which is not the uppermost",
            self.meant(id)
        );
        ensure!(top + 1 < OVERLAY, "too many controllers");
        self.controllers.hidden.push(false);
        self.controllers.active = top + 1;
        Ok(top + 1)
    }
    /// Removes the uppermost controller with all its parts, whose delegates it gives back.
    pub(super) fn remove_controller(&mut self, id: i32) -> Result<Vec<i32>> {
        let top = self.controllers.hidden.len() as i32 - 1;
        let id = self.meant(id);
        ensure!(
            top >= 0 && id == top,
            "removing controller {id}, which is not the uppermost"
        );
        let mine = self
            .order
            .iter()
            .copied()
            .filter(|n| self.parts[n].controller == id)
            .collect::<Vec<_>>();
        let delegates = mine.iter().map(|n| self.parts[n].delegate).collect();
        for number in mine {
            self.release(number);
        }
        self.controllers.hidden.pop();
        if self.controllers.hidden.is_empty() {
            self.add_controller(-1)?;
        } else {
            self.controllers.active = top - 1;
        }
        Ok(delegates)
    }
    pub(super) fn reset_controllers(&mut self) {
        self.controllers = Controllers {
            hidden: vec![false],
            active: 0,
        };
    }
    /// Puts a part there as it was saved.
    pub(super) fn restore(&mut self, number: i32, part: Part) {
        self.parts.insert(number, part);
        self.place(number);
        self.part(number).measure();
        self.touch(number);
    }
    pub(super) fn blank(controller: i32) -> Part {
        Part::new(controller)
    }
}
