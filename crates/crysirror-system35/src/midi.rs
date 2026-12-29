//! Standard MIDI files with the jump commands System 3.x hides in them.
//!
//! A script can set flags and variables that the running tune tests, so the
//! tune is sequenced here and only channel messages go to the synthesizer.
//! The commands are registered parameters 100/n: 0 label, 1 jump, 2 set flag,
//! 3 jump if a flag is one, 4 set variable, 5 count a variable down and jump.

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Message(Vec<u8>),
    Tempo(u32),
    Command(u8, u8, u8),
}

#[derive(Default)]
pub(crate) struct Tune {
    division: u32,
    events: Vec<(u32, Event)>,
    labels: Vec<Option<usize>>,
}

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = b;
        Some(a)
    }
    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn length(&mut self) -> Option<u32> {
        let mut v = 0u32;
        loop {
            let c = self.byte()?;
            v = v << 7 | u32::from(c & 0x7f);
            if c & 0x80 == 0 {
                return Some(v);
            }
        }
    }
}

fn read_track(data: &[u8]) -> Vec<(u32, Event)> {
    let mut b = Bytes(data);
    let mut out = Vec::new();
    let (mut time, mut status) = (0u32, 0u8);
    let mut read = || -> Option<bool> {
        time = time.saturating_add(b.length()?);
        let first = b.byte()?;
        let mut data1 = None;
        if first & 0x80 != 0 {
            status = first;
        } else {
            data1 = Some(first);
        }
        match status {
            0x80..=0xef => {
                let one = match data1 {
                    Some(c) => c,
                    None => b.byte()?,
                };
                let mut m = vec![status, one];
                if !(0xc0..0xe0).contains(&status) {
                    m.push(b.byte()?);
                }
                out.push((time, Event::Message(m)));
            }
            0xff => {
                let kind = b.byte()?;
                let n = b.length()? as usize;
                let body = b.take(n)?;
                match (kind, body) {
                    (0x2f, _) => return Some(false),
                    (0x51, [x, y, z]) => {
                        out.push((time, Event::Tempo(u32::from_be_bytes([0, *x, *y, *z]))))
                    }
                    _ => {}
                }
            }
            0xf0 | 0xf7 => {
                let n = b.length()? as usize;
                let body = b.take(n)?;
                if status == 0xf0 {
                    let mut m = vec![0xf0];
                    m.extend_from_slice(body);
                    out.push((time, Event::Message(m)));
                }
            }
            _ => {}
        }
        Some(true)
    };
    while read() == Some(true) {}
    out
}

/// Turn six controller messages in a row into one command.
fn fold_commands(events: Vec<(u32, Event)>) -> Vec<(u32, Event)> {
    let control = |e: &Event| match e {
        Event::Message(m) if m[0] & 0xf0 == 0xb0 => Some((m[1], m[2])),
        _ => None,
    };
    let (mut out, mut i) = (Vec::with_capacity(events.len()), 0);
    while i < events.len() {
        if let Some(six) = events.get(i..i + 6) {
            let c: Vec<_> = six.iter().map_while(|e| control(&e.1)).collect();
            if let [
                (0x65, 0x64),
                (0x64, what),
                (0x06, a),
                (0x26, b),
                (0x65, 0x7f),
                (0x64, 0x7f),
            ] = c[..]
            {
                out.push((six[0].0, Event::Command(what, a, b)));
                i += 6;
                continue;
            }
        }
        out.push(events[i].clone());
        i += 1;
    }
    out
}

impl Tune {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut b = Bytes(data);
        let mut tag = b.take(4)?;
        if tag == b"RIFF" {
            b.take(16)?;
            tag = b.take(4)?;
        }
        if tag != b"MThd" {
            return None;
        }
        let n = u32::from_be_bytes(b.take(4)?.try_into().ok()?) as usize;
        let head = b.take(n)?;
        let word = |i: usize| head.get(i..i + 2).map(|w| u16::from_be_bytes([w[0], w[1]]));
        let division = u32::from(word(4)?);
        let mut events = Vec::new();
        while let Some(tag) = b.take(4) {
            let Some(n) = b
                .take(4)
                .map(|n| u32::from_be_bytes([n[0], n[1], n[2], n[3]]) as usize)
            else {
                break;
            };
            let body = b.take(n.min(b.0.len())).unwrap_or(&[]);
            if tag == b"MTrk" {
                events.extend(fold_commands(read_track(body)));
            }
        }
        events.sort_by_key(|e| e.0);
        let mut labels = vec![None; 128];
        for (i, (_, e)) in events.iter().enumerate() {
            if let Event::Command(0, label, _) = e {
                labels[usize::from(*label) & 127] = Some(i);
            }
        }
        // A negative value would mean video frames, which no title uses.
        let division = if division == 0 || division & 0x8000 != 0 {
            480
        } else {
            division
        };
        (!events.is_empty()).then_some(Self {
            division,
            events,
            labels,
        })
    }
}

/// A running tune.
pub(crate) struct Player {
    tune: Tune,
    at: usize,
    tick: u32,
    tempo: u32,
    /// Host time of the current tick, in microseconds.
    due: u64,
    /// Passes left, or none for ever.
    passes: Option<u32>,
    pub paused_at: Option<u64>,
}

pub(crate) struct Flags {
    pub flags: [u8; 128],
    pub values: [u8; 128],
}

impl Default for Flags {
    fn default() -> Self {
        Self {
            flags: [0; 128],
            values: [0; 128],
        }
    }
}

pub(crate) fn silence() -> Vec<Vec<u8>> {
    (0..16).map(|c| vec![0xb0 + c, 0x7b, 0]).collect()
}
pub(crate) fn reset() -> Vec<Vec<u8>> {
    (0..16)
        .flat_map(|c| [vec![0xb0 + c, 0x78, 0], vec![0xb0 + c, 0x79, 0]])
        .collect()
}

impl Player {
    pub fn new(tune: Tune, passes: Option<u32>, now_ms: u64) -> Self {
        Self {
            tune,
            at: 0,
            tick: 0,
            tempo: 500_000,
            due: now_ms * 1000,
            passes,
            paused_at: None,
        }
    }

    /// Messages due by now. False when the tune is over.
    pub fn advance(&mut self, now_ms: u64, flags: &mut Flags, out: &mut Vec<Vec<u8>>) -> bool {
        let now = now_ms * 1000;
        // A tune that only jumps must not hold the host.
        for _ in 0..4096 {
            let Some((time, event)) = self.tune.events.get(self.at) else {
                match &mut self.passes {
                    Some(n) if *n <= 1 => return false,
                    Some(n) => *n -= 1,
                    None => {}
                }
                out.extend(silence());
                (self.at, self.tick, self.tempo) = (0, 0, 500_000);
                self.due = self.due.max(now.saturating_sub(20_000));
                continue;
            };
            let time = *time;
            if time > self.tick {
                let wait = u64::from(time - self.tick) * u64::from(self.tempo)
                    / u64::from(self.tune.division);
                if self.due + wait > now {
                    return true;
                }
                self.due += wait;
                self.tick = time;
            }
            let mut jump = None;
            match event {
                Event::Message(m) => out.push(m.clone()),
                Event::Tempo(t) => self.tempo = (*t).max(1),
                &Event::Command(what, a, b) => {
                    let (a, b) = (usize::from(a) & 127, b & 127);
                    match what {
                        1 => jump = Some(a),
                        2 => flags.flags[a] = b,
                        3 if flags.flags[a] == 1 => jump = Some(b.into()),
                        4 => flags.values[a] = b,
                        5 => {
                            flags.values[a] = flags.values[a].wrapping_sub(1);
                            if flags.values[a] == 0 {
                                jump = Some(b.into());
                            }
                        }
                        _ => {}
                    }
                }
            }
            self.at += 1;
            if let Some(to) = jump.and_then(|l| self.tune.labels[l]) {
                out.extend(silence());
                self.at = to;
                self.tick = self.tune.events[to].0;
            }
        }
        true
    }
    pub fn pause(&mut self, now_ms: u64) {
        self.paused_at.get_or_insert(now_ms);
    }
    pub fn resume(&mut self, now_ms: u64) -> u64 {
        let gap = self.paused_at.take().map_or(0, |at| now_ms - at);
        self.due += gap * 1000;
        gap
    }
}
