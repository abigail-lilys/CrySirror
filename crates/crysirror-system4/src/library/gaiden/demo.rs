//! `DALKDemo`: the pictures before the title of DALK and its menu.
use super::super::{Answer, Canvas, Desk, Outcome, Stop, canvas::Mode, int, nothing, planes, word};
use anyhow::{Context, Result};
use crysirror_resource::legacy_stream::Mt19937_1998;
use std::sync::Arc;

const PICTURES: usize = 24;
const PARTICLE: usize = 12;
const LOGO: usize = 13;
const GROUND: usize = 14;
const SHADED: usize = 15;
const CIRCLE: usize = 16;
const WARNING: usize = 17;
const YES: usize = 18;
const NO: usize = 19;
/// Start and initialize, each as it is and chosen.
const CHOICES: [[usize; 2]; 2] = [[20, 21], [22, 23]];
const WHOLE: [i32; 4] = [0, 0, 640, 480];
const TITLE_TIME: u64 = 15_000;
/// How often a picture is drawn, in milliseconds.
const PACE: u64 = 16;

/// One change before the title: the next picture, a part of the screen (its
/// left edge; the strips are 40 wide), and the time.
#[derive(Clone, Copy)]
enum Step {
    Whole(usize, u32),
    Strip(usize, i32),
    Wait,
    Dark,
}
const STEPS: &[Step] = {
    use Step::{Dark, Strip, Wait, Whole};
    &[
        Whole(0, 1500),
        Wait,
        Whole(1, 1500),
        Strip(2, 585),
        Strip(2, 545),
        Strip(2, 505),
        Strip(2, 60),
        Strip(2, 20),
        Whole(0, 4000),
        Wait,
        Strip(3, 340),
        Strip(3, 300),
        Strip(3, 260),
        Whole(0, 3000),
        Whole(4, 3000),
        Strip(5, 190),
        Strip(5, 150),
        Strip(5, 110),
        Strip(5, 70),
        Strip(5, 30),
        Whole(0, 4000),
        Wait,
        Strip(6, 320),
        Strip(6, 280),
        Whole(0, 3000),
        Whole(7, 3000),
        Strip(8, 560),
        Strip(8, 520),
        Strip(8, 480),
        Strip(8, 440),
        Strip(8, 400),
        Whole(0, 4000),
        Wait,
        Strip(9, 360),
        Strip(9, 320),
        Strip(9, 280),
        Strip(9, 240),
        Whole(0, 3000),
        Whole(10, 3000),
        Strip(11, 580),
        Strip(11, 540),
        Strip(11, 60),
        Dark,
    ]
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage {
    Step(usize),
    Title,
    Menu { asking: bool, chosen: bool },
}
#[derive(Clone)]
struct Running {
    stage: Stage,
    since: u64,
    drawn: u64,
    screen: Arc<Canvas>,
    /// The left and the right button and Enter or the space bar, as they were.
    keys: [bool; 3],
}
#[derive(Default)]
pub(super) struct Demo {
    pictures: Option<Arc<Vec<Canvas>>>,
    particles: Vec<[i32; 3]>,
    turn: f32,
    running: Option<Running>,
}
/// The scene behind the title.
struct Title {
    pictures: Arc<Vec<Canvas>>,
    particles: Vec<[i32; 3]>,
    turn: f32,
}
impl Title {
    fn draw(&self, size: f32, logo: f32) -> Result<Canvas> {
        let mut out = Canvas::new([640, 480], [0, 0, 0, 255])?;
        let get = |i: usize| &self.pictures[i];
        let circle = get(CIRCLE);
        let (w, h) = (circle.width() as f32, circle.height() as f32);
        let (sin, cos) = (-self.turn).to_radians().sin_cos();
        let corner = |x: f32, y: f32| {
            let [px, py] = [(x - 0.5) * w * size, (y - 0.5) * h * size];
            [
                320. + px * cos - py * sin,
                240. + px * sin + py * cos,
                x * w,
                y * h,
            ]
        };
        out.corners(
            circle,
            [
                corner(0., 0.),
                corner(1., 0.),
                corner(1., 1.),
                corner(0., 1.),
            ],
            Mode::Color,
        );
        let rate = (logo.clamp(0., 1.) * 255.) as i32;
        let mut ground = get(GROUND).clone();
        ground.copy([0, 0], get(SHADED), get(SHADED).bounds(), Mode::Blend(rate));
        out.copy([0, 0], &ground, ground.bounds(), Mode::Screen);
        out.copy(
            [0, 0],
            get(LOGO),
            get(LOGO).bounds(),
            Mode::BlendAlpha { rate, bright: 255 },
        );
        let light = get(PARTICLE);
        for [x, y, _] in &self.particles {
            out.copy(
                [x - light.width() / 2, y - light.height() / 2],
                light,
                light.bounds(),
                Mode::Screen,
            );
        }
        Ok(out)
    }
}
impl Demo {
    pub(super) fn cancel(&mut self) {
        self.running = None;
    }
    pub(super) fn call(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "Init" => {
                let Some(file) = desk.asset_file("daDemo.alk")? else {
                    log::warn!("System4 DALKDemo: there is no daDemo.alk");
                    return int(0);
                };
                let members = super::super::dungeon::members(&file)?;
                let mut pictures = Vec::with_capacity(PICTURES);
                for i in 0..PICTURES {
                    let Some(file) = members.get(i).copied().flatten() else {
                        log::warn!("System4 DALKDemo: daDemo.alk has no picture {i}");
                        return int(0);
                    };
                    let Some(picture) = desk.decode(file)? else {
                        return int(0);
                    };
                    pictures.push(picture);
                }
                desk.bridge
                    .sact
                    .as_mut()
                    .context("the size of the screen is not known")?
                    .init(desk.owner, desk.host)?;
                let mut random = Mt19937_1998::new(word(&file, 8).unwrap_or(1));
                let mut draw = |most: u32| (random.next_u32() % most) as i32;
                self.particles = (0..30)
                    .map(|_| [draw(640), draw(480), 1 + draw(2)])
                    .collect();
                (self.pictures, self.turn) = (Some(Arc::new(pictures)), 0.);
                int(1)
            }
            "Release" => {
                *self = Self::default();
                nothing()
            }
            "Run" | "Run2" => {
                let Some(pictures) = self.pictures.clone() else {
                    return int(0);
                };
                let answer = self.run(desk, &pictures, name == "Run")?;
                int(answer)
            }
            _ => Ok(None),
        }
    }
    fn run(
        &mut self,
        desk: &mut Desk<'_>,
        pictures: &Arc<Vec<Canvas>>,
        whole: bool,
    ) -> Outcome<i32> {
        const MENU: Stage = Stage::Menu {
            asking: false,
            chosen: false,
        };
        let now = desk.host.now_ms();
        let Some(running) = self.running.clone() else {
            if whole {
                desk.sound("Music_Prepare", &[0, 1])?;
                desk.sound("Music_Play", &[0])?;
            }
            let screen = Arc::new(Canvas::new([640, 480], [0, 0, 0, 255])?);
            let stage = if whole { Stage::Step(0) } else { MENU };
            // Keys that are down at the start belong to what was before.
            self.running = Some(Running {
                stage,
                since: now,
                drawn: 0,
                screen,
                keys: [false; 3],
            });
            desk.over_again();
            return Err(Stop::Wait);
        };
        if now < running.drawn + PACE {
            return Err(Stop::Wait);
        }
        let past = now - running.since;
        let scene = Title {
            pictures: pictures.clone(),
            particles: self.particles.clone(),
            turn: self.turn,
        };
        let (stage, old) = (running.stage, running.screen.clone());
        let held = |code: i32| desk.bridge.input.key(code).is_ok_and(|v| v != 0);
        let keys = [held(1), held(2), held(13) || held(32)];
        let pointer = desk
            .host
            .input_observation(desk.owner)
            .ok()
            .and_then(|o| o.pointer)
            .unwrap_or([0; 2]);
        // The call may start again below; the time and the keys stay those of
        // the first start, since they went through the worker.
        let drawn = desk.work(move |_| {
            let (frame, new) = draw(stage, &scene, &old, past)?;
            Ok((frame, new.map(Arc::new), past, keys, pointer))
        })?;
        let (frame, new, past, keys, pointer) = drawn.as_ref();
        let (past, keys, pointer) = (*past, *keys, *pointer);
        let let_go = [0, 1, 2].map(|i| running.keys[i] && !keys[i]);
        let mut next = Running {
            drawn: now,
            keys,
            ..running.clone()
        };
        let mut answer = None;
        match running.stage {
            Stage::Step(_) | Stage::Title if let_go.contains(&true) => next.stage = MENU,
            Stage::Step(i) => {
                if let Some(new) = new {
                    next.screen = new.clone();
                    next.stage = if i + 1 < STEPS.len() {
                        Stage::Step(i + 1)
                    } else {
                        Stage::Title
                    };
                }
            }
            Stage::Title if past >= TITLE_TIME => next.stage = MENU,
            Stage::Title => {}
            Stage::Menu { asking, chosen } => {
                let on = if asking {
                    pointer[0] >= 320
                } else {
                    pointer[1] >= 430
                };
                if on != chosen {
                    play(desk, 451)?;
                }
                next.stage = Stage::Menu { asking, chosen: on };
                if let_go[0] {
                    play(desk, 454)?;
                    match (asking, on) {
                        (false, false) => answer = Some(1),
                        (true, false) => answer = Some(2),
                        _ => {
                            next.stage = Stage::Menu {
                                asking: !asking,
                                chosen: false,
                            }
                        }
                    }
                } else if let_go[1] && asking {
                    next.stage = MENU;
                }
            }
        }
        if matches!(running.stage, Stage::Step(_) | Stage::Title) && next.stage == MENU {
            desk.sound("Music_Unprepare", &[0])?;
        }
        super::show(desk, frame)?;
        if next.stage != running.stage {
            next.since = now;
        }
        if !matches!(running.stage, Stage::Step(_)) {
            self.turn -= 0.25;
            for [x, y, speed] in &mut self.particles {
                (*x, *y) = ((*x - *speed + 640) % 640, (*y + *speed) % 480);
            }
        }
        if let Some(answer) = answer {
            self.running = None;
            return Ok(answer);
        }
        self.running = Some(next);
        desk.over_again();
        Err(Stop::Wait)
    }
}
/// A sound of the menu; without it the menu goes on.
fn play(desk: &mut Desk<'_>, number: i32) -> Outcome<()> {
    const CHANNEL: i32 = 64_999;
    if desk.sound("Sound_Prepare", &[CHANNEL, number])? != 0 {
        desk.sound("Sound_Play", &[CHANNEL])?;
    }
    Ok(())
}
/// The picture to show, and what is left on the screen when a step is over.
fn draw(stage: Stage, scene: &Title, old: &Canvas, past: u64) -> Result<(Canvas, Option<Canvas>)> {
    let get = |i: usize| &scene.pictures[i];
    let step = match stage {
        Stage::Step(i) => STEPS[i],
        Stage::Title => {
            let t = past as f32 / 1000.;
            let mut out = scene.draw(1.75 - t * 0.05, (t - 5.) / 7.)?;
            if t < 5. {
                let whole = out.clone();
                out.copy([0, 0], &whole, WHOLE, Mode::Bright((t * 51.) as i32));
            }
            return Ok((out, None));
        }
        Stage::Menu { asking, chosen } => {
            let mut out = scene.draw(1., 1.)?;
            let mut lay = |number: usize, left: Option<i32>, low: i32| {
                let from = get(number);
                let left = left.unwrap_or((640 - from.width()) / 2);
                out.copy(
                    [left, low - from.height()],
                    from,
                    from.bounds(),
                    Mode::BLEND_ALPHA,
                );
            };
            if !asking {
                lay(CHOICES[0][usize::from(!chosen)], None, 412);
                lay(CHOICES[1][usize::from(chosen)], None, 473);
                return Ok((out, None));
            }
            let whole = out.clone();
            out.copy([0, 0], &whole, WHOLE, Mode::Gray { alpha: false });
            for (number, left) in [(WARNING, 0), if chosen { (NO, 330) } else { (YES, 223) }] {
                let from = get(number);
                out.copy(
                    [left, 480 - from.height()],
                    from,
                    from.bounds(),
                    Mode::BLEND_ALPHA,
                );
            }
            return Ok((out, None));
        }
    };
    let mut new = old.clone();
    let (kind, time) = match step {
        Step::Whole(number, time) => {
            new.copy([0, 0], get(number), WHOLE, Mode::Color);
            (1, time)
        }
        Step::Strip(number, left) => {
            new.copy([left, 0], get(number), [left, 0, 40, 480], Mode::Color);
            (12, 3000)
        }
        Step::Wait => (1, 1000),
        Step::Dark => {
            new.fill(WHOLE, [0, 0, 0, 255], Mode::Color);
            (1, 3000)
        }
    };
    let at = past as f32 / time as f32;
    let frame = planes::transition(kind, old, &new, at.min(1.));
    Ok((frame, (at >= 1.).then_some(new)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_fill_the_screen_and_the_menu_shows_the_choice() {
        let mut pictures = (0..PICTURES)
            .map(|i| Canvas::new([640, 480], [i as u8 * 10, 0, 0, 255]).unwrap())
            .collect::<Vec<_>>();
        for (i, size) in [
            (PARTICLE, [2, 2]),
            (20, [100, 20]),
            (21, [100, 20]),
            (22, [100, 20]),
            (23, [100, 20]),
        ] {
            pictures[i] = Canvas::new(size, [i as u8 * 10, 0, 0, 255]).unwrap();
        }
        for i in [LOGO, GROUND, SHADED] {
            pictures[i] = Canvas::new([640, 480], [0; 4]).unwrap();
        }
        let scene = Title {
            pictures: Arc::new(pictures),
            particles: vec![],
            turn: 0.,
        };
        let black = Canvas::new([640, 480], [0, 0, 0, 255]).unwrap();
        let red = |c: &Canvas, x, y| c.pixel(x, y).unwrap()[0];
        // The fourth step brings in a strip of the third picture from above.
        let (frame, new) = draw(Stage::Step(3), &scene, &black, 1500).unwrap();
        assert!(
            new.is_none()
                && red(&frame, 600, 0) == 20
                && red(&frame, 600, 479) == 0
                && red(&frame, 500, 0) == 0
        );
        let (_, new) = draw(Stage::Step(3), &scene, &black, 3000).unwrap();
        assert_eq!(
            [
                red(new.as_ref().unwrap(), 600, 479),
                red(new.as_ref().unwrap(), 630, 479)
            ],
            [20, 0]
        );
        assert_eq!(STEPS.len(), 43);
        let menu = |chosen| {
            draw(
                Stage::Menu {
                    asking: false,
                    chosen,
                },
                &scene,
                &black,
                0,
            )
            .unwrap()
            .0
        };
        assert_eq!(
            [red(&menu(false), 320, 400), red(&menu(false), 320, 460)],
            [210, 220]
        );
        assert_eq!(
            [red(&menu(true), 320, 400), red(&menu(true), 320, 460)],
            [200, 230]
        );
        // The circle comes out of the dark.
        let title = |past| {
            red(
                &draw(Stage::Title, &scene, &black, past).unwrap().0,
                320,
                240,
            )
        };
        assert_eq!([title(0), title(2500), title(14_999)], [0, 80, 160]);
    }
}
