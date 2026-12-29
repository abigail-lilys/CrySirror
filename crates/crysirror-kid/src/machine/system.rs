// SPDX-License-Identifier: MPL-2.0
//! Routines of *Ever17*'s program that scripts call ([`System`]), the ten thread groups'
//! words, thread pictures and second programs.

use super::{Args, Machine, Memory, Position, Scripts, State, Stop, Thread};
use crate::{
    code::Arg,
    machine::Event,
    profile::System,
    surface::{self, KEPT_SCREEN, SURFACES, Sprite, Surface, SurfaceOp, field, flag},
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

pub(super) const GROUPS: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Native {
    /// [`flag`] bits of each group; `0x429440` starts them visible.
    pub groups: [u32; GROUPS],
    /// What `00-25` keeps.
    pub kept: [u32; GROUPS],
    /// When `00-21` started the timer, in [`Machine::now`]'s milliseconds.
    pub timer: u64,
    pub surfaces: BTreeMap<i32, Surface>,
    /// The archive and picture a surface was loaded from; a save brings back these.
    pub sources: BTreeMap<i32, (i32, String)>,
    /// `dword_456f90`
    pub screen_mode: i32,
    /// What the program's own routines keep outside the variables.
    pub program: super::native::Program,
}

impl Default for Native {
    fn default() -> Self {
        Self {
            groups: [flag::VISIBLE; GROUPS],
            kept: [0; GROUPS],
            timer: 0,
            surfaces: BTreeMap::new(),
            sources: BTreeMap::new(),
            screen_mode: 0,
            program: super::native::Program::default(),
        }
    }
}

impl Thread {
    pub(super) fn field(&self, index: i32) -> i32 {
        self.vars.get(&index).copied().unwrap_or(0)
    }

    pub(super) fn flags(&self) -> u32 {
        self.field(field::FLAGS) as u32
    }

    pub(super) fn set(&mut self, index: i32, value: i32) {
        self.vars.insert(index, value);
    }
}

impl State {
    fn group(&self, group: i32) -> Result<usize> {
        usize::try_from(group)
            .ok()
            .filter(|group| *group < GROUPS)
            .with_context(|| format!("KID thread group {group}"))
    }

    /// Group words and the paused set say the same.
    pub(super) fn set_group_bits(&mut self, group: i32, set: u32, clear: u32) -> Result<()> {
        let at = self.group(group)?;
        let word = &mut self.native.groups[at];
        *word = (*word | set) & !clear;
        if *word & flag::PAUSED != 0 {
            self.paused.insert(group);
        } else {
            self.paused.remove(&group);
        }
        Ok(())
    }

    fn surface(&self, picture: i32) -> Option<&Surface> {
        self.native.surfaces.get(&((picture as u32 >> 16) as i32))
    }

    /// `0x4293b0`: the rectangle that hit tests use.
    fn hit_rect(&self, thread: &Thread) -> [i32; 4] {
        let at = [thread.field(field::X) >> 16, thread.field(field::Y) >> 16];
        if thread.field(97) != 0 && thread.field(98) != 0 {
            return [
                thread.field(95) + at[0],
                thread.field(96) + at[1],
                thread.field(97),
                thread.field(98),
            ];
        }
        let picture = thread.field(field::PICTURE);
        let cell = self
            .surface(picture)
            .map_or([0; 4], |surface| surface.cell(picture as u16));
        [at[0], at[1], cell[2], cell[3]]
    }

    fn thread_by_handle(&self, handle: i32) -> Result<&Thread> {
        let id = handle.wrapping_neg();
        let mut all = self.others.iter().chain([&self.run]);
        all.find(|thread| thread.id == id && !thread.ended)
            .with_context(|| format!("KID thread handle {handle} does not run"))
    }

    /// Threads by group and then by age, as the program keeps them.
    fn by_group(&self) -> Vec<&Thread> {
        let mut all: Vec<_> = self.others.iter().chain([&self.run]).collect();
        all.retain(|thread| !thread.ended);
        all.sort_by_key(|thread| (thread.group, thread.id));
        all
    }
}

/// `0x429290`
fn covers(rect: [i32; 4], x: i32, y: i32) -> bool {
    (rect[2] != 0 || rect[3] != 0)
        && rect[0] <= x
        && rect[2] + rect[0] >= x
        && rect[1] <= y
        && rect[3] + rect[1] >= y
}

/// `0x4292f0`: the two rectangles' centres are closer than their half sizes.
fn touch(a: [i32; 4], b: [i32; 4]) -> bool {
    if (a[2] == 0 && a[3] == 0) || (b[2] == 0 && b[3] == 0) {
        return false;
    }
    let (ax, ay, bx, by) = (a[2] >> 1, a[3] >> 1, b[2] >> 1, b[3] >> 1);
    let mut dx = ax + a[0] - (bx + b[0]);
    let mut dy = ay + a[1] - (by + b[1]);
    if dx < 0 {
        dx = bx + b[0] - (ax + a[0]);
    }
    if dy < 0 {
        dy = by + b[1] - (ay + a[1]);
    }
    dx <= ax + bx && dy <= ay + by
}

/// `0x41c910`: moves along variables 85 to 94 by kind; `axes` bit 1 is x, bit 2 y.
fn motion(thread: &mut Thread, kind: i32, axes: i32) {
    let before = thread.clone();
    let f = |index| before.field(index);
    let (x, y) = (f(field::X), f(field::Y));
    let (sx, sy) = (
        || f(89).wrapping_mul(surface::sin(f(87))),
        || f(90).wrapping_mul(surface::sin(f(88))),
    );
    let (cx, cy) = (
        || f(89).wrapping_mul(surface::cos(f(87))),
        || f(90).wrapping_mul(surface::cos(f(88))),
    );
    let (mut nx, mut ny) = (None, None);
    let (do_x, do_y) = (axes & 1 != 0, axes & 2 != 0);
    match kind {
        0 => {
            if do_x {
                let step = if x >= f(85) { -f(93) } else { f(93) };
                let speed = step.wrapping_add(f(91));
                thread.set(91, speed);
                nx = Some(x.wrapping_add(speed));
            }
            if do_y {
                let step = if y >= f(86) { -f(94) } else { f(94) };
                let speed = step.wrapping_add(f(92));
                thread.set(92, speed);
                ny = Some(y.wrapping_add(speed));
            }
        }
        1 => {
            nx = do_x.then(|| f(85).wrapping_add(sx()));
            ny = do_y.then(|| f(86).wrapping_add(sy()));
        }
        2 => {
            nx = do_x.then(|| x.wrapping_add(sx()));
            ny = do_y.then(|| y.wrapping_add(sy()));
        }
        3 => {
            nx = do_x.then(|| f(85).wrapping_sub(cx()));
            ny = do_y.then(|| f(86).wrapping_sub(cy()));
        }
        4 => {
            nx = do_x.then(|| x.wrapping_sub(cx()));
            ny = do_y.then(|| y.wrapping_sub(cy()));
        }
        5 => {
            nx = do_x.then(|| f(85).wrapping_add(sx()));
            ny = do_y.then(|| f(86).wrapping_sub(cy()));
        }
        6 => {
            nx = do_x.then(|| x.wrapping_add(sx()));
            ny = do_y.then(|| y.wrapping_sub(cy()));
        }
        _ => {}
    }
    if let Some(x) = nx {
        thread.set(field::X, x);
    }
    if let Some(y) = ny {
        thread.set(field::Y, y);
    }
}

impl Machine {
    fn data<'a>(&'a self, args: &Args, at: usize) -> Result<&'a [u8]> {
        self.state.run.script.event(args.number(at)?.into())
    }

    fn surface_mut(&mut self, id: i32) -> Option<&mut Surface> {
        self.state.native.surfaces.get_mut(&id)
    }

    fn surface_op(&mut self, op: SurfaceOp) {
        self.events.push(Event::Surface(op));
    }

    pub(super) fn system(
        &mut self,
        op: System,
        args: &Args,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        let value = |machine: &mut Self, at| args.value(at, &mut machine.state);
        let yield_tick = Ok(Some(Stop::Delay(1)));
        match op {
            System::ReleaseThread => {
                let handle = value(self, 0)?;
                self.state.other(handle.wrapping_neg())?.ended = true;
            }
            System::BlockAddress => {
                let at = self.state.block(None, args.number(0)?.into())?;
                self.state.run.set(field::RESULT, at);
            }
            System::CopyFlag => {
                let (from, to) = (value(self, 0)?, value(self, 1)?);
                let set = self.state.flags.contains(&from);
                if set {
                    self.state.flags.insert(to);
                } else {
                    self.state.flags.remove(&to);
                }
            }
            System::ScriptBlock => self.enter(args.name(0)?, args.number(1)?.into(), scripts)?,
            System::AppendLog => {
                self.finish_page();
            }
            // 0x428110. Before and after the interval the endpoints are exact.
            System::TimerRamp => {
                let (start, end, from, to) = (
                    value(self, 0)?,
                    value(self, 1)?,
                    value(self, 2)?,
                    value(self, 3)?,
                );
                let now = self.now.wrapping_sub(self.state.native.timer) as i32;
                let result = if now <= start {
                    from
                } else if now >= end {
                    to
                } else {
                    let delta = now.wrapping_sub(start).wrapping_mul(to.wrapping_sub(from));
                    from.wrapping_add(delta.wrapping_div(end.wrapping_sub(start)))
                };
                self.state.run.set(field::RESULT, result);
            }
            System::Nothing => {
                for (at, arg) in args.0.iter().enumerate() {
                    if matches!(arg, Arg::Expr(_)) {
                        value(self, at)?;
                    }
                }
            }
            System::Restart if !self.program && self.profile == &crate::profile::NEVER7 => {
                // The semantic player owns the title screen.
                return Ok(Some(Stop::End));
            }
            System::Restart => {
                self.restart(scripts)?;
                return yield_tick;
            }
            System::Quit => return Ok(Some(Stop::End)),
            System::TimerStart => self.state.native.timer = self.now,
            System::TimerRead => {
                let passed = self.now.saturating_sub(self.state.native.timer);
                let passed = i32::try_from(passed).unwrap_or(i32::MAX);
                self.state.run.store(field::RESULT, passed)?;
            }
            System::KeepGroups => {
                let native = &mut self.state.native;
                if args.number(0)? != 0 {
                    native.kept = native.groups;
                } else {
                    native.groups = native.kept;
                    for group in 0..GROUPS as i32 {
                        self.state.set_group_bits(group, 0, 0)?;
                    }
                }
            }
            System::SecondProgram => {
                let block = args.number(0)?;
                let address = self.state.block(None, block.into())?;
                let run = &mut self.state.run;
                run.set(field::SECOND, address);
                run.second = Some(Position {
                    script: run.at.script.clone(),
                    block: block.into(),
                    pc: 0,
                });
            }
            System::PictureWait => {
                let (picture, delay) = (value(self, 0)?, value(self, 1)?);
                self.state.run.set(field::PICTURE, picture);
                self.state.run.set(field::DELAY, delay);
                return yield_tick;
            }
            System::Wait => {
                let delay = value(self, 0)?;
                self.state.run.set(field::DELAY, delay);
                return yield_tick;
            }
            System::CreateSurface => {
                let (id, width, height, kind) = (
                    value(self, 0)?,
                    value(self, 1)?,
                    value(self, 2)?,
                    value(self, 3)?,
                );
                ensure!((0..SURFACES).contains(&id), "KID surface {id}");
                ensure!(
                    (1..=4096).contains(&width) && (1..=4096).contains(&height),
                    "KID surface of {width}x{height}"
                );
                let data = self.data(args, 4)?.to_vec();
                let native = &mut self.state.native;
                // The same size keeps its cells (`0x42bc70`).
                let surface = native
                    .surfaces
                    .entry(id)
                    .or_insert_with(|| Surface::new(width, height));
                if (surface.width, surface.height) != (width, height) {
                    *surface = Surface::new(width, height);
                }
                surface.set_cells(kind, &data)?;
                native.sources.remove(&id);
                self.surface_op(SurfaceOp::Create { id, width, height });
            }
            System::FreeSurface => {
                let id = value(self, 0)?;
                self.state.native.surfaces.remove(&id);
                self.state.native.sources.remove(&id);
                self.surface_op(SurfaceOp::Free(id));
            }
            System::FillSurface => {
                let (id, color) = (value(self, 0)?, value(self, 1)?);
                if self.state.native.surfaces.contains_key(&id) {
                    self.surface_op(SurfaceOp::Fill {
                        id,
                        color: color as u32 & 0xff_ffff,
                    });
                }
            }
            System::SurfaceCells => {
                let (id, kind) = (value(self, 0)?, value(self, 1)?);
                let data = self.data(args, 2)?.to_vec();
                // `0x42d550` does nothing without the surface.
                if let Some(surface) = self.surface_mut(id) {
                    surface.set_cells(kind, &data)?;
                }
            }
            System::Motion => {
                let (kind, axes) = (value(self, 0)?, value(self, 1)?);
                motion(&mut self.state.run, kind, axes);
            }
            System::MotionSet => {
                for at in 0..4 {
                    let value = value(self, at)?;
                    self.state.run.set(95 + at as i32, value);
                }
            }
            System::MotionClear => (95..=98).for_each(|index| self.state.run.set(index, 0)),
            System::HitPoint => {
                let (x, y) = (value(self, 0)?, value(self, 1)?);
                let hit = covers(self.state.hit_rect(&self.state.run), x, y);
                self.state.run.set(field::RESULT, i32::from(hit));
            }
            System::HitThread => {
                let handle = value(self, 0)?;
                let state = &self.state;
                let other = state.hit_rect(state.thread_by_handle(handle)?);
                let hit = touch(state.hit_rect(&state.run), other);
                self.state.run.set(field::RESULT, i32::from(hit));
            }
            System::HitGroup => {
                let group = value(self, 0)?;
                let state = &self.state;
                state.group(group)?;
                let own = state.hit_rect(&state.run);
                let found = state
                    .by_group()
                    .into_iter()
                    .filter(|thread| thread.group == group)
                    .find(|thread| touch(own, state.hit_rect(thread)))
                    .map_or(0, |thread| thread.id.wrapping_neg());
                self.state.run.set(field::RESULT, found);
            }
            System::ScreenMode(mode) => {
                if !args.0.is_empty() {
                    value(self, 0)?;
                }
                self.state.native.screen_mode = mode.unwrap_or(0);
            }
            System::MoveSurface => {
                let (from, to) = (value(self, 0)?, value(self, 1)?);
                let native = &mut self.state.native;
                if let Some(surface) = native.surfaces.remove(&from) {
                    native.surfaces.insert(to, surface);
                    match native.sources.remove(&from) {
                        Some(source) => native.sources.insert(to, source),
                        None => native.sources.remove(&to),
                    };
                    self.surface_op(SurfaceOp::Move { from, to });
                }
            }
            System::LoadSurface => {
                let (id, archive) = (value(self, 0)?, value(self, 1)?);
                ensure!((0..SURFACES).contains(&id), "KID surface {id}");
                let (name, at) = if let Some(Arg::File(index, _)) = args.0.get(2) {
                    (self.state.run.script.file((*index).into())?, 3)
                } else {
                    (
                        match args.0.get(3) {
                            Some(Arg::NameRef(index)) => {
                                self.state.run.script.file((*index).into())?
                            }
                            arg => anyhow::bail!("KID operand 3 is {arg:?}, not a name"),
                        },
                        4,
                    )
                };
                let kind = value(self, at)?;
                let data = self.data(args, at + 1)?.to_vec();
                let [width, height] = scripts
                    .picture_size(archive, &name)
                    .with_context(|| format!("KID picture {name} of archive {archive}"))?;
                let mut surface = Surface::new(width as i32, height as i32);
                surface.set_cells(kind, &data)?;
                self.state.native.surfaces.insert(id, surface);
                self.state
                    .native
                    .sources
                    .insert(id, (archive, name.clone()));
                self.surface_op(SurfaceOp::Load { id, archive, name });
            }
            System::MaskWaves => {
                let (phase, wave) = (value(self, 0)?, value(self, 1)?);
                self.surface_op(SurfaceOp::MaskWaves { phase, wave });
            }
            System::MaskRamp => {
                let (from, to) = (value(self, 0)?, value(self, 1)?);
                self.surface_op(SurfaceOp::MaskRamp {
                    from: from as u32,
                    to: to as u32,
                });
            }
            System::MaskStep => {
                let (first, second) = (value(self, 0)?, value(self, 1)?);
                // `0x42e1a0` takes two random numbers a row for kinds 2 and 3.
                let mut randoms = Vec::new();
                if second == 0xffff && matches!(first, 2 | 3) {
                    for _ in 0..600 {
                        let lag = self.state.random(100)? as u32;
                        let growth = self.state.random(1024)? as u32;
                        randoms.push((lag, growth));
                    }
                }
                self.surface_op(SurfaceOp::MaskStep {
                    first,
                    second,
                    randoms,
                });
            }
            System::MaskSweep => {
                value(self, 0)?;
                let second = value(self, 1)?;
                self.surface_op(SurfaceOp::MaskSweep(second));
            }
            System::KeepScreen => {
                let surfaces = &mut self.state.native.surfaces;
                surfaces.insert(KEPT_SCREEN, Surface::new(800, 600));
                self.state.native.sources.remove(&KEPT_SCREEN);
                self.surface_op(SurfaceOp::KeepScreen);
            }
            routine => anyhow::bail!("KID routine {routine:?} runs only from the program's start"),
        }
        Ok(None)
    }

    /// The pictures of visible threads, in drawing order (`0x429810`, `0x4298e0`).
    /// `late` asks for the groups with [`flag::LATE`]; *Ever17*'s program builds only
    /// the other list (`0x429810(0)` is its one call) and so never draws those groups.
    pub fn sprites(&self, late: bool) -> Vec<Sprite> {
        let state = &self.state;
        let shown = |thread: &&Thread| {
            let Some(word) = usize::try_from(thread.group)
                .ok()
                .and_then(|group| state.native.groups.get(group))
            else {
                return false;
            };
            (word & flag::LATE != 0) == late
                && word & flag::VISIBLE != 0
                && thread.flags() & flag::VISIBLE != 0
                && thread.field(field::PICTURE) != -1
        };
        let mut threads: Vec<_> = state.by_group().into_iter().filter(shown).collect();
        // `0x4298e0` swaps each place with every later one that draws before it, which
        // does not keep the order of equal ones.
        for at in 0..threads.len() {
            for later in at..threads.len() {
                if threads[later].field(field::ORDER) < threads[at].field(field::ORDER) {
                    threads.swap(at, later);
                }
            }
        }
        let sprite = |thread: &Thread| {
            let picture = thread.field(field::PICTURE);
            let surface = state.surface(picture)?;
            Some(Sprite {
                surface: (picture as u32 >> 16) as i32,
                source: surface.cell(picture as u16),
                at: [thread.field(field::X) >> 16, thread.field(field::Y) >> 16],
                flags: thread.flags(),
                key: thread.field(field::KEY),
                parameter: thread.field(field::PARAMETER),
                second_parameter: thread.field(field::SECOND_PARAMETER),
                third_parameter: thread.field(field::THIRD_PARAMETER),
            })
        };
        threads.into_iter().filter_map(sprite).collect()
    }

    pub(crate) fn credits_loaded(&self) -> bool {
        self.state
            .native
            .sources
            .get(&24)
            .is_some_and(|(archive, name)| *archive == 3 && name.eq_ignore_ascii_case("roll.cps"))
    }

    /// The surfaces that scripts made, with their sizes and cells.
    pub fn surfaces(&self) -> &BTreeMap<i32, Surface> {
        &self.state.native.surfaces
    }

    /// `0x429530`: a thread with [`flag::SECOND`] runs its second program once a tick
    /// when the program's delay counter is down, with the counter in place of its own.
    pub(super) fn second_program(&mut self, scripts: &dyn Scripts) -> Result<()> {
        let run = &mut self.state.run;
        if run.flags() & flag::SECOND == 0 {
            return Ok(());
        }
        let Some(second) = run.second.clone() else {
            return Ok(());
        };
        let wait = run.field(field::SECOND_DELAY);
        if wait != 0 {
            run.set(field::SECOND_DELAY, wait - 1);
            return Ok(());
        }
        let main = std::mem::replace(&mut run.at, second);
        let delay = run.field(field::DELAY);
        let turns = run.turns.take();
        run.set(field::DELAY, 0);
        let result = self.second_steps(scripts);
        let run = &mut self.state.run;
        run.second = Some(std::mem::replace(&mut run.at, main));
        run.set(field::SECOND_DELAY, run.field(field::DELAY));
        run.set(field::DELAY, delay);
        run.turns = turns;
        result
    }

    fn second_steps(&mut self, scripts: &dyn Scripts) -> Result<()> {
        let id = self.state.run.id;
        for _ in 0..super::TURN {
            let run = &self.state.run;
            if run.id != id || run.ended || run.halted {
                break;
            }
            match self.step(scripts)? {
                // `00-05` gives back the whole delay; the counter takes the rest.
                Some(Stop::Delay(ticks)) => {
                    let run = &mut self.state.run;
                    if run.field(field::DELAY) <= 0 {
                        run.set(field::DELAY, ticks - 1);
                    }
                    break;
                }
                Some(_) => break,
                None => {}
            }
        }
        Ok(())
    }
}

impl Native {
    pub(super) fn save(&self, out: &mut super::Writer) {
        self.groups
            .iter()
            .chain(&self.kept)
            .for_each(|word| out.number(*word as i32));
        out.0.extend(self.timer.to_le_bytes());
        out.number(self.screen_mode);
        out.number(self.surfaces.len() as i32);
        for (id, surface) in &self.surfaces {
            out.number(*id);
            out.number(surface.width);
            out.number(surface.height);
            match &surface.cells {
                surface::Cells::Grid {
                    width,
                    height,
                    columns,
                } => {
                    out.0.push(0);
                    [*width, *height, *columns]
                        .iter()
                        .for_each(|v| out.number(*v));
                }
                surface::Cells::Rects(rects) => {
                    out.0.push(1);
                    out.number(rects.len() as i32);
                    rects.iter().flatten().for_each(|v| out.number(*v));
                }
            }
            out.option(self.sources.get(id), |out, (archive, name)| {
                out.number(*archive);
                out.text(name);
            });
        }
        self.program.save(out);
    }

    pub(super) fn load(input: &mut super::Reader) -> Result<Self> {
        let mut words = [0; GROUPS * 2];
        for word in &mut words {
            *word = input.number()? as u32;
        }
        let timer = u64::from_le_bytes(input.0.take(8)?.try_into()?);
        let screen_mode = input.number()?;
        let (mut surfaces, mut sources) = (BTreeMap::new(), BTreeMap::new());
        let count = usize::try_from(input.number()?)?;
        ensure!(count <= 256, "KID save has {count} surfaces");
        for _ in 0..count {
            let (id, width, height) = (input.number()?, input.number()?, input.number()?);
            let cells = match input.0.u8()? {
                0 => surface::Cells::Grid {
                    width: input.number()?,
                    height: input.number()?,
                    columns: input.number()?,
                },
                1 => surface::Cells::Rects(input.list(4096, |input| {
                    Ok([
                        input.number()?,
                        input.number()?,
                        input.number()?,
                        input.number()?,
                    ])
                })?),
                kind => anyhow::bail!("KID save cell kind {kind}"),
            };
            surfaces.insert(
                id,
                Surface {
                    width,
                    height,
                    cells,
                },
            );
            if let Some(source) = input.option(|input| Ok((input.number()?, input.text()?)))? {
                sources.insert(id, source);
            }
        }
        let program = super::native::Program::load(input)?;
        let (groups, kept) = words.split_at(GROUPS);
        Ok(Self {
            groups: groups.try_into()?,
            kept: kept.try_into()?,
            timer,
            surfaces,
            sources,
            screen_mode,
            program,
        })
    }

    /// What rebuilds the pixels that can be rebuilt; the rest stay black.
    pub(super) fn replay(&self) -> Vec<SurfaceOp> {
        let mut out = Vec::new();
        for (id, surface) in &self.surfaces {
            out.push(match self.sources.get(id) {
                Some((archive, name)) => SurfaceOp::Load {
                    id: *id,
                    archive: *archive,
                    name: name.clone(),
                },
                None => SurfaceOp::Create {
                    id: *id,
                    width: surface.width,
                    height: surface.height,
                },
            });
        }
        out
    }
}
