//! The ceiling part of Test Mode: how much can this computer play? It steps
//! the load up (more layers of video of one kind, or more sounds at once),
//! holding each step long enough to judge, until frames are late or dropped,
//! decoding falls behind or the main loop stalls, then steps back between the
//! last good step and the first bad one to find where it gives way.
//!
//! Everything here is pure, driven by the caller's clock (seconds as plain
//! `f64`) and by the numbers each step collected, so the tests drive it with
//! a clock of their own and made-up numbers: the `Stepper` (which step next,
//! when one has been judged long enough, the search back), `judge` (a step's
//! numbers to passed or failed, with the reasons in words), the words of the
//! result, `ceiling.csv`, and the estimate of the show's own heaviest moment
//! (`moments`) with the margin warning (`margin`). `ceiling_run` plays it.

use super::analysis::{Finding, Severity};
use std::collections::HashMap;
use std::path::Path;

/// The whole part takes at most this long, making its clips included.
pub const TIME_LIMIT_SECS: f64 = 600.0;
/// Making the clips may take this much of it at most; what isn't made by
/// then is left out and said.
pub const PREP_LIMIT_SECS: f64 = 240.0;
/// A step whose layers aren't all playing after this long fails.
pub const READY_LIMIT: f64 = 20.0;
/// Seconds after every layer has a frame that are not counted: decoders
/// that just started, and the step before going away.
pub const SETTLE: f64 = 3.0;
/// Seconds measured in each step.
pub const HOLD: f64 = 6.0;
/// A step that is clearly failing may end after this much measuring.
pub const EARLY_AFTER: f64 = 2.0;
/// Less measuring than this is no judgement (the time ran out, or it was stopped).
pub const MIN_JUDGED: f64 = 2.0;
/// What a step is reckoned to take, to decide whether another fits.
pub const STEP_SECS: f64 = 4.0 + SETTLE + HOLD;
/// At most this many kinds of load (the time is shared between them).
pub const MOST_FAMILIES: usize = 7;
/// The most layers of 1080p video a step plays, and of 4K.
pub const MOST_HD: u32 = 16;
pub const MOST_UHD: u32 = 8;
/// The most sounds a step plays at once (each of `AUDIO_CHANNELS`).
pub const MOST_SOUNDS: u32 = 32;
/// The channels of the sound the test plays.
pub const AUDIO_CHANNELS: u32 = 8;

/// A step fails when more than this many thousandths of a display's new
/// pictures were late (`render::shown_totals`), at least `LATE_LEAST` of them.
pub const LATE_PERMILLE: u64 = 20;
pub const LATE_LEAST: u64 = 3;
/// ...or more than this many thousandths of the frames the engine took
/// were passed over (dropped: the frame after them was due already).
pub const DROP_PERMILLE: u64 = 20;
/// ...or decoding was behind (`media::video::Keeping`) in more than this many
/// thousandths of its looks, or once by more than `LAG_LIMIT_MS`.
pub const BEHIND_PERMILLE: u64 = 50;
pub const LAG_LIMIT_MS: f64 = 250.0;
/// ...or the main loop went this long between two looks (or a stall was noted).
pub const GAP_LIMIT_MS: f64 = 250.0;
/// ...or the sound's mixing took more than this many thousandths of its time.
pub const AUDIO_LOAD_LIMIT: u32 = 900;
/// Under this share of the ceiling the show's heaviest moment has room;
/// over it, it is near.
pub const NEAR: f64 = 0.8;

/// The size of a clip, as the steps play it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Size {
    /// 1920x1080 (and anything up to about that many pixels).
    Hd,
    /// 3840x2160 (anything bigger than about 1080p).
    Uhd,
}

impl Size {
    pub fn dims(self) -> (u32, u32) {
        match self {
            Size::Hd => (1920, 1080),
            Size::Uhd => (3840, 2160),
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Size::Hd => "1080p",
            Size::Uhd => "4K",
        }
    }

    /// The size class a picture of `w` x `h` is judged by: up to a little
    /// more than 1080p's pixels is 1080p, anything bigger is 4K.
    pub fn of(w: u32, h: u32) -> Size {
        if u64::from(w) * u64::from(h) <= 1920 * 1200 * 6 / 5 {
            Size::Hd
        } else {
            Size::Uhd
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Size::Hd => "1080p",
            Size::Uhd => "4k",
        }
    }
}

/// A video codec as people call it, from FFmpeg's name for it.
pub fn codec_words(codec: &str) -> String {
    match codec {
        "h264" => "H.264".into(),
        "hevc" => "H.265".into(),
        "hap" => "Hap".into(),
        "prores" => "ProRes".into(),
        "dnxhd" => "DNxHD".into(),
        "notchlc" => "NotchLC".into(),
        "vp8" => "VP8".into(),
        "vp9" => "VP9".into(),
        "av1" => "AV1".into(),
        "mpeg4" => "MPEG-4".into(),
        "mpeg2video" => "MPEG-2".into(),
        "mjpeg" => "Motion JPEG".into(),
        "png" | "qtrle" => "lossless (PNG/QuickTime)".into(),
        other => other.to_uppercase(),
    }
}

/// One kind of load the steps add more of.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Load {
    /// Layers of one clip (FFmpeg's codec name) at one size.
    Video { codec: String, size: Size },
    /// Sounds of `per` channels each, playing at once.
    Audio { per: u32 },
}

impl Load {
    /// "6 layers of 1080p H.264", "48 sound channels (6 sounds of 8)".
    pub fn words(&self, n: u32) -> String {
        match self {
            Load::Video { codec, size } => format!(
                "{n} layer{} of {} {}",
                plural(n),
                size.words(),
                codec_words(codec)
            ),
            Load::Audio { per } => format!(
                "{} sound channels ({n} sound{} of {per})",
                n * per,
                plural(n)
            ),
        }
    }

    /// What it is, without a number: "1080p H.264", "sound".
    pub fn name(&self) -> String {
        match self {
            Load::Video { codec, size } => format!("{} {}", size.words(), codec_words(codec)),
            Load::Audio { .. } => "sound".into(),
        }
    }

    /// Its name in the csv: "1080p-h264", "audio-8ch".
    pub fn slug(&self) -> String {
        match self {
            Load::Video { codec, size } => format!("{}-{codec}", size.slug()),
            Load::Audio { per } => format!("audio-{per}ch"),
        }
    }

    pub fn is_audio(&self) -> bool {
        matches!(self, Load::Audio { .. })
    }

    /// The most a step plays of it.
    pub fn most(&self) -> u32 {
        match self {
            Load::Video { size: Size::Hd, .. } => MOST_HD,
            Load::Video {
                size: Size::Uhd, ..
            } => MOST_UHD,
            Load::Audio { .. } => MOST_SOUNDS,
        }
    }

    /// The order they are tried in: 1080p before 4K, H.264 then Hap then the
    /// show's own, sound last.
    fn order(&self) -> (u8, u8, String) {
        match self {
            Load::Video { codec, size } => (
                *size as u8,
                match codec.as_str() {
                    "h264" => 0,
                    "hap" => 1,
                    _ => 2,
                },
                codec.clone(),
            ),
            Load::Audio { .. } => (9, 0, String::new()),
        }
    }
}

fn plural(n: u32) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// The kinds of load to step through, in order, at most `MOST_FAMILIES`
/// (the show's own codecs are the ones left out first).
pub fn families(mut made: Vec<Load>) -> Vec<Load> {
    made.sort_by_key(Load::order);
    made.dedup();
    while made.len() > MOST_FAMILIES {
        match made.iter().rposition(
            |l| matches!(l, Load::Video { codec, .. } if codec != "h264" && codec != "hap"),
        ) {
            Some(i) => {
                made.remove(i);
            }
            None => {
                made.truncate(MOST_FAMILIES);
            }
        }
    }
    made
}

// ----- One step's numbers and the judge ---------------------------------------

/// What one step collected over its measured seconds (counts are what changed
/// in them).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StepStats {
    /// Every layer (or sound) was playing.
    pub ready: bool,
    /// How long they took to all be playing.
    pub ready_secs: f64,
    pub measured_secs: f64,
    /// The displays' new pictures, and of them the late ones (`render::shown_totals`).
    pub pictures: u64,
    pub seen_late: u64,
    /// The video frames the engine showed, and those it passed over.
    pub frames_shown: u64,
    pub frames_dropped: u64,
    /// The engine's looks at a playing clip, and those that found its decoding behind.
    pub looks: u64,
    pub behind: u64,
    pub worst_lag_ms: f64,
    /// Stalls of the main loop noted (`crumbs::stall_count`), and the longest
    /// time between two of the test's looks.
    pub stalls: u32,
    pub longest_gap_ms: f64,
    /// The sound devices' dropouts, and the most of its time the mixing took
    /// (thousandths; None when the device doesn't say).
    pub audio_errors: u64,
    pub audio_load: Option<u32>,
    /// What the engine reported going wrong (a clip that failed).
    pub problems: Vec<String>,
    /// NewQ's memory went over Test Mode's limit.
    pub memory_over: bool,
    /// The time ran out before the step was done: not being ready yet is
    /// then no failure, only no judgement.
    pub cut_short: bool,
}

/// What a step came to.
#[derive(Clone, Debug, PartialEq)]
pub struct StepVerdict {
    pub passed: bool,
    /// Measured long enough to say (else neither passed nor failed: the time
    /// ran out or the test was stopped).
    pub judged: bool,
    /// Why it failed, each in words ("frames were late on a display (…)").
    pub reasons: Vec<String>,
    pub stats: StepStats,
}

impl StepVerdict {
    /// "frames were late on a display (…)", "it kept up".
    pub fn why(&self) -> String {
        if !self.judged {
            "it wasn't measured long enough to say".into()
        } else if self.reasons.is_empty() {
            "it kept up".into()
        } else {
            join_and(&self.reasons)
        }
    }

    /// " (7 dropped frames)" for a step that passed with a few, else "".
    pub fn aside(&self) -> String {
        match self.stats.frames_dropped {
            0 => String::new(),
            1 => " (1 dropped frame)".into(),
            n => format!(" ({n} dropped frames)"),
        }
    }
}

fn permille(part: u64, whole: u64) -> u64 {
    part.saturating_mul(1000) / whole.max(1)
}

fn pct(part: u64, whole: u64) -> String {
    format!("{:.1}%", part as f64 * 100.0 / whole.max(1) as f64)
}

/// A step's numbers, judged: passed, or failed with the reasons.
pub fn judge(s: &StepStats, audio: bool) -> StepVerdict {
    let mut reasons = Vec::new();
    // (Not ready because the engine said why: that is the reason. Not ready
    // when the time ran out: nothing is known.)
    if !s.ready && s.problems.is_empty() && !s.cut_short {
        reasons.push(format!(
            "the {} weren't all playing after {:.0} s",
            if audio { "sounds" } else { "layers" },
            s.ready_secs
        ));
    }
    if s.memory_over {
        reasons.push("NewQ's memory went over Test Mode's limit".into());
    }
    if let Some(p) = s.problems.first() {
        reasons.push(format!("the engine said: {}", p.trim_end_matches('.')));
    }
    if s.pictures >= 30
        && s.seen_late >= LATE_LEAST
        && permille(s.seen_late, s.pictures) > LATE_PERMILLE
    {
        reasons.push(format!(
            "frames were late on a display ({} of {} new pictures, {})",
            s.seen_late,
            s.pictures,
            pct(s.seen_late, s.pictures)
        ));
    }
    let taken = s.frames_shown + s.frames_dropped;
    if taken >= 30 && permille(s.frames_dropped, taken) > DROP_PERMILLE {
        reasons.push(format!(
            "frames were dropped ({} of {}, {})",
            s.frames_dropped,
            taken,
            pct(s.frames_dropped, taken)
        ));
    }
    if (s.looks >= 20 && permille(s.behind, s.looks) > BEHIND_PERMILLE)
        || s.worst_lag_ms > LAG_LIMIT_MS
    {
        reasons.push(format!(
            "decoding fell behind (up to {:.0} ms late)",
            s.worst_lag_ms
        ));
    }
    if s.stalls > 0 || s.longest_gap_ms > GAP_LIMIT_MS {
        reasons.push(format!(
            "the main loop stalled (the longest {:.0} ms)",
            s.longest_gap_ms
        ));
    }
    if s.audio_errors > 0 {
        reasons.push(format!(
            "the sound dropped out {} time{}",
            s.audio_errors,
            if s.audio_errors == 1 { "" } else { "s" }
        ));
    }
    if let Some(load) = s.audio_load.filter(|l| *l > AUDIO_LOAD_LIMIT) {
        reasons.push(format!("mixing the sound took {}% of its time", load / 10));
    }
    // Too little measured to say it kept up (a failure already seen stands).
    let judged = !reasons.is_empty() || s.measured_secs >= MIN_JUDGED;
    StepVerdict {
        passed: judged && reasons.is_empty(),
        judged,
        reasons,
        stats: s.clone(),
    }
}

/// Whether a step part way through is already plainly failing, so it can
/// end early (`EARLY_AFTER`): far behind, stalling, or broken.
pub fn clearly_failing(s: &StepStats) -> bool {
    s.worst_lag_ms > 4.0 * LAG_LIMIT_MS
        || s.stalls >= 2
        || s.longest_gap_ms > 4.0 * GAP_LIMIT_MS
        || s.memory_over
        || !s.problems.is_empty()
        || s.audio_errors >= 3
}

// ----- The stepper -------------------------------------------------------------

/// How a kind of load's steps came out.
#[derive(Clone, Debug, PartialEq)]
pub enum FamilyEnd {
    /// The last good step and the first bad one are next to each other.
    Found,
    /// It kept up with the most the test plays.
    NeverFailed,
    /// Even one layer (or sound) was too much.
    FailedFirst,
    /// Its share of the time ran out first.
    OutOfTime,
    /// The test was stopped during it.
    Stopped,
    /// It was never tried (the time ran out, or the test stopped, before it).
    NotReached,
}

/// A kind of load's result.
#[derive(Clone, Debug, PartialEq)]
pub struct FamilyResult {
    pub load: Load,
    /// The most it kept up with, and that step's verdict.
    pub good: Option<(u32, StepVerdict)>,
    /// The least it didn't, and why.
    pub bad: Option<(u32, StepVerdict)>,
    pub end: FamilyEnd,
}

impl FamilyResult {
    fn new(load: Load) -> FamilyResult {
        FamilyResult {
            load,
            good: None,
            bad: None,
            end: FamilyEnd::NotReached,
        }
    }

    /// Not even one could be started (a clip the engine refused, no sound
    /// device): nothing was learnt about how much this computer plays.
    pub fn unplayable(&self) -> bool {
        self.end == FamilyEnd::FailedFirst
            && self
                .bad
                .as_ref()
                .is_some_and(|(_, v)| !v.stats.ready && !v.stats.problems.is_empty())
    }

    /// The most this computer is known to keep up with (0: not even one),
    /// and whether that is the ceiling (false: it is at least that, as when
    /// it never failed, or the time ran out with steps between the last
    /// good and the first bad untried); None when nothing was learnt.
    pub fn ceiling(&self) -> Option<(u32, bool)> {
        let kept = self.good.as_ref().map_or(0, |g| g.0);
        if self.unplayable() {
            return None;
        }
        match self.end {
            FamilyEnd::NotReached => None,
            FamilyEnd::NeverFailed => Some((kept, false)),
            _ if self.bad.is_none() && self.good.is_none() => None,
            _ => Some((kept, self.bad.as_ref().is_some_and(|b| b.0 <= kept + 1))),
        }
    }
}

/// One step judged, for the csv and the report.
#[derive(Clone, Debug, PartialEq)]
pub struct StepRecord {
    pub family: usize,
    pub count: u32,
    /// Seconds into the stepping when it began and was judged.
    pub began: f64,
    pub ended: f64,
    pub verdict: StepVerdict,
}

/// Where a step is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Not every layer is playing yet.
    GettingReady,
    /// Every layer is playing: not counted yet.
    Settling,
    /// Counted.
    Measuring,
    /// Long enough (or out of time, or never ready): judge it now.
    Judge,
    /// No step: every kind of load is done.
    Over,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Search {
    /// Doubling: the last step that kept up (0: none yet), and the next to try.
    Up { good: u32, next: u32 },
    /// Halving the way between a step that kept up and one that didn't.
    Between { good: u32, bad: u32 },
}

impl Search {
    fn next(self) -> u32 {
        match self {
            Search::Up { next, .. } => next,
            Search::Between { good, bad } => good + (bad - good) / 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Current {
    family: usize,
    count: u32,
    began: f64,
    ready_at: Option<f64>,
}

/// How long a step is held: `READY_LIMIT`, `SETTLE` and `HOLD`, and the
/// most of each kind a step plays (None: `Load::most`). The real-time smoke
/// test shortens them; the part itself uses the default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    pub ready_limit: f64,
    pub settle: f64,
    pub hold: f64,
    pub most: Option<u32>,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            ready_limit: READY_LIMIT,
            settle: SETTLE,
            hold: HOLD,
            most: None,
        }
    }
}

impl Timing {
    /// What a step is reckoned to take (`STEP_SECS` by default).
    pub fn step_secs(&self) -> f64 {
        STEP_SECS - SETTLE - HOLD + self.settle + self.hold
    }
}

/// Steps the load up kind by kind and back to the ceiling, by the caller's
/// clock (seconds, any zero).
#[derive(Clone, Debug)]
pub struct Stepper {
    pub results: Vec<FamilyResult>,
    pub steps: Vec<StepRecord>,
    at: usize,
    search: Search,
    current: Option<Current>,
    deadline: f64,
    family_deadline: f64,
    timing: Timing,
}

impl Stepper {
    /// Step through `loads` in order, done by `deadline` (on the same clock as `now`).
    #[cfg(test)]
    pub fn new(loads: Vec<Load>, now: f64, deadline: f64) -> Stepper {
        Stepper::timed(loads, now, deadline, Timing::default())
    }

    /// `new`, with steps held as `timing` says.
    pub fn timed(loads: Vec<Load>, now: f64, deadline: f64, timing: Timing) -> Stepper {
        let mut s = Stepper {
            timing,
            results: loads.into_iter().map(FamilyResult::new).collect(),
            steps: Vec::new(),
            at: 0,
            search: Search::Up { good: 0, next: 1 },
            current: None,
            deadline,
            family_deadline: deadline,
        };
        s.begin_family(now);
        s
    }

    /// The step under way: which kind of load (an index of `results`) and how much.
    pub fn step(&self) -> Option<(usize, u32)> {
        self.current.map(|c| (c.family, c.count))
    }

    pub fn over(&self) -> bool {
        self.current.is_none()
    }

    /// When the step under way began to be measured, once it has.
    pub fn measuring_since(&self) -> Option<f64> {
        self.current
            .and_then(|c| c.ready_at)
            .map(|r| r + self.timing.settle)
    }

    /// When the step under way began.
    pub fn began(&self) -> Option<f64> {
        self.current.map(|c| c.began)
    }

    /// Where the step under way is at `now`; `ready` is whether every layer
    /// (or sound) of it is playing.
    pub fn look(&mut self, now: f64, ready: bool) -> Look {
        let Some(c) = &mut self.current else {
            return Look::Over;
        };
        if now >= self.deadline {
            return Look::Judge;
        }
        let ready_at = match c.ready_at {
            Some(r) => r,
            None if ready => {
                c.ready_at = Some(now);
                now
            }
            None if now - c.began >= self.timing.ready_limit => return Look::Judge,
            None => return Look::GettingReady,
        };
        if now < ready_at + self.timing.settle {
            Look::Settling
        } else if now < ready_at + self.timing.settle + self.timing.hold {
            Look::Measuring
        } else {
            Look::Judge
        }
    }

    /// Whether the time is up at `now` (a step judged then was cut short).
    pub fn out_of_time(&self, now: f64) -> bool {
        now >= self.deadline
    }

    /// Whether a whole step still fits before the deadline from `now`: its
    /// longest wait to be ready, its settling and its measuring. A step is
    /// only begun when it does, so the time never runs out while one is
    /// getting ready.
    fn fits(&self, now: f64) -> bool {
        now + self.timing.ready_limit + self.timing.settle + self.timing.hold <= self.deadline
    }

    /// The step under way has been judged at `now`: note it, and choose the
    /// next (in this kind of load, or the next kind).
    pub fn judged(&mut self, now: f64, verdict: StepVerdict) {
        let Some(c) = self.current.take() else {
            return;
        };
        let most = self.most(c.family);
        let n = c.count;
        let passed = verdict.passed;
        let judged = verdict.judged;
        self.steps.push(StepRecord {
            family: c.family,
            count: n,
            began: c.began,
            ended: now,
            verdict: verdict.clone(),
        });
        let r = &mut self.results[c.family];
        if !judged {
            r.end = FamilyEnd::OutOfTime;
            self.next_family(now);
            return;
        }
        if passed {
            if r.good.as_ref().is_none_or(|g| g.0 < n) {
                r.good = Some((n, verdict));
            }
        } else if r.bad.as_ref().is_none_or(|b| b.0 > n) {
            r.bad = Some((n, verdict));
        }
        let good = r.good.as_ref().map_or(0, |g| g.0);
        let bad = r.bad.as_ref().map(|b| b.0);
        let end = match bad {
            None if good >= most => Some(FamilyEnd::NeverFailed),
            None => {
                self.search = Search::Up {
                    good,
                    next: (good * 2).clamp(1, most),
                };
                None
            }
            Some(_) if good == 0 && n == 1 => Some(FamilyEnd::FailedFirst),
            Some(b) if b <= good + 1 => Some(FamilyEnd::Found),
            Some(b) => {
                self.search = Search::Between { good, bad: b };
                None
            }
        };
        match end {
            Some(e) => {
                self.results[c.family].end = e;
                self.next_family(now);
            }
            None if !self.fits(now) || now + self.timing.step_secs() > self.family_deadline => {
                self.results[c.family].end = FamilyEnd::OutOfTime;
                self.next_family(now);
            }
            None => self.begin_step(c.family, now),
        }
    }

    /// The test was stopped: the kind under way keeps what it learnt.
    pub fn stop(&mut self, now: f64) {
        if let Some(c) = self.current.take() {
            let _ = now;
            self.results[c.family].end = FamilyEnd::Stopped;
        }
        self.at = self.results.len();
    }

    /// The most a step plays of the kind at `family`.
    fn most(&self, family: usize) -> u32 {
        self.timing
            .most
            .unwrap_or_else(|| self.results[family].load.most())
            .max(1)
    }

    fn next_family(&mut self, now: f64) {
        self.at += 1;
        self.begin_family(now);
    }

    /// Begin the kind of load at `self.at` (or none is left): its share of
    /// the time left is the time left shared by the kinds left.
    fn begin_family(&mut self, now: f64) {
        if self.at >= self.results.len() {
            self.current = None;
            return;
        }
        if !self.fits(now) {
            // No time for even a step: this and the rest are not tried.
            self.at = self.results.len();
            self.current = None;
            return;
        }
        let left = (self.results.len() - self.at) as f64;
        self.family_deadline = now + (self.deadline - now) / left;
        self.search = Search::Up { good: 0, next: 1 };
        self.begin_step(self.at, now);
    }

    fn begin_step(&mut self, family: usize, now: f64) {
        self.current = Some(Current {
            family,
            count: self.search.next().max(1),
            began: now,
            ready_at: None,
        });
    }
}

// ----- The words -----------------------------------------------------------------

/// "a", "a and b", "a, b and c".
pub fn join_and(v: &[String]) -> String {
    match v {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What a kind of load came to, as a sentence (no full stop).
pub fn family_sentence(r: &FamilyResult) -> String {
    let l = &r.load;
    let kept = |n: u32, v: &StepVerdict| format!("kept up with {}{}", l.words(n), v.aside());
    let failed = |n: u32, v: &StepVerdict| format!("at {} {}", l.words(n), v.why());
    match (&r.end, &r.good, &r.bad) {
        (FamilyEnd::NotReached, _, _) => {
            format!(
                "{}: not tried (the time ran out, or the test ended, before it)",
                l.name()
            )
        }
        (FamilyEnd::FailedFirst, _, Some((_, v))) if r.unplayable() => {
            format!(
                "{}: not measured, it couldn't be played ({})",
                l.name(),
                v.why()
            )
        }
        (FamilyEnd::FailedFirst, _, Some((n, v))) => {
            format!("couldn't keep up with even {}: {}", l.words(*n), v.why())
        }
        (FamilyEnd::NeverFailed, Some((n, v)), _) => format!(
            "{}, as many as the test plays: the ceiling is higher",
            kept(*n, v)
        ),
        (FamilyEnd::Found, Some((g, gv)), Some((b, bv))) => {
            format!("{}; {}", kept(*g, gv), failed(*b, bv))
        }
        (end, good, bad) => {
            let cut = match end {
                FamilyEnd::Stopped => "the test was stopped",
                _ => "its share of the time ran out",
            };
            match (good, bad) {
                (Some((g, gv)), Some((b, bv))) => format!(
                    "{}; {} ({cut} before the steps between were tried)",
                    kept(*g, gv),
                    failed(*b, bv)
                ),
                (Some((g, gv)), None) => {
                    format!("{} at least ({cut} before more was tried)", kept(*g, gv))
                }
                (None, Some((b, bv))) => format!("{} ({cut})", failed(*b, bv)),
                (None, None) => format!("{}: not measured ({cut})", l.name()),
            }
        }
    }
}

/// The result in one sentence: "This computer kept up with 6 layers of 1080p
/// H.264 (7 dropped frames) and 3 layers of 4K Hap; at 4 layers of 4K Hap
/// frames were late."
pub fn headline(results: &[FamilyResult]) -> String {
    let kept: Vec<String> = results
        .iter()
        .filter_map(|r| {
            let (n, v) = r.good.as_ref()?;
            let more = if r.end == FamilyEnd::NeverFailed || r.bad.is_none() {
                " or more"
            } else {
                ""
            };
            Some(format!("{}{more}{}", r.load.words(*n), v.aside()))
        })
        .collect();
    // The heaviest kind that found where it gives way says how.
    let gave = results
        .iter()
        .rev()
        .filter(|r| !r.unplayable())
        .find_map(|r| r.bad.as_ref().map(|(n, v)| (r, *n, v)));
    let first = if kept.is_empty() {
        match results
            .iter()
            .find(|r| r.end == FamilyEnd::FailedFirst && !r.unplayable())
        {
            Some(r) => format!(
                "This computer couldn't keep up with even {}",
                r.load.words(1)
            ),
            None => "Nothing was measured long enough to say".to_string(),
        }
    } else {
        format!("This computer kept up with {}", join_and(&kept))
    };
    match gave {
        Some((r, n, v)) if !kept.is_empty() => {
            format!("{first}; at {} {}.", r.load.words(n), v.why())
        }
        _ => format!("{first}."),
    }
}

/// The findings: a sentence per kind of load, what wasn't measured, and the
/// notes on what was measured.
pub fn findings(results: &[FamilyResult], notes: &[String]) -> Vec<Finding> {
    let mut v: Vec<Finding> = results
        .iter()
        .map(|r| Finding {
            severity: Severity::Note,
            text: {
                let s = family_sentence(r);
                let mut c = s.chars();
                match c.next() {
                    Some(f) => format!("{}{}.", f.to_uppercase(), c.as_str()),
                    None => s,
                }
            },
        })
        .collect();
    v.extend(notes.iter().map(|n| Finding {
        severity: Severity::Note,
        text: n.clone(),
    }));
    v
}

// ----- The csv -------------------------------------------------------------------

pub const CSV_HEADER: &str = "family,count,channels,began_s,ended_s,result,ready_s,measured_s,new_pictures,seen_late,frames_shown,frames_dropped,looks,behind,worst_lag_ms,stalls,longest_gap_ms,audio_errors,audio_load_permille,reasons";

/// `ceiling.csv`: a row per step, in the order played.
pub fn csv(results: &[FamilyResult], steps: &[StepRecord]) -> String {
    let mut out = String::from(CSV_HEADER);
    out.push('\n');
    for s in steps {
        let Some(r) = results.get(s.family) else {
            continue;
        };
        let st = &s.verdict.stats;
        let channels = match r.load {
            Load::Audio { per } => (s.count * per).to_string(),
            Load::Video { .. } => String::new(),
        };
        let result = if !s.verdict.judged {
            "unjudged"
        } else if s.verdict.passed {
            "kept up"
        } else {
            "failed"
        };
        out.push_str(&format!(
            "{},{},{channels},{:.1},{:.1},{result},{:.1},{:.1},{},{},{},{},{},{},{:.0},{},{:.0},{},{},\"{}\"\n",
            r.load.slug(),
            s.count,
            s.began,
            s.ended,
            st.ready_secs,
            st.measured_secs,
            st.pictures,
            st.seen_late,
            st.frames_shown,
            st.frames_dropped,
            st.looks,
            st.behind,
            st.worst_lag_ms,
            st.stalls,
            st.longest_gap_ms,
            st.audio_errors,
            st.audio_load.map(|l| l.to_string()).unwrap_or_default(),
            s.verdict.reasons.join("; ").replace('"', "'")
        ));
    }
    out
}

// ----- The show's own heaviest moment -------------------------------------------

/// What a clip of the show is, as read by FFprobe.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    /// FFmpeg's codec name; empty for a sound file.
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    pub duration: Option<f64>,
}

/// A layer of video in a moment of the show.
#[derive(Clone, Debug, PartialEq)]
pub struct ShowLayer {
    pub codec: String,
    pub size: Size,
    /// Its pixels against its size class's (`Size::dims`): a 640x360 clip
    /// weighs a ninth of a 1080p layer, and at least `LEAST_WEIGHT`.
    pub weight: f64,
}

/// The least a layer weighs in the estimate, however small its picture.
pub const LEAST_WEIGHT: f64 = 0.05;

impl ShowLayer {
    pub fn of(codec: &str, width: u32, height: u32) -> ShowLayer {
        let size = Size::of(width, height);
        let (w, h) = size.dims();
        ShowLayer {
            codec: codec.to_string(),
            size,
            weight: (f64::from(width) * f64::from(height) / (f64::from(w) * f64::from(h)))
                .max(LEAST_WEIGHT),
        }
    }
}

/// Some cues of the show playing at once, as the estimate has them.
#[derive(Clone, Debug, PartialEq)]
pub struct Moment {
    /// "cue 12 (Opening)".
    pub at: String,
    /// The display's name.
    pub display: String,
    pub layers: Vec<ShowLayer>,
    /// Sound channels playing at once (all audio outputs together).
    pub channels: u32,
}

impl Moment {
    /// "3 layers of 4K Hap and 2 of 1080p H.264".
    pub fn layer_words(&self) -> String {
        let mut kinds: Vec<((Size, String), u32)> = Vec::new();
        for l in &self.layers {
            let key = (l.size, l.codec.clone());
            match kinds.iter_mut().find(|(k, _)| *k == key) {
                Some((_, n)) => *n += 1,
                None => kinds.push((key, 1)),
            }
        }
        kinds.sort_by_key(|((size, codec), n)| (std::cmp::Reverse(*n), *size, codec.clone()));
        let words: Vec<String> = kinds
            .iter()
            .enumerate()
            .map(|(i, ((size, codec), n))| {
                let what = format!("{} {}", size.words(), codec_words(codec));
                if i == 0 {
                    format!("{n} layer{} of {what}", plural(*n))
                } else {
                    format!("{n} of {what}")
                }
            })
            .collect();
        join_and(&words)
    }
}

/// One playing thing, as the walk through the cues keeps it.
#[derive(Clone, Debug)]
struct OnAir {
    cue: crate::show::CueId,
    /// The displays it is on (its own and `also_on`); empty for a sound.
    displays: Vec<crate::show::OutputId>,
    layer: i32,
    clip: Clip,
    /// Plays until stopped (a loop with no count).
    lasts: bool,
    /// How long it plays, by its in and out points, its speed and its
    /// passes (None: to the end of what it is in).
    length: Option<f64>,
}

/// The moments of `show` where the most plays at once: for each display, and
/// for the sound. An estimate from the cues alone: what a GO (with its
/// auto-continues, a group that starts its children together, a timeline's
/// clips by their times) starts, on top of the loops still playing from
/// earlier ones that nothing replaced or stopped; a clip that doesn't loop is
/// taken to have ended by the next GO. `clip` is what FFprobe read of a
/// file (None: not read; it is left out).
pub fn moments(show: &crate::show::Show, clip: impl Fn(&Path) -> Option<Clip>) -> Vec<Moment> {
    use crate::show::{ContinueMode, CueKind, GroupMode};
    let first_display = show
        .outputs
        .iter()
        .find(|o| o.enabled && !o.is_sub_display())
        .map(|o| o.id);
    let display_name = |id: crate::show::OutputId| {
        show.outputs
            .iter()
            .find(|o| o.id == id)
            .map_or_else(|| "a display".to_string(), |o| o.name.clone())
    };
    let label = |c: &crate::show::Cue| {
        if c.name.trim().is_empty() {
            format!("cue {}", c.number)
        } else {
            format!("cue {} ({})", c.number, c.name.trim())
        }
    };
    // What a cue plays, if it plays a file this estimate counts.
    let item = |c: &crate::show::Cue| -> Option<(OnAir, f64, bool)> {
        if !c.armed {
            return None;
        }
        let (m, video) = match &c.kind {
            CueKind::Video(m) => (m, true),
            CueKind::Audio(m) => (m, false),
            _ => return None,
        };
        let info = clip(&m.file)?;
        let displays = if video {
            let own = m.output.or(first_display)?;
            let mut d = vec![own];
            d.extend(m.also_on.iter().copied().filter(|o| *o != own));
            d
        } else {
            Vec::new()
        };
        let replaces = video
            && (m.transition.hands_over()
                || matches!(
                    m.transition,
                    crate::show::Transition::Cut
                        | crate::show::Transition::DipToBlack
                        | crate::show::Transition::DipToWhite
                ));
        let lasts = m.loop_media && m.loop_count == 0;
        let length = if lasts {
            None
        } else {
            played_for(m, info.duration)
        };
        Some((
            OnAir {
                cue: c.id,
                displays,
                layer: m.layer,
                lasts,
                clip: info,
                length,
            },
            c.pre_wait.max(0.0),
            replaces,
        ))
    };
    let mut out: Vec<Moment> = Vec::new();
    let lists: Vec<(u32, bool)> = std::iter::once((0, false))
        .chain(show.lists.iter().map(|l| (l.id, l.timeline.is_some())))
        .collect();
    for (list, is_timeline) in lists {
        let top: Vec<&crate::show::Cue> = show
            .cues
            .iter()
            .filter(|c| c.list == list && c.parent.is_none())
            .collect();
        let mut carry: Vec<OnAir> = Vec::new();
        // The GO moments: each a set of (thing, offset) with the cue that began it.
        let mut sets: Vec<GoSet> = Vec::new();
        if is_timeline {
            let set: Vec<_> = top.iter().filter_map(|c| item(c)).collect();
            if let Some(c) = top.first() {
                sets.push((format!("the timeline {}", label(c)), set, Vec::new()));
            }
        } else {
            let mut chained = false;
            for c in &top {
                let mut things: Vec<(OnAir, f64, bool)> = Vec::new();
                let mut stops = Vec::new();
                match &c.kind {
                    CueKind::Group(g) if c.armed => {
                        let kids = show.children(c.id);
                        match g.mode {
                            GroupMode::Timeline => {
                                things.extend(kids.iter().filter_map(&item));
                                stops.extend(kids.iter().filter_map(stops_of));
                            }
                            // One after another (or one at a time: entered,
                            // or picked at random): each child a moment of its own.
                            GroupMode::Playlist | GroupMode::Enter | GroupMode::Random => {
                                for k in kids {
                                    if let Some(i) = item(k) {
                                        sets.push((label(k), vec![(i.0, 0.0, i.2)], Vec::new()));
                                    }
                                }
                            }
                            // Never played here.
                            GroupMode::Other(_) => {}
                        }
                    }
                    _ => {
                        things.extend(item(c));
                        stops.extend(stops_of(c));
                    }
                }
                match sets.last_mut() {
                    Some(last) if chained => {
                        last.1.extend(things);
                        last.2.extend(stops);
                    }
                    _ => sets.push((label(c), things, stops)),
                }
                // (A "start first and enter" group's own continue isn't followed.)
                chained = c.armed
                    && c.continue_mode == ContinueMode::AutoContinue
                    && !matches!(&c.kind, CueKind::Group(g) if g.mode == GroupMode::Enter);
            }
        }
        for (at, set, stops) in sets {
            for s in &stops {
                match s {
                    Stops::All => carry.clear(),
                    Stops::Cue(id) => carry.retain(|a| {
                        a.cue != *id && show.cue(a.cue).and_then(|c| c.parent) != Some(*id)
                    }),
                }
            }
            // What comes in replaces what it covers, as the engine would.
            for (a, _, replaces) in &set {
                if *replaces {
                    carry.retain(|c| {
                        !c.displays.iter().any(|d| {
                            a.displays.contains(d) && (!show.own_layers || c.layer == a.layer)
                        })
                    });
                }
            }
            out.extend(peak(&at, &carry, &set, &display_name, show.own_layers));
            // Loops go on into the next moment; the rest are taken to have ended.
            for (a, _, _) in set {
                if a.lasts {
                    carry.push(a);
                }
            }
        }
    }
    out
}

/// What one GO starts: the cue that began it, what plays (with its offset
/// and whether it replaces what it covers), and what it stops.
type GoSet = (String, Vec<(OnAir, f64, bool)>, Vec<Stops>);

/// How long a file cue plays: its in to out point (the file's end when it
/// has none) at its speed (keyframed: its first value), times its passes.
/// None when that isn't known.
fn played_for(m: &crate::show::MediaCue, file: Option<f64>) -> Option<f64> {
    let rate = f64::from(m.rate.value);
    let rate = if rate.is_finite() && rate > 0.01 {
        rate
    } else {
        1.0
    };
    let out = match (m.end, file) {
        (Some(e), Some(d)) => e.min(d),
        (Some(e), None) => e,
        (None, Some(d)) => d,
        (None, None) => return None,
    };
    let slice = out - m.start.max(0.0);
    if !slice.is_finite() || slice <= 0.0 {
        return None;
    }
    let passes = if m.loop_media {
        f64::from(m.loop_count.max(1))
    } else {
        1.0
    };
    Some(slice / rate * passes)
}

/// What a stop or fade cue takes away from what plays.
enum Stops {
    All,
    Cue(crate::show::CueId),
}

fn stops_of(c: &crate::show::Cue) -> Option<Stops> {
    use crate::show::CueKind;
    if !c.armed {
        return None;
    }
    match &c.kind {
        CueKind::Stop(s) => Some(s.target.map_or(Stops::All, Stops::Cue)),
        CueKind::Fade(f) if f.stop_target => f.target.map(Stops::Cue),
        _ => None,
    }
}

/// The most of a set (things with their offsets, each lasting its clip's
/// length or, with none or a loop, to the end) playing at one time on each
/// display, and of its sound, with what carries on under it.
fn peak(
    at: &str,
    carry: &[OnAir],
    set: &[(OnAir, f64, bool)],
    name: &impl Fn(crate::show::OutputId) -> String,
    own_layers: bool,
) -> Vec<Moment> {
    let ends = ends_of(set, own_layers);
    // The times worth looking at: each start.
    let starts: Vec<f64> = set.iter().map(|(_, o, _)| *o).collect();
    let at_time = |t: f64| -> Vec<&OnAir> {
        set.iter()
            .zip(&ends)
            .filter(|((_, o, _), end)| *o <= t && t < **end)
            .map(|((a, _, _), _)| a)
            .collect()
    };
    let mut displays: Vec<crate::show::OutputId> = Vec::new();
    for a in carry.iter().chain(set.iter().map(|(a, _, _)| a)) {
        for d in &a.displays {
            if !displays.contains(d) {
                displays.push(*d);
            }
        }
    }
    let mut out = Vec::new();
    let layers_on = |things: &[&OnAir], d: crate::show::OutputId| -> Vec<ShowLayer> {
        carry
            .iter()
            .chain(things.iter().copied())
            .filter(|a| a.displays.contains(&d))
            .map(|a| ShowLayer::of(&a.clip.codec, a.clip.width, a.clip.height))
            .collect()
    };
    let channels = |things: &[&OnAir]| -> u32 {
        carry
            .iter()
            .chain(things.iter().copied())
            .map(|a| a.clip.channels)
            .sum()
    };
    let times: Vec<f64> = if starts.is_empty() { vec![0.0] } else { starts };
    for d in displays {
        // The display's heaviest time: by the layers' weights, not their count.
        let best = times
            .iter()
            .map(|t| layers_on(&at_time(*t), d))
            .max_by(|a, b| weight_of(a).total_cmp(&weight_of(b)))
            .unwrap_or_default();
        if !best.is_empty() {
            out.push(Moment {
                at: at.to_string(),
                display: name(d),
                layers: best,
                channels: 0,
            });
        }
    }
    let most = times
        .iter()
        .map(|t| channels(&at_time(*t)))
        .max()
        .unwrap_or(0);
    if most > 0 {
        out.push(Moment {
            at: at.to_string(),
            display: String::new(),
            layers: Vec::new(),
            channels: most,
        });
    }
    out
}

/// When each of a GO's things stops playing: at its own length's end, or
/// when one after it (or at the same time, later in the list) cuts,
/// crossfades or dips in over it on a display it is on (its own layer, or the
/// whole display without `own_layers`), as the engine replaces what it
/// covers. A crossfade's overlap is left out.
fn ends_of(set: &[(OnAir, f64, bool)], own_layers: bool) -> Vec<f64> {
    let mut ends: Vec<f64> = set
        .iter()
        .map(|(a, o, _)| a.length.map_or(f64::INFINITY, |l| o + l))
        .collect();
    for (i, (a, o, replaces)) in set.iter().enumerate() {
        if !replaces {
            continue;
        }
        for (j, (b, ob, _)) in set.iter().enumerate() {
            let earlier = *ob < *o || (*ob == *o && j < i);
            let covered = b.displays.iter().any(|d| a.displays.contains(d))
                && (!own_layers || b.layer == a.layer);
            if j != i && earlier && covered {
                ends[j] = ends[j].min(*o);
            }
        }
    }
    ends
}

/// What a display's layers weigh together (`ShowLayer::weight`).
fn weight_of(layers: &[ShowLayer]) -> f64 {
    layers.iter().map(|l| l.weight).sum()
}

/// How much of what this computer kept up with a moment takes: the sum over
/// its layers of 1 / the ceiling of their kind (over 1 is over). None when a
/// layer's kind wasn't measured (its words are the second value); the bool
/// is whether that is an upper bound (a kind that never failed).
fn share(m: &Moment, results: &[FamilyResult]) -> (Option<(f64, bool)>, Vec<String>) {
    let mut sum = 0.0;
    let mut bound = false;
    let mut missing = Vec::new();
    for l in &m.layers {
        let load = Load::Video {
            codec: l.codec.clone(),
            size: l.size,
        };
        match results
            .iter()
            .find(|r| r.load == load)
            .and_then(FamilyResult::ceiling)
        {
            Some((0, _)) => sum = f64::INFINITY,
            Some((n, exact)) => {
                sum += l.weight / f64::from(n);
                bound |= !exact;
            }
            None => {
                let name = load.name();
                if !missing.contains(&name) {
                    missing.push(name);
                }
            }
        }
    }
    if m.layers.is_empty() && m.channels > 0 {
        match results
            .iter()
            .find(|r| r.load.is_audio())
            .and_then(|r| Some((r, r.ceiling()?)))
        {
            Some((_, (0, _))) => sum = f64::INFINITY,
            Some((r, (n, exact))) => {
                let per = match r.load {
                    Load::Audio { per } => per,
                    Load::Video { .. } => 1,
                };
                sum = f64::from(m.channels) / f64::from(n * per);
                bound = !exact;
            }
            None => missing.push("sound".into()),
        }
    }
    if missing.is_empty() {
        (Some((sum, bound)), missing)
    } else {
        (None, missing)
    }
}

/// The margin warning: the show's heaviest moment (on any display, and of
/// sound) against what this computer kept up with. A Problem when it is over
/// the ceiling or near it (`NEAR`); a Note when it has room, when what it is
/// compared with is only a lower bound (a kind that never failed, or the time
/// ran out between steps: then "over" is not proven), or when a kind in it
/// wasn't measured. A heavier moment than the one compared that holds a kind
/// not measured is named too.
pub fn margin(moments: &[Moment], results: &[FamilyResult]) -> Vec<Finding> {
    let mut out = Vec::new();
    let (pictures, sound): (Vec<&Moment>, Vec<&Moment>) =
        moments.iter().partition(|m| !m.layers.is_empty());
    let heft = |m: &Moment| {
        if m.layers.is_empty() {
            f64::from(m.channels)
        } else {
            weight_of(&m.layers)
        }
    };
    let what = |m: &Moment| {
        if m.layers.is_empty() {
            format!(
                "Your show's heaviest moment for sound (estimated from its cues): {} plays {} sound channel{} at once",
                m.at,
                m.channels,
                plural(m.channels)
            )
        } else {
            format!(
                "Your show's heaviest moment (estimated from its cues): {} puts {} on {} at once",
                m.at,
                m.layer_words(),
                m.display
            )
        }
    };
    let unmeasured = |m: &Moment, missing: &[String]| Finding {
        severity: Severity::Note,
        text: format!(
            "{}. It isn't compared: {} wasn't measured here.",
            what(m),
            join_and(missing)
        ),
    };
    for group in [pictures, sound] {
        // The one compared: the most of the ceiling taken.
        let judged = group
            .iter()
            .filter_map(|m| share(m, results).0.map(|s| (*m, s)))
            .max_by(|a, b| a.1.0.total_cmp(&b.1.0));
        // The heaviest of all, compared or not.
        let Some(&heaviest) = group.iter().max_by(|a, b| heft(a).total_cmp(&heft(b))) else {
            continue;
        };
        let Some((m, (s, bound))) = judged else {
            let (_, missing) = share(heaviest, results);
            out.push(unmeasured(heaviest, &missing));
            continue;
        };
        let expect = if m.layers.is_empty() {
            "the sound to drop out"
        } else {
            "late or dropped frames"
        };
        let (severity, how) = if s > 1.0 && bound {
            (
                Severity::Note,
                format!(
                    "{}; so it isn't proven over this computer's ceiling, only over what was measured",
                    lower_bound_words(m, results)
                ),
            )
        } else if s > 1.0 {
            (
                Severity::Problem,
                if s.is_finite() {
                    format!(
                        "That is about {:.0}% of what this computer kept up with: over its ceiling, so expect {expect} there",
                        s * 100.0
                    )
                } else {
                    format!(
                        "That is more than this computer kept up with: over its ceiling, so expect {expect} there"
                    )
                },
            )
        } else if s > NEAR && !bound {
            (
                Severity::Problem,
                format!(
                    "That is about {:.0}% of what this computer kept up with: near its ceiling, with little to spare",
                    s * 100.0
                ),
            )
        } else {
            (
                Severity::Note,
                format!(
                    "That is {}{:.0}% of what this computer kept up with: room to spare",
                    if bound { "at most " } else { "about " },
                    s * 100.0
                ),
            )
        };
        out.push(Finding {
            severity,
            text: format!("{}. {how}.", what(m)),
        });
        if !std::ptr::eq(heaviest, m) && heft(heaviest) > heft(m) {
            let (cmp, missing) = share(heaviest, results);
            if cmp.is_none() {
                out.push(unmeasured(heaviest, &missing));
            }
        }
    }
    out
}

/// "This computer was measured keeping up with at least 6 layers of 1080p
/// H.264, and the moment needs 8": each kind in a moment against the least
/// it is known to keep up with.
fn lower_bound_words(m: &Moment, results: &[FamilyResult]) -> String {
    let mut parts = Vec::new();
    if m.layers.is_empty() {
        if let Some((r, (n, _))) = results
            .iter()
            .find(|r| r.load.is_audio())
            .and_then(|r| Some((r, r.ceiling()?)))
        {
            let per = match r.load {
                Load::Audio { per } => per,
                Load::Video { .. } => 1,
            };
            parts.push(format!(
                "{} sound channels (the moment needs {})",
                n * per,
                m.channels
            ));
        }
    } else {
        let mut kinds: Vec<(Load, f64)> = Vec::new();
        for l in &m.layers {
            let load = Load::Video {
                codec: l.codec.clone(),
                size: l.size,
            };
            match kinds.iter_mut().find(|(k, _)| *k == load) {
                Some((_, w)) => *w += l.weight,
                None => kinds.push((load, l.weight)),
            }
        }
        for (load, w) in kinds {
            if let Some((n, _)) = results
                .iter()
                .find(|r| r.load == load)
                .and_then(FamilyResult::ceiling)
            {
                parts.push(format!(
                    "{} (the moment needs about {:.0})",
                    load.words(n),
                    w.ceil()
                ));
            }
        }
    }
    format!(
        "This computer was measured keeping up with at least {}; more than that wasn't measured",
        join_and(&parts)
    )
}

/// The kinds of video the show plays (codec and size), the most used first,
/// for the steps to try where the clips can be made.
pub fn show_kinds(moments: &[Moment]) -> Vec<(String, Size)> {
    let mut counts: HashMap<(String, Size), usize> = HashMap::new();
    for m in moments {
        for l in &m.layers {
            *counts.entry((l.codec.clone(), l.size)).or_default() += 1;
        }
    }
    let mut v: Vec<_> = counts.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.into_iter().map(|(k, _)| k).collect()
}

#[cfg(test)]
#[path = "ceiling_tests.rs"]
mod tests;
