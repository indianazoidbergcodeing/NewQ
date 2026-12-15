//! Override controls: master faders the operator grabs during a show, as
//! WATCHOUT's and disguise's masters and QLab's overrides. A level for each
//! audio output and one for all the sound; a brightness for each display and
//! one for all the picture; each with a mute (sound) or a black (picture).
//!
//! They multiply on top of every cue and are never cue edits: the show is
//! untouched, no step is made to undo, and they work in Show mode. They are
//! kept per run, in the engine (`Engine::masters`), not in the show: a show
//! opened (or a new one) starts with every master at its normal value, so a
//! sound pulled down for one evening is never saved into the next.
//!
//! Every change glides over `RAMP` from where it is, on each computer by its
//! own clock (R21: the network is a reference; nothing jumps at the primary).
//! A show network's followers take the primary's settings (`MasterNow`, in
//! the heartbeat and a message of their own) and glide there likewise.
//!
//! Pure: the engine ticks it (`tick`) and reads the multipliers
//! (`sound_gain`, `picture_level`); the app covers a display with black at
//! `1 - picture_level` (`app.rs`), the sound is multiplied into each voice.

use crate::remote::MasterRef;
use crate::show::{AudioOutputId, MIN_DB, OutputId, Show, db_to_gain};
use serde::{Deserialize, Serialize};

/// How long a change takes to glide there (seconds), on every computer alike.
pub const RAMP: f64 = 0.25;
/// The loudest a sound master goes (dB): a little above normal, as QLab's.
pub const MOST_DB: f32 = 10.0;
/// The quietest: silence (`show::MIN_DB`).
pub const LEAST_DB: f32 = MIN_DB;

/// Which master.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Master {
    /// All the sound, on every audio output.
    Sound,
    /// All the picture, on every display.
    Picture,
    /// One audio output's sound.
    Output(AudioOutputId),
    /// One display's picture.
    Display(OutputId),
}

impl Master {
    /// A sound master (its level is in dB), else a picture's (0 to 1).
    pub fn is_sound(self) -> bool {
        matches!(self, Master::Sound | Master::Output(_))
    }

    /// Its normal setting: 0 dB, or full brightness; never muted or black.
    pub fn normal(self) -> Fader {
        Fader {
            level: if self.is_sound() { 0.0 } else { 1.0 },
            off: false,
        }
    }

    /// The least and most its level may be (constants: a clamp to them
    /// never panics).
    pub fn limits(self) -> (f32, f32) {
        if self.is_sound() {
            (LEAST_DB, MOST_DB)
        } else {
            (0.0, 1.0)
        }
    }

    /// `v` within its limits; None for a number that isn't one.
    pub fn bounded(self, v: f32) -> Option<f32> {
        if !v.is_finite() {
            return None;
        }
        let (lo, hi) = self.limits();
        Some(v.max(lo).min(hi))
    }

    /// The show has it (always, for the sound's and the picture's).
    pub fn in_show(self, show: &Show) -> bool {
        match self {
            Master::Sound | Master::Picture => true,
            Master::Output(id) => show.audio_outputs.iter().any(|o| o.id == id),
            Master::Display(id) => show.outputs.iter().any(|o| o.id == id),
        }
    }

    /// Its name for the operator: "Sound", "Picture", the output's or the
    /// display's name.
    pub fn name(self, show: &Show) -> String {
        match self {
            Master::Sound => "Sound".into(),
            Master::Picture => "Picture".into(),
            Master::Output(id) => show
                .audio_outputs
                .iter()
                .find(|o| o.id == id)
                .map_or_else(|| "An audio output".into(), |o| o.name.clone()),
            Master::Display(id) => show
                .outputs
                .iter()
                .find(|o| o.id == id)
                .map_or_else(|| "A display".into(), |o| o.name.clone()),
        }
    }
}

/// A master's setting: its level (dB for sound, 0 to 1 for a picture's
/// brightness) and whether it is muted (sound) or black (picture).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fader {
    pub level: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
}

impl Fader {
    /// What it multiplies by (a gain, or a brightness), muted or black 0.
    pub fn multiplier(self, sound: bool) -> f32 {
        if self.off || !self.level.is_finite() {
            0.0
        } else if sound {
            db_to_gain(self.level)
        } else {
            self.level.clamp(0.0, 1.0)
        }
    }

    /// In words for the status bar and the panel: "-12 dB", "muted", "40 %",
    /// "black".
    pub fn words(self, sound: bool) -> String {
        match (self.off, sound) {
            (true, true) => "muted".into(),
            (true, false) => "black".into(),
            (false, true) if self.level <= LEAST_DB => "silent".into(),
            (false, true) => format!("{:+.1} dB", self.level),
            (false, false) => format!("{:.0} %", self.level * 100.0),
        }
    }
}

/// A master as the network carries it: its setting (not where its glide is:
/// each computer glides there by its own clock).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MasterNow {
    pub master: Master,
    #[serde(flatten)]
    pub fader: Fader,
}

/// Where a master's multiplier is on its way to its setting's.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Glide {
    now: f32,
    from: f32,
    to: f32,
    /// Seconds since it set off.
    t: f64,
}

impl Glide {
    fn at(v: f32) -> Glide {
        Glide {
            now: v,
            from: v,
            to: v,
            t: RAMP,
        }
    }

    fn settled(&self) -> bool {
        self.t >= RAMP
    }

    fn toward(&mut self, to: f32) {
        if to != self.to {
            self.from = self.now;
            self.to = to;
            self.t = 0.0;
        }
    }

    /// On by `dt`; whether it moved.
    fn step(&mut self, dt: f64) -> bool {
        if self.settled() {
            return false;
        }
        self.t = (self.t + dt).min(RAMP);
        let k = (self.t / RAMP) as f32;
        let was = self.now;
        self.now = if self.settled() {
            self.to
        } else {
            self.from + (self.to - self.from) * k
        };
        self.now != was
    }
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    master: Master,
    fader: Fader,
    glide: Glide,
}

/// Every master that isn't at its normal setting, or is still gliding back
/// to it (one at normal and still is let go).
#[derive(Clone, Debug, Default)]
pub struct Masters {
    entries: Vec<Entry>,
    /// Bumped at every change of a setting (the network sends then).
    mark: u64,
    /// Some multiplier moved since `take_moving` last looked (so the picture
    /// where it ended is drawn).
    moved: bool,
}

impl Masters {
    fn entry(&self, m: Master) -> Option<&Entry> {
        self.entries.iter().find(|e| e.master == m)
    }

    /// Its setting (normal when never moved).
    pub fn fader(&self, m: Master) -> Fader {
        self.entry(m).map_or_else(|| m.normal(), |e| e.fader)
    }

    /// Set `m`'s level and/or its mute or black (None: as it is). The level
    /// is kept within its limits; a level that isn't a number changes
    /// nothing. Whether the setting changed.
    pub fn set(&mut self, m: Master, level: Option<f32>, off: Option<bool>) -> bool {
        let was = self.fader(m);
        let mut f = was;
        if let Some(l) = level {
            match m.bounded(l) {
                Some(l) => f.level = l,
                None => return false,
            }
        }
        if let Some(o) = off {
            f.off = o;
        }
        if f == was {
            return false;
        }
        let to = f.multiplier(m.is_sound());
        match self.entries.iter_mut().find(|e| e.master == m) {
            Some(e) => {
                e.fader = f;
                e.glide.toward(to);
            }
            None => {
                let mut glide = Glide::at(was.multiplier(m.is_sound()));
                glide.toward(to);
                self.entries.push(Entry {
                    master: m,
                    fader: f,
                    glide,
                });
            }
        }
        self.mark += 1;
        true
    }

    /// Put `m` back to normal (the panel's ↺, a double-click).
    pub fn reset(&mut self, m: Master) -> bool {
        let n = m.normal();
        self.set(m, Some(n.level), Some(n.off))
    }

    /// Every master straight to normal, nothing gliding (a show opened).
    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.mark += 1;
        }
        self.entries.clear();
        self.moved = false;
    }

    /// Move every glide on by `dt` seconds (real time: a paused show's
    /// masters move too). A master of a display or audio output the show
    /// hasn't got (Test Mode's show in its place, a follower's show not come
    /// yet) is kept, and acts again when it is back; only the warning leaves
    /// it out (`warning`).
    pub fn tick(&mut self, dt: f64) {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        for e in &mut self.entries {
            self.moved |= e.glide.step(dt);
        }
        self.entries
            .retain(|e| !(e.glide.settled() && e.fader == e.master.normal()));
    }

    /// A glide is under way, or one moved since the last ask (however many
    /// glide steps came between, so where it ended is drawn): the outputs
    /// are drawn again and the loop keeps ticking.
    pub fn take_moving(&mut self) -> bool {
        std::mem::take(&mut self.moved) || self.gliding()
    }

    /// A glide is under way.
    pub fn gliding(&self) -> bool {
        self.entries.iter().any(|e| !e.glide.settled())
    }

    /// Some sound master is away from normal or gliding.
    pub fn moves_sound(&self) -> bool {
        self.entries.iter().any(|e| e.master.is_sound())
    }

    /// What `m` multiplies by now, on its way.
    pub fn now(&self, m: Master) -> f32 {
        self.entry(m).map_or(1.0, |e| e.glide.now)
    }

    /// The gain on a sound played on audio output `output` (None: the show
    /// has none, the default device): the sound master's times the output's.
    pub fn sound_gain(&self, output: Option<AudioOutputId>) -> f32 {
        self.now(Master::Sound) * output.map_or(1.0, |o| self.now(Master::Output(o)))
    }

    /// How bright display `display` is drawn: the picture master's times the
    /// display's, times the display it shows part of (`source`, when it is
    /// a sub display) — dimming a picture dims its parts too.
    pub fn picture_level(&self, display: OutputId, source: OutputId) -> f32 {
        let part = if source == display {
            1.0
        } else {
            self.now(Master::Display(source))
        };
        (self.now(Master::Picture) * self.now(Master::Display(display)) * part).clamp(0.0, 1.0)
    }

    /// The masters set away from normal (by their setting, not where their
    /// glide is): what the status bar warns of.
    pub fn away(&self) -> Vec<MasterNow> {
        self.entries
            .iter()
            .filter(|e| e.fader != e.master.normal())
            .map(|e| MasterNow {
                master: e.master,
                fader: e.fader,
            })
            .collect()
    }

    /// Bumped at every change of a setting.
    pub fn mark(&self) -> u64 {
        self.mark
    }

    /// Take a primary's settings: each listed is set, each not listed goes
    /// back to normal (each gliding there).
    pub fn follow(&mut self, list: &[MasterNow]) {
        let gone: Vec<Master> = self
            .entries
            .iter()
            .map(|e| e.master)
            .filter(|m| !list.iter().any(|n| n.master == *m))
            .collect();
        for m in gone {
            self.reset(m);
        }
        for n in list {
            self.set(n.master, Some(n.fader.level), Some(n.fader.off));
        }
    }
}

/// The master a remote names: an audio output or a display by its place in
/// the show's list from 1 (a display called "2" is reached by its place
/// first), else by its name (any case; `_` for a space, as an OSC address
/// can't hold one).
pub fn find(show: &Show, which: &MasterRef) -> Result<Master, String> {
    fn pick<T>(
        list: &[T],
        name: impl Fn(&T) -> &str,
        named: &str,
        what: &str,
    ) -> Result<usize, String> {
        // A place in the list first (as the README says), then the name as
        // written, then trimmed, then with `_` for a space.
        let n = named.trim();
        let by_name = |s: &str| list.iter().position(|o| name(o).eq_ignore_ascii_case(s));
        n.parse::<usize>()
            .ok()
            .filter(|k| (1..=list.len()).contains(k))
            .map(|k| k - 1)
            .or_else(|| by_name(named))
            .or_else(|| by_name(n))
            .or_else(|| by_name(&n.replace('_', " ")))
            .ok_or_else(|| format!("there is no {what} {n:?}"))
    }
    Ok(match which {
        MasterRef::Sound => Master::Sound,
        MasterRef::Picture => Master::Picture,
        MasterRef::Output(n) => {
            let i = pick(&show.audio_outputs, |o| &o.name, n, "audio output")?;
            Master::Output(show.audio_outputs[i].id)
        }
        MasterRef::Display(n) => {
            let i = pick(&show.outputs, |o| &o.name, n, "display")?;
            Master::Display(show.outputs[i].id)
        }
    })
}

/// The status bar's warning while any master is away from normal: one
/// short line ("Overrides: Sound -12.0 dB") and the whole list for the hover,
/// which points at the panel (`panel`, made by `settings::MenuItem::path`).
/// None when all are normal.
pub fn warning(show: &Show, away: &[MasterNow], panel: &str) -> Option<(String, String)> {
    let away: Vec<MasterNow> = away
        .iter()
        .filter(|n| n.master.in_show(show))
        .copied()
        .collect();
    let first = away.first()?;
    let say = |n: &MasterNow| {
        format!(
            "{} {}",
            n.master.name(show),
            n.fader.words(n.master.is_sound())
        )
    };
    let short = if away.len() == 1 {
        format!("Overrides: {}", say(first))
    } else {
        format!("Overrides: {} masters not at normal", away.len())
    };
    let full = format!(
        "Not at normal: {}. They multiply on top of every cue until put back ({panel}).",
        away.iter().map(say).collect::<Vec<_>>().join(", ")
    );
    Some((short, full))
}

#[cfg(test)]
#[path = "masters_tests.rs"]
mod tests;
