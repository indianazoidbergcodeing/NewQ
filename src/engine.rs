//! Playback engine: fires cues, runs pre-waits, continues, fades and stops,
//! and owns the decoders for everything that is playing.

mod buses;
mod cards;
mod displays;
pub mod draws;
#[cfg(test)]
mod groups_tests;
mod masters;
#[cfg(test)]
mod masters_tests;
mod net;
mod outside;
mod place;
#[cfg(test)]
mod played_tests;
mod screens;
mod slices;
pub use screens::length as screen_cue_length;
pub use slices::CourseNow;
mod live;
pub mod masks;
#[cfg(test)]
mod notchlc_tests;
#[cfg(test)]
mod pictures_tests;
#[cfg(test)]
mod sequence_tests;
pub mod shader;
#[cfg(test)]
mod text_tests;
mod timeline;
mod variants;
#[cfg(test)]
mod variants_tests;
#[cfg(test)]
mod wipes_tests;

pub use net::{NetCorrection, NetMode};

// For the timeline editor, which names a run's state (`ui/timeline.rs`).
pub use timeline::{FIRST_FRAME, RunMark, RunState, RunView, TimelineGo};

use crate::clock::{ClockFollower, TimeOfDay};
use crate::fx::VideoFx;
use crate::media::audio::{AudioOut, Voice};
use crate::media::camera;
use crate::media::ffmpeg::{ColorMatrix, Ffmpeg, MediaInfo};
use crate::media::playback::Playback;
use crate::media::video::{self, RgbaImage, VideoPlayer};
use crate::media::waveform::WaveformCache;
use crate::media::{ProbeCache, ProbeState};
use crate::output::{Outbox, Outgoing};
use crate::show::*;
use crate::timecode::{Follower, Rate, Source, Timecode};
use crossbeam_channel::Receiver;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Cues from the playhead onward (along a continue chain) that get preloaded.
/// How many times one outside call to `Engine::fire` (a GO, a hotkey, a
/// remote command, a cue's end) may start the same cue. A cue is started twice
/// when a group starts it and a Start cue in the same chain starts it again;
/// one more is to spare. A circle of cues that take no time (R1) goes round
/// this many times and stops: each round leaves another copy of each cue in
/// it that plays, so the number is small.
const FIRE_TIMES_PER_CUE: u32 = 3;
/// The least number of cues one outside call to `fire` may start in all
/// (twice the show's cues when that is more). A backstop: the limit per cue
/// already ends any circle, and a chain that starts each cue once or twice
/// never reaches this.
const FIRE_TOTAL_MIN: usize = 10_000;

/// The audition's engine numbers its instances from here (`Engine::for_audition`),
/// so none is ever the same number as one of the show's: a picture's texture,
/// kept by instance, can't be taken for another's.
pub const AUDITION_INSTANCES: u64 = 1 << 48;
const MAX_PRELOAD: usize = 4;
/// Children of a group about to start that are preloaded with it, over and
/// above `MAX_PRELOAD`: a group of layers starts all of them at once.
const MAX_PRELOAD_CHILDREN: usize = 12;
/// Start a video even if its audio has not arrived after this long.
const AUDIO_START_TIMEOUT: Duration = Duration::from_secs(3);

/// What to do about a video, or a seek in one, whose decoders are starting.
#[derive(Debug, PartialEq)]
enum VideoStart {
    /// Not ready yet.
    Wait,
    /// Go, with its sound if it has any.
    Go,
    /// Go without the sound: it wasn't ready in time. The sound plays from
    /// its own start whenever it does arrive, so starting it late would leave
    /// it behind the picture for the whole cue.
    GoSilent,
}

fn video_start(
    video_ready: bool,
    has_voice: bool,
    audio_ready: bool,
    waited: Duration,
) -> VideoStart {
    if !video_ready {
        VideoStart::Wait
    } else if audio_ready || !has_voice {
        VideoStart::Go
    } else if waited > AUDIO_START_TIMEOUT {
        VideoStart::GoSilent
    } else {
        VideoStart::Wait
    }
}
/// Decode size when the target output window is not open.
const DEFAULT_OUTPUT_SIZE: (u32, u32) = (1920, 1080);
/// A dip reveals anyway if the incoming cue hasn't started after this long.
const REVEAL_TIMEOUT: f64 = 3.0;
/// Ticking by a shared clock, a cue seen to end past its length is taken to
/// have ended at its length (`ended_at`), and what follows it is placed there,
/// if that is no more than this (a couple of frames) before the tick that saw
/// it; for what has a sound, no more than `audio::SOUND_SLACK`
/// (`chain_backdate`). More is a stall, or a file that ran on past its
/// length, or a group's child that ended long before the last one was
/// stopped, and what follows starts at the tick: placed further back, a sound
/// would skip its beginning and a picture never show its first frames.
const ENDED_LATE_MAX: f64 = 0.05;

/// A looping playlist whose children played less than this in all in a
/// pass (seconds: each child's whole time where it ended, and the pre-wait of
/// each that started; one that failed or never started counts nothing) ends
/// instead of going round, or it would every tick.
const MIN_LOOP_PASS: f64 = 0.1;
/// How long the shared time a cue ended at is kept for what it leads to (a
/// group's next child, seen at the next tick).
const ENDED_KEPT: f64 = 1.0;
/// Ticking by a shared clock, a film or sound whose file ran out here less
/// than this (seconds) before the clock takes it to its length is over only
/// there (`short_of_clock`): on its last frame, or silent, meanwhile. What a
/// computer has of a file runs out at its own moment: a picture is done a
/// frame before its length, a sound once its card has been sent the last of
/// it, a computer without the sound's output when the picture is, and a
/// film's sound may run on past its picture. Further short than this, the
/// length is wrong, and it ends when it runs out, as it always did.
const SHORT_OF_CLOCK_MAX: f64 = 1.0;

#[derive(Clone, Debug)]
struct Ramp {
    from: f32,
    to: f32,
    duration: f64,
    t: f64,
    curve: Curve,
    /// The timeline run (its instance) that started it, if one did: while that
    /// run goes on, it moves as its clock does, standing while it stands
    /// (`Param::step`). None: it moves with the show's time.
    run: Option<u64>,
    /// Where that clock was when it began, until its first step.
    since: Option<f64>,
}

/// A timeline run's clock on this tick: where it is now and how far it moved.
#[derive(Clone, Copy, Debug)]
pub(super) struct ClockStep {
    pub pos: f64,
    pub moved: f64,
}

/// The clocks of the runs that go on (not stopped), by instance.
pub(super) type ClockSteps = HashMap<u64, ClockStep>;

/// A value that can be faded over time (opacity 0..1, or volume in dB).
#[derive(Clone, Debug)]
pub struct Param {
    pub value: f32,
    ramp: Option<Ramp>,
    /// A sound's level in dB: a curve that is shaped in gain (equal power)
    /// moves its gain, not its dB.
    level: bool,
}

impl Param {
    pub fn new(value: f32) -> Param {
        Param {
            value,
            ramp: None,
            level: false,
        }
    }
    /// A sound's level, `db` now (see `level`).
    pub fn level(db: f32) -> Param {
        Param {
            level: true,
            ..Param::new(db)
        }
    }
    pub fn ramp_to(&mut self, to: f32, duration: f64, curve: Curve) {
        // A time that isn't one (a hand-edited file) would never run out,
        // and a fade that never ends is a cue that never stops.
        if !duration.is_finite() || duration <= 0.0 {
            self.value = to;
            self.ramp = None;
        } else {
            self.ramp = Some(Ramp {
                from: self.value,
                to,
                duration,
                t: 0.0,
                curve,
                run: None,
                since: None,
            });
        }
    }
    /// The ramp under way (if any) is the timeline run's that `clock` names
    /// (its instance, and where its clock is now): it moves as that clock does,
    /// waiting while it stands and going on from there when it runs (ruling
    /// L2). None: it moves with the show's time.
    fn follow(&mut self, clock: Option<(u64, f64)>) {
        if let Some(r) = &mut self.ramp {
            r.run = clock.map(|c| c.0);
            r.since = clock.map(|c| c.1);
        }
    }
    /// Whether its ramp waits for a clock that stands (`clocks`: this tick's).
    fn waits(&self, clocks: &ClockSteps) -> bool {
        self.ramp
            .as_ref()
            .and_then(|r| r.run)
            .and_then(|i| clocks.get(&i))
            .is_some_and(|c| c.moved <= 0.0)
    }
    /// Advance by `dt`, or a timeline's ramp by as far as its clock moved (on
    /// its first step, from where the clock was when it began).
    fn step(&mut self, dt: f64, clocks: &ClockSteps) {
        let by = match &mut self.ramp {
            Some(r) => match r.run.and_then(|i| clocks.get(&i)) {
                Some(c) => match r.since.take() {
                    Some(from) => (c.pos - from).max(0.0).min(c.moved),
                    None => c.moved,
                },
                None => dt,
            },
            None => return,
        };
        self.advance(by);
    }
    pub fn advance(&mut self, dt: f64) {
        if let Some(r) = &mut self.ramp {
            r.t += dt;
            self.value = r.curve.value(r.from, r.to, r.t / r.duration, self.level);
            if r.t >= r.duration {
                self.value = r.to;
                self.ramp = None;
            }
        }
    }
    pub fn ramping(&self) -> bool {
        self.ramp.is_some()
    }
    /// Put its ramp at `t` seconds from its start (not by summing ticks): a
    /// screen's move keeps to its cue's time, which a shared clock, a late
    /// command's backdating and a timeline's clock all set
    /// (`engine/screens.rs`). Past its end, it is at its end and done.
    pub(super) fn ramp_at(&mut self, t: f64) {
        if let Some(r) = &mut self.ramp {
            r.t = 0.0;
            self.advance(t.max(0.0));
        }
    }
    /// Stop its ramp where it is.
    pub(super) fn hold_here(&mut self) {
        self.ramp = None;
    }
    /// Its ramp under way: (from, to, duration, curve).
    pub(super) fn ramp_parts(&self) -> Option<(f32, f32, f64, Curve)> {
        self.ramp
            .as_ref()
            .map(|r| (r.from, r.to, r.duration, r.curve))
    }
    /// Seconds its ramp has to go (0 with none).
    pub(super) fn left(&self) -> f64 {
        self.ramp
            .as_ref()
            .map_or(0.0, |r| (r.duration - r.t).max(0.0))
    }
}

/// A cue's position, scale and rotation once a fade cue has taken them over:
/// they ramp to where it says and stay there (as a faded level does).
pub struct LiveTransform {
    x: Param,
    y: Param,
    scale_x: Param,
    scale_y: Param,
    rotation: Param,
}

impl LiveTransform {
    fn from(t: &LayerTransform) -> LiveTransform {
        LiveTransform {
            x: Param::new(t.x),
            y: Param::new(t.y),
            scale_x: Param::new(t.scale_x),
            scale_y: Param::new(t.scale_y),
            rotation: Param::new(t.rotation),
        }
    }

    fn params(&mut self) -> [&mut Param; 5] {
        [
            &mut self.x,
            &mut self.y,
            &mut self.scale_x,
            &mut self.scale_y,
            &mut self.rotation,
        ]
    }

    /// Advance its ramps (`Param::step`).
    fn step(&mut self, dt: f64, clocks: &ClockSteps) {
        for p in self.params() {
            p.step(dt, clocks);
        }
    }

    /// Its ramps under way are the timeline run's that `clock` names (`Param::follow`).
    fn follow(&mut self, clock: Option<(u64, f64)>) {
        for p in self.params() {
            p.follow(clock);
        }
    }

    /// `base` (for its crop) with these.
    fn apply(&self, base: &LayerTransform) -> LayerTransform {
        LayerTransform {
            x: self.x.value,
            y: self.y.value,
            scale_x: self.scale_x.value,
            scale_y: self.scale_y.value,
            rotation: self.rotation.value,
            crop: base.crop,
        }
    }
}

pub struct VideoState {
    pub player: VideoPlayer,
    pub voice: Option<Voice>,
    pub output: Option<OutputId>,
    pub layer: i32,
    pub fit: Fit,
    pub transform: LayerTransform,
    pub color: ColorAdjust,
    /// The picture effects now (see `fx::VideoFx`).
    pub fx: VideoFx,
    spawned_at: Instant,
    /// The time in the file's picture (from where its decoders began) last
    /// asked of the player: what the audience sees, which a shared clock keeps
    /// the same on every computer.
    picture_at: f64,
}

pub struct ImageState {
    pub image: Option<Arc<RgbaImage>>,
    /// Counts the pictures: the renderer uploads a new one when it changes.
    pub version: u64,
    loader: Option<Receiver<Result<RgbaImage, String>>>,
    pub output: Option<OutputId>,
    pub layer: i32,
    pub fit: Fit,
    pub transform: LayerTransform,
    pub color: ColorAdjust,
    pub fx: VideoFx,
    /// Set for a shape or typed text: the picture is drawn again when its settings change.
    redraw: Option<Redraw>,
    /// Set for a clock or timer: the picture is redrawn as the time changes.
    live: Option<LiveText>,
    /// Set for a shader cue: its picture is drawn by its shader
    /// (`LayerSource::Shader`), not `image`.
    pub shader: Option<Box<shader::ShaderPlay>>,
}

/// A shape or text picture kept in step with its cue while it is on screen.
struct Redraw {
    /// What the picture on screen (or on its way) was drawn from.
    key: String,
    /// A newer picture being drawn.
    pending: Option<Receiver<Result<RgbaImage, String>>>,
    /// Where its font file was last found (`font_now`).
    font: FontSeen,
    /// A drawing that couldn't start was tried again (once).
    retried: bool,
}

/// What a shape or typed text cue's picture is drawn from, with the size of
/// its display and where a text's font file is here: when this changes the
/// picture has to be drawn again.
fn drawing_key(kind: &CueKind, size: (u32, u32), font: Option<&Path>) -> Option<String> {
    match kind {
        CueKind::Shape(s) => Some(format!(
            "{:?}",
            (s.shape, s.color, s.width, s.height, s.points, size)
        )),
        CueKind::Text(t) if !t.source.is_live() => Some(format!("{:?}", (text_key(t), size, font))),
        _ => None,
    }
}

/// Everything a text cue's picture is drawn from but its playback (every
/// field named, so a new one doesn't compile until it is placed).
fn text_key(t: &TextCue) -> String {
    let TextCue {
        text,
        size,
        color,
        align,
        valign,
        width,
        shadow,
        bold,
        italic,
        font,
        spans,
        outline,
        letter_spacing,
        line_spacing,
        background,
        source: _, // what makes the text: drawn as text
        media,     // playback, but for its font file
    } = t;
    format!(
        "{:?}",
        (
            (text, size, color, align, valign, width, shadow, bold),
            (italic, font, spans, outline, letter_spacing, line_spacing),
            (background, &media.file),
        )
    )
}

/// Where a text cue's font file was last looked for: (the finder's
/// generation, the file, where it is here).
type FontSeen = Option<(u64, PathBuf, Option<PathBuf>)>;

/// A text cue's font file as this computer has it (R20: through the show
/// network's finder), looked at again only when the finder's answers may
/// have changed, so a cue on screen costs no look each tick.
fn font_now(
    t: &TextCue,
    finder: Option<&Arc<dyn crate::net::media::Finder>>,
    seen: &mut FontSeen,
) -> Option<PathBuf> {
    let file = &t.media.file;
    if file.as_os_str().is_empty() {
        return None;
    }
    let Some(f) = finder else {
        return Some(file.clone());
    };
    let generation = f.generation();
    if let Some((g, was, here)) = seen
        && *g == generation
        && was == file
    {
        return here.clone();
    }
    let here = f.local(file).here().map(Path::to_path_buf);
    *seen = Some((generation, file.clone(), here.clone()));
    here
}

/// Draw the picture of a shape or typed text cue on a thread (`font`: a
/// text's font file here).
fn draw_cue_on_thread(
    kind: &CueKind,
    size: (u32, u32),
    font: Option<PathBuf>,
) -> Option<Receiver<Result<RgbaImage, String>>> {
    match kind {
        CueKind::Shape(s) => Some(draw_shape_on_thread(s.clone(), size)),
        CueKind::Text(t) => Some(draw_text_on_thread(t.clone(), size, font)),
        _ => None,
    }
}

/// A clock or timer text cue being kept up to date.
struct LiveText {
    size: (u32, u32),
    /// What the picture on screen (or on its way) shows.
    drawn: String,
    /// A newer picture being drawn.
    pending: Option<Receiver<Result<RgbaImage, String>>>,
    /// Where its font file was last found (`font_now`).
    font: FontSeen,
    /// A drawing that couldn't start was tried again (once).
    retried: bool,
}

/// What distinguishes one picture of a live cue from the next: the time
/// shown and its colour, and the cue's style (restyled while it runs).
fn live_key(c: &TextCue, font: Option<&Path>) -> String {
    format!("{:?}", (text_key(c), font))
}

/// A full-screen colour layer used for dip-to-black/white transitions. It
/// fades up over the outgoing content, holds while the incoming cue starts
/// underneath, then fades away.
pub struct MatteState {
    pub output: Option<OutputId>,
    pub color: [u8; 4],
    half: f64,
    curve: Curve,
    /// The incoming cue has been started.
    fired: bool,
    fired_at: f64,
    /// How the incoming cue is to be started at the midpoint (a timeline's clip
    /// stays its run's).
    start: StartAt,
}

/// How a cue is started, over and above what its own settings say. The default
/// is a cue fired by hand or by GO.
#[derive(Clone, Debug, Default, PartialEq)]
struct StartAt {
    /// The timeline run (its instance) that started it: the clip is then the run's
    /// (`ActiveCue::run`), frozen by its pauses and, if clocked, ended by its clock.
    run: Option<u64>,
    /// The instance of what started it together with its brothers (a timeline's
    /// run): those started at 0 share the display without replacing each other.
    together: Option<u64>,
    /// Clip time to start at (`elapsed`): part way in (a seek), or where its
    /// lead-in ends (`lead`). The content starts at the file position for
    /// `from` counted from `lead` (`prepare_from`).
    from: f64,
    /// The clip's lead-in: its content starts there, at its in point.
    lead: f64,
    /// Start it held (a seek's clips wait to be let go together; a parked
    /// timeline shows them still). A group started so is opened for a seek:
    /// its run is set by the seek, nothing of it is started.
    hold: bool,
    /// What a seek worked out for it: levels, held or not, and it cuts in
    /// together with the rest of the seek, whatever its transition says.
    chase: Option<crate::timeline::chase::Alive>,
    /// The slices it has left (`media::slices`, the network's pairs): a cue
    /// started part way on a follower plays the course the primary's does.
    slices_left: Vec<[u32; 2]>,
}

impl StartAt {
    /// Started part way in, or after a lead-in, or by a seek (not as a cue starts).
    fn part_way(&self) -> bool {
        self.from > 0.0 || self.lead > 0.0 || self.chase.is_some()
    }
}

/// A running group. Its children are separate active cues; the group is
/// the thing that stays active until they have all finished.
pub struct GroupState {
    mode: GroupMode,
    children: Vec<CueId>,
    /// Playlist: index of the next child to fire. A slide show that advances
    /// on GO: the slide after the one being shown.
    next: usize,
    /// A slide show that advances on GO: GO and the remote step through it.
    deck: bool,
    /// A playlist that starts again after its last child (`GroupCue::loops`).
    looping: bool,
    /// A playlist whose children are in a new order each pass (`children`
    /// is this pass's order).
    shuffled: bool,
    /// A looping playlist: how long this pass's children have played in all
    /// (`Engine::credit_loop`): a pass under `MIN_LOOP_PASS` doesn't go round
    /// again.
    played: f64,
}

/// What GO will do now (`Engine::go_plan`): what `Engine::go` does, for the
/// transports' read-outs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GoPlan {
    /// Bring in the next slide of the slide show that advances on GO.
    Slide { deck: CueId, slide: CueId },
    /// Do this to a timeline; `then`: the first clip or fade its clock will
    /// reach when it goes on (paused or parked only).
    Timeline {
        key: TimelineKey,
        does: TimelineGo,
        then: Option<CueId>,
    },
    /// Fire this cue (the first armed one from the playhead), or nothing.
    Cue(Option<CueId>),
}

impl GoPlan {
    /// The read-out of a plan that is not a plain cue: what GO does ("Continue
    /// 5 · Opening") and, when known, what comes next on it ("then bring in
    /// 6 · Still", as the timeline editor's toolbar says it). None for a cue.
    pub fn describe(&self, show: &Show) -> Option<(String, Option<String>)> {
        use crate::timeline::model;
        match *self {
            GoPlan::Cue(_) => None,
            GoPlan::Slide { deck, slide } => {
                let label = |id| {
                    show.cue(id)
                        .map_or_else(String::new, |c| format!("{} · {}", c.number, c.name))
                };
                Some((format!("Next slide of {}", label(deck)), Some(label(slide))))
            }
            GoPlan::Timeline { key, does, then } => {
                let name = model::name(show, key);
                let then = then.map(|id| format!("then {}", model::on_go_text(show, id)));
                Some(match does {
                    TimelineGo::Start => (format!("Run {name}"), None),
                    TimelineGo::Resume => (format!("Continue {name}"), then),
                    TimelineGo::Play => (format!("Play {name} from its playhead"), then),
                    TimelineGo::Running => (
                        format!("{name} is running"),
                        Some("GO does nothing until it pauses".into()),
                    ),
                    TimelineGo::Cueing => (format!("{name} is cueing"), None),
                    TimelineGo::AtEnd => (
                        format!("{name} is at its end"),
                        Some("GO does nothing: move its playhead to run it again".into()),
                    ),
                    TimelineGo::LeaveLoop { at_once: false } => (
                        format!("Finish this pass and continue {name}"),
                        Some("the loop plays to its end once more, then goes on".into()),
                    ),
                    TimelineGo::LeaveLoop { at_once: true } => {
                        (format!("Leave the loop and continue {name}"), None)
                    }
                })
            }
        }
    }
}

/// What stepping through a slide show that advances on GO came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeckStep {
    /// Another slide is on its way in.
    Moved,
    /// Already on the last slide (going forward) or the first (going back).
    AtEnd,
    /// No such slide show is on.
    NoDeck,
}

impl ActiveKind {
    /// What it is, for the log.
    pub fn label(&self) -> &'static str {
        match self {
            ActiveKind::Video(_) => "video",
            ActiveKind::Image(_) => "picture",
            ActiveKind::Audio(_) => "sound",
            ActiveKind::Matte(_) => "matte",
            ActiveKind::Fade => "fade",
            ActiveKind::Wait => "wait",
            ActiveKind::Timecode(_) => "timecode",
            ActiveKind::Group(_) => "group",
        }
    }
}

pub enum ActiveKind {
    Video(Box<VideoState>),
    Image(ImageState),
    Audio(Voice),
    Matte(MatteState),
    Fade,
    Wait,
    /// Makes timecode while it lives: MIDI Time Code (none in a test
    /// outbox), LTC as a voice, or both.
    Timecode(TimecodeOut),
    Group(GroupState),
}

/// What a playing timecode cue makes: dropping it stops both.
pub struct TimecodeOut {
    pub mtc: Option<crate::output::MtcRunner>,
    /// LTC, made sample by sample as its device plays (`ltc::Encoder`).
    pub ltc: Option<Voice>,
}

impl TimecodeOut {
    /// Paused with the show: MTC holds its clock; LTC makes nothing (its
    /// device plays silence), and both go on from where they were.
    fn set_paused(&self, paused: bool) {
        if let Some(m) = &self.mtc {
            m.set_paused(paused);
        }
        if let Some(v) = &self.ltc {
            v.set_paused(paused);
        }
    }
}

/// What a cue does to the rest of its output once its first frame is ready.
#[derive(Clone, Copy, Debug)]
enum EntryAction {
    Cut,
    Crossfade {
        time: f64,
        curve: Curve,
    },
    /// A wipe (`show::wipes`): what it covers is wiped off by the same wipe
    /// on each display it covers (`Screen::wiper`), its sound going with it,
    /// and goes there when the wipe ends.
    Wipe {
        curve: Curve,
    },
    /// Second half of a dip: remove what is under the matte and fade the matte away.
    Reveal {
        matte: u64,
        time: f64,
        curve: Curve,
    },
}

/// A wipe under way on an entering picture (`ActiveCue::wipe`).
#[derive(Clone, Debug)]
pub struct WipeRun {
    pub shape: crate::show::WipeShape,
    /// Its way and soft edge, as the cue had them at its start (as its
    /// fade-in time is).
    pub look: crate::show::WipeLook,
    /// Its progress, 0 to 1 on the cue's fade curve (a `Param` like its
    /// opacity: it moves with the show's time or its timeline's clock).
    pub progress: Param,
}

impl WipeRun {
    fn new(m: &MediaCue, shape: crate::show::WipeShape, time: f64) -> WipeRun {
        let mut progress = Param::new(0.0);
        progress.ramp_to(1.0, time, m.curve);
        WipeRun {
            shape,
            look: m.wipe.clone(),
            progress,
        }
    }
    /// As drawn now.
    pub fn at(&self) -> crate::show::WipeAt {
        crate::show::WipeAt::new(self.shape, &self.look, self.progress.value)
    }
}

pub struct ActiveCue {
    /// Started held (a seek's clip, a timeline group opened for a seek): not
    /// yet a played mark, given one when it first runs (`mark_played`).
    unmarked: bool,
    pub instance: u64,
    pub cue_id: CueId,
    pub kind: ActiveKind,
    /// The choice of the variant set its cue follows that it started with
    /// (`show::variants`): it plays that file to the end, whatever is chosen
    /// meanwhile; a seek, a card turning into the file and a redrawn title
    /// keep it (`Cue::played`).
    pub choice: Option<u32>,
    /// Media/action time in seconds since the cue started.
    pub elapsed: f64,
    /// None = runs until stopped.
    pub duration: Option<f64>,
    /// The length of one pass of a loop, if it is a loop whose passes have a
    /// length (the bar shows where it is in the pass and jumps within it).
    pub pass_len: Option<f64>,
    /// Its keyframed speed, if it has one: then `pass_len` is in the file's
    /// seconds (a pass is that long in the file, however long it takes).
    pub speed: Option<std::sync::Arc<crate::speed::SpeedMap>>,
    /// Played as slices (`engine::slices`): its course. Then `pass_len` is None.
    pub course: Option<CourseNow>,
    /// Its slices were put right as the primary's while it couldn't start
    /// again (not started yet, or a jump under way): it does once it can
    /// (`Engine::owed_restarts`).
    pub restart_owed: bool,
    /// An owed restart that failed has been said (it is tried again quietly).
    pub restart_failed: bool,
    /// Its `age` when an owed restart last failed: tried again only
    /// `slices::RESTART_EVERY` later.
    pub restart_tried: Option<f64>,
    /// Set once a fade cue has moved the cue's geometry: it then keeps what that says.
    live_transform: Option<LiveTransform>,
    /// Set once a fade cue has moved its sound in the room (`engine/place.rs`).
    live_place: Option<place::LivePlace>,
    /// What its voice was last panned with (`engine/place.rs`).
    pan_sent: Option<place::PanSent>,
    pub opacity: Param,
    /// Volume in dB.
    pub volume: Param,
    /// Media is decoded and playing (pre-roll finished).
    pub started: bool,
    /// Held where it is by a control cue (a pause of this cue alone).
    pub hold: bool,
    /// Fading out; removed once the fade completes.
    pub stopping: bool,
    /// Ended and is holding its last frame.
    pub held: bool,
    /// Where in the cue the running decoders began (after a seek), so their
    /// clocks, which start at zero, line up with `elapsed`.
    seek_base: f64,
    /// Seconds its sound is held back and its picture is held back (the
    /// show's sync settings, as they were when it started).
    audio_lead: f64,
    video_lag: f64,
    /// Seconds since it started, for holding the picture back.
    age: f64,
    /// Decoders started at a new position, swapped in once they have a frame.
    seeking: Option<Seek>,
    /// A seek took the cue back out of its automatic fade-out: put its levels
    /// back at the next tick.
    relevel: bool,
    /// The loss of its audio device has been logged.
    lost_logged: bool,
    /// A fade cue has changed its levels, so live edits to the cue no longer apply.
    faded: bool,
    auto_faded: bool,
    followed: bool,
    /// Ticking by a shared clock, a sound (or a film) that the clock has
    /// taken past its length, its device still playing out its last buffers
    /// (up to `audio::SOUND_SLACK` and a buffer behind): it ended there, so
    /// what follows has been started and a group no longer waits for it
    /// (`is_running`). It is dropped once played out.
    over_by_clock: bool,
    panic: bool,
    entry: Option<EntryAction>,
    /// The wipe it is entering by, while that is under way (`show::wipes`):
    /// its progress ramps 0 to 1 with its levels' time, and is gone at 1.
    pub wipe: Option<WipeRun>,
    /// Wiped off every display it is still on (`Screen::wiper`): its
    /// sound's share, following the wipes (1 otherwise).
    wipe_gain: f32,
    /// Its content ended while a wipe was taking it off: what follows it
    /// has been told, and it holds (a film its last frame) till the wipe
    /// is over.
    wipe_ended: bool,
    /// Its level when it first began to fade out to stop (`fade_share`):
    /// a second fade's ramp starts lower, but the share keeps to this.
    fade_base: Option<f32>,
    /// The instance of the group (all together) whose child this is: its brothers
    /// are not replaced or faded by its entry, since they were meant to play with it.
    together: Option<u64>,
    /// Seconds added to a held cue's time (a picture's hold, a camera's run):
    /// it was started that long before the one ahead of it in a "play in order"
    /// group ended, to crossfade over it, and still ends when it would have.
    extra_hold: f64,
    /// Whether this cue replaces only its own layer (`Show::own_layers`).
    own_layer: bool,
    /// The timeline run (its instance) this is a clip of, if one started it.
    run: Option<u64>,
    /// The run (its instance) a seek or a loop going round let go of this clip
    /// from: it is kept up, no longer the run's, until the run's new clips are
    /// cued (`Run::outgoing`). Still a timeline's, never a cue playing by
    /// itself: the show network neither lists nor restarts it as one.
    outgoing_of: Option<u64>,
    /// Where on its timeline this clip's slot ends (its start plus its length).
    ends_at: Option<f64>,
    /// Its fade-out and end are kept by the timeline's clock, not by its content
    /// (a pause lies inside it, or it was frozen or ran free while the clock stood).
    clocked: bool,
    /// Its content has left the timeline's clock: it ran on while the clock was
    /// stopped, or was frozen while the clock ran.
    detached: bool,
    /// A live input (camera, NDI, live sound) frozen by a pause: the picture holds
    /// its frame, the sound is muted, and what arrives meanwhile is let go.
    live_frozen: bool,
    /// Its lead-in (a timeline's clip that waited for its fade-in): its content
    /// began at its in point at this clip time, and file positions count from here.
    lead: f64,
    /// Seconds into the file past its in point at which the decoders playing
    /// now began (a seek's, or a start part way in).
    file_from: f64,
    /// A timeline's clip: where on its run's clock its own time is 0 (its start,
    /// or half way through its dip, `timeline::zero_of`). Its opacity, motion and
    /// effect keyframes then follow that clock, not its content (`key_time`).
    clip_zero: Option<f64>,
    /// Its time by its run's clock (`pos - clip_zero`), set each tick. It stands
    /// while the clock does, even while its content runs on or loops.
    clock_time: f64,
    /// A fade cue its run fired: where the run's clock was when it began. Its
    /// own time is the clock's from there, so one begun part way through a tick
    /// counts only the rest of it.
    fade_from: Option<f64>,
    /// A picture's (or a dip's matte's) displays, each with its own state: a
    /// cue on several (`MediaCue::also_on`) is replaced on one of them alone
    /// (`displays.rs`). Empty: on `output()` alone.
    screens: Vec<displays::Screen>,
    /// A timeline's clip that a later clip crossfades over (`crossfade_overlaps`):
    /// that one, while it is to come or playing; this has no fade-out of its own.
    crossed_by: Option<CueId>,
    /// Held on its last frame (or past its time) for the clip that abuts it on
    /// its track, until that one comes in (`Engine::timeline_joins`).
    joined: bool,
    /// Ticking by a shared clock (`Engine::tick_shared`): the shared time at
    /// which its own time was 0. Its time is then the clock's since then, not a
    /// sum of ticks, nor its sound device's count. None otherwise (always, in
    /// the app as it is).
    anchor: Option<f64>,
    /// Ticking by a shared clock, a cue whose sound is playing: the shared time
    /// at which its sound's own time was 0, by what its device has been sent
    /// (`Voice::reached`). Its sound keeps to `anchor` within `SOUND_SLACK`
    /// (`Voice::keep_to`); the network test compares this between computers.
    sound_zero: Option<f64>,
    /// A timeline's clip: its own time less its clock's time (`clock_time`) as
    /// it was started or jumped, where both were exact. By a shared clock its
    /// time is kept at its clock's plus this (`pinned`).
    clock_offset: f64,
    /// In a show network, its file isn't on this computer yet: a card (or
    /// silence) keeps its place until the file is here (`cards.rs`).
    card: Option<Box<cards::CardState>>,
    /// A picture's blend mode and masks, and its mask file's picture
    /// (`engine/masks.rs`), copied from its cue each tick.
    pub mix: masks::CueMix,
}

/// Decoders for a new position in a cue that is playing. The old ones keep
/// going until these have a frame, so scrubbing doesn't flash black.
struct Seek {
    player: Option<VideoPlayer>,
    voice: Option<Voice>,
    base: f64,
    file_from: f64,
    spawned_at: Instant,
    /// Its length from there, when that changes with the jump (a timeline's
    /// clip jumped where it is by a seek of its timeline).
    duration: Option<Option<f64>>,
    /// The cue's time goes on as it was (a file that arrived while its card
    /// was up, taken up where the cue is by now): only the decoders' start is
    /// moved, not the cue's time.
    keep_time: bool,
    /// The course its new decoders play (`engine::slices`), the cue's once
    /// they come in: until then the old decoders play the old one.
    course: Option<CourseNow>,
}

impl ActiveCue {
    /// A cue playing by itself: no timeline run's clip, nor one a run's seek
    /// let go of and keeps up meanwhile (`outgoing_of`).
    pub(super) fn plays_by_itself(&self) -> bool {
        self.run.is_none() && self.outgoing_of.is_none()
    }

    /// Its time by a shared clock at `now` (`Engine::tick_shared`), if it keeps
    /// to one: one with an anchor (moved on while it is paused or held, so its
    /// time stands meanwhile), or a clip of a run whose clock follows the shared
    /// one (`runs`), whose time is its clock's while its content is on that
    /// clock. None while it jumps (until its new decoders are there), unless
    /// the jump keeps its time (a take-up), and when not ticking by a shared
    /// clock.
    fn pinned(
        &mut self,
        now: Option<f64>,
        paused: bool,
        dt: f64,
        runs: &HashSet<u64>,
        locked: &HashSet<u64>,
    ) -> Option<f64> {
        // A clip of a run whose clock follows timecode keeps to its clock
        // whatever the clock ticks by.
        let Some(now) = now else {
            return self
                .on_clock_of(paused, locked)
                .then_some(self.clock_time + self.clock_offset);
        };
        if let Some(anchor) = &mut self.anchor {
            if paused {
                *anchor += dt;
                return None;
            }
            // (While a jump is under way its time waits for it, except a
            // take-up that keeps its time: that goes on by the clock, the old
            // decoders playing, until the new come in at their time.)
            return (self.seeking.as_ref().is_none_or(|s| s.keep_time))
                .then(|| (now - *anchor).max(0.0));
        }
        self.on_clock_of(paused, runs)
            .then_some(self.clock_time + self.clock_offset)
    }

    /// A clip of one of `runs` whose content is on its clock now.
    fn on_clock_of(&self, paused: bool, runs: &HashSet<u64>) -> bool {
        self.run.is_some_and(|r| runs.contains(&r))
            && self.clip_zero.is_some()
            && !paused
            && !self.detached
            && !self.live_frozen
            && !self.held
            // (A take-up that keeps its time stays on the clock: the old
            // decoders play until the new come in at their time.)
            && self.seeking.as_ref().is_none_or(|s| s.keep_time)
    }

    /// The length of the bar for the cue if it can be scrubbed: a file that
    /// plays once (not a camera), or a still with a time; a loop with a set
    /// number of plays, all of them; a loop that never ends, one pass.
    pub fn scrub_length(&self, show: &Show) -> Option<f64> {
        if !self.started || self.stopping || self.held {
            return None;
        }
        let media = show.cue(self.cue_id)?.kind.media()?;
        // Live sound has no file to jump about in.
        let live_sound = matches!(show.cue(self.cue_id)?.kind, CueKind::LiveAudio(_));
        match &self.kind {
            ActiveKind::Video(v) if v.player.is_live() => None,
            ActiveKind::Video(_) | ActiveKind::Audio(_) if live_sound => None,
            // Played as slices: all of it once its length is known.
            ActiveKind::Video(_) | ActiveKind::Audio(_) if self.course.is_some() => {
                self.duration.filter(|d| *d > 0.0)
            }
            ActiveKind::Video(_) | ActiveKind::Audio(_) => {
                if media.loop_media {
                    let pass = self.pass_len?;
                    // Set plays: the whole of them. Forever: one pass.
                    Some(self.duration.filter(|d| *d > 0.0).unwrap_or(pass))
                } else {
                    self.duration.filter(|d| *d > 0.0)
                }
            }
            ActiveKind::Image(_) => self.duration.filter(|d| *d > 0.0),
            // A sound kept in silence (its output plays on other computers,
            // or its file isn't here yet): its time moves.
            ActiveKind::Wait if !media.loop_media && !live_sound => {
                self.duration.filter(|d| *d > 0.0)
            }
            _ => None,
        }
    }

    /// How far through the loop's passes it is, in the units of `pass_len`: its
    /// time, or with a keyframed speed the file's time that has been played.
    fn pass_time(&self) -> f64 {
        match &self.speed {
            Some(map) => map.media_at(self.elapsed) - map.media_at(self.lead),
            None => self.elapsed - self.lead,
        }
    }

    /// The time its opacity, motion and effect keyframes are read at: a
    /// timeline's clip's time by its run's clock (so they stand at a pause while
    /// its content runs on, and go on at GO), any other cue's own time. Speed
    /// keyframes are not read at it: they stay with the content.
    pub fn key_time(&self) -> f64 {
        if self.clip_zero.is_some() {
            self.clock_time
        } else {
            self.elapsed
        }
    }

    /// What the active panels show of it: (how far in, how long). A timeline
    /// clip whose end the clock keeps (`clocked`: a pause lies in it) and
    /// which is set to hold its last frame or loop when its content runs out
    /// (`RunOut::Hold`/`Loop`) lasts until the clock reaches its slot's end, so
    /// it is shown on that clock: its place in its slot and the slot's length,
    /// standing at a pause as its end does. One set to end (`RunOut::End`) ends
    /// when its content does if that comes first (it runs on through a
    /// free-run pause), so it is shown by its own time, as anything else is.
    pub fn panel_times(&self, show: &Show) -> (f64, Option<f64>) {
        if self.on_the_clock(show)
            && let (Some(zero), Some(end)) = (self.clip_zero, self.ends_at)
        {
            return (self.clock_time, Some((end - zero).max(0.0)));
        }
        (self.elapsed, self.duration)
    }

    /// Whether the panels show it on its timeline's clock (`panel_times`).
    pub fn on_the_clock(&self, show: &Show) -> bool {
        self.clocked
            && self.clip_zero.is_some()
            && self.ends_at.is_some()
            && show
                .cue(self.cue_id)
                .and_then(|c| c.kind.media())
                .is_some_and(|m| m.run_out != crate::timeline::RunOut::End)
    }

    /// Whether this is a loop that never ends, whose bar shows the pass.
    pub fn loops_forever(&self) -> bool {
        self.pass_len.is_some() && self.duration.is_none()
    }

    /// Where the bar is: the time into the cue, or for a loop that never
    /// ends the time into the current pass.
    pub fn bar_position(&self) -> f64 {
        match self.pass_len.filter(|_| self.loops_forever()) {
            Some(len) => self.pass_time().rem_euclid(len),
            None => self.elapsed,
        }
    }

    /// Which pass of a loop it is in, counting from 1.
    pub fn pass_number(&self) -> Option<u32> {
        let len = self.pass_len?;
        Some((self.pass_time() / len).floor() as u32 + 1)
    }

    /// Jumping in a cue starts its automatic fade-out over: it is at full
    /// level again until it comes round to fading out once more.
    fn restart_auto_fade(&mut self) {
        self.relevel = self.auto_faded;
        self.auto_faded = false;
    }
    /// A seek has been asked for and is not on screen yet.
    pub fn seeking(&self) -> bool {
        self.seeking.is_some()
    }
    pub fn output(&self) -> Option<OutputId> {
        match &self.kind {
            ActiveKind::Video(v) => v.output,
            ActiveKind::Image(i) => i.output,
            ActiveKind::Matte(m) => m.output,
            _ => None,
        }
    }
    fn is_visual(&self) -> bool {
        matches!(self.kind, ActiveKind::Video(_) | ActiveKind::Image(_))
    }
    /// The layer a picture is on (higher is on top); a dip's matte covers all.
    fn layer_no(&self) -> Option<i32> {
        match &self.kind {
            ActiveKind::Video(v) => Some(v.layer),
            ActiveKind::Image(i) => Some(i.layer),
            ActiveKind::Matte(_) => Some(i32::MAX),
            _ => None,
        }
    }
    /// Anything drawn on an output, including dip mattes.
    fn is_layer(&self) -> bool {
        self.is_visual() || matches!(self.kind, ActiveKind::Matte(_))
    }
    pub fn is_matte(&self) -> bool {
        matches!(self.kind, ActiveKind::Matte(_))
    }
    /// The sound decoded from its file (not a live source's): what the
    /// show network's timing of a start goes by (`net_started_sound`).
    pub(super) fn file_voice(&self) -> Option<&Voice> {
        match &self.kind {
            ActiveKind::Video(v) => v.voice.as_ref(),
            ActiveKind::Audio(v) => Some(v),
            _ => None,
        }
    }
    /// The voice its level, pause, fades and effects go to: a file's sound,
    /// or a live source's (`VideoPlayer::sound`).
    fn voice(&self) -> Option<&Voice> {
        match &self.kind {
            ActiveKind::Video(v) => v.voice.as_ref().or_else(|| v.player.sound()),
            ActiveKind::Audio(v) => Some(v),
            _ => None,
        }
    }
    /// Whether its sound is to be paused, with the show paused or not (`paused`):
    /// a held cue's is, except a frozen live input's, which goes on being taken in
    /// (muted) so that nothing is kept to be played late.
    fn voice_paused(&self, paused: bool) -> bool {
        paused || (self.hold && !self.live_frozen)
    }
    /// Hold it where it is (`live`: it is a live input, to be frozen too).
    fn freeze(&mut self, live: bool, paused: bool) {
        self.hold = true;
        self.live_frozen = live;
        if live && let ActiveKind::Video(v) = &mut self.kind {
            v.player.set_frozen(true);
        }
        if self.started
            && let Some(v) = self.voice()
        {
            v.set_paused(self.voice_paused(paused));
        }
    }
    /// Let it go on from where it was held.
    fn unfreeze(&mut self, paused: bool) {
        self.hold = false;
        if self.live_frozen
            && let ActiveKind::Video(v) = &mut self.kind
        {
            v.player.set_frozen(false);
        }
        self.live_frozen = false;
        if self.started
            && let Some(v) = self.voice()
        {
            v.set_paused(paused);
        }
    }
    fn fade_out_and_stop(&mut self, fade: f64, curve: Curve) {
        // A cue held by a control cue lets go to fade: its levels don't move while held.
        if self.hold {
            self.unfreeze(false);
        }
        if self.fade_base.is_none() {
            self.fade_base = Some(self.opacity.value);
        }
        self.opacity.ramp_to(0.0, fade, curve);
        self.volume.ramp_to(MIN_DB, fade, curve);
        self.stopping = true;
    }
    /// The ramps of its levels and geometry under way are the timeline run's
    /// that `clock` names: they move as its clock does (`Param::follow`).
    fn follow(&mut self, clock: Option<(u64, f64)>) {
        self.opacity.follow(clock);
        self.volume.follow(clock);
        if let Some(w) = &mut self.wipe {
            w.progress.follow(clock);
        }
        if let Some(lt) = &mut self.live_transform {
            lt.follow(clock);
        }
        if let Some(lp) = &mut self.live_place {
            lp.follow(clock);
        }
        for s in &mut self.screens {
            if let Some(p) = &mut s.exit {
                p.follow(clock);
            }
        }
    }
    /// Whether a ramp of its levels waits for a clock that stands.
    /// Note the level it began to fade out to stop from, the first time it
    /// does (a ramp that goes down, not one that holds it where it is).
    fn note_fade_base(&mut self) {
        if self.fade_base.is_none()
            && self.stopping
            && let Some((from, to, _, _)) = self.opacity.ramp_parts()
            && to < from
        {
            self.fade_base = Some(from);
        }
    }
    /// The share of its level it keeps as it fades out to stop: its level
    /// over the one it began from (0 once faded; 1 unless it is fading).
    fn fade_share(&self) -> f32 {
        match self.fade_base.filter(|_| self.stopping) {
            Some(b) if b > 0.0 => (self.opacity.value / b).clamp(0.0, 1.0),
            Some(_) => 0.0,
            None => 1.0,
        }
    }
    fn levels_wait(&self, clocks: &ClockSteps) -> bool {
        self.opacity.waits(clocks)
            || self.volume.waits(clocks)
            || self.wipe.as_ref().is_some_and(|w| w.progress.waits(clocks))
    }
}

pub struct PendingCue {
    pub cue_id: CueId,
    pub remaining: f64,
    pub total: f64,
    /// Not waiting out a time but for the file to be read (ffprobe), which
    /// takes a moment when the cue wasn't read ahead of GO.
    pub reading: Option<Reading>,
    /// Waiting for a timeline's clock (that run's instance), not counting down:
    /// it is due when the run's clock reaches `at`, and `remaining` is kept as
    /// the time to that.
    run: Option<u64>,
    /// Where on its timeline it starts (with `run`).
    at: f64,
    /// A timeline's clip that is invisible (or silent) until a fade cue raises it:
    /// not due by the clock, it is started by that fade (`timeline_wake`).
    waits_for_fade: bool,
    /// How it is to be started.
    start: StartAt,
}

/// A cue whose start waits for its file to be probed. The rest of the show
/// carries on meanwhile; the cue starts as soon as the answer is in.
pub struct Reading {
    pub file: PathBuf,
    pub since: Instant,
    /// If it is the second half of a dip, how to finish the dip.
    reveal: Option<(u64, f64)>,
    /// Ticking by a shared clock: the shared time it was fired at, which its
    /// time counts from once it starts; a timeline's clip, where its run's
    /// clock was then, which its time keeps to.
    shared: Option<f64>,
    clock: Option<f64>,
}

/// How long to wait for a file to be probed before giving up on the cue.
/// How long a cue whose preparation failed is left alone before another try.
const PREP_RETRY: Duration = Duration::from_secs(5);
const PROBE_LIMIT: Duration = Duration::from_secs(30);

/// When `cue` is a child of a "play in order" group and the child after it
/// crossfades in, how long that crossfade takes: the next child starts that
/// long before this one ends and the two fade across, instead of this one
/// fading out to black first (a slide show times its own slides).
///
/// A held next cue (a picture, text, a shape, a camera: see `holds`) is held
/// that much longer, so every child still ends when it did without the overlap
/// and the group's length is unchanged. A video can't play past its end, so a
/// group gets shorter by each crossfade into a video (`Engine::cue_duration`
/// counts it).
fn crossfade_into_next(show: &Show, cue: &Cue) -> Option<(CueId, f64)> {
    let group = show.cue(cue.parent?)?;
    match &group.kind {
        // (A shuffled one's next is the engine's: `Engine::crossfade_next`.)
        CueKind::Group(g) if g.mode == GroupMode::Playlist && g.slides.is_none() && !g.shuffle => {}
        _ => return None,
    }
    let kids = show.armed_children(group.id);
    let at = kids.iter().position(|c| c.id == cue.id)?;
    let next = kids.get(at + 1)?;
    crossfade_to(show, cue, next).map(|t| (next.id, t))
}

/// How long `next` crossfades in over `cue` when it follows it in a "play in
/// order" group, if it does.
fn crossfade_to(show: &Show, cue: &Cue, next: &Cue) -> Option<f64> {
    // A child with a wait of its own comes in by itself, after it.
    if next.pre_wait > 0.0 {
        return None;
    }
    let m = next.kind.media()?;
    // Only a picture is faded by the next picture's crossfade, and only one on the
    // same displays and layer: anything else has to fade itself out.
    let here = cue.kind.media()?;
    let picture = |k: &CueKind| !matches!(k.cue_type(), CueType::Audio | CueType::LiveAudio);
    let displays = |m: &MediaCue| {
        let mut d = m.displays(show);
        d.sort_by_key(|o| o.0);
        d
    };
    (picture(&cue.kind)
        && picture(&next.kind)
        && displays(here) == displays(m)
        && here.layer == m.layer
        && m.transition.hands_over()
        && m.fade_in > 0.0)
        .then_some(m.fade_in)
}

/// Whether a cue's length is a time it is held for (`MediaCue::end`), which
/// can be made longer, rather than the length of a file.
fn holds(kind: &CueKind) -> bool {
    matches!(
        kind,
        CueKind::Image(_)
            | CueKind::Text(_)
            | CueKind::Shape(_)
            | CueKind::Camera(_)
            | CueKind::Shader(_)
    )
}

/// How many of the cues wanted are children of a group.
fn group_children_wanted(wanted: &[CueId], show: &Show) -> usize {
    wanted
        .iter()
        .filter(|id| show.cue(**id).is_some_and(|c| c.parent.is_some()))
        .count()
}

/// What a preload was made for. It is reused only if the cue still asks for
/// the same decoding (see `MediaCue::decodes_like`), so dragging a volume or
/// opacity slider doesn't restart the decoders on every frame.
/// A camera's device and mode (the size, the rate, the format, the mode
/// code), and its sound (played, from which input and channel).
type CameraSig = (
    String,
    u32,
    u32,
    u32,
    CaptureFormat,
    String,
    (bool, Option<String>, u16),
);

#[derive(Clone)]
struct PrepSig {
    media: MediaCue,
    size: (u32, u32),
    /// A camera's device and mode, which a file cue doesn't have.
    camera: Option<CameraSig>,
    /// A 16-bit display shows it (`Engine::deep_outputs`): a film of more
    /// than 8 bits is decoded at 10 (an image sequence at 16), a still of
    /// more than 8 bits at 16.
    deep: bool,
}

impl PartialEq for PrepSig {
    fn eq(&self, other: &PrepSig) -> bool {
        self.size == other.size
            && self.deep == other.deep
            && self.camera == other.camera
            && self.media.decodes_like(&other.media)
    }
}

enum PreparedKind {
    Video {
        player: VideoPlayer,
        voice: Option<Voice>,
    },
    Image(Receiver<Result<RgbaImage, String>>),
    Audio(Voice),
    /// A title being drawn on a thread (at 4K it takes tens of milliseconds).
    Text(Receiver<Result<RgbaImage, String>>),
    /// In a show network, a picture whose file isn't on this computer yet:
    /// the card drawn in its place (`cards.rs`).
    Card(Receiver<Result<RgbaImage, String>>),
    /// The same for a sound: silence that keeps its time.
    Silent,
    /// A shader cue's file being read (`engine::shader`).
    Shader(Receiver<Result<crate::shader::ShaderSource, String>>),
    /// In a show network, a sound whose output plays on other computers only:
    /// it keeps its time here in silence, so it is playing here as on the
    /// primary (not missing, nor started again and again by `net_correct`).
    Elsewhere,
}

struct Prepared {
    /// How long one pass of a loop is, for jumping about in it.
    pass_len: Option<f64>,
    /// Played as slices: its course (`engine::slices`).
    course: Option<CourseNow>,
    speed: Option<std::sync::Arc<crate::speed::SpeedMap>>,
    cue_id: CueId,
    sig: PrepSig,
    kind: PreparedKind,
    duration: Option<f64>,
    /// Something the operator should be told when the cue starts (its sound
    /// couldn't be started, say), though it can play.
    warning: Option<String>,
    /// The clip time a keyframed speed is followed from (`SpeedPlan::t0`).
    t0: f64,
    /// Seconds into the file past the in point at which the decoders begin.
    file_from: f64,
    /// The clip time it was got ready for (`prepare_from`'s `shift`) and the
    /// lead-in that counts from: a timeline's jump has the clips it lands in
    /// got ready part way in (`Engine::timeline_jump_wanted`).
    shift: f64,
    lead: f64,
}

impl Prepared {
    /// Got ready to play from its in point (where its content begins).
    fn at_in_point(&self) -> bool {
        (self.shift - self.lead).abs() < 1e-9
    }

    /// Whether it does for a start at clip time `shift` with lead-in `lead`:
    /// from the in point, any got ready so (with a keyframed speed, followed from
    /// the same time); part way in, one got ready for just that place.
    fn fits(&self, shift: f64, lead: f64) -> bool {
        if (shift - lead).abs() < 1e-9 {
            self.at_in_point() && (self.speed.is_none() || (self.t0 - shift).abs() < 1e-9)
        } else {
            (self.shift - shift).abs() < 1e-6 && (self.lead - lead).abs() < 1e-6
        }
    }
}

/// Where the playheads were, put aside while a test show runs.
pub struct ListState {
    playhead: Option<CueId>,
    /// The played marks (a test's cues leave none on the show).
    played: HashSet<CueId>,
    active_list: u32,
    list_playheads: HashMap<u32, Option<CueId>>,
    paused: bool,
    runs: timeline::Runs,
    draws: draws::Draws,
}

pub enum CueStatus {
    Idle,
    PreWait { remaining: f64, total: f64 },
    Playing { elapsed: f64, duration: Option<f64> },
}

pub struct LayerRef<'a> {
    pub instance: u64,
    pub opacity: f32,
    pub fit: Fit,
    pub transform: LayerTransform,
    pub color: ColorAdjust,
    pub fx: VideoFx,
    pub source: LayerSource<'a>,
    /// The cue it plays.
    pub cue: CueId,
    /// Its blend mode and masks (`engine/masks.rs`).
    pub mix: &'a masks::CueMix,
    /// It shows a card for a file not here yet (its own or its mask's):
    /// drawn whole, never blended or masked, and no track matte.
    pub carded: bool,
    /// Its picture is the card for its mask file (`source` is the card's,
    /// whose versions count apart from the cue's own picture's).
    pub mask_card: bool,
    /// It is in a ring of track mattes (`masks::find_mattes`): drawn
    /// without its mask picture.
    pub matte_cycle: bool,
    /// Its track matte: the layer (by instance) of the cue it takes as its
    /// mask picture, on this display. None with no track matte, or with one
    /// whose cue isn't up here (then nothing shows through it).
    pub matte: Option<u64>,
    /// It is another layer's track matte here: its picture masks that layer
    /// and is not drawn itself.
    pub is_matte: bool,
    /// The wipe it is entering by, while that is under way (`show::wipes`).
    pub wipe: Option<crate::show::WipeAt>,
}

pub enum LayerSource<'a> {
    Video(&'a VideoPlayer),
    /// A shader cue's picture, drawn by its shader (`crate::shader`).
    Shader(&'a shader::ShaderPlay),
    /// The picture and its version (see `ImageState::version`).
    Image(&'a Arc<RgbaImage>, u64),
    Solid([u8; 4]),
}

/// What asking a camera for its modes came to.
pub type ModesAnswer = Result<Vec<camera::DeviceMode>, String>;

pub struct Engine {
    pub ff: Option<Ffmpeg>,
    /// How every clip's frames kept up with their clocks this run
    /// (`media::video::Keeping`): Test Mode's ceiling part reads it.
    keeping: crate::media::video::Keeping,
    pub audio: AudioOut,
    pub active: Vec<ActiveCue>,
    pub pending: Vec<PendingCue>,
    /// The playhead of the cue list being worked (`active_list`).
    pub playhead: Option<CueId>,
    /// Keyframed speeds' maps, kept while the keyframes are as they were (tabulating one
    /// is work, and the cue list asks for every cue's length every frame).
    speed_maps: HashMap<CueId, (Animated, std::sync::Arc<crate::speed::SpeedMap>)>,
    /// The cue list GO, the playhead and the transport are for.
    pub active_list: u32,
    /// The playheads the other cue lists have been left at.
    list_playheads: HashMap<u32, Option<CueId>>,
    pub paused: bool,
    pub messages: VecDeque<(Instant, String)>,
    /// A copy of the log for a test's file, while one is wanted.
    log_tap: Option<Vec<(Instant, String)>>,
    /// What went wrong while the tap was on (`problem`), for Test Mode's checks.
    problem_tap: Vec<String>,
    /// What the log has said of each cue playing, by instance: its name, and
    /// whether it has been said to be playing and to be on its way out.
    logged: HashMap<u64, (String, bool, bool)>,
    /// Current size of each open output window, used to pick decode resolution.
    pub output_sizes: HashMap<OutputId, (u32, u32)>,
    /// The displays whose cues a 16-bit display shows (`Show::decodes_deep`,
    /// set by the app with the sizes): a film of more than 8 bits sent to
    /// one is decoded at 10.
    pub deep_outputs: std::collections::HashSet<OutputId>,
    pub probe: ProbeCache,
    /// Where the last tick's time went (the main loop names it when it stalls).
    pub crumbs: crate::crumbs::Crumbs,
    /// The cue whose part of the last tick took longest, and how long.
    slowest_cue: Option<(CueId, Duration)>,
    /// The sound of each file, drawn in the inspector for setting in and out points.
    pub waveforms: WaveformCache,
    prepared: Vec<Prepared>,
    /// Cues whose preparation failed, and when: not tried again with the same
    /// settings for a few seconds, so a bad file isn't retried every tick.
    failed_preps: HashMap<CueId, (PrepSig, Instant)>,
    next_instance: u64,
    /// Jumps within a playing cue that have landed (a seek, a timeline's jump
    /// carrying a clip): with `started_total`, `jolts`.
    seeks: u64,
    /// `started_total` when the show was last opened (`show_opened`).
    started_before_show: u64,
    /// The cues that have started since the show was opened or the marks
    /// were cleared (`has_played`, the cue list's played marks). Never saved.
    played: HashSet<CueId>,
    /// Cues started early to crossfade over the child ahead of them in a "play
    /// in order" group, and by how much (see `ActiveCue::extra_hold`).
    started_early: HashMap<CueId, f64>,
    /// Cameras found on this machine (the test picture first), and a scan under way.
    cameras: Vec<String>,
    camera_scan: Option<Receiver<Vec<String>>>,
    scanned: bool,
    /// The modes asked of a camera (which device, and the answer when it
    /// comes: a person is choosing one).
    mode_query: Option<(String, Receiver<ModesAnswer>)>,
    modes: Option<(String, ModesAnswer)>,
    /// Follows incoming timecode (MIDI Time Code or LTC) and says which cues
    /// it reaches.
    pub timecode: Follower,
    /// Which source of timecode is followed, and its last position.
    pub incoming: crate::timecode::Incoming,
    /// Follows the time of day for cues with a clock time.
    clock: ClockFollower,
    /// Where send cues' messages go.
    outbox: Outbox,
    /// Cues asked to fire while one is being fired (a continue, a group's
    /// children), taken in order once it has started. Starting them from
    /// inside each other would nest once per cue, and a long chain of
    /// auto-continues (or of auto-follows that fail at once, say with their
    /// media missing) would run out of stack.
    fire_queue: VecDeque<CueId>,
    firing: bool,
    /// Cues a control cue asked to be got ready ahead of time (kept ready
    /// until they are fired or reset).
    loads: HashSet<CueId>,
    /// Changes to the show that control cues ask for (the engine only reads
    /// the show); the app makes them after each tick.
    edits: Vec<ShowEdit>,
    /// The variant choices switched to (`show::variants`), by set: what the
    /// engine plays with ahead of the show, which takes them after the tick
    /// (`ShowEdit::Choose`), so a cue a "Set Language" control cue continues
    /// into plays the new choice. A set not here plays the show's choice.
    chosen: BTreeMap<u32, u32>,
    /// The shared time each set was last switched here (a command, a control
    /// cue): a heartbeat the primary stamped before it is older news
    /// (`take_choices`).
    switched_at: BTreeMap<u32, f64>,
    /// The shape of the show's variant sets the engine's choices are for
    /// (ids and names, not the choices in use: `take_show_variants`).
    variant_shape: Option<u64>,
    /// The timelines' runs: their clocks and states (see `engine/timeline.rs`).
    runs: timeline::Runs,
    /// Ticking by a shared clock (`tick_shared`, the network sync trial): None
    /// unless that is called, so `tick` is as it always was.
    sync: Option<SharedTime>,
    /// Ticking by a shared clock: the shared time each cue last came to its
    /// end by itself, for what it leads to (`ended_at`); kept `ENDED_KEPT`.
    net_ended: HashMap<CueId, f64>,
    /// In a show network: the gate on the engine's entry points (`engine/net.rs`).
    net: net::NetGate,
    /// A media finder of its own (tests); else the app's, if this computer
    /// takes its media from a show network's primary (`net::media`).
    media_finder: Option<std::sync::Arc<dyn crate::net::media::Finder>>,
    /// Image sequences' frames as the finder last said, by the finder's
    /// generation (`cards::local_media`): not asked frame by frame each tick.
    seq_frames: cards::SeqFrames,
    /// The show's "transfer cards" setting, as of the last tick (off: black).
    transfer_cards: bool,
    /// Mask files read ahead with the preloads (`update_preload`), by cue:
    /// taken into the cue's `ActiveCue::mix` when it starts.
    mask_preloads: HashMap<CueId, masks::CueMix>,
    /// Where the 3D stage's moved screens are (`engine/screens.rs`).
    screens: screens::Screens,
    /// Each bus's level now (`engine/buses.rs`).
    buses: buses::BusLevels,
    /// The override controls' masters (`crate::masters`, `engine/masters.rs`):
    /// per run, never the show's.
    masters: crate::masters::Masters,
    /// The speakers of the buses placed in the room (`engine/place.rs`).
    rooms: place::Rooms,
    /// The audition's engine (`crate::audition`): it sends nothing (no send
    /// cue, no timecode, no LTC) and opens no live input; `would_send` says
    /// in words what it would have done instead.
    audition: bool,
    /// What the audition's cues would have sent, or why one wasn't played,
    /// by cue (taken by `take_would_send`).
    would_send: Vec<(CueId, String)>,
    /// Values set from outside gliding on playing cues (`engine/outside.rs`).
    outside: outside::Glides,
    /// The random choices of groups: the seed and each group's count
    /// (`engine/draws.rs`). A follower takes the primary's.
    draws: draws::Draws,
}

/// Where the shared clock was at the last `Engine::tick_shared`.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
struct SharedTime {
    /// The shared time of this tick (while it runs) or of the last one.
    now: f64,
}

/// Why the audition doesn't play a cue of this kind, if it doesn't: a live
/// input or camera the house may be using is never opened a second time.
fn audition_refuses(kind: &CueKind) -> Option<&'static str> {
    match kind {
        CueKind::Camera(_) => {
            Some("not auditioned: a camera cue would open the camera, which the house may be using")
        }
        CueKind::LiveAudio(_) => Some(
            "not auditioned: a live sound cue would open the audio input, which the house may \
             be using",
        ),
        _ => None,
    }
}

/// What a timecode cue would send, in words (the audition's).
fn timecode_words(t: &crate::show::TimecodeCue) -> String {
    let mut what = Vec::new();
    if t.sends.mtc() {
        what.push(format!(
            "MIDI Time Code from {} at {} on {}",
            t.start,
            t.rate.label_drop(t.drop_frame),
            t.port.as_deref().unwrap_or("(no MIDI output)")
        ));
    }
    if t.sends.ltc() {
        what.push(format!(
            "LTC from {} at {} on channel {} of its audio output",
            t.start,
            t.rate.label_drop(t.drop_frame),
            u32::from(t.ltc_channel) + 1
        ));
    }
    if what.is_empty() {
        "would send no timecode".to_string()
    } else {
        format!("would send {}", what.join(" and "))
    }
}

/// A change to the show asked for by a control cue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShowEdit {
    /// Arm (true) or disarm (false) a cue.
    Arm(CueId, bool),
    /// Put a variant set's choice in use (`set`, `choice`): a control cue's,
    /// or a switch sent to every computer (`Engine::choose`).
    Choose(u32, u32),
}

impl ShowEdit {
    /// Make the change in `show`; whether it changed.
    pub fn apply(self, show: &mut Show) -> bool {
        match self {
            ShowEdit::Arm(id, on) => match show.cues.iter_mut().find(|c| c.id == id) {
                Some(c) if c.armed != on => {
                    c.armed = on;
                    true
                }
                _ => false,
            },
            ShowEdit::Choose(set, choice) => show.choose(set, choice),
        }
    }
}

impl Engine {
    /// An engine with no ffmpeg and no audio device, for tests.
    #[cfg(test)]
    pub fn for_tests() -> Engine {
        Engine {
            ff: None,
            audio: AudioOut::disabled(),
            active: Vec::new(),
            pending: Vec::new(),
            playhead: None,
            speed_maps: HashMap::new(),
            active_list: 0,
            list_playheads: HashMap::new(),
            paused: false,
            messages: VecDeque::new(),
            log_tap: None,
            problem_tap: Vec::new(),
            logged: HashMap::new(),
            output_sizes: HashMap::new(),
            deep_outputs: Default::default(),
            probe: ProbeCache::default(),
            crumbs: crate::crumbs::Crumbs::new(),
            slowest_cue: None,
            waveforms: WaveformCache::default(),
            prepared: Vec::new(),
            failed_preps: HashMap::new(),
            next_instance: 1,
            seeks: 0,
            started_before_show: 0,
            played: HashSet::new(),
            keeping: Default::default(),
            started_early: HashMap::new(),
            cameras: vec![TEST_PATTERN_DEVICE.to_string()],
            camera_scan: None,
            scanned: false,
            mode_query: None,
            modes: None,
            timecode: Follower::default(),
            incoming: Default::default(),
            clock: ClockFollower::default(),
            outbox: Outbox::recording(),
            fire_queue: VecDeque::new(),
            firing: false,
            loads: HashSet::new(),
            edits: Vec::new(),
            chosen: BTreeMap::new(),
            switched_at: BTreeMap::new(),
            variant_shape: None,
            runs: timeline::Runs::default(),
            sync: None,
            net_ended: HashMap::new(),
            net: net::NetGate::default(),
            media_finder: None,
            seq_frames: Default::default(),
            transfer_cards: true,
            mask_preloads: HashMap::new(),
            screens: screens::Screens::default(),
            buses: buses::BusLevels::default(),
            masters: Default::default(),
            rooms: place::Rooms::default(),
            audition: false,
            would_send: Vec::new(),
            outside: outside::Glides::default(),
            draws: draws::Draws::default(),
        }
    }

    pub fn new() -> Engine {
        let ff = Ffmpeg::locate();
        match &ff {
            Some(f) => {
                log::info!("using ffmpeg at {}", f.ffmpeg.display());
                f.warm_deinterlacer();
            }
            None => log::error!("ffmpeg not found"),
        }
        Engine::with_parts(ff, AudioOut::new(), Outbox::new())
    }

    /// The audition's engine (`crate::audition`): its sound on `audio` (the
    /// audition output, or a silent one), an outbox that sends nothing, its
    /// instances numbered apart from the show's (`AUDITION_INSTANCES`), and
    /// it never sends, plays timecode or opens a live input.
    pub fn for_audition(ff: Option<Ffmpeg>, audio: AudioOut) -> Engine {
        let mut e = Engine::with_parts(ff, audio, Outbox::dry());
        e.audition = true;
        e.next_instance = AUDITION_INSTANCES;
        e
    }

    fn with_parts(ff: Option<Ffmpeg>, audio: AudioOut, outbox: Outbox) -> Engine {
        Engine {
            ff,
            audio,
            active: Vec::new(),
            pending: Vec::new(),
            playhead: None,
            speed_maps: HashMap::new(),
            active_list: 0,
            list_playheads: HashMap::new(),
            paused: false,
            messages: VecDeque::new(),
            log_tap: None,
            problem_tap: Vec::new(),
            logged: HashMap::new(),
            output_sizes: HashMap::new(),
            deep_outputs: Default::default(),
            probe: ProbeCache::default(),
            crumbs: crate::crumbs::Crumbs::new(),
            slowest_cue: None,
            waveforms: WaveformCache::default(),
            prepared: Vec::new(),
            failed_preps: HashMap::new(),
            next_instance: 1,
            seeks: 0,
            started_before_show: 0,
            played: HashSet::new(),
            keeping: Default::default(),
            started_early: HashMap::new(),
            cameras: vec![TEST_PATTERN_DEVICE.to_string()],
            camera_scan: None,
            scanned: false,
            mode_query: None,
            modes: None,
            timecode: Follower::default(),
            incoming: Default::default(),
            clock: ClockFollower::default(),
            outbox,
            fire_queue: VecDeque::new(),
            firing: false,
            loads: HashSet::new(),
            edits: Vec::new(),
            chosen: BTreeMap::new(),
            switched_at: BTreeMap::new(),
            variant_shape: None,
            runs: timeline::Runs::default(),
            sync: None,
            net_ended: HashMap::new(),
            net: net::NetGate::default(),
            media_finder: None,
            seq_frames: Default::default(),
            transfer_cards: true,
            mask_preloads: HashMap::new(),
            screens: screens::Screens::default(),
            buses: buses::BusLevels::default(),
            masters: Default::default(),
            rooms: place::Rooms::default(),
            audition: false,
            would_send: Vec::new(),
            outside: outside::Glides::default(),
            draws: draws::Draws::fresh(),
        }
    }

    /// The cameras this machine has. The first call starts a scan on a
    /// background thread (ffmpeg takes a moment to list devices), so the
    /// list fills in a little after the picker is first opened.
    pub fn cameras(&mut self) -> &[String] {
        if let Some(rx) = &self.camera_scan
            && let Ok(list) = rx.try_recv()
        {
            self.cameras = list;
            self.camera_scan = None;
        }
        if !self.scanned {
            self.refresh_cameras();
        }
        &self.cameras
    }

    /// The Blackmagic devices this FFmpeg can send to, found on a thread (it runs
    /// FFmpeg, which can take a while): the answer arrives on the channel.
    pub fn decklink_outputs_later(&self) -> crossbeam_channel::Receiver<Vec<String>> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ff = self.ff.clone();
        let _ = std::thread::Builder::new()
            .name("decklink-outputs".into())
            .spawn(move || {
                let list = ff
                    .as_ref()
                    .map(camera::list_decklink_outputs)
                    .unwrap_or_default();
                let _ = tx.send(list);
            });
        rx
    }

    /// Ask `device` what modes it offers, on a background thread (it takes a
    /// second or two). The answer is `camera_modes`.
    pub fn query_camera_modes(&mut self, device: &str) {
        let Some(ff) = self.ff.clone() else {
            self.modes = Some((device.to_string(), Err("ffmpeg not found".into())));
            return;
        };
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.mode_query = Some((device.to_string(), rx));
        self.modes = None;
        let device = device.to_string();
        let _ = std::thread::Builder::new()
            .name("camera-modes".into())
            .spawn(move || {
                let _ = tx.send(camera::list_modes(
                    &ff,
                    camera::Platform::current(),
                    &device,
                ));
            });
    }

    /// What asking `device` for its modes came to: `None` if not asked (or
    /// asked of another device), `Some(None)` while the answer is awaited.
    pub fn camera_modes(&mut self, device: &str) -> Option<Option<&ModesAnswer>> {
        if let Some((asked, rx)) = &self.mode_query
            && let Ok(answer) = rx.try_recv()
        {
            self.modes = Some((asked.clone(), answer));
            self.mode_query = None;
        }
        if self.mode_query.as_ref().is_some_and(|(d, _)| d == device) {
            return Some(None);
        }
        self.modes
            .as_ref()
            .filter(|(d, _)| d == device)
            .map(|(_, answer)| Some(answer))
    }

    /// Look for cameras again, e.g. after plugging one in.
    pub fn refresh_cameras(&mut self) {
        self.scanned = true;
        let Some(ff) = self.ff.clone() else { return };
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.camera_scan = Some(rx);
        let _ = std::thread::Builder::new()
            .name("camera-scan".into())
            .spawn(move || {
                let _ = tx.send(camera::list_devices(&ff));
            });
    }

    /// The clock now reads `now`: fire the cues whose time of day has just passed.
    /// `gap` is the seconds since the last look, by a steady clock (see
    /// `ClockFollower::advance_after`).
    pub fn on_clock(&mut self, show: &Show, now: TimeOfDay, gap: f64) {
        let triggers: Vec<(CueId, TimeOfDay)> = show
            .cues
            .iter()
            .filter_map(|c| c.clock.map(|t| (c.id, t)))
            .collect();
        for id in self.clock.advance_after(&triggers, now, gap) {
            self.fire(show, id);
        }
    }

    /// A timecode cue's LTC: a voice on its audio output's channel, made from
    /// its start at its rate and counting, at its level. Paused until the
    /// tick lets it go with the show.
    fn start_ltc(&self, t: &crate::show::TimecodeCue) -> Result<Voice, String> {
        let rate = self
            .audio
            .sample_rate(t.ltc_output)
            .ok_or_else(|| "its audio output isn't open".to_string())?;
        let mut encoder = crate::ltc::Encoder::new(t.start, t.rate, t.drop_frame, rate);
        encoder.set_amplitude(crate::show::db_to_gain(t.ltc_db));
        self.audio
            .spawn_generated_voice(Box::new(encoder), 1.0, (t.ltc_output, t.ltc_channel))
            .map_err(|e| format!("{e:#}"))
    }

    /// MIDI Time Code reached `tc`: fire the cues set for the time it has just
    /// passed. MTC's 29.97 says nothing of how its frames are numbered: drop
    /// frame if the show says so (*29.97 is drop frame*), else non-drop, as
    /// NewQ's own timecode cue sends it unless asked.
    pub fn on_timecode(&mut self, show: &Show, tc: Timecode, rate: Rate) {
        let drop = rate.drops(show.remote.mtc_drop);
        // The quarter frames say the frame two before; two on was counted
        // without leaving numbers out. A drop-frame clock leaves 00 and 01
        // out at most minutes: counted again as it counts.
        let tc = if drop {
            let day = 24 * 3600 * u64::from(rate.nominal());
            let said = Timecode::from_count(tc.count(rate, false) + day - 2, rate, false);
            said.later(2, rate, true)
        } else {
            tc
        };
        self.on_code(show, Source::Mtc, tc, rate, drop);
    }

    /// The MIDI Time Code source located to `tc` (a full frame message).
    pub fn on_timecode_locate(&mut self, tc: Timecode, rate: Rate) {
        if self.incoming.accept(Source::Mtc) {
            self.timecode.locate(tc, rate);
        }
    }

    /// Timecode from `from` reached `tc`: if it is the source followed (with
    /// both followed, the one running), fire the cues set for the time it has
    /// just passed, and timelines that follow timecode follow it.
    pub fn on_code(&mut self, show: &Show, from: Source, tc: Timecode, rate: Rate, drop: bool) {
        self.on_code_late(show, from, tc, rate, drop, 0.0);
    }

    /// `on_code`, for a position the source was at `late` seconds ago (LTC:
    /// the input's samples read since its frame ended).
    pub fn on_code_late(
        &mut self,
        show: &Show,
        from: Source,
        tc: Timecode,
        rate: Rate,
        drop: bool,
        late: f64,
    ) {
        if !self.incoming.arrived(from, tc, rate, drop, late) {
            return;
        }
        let triggers: Vec<(CueId, Timecode)> = show
            .cues
            .iter()
            .filter_map(|c| c.timecode.map(|t| (c.id, t)))
            .collect();
        for id in self.timecode.advance(&triggers, tc, rate) {
            self.fire(show, id);
        }
    }

    pub fn log(&mut self, msg: impl Into<String>) {
        self.say(log::Level::Info, msg.into());
    }

    /// `log`, for something that went wrong (a cue that failed, a device
    /// lost): the same line in the status bar, a warning in the log file.
    pub fn problem(&mut self, msg: impl Into<String>) {
        self.say(log::Level::Warn, msg.into());
    }

    fn say(&mut self, level: log::Level, msg: String) {
        log::log!(level, "{msg}");
        if level <= log::Level::Warn && self.log_tap.is_some() && self.problem_tap.len() < 500 {
            self.problem_tap.push(msg.clone());
        }
        if let Some(tap) = &mut self.log_tap {
            tap.push((Instant::now(), msg.clone()));
        }
        self.messages.push_back((Instant::now(), msg));
        while self.messages.len() > 50 {
            self.messages.pop_front();
        }
    }

    pub fn is_active(&self) -> bool {
        !self.active.is_empty() || !self.pending.is_empty() || self.timeline_busy()
    }

    /// Whether this is the audition's engine (`Engine::for_audition`).
    #[cfg(test)]
    pub fn is_audition(&self) -> bool {
        self.audition
    }

    /// What the audition's cues would have sent (or why one wasn't played)
    /// since the last call, by cue. Always empty for the show's engine.
    pub fn take_would_send(&mut self) -> Vec<(CueId, String)> {
        std::mem::take(&mut self.would_send)
    }

    pub fn probe_state(&mut self, path: &Path) -> &ProbeState {
        self.probe.get(self.ff.as_ref(), path)
    }

    /// What is known of a cue's media: `probe_state` of its file, or of an
    /// image sequence's first frame with the sequence's length and rate put
    /// in (`MediaCue::as_read`).
    pub fn media_probe(&mut self, m: &MediaCue) -> ProbeState {
        if m.sequence_here().is_none() {
            return self.probe_state(&m.file).clone();
        }
        match self.probe.get(self.ff.as_ref(), &m.probe_file()) {
            ProbeState::Ready(info) => ProbeState::Ready(m.as_read(info)),
            other => other.clone(),
        }
    }

    /// `MediaCue::speed_map`, kept while the cue's keyframes don't change.
    fn speed_map_cached(
        &mut self,
        id: CueId,
        m: &MediaCue,
    ) -> Option<std::sync::Arc<crate::speed::SpeedMap>> {
        if !m.rate.is_animated() {
            self.speed_maps.remove(&id);
            return None;
        }
        if let Some((keys, map)) = self.speed_maps.get(&id)
            && *keys == m.rate
        {
            return Some(map.clone());
        }
        let map = m.speed_map()?;
        // A few cues at a time have keyframed speeds; a show of thousands doesn't keep thousands.
        if self.speed_maps.len() > 256 {
            self.speed_maps.clear();
        }
        self.speed_maps.insert(id, (m.rate.clone(), map.clone()));
        Some(map)
    }

    /// Duration of a cue's action, if it can be known. `Some(None)` = infinite.
    /// For a timeline's clip that waits for its fade-in it is the length of its
    /// content, which begins at the end of its lead-in (`model::clips` adds the
    /// lead-in); a timeline group's length includes its clips' lead-ins.
    pub fn cue_duration(&mut self, show: &Show, cue: &Cue) -> Option<Option<f64>> {
        // (The length of the variant choice's file, a cue following a set:
        // read by its path, no copy of the cue.)
        let alt = cue.played_file(self.choice_for(show, cue)).cloned();
        match &cue.kind {
            CueKind::Video(m) | CueKind::Audio(m) => {
                // (An image sequence's length is its own: no file to read.)
                let total = match m.sequence_here() {
                    Some(seq) => Some(seq.duration()),
                    None => match self.probe_state(alt.as_ref().unwrap_or(&m.file)) {
                        ProbeState::Ready(info) => info.duration,
                        _ => None,
                    },
                };
                let rate = m.speed();
                // File seconds to the cue's own, at a steady speed or along
                // the keyframes. With keyframes and a lead-in, the file starts
                // at clip time V, so `file` seconds of it take until the time
                // whose integral is `M(V) + file` (as `timeline::edit` trims).
                let map = self.speed_map_cached(cue.id, m);
                let lead = if map.is_some() {
                    timeline::lead_of(show, cue)
                } else {
                    0.0
                };
                let cue_secs = |file: f64| match &map {
                    Some(map) => map.time_for(map.media_at(lead) + file) - lead,
                    None => file / rate,
                };
                // As slices: their passes in all (None while one goes round until devamped).
                if let Some(plan) = m.slice_plan(total, matches!(cue.kind, CueKind::Audio(_))) {
                    let none = crate::media::slices::Leaves::default();
                    return Some(plan.total(&none).map(cue_secs));
                }
                match m.playback(total) {
                    // Without an out point or a known length there's nothing to count.
                    Playback::Once { duration: None } => {
                        Some(Some(cue_secs((total? - m.start).max(0.0))))
                    }
                    pb => Some(pb.total(None).map(cue_secs)),
                }
            }
            CueKind::Image(m) => Some(m.end.filter(|d| *d > 0.0)),
            CueKind::Text(t) => Some(t.media.end.filter(|d| *d > 0.0)),
            CueKind::Shape(s) => Some(s.media.end.filter(|d| *d > 0.0)),
            CueKind::Shader(s) => Some(s.media.end.filter(|d| *d > 0.0)),
            CueKind::Camera(c) => Some(c.media.end.filter(|d| *d > 0.0)),
            CueKind::LiveAudio(c) => Some(c.media.end.filter(|d| *d > 0.0)),
            CueKind::Fade(f) => Some(Some(f.duration)),
            CueKind::Screen(s) => Some(Some(screens::length(s))),
            CueKind::Wait(w) => Some(Some(w.duration)),
            CueKind::Timecode(t) => Some((t.duration > 0.0).then_some(t.duration)),
            // (One this NewQ can't read doesn't play here: it takes no time.)
            CueKind::Stop(_) | CueKind::Send(_) | CueKind::Control(_) | CueKind::Unknown(_) => {
                Some(Some(0.0))
            }
            // Slide show: the slides are timed to end together with the last.
            CueKind::Group(g) if g.slides.is_some_and(|s| s.advance == Advance::OnGo) => Some(None),
            CueKind::Group(g) if g.slides.is_some() => Some(Some(show.slides_length(cue.id))),
            // (A newer NewQ's mode doesn't play here: it takes no time.)
            CueKind::Group(g) if matches!(g.mode, GroupMode::Other(_)) => Some(Some(0.0)),
            // Round until it is stopped.
            CueKind::Group(g) if g.loops() && !show.armed_children(cue.id).is_empty() => Some(None),
            CueKind::Group(g) if matches!(g.mode, GroupMode::Random | GroupMode::Enter) => {
                // Random: the one picked, known only when all are as long.
                // Enter: the first child (the rest are GO's).
                let children = show.armed_children(cue.id);
                let take = if g.mode == GroupMode::Enter {
                    1
                } else {
                    children.len()
                };
                let mut length = None;
                for child in children.iter().take(take) {
                    let Some(d) = self.cue_duration(show, child)? else {
                        return Some(None);
                    };
                    let t = child.pre_wait + d;
                    if length.is_some_and(|l: f64| (l - t).abs() > 1e-6) {
                        return Some(None);
                    }
                    length = Some(t);
                }
                Some(Some(length.unwrap_or(0.0)))
            }
            CueKind::Group(g) => {
                // Timeline: until the last child ends. Playlist: all of them in
                // turn (a shuffled one in any order: no crossfade is counted).
                let mut total = 0.0_f64;
                let children = show.armed_children(cue.id);
                for (i, child) in children.iter().enumerate() {
                    let Some(d) = self.cue_duration(show, child)? else {
                        return Some(None);
                    };
                    // A timeline's clip that waits for its fade-in plays its
                    // content after its lead-in.
                    let together = g.mode == GroupMode::Timeline;
                    let lead = if together {
                        timeline::lead_of(show, child)
                    } else {
                        0.0
                    };
                    let t = child.pre_wait + lead + d;
                    total = if together { total.max(t) } else { total + t };
                    // A video that crossfades over the one before it starts that
                    // much early and can't be held longer to make up for it.
                    if g.mode == GroupMode::Playlist
                        && !holds(&child.kind)
                        && let Some(before) = i.checked_sub(1).and_then(|b| children.get(b))
                        && let Some((next, overlap)) = crossfade_into_next(show, before)
                        && next == child.id
                    {
                        total -= overlap;
                    }
                }
                Some(Some(total))
            }
        }
    }

    pub fn status(&self, id: CueId) -> CueStatus {
        if let Some(a) = self.active.iter().rev().find(|a| a.cue_id == id) {
            return CueStatus::Playing {
                elapsed: a.elapsed,
                duration: a.duration,
            };
        }
        if let Some(p) = self.pending.iter().find(|p| p.cue_id == id) {
            return CueStatus::PreWait {
                remaining: p.remaining,
                total: p.total,
            };
        }
        CueStatus::Idle
    }

    pub fn is_prepared(&self, id: CueId) -> bool {
        self.prepared.iter().any(|p| p.cue_id == id)
    }

    // ----- Transport -------------------------------------------------------

    /// Step the slide show that advances on GO and is on (the latest one),
    /// forward (`forward`) or back. Another slide fades in over the one shown;
    /// the slide before or after is loaded ahead (`update_preload`).
    pub fn deck_step(&mut self, show: &Show, forward: bool) -> DeckStep {
        let Some(a) = self.deck_at().map(|i| &mut self.active[i]) else {
            return DeckStep::NoDeck;
        };
        let ActiveKind::Group(g) = &mut a.kind else {
            return DeckStep::NoDeck;
        };
        // `next` is the slide after the one shown.
        let target = if forward {
            (g.next < g.children.len()).then_some(g.next)
        } else {
            g.next.checked_sub(2)
        };
        let Some(n) = target else {
            // Past the last slide the show lets go: GO goes on to the next cue.
            if forward {
                g.deck = false;
            }
            return DeckStep::AtEnd;
        };
        let child = g.children[n];
        g.next = n + 1;
        log::info!(
            "slide {} of {}",
            n + 1,
            show.cue(a.cue_id).map_or(0, |c| show.children(c.id).len())
        );
        self.fire(show, child);
        DeckStep::Moved
    }

    /// Where in `active` the slide show that advances on GO and is on (the
    /// latest one) is.
    fn deck_at(&self) -> Option<usize> {
        self.active
            .iter()
            .rposition(|a| !a.stopping && matches!(&a.kind, ActiveKind::Group(g) if g.deck))
    }

    /// What GO will do now, as `go` decides it: the next slide of a slide show
    /// that advances on GO, a timeline that waits for GO (or a timeline list),
    /// or the cue at the playhead. The transports read it out.
    pub fn go_plan(&self, show: &Show) -> GoPlan {
        if let Some(a) = self.deck_at().map(|i| &self.active[i])
            && let ActiveKind::Group(g) = &a.kind
            && let Some(&slide) = g.children.get(g.next)
        {
            return GoPlan::Slide {
                deck: a.cue_id,
                slide,
            };
        }
        if let Some((key, does, then)) = self.timeline_go_for(show, self.active_list) {
            return GoPlan::Timeline { key, does, then };
        }
        GoPlan::Cue(
            self.playhead
                .and_then(|id| show.cue_index(id))
                .and_then(|i| show.go_from(i))
                .map(|i| show.cues[i].id),
        )
    }

    /// Fire the cue at the playhead and move the playhead past its continue chain.
    /// While a slide show that advances on GO has slides left, GO shows the
    /// next one instead. On a timeline list GO runs (or resumes) the timeline,
    /// and a timeline group of this list waiting at its own pause cue is
    /// resumed before anything else is fired.
    /// `go_plan` says beforehand what it will do.
    pub fn go(&mut self, show: &Show) {
        if self.gated(|e| crate::net::play::Command::Go {
            list: e.active_list,
            playhead: e.playhead,
        }) {
            return;
        }
        if self.deck_step(show, true) == DeckStep::Moved {
            return;
        }
        if self.timeline_go(show, self.active_list) {
            return;
        }
        self.go_playhead(show);
    }

    /// Fire the cue at the playhead, whatever slide show is on: for "go to
    /// cue 12" and a cue list's own GO, which ask for a particular cue and must
    /// not be taken for a step through the slides.
    pub fn go_playhead(&mut self, show: &Show) {
        if self.gated(|e| crate::net::play::Command::GoPlayhead {
            list: e.active_list,
            playhead: e.playhead,
        }) {
            return;
        }
        let Some(here) = self.playhead.and_then(|id| show.cue_index(id)) else {
            self.log("GO: no cue at the playhead");
            return;
        };
        // Disarmed cues are passed over, as if they weren't in the list.
        let Some(idx) = show.go_from(here) else {
            self.log("GO: every cue from the playhead on is disarmed");
            return;
        };
        // The playhead moves over whole groups and past what the cue
        // continues into, but into a "start first and enter" group (onto the
        // child after the ones its first starts): `Show::chain_end`.
        let end = show.chain_end(idx);
        self.playhead = show.next_go(end).map(|i| show.cues[i].id);
        log::info!("GO {} ({})", show.cues[idx].number, show.cues[idx].name);
        self.fire(show, show.cues[idx].id);
    }

    /// Work another cue list: the playhead of the one being left is kept
    /// where it is, and the other's is taken up again (the first cue that
    /// will run, if it hasn't been used).
    /// The playheads the other cue lists were left at (the media manager's
    /// order looks ahead of each).
    pub fn other_playheads(&self) -> Vec<(u32, Option<CueId>)> {
        let mut v: Vec<(u32, Option<CueId>)> =
            self.list_playheads.iter().map(|(l, p)| (*l, *p)).collect();
        v.sort_by_key(|(l, _)| *l);
        v
    }

    pub fn switch_list(&mut self, show: &Show, list: u32) {
        let list = if show.has_list(list) { list } else { 0 };
        if list == self.active_list {
            return;
        }
        self.list_playheads.insert(self.active_list, self.playhead);
        self.active_list = list;
        self.playhead = match self.list_playheads.remove(&list) {
            Some(p) => p.filter(|id| show.cue(*id).is_some_and(|c| c.list == list)),
            None => Self::first_in_list(show, list),
        };
    }

    fn first_in_list(show: &Show, list: u32) -> Option<CueId> {
        let r = show.list_range(list);
        (!r.is_empty())
            .then(|| show.armed_top_from(r.start))
            .flatten()
            .map(|i| show.cues[i].id)
    }

    /// Put the playheads right after the show has changed under them: a list
    /// that is gone is left, and a playhead on a cue that is gone is dropped.
    pub fn sync_lists(&mut self, show: &Show) {
        self.list_playheads
            .retain(|l, _| show.has_list(*l) && *l != self.active_list);
        // The draws of groups that are gone (the show network's state stays
        // small; every computer prunes the same).
        self.draws.counts.retain(|id, _| show.cue(*id).is_some());
        self.played.retain(|id| show.cue(*id).is_some());
        self.keep_playheads_on_stops(show);
        if !show.has_list(self.active_list) {
            self.active_list = 0;
            self.playhead = Self::first_in_list(show, 0);
        }
        self.timeline_sync(show);
    }

    /// A playhead on a child stays there only inside a "start first and
    /// enter" group (`Show::playhead_for`): after a group's mode changed, an
    /// undo, a cue moved, it goes to its group.
    pub fn keep_playheads_on_stops(&mut self, show: &Show) {
        self.playhead = self.playhead.map(|p| show.playhead_for(p));
        for p in self.list_playheads.values_mut() {
            *p = p.map(|id| show.playhead_for(id));
        }
    }

    /// Take the playheads away, leaving none, to put back later (a test show
    /// is run in place of the show; see `testmode`).
    pub fn take_list_state(&mut self) -> ListState {
        ListState {
            playhead: self.playhead.take(),
            played: std::mem::take(&mut self.played),
            active_list: std::mem::take(&mut self.active_list),
            list_playheads: std::mem::take(&mut self.list_playheads),
            paused: self.paused,
            runs: self.take_runs(),
            draws: std::mem::replace(&mut self.draws, draws::Draws::fresh()),
        }
    }

    pub fn restore_list_state(&mut self, state: ListState) {
        self.playhead = state.playhead;
        self.played = state.played;
        self.active_list = state.active_list;
        self.list_playheads = state.list_playheads;
        self.runs = state.runs;
        self.draws = state.draws;
        self.set_paused(state.paused);
    }

    /// Start (or stop) keeping a copy of everything the engine logs, for a
    /// test's log file. `take_log_tap` hands over what has come since.
    pub fn set_log_tap(&mut self, on: bool) {
        self.problem_tap.clear();
        self.log_tap = on.then(Vec::new);
    }

    /// Get a cue (and a group's children) ready ahead of time, as a control
    /// cue's Load does, and keep it ready until it is fired or let go.
    pub fn load_ahead(&mut self, show: &Show, id: CueId) {
        self.sync_mixing(show);
        for id in show.with_children(id) {
            // (The audition opens no camera or live input, ahead or not.)
            if self.audition
                && show
                    .cue(id)
                    .is_some_and(|c| audition_refuses(&c.kind).is_some())
            {
                continue;
            }
            self.loads.insert(id);
        }
    }

    /// Let go of everything kept ready (and the FFmpeg processes reading for
    /// it): the audition's, once nothing auditions. Whether there was any.
    pub fn let_go_of_ready(&mut self) -> bool {
        let had = !self.prepared.is_empty() || !self.loads.is_empty();
        self.loads.clear();
        self.prepared.clear();
        // (A Set variant cue auditioned switched only the audition: the next
        // audition starts from the show's choices again.)
        self.forget_choices();
        had
    }

    /// What is known of `m`'s file, without starting a probe.
    pub fn probe_info(&self, m: &MediaCue) -> Option<crate::media::ffmpeg::MediaInfo> {
        if m.sequence_here().is_some() {
            return None;
        }
        match self.probe.peek(&m.file)? {
            ProbeState::Ready(info) => Some(info.clone()),
            _ => None,
        }
    }

    /// Seconds of sound the decoder of `id` got ready has queued (tests: a
    /// condition to wait for, not a time).
    #[cfg(test)]
    pub fn sound_ready_ahead(&self, id: CueId) -> Option<f64> {
        self.prepared
            .iter()
            .find(|p| p.cue_id == id)
            .and_then(|p| match &p.kind {
                PreparedKind::Audio(v) | PreparedKind::Video { voice: Some(v), .. } => {
                    Some(v.queued_secs())
                }
                _ => None,
            })
    }

    /// Let go of everything that was asked to be kept ready.
    pub fn unload_all(&mut self) {
        self.loads.clear();
    }

    /// What `problem` was told since this was last asked (while the tap is on).
    pub fn take_problems(&mut self) -> Vec<String> {
        std::mem::take(&mut self.problem_tap)
    }

    pub fn take_log_tap(&mut self) -> Vec<(Instant, String)> {
        self.log_tap
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Forget where the playheads were (another show was opened).
    pub fn forget_lists(&mut self) {
        self.active_list = 0;
        self.list_playheads.clear();
        self.timeline_forget();
    }

    /// GO on a cue list that is not the one being worked, leaving that one as
    /// it is. Does nothing if there is no such list.
    pub fn go_list(&mut self, show: &Show, list: u32) {
        if self.gated(|_| crate::net::play::Command::GoList { list }) {
            return;
        }
        if !show.has_list(list) {
            return;
        }
        // A timeline list runs; a group of that list waiting at its pause cue resumes.
        if self.timeline_go(show, list) {
            return;
        }
        let was = self.active_list;
        self.switch_list(show, list);
        self.go_playhead(show);
        self.switch_list(show, was);
    }

    /// Fire a cue (honouring its pre-wait) without touching the playhead.
    /// Cues it leads to (continues, a group's children) are fired after it,
    /// in order, before this returns.
    pub fn fire(&mut self, show: &Show, id: CueId) {
        self.sync_mixing(show);
        // A cue this NewQ can't read is neither played nor sent to the show
        // network (where a newer computer could play it while this one can't).
        if self.cant_play(show, id) {
            return;
        }
        if self.gated(|_| crate::net::play::Command::Fire { cue: id }) {
            return;
        }
        self.fire_queue.push_back(id);
        if self.firing {
            return;
        }
        self.firing = true;
        // Cues that take no time (control, send and memo cues, an empty group)
        // can lead back to each other, and the queue would never empty: count
        // what this one call starts (R1). Only what the show says is counted,
        // never what this computer has (a camera, a file), so every computer
        // of a show network stops at the same cue.
        let total = FIRE_TOTAL_MIN.max(show.cues.len().saturating_mul(2));
        let mut times: HashMap<CueId, u32> = HashMap::new();
        let mut fired = 0usize;
        while let Some(id) = self.fire_queue.pop_front() {
            let n = times.entry(id).or_insert(0);
            *n += 1;
            fired += 1;
            if *n > FIRE_TIMES_PER_CUE || fired > total {
                self.fire_queue.clear();
                let name = show
                    .cue(id)
                    .map_or_else(String::new, |c| format!("{} ({})", c.number, c.name));
                self.problem(if fired > total {
                    format!(
                        "Cue {name}: {total} cues were started at once, one leading to the \
                         next with no wait; the rest were not started. Give one cue in the \
                         circle a pre-wait"
                    )
                } else {
                    format!(
                        "Cue {name}: the cues it leads to start it again with no wait between \
                         them; it was started {FIRE_TIMES_PER_CUE} times and the rest were not \
                         started. Give one cue in the circle a pre-wait"
                    )
                });
                break;
            }
            self.fire_one(show, id);
        }
        self.firing = false;
    }

    /// Whether `id` is a cue this NewQ can't read (`CueKind::Unknown`), saying
    /// so: it is never played here.
    fn cant_play(&mut self, show: &Show, id: CueId) -> bool {
        let Some(note) = show.cue(id).and_then(|c| {
            let newer_group = match &c.kind {
                CueKind::Group(g) if matches!(g.mode, GroupMode::Other(_)) => Some(
                    "a group in a mode a newer NewQ made: not played here (its children can be \
                     started on their own)"
                        .to_string(),
                ),
                _ => None,
            };
            newer_group
                .or_else(|| c.kind.unknown_note())
                .map(|n| (c, n))
        }) else {
            return false;
        };
        let (cue, note) = note;
        self.log(format!("Cue {} ({}): {note}", cue.number, cue.name));
        true
    }

    fn fire_one(&mut self, show: &Show, id: CueId) {
        let Some(cue) = show.cue(id) else { return };
        if show.cue_index(id).is_some_and(|i| !show.is_armed(i)) {
            self.log(format!("Cue {} ({}) is disarmed", cue.number, cue.name));
            return;
        }
        if self.paused {
            self.set_paused(false);
        }
        // Fired: it is no longer waiting to be got ready.
        self.loads.remove(&id);
        // A clip of a timeline list fired on its own starts now: its pre-wait is
        // its place on the timeline.
        if cue.pre_wait > 0.0 && !timeline::on_a_timeline_list(show, id) {
            self.pending.push(PendingCue {
                cue_id: id,
                remaining: cue.pre_wait,
                total: cue.pre_wait,
                reading: None,
                run: None,
                at: 0.0,
                waits_for_fade: false,
                start: StartAt::default(),
            });
        } else {
            self.start(show, id);
        }
    }

    /// Fire the cue after `after` in the list. A group's children don't chain:
    /// their group decides when each one starts.
    fn fire_next(&mut self, show: &Show, after: CueId) {
        let Some(i) = show.cue_index(after) else {
            return;
        };
        // Nor do the clips of a timeline list: the timeline times them. A
        // "start first and enter" group's own continue isn't followed: its
        // children's are (`Show::chain_end`).
        if timeline::on_a_timeline_list(show, after) || show.is_enter_group(i) {
            return;
        }
        // The children of a "start first and enter" group continue as GO
        // goes through them (`Show::next_go`); other children never do.
        if show.cues[i].parent.is_some() {
            if show.entered_group(i).is_some()
                && let Some(next) = show.next_go(i)
            {
                self.fire(show, show.cues[next].id);
            }
            return;
        }
        if let Some(next) = show.next_armed_top(i) {
            self.fire(show, show.cues[next].id);
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.gated(|_| crate::net::play::Command::SetPaused { paused }) {
            return;
        }
        self.paused = paused;
        for a in &self.active {
            if a.started
                && let Some(v) = a.voice()
            {
                v.set_paused(a.voice_paused(paused));
            }
        }
    }

    /// The changes to the show that control cues have asked for since the last
    /// call (arming and disarming), to be made by whoever owns the show.
    pub fn take_show_edits(&mut self) -> Vec<ShowEdit> {
        std::mem::take(&mut self.edits)
    }

    /// Hold the cue `id` (a group's children too), or let it go on. A live
    /// input (a camera, live sound) named itself is frozen too: naming it is the
    /// choice. A timeline's clip held this way leaves its clock, which then keeps
    /// its end (`ActiveCue::detached`).
    fn hold_cue(&mut self, show: &Show, id: CueId, hold: bool) -> bool {
        let targets = show.with_children(id);
        let paused = self.paused;
        let mut hit = false;
        for a in &mut self.active {
            if !targets.contains(&a.cue_id) || a.is_matte() {
                continue;
            }
            hit = true;
            if hold {
                a.freeze(a.cue_id == id && timeline::is_live(show, a.cue_id), paused);
                if a.run.is_some() {
                    timeline::detach(a);
                }
            } else {
                a.unfreeze(paused);
            }
        }
        hit
    }

    /// Let loops that are playing in `id` (a group's children too) finish
    /// the pass they are on and go on from there.
    fn devamp(&mut self, show: &Show, id: CueId) -> bool {
        let targets = show.with_children(id);
        let mut hit = false;
        // (A late network command's devamp, or a control cue's that was due
        // part way through this tick, is worked out at its own time.)
        let late = self.net.late;
        let due = self.sync.map(|s| s.now - late);
        for a in &mut self.active {
            if !targets.contains(&a.cue_id) || a.stopping {
                continue;
            }
            // Played as slices: on to the next slice (`engine::slices`).
            if let Some(went) = Self::devamp_course(a, late, due) {
                hit |= went;
                continue;
            }
            let Some(len) = a.pass_len else { continue };
            // The end of the pass that is playing, in the cue's time.
            // (Counted from its lead-in, where its content began.)
            let end = match &a.speed {
                Some(map) => {
                    let base = map.media_at(a.lead);
                    map.time_for(
                        base + (((map.media_at(a.elapsed) - base) / len).floor() + 1.0) * len,
                    )
                }
                None => a.lead + (((a.elapsed - a.lead) / len).floor() + 1.0) * len,
            };
            // A loop that plays on goes on to the rest of the file instead.
            if let ActiveKind::Audio(vo) = &a.kind
                && vo.release()
            {
                a.duration = Some(end + vo.tail_len());
                a.pass_len = None;
                hit = true;
                continue;
            }
            a.duration = Some(a.duration.map_or(end, |d| d.min(end)));
            hit = true;
        }
        hit
    }

    /// Stop everything, forget what was asked to be ready and put the
    /// playhead back at the top of the list.
    pub fn reset_all(&mut self, show: &Show) {
        if self.gated(|_| crate::net::play::Command::ResetAll) {
            return;
        }
        self.stop_all(0.0);
        self.timeline_forget();
        self.loads.clear();
        self.list_playheads.clear();
        for l in show.list_ids() {
            let first = Self::first_in_list(show, l);
            if l == self.active_list {
                self.playhead = first;
            } else {
                self.list_playheads.insert(l, first);
            }
        }
    }

    /// Do what a control cue says.
    fn control(&mut self, show: &Show, cue: &Cue, c: &ControlCue) {
        // The timeline actions, and a Pause of a timeline group (with its live setting).
        if self.timeline_control(show, cue, c) {
            return;
        }
        if c.action == ControlAction::SetVariant {
            match &c.variant {
                Some(p)
                    if show
                        .variant_set(p.set)
                        .and_then(|s| s.choice(p.choice))
                        .is_some() =>
                {
                    self.set_choice(show, p.set, p.choice)
                }
                _ => self.problem(format!(
                    "Cue {} ({}): it has no variant choice to put in use",
                    cue.number, cue.name
                )),
            }
            return;
        }
        if !c.action.needs_target() {
            return;
        }
        let name = format!("{} ({})", cue.number, cue.name);
        let Some(target) = c.target.filter(|t| show.cue(*t).is_some()) else {
            self.problem(format!("Cue {name}: it has no cue to act on"));
            return;
        };
        self.control_target(show, c.action, target, &name);
    }

    /// Do `action` to the cue `target`; `from` is who asked, for the log.
    pub fn control_target(
        &mut self,
        show: &Show,
        action: ControlAction,
        target: CueId,
        from: &str,
    ) {
        if self.gated(|_| crate::net::play::Command::Control {
            action,
            target,
            from: from.to_string(),
        }) {
            return;
        }
        let name = from;
        let tname = show
            .cue(target)
            .map(|t| format!("{} ({})", t.number, t.name))
            .unwrap_or_default();
        // A timeline group's Pause, Resume and Reset are its run's.
        if self.timeline_route(show, action, target, false, name) {
            return;
        }
        match action {
            ControlAction::Start => self.fire(show, target),
            ControlAction::Pause => {
                if !self.hold_cue(show, target, true) {
                    self.log(format!("Cue {name}: {tname} is not playing"));
                }
            }
            ControlAction::Resume => {
                if !self.hold_cue(show, target, false) {
                    self.log(format!("Cue {name}: {tname} is not playing"));
                }
            }
            ControlAction::Load => {
                for id in show.with_children(target) {
                    self.loads.insert(id);
                }
            }
            ControlAction::Reset => {
                for id in show.with_children(target) {
                    self.loads.remove(&id);
                    self.prepared.retain(|p| p.cue_id != id);
                    self.stop_cue(id, 0.0);
                }
            }
            ControlAction::GoTo => {
                // (A child of a "start first and enter" group keeps it.)
                let top = show.playhead_for(target);
                let list = show.cue(top).map_or(0, |c| c.list);
                if list == self.active_list {
                    self.playhead = Some(top);
                } else {
                    self.list_playheads.insert(list, Some(top));
                }
            }
            ControlAction::Arm => self.edits.push(ShowEdit::Arm(target, true)),
            ControlAction::Disarm => self.edits.push(ShowEdit::Arm(target, false)),
            ControlAction::Devamp => {
                if !self.devamp(show, target) {
                    self.log(format!("Cue {name}: {tname} is not a loop that is playing"));
                }
            }
            ControlAction::Memo => {}
            // (A control cue's own, `control`; never asked of a target.)
            ControlAction::SetVariant => {}
            // A timeline's: `timeline_route` has said why it can't.
            ControlAction::TimelineRun
            | ControlAction::TimelinePause
            | ControlAction::TimelineStop
            | ControlAction::TimelineJump => {}
        }
    }

    /// Stop everything with the given fade time.
    pub fn stop_all(&mut self, fade: f64) {
        if self.gated(|_| crate::net::play::Command::StopAll { fade }) {
            return;
        }
        self.pending.clear();
        self.started_early.clear();
        self.timeline_stop_all();
        if fade <= 0.0 {
            self.active.clear();
            return;
        }
        self.active.retain_mut(|a| {
            if a.is_layer() || a.voice().is_some() {
                a.fade_out_and_stop(fade, Curve::SCurve);
                true
            } else {
                false
            }
        });
    }

    /// Esc: fade everything out; pressing again during the fade stops instantly.
    pub fn panic(&mut self, show: &Show) {
        if self.gated(|_| crate::net::play::Command::Panic) {
            return;
        }
        if self.paused {
            self.set_paused(false);
        }
        if self.active.iter().any(|a| a.panic) || self.active.is_empty() {
            self.stop_all(0.0);
            self.log("Stopped all");
        } else {
            self.stop_all(show.panic_fade);
            for a in &mut self.active {
                a.panic = true;
            }
            self.log(format!(
                "Fading out all ({:.1}s), press again to stop now",
                show.panic_fade
            ));
        }
    }

    /// The children of a running group instance.
    fn group_children(&self, instance: u64) -> Option<Vec<CueId>> {
        self.active.iter().find_map(|a| match &a.kind {
            ActiveKind::Group(g) if a.instance == instance => Some(g.children.clone()),
            _ => None,
        })
    }

    pub fn stop_instance(&mut self, instance: u64, fade: f64) {
        if let Some((cue, nth)) = self.nth_of(instance)
            && self.gated(|_| crate::net::play::Command::StopInstance { cue, nth, fade })
        {
            return;
        }
        // A timeline group's run stops with it, keeping its place.
        self.timeline_stopped(instance);
        // Stopping a group stops its children; the group itself just ends.
        if let Some(kids) = self.group_children(instance) {
            self.active.retain(|a| a.instance != instance);
            for k in kids {
                self.stop_cue(k, fade);
            }
            return;
        }
        if fade <= 0.0 {
            self.active.retain(|a| a.instance != instance);
        } else if let Some(a) = self.active.iter_mut().find(|a| a.instance == instance) {
            a.fade_out_and_stop(fade, Curve::SCurve);
        }
    }

    /// Fade a playing instance out using its cue's own fade-out time.
    pub fn fade_out_instance(&mut self, show: &Show, instance: u64) {
        if let Some((cue, nth)) = self.nth_of(instance)
            && self.gated(|_| crate::net::play::Command::FadeOutInstance { cue, nth })
        {
            return;
        }
        if let Some(kids) = self.group_children(instance) {
            self.active.retain(|a| a.instance != instance);
            for k in kids {
                self.fade_out_cue(show, k);
            }
            return;
        }
        let fade = self
            .active
            .iter()
            .find(|a| a.instance == instance)
            .and_then(|a| show.cue(a.cue_id))
            .and_then(|c| c.kind.media())
            .map_or(DEFAULT_FADE_OUT, MediaCue::manual_fade_out);
        self.stop_instance(instance, fade);
    }

    /// Jump a playing cue to `to` seconds from its start. The decoders for the
    /// new position start now and take over when they have a frame; asking
    /// again meanwhile replaces them.
    pub fn seek(&mut self, show: &Show, instance: u64, to: f64) -> Result<(), String> {
        if let Some((cue, nth)) = self.nth_of(instance)
            && self.gated(|_| crate::net::play::Command::Seek { cue, nth, to })
        {
            return Ok(());
        }
        let a = self
            .active
            .iter()
            .find(|a| a.instance == instance)
            .ok_or("that cue is no longer playing")?;
        let length = a.scrub_length(show).ok_or("that cue can't be scrubbed")?;
        let to = to.clamp(0.0, (length - 0.1).max(0.0));
        // A loop with a keyframed speed that never ends has its bar in the
        // file's time: jump to where in this pass of the file `to` is, which
        // is a time in the cue that keeps the speed where the keyframes put it.
        // (A clip that waited for its fade-in has no content before its lead-in:
        // its passes count from there.)
        let lead = a.lead;
        let to = match (&a.speed, a.loops_forever()) {
            (Some(map), true) => {
                let len = a.pass_len.unwrap_or(1.0).max(1e-6);
                let base = map.media_at(lead);
                let pass = ((map.media_at(a.elapsed) - base) / len).floor();
                map.time_for(base + pass * len + to)
            }
            (None, true) => lead + to,
            _ => to.max(lead),
        };
        self.seek_at(show, instance, to, false)
    }

    /// Start instance `instance`'s decoders again at its time `to` (a seek
    /// worked out, or a follower's slices put right: `engine::slices`).
    ///
    /// `keep_time`: the cue's time goes on as it is (its decoders are started
    /// a little ahead and come in in step, as a file taken up from its card:
    /// R21), rather than going on from `to`.
    fn seek_at(
        &mut self,
        show: &Show,
        instance: u64,
        to: f64,
        keep_time: bool,
    ) -> Result<(), String> {
        let a = self
            .active
            .iter()
            .find(|a| a.instance == instance)
            .ok_or("that cue is no longer playing")?;
        let lead = a.lead;
        // (With the variant choice it started with.)
        let cue = show
            .cue(a.cue_id)
            .ok_or("that cue was deleted")?
            .played(a.choice)
            .into_owned();
        // (A picture, or a sound kept in silence: only its time moves.)
        let is_image = matches!(a.kind, ActiveKind::Image(_) | ActiveKind::Wait);
        let mut file_from = 0.0;
        let mut course = None;
        let (player, voice) = if is_image {
            (None, None)
        } else {
            let m = cue.kind.file_media().ok_or("not a file cue")?;
            // It is playing, so it has been read.
            let info = match self.probe.get(self.ff.as_ref(), &m.probe_file()) {
                ProbeState::Ready(info) => m.as_read(info),
                ProbeState::Failed(e) => return Err(e.clone()),
                ProbeState::Pending => return Err("still reading the file".into()),
            };
            let leaves = self.leaves_of(instance);
            let p = self.prepare_left(&cue, &info, to, lead, &leaves)?;
            file_from = p.file_from;
            course = p.course.clone();
            match p.kind {
                PreparedKind::Video { player, voice } => (Some(player), voice),
                PreparedKind::Audio(voice) => (None, Some(voice)),
                _ => return Err("that cue can't be scrubbed".into()),
            }
        };
        let a = self
            .active
            .iter_mut()
            .find(|a| a.instance == instance)
            .ok_or("that cue is no longer playing")?;
        // By a shared clock: its time goes on from `to` as of now.
        if !keep_time && let (Some(anchor), Some(now)) = (&mut a.anchor, self.sync.map(|s| s.now)) {
            *anchor = now - to;
        }
        if is_image {
            if !keep_time {
                a.elapsed = to;
                a.restart_auto_fade();
                // A card whose file is being taken up (`cards::take_up`): got
                // ready for the time it had, so dropped, and taken up again at
                // the next tick where the cue is now.
                if a.seeking.as_ref().is_some_and(|s| s.keep_time) {
                    a.seeking = None;
                    if let Some(c) = a.card.as_deref_mut() {
                        c.look_again();
                    }
                }
            }
        } else {
            a.seeking = Some(Seek {
                player,
                voice,
                base: to,
                file_from,
                spawned_at: Instant::now(),
                duration: None,
                keep_time,
                course,
            });
        }
        Ok(())
    }

    /// Fade every instance of a cue out using its own fade-out time.
    pub fn fade_out_cue(&mut self, show: &Show, id: CueId) {
        if self.gated(|_| crate::net::play::Command::FadeOutCue { cue: id }) {
            return;
        }
        self.pending.retain(|p| p.cue_id != id);
        let instances: Vec<u64> = self
            .active
            .iter()
            .filter(|a| a.cue_id == id)
            .map(|a| a.instance)
            .collect();
        for i in instances {
            self.fade_out_instance(show, i);
        }
    }

    pub fn stop_cue(&mut self, id: CueId, fade: f64) {
        if self.gated(|_| crate::net::play::Command::StopCue { cue: id, fade }) {
            return;
        }
        self.pending.retain(|p| p.cue_id != id);
        let instances: Vec<u64> = self
            .active
            .iter()
            .filter(|a| a.cue_id == id)
            .map(|a| a.instance)
            .collect();
        for i in instances {
            self.stop_instance(i, fade);
        }
    }

    // ----- Starting cues ---------------------------------------------------

    fn output_size(&self, output: Option<OutputId>) -> (u32, u32) {
        output
            .and_then(|o| self.output_sizes.get(&o).copied())
            .unwrap_or(DEFAULT_OUTPUT_SIZE)
    }

    /// Whether `m`'s file may have more than 8 bits: not when its probe is
    /// in and says 8 (so a change of precision leaves an 8-bit film's
    /// preload alone), else yes (a film not read yet is decided once it is).
    fn may_be_wide(&self, m: &MediaCue) -> bool {
        match self.probe.peek(&m.probe_file()) {
            Some(crate::media::ProbeState::Ready(info)) => {
                info.video.as_ref().is_some_and(|v| v.bits > 8)
            }
            _ => true,
        }
    }

    /// Whether a picture sent to `m`'s displays is seen on a 16-bit one
    /// (`deep_outputs`).
    fn shown_deep(&self, m: &MediaCue) -> bool {
        m.output
            .iter()
            .chain(&m.also_on)
            .any(|o| self.deep_outputs.contains(o))
    }

    /// The size a picture is decoded at: its home display's, or the largest
    /// open window of its further displays (`also_on`) if that is larger, so it
    /// is sharp on the biggest. (A text or shape is drawn at its home display's
    /// size and stretched on the others.)
    fn picture_size(&self, m: &MediaCue) -> (u32, u32) {
        let area = |s: (u32, u32)| s.0 as u64 * s.1 as u64;
        m.also_on
            .iter()
            .filter_map(|o| self.output_sizes.get(o).copied())
            .fold(self.output_size(m.output), |a, b| {
                if area(b) > area(a) { b } else { a }
            })
    }

    /// The format a camera is opened with: its own, or for Automatic the one the
    /// device was found to offer (never waited for: see `camera::resolve_format`).
    fn camera_format(&self, c: &CameraCue) -> CaptureFormat {
        match &self.ff {
            Some(ff) => camera::resolve_format(
                ff,
                camera::Platform::current(),
                &c.device,
                c.width,
                c.height,
                c.fps,
                c.format,
            ),
            None => c.format,
        }
    }

    fn signature(&self, cue: &Cue) -> Option<PrepSig> {
        if let CueKind::Camera(c) = &cue.kind {
            return Some(PrepSig {
                media: c.media.clone(),
                size: self.picture_size(&c.media),
                camera: Some((
                    c.device.clone(),
                    c.width,
                    c.height,
                    c.fps,
                    // The format found for Automatic: once the device has said, a
                    // camera preloaded before that is opened again with it.
                    self.camera_format(c),
                    c.mode_code.clone(),
                    (c.sound, c.sound_input.clone(), c.sound_channel),
                )),
                deep: false,
            });
        }
        let m = cue.kind.file_media()?;
        Some(PrepSig {
            media: m.clone(),
            size: if matches!(cue.kind, CueKind::Audio(_)) {
                self.output_size(m.output)
            } else {
                self.picture_size(m)
            },
            camera: None,
            deep: matches!(cue.kind, CueKind::Video(_) | CueKind::Image(_))
                && self.shown_deep(m)
                && self.may_be_wide(m),
        })
    }

    /// Open a camera. It starts delivering frames at once and keeps only the
    /// newest, so it can be opened ahead of GO.
    fn prepare_camera(&self, cue: &Cue, c: &CameraCue) -> Result<Prepared, String> {
        let sig = self.signature(cue).ok_or("not a camera cue")?;
        if c.device.is_empty() {
            return Err("no camera chosen".into());
        }
        let size = video::decode_size((c.width, c.height), sig.size, c.media.fit == Fit::Cover);
        if let Some(source) = crate::ndi::source_of(&c.device) {
            let matrix = if c.height >= 720 {
                ColorMatrix::Bt709
            } else {
                ColorMatrix::Bt601
            };
            let sound = self.live_sound(c);
            let more = crate::ndi::deinterlace_flag(c.media.deinterlace)
                .map(String::from)
                .into_iter()
                .chain(sound.ndi)
                .collect();
            let mut player = VideoPlayer::spawn_ndi(source, matrix, c.fps, size, more)
                .map_err(|e| format!("{e:#}"))?;
            if let Some(voice) = sound.voice {
                player = player.with_sound(voice);
            }
            return Ok(Prepared {
                cue_id: cue.id,
                pass_len: None,
                course: None,
                speed: None,
                sig,
                kind: PreparedKind::Video {
                    player,
                    voice: None,
                },
                duration: c.media.end.filter(|d| *d > 0.0),
                warning: sound.warning,
                t0: 0.0,
                file_from: 0.0,
                shift: 0.0,
                lead: 0.0,
            });
        }
        let ff = self.ff.as_ref().ok_or("ffmpeg not found")?;
        if camera::decklink_name(&c.device).is_some() && !camera::decklink_supported() {
            return Err(camera::DECKLINK_UNSUPPORTED.into());
        }
        let platform = camera::Platform::current();
        let format = self.camera_format(c);
        let input = camera::input_args(
            platform,
            &c.device,
            c.width,
            c.height,
            c.fps,
            format,
            &c.mode_code,
        );
        let matrix = if c.height >= 720 {
            ColorMatrix::Bt709
        } else {
            ColorMatrix::Bt601
        };
        // Automatic deinterlaces only what is known to be interlaced before
        // it opens (`camera::says_interlaced`).
        let deinterlace = c
            .media
            .deinterlace
            .wanted(camera::says_interlaced(&c.device, &c.mode_code));
        let sound = self.live_sound(c);
        let mut input = input;
        input.extend(sound.ffmpeg_in);
        let mut player = VideoPlayer::spawn_live(
            ff,
            input,
            matrix,
            c.fps,
            size,
            deinterlace,
            sound.ffmpeg_out,
        )
        .map_err(|e| format!("{e:#}"))?;
        if let Some(voice) = sound.voice {
            player = player.with_sound(voice);
        }
        Ok(Prepared {
            cue_id: cue.id,
            pass_len: None,
            course: None,
            speed: None,
            sig,
            kind: PreparedKind::Video {
                player,
                voice: None,
            },
            duration: c.media.end.filter(|d| *d > 0.0),
            warning: sound.warning,
            t0: 0.0,
            file_from: 0.0,
            shift: 0.0,
            lead: 0.0,
        })
    }

    /// Open an audio input as a voice. It is opened when the cue starts, not
    /// ahead of GO.
    fn prepare_live_audio(&self, cue: &Cue, c: &LiveAudioCue) -> Result<Prepared, String> {
        let m = &c.media;
        let initial_gain = if m.fade_in > 0.0 {
            0.0
        } else {
            db_to_gain(m.volume_db) * self.master_gain(m)
        };
        // Its sound plays on other computers of the show network: it keeps
        // its time here in silence.
        if self
            .audio
            .is_elsewhere(self.audio.sound_output(m.audio_output, m.audio_bus))
        {
            return Ok(Prepared {
                cue_id: cue.id,
                pass_len: None,
                course: None,
                speed: None,
                sig: PrepSig {
                    media: m.clone(),
                    size: (1, 1),
                    camera: None,
                    deep: false,
                },
                kind: PreparedKind::Elsewhere,
                duration: m.end.filter(|d| *d > 0.0),
                warning: None,
                t0: 0.0,
                file_from: 0.0,
                shift: 0.0,
                lead: 0.0,
            });
        }
        let voice = self
            .audio
            .spawn_input_voice(
                c.device.as_deref(),
                c.input_channel,
                initial_gain,
                (m.audio_output, m.audio_channel),
                &m.sound_chain(),
                m.audio_bus,
            )
            .map_err(|e| format!("{e:#}"))?;
        Ok(Prepared {
            cue_id: cue.id,
            pass_len: None,
            course: None,
            speed: None,
            sig: PrepSig {
                media: m.clone(),
                size: (1, 1),
                camera: None,
                deep: false,
            },
            kind: PreparedKind::Audio(voice),
            duration: m.end.filter(|d| *d > 0.0),
            warning: None,
            t0: 0.0,
            file_from: 0.0,
            shift: 0.0,
            lead: 0.0,
        })
    }

    /// What a voice played along `course` from course time `from` is given.
    fn sliced(
        course: Option<&CourseNow>,
        from: f64,
        m: &MediaCue,
    ) -> Option<crate::media::audio::Sliced> {
        let envelope = m.envelope_curve();
        if course.is_none() && envelope.is_none() {
            return None;
        }
        Some(crate::media::audio::Sliced {
            course: course.map(|c| c.course.clone()),
            from,
            envelope,
        })
    }

    /// The cue's crosspoints as the mixer wants them, for a file with
    /// `file_channels` channels; None when the cue routes a stereo pair.
    fn matrix_for(
        m: &crate::show::MediaCue,
        file_channels: u16,
    ) -> Option<crate::media::audio::Matrix> {
        if m.matrix.is_empty() {
            return None;
        }
        let have = usize::from(file_channels.max(1));
        // Silent crosspoints stay, so that a fade cue can bring them up.
        let kept: Vec<&crate::show::Crosspoint> = m
            .matrix
            .iter()
            .filter(|p| {
                usize::from(p.from) < have.min(crate::media::audio::MAX_SOURCE_CHANNELS)
                    && p.db.is_finite()
            })
            .collect();
        let points: Vec<(usize, usize, f32)> = kept
            .iter()
            .map(|p| {
                let g = if p.db > -120.0 { db_to_gain(p.db) } else { 0.0 };
                (usize::from(p.from), usize::from(p.to), g)
            })
            .collect();
        let keys: Vec<(u8, u16)> = kept.iter().map(|p| (p.from, p.to)).collect();
        let max = crate::media::audio::MAX_SOURCE_CHANNELS;
        Some(crate::media::audio::Matrix {
            points,
            keys,
            source_channels: have.min(max),
            crop: have > max,
        })
    }

    /// Spawn the decoders for a media cue (they start paused, buffering), at
    /// `shift` seconds of the cue's own time (0, or a seek), for a clip whose
    /// content began at its in point at `lead` (its lead-in): the file position is `M(shift) - M(lead)` past the in point,
    /// `M` being the file seconds played by a time (`SpeedMap::media_at`), the
    /// same rule as the timeline editor's trims and splits. With a steady speed
    /// that is `(shift - lead) * rate`.
    fn prepare_from(
        &self,
        cue: &Cue,
        info: &MediaInfo,
        shift: f64,
        lead: f64,
    ) -> Result<Prepared, String> {
        self.prepare_left(
            cue,
            info,
            shift,
            lead,
            &crate::media::slices::Leaves::default(),
        )
    }

    /// `prepare_from` for a cue whose slices (`media::slices`) have been left
    /// as `leaves` say: a seek in one playing, or one started part way on a
    /// follower.
    fn prepare_left(
        &self,
        cue: &Cue,
        info: &MediaInfo,
        shift: f64,
        lead: f64,
        leaves: &crate::media::slices::Leaves,
    ) -> Result<Prepared, String> {
        let ff = self.ff.as_ref().ok_or("ffmpeg not found")?;
        if cue
            .kind
            .file_media()
            .is_some_and(MediaCue::unreadable_sequence)
        {
            return Err(
                "its image sequence names no numbered pictures this NewQ can read (a newer \
                 NewQ's, or edited by hand): it isn't played"
                    .into(),
            );
        }
        let sig = self.signature(cue).ok_or("not a media cue")?;
        let mut shifted = sig.media.clone();
        let shift = if shift.is_finite() {
            shift.max(0.0)
        } else {
            0.0
        };
        let lead = if lead.is_finite() {
            lead.clamp(0.0, shift)
        } else {
            0.0
        };
        // A keyframed speed is followed from where the cue is started (a
        // seek); otherwise `shift`, in the cue's time, is `rate` times as much
        // of the file.
        let speed = shifted
            .speed_map()
            .map(|map| crate::speed::SpeedPlan { map, t0: shift });
        let (rate, shift_file) = match &speed {
            Some(p) => (1.0, p.map.media_at(shift) - p.map.media_at(lead)),
            None => (shifted.speed(), (shift - lead) * shifted.speed()),
        };
        let shift_file = shift_file.max(0.0);
        // Slice markers (`media::slices`): played along a course, whose time
        // is the file's played from the in point. (A level envelope alone is
        // played as before slices, by the voice: `Engine::sliced`.)
        let course = match &cue.kind {
            CueKind::Audio(_) | CueKind::Video(_) => shifted
                .slice_plan(info.duration, matches!(cue.kind, CueKind::Audio(_)))
                .map(|plan| CourseNow {
                    course: crate::media::slices::Course::new(plan, leaves.clone()),
                    rate,
                    // (A keyframed speed: its slowest, for a Hap film's margin.)
                    margin: slices::devamp_margin(
                        info,
                        if shifted.rate.is_animated() {
                            shifted
                                .rate
                                .keys
                                .iter()
                                .map(|k| f64::from(k.v))
                                .fold(f64::from(shifted.rate.value), f64::min)
                        } else {
                            rate
                        },
                    ),
                }),
            _ => None,
        };
        let looping = course.is_none()
            && shifted.loop_media
            && shifted.playback(info.duration).pass_len().is_some();
        // A loop is jumped about in without moving its in point: the first
        // pass starts part way in and the ones after it are whole.
        if !looping && course.is_none() {
            shifted.start += shift_file;
        }
        let m = &shifted;
        let mut playback = m.playback(info.duration);
        let pass_len = playback
            .pass_len()
            .filter(|_| course.is_none())
            .map(|l| l / rate);
        if looping && shift_file > 0.0 {
            playback = playback.started_at(shift_file);
        }
        let duration = match (&course, playback) {
            (Some(c), _) => c.course.total().map(|t| (t - shift_file).max(0.0)),
            (None, Playback::Once { duration }) => {
                duration.or(info.duration.map(|d| (d - m.start).max(0.0)))
            }
            (None, pb) => pb.total(None),
        }
        .map(|d| match &speed {
            Some(p) => p.time_after(d),
            None => d / rate,
        });
        let initial_gain = if m.fade_in > 0.0 {
            0.0
        } else {
            db_to_gain(m.volume_db) * self.master_gain(m)
        };
        let mut warning = None;
        // A level envelope that can't be followed here: said, not let pass silently.
        if !m.envelope.is_empty()
            && matches!(cue.kind, CueKind::Audio(_) | CueKind::Video(_))
            && (m.sequence.is_some() || (course.is_none() && playback == Playback::WholeFile))
        {
            warning = Some(Self::envelope_unplayable(m).into());
        }
        let matrix = Self::matrix_for(m, info.audio_channels);
        // A loop that never ends can go on past its out point once devamped.
        // (Not with a keyframed speed: where its pass ends in the cue's time varies.)
        let play_on = match (m.play_on && speed.is_none(), playback, info.duration) {
            (
                true,
                Playback::Slice { len, passes: None }
                | Playback::SliceFrom {
                    len, passes: None, ..
                },
                Some(total),
            ) if total - (m.start + len) > 0.05 => Some(crate::media::audio::PlayOn {
                from: m.start + len,
                len: (total - (m.start + len)) / rate,
            }),
            _ => None,
        };
        // In a show network, a sound whose output plays on other computers
        // only keeps its time here in silence (nothing is decoded, whether
        // or not the file is here).
        if matches!(cue.kind, CueKind::Audio(_))
            && self
                .audio
                .is_elsewhere(self.audio.sound_output(m.audio_output, m.audio_bus))
        {
            return Ok(Prepared {
                cue_id: cue.id,
                pass_len,
                course: course.clone(),
                speed: speed.as_ref().map(|p| p.map.clone()),
                sig,
                kind: PreparedKind::Elsewhere,
                duration,
                warning: None,
                t0: shift,
                file_from: shift_file,
                shift,
                lead,
            });
        }
        // In a show network, a file not on this computer yet: a card (or
        // silence) in its place, with the cue's length (R13).
        let file = match self.local_media(m) {
            crate::net::media::Local::Here(f) => f,
            other => {
                let kind = match &cue.kind {
                    CueKind::Audio(_) => PreparedKind::Silent,
                    _ => PreparedKind::Card(cards::draw_on_thread(
                        &m.file,
                        &other,
                        self.output_size(m.output),
                        !self.transfer_cards,
                    )),
                };
                let duration = match &cue.kind {
                    CueKind::Image(_) => m.end.filter(|d| *d > 0.0),
                    _ => duration,
                };
                return Ok(Prepared {
                    cue_id: cue.id,
                    pass_len,
                    course: course.clone(),
                    speed: speed.as_ref().map(|p| p.map.clone()),
                    sig,
                    kind,
                    duration,
                    warning: None,
                    t0: shift,
                    file_from: shift_file,
                    shift,
                    lead,
                });
            }
        };
        let kind = match &cue.kind {
            CueKind::Video(_) => {
                let vi = info.video.as_ref().ok_or("file has no video stream")?;
                let size = video::decode_size((vi.width, vi.height), sig.size, m.fit == Fit::Cover);
                // Hap goes to the graphics card as it is; anything else is decoded and scaled.
                let along = course.as_ref().map(|c| (c.course.clone(), shift_file));
                let player = if video::plays_as_hap(vi) {
                    VideoPlayer::spawn_hap_sliced(
                        ff,
                        &file,
                        vi,
                        m.start,
                        playback,
                        rate,
                        speed.clone(),
                        along,
                    )
                } else {
                    VideoPlayer::spawn_decoding_sliced(
                        ff,
                        &file,
                        vi,
                        m.start,
                        playback,
                        size,
                        rate,
                        speed.clone(),
                        m.deinterlace.wanted(vi.interlaced),
                        sig.deep,
                        along,
                    )
                }
                .map_err(|e| format!("{e:#}"))?;
                // (A film whose sound plays on other computers is shown here
                // without it, as it should be: nothing to warn about.)
                let voice = if info.has_audio
                    && self.audio.available()
                    && !self
                        .audio
                        .is_elsewhere(self.audio.sound_output(m.audio_output, m.audio_bus))
                {
                    match self.audio.spawn_voice_sliced(
                        ff,
                        &file,
                        m.start,
                        playback,
                        initial_gain,
                        (m.audio_output, m.audio_channel),
                        &m.sound_chain(),
                        rate,
                        matrix.as_ref(),
                        None,
                        speed.clone(),
                        m.audio_bus,
                        Self::sliced(course.as_ref(), shift_file, m),
                    ) {
                        Ok(voice) => Some(voice),
                        Err(e) => {
                            // (After what was said of its envelope, if anything.)
                            let said = format!("playing without sound: {e:#}");
                            warning = Some(match warning.take() {
                                Some(w) => format!("{w}; {said}"),
                                None => said,
                            });
                            None
                        }
                    }
                } else {
                    None
                };
                PreparedKind::Video { player, voice }
            }
            CueKind::Image(_) => {
                let vi = info.video.as_ref().ok_or("file is not an image")?;
                let size = video::decode_size((vi.width, vi.height), sig.size, m.fit == Fit::Cover);
                // A still of more than 8 bits seen on a 16-bit display: 16.
                let deep = sig.deep && vi.bits > 8;
                // An EXR's light: past SDR white on a 16-bit display.
                PreparedKind::Image(if crate::media::linear::is_linear(&vi.codec, &vi.pix_fmt) {
                    video::load_linear(ff, &file, vi, size, deep)
                } else {
                    video::load_image(ff, &file, size, deep)
                })
            }
            CueKind::Audio(_) => {
                if !info.has_audio {
                    return Err("file has no audio stream".into());
                }
                let voice = self
                    .audio
                    .spawn_voice_sliced(
                        ff,
                        &file,
                        m.start,
                        playback,
                        initial_gain,
                        (m.audio_output, m.audio_channel),
                        &m.sound_chain(),
                        rate,
                        matrix.as_ref(),
                        play_on,
                        speed.clone(),
                        m.audio_bus,
                        Self::sliced(course.as_ref(), shift_file, m),
                    )
                    .map_err(|e| format!("{e:#}"))?;
                PreparedKind::Audio(voice)
            }
            _ => return Err("not a media cue".into()),
        };
        let duration = match &cue.kind {
            CueKind::Image(_) => m.end.filter(|d| *d > 0.0),
            _ => duration,
        };
        Ok(Prepared {
            cue_id: cue.id,
            pass_len,
            course,
            speed: speed.as_ref().map(|p| p.map.clone()),
            sig,
            kind,
            duration,
            warning,
            t0: shift,
            file_from: shift_file,
            shift,
            lead,
        })
    }

    /// Draw a text cue at its output's size, on a thread.
    fn prepare_text(&self, cue: &Cue, t: &TextCue) -> Prepared {
        let size = self.output_size(t.media.output);
        Prepared {
            pass_len: None,
            course: None,
            speed: None,
            cue_id: cue.id,
            sig: PrepSig {
                media: t.media.clone(),
                size,
                camera: None,
                deep: false,
            },
            kind: PreparedKind::Text(draw_text_on_thread(
                crate::live_text::resolve(t, 0.0, crate::live_text::now_hms())
                    .unwrap_or_else(|| t.clone()),
                size,
                self.text_font(t),
            )),
            duration: t.media.end.filter(|d| *d > 0.0),
            warning: None,
            t0: 0.0,
            file_from: 0.0,
            shift: 0.0,
            lead: 0.0,
        }
    }

    /// A text cue's font file as this computer has it (`local_file`, R20):
    /// None with none, or while it is still on its way (NewQ's own font
    /// stands in, and the picture is drawn again when it comes).
    fn text_font(&self, t: &TextCue) -> Option<PathBuf> {
        if t.media.file.as_os_str().is_empty() {
            return None;
        }
        self.local_file(&t.media.file).here().map(Path::to_path_buf)
    }

    /// Draw a shape cue at its output's size, on a thread.
    fn prepare_shape(&self, cue: &Cue, s: &ShapeCue) -> Prepared {
        let size = self.output_size(s.media.output);
        Prepared {
            pass_len: None,
            course: None,
            speed: None,
            cue_id: cue.id,
            sig: PrepSig {
                media: s.media.clone(),
                size,
                camera: None,
                deep: false,
            },
            kind: PreparedKind::Text(draw_shape_on_thread(s.clone(), size)),
            duration: s.media.end.filter(|d| *d > 0.0),
            warning: None,
            t0: 0.0,
            file_from: 0.0,
            shift: 0.0,
            lead: 0.0,
        }
    }

    /// What was got ready for `cue`, if it was got ready as it is now, for a
    /// start at clip time `shift` whose content began at `lead` (`Prepared::fits`).
    fn take_prepared(&mut self, cue: &Cue, shift: f64, lead: f64) -> Option<Prepared> {
        let sig = self.signature(cue)?;
        let idx = self
            .prepared
            .iter()
            .position(|p| p.cue_id == cue.id && p.sig == sig && p.fits(shift, lead))?;
        Some(self.prepared.remove(idx))
    }

    fn alloc_instance(&mut self) -> u64 {
        let i = self.next_instance;
        self.next_instance += 1;
        i
    }

    fn start(&mut self, show: &Show, id: CueId) {
        self.start_at(show, id, StartAt::default());
    }

    /// `start`, as `at` says (a timeline's clip).
    fn start_at(&mut self, show: &Show, id: CueId, at: StartAt) {
        let began = Instant::now();
        self.start_with(show, id, None, at);
        // Starting a cue runs on the main loop: one that takes long shows up
        // as a stall, and this says which.
        let took = began.elapsed();
        if took >= Duration::from_millis(100) {
            let name = show
                .cues
                .iter()
                .find(|c| c.id == id)
                .map_or_else(String::new, |c| c.name.clone());
            log::warn!("starting cue '{name}' took {} ms", took.as_millis());
        }
    }

    /// Begin a dip: fade a colour matte up over the output. The cue itself is
    /// started at the midpoint (see `tick`).
    fn begin_dip(&mut self, show: &Show, cue: &Cue, m: &MediaCue, color: [u8; 4], at: StartAt) {
        let half = (m.fade_in / 2.0).max(0.0);
        // (A timeline's dip waits while its clock stands.)
        let run = self.run_clock(at.run);
        // A matte on each display of the cue.
        let dips = m.displays(show);
        // Outgoing content stays visible under the matte; its sound fades
        // out, and it is removed once the matte is opaque. (Content also on
        // displays the dip isn't on stays there, and is taken from these at
        // the reveal.)
        for other in &mut self.active {
            let showing = other.showing();
            if other.is_layer()
                && !showing.is_empty()
                && showing.iter().all(|o| dips.contains(o))
                && !other.stopping
            {
                other.volume.ramp_to(MIN_DB, half, m.curve);
                let v = other.opacity.value;
                other.opacity.ramp_to(v, half, m.curve);
                other.opacity.follow(run);
                other.volume.follow(run);
                other.stopping = true;
            }
        }
        let mut opacity = Param::new(0.0);
        opacity.ramp_to(1.0, half, m.curve);
        opacity.follow(run);
        let instance = self.alloc_instance();
        self.active.push(ActiveCue {
            instance,
            cue_id: cue.id,
            choice: None,
            kind: ActiveKind::Matte(MatteState {
                output: m.output,
                color,
                half,
                curve: m.curve,
                fired: false,
                fired_at: 0.0,
                start: at,
            }),
            elapsed: 0.0,
            duration: Some(m.fade_in),
            pass_len: None,
            course: None,
            restart_owed: false,
            unmarked: false,
            restart_failed: false,
            restart_tried: None,
            speed: None,
            live_transform: None,
            live_place: None,
            pan_sent: None,
            opacity,
            volume: Param::level(0.0),
            started: true,
            hold: false,
            stopping: false,
            held: false,
            seek_base: 0.0,
            audio_lead: 0.0,
            video_lag: 0.0,
            age: 0.0,
            seeking: None,
            relevel: false,
            lost_logged: false,
            faded: false,
            auto_faded: false,
            followed: true,
            over_by_clock: false,
            panic: false,
            entry: None,
            wipe: None,
            wipe_gain: 1.0,
            wipe_ended: false,
            fade_base: None,
            together: None,
            extra_hold: 0.0,
            own_layer: false,
            run: None,
            outgoing_of: None,
            ends_at: None,
            clocked: false,
            detached: false,
            live_frozen: false,
            lead: 0.0,
            file_from: 0.0,
            clip_zero: None,
            clock_time: 0.0,
            fade_from: None,
            screens: dips.into_iter().map(displays::Screen::on).collect(),
            crossed_by: None,
            joined: false,
            anchor: None,
            sound_zero: None,
            clock_offset: 0.0,
            card: None,
            mix: Default::default(),
        });
        if cue.continue_mode == ContinueMode::AutoContinue {
            self.fire_next(show, cue.id);
        }
    }

    /// Start a cue. `reveal` is set when this is the second half of a dip:
    /// (matte instance, time to fade the matte away). `at` says how (a
    /// timeline's clip).
    fn start_with(&mut self, show: &Show, id: CueId, reveal: Option<(u64, f64)>, at: StartAt) {
        let Some(original) = show.cue(id) else {
            return;
        };
        // (Every way of starting a cue comes here: a group's children, a
        // timeline's clips, a network command.)
        if !original.kind.plays_here() {
            self.cant_play(show, id);
            return;
        }
        if self.camera_missing(original) {
            return;
        }
        // An audition opens no camera or live input (the house may hold the
        // device): said, and what it leads to goes on.
        if self.audition
            && let Some(why) = audition_refuses(&original.kind)
        {
            self.would_send.push((id, why.to_string()));
            if original.continue_mode != ContinueMode::DoNotContinue && !at.part_way() {
                self.fire_next(show, id);
            }
            return;
        }
        // A timeline's clip: whether its clock keeps its end, and where that is;
        // one that is to loop until the clock ends it is played as a loop.
        // With the file (or words) of the variant choice in use.
        let choice = self.choice_for(show, original);
        let played = original.played(choice);
        let clip = at.run.map(|_| self.timeline_clip(show, &played, at.lead));
        let cue = clip
            .as_ref()
            .and_then(|c| c.looped.clone())
            .unwrap_or_else(|| played.into_owned());
        let dips = match &cue.kind {
            CueKind::Video(m) | CueKind::Image(m) => Some(m),
            CueKind::Text(t) => Some(&t.media),
            CueKind::Shape(s) => Some(&s.media),
            CueKind::Shader(s) => Some(&s.media),
            CueKind::Camera(c) => Some(&c.media),
            _ => None,
        };
        // (A seek's clips cut in together: no dip.)
        if reveal.is_none()
            && at.chase.is_none()
            && let Some(m) = dips
            && let Some(color) = m.transition.dip_color()
        {
            self.begin_dip(show, &cue, m, color, at);
            return;
        }
        // Part way in: where its content starts, or nothing if it has none left
        // there (`None`); a video that holds its last frame shows that.
        let Some(at) = self.part_way_start(show, &cue, at) else {
            return;
        };
        let instance = self.alloc_instance();
        let mut active = ActiveCue {
            instance,
            cue_id: id,
            choice,
            kind: ActiveKind::Wait,
            elapsed: 0.0,
            duration: None,
            pass_len: None,
            course: None,
            restart_owed: false,
            unmarked: false,
            restart_failed: false,
            restart_tried: None,
            speed: None,
            live_transform: None,
            live_place: None,
            pan_sent: None,
            opacity: Param::new(1.0),
            volume: Param::level(0.0),
            started: true,
            hold: false,
            stopping: false,
            held: false,
            seek_base: 0.0,
            audio_lead: 0.0,
            video_lag: 0.0,
            age: 0.0,
            seeking: None,
            relevel: false,
            lost_logged: false,
            faded: false,
            auto_faded: false,
            followed: false,
            over_by_clock: false,
            panic: false,
            entry: None,
            wipe: None,
            wipe_gain: 1.0,
            wipe_ended: false,
            fade_base: None,
            together: None,
            extra_hold: 0.0,
            own_layer: false,
            run: None,
            outgoing_of: None,
            ends_at: None,
            clocked: false,
            detached: false,
            live_frozen: false,
            lead: 0.0,
            file_from: 0.0,
            clip_zero: None,
            clock_time: 0.0,
            fade_from: None,
            screens: Vec::new(),
            crossed_by: None,
            joined: false,
            anchor: None,
            sound_zero: None,
            clock_offset: 0.0,
            card: None,
            mix: Default::default(),
        };
        // A timeline's clip: its keyframes follow its run's clock from here.
        if let Some((zero, t)) = at.run.and_then(|r| self.timeline_clock_time(original, r)) {
            active.clip_zero = Some(zero);
            active.clock_time = t;
        }
        // Overlapping clips crossfade (`crossfade_overlaps`): over the earlier
        // clips on its track for the overlap, and a clip crossed so has no
        // fade-out of its own. (A seek's clips come in as the chase says.)
        let overlap = match at.run {
            Some(_) if at.chase.is_none() => self.timeline_overlap(show, original),
            _ => None,
        };
        if at.run.is_some() {
            active.crossed_by = self.timeline_crossed_by(show, original);
        }
        active.extra_hold = self.started_early.remove(&cue.id).unwrap_or(0.0);
        let mut ok = true;
        // It couldn't start (its file, an empty group): not counted as played.
        let mut failed = false;
        let mut begun = None;
        active.own_layer = show.own_layers;
        // Its blend mode and masks from its first frame: a mask file read
        // with its preload, else from now (nothing shows through it till
        // then). A track matte that can't work is said here, at GO.
        if let Some(m) = cue
            .kind
            .media()
            .filter(|_| !matches!(cue.kind, CueKind::Audio(_) | CueKind::LiveAudio(_)))
        {
            // (What its preload's read came to is said now.)
            active.mix = self
                .mask_preloads
                .remove(&cue.id)
                .map(masks::CueMix::taken_at_go)
                .unwrap_or_default();
            let finder = self.media_finder.clone().or_else(crate::net::media::finder);
            for why in active.mix.follow(m, finder.as_ref(), Instant::now()) {
                self.problem(format!("Cue {} ({}): {why}", cue.number, cue.name));
            }
            if let Some(why) = masks::matte_trouble(show, &cue) {
                self.problem(format!("Cue {} ({}): {why}", cue.number, cue.name));
            }
        }
        // A child with a pre-wait (or a lead-in) comes in by itself, later, and
        // replaces what was there. (A show from before layers were kept apart:
        // they all replace each other.) A seek's clips come in together.
        let together = at.together;
        active.together = if at.chase.is_some() {
            together
        } else if cue.pre_wait > 0.0 || at.lead > 0.0 || !show.own_layers {
            None
        } else {
            together
        };
        match &cue.kind {
            CueKind::Video(_)
            | CueKind::Image(_)
            | CueKind::Audio(_)
            | CueKind::Text(_)
            | CueKind::Shape(_)
            | CueKind::Shader(_)
            | CueKind::Camera(_)
            | CueKind::LiveAudio(_) => {
                let m = cue.kind.media().expect("these cues have playback settings");
                // A file part way in needs decoders of its own place: what was
                // got ready for it there (a jump's), else its own are started.
                let file = matches!(cue.kind, CueKind::Video(_) | CueKind::Audio(_));
                let (shift, lead) = if file { (at.from, at.lead) } else { (0.0, 0.0) };
                let left = crate::media::slices::Leaves::from_pairs(&at.slices_left);
                // What was got ready plays the slices left as they were then:
                // not taken for a start that has others (a follower's, from
                // the primary's record).
                let ready = self.take_prepared(&cue, shift, lead).filter(|p| {
                    p.course
                        .as_ref()
                        .is_none_or(|c| c.course.leaves().pairs() == left.pairs())
                });
                let prepared = match ready {
                    Some(p) => Ok(p),
                    None => match (&cue.kind, &self.ff) {
                        (CueKind::Text(t), _) => Ok(self.prepare_text(&cue, t)),
                        (CueKind::Shape(s), _) => Ok(self.prepare_shape(&cue, s)),
                        (CueKind::Shader(s), _) => self.prepare_shader(&cue, s),
                        (CueKind::LiveAudio(c), _) => self.prepare_live_audio(&cue, c),
                        (_, None) => Err("ffmpeg not found".to_string()),
                        (CueKind::Camera(c), Some(_)) => self.prepare_camera(&cue, c),
                        (_, Some(ff)) => {
                            let ff = ff.clone();
                            // Not read yet: don't make the whole show wait for
                            // ffprobe. The cue starts when the answer is in.
                            let read = m.probe_file();
                            let known = match self.probe.get_urgent(Some(&ff), &read) {
                                ProbeState::Ready(info) => Ok(m.as_read(info)),
                                ProbeState::Failed(e) => Err(e.clone()),
                                ProbeState::Pending => {
                                    self.pending.push(PendingCue {
                                        cue_id: id,
                                        remaining: 0.0,
                                        total: 1.0,
                                        reading: Some(Reading {
                                            file: read,
                                            since: Instant::now(),
                                            reveal,
                                            shared: self.sync.map(|s| s.now),
                                            clock: self.run_clock(at.run).map(|c| c.1),
                                        }),
                                        run: None,
                                        at: 0.0,
                                        waits_for_fade: false,
                                        start: at,
                                    });
                                    return;
                                }
                            };
                            known
                                .and_then(|info| self.prepare_left(&cue, &info, shift, lead, &left))
                        }
                    },
                };
                match prepared {
                    Err(e) => {
                        self.problem(format!("Cue {} ({}): {e}", cue.number, cue.name));
                        ok = false;
                        failed = true;
                    }
                    Ok(p) => {
                        if let Some(w) = &p.warning {
                            self.problem(format!("Cue {} ({}): {w}", cue.number, cue.name));
                        }
                        active.duration = p.duration;
                        active.file_from = p.file_from;
                        if at.part_way() {
                            // Its own time from `from`; a held picture's or a camera's
                            // time and a live sound's run count from its lead-in, a
                            // file's length from where its decoders begin.
                            active.lead = at.lead;
                            active.elapsed = at.from;
                            active.seek_base = at.from;
                            if holds(&cue.kind) || matches!(cue.kind, CueKind::LiveAudio(_)) {
                                active.extra_hold += at.lead;
                                active.duration = p.duration.map(|d| d + active.extra_hold);
                            } else {
                                active.duration = p.duration.map(|d| d + at.from);
                            }
                        }
                        active.pass_len = p.pass_len;
                        active.course = p.course.clone();
                        active.speed = p.speed.clone();
                        active.started = false;
                        active.audio_lead =
                            show.audio_delay_ms(show.sound_output(m)) as f64 / 1000.0;
                        active.video_lag = show.video_delay_ms(m.output) as f64 / 1000.0;
                        let carded = matches!(p.kind, PreparedKind::Card(_) | PreparedKind::Silent);
                        active.kind = match p.kind {
                            PreparedKind::Card(loader) => ActiveKind::Image(ImageState {
                                image: None,
                                version: 0,
                                loader: Some(loader),
                                output: m.output,
                                layer: m.layer,
                                fit: Fit::Stretch,
                                transform: m.transform,
                                color: m.color,
                                fx: VideoFx::at(&m.effects, 0.0),
                                redraw: None,
                                live: None,
                                shader: None,
                            }),
                            PreparedKind::Silent | PreparedKind::Elsewhere => ActiveKind::Wait,
                            PreparedKind::Video { player, voice } => {
                                ActiveKind::Video(Box::new(VideoState {
                                    player,
                                    voice,
                                    output: m.output,
                                    layer: m.layer,
                                    fit: m.fit,
                                    transform: m.transform,
                                    color: m.color,
                                    fx: VideoFx::at(&m.effects, 0.0),
                                    spawned_at: Instant::now(),
                                    picture_at: 0.0,
                                }))
                            }
                            PreparedKind::Image(loader) => ActiveKind::Image(ImageState {
                                image: None,
                                version: 0,
                                loader: Some(loader),
                                output: m.output,
                                layer: m.layer,
                                fit: m.fit,
                                transform: m.transform,
                                color: m.color,
                                fx: VideoFx::at(&m.effects, 0.0),
                                redraw: None,
                                live: None,
                                shader: None,
                            }),
                            PreparedKind::Audio(voice) => ActiveKind::Audio(voice),
                            // Drawn at its display's size by its shader.
                            PreparedKind::Shader(loader) => ActiveKind::Image(ImageState {
                                image: None,
                                version: 0,
                                loader: None,
                                output: m.output,
                                layer: m.layer,
                                fit: m.fit,
                                transform: m.transform,
                                color: m.color,
                                fx: VideoFx::at(&m.effects, 0.0),
                                redraw: None,
                                live: None,
                                shader: Some(Box::new(shader::ShaderPlay::new(loader))),
                            }),
                            // Text is drawn at the output's size, so it is never fitted.
                            PreparedKind::Text(loader) => ActiveKind::Image(ImageState {
                                image: None,
                                version: 0,
                                loader: Some(loader),
                                output: m.output,
                                layer: m.layer,
                                fit: Fit::Stretch,
                                transform: m.transform,
                                color: m.color,
                                fx: VideoFx::at(&m.effects, 0.0),
                                redraw: drawing_key(
                                    &cue.kind,
                                    self.output_size(m.output),
                                    match &cue.kind {
                                        CueKind::Text(t) => self.text_font(t),
                                        _ => None,
                                    }
                                    .as_deref(),
                                )
                                .map(|key| Redraw {
                                    key,
                                    pending: None,
                                    font: None,
                                    retried: false,
                                }),
                                live: match &cue.kind {
                                    CueKind::Text(t) if t.source.is_live() => {
                                        crate::live_text::resolve(
                                            t,
                                            0.0,
                                            crate::live_text::now_hms(),
                                        )
                                        .map(|r| {
                                            LiveText {
                                                size: self.output_size(m.output),
                                                drawn: live_key(&r, self.text_font(t).as_deref()),
                                                pending: None,
                                                font: None,
                                                retried: false,
                                            }
                                        })
                                    }
                                    _ => None,
                                },
                                shader: None,
                            }),
                        };
                        if matches!(active.kind, ActiveKind::Wait) && !carded {
                            // A sound that plays on other computers keeps its
                            // time from now.
                            active.started = true;
                        }
                        if carded {
                            active.card =
                                Some(Box::new(cards::CardState::new(m.file.clone(), m.fit)));
                            // Silence keeps its time from now.
                            if matches!(active.kind, ActiveKind::Wait) {
                                active.started = true;
                            }
                        }
                        // A picture is on each of its displays.
                        if active.is_visual() {
                            active.screens = m
                                .displays(show)
                                .into_iter()
                                .map(displays::Screen::on)
                                .collect();
                        }
                        let transition = if active.is_visual() {
                            m.transition
                        } else {
                            Transition::FadeIn
                        };
                        // (fade-in time for opacity, for volume); a seek's clips cut in.
                        let transition = if at.chase.is_some() {
                            Transition::Cut
                        } else {
                            transition
                        };
                        let (fade_op, fade_vol) = match (reveal, transition) {
                            (Some((matte, time)), _) => {
                                active.entry = Some(EntryAction::Reveal {
                                    matte,
                                    time,
                                    curve: m.curve,
                                });
                                (0.0, time)
                            }
                            (None, Transition::Cut) => {
                                active.entry = Some(EntryAction::Cut);
                                (0.0, 0.0)
                            }
                            (None, Transition::Crossfade) => {
                                active.entry = Some(EntryAction::Crossfade {
                                    time: m.fade_in,
                                    curve: m.curve,
                                });
                                (m.fade_in, m.fade_in)
                            }
                            // A wipe: at its own opacity from the start,
                            // shown as far as the wipe has gone; one of no
                            // time is a cut.
                            (None, t) if t.wipe_shape().is_some() => {
                                let time = if m.fade_in.is_finite() {
                                    m.fade_in
                                } else {
                                    0.0
                                };
                                if let (Some(shape), true) = (t.wipe_shape(), time > 0.0) {
                                    active.entry = Some(EntryAction::Wipe { curve: m.curve });
                                    active.wipe = Some(WipeRun::new(m, shape, time));
                                    (0.0, time)
                                } else {
                                    active.entry = Some(EntryAction::Cut);
                                    (0.0, 0.0)
                                }
                            }
                            (None, _) => (m.fade_in, m.fade_in),
                        };
                        let (fade_op, fade_vol) = match &overlap {
                            Some(o) if reveal.is_none() => {
                                // A wipe over the time it overlaps the one
                                // before (a group's, a timeline's).
                                let wipes = transition.wipe_shape().filter(|_| o.secs > 0.0);
                                if let (Some(shape), true) = (wipes, active.is_visual()) {
                                    active.entry = Some(EntryAction::Wipe { curve: m.curve });
                                    active.wipe = Some(WipeRun::new(m, shape, o.secs));
                                } else if active.is_visual() {
                                    active.wipe = None;
                                    active.entry = Some(EntryAction::Crossfade {
                                        time: o.secs,
                                        curve: m.curve,
                                    });
                                } else {
                                    // A sound fades the ones it crosses out under it.
                                    let clock = self.run_clock(at.run);
                                    for a in &mut self.active {
                                        if a.run == at.run
                                            && o.over.contains(&a.cue_id)
                                            && !a.stopping
                                            && !a.is_matte()
                                        {
                                            a.fade_out_and_stop(o.secs, m.curve);
                                            a.follow(clock);
                                        }
                                    }
                                }
                                let op = if active.wipe.is_some() { 0.0 } else { o.secs };
                                (op, o.secs)
                            }
                            _ => (fade_op, fade_vol),
                        };
                        // Its opacity keyframes where it starts, so it doesn't show at
                        // its base opacity first (a lead-in starts where they are 0).
                        let base = if at.part_way() {
                            m.motion.opacity_at(m.opacity, active.key_time())
                        } else {
                            m.opacity
                        };
                        active.opacity = Param::new(if fade_op > 0.0 { 0.0 } else { base });
                        active.opacity.ramp_to(m.opacity, fade_op, m.curve);
                        active.volume =
                            Param::level(if fade_vol > 0.0 { MIN_DB } else { m.volume_db });
                        active.volume.ramp_to(m.volume_db, fade_vol, m.curve);
                        if let Some(ch) = &at.chase {
                            timeline::chase_levels(&mut active, m, ch);
                        }
                        // A timeline's clip: its fade-in (and what a seek left
                        // going) waits while its clock stands.
                        active.follow(self.run_clock(at.run));
                    }
                }
            }
            CueKind::Fade(f) => {
                active.kind = ActiveKind::Fade;
                active.duration = Some(f.duration);
                let mut hit = false;
                // A group as target means its children.
                // (A fade of a bus fades no cue.)
                let targets = f
                    .target
                    .filter(|_| f.bus.is_none())
                    .map(|t| show.with_children(t))
                    .unwrap_or_default();
                // A timeline's fade cue: what it ramps moves with the timeline's
                // clock, waiting while it stands. One fired by hand always moves.
                let clock = self.run_clock(at.run);
                active.fade_from = clock.map(|(_, pos)| pos);
                // A timeline's clips waiting for this fade to raise them start now
                // (from their in points), and it fades them up.
                hit |= self.timeline_wake(show, f, &targets);
                let mut messages_later: Vec<String> = Vec::new();
                // A bus's level (`engine/buses.rs`), which keeps what it is faded to.
                if let Some(b) = f.bus {
                    hit |= self.bus_fade(show, b, f, instance, active.elapsed);
                }
                for t in &mut self.active {
                    if !targets.contains(&t.cue_id) || t.stopping {
                        continue;
                    }
                    hit = true;
                    t.faded = true;
                    if let Some(o) = f.opacity {
                        t.opacity.ramp_to(o, f.duration, f.curve);
                        t.opacity.follow(clock);
                    }
                    if let Some(v) = f.volume_db {
                        t.volume.ramp_to(v, f.duration, f.curve);
                        t.volume.follow(clock);
                    }
                    if !f.geometry.is_empty()
                        && let Some(m) = show.cue(t.cue_id).and_then(|c| c.kind.media())
                    {
                        // From where the picture is now (a value from outside included).
                        let now = match &t.live_transform {
                            Some(lt) => lt.apply(&m.transform),
                            None => self.outside.geometry(
                                t.instance,
                                m.motion.transform_at(&m.transform, t.key_time()),
                            ),
                        };
                        let lt = t
                            .live_transform
                            .get_or_insert_with(|| LiveTransform::from(&now));
                        let g = f.geometry;
                        for (param, to) in [
                            (&mut lt.x, g.x),
                            (&mut lt.y, g.y),
                            (&mut lt.scale_x, g.scale_x),
                            (&mut lt.scale_y, g.scale_y),
                            (&mut lt.rotation, g.rotation),
                        ] {
                            if let Some(to) = to.filter(|v| v.is_finite()) {
                                param.ramp_to(to, f.duration, f.curve);
                                param.follow(clock);
                            }
                        }
                    }
                    // What was set from outside lets go of what the fade takes.
                    {
                        use crate::show::ValueTarget as V;
                        let g = f.geometry;
                        let taken = [
                            (f.opacity.is_some(), V::Opacity),
                            (f.volume_db.is_some(), V::Level),
                            (g.x.is_some(), V::X),
                            (g.y.is_some(), V::Y),
                            (g.scale_x.is_some(), V::ScaleX),
                            (g.scale_y.is_some(), V::ScaleY),
                        ];
                        let taken: Vec<V> = taken
                            .iter()
                            .filter(|(on, _)| *on)
                            .map(|(_, v)| *v)
                            .collect();
                        self.outside.let_go(t.instance, &taken);
                    }
                    // Its sound moved in the room (`engine/place.rs`).
                    if !f.place.is_empty()
                        && let Some(m) = show.cue(t.cue_id).and_then(|c| c.kind.media())
                    {
                        place::fade(t, m.place, f, instance, active.elapsed);
                    }
                    if !f.shader.is_empty()
                        && let ActiveKind::Image(i) = &mut t.kind
                        && let Some(sh) = &mut i.shader
                        && let Some(CueKind::Shader(s)) = show.cue(t.cue_id).map(|c| &c.kind)
                    {
                        sh.fade(&f.shader, &s.params, f.duration, f.curve, clock);
                    }
                    if let Some(v) = t.voice() {
                        for c in &f.matrix {
                            if c.db.is_finite()
                                && !v.fade_crosspoint(c.from, c.to, c.db, f.duration)
                                && v.has_crosspoints()
                            {
                                messages_later.push(format!(
                                    "Fade cue {}: crosspoint {} → {} can't be faded (the cue \
                                     hasn't it, or it is past the first {} of its matrix)",
                                    cue.number,
                                    u32::from(c.from) + 1,
                                    u32::from(c.to) + 1,
                                    crate::media::audio::MAX_FADEABLE
                                ));
                            }
                        }
                    }
                    if f.stop_target {
                        // Ensure the stop happens after `duration` even if no level changes.
                        if f.opacity.is_none() {
                            t.opacity.ramp_to(t.opacity.value, f.duration, f.curve);
                            t.opacity.follow(clock);
                        }
                        t.stopping = true;
                    }
                }
                if f.stop_target {
                    // Cues of the target still waiting to start won't start.
                    let waiting = self.pending.len();
                    self.pending.retain(|p| !targets.contains(&p.cue_id));
                    hit |= self.pending.len() != waiting;
                }
                for m in messages_later {
                    self.log(m);
                }
                if !hit && f.bus.is_some() {
                    self.log(format!(
                        "Fade cue {}: its bus isn't in the show, or it sets no level",
                        cue.number
                    ));
                } else if !hit {
                    let target = f
                        .target
                        .and_then(|t| show.cue(t))
                        .map(|c| format!("{} ({})", c.number, c.name))
                        .unwrap_or_else(|| "none".into());
                    self.log(format!(
                        "Fade cue {}: target {target} is not playing",
                        cue.number
                    ));
                }
            }
            CueKind::Stop(s) => {
                ok = false; // instantaneous; nothing stays active
                match (s.target, s.use_own_fade) {
                    (None, false) => self.stop_all(s.fade),
                    (None, true) => {
                        self.pending.clear();
                        let all: Vec<u64> = self.active.iter().map(|a| a.instance).collect();
                        for i in all {
                            self.fade_out_instance(show, i);
                        }
                    }
                    (Some(t), false) => self.stop_cue(t, s.fade),
                    (Some(t), true) => self.fade_out_cue(show, t),
                }
            }
            CueKind::Wait(w) => {
                active.kind = ActiveKind::Wait;
                active.duration = Some(w.duration);
            }
            CueKind::Screen(s) => {
                // Its time is kept as a fade cue's is (by a shared clock, by
                // its timeline's clock); the move it starts outlives it.
                active.kind = ActiveKind::Fade;
                active.duration = Some(screens::length(s));
                active.fade_from = self.run_clock(at.run).map(|(_, pos)| pos);
                active.elapsed = at.from.max(0.0);
                self.screen_cue(show, &cue, s, instance, at.from);
            }
            CueKind::Timecode(t) => {
                active.duration = (t.duration > 0.0).then_some(t.duration);
                // In a show network the primary alone makes timecode (R8);
                // an audition makes none, and says what it would have.
                if self.audition {
                    let words = timecode_words(t);
                    self.would_send.push((id, words));
                }
                let here = self.sends_here();
                let mtc = (here && t.sends.mtc())
                    .then(|| {
                        self.outbox
                            .start_timecode(t.port.clone(), t.start, t.rate, t.drop_frame)
                    })
                    .flatten();
                let ltc = if here && t.sends.ltc() {
                    match self.start_ltc(t) {
                        Ok(v) => Some(v),
                        Err(e) => {
                            self.problem(format!("Cue {}: LTC: {e}", cue.number));
                            None
                        }
                    }
                } else {
                    None
                };
                active.kind = ActiveKind::Timecode(TimecodeOut { mtc, ltc });
            }
            CueKind::Control(c) => {
                ok = false; // instantaneous; nothing stays active
                self.control(show, &cue, c);
            }
            CueKind::Send(s) => {
                ok = false; // instantaneous; nothing stays active
                // In a show network the primary alone sends (ruling R8); an
                // audition never does, and says what it would have.
                if self.audition {
                    let words = format!("would send {}", crate::output::describe(s));
                    self.would_send.push((id, words));
                } else if self.sends_here() {
                    self.outbox.send(Outgoing::from_cue(s));
                }
            }
            CueKind::Group(g) => {
                // The children this pass plays, in the order they play: a
                // random group's one pick, a shuffled playlist's order.
                let armed: Vec<CueId> = show.armed_children(id).iter().map(|c| c.id).collect();
                let children: Vec<CueId> = match g.mode {
                    _ if armed.is_empty() => armed,
                    GroupMode::Random => {
                        let k = self.draws.take(id);
                        draws::pick(self.draws.seed, id, k, armed.len(), g.no_repeat)
                            .map(|i| vec![armed[i]])
                            .unwrap_or_default()
                    }
                    _ if g.shuffles() => self.shuffled(id, &armed, g.loops()),
                    _ => armed,
                };
                if children.is_empty() {
                    ok = false; // nothing to wait for
                    failed = true;
                    // Its own continue isn't followed: what led here stops.
                    if g.mode == GroupMode::Enter {
                        self.log(format!(
                            "Cue {} ({}): \"start first and enter\" with no armed child: \
                             nothing starts, and what led to it stops here",
                            cue.number, cue.name
                        ));
                    }
                } else {
                    active.duration = match g.mode {
                        GroupMode::Random => show
                            .cue(children[0])
                            .and_then(|c| Some(c.pre_wait + self.cue_duration(show, c)??)),
                        _ => self.cue_duration(show, &cue).flatten(),
                    };
                    // A slide show that advances on GO starts with its first slide.
                    let deck = g.slides.is_some_and(|s| s.advance == Advance::OnGo);
                    let first = match g.mode {
                        _ if deck => 1,
                        GroupMode::Timeline => children.len(),
                        // (One of a newer NewQ's never gets here: `cant_play`.)
                        GroupMode::Playlist
                        | GroupMode::Random
                        | GroupMode::Enter
                        | GroupMode::Other(_) => 1,
                    };
                    if g.mode == GroupMode::Timeline && !deck && g.slides.is_none() {
                        // A timeline: its run starts the children on its clock
                        // (those at 0 once the group is on, below). Opened for a
                        // seek (`hold`), the seek sets its run.
                        let key = TimelineKey::Group(id);
                        if !at.hold {
                            self.timeline_begin(show, key, instance);
                            begun = Some(key);
                        }
                    } else {
                        for &child in &children[..first] {
                            self.fire(show, child);
                        }
                    }
                    active.kind = ActiveKind::Group(GroupState {
                        mode: g.mode,
                        children,
                        next: first,
                        deck,
                        looping: g.loops(),
                        shuffled: g.shuffles(),
                        played: 0.0,
                    });
                }
            }
            // Never started: `start_with` turns it away first.
            CueKind::Unknown(_) => ok = false,
        }
        // Started (its action ran, instant or not): its pre-wait counts
        // towards a looping playlist's pass.
        if !failed && !at.part_way() && !at.hold {
            self.credit_loop(id, cue.pre_wait);
        }
        // Played, for the cue list's mark (an audition is its own engine),
        // once it really started (not a file that couldn't be read). One
        // started held (a parked or scrubbed timeline's clip, a group opened
        // for a seek) is marked when it first runs (`mark_played`).
        if !failed {
            if at.hold {
                active.unmarked = true;
            } else {
                self.played.insert(id);
            }
        }
        if ok {
            if let (Some(_), Some(clip)) = (at.run, clip) {
                self.timeline_adopt(show, &mut active, &at, clip);
            }
            active.clock_offset = active.elapsed - active.clock_time;
            self.active.push(active);
            // A timeline group's run starts what is at 0, in order.
            if let Some(key) = begun {
                self.timeline_step(show, key, 0.0);
            }
        } else {
            // A failed dip still has to fade its matte away.
            if let Some((matte, time)) = reveal {
                self.apply_entry(
                    0,
                    EntryAction::Reveal {
                        matte,
                        time,
                        curve: Curve::SCurve,
                    },
                );
            }
            if cue.continue_mode == ContinueMode::AutoFollow {
                self.fire_next(show, id);
            }
        }
        // For a dip, continues were handled when the dip began. A start part way
        // in (a seek's) is not a cue being fired: nothing follows it.
        if cue.continue_mode == ContinueMode::AutoContinue
            && reveal.is_none()
            && !at.part_way()
            && !at.hold
        {
            self.fire_next(show, id);
        }
    }

    /// The pictures wipes take off, kept to their wipes, display by display
    /// (`Screen::wiper`). A tie ends (that display goes) when its wipe is
    /// over or its wiping cue has gone, or is going everywhere itself (a
    /// second transition over the wiping cue takes what it covered by that
    /// one's end). While it lasts the display keeps the share of its level
    /// the wiping cue keeps as it fades out (`fade_share`), down a chain of
    /// wipes, multiplying the cue's own (an operator's fade still works); a
    /// cue wiped off all it is on has its sound follow the wipes
    /// (`wipe_gain`), so a held or paused wipe holds it too.
    fn tend_wiped(&mut self) {
        for a in &mut self.active {
            a.note_fade_base();
        }
        // The ties: (covered cue, display) -> the wiping cue.
        let mut ties: HashMap<(u64, OutputId), u64> = HashMap::new();
        for a in &self.active {
            for s in a.screens.iter().filter(|s| !s.gone) {
                if let Some(w) = s.wiper {
                    ties.insert((a.instance, s.output), w);
                }
            }
        }
        if ties.is_empty() {
            for a in &mut self.active {
                a.wipe_gain = 1.0;
            }
            return;
        }
        // Each cue's wipe's progress, the share of its level it keeps as it
        // fades out (none for one fading out itself: its own fade is its
        // level), and its level on each display it is on (its exit there).
        struct Info {
            progress: Option<f32>,
            keep: f32,
            on: HashMap<OutputId, f32>,
        }
        let info: HashMap<u64, Info> = self
            .active
            .iter()
            .map(|a| {
                let on = a
                    .screens
                    .iter()
                    .filter(|s| !s.gone)
                    .map(|s| (s.output, s.exit.as_ref().map_or(1.0, |p| p.value)))
                    .collect();
                let info = Info {
                    progress: a.wipe.as_ref().map(|w| w.progress.value),
                    keep: a.fade_share(),
                    on,
                };
                (a.instance, info)
            })
            .collect();
        // Which end: their wipe over, their wiping cue gone or no longer on
        // that display; then, again, those whose cue goes everywhere by that.
        let mut ended: HashSet<(u64, OutputId)> = HashSet::new();
        let mut going: HashSet<u64> = HashSet::new();
        loop {
            let mut more = false;
            for (k, w) in &ties {
                let over = info
                    .get(w)
                    .is_none_or(|i| i.progress.is_none() || !i.on.contains_key(&k.1))
                    || going.contains(w);
                if over && ended.insert(*k) {
                    more = true;
                }
            }
            for a in &self.active {
                let left = a
                    .screens
                    .iter()
                    .filter(|s| !s.gone)
                    .all(|s| s.wiper.is_some() && ended.contains(&(a.instance, s.output)));
                if left && a.under_wipe() && going.insert(a.instance) {
                    more = true;
                }
            }
            if !more {
                break;
            }
        }
        // A display's share: the wiping cue's level there (its fade and
        // its exit), times that cue's share there if a wipe is taking it
        // off too (to a depth, against rings).
        fn share(
            ties: &HashMap<(u64, OutputId), u64>,
            info: &HashMap<u64, Info>,
            of: u64,
            o: OutputId,
            depth: u32,
        ) -> f32 {
            match ties.get(&(of, o)) {
                Some(w) if depth < 16 => {
                    let here = info
                        .get(w)
                        .map_or(1.0, |i| i.keep * i.on.get(&o).copied().unwrap_or(1.0));
                    here * share(ties, info, *w, o, depth + 1)
                }
                _ => 1.0,
            }
        }
        for a in &mut self.active {
            let me = a.instance;
            // Fading out to stop itself: its own fade is its level.
            let own_fade = a.fade_base.is_some() && a.stopping;
            let mut gain: Option<f32> = None;
            for s in a.screens.iter_mut().filter(|s| !s.gone) {
                let Some(w) = s.wiper else {
                    continue;
                };
                if ended.contains(&(me, s.output)) {
                    s.gone = true;
                    s.wiper = None;
                    s.share = 1.0;
                    continue;
                }
                s.share = if own_fade {
                    1.0
                } else {
                    share(&ties, &info, me, s.output, 0)
                };
                let p = info.get(&w).and_then(|i| i.progress).unwrap_or(1.0);
                let g = db_to_gain(Curve::Linear.value(0.0, MIN_DB, f64::from(p), true)) * s.share;
                gain = Some(gain.map_or(g, |x: f32| x.max(g)));
            }
            a.wipe_gain = if a.all_wiped() {
                gain.unwrap_or(1.0)
            } else {
                1.0
            };
        }
        self.active.retain(|a| !a.gone_everywhere());
    }

    /// Run a cue's entry action once its first frame is on screen. What it
    /// replaces, it replaces on its own displays alone: a cue also on others
    /// stays on those (`displays.rs`).
    fn apply_entry(&mut self, instance: u64, e: EntryAction) {
        // A cut or crossfade whose cue has already gone (another cue's entry on the
        // same tick replaced it) replaces nothing: with no cue of its own left on
        // the display, it would clear the display.
        if matches!(
            e,
            EntryAction::Cut | EntryAction::Crossfade { .. } | EntryAction::Wipe { .. }
        ) && !self.active.iter().any(|a| a.instance == instance)
        {
            return;
        }
        // Cues started together by one group don't replace each other.
        let together = self
            .active
            .iter()
            .find(|a| a.instance == instance)
            .and_then(|a| a.together);
        let brother = |o: &ActiveCue| together.is_some() && o.together == together;
        // A timeline's clip coming in: what it fades waits while its clock stands.
        let run = self.run_clock(
            self.active
                .iter()
                .find(|a| a.instance == instance)
                .and_then(|a| a.run),
        );
        // A picture replaces only what is on its own layer of its displays (and a
        // dip's matte, which covers every layer): the other layers stay.
        let entering = self.active.iter().find(|a| a.instance == instance);
        let layer = entering.and_then(|a| a.layer_no());
        let here = entering.map(|a| a.showing()).unwrap_or_default();
        // A show from before layers were kept apart: everything on the display.
        let own_layer = entering.is_some_and(|a| a.own_layer);
        let replaced =
            |o: &ActiveCue| o.is_layer() && (!own_layer || o.is_matte() || o.layer_no() == layer);
        match e {
            EntryAction::Cut => {
                let mut gone = Vec::new();
                for o in &mut self.active {
                    if o.instance != instance
                        && !brother(o)
                        && replaced(o)
                        && !o.cut_from(&here, run)
                    {
                        gone.push(o.instance);
                    }
                }
                self.active.retain(|o| !gone.contains(&o.instance));
            }
            EntryAction::Crossfade { time, curve } => {
                for o in &mut self.active {
                    // What was there before it: a slide started after this one (a
                    // quick second GO) is not for this one to fade away.
                    if o.instance < instance && replaced(o) && !o.stopping && !brother(o) {
                        o.crossfade_from(&here, time, curve, run);
                    }
                }
            }
            EntryAction::Wipe { curve } => {
                for o in &mut self.active {
                    // What was there before it, as a crossfade's (one partly
                    // wiped off already is not stopping: its other displays
                    // can be wiped too).
                    // A dip's matte is no picture to wipe off: its reveal
                    // fades it.
                    if o.instance < instance
                        && replaced(o)
                        && !o.stopping
                        && !brother(o)
                        && !o.is_matte()
                    {
                        o.wiped_from(&here, instance, curve, run);
                    }
                }
            }
            EntryAction::Reveal { matte, time, curve } => {
                let out = self
                    .active
                    .iter()
                    .find(|a| a.instance == matte)
                    .map(|a| a.showing())
                    .unwrap_or_default();
                let mut gone = Vec::new();
                for o in &mut self.active {
                    if o.instance != instance
                        && o.instance != matte
                        && !brother(o)
                        && o.is_layer()
                        && !o.cut_from(&out, run)
                    {
                        gone.push(o.instance);
                    }
                }
                self.active.retain(|o| !gone.contains(&o.instance));
                if let Some(m) = self.active.iter_mut().find(|a| a.instance == matte) {
                    m.opacity.ramp_to(0.0, time, curve);
                    m.opacity.follow(run);
                    m.stopping = true;
                }
            }
        }
    }

    // ----- Per-frame update --------------------------------------------------

    /// The time in its cue of the frame a video cue shows (its decoders count
    /// from where they began, `seek_base`), for the sync trial.
    #[cfg(test)]
    pub fn shown_frame(&self, id: CueId) -> Option<f64> {
        let a = self.active.iter().rev().find(|a| a.cue_id == id)?;
        match &a.kind {
            ActiveKind::Video(v) => v.player.current().map(|f| a.seek_base + f.pts),
            _ => None,
        }
    }

    /// Tick by a shared clock (the network sync trial, `crate::net`): `now` is
    /// the shared time, which several computers agree on. The tick's `dt` is
    /// how far it moved, and the cues started from here on, and the timelines'
    /// runs, are anchored to it: a cue's time is `now` less the shared time it
    /// began at (`ActiveCue::anchor`), however late its decoders were ready, and
    /// a running timeline's clock is `now` less the shared time it was at 0
    /// (`Run::anchor`), however late its clips were cued. A cue fired between
    /// two ticks began at the earlier one's time, so to start something at
    /// shared time T, tick to T and fire it then. A sound cue's time is the
    /// clock's too; what its device plays is kept to it (`Voice::keep_to`: a
    /// sound that started late skips ahead), and a picture with sound follows
    /// the clock, not the sound. Alone, the app calls `tick`, as it always did.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn tick_shared(&mut self, show: &Show, now: f64) {
        let s = self.sync.get_or_insert(SharedTime { now });
        // The shared clock never goes back; a tick that says it did stands still.
        let prev = s.now;
        let now = if now.is_finite() { now.max(prev) } else { prev };
        s.now = now;
        // Started since the last tick (by GO, or at its end), or let go by a
        // timeline: they began, or go on, from its time.
        for a in &mut self.active {
            if a.anchor.is_none() && a.run.is_none() {
                a.anchor = Some(prev - a.elapsed);
            }
        }
        self.runs.anchor_runs(prev);
        self.tick(show, now - prev);
    }

    /// The shared time of the tick under way (or the last), when ticking by a
    /// shared clock; a timeline's step that started a jump puts its own here.
    fn shared_now(&self) -> Option<f64> {
        self.runs.shared_at().or(self.sync.map(|s| s.now))
    }

    pub fn tick(&mut self, show: &Show, dt: f64) {
        // What the engine does to itself while it ticks is never an input to
        // be caught by a show network's gate (`engine/net.rs`).
        self.enter();
        // The masters glide on by the time that passed, paused or not
        // (`engine/masters.rs`), before the voices are given their gains.
        self.masters.tick(dt);
        // The mixer knows the show's buses before this tick gets anything ready.
        self.sync_mixing(show);
        // Slices put right as a show network's primary's that couldn't start
        // their decoders again then (`engine::slices`).
        self.owed_restarts(show);
        self.tick_inner(show, dt);
        self.mark_played();
        // Where the screens are, from the cues' times this tick.
        self.screens_tick(show, dt);
        // The cues placed in the room, panned by where they are now.
        self.places_tick(show, dt);
        // The buses and speaker processing the mixer plays through, and the
        // buses' levels now.
        self.buses_tick(show, dt);
        self.leave();
    }

    fn tick_inner(&mut self, show: &Show, dt: f64) {
        self.crumbs.next_cycle();
        self.slowest_cue = None;
        self.probe.poll();
        self.waveforms.poll();
        // In a show network: the cards of files on their way, and files that
        // have arrived taken up.
        self.transfer_cards = !show.no_transfer_cards;
        self.tend_cards(show);
        self.timecode.tick(dt);
        self.incoming.tick(dt);
        for problem in self.outbox.errors() {
            self.problem(problem);
        }
        self.crumbs.lap("files read and messages sent");
        // A layer changed in the inspector moves a cue that is already on screen.
        for a in &mut self.active {
            if matches!(a.kind, ActiveKind::Video(_) | ActiveKind::Image(_))
                && let Some(layer) = show
                    .cue(a.cue_id)
                    .and_then(|c| c.kind.media())
                    .map(|m| m.layer)
            {
                match &mut a.kind {
                    ActiveKind::Video(v) => v.layer = layer,
                    ActiveKind::Image(i) => i.layer = layer,
                    _ => {}
                }
            }
        }

        // The timelines' clocks, and what they reach, in order.
        let before = self.runs.clocks();
        self.timeline_tick(show, dt);
        self.crumbs
            .lap("the timelines' clocks and the clips they reach");
        if !self.paused {
            // (the cue, a dip's reveal, how to start it, how long ago it was due,
            // where its run's clock was then)
            type Due = (CueId, Option<(u64, f64)>, StartAt, f64, Option<f64>);
            let mut due: Vec<Due> = Vec::new();
            let mut gave_up: Vec<CueId> = Vec::new();
            let probe = &self.probe;
            let shared_now = self.sync.map(|s| s.now);
            self.pending.retain_mut(|p| {
                // A timeline's own: its run starts it (`timeline_tick`).
                if p.run.is_some() {
                    return true;
                }
                if let Some(r) = &p.reading {
                    // Waiting for the file to be read, not for time to pass.
                    return match probe.peek(&r.file) {
                        Some(ProbeState::Pending) if r.since.elapsed() < PROBE_LIMIT => true,
                        Some(ProbeState::Pending) => {
                            gave_up.push(p.cue_id);
                            false
                        }
                        // Answered (or forgotten meanwhile: it asks again).
                        _ => {
                            let late = shared_now.zip(r.shared).map_or(0.0, |(n, s)| n - s);
                            due.push((p.cue_id, r.reveal, p.start.clone(), late.max(0.0), r.clock));
                            false
                        }
                    };
                }
                p.remaining -= dt;
                if p.remaining <= 0.0 {
                    due.push((p.cue_id, None, p.start.clone(), -p.remaining, None));
                    false
                } else {
                    true
                }
            });
            for id in gave_up {
                let name = show
                    .cue(id)
                    .map(|c| format!("{} ({})", c.number, c.name))
                    .unwrap_or_default();
                self.problem(format!("Cue {name}: reading its file took too long"));
            }
            for (id, reveal, at, late, clock) in due {
                let before = self.active.len();
                // (A control cue's action, a devamp, at the shared time it was due.)
                let was_late = self.net.late;
                if self.sync.is_some() {
                    self.net.late = late;
                }
                self.start_with(show, id, reveal, at);
                self.net.late = was_late;
                // Ticking by a shared clock: what this started began when it was
                // due (part way through the tick, or when it was fired and its
                // file had still to be read); a timeline's clip, where its clock
                // was then.
                if let Some(now) = self.sync.map(|s| s.now) {
                    for a in self.active.iter_mut().skip(before) {
                        if let (Some(_), Some(zero), Some(clock)) = (a.run, a.clip_zero, clock) {
                            a.clock_offset = a.elapsed - (clock - zero).max(0.0);
                        } else if a.anchor.is_none() && a.run.is_none() {
                            a.anchor = Some(now - late - a.elapsed);
                        }
                    }
                }
            }
        }

        let paused = self.paused;
        let sizes = self.output_sizes.clone();
        // (Where text cues' font files are: `font_now`.)
        let finder = self.media_finder.clone().or_else(crate::net::media::finder);
        let running: std::collections::HashSet<CueId> = self
            .pending
            .iter()
            .map(|p| p.cue_id)
            .chain(self.active.iter().map(|a| a.cue_id))
            .collect();
        let done_groups = if paused {
            Vec::new()
        } else {
            self.advance_groups(show)
        };
        // The crossfades into the next child of the shuffled playlists playing
        // (their next is this pass's, not the list's).
        let shuffled_next = self.shuffled_crossfades(show);
        let mut follow = Vec::new();
        // The cues that came to their end this tick and their whole time.
        let mut credits: Vec<(CueId, f64)> = Vec::new();
        // Ticking by a shared clock: the cues that came to their end, and the
        // shared time they got there.
        let mut ended: Vec<(CueId, f64)> = Vec::new();
        let mut messages = Vec::new();
        let mut entries = Vec::new();
        let mut midpoints = Vec::new();
        let clocks = self.runs.clocks();
        let moving = self.runs.running();
        // How far each run's clock moved: the ramps they started move as far,
        // so they wait while it stands (ruling L2).
        let steps = self.runs.steps(&before, dt);
        // (The buses' ramps a seek left go with these too: `buses_tick`.)
        self.buses.steps = steps.clone();
        let on_clock_of = |run: Option<u64>| run.and_then(|r| clocks.get(&r).map(|p| (r, *p)));
        // Pictures of a timeline that the next clip on their track abuts: they
        // stay up until it comes in, so the join never shows nothing.
        let joining = self.timeline_joins(show);
        // Runs whose new clips wait unseen while the ones they replace stay up
        // (a seek): those come in only once they are all cued.
        let unseen = self.runs.hiding();
        // Clips gone round to their in point (`RunOut::Loop`, detached at run time).
        let mut restarts: Vec<u64> = Vec::new();
        // Ticking by a shared clock: its time, and the runs whose clocks follow it.
        let shared = self.sync.map(|s| s.now);
        let anchored = self.runs.anchored();
        // The runs following timecode: their clips keep to their clocks.
        let locked = self.runs.locked();
        self.crumbs.lap("starting the cues that are due");
        // The cue that took longest, and (just after) the one dropped, if any:
        // a cue that ends is dropped by `retain_mut` after its turn.
        let slowest: std::cell::Cell<Option<(CueId, Duration)>> = std::cell::Cell::new(None);
        let mut turn: Option<(CueId, Instant)> = None;
        // Jumps that landed this tick (`jolts`).
        let seeks_done = std::cell::Cell::new(0u64);
        // How the clips' frames kept up (`keeping`).
        let mut keeping = crate::media::video::Keeping::default();
        let note = |turn: &mut Option<(CueId, Instant)>| {
            if let Some((id, at)) = turn.take() {
                let took = at.elapsed();
                if slowest.get().is_none_or(|(_, d)| took > d) {
                    slowest.set(Some((id, took)));
                }
            }
        };
        // Values set from outside (OSC, MIDI faders) glide on (`engine/outside.rs`).
        if !self.outside.is_empty() {
            let live: Vec<u64> = self.active.iter().map(|a| a.instance).collect();
            self.outside.step(if paused { 0.0 } else { dt }, &live);
        }
        let outside = &self.outside;
        // What the sound masters multiply each cue's sound by (none while
        // they are all at normal).
        let sound_masters = self.sound_masters();
        let mix_now = Instant::now();
        let mut mask_said: Vec<String> = Vec::new();
        self.active.retain_mut(|a| {
            // The last cue's turn ends here, with its drop if it was dropped.
            note(&mut turn);
            turn = Some((a.cue_id, Instant::now()));
            let joins = joining.contains(&a.instance);
            let (show_paused, voice_paused) = (paused, a.voice_paused(paused));
            // A cue held by a control cue stands still while the rest go on.
            let paused = paused || a.hold;
            // A timeline's clip: its time by its run's clock, for its keyframes. One
            // whose run has been replaced (its group fired again) goes on from there.
            if let Some(zero) = a.clip_zero {
                match a.run.and_then(|r| clocks.get(&r)) {
                    Some(pos) => a.clock_time = (pos - zero).max(0.0),
                    None if a.started && !paused => a.clock_time += dt,
                    None => {}
                }
            }
            let cue = show.cue(a.cue_id);
            let media = cue.and_then(|c| c.kind.media()).filter(|_| !a.is_matte());
            // A voice's gain now: its cue's level times the sound masters on
            // its output, worked out from the voice that is there when it is
            // set (a seek or take-up can make one during this tick), and set
            // before any voice is let go (`set_paused(false)`), so its first
            // buffer is at it.
            let own_output = media.and_then(|m| m.audio_output);
            let gain_of = |a: &ActiveCue, vo: &crate::media::audio::Voice| {
                if a.live_frozen {
                    0.0
                } else {
                    db_to_gain(a.volume.value) * a.wipe_gain * sound_masters.of(vo, own_output)
                }
            };
            // A timeline's clip whose end its clock keeps: how long the clock has
            // to go to it. Content that runs out sooner holds (`RunOut::Hold`, or
            // `Loop` for one not played as a loop) rather than ends; a still's or
            // a camera's own time doesn't end it at all.
            let on_clock = match (a.clocked, a.ends_at, a.run.and_then(|r| clocks.get(&r))) {
                (true, Some(end), Some(pos)) => Some(end - pos),
                _ => None,
            };
            let keep = on_clock.is_some_and(|l| l > timeline::SAME_TIME)
                && media.is_some_and(|m| m.run_out != RunOut::End);
            let clock_ends = a.clocked && cue.is_some_and(|c| holds(&c.kind));
            // Its content ran out ahead of its clock, which keeps it: set to loop
            // but not played as one (it left the clock at run time), it goes round
            // again from its in point (got ready as its end neared).
            let goes_round = keep
                && a.detached
                && a.pass_len.is_none()
                && a.seeking.is_none()
                && !a.stopping
                && media.is_some_and(|m| m.run_out == RunOut::Loop)
                && cue.is_some_and(|c| matches!(c.kind, CueKind::Video(_) | CueKind::Audio(_)));
            // A fade of its timeline's waits while the clock stands: content that
            // runs out meanwhile stays (on its last frame, or silent) for it.
            let levels_wait = a.levels_wait(&steps);
            // A timeline's fade cue keeps its clock's time.
            let fade_dt = match (&a.kind, a.run.and_then(|r| steps.get(&r))) {
                (ActiveKind::Fade, Some(c)) => match a.fade_from {
                    Some(from) => (c.pos - from - a.elapsed).max(0.0).min(c.moved),
                    None => c.moved,
                },
                _ => dt,
            };
            let mut completed = false;
            let (audio_lead, video_lag) = (a.audio_lead, a.video_lag);
            if a.started {
                a.age += dt;
            }
            let was_seeking = a.seeking.is_some();
            let seek_note = apply_seek(a, paused, &|vo| sound_masters.of(vo, own_output));
            if was_seeking && a.seeking.is_none() {
                seeks_done.set(seeks_done.get() + 1);
            }
            if let Some(note) = seek_note {
                messages.push(format!(
                    "Cue {}: {note}",
                    cue.map(|c| c.number.as_str()).unwrap_or("?")
                ));
            }
            // Ticking by a shared clock: its time is the clock's (`tick_shared`).
            let pinned = a.pinned(shared, paused, dt, &anchored, &locked);
            // ...and a file that ran out here a little before the clock takes
            // it to its length is over there, the same on every computer.
            let short_of_clock = short_of_clock(pinned, shared, a.duration);
            // A take-up that keeps its time under way (`apply_seek`): the old
            // decoders running out first don't end the cue; the new come in.
            let taking_up = a.seeking.as_ref().is_some_and(|s| s.keep_time);

            match &mut a.kind {
                ActiveKind::Video(v) => {
                    if !a.started {
                        let video_ready = v.player.ready();
                        let audio_ready = v.voice.as_ref().is_none_or(|vo| vo.ready());
                        let start = video_start(
                            video_ready,
                            v.voice.is_some(),
                            audio_ready,
                            v.spawned_at.elapsed(),
                        );
                        if start != VideoStart::Wait {
                            a.started = true;
                            if start == VideoStart::GoSilent {
                                v.voice = None;
                                messages.push(format!(
                                    "Cue {}: its sound wasn't ready in time, so it plays without it",
                                    cue.map(|c| c.number.as_str()).unwrap_or("?")
                                ));
                            }
                            let level = if a.live_frozen {
                                0.0
                            } else {
                                db_to_gain(a.volume.value)
                            };
                            if let Some(vo) = &v.voice {
                                vo.set_lead(audio_lead);
                                vo.set_gain(level * sound_masters.of(vo, own_output));
                                vo.set_paused(voice_paused);
                            }
                            // A live source's sound plays from now (`live`).
                            if let Some(vo) = v.player.sound() {
                                vo.set_gain(level * sound_masters.of(vo, own_output));
                                vo.set_paused(voice_paused);
                            }
                        } else if v.player.finished() {
                            let err = v.player.error().unwrap_or_else(|| "no frames".into());
                            messages.push(format!(
                                "Cue {}: video failed: {err}",
                                cue.map(|c| c.number.as_str()).unwrap_or("?")
                            ));
                            return false;
                        }
                    }
                    if a.started {
                        match &v.voice {
                            _ if pinned.is_some() => a.elapsed = pinned.unwrap_or(a.elapsed),
                            Some(vo) if !vo.finished() => {
                                a.elapsed = a.elapsed.max(a.seek_base + vo.clock());
                            }
                            _ if !paused => a.elapsed += dt,
                            _ => {}
                        }
                        // The picture follows the sound's clock, lead and all,
                        // less its own delay; with no sound, its own time. (By a
                        // shared clock, that clock's: the sound's device keeps
                        // its own time.)
                        let on_the_clock = match &v.voice {
                            _ if pinned.is_some() => None,
                            Some(vo) if !vo.finished() => Some(vo.clock_with_lead()),
                            _ => None,
                        };
                        // (By a shared clock, the cue's time is the picture's: its
                        // sound plays its lead as silence from the same moment,
                        // so the lead is not added, on a computer that plays the
                        // sound or one that doesn't.)
                        let t = on_the_clock.unwrap_or_else(|| {
                            let lead = if v.voice.is_some() && pinned.is_none() {
                                audio_lead
                            } else {
                                0.0
                            };
                            a.elapsed - a.seek_base + lead
                        });
                        v.picture_at = (t - video_lag).max(0.0);
                        keeping.add(v.player.update(v.picture_at));
                        // Its sound keeps to the clock as far as a sound can.
                        a.sound_zero = match (&v.voice, pinned, shared) {
                            (Some(vo), Some(_), now) if !vo.finished() => {
                                if let Some(behind) = vo.keep_to(a.elapsed - a.seek_base) {
                                    sound_caught_up(cue, behind);
                                }
                                now.map(|now| now - a.seek_base - vo.reached())
                            }
                            _ => None,
                        };
                        let audio_done = v.voice.as_ref().is_none_or(|vo| vo.finished());
                        // A camera never ends by itself; "run for" ends it.
                        if v.player.is_live() && a.duration.is_some_and(|d| a.elapsed >= d) {
                            completed = !clock_ends;
                        } else if v.player.finished()
                            && audio_done
                            && !a.held
                            && !taking_up
                            && !(short_of_clock && !goes_round && !levels_wait)
                        {
                            if v.player.is_live() {
                                let err = v.player.error().unwrap_or_else(|| "it stopped".into());
                                messages.push(format!(
                                    "Cue {}: camera lost: {err}",
                                    cue.map(|c| c.number.as_str()).unwrap_or("?")
                                ));
                            }
                            if goes_round && !levels_wait {
                                // On its last frame until the next pass is there.
                                a.held = true;
                                restarts.push(a.instance);
                            } else if levels_wait
                                || ((keep || joins || media.is_some_and(|m| m.hold_last_frame))
                                    && !a.stopping)
                            {
                                a.joined = joins
                                    && !levels_wait
                                    && !keep
                                    && !media.is_some_and(|m| m.hold_last_frame);
                                a.held = true;
                                let end = ended_at(a, shared, on_clock);
                                completed_follow(a, cue, end, &mut follow, &mut credits);
                            } else {
                                completed = true;
                            }
                        }
                    }
                }
                ActiveKind::Image(img) => {
                    if let Some(rx) = &img.loader {
                        let result = match rx.try_recv() {
                            Ok(r) => Some(r),
                            Err(crossbeam_channel::TryRecvError::Empty) => None,
                            // The thread drawing or reading it died (a panic).
                            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                                Some(Err("its picture couldn't be made".to_string()))
                            }
                        };
                        if let Some(result) = result {
                            img.loader = None;
                            match result {
                                Ok(i) => {
                                    img.image = Some(Arc::new(i));
                                    img.version += 1;
                                }
                                Err(e) => {
                                    messages.push(format!("Image cue failed: {e}"));
                                    return false;
                                }
                            }
                        }
                    }
                    // A shader cue's file, once read: it is up from then.
                    if let Some(sh) = &mut img.shader
                        && let Err(e) = sh.poll()
                    {
                        messages.push(format!(
                            "Cue {}: its shader can't be played: {e}",
                            cue.map(|c| c.number.as_str()).unwrap_or("?")
                        ));
                        return false;
                    }
                    a.started = img.image.is_some()
                        || img.shader.as_ref().is_some_and(|s| s.source.is_some());
                    if let (true, Some(t)) = (a.started, pinned) {
                        a.elapsed = t;
                    } else if a.started && !paused {
                        a.elapsed += dt;
                    }
                    // Its uniforms: the cue's time at its speed, its display's
                    // size, its parameters (a fade's where one has taken over).
                    if a.started
                        && let (Some(sh), Some(CueKind::Shader(s))) =
                            (&mut img.shader, cue.map(|c| &c.kind))
                    {
                        if !paused {
                            sh.step(dt, &steps);
                        }
                        let m = &s.media;
                        let t = a.elapsed - a.lead;
                        let (time, speed) = match &a.speed {
                            Some(map) => (map.media_at(t), f64::from(m.rate.at(t))),
                            None => (t * m.speed(), m.speed()),
                        };
                        let size = m
                            .output
                            .and_then(|o| sizes.get(&o).copied())
                            .unwrap_or(DEFAULT_OUTPUT_SIZE);
                        sh.set(time, speed, size, &s.params);
                        if !sh.told
                            && let Some(src) = &sh.source
                            && let Some(Err(e)) = crate::shader::status(src.id)
                        {
                            sh.told = true;
                            messages.push(format!(
                                "Cue {}: its shader can't be drawn: {e}",
                                cue.map(|c| c.number.as_str()).unwrap_or("?")
                            ));
                        }
                    }
                    // A shape or typed text whose settings were changed is drawn again.
                    if img.loader.is_none()
                        && let (Some(rd), Some(c), Some(m)) = (&mut img.redraw, cue, media)
                    {
                        // A text's words as the variant choice it started with.
                        let played = c.played(a.choice);
                        let c: &Cue = &played;
                        match take_drawn(&mut rd.pending) {
                            Drawn::Picture(i) => {
                                img.image = Some(Arc::new(i));
                                img.version += 1;
                                rd.retried = false;
                            }
                            Drawn::Failed(e) => {
                                messages.push(format!(
                                    "Cue {}: its picture couldn't be drawn: {e}",
                                    c.number
                                ));
                                // Tried again next time, once.
                                if !std::mem::replace(&mut rd.retried, true) {
                                    rd.key.clear();
                                }
                            }
                            Drawn::Not => {}
                        }
                        if rd.pending.is_none() {
                            let size = m
                                .output
                                .and_then(|o| sizes.get(&o).copied())
                                .unwrap_or(DEFAULT_OUTPUT_SIZE);
                            let font = match &c.kind {
                                CueKind::Text(t) => font_now(t, finder.as_ref(), &mut rd.font),
                                _ => None,
                            };
                            if let Some(key) = drawing_key(&c.kind, size, font.as_deref())
                                && key != rd.key
                            {
                                rd.key = key;
                                rd.pending = draw_cue_on_thread(&c.kind, size, font);
                            }
                        }
                    }
                    if let (Some(live), Some(CueKind::Text(t))) =
                        (&mut img.live, cue.map(|c| &c.kind))
                    {
                        match take_drawn(&mut live.pending) {
                            Drawn::Picture(i) => {
                                img.image = Some(Arc::new(i));
                                img.version += 1;
                                live.retried = false;
                            }
                            Drawn::Failed(e) => {
                                messages.push(format!(
                                    "Cue {}: its picture couldn't be drawn: {e}",
                                    cue.map(|c| c.number.as_str()).unwrap_or("?")
                                ));
                                if !std::mem::replace(&mut live.retried, true) {
                                    live.drawn.clear();
                                }
                            }
                            Drawn::Not => {}
                        }
                        if live.pending.is_none()
                            && let Some(now) = crate::live_text::resolve(
                                t,
                                // A timer counts from where its content began.
                                a.elapsed - a.lead,
                                crate::live_text::now_hms(),
                            )
                        {
                            let font = font_now(t, finder.as_ref(), &mut live.font);
                            let key = live_key(&now, font.as_deref());
                            if key != live.drawn {
                                live.drawn = key;
                                live.pending = Some(draw_text_on_thread(now, live.size, font));
                            }
                        }
                    }
                    // A clocked one whose time ran on through a free-run pause
                    // (`detached`) and is set to end has faded out by now
                    // (`clock_end`): it ends, rather than waiting, unseen, for the clock.
                    // (One a later clip crosses is taken out by that crossfade.)
                    let ran_out = a.detached
                        && media.is_some_and(|m| m.run_out == RunOut::End)
                        && !a.crossed_by.is_some_and(|b| running.contains(&b));
                    if a.duration.is_some_and(|d| a.elapsed >= d) && (!clock_ends || ran_out) {
                        // (One the next clip crossfades over stays for that.)
                        if (joins && !a.stopping) || (a.joined && a.stopping) {
                            a.joined = true;
                        } else {
                            completed = true;
                        }
                    }
                }
                ActiveKind::Audio(vo) => {
                    if !a.started && vo.finished() {
                        let err = vo.error().unwrap_or_else(|| "no audio decoded".into());
                        messages.push(format!(
                            "Cue {}: audio failed: {err}",
                            cue.map(|c| c.number.as_str()).unwrap_or("?")
                        ));
                        return false;
                    }
                    if !a.started && vo.ready() {
                        a.started = true;
                        vo.set_lead(audio_lead);
                        let level = if a.live_frozen {
                            0.0
                        } else {
                            db_to_gain(a.volume.value)
                        };
                        vo.set_gain(level * sound_masters.of(vo, own_output));
                        vo.set_paused(voice_paused);
                    }
                    if a.started {
                        // By a shared clock, its time is the clock's, and the sound
                        // is kept to it; alone, its time is its device's.
                        match (pinned, shared) {
                            (Some(t), Some(now)) => {
                                a.elapsed = t;
                                if !vo.finished()
                                    && let Some(behind) = vo.keep_to(t - a.seek_base)
                                {
                                    sound_caught_up(cue, behind);
                                }
                                a.sound_zero = Some(now - a.seek_base - vo.reached());
                            }
                            // A clip of a timeline following timecode: its
                            // time is its clock's, the sound kept to it.
                            (Some(t), None) => {
                                a.elapsed = t;
                                if !vo.finished()
                                    && let Some(behind) = vo.keep_to(t - a.seek_base)
                                {
                                    sound_caught_up(cue, behind);
                                }
                            }
                            _ if a.anchor.is_some() => a.sound_zero = None,
                            _ => a.elapsed = a.seek_base + vo.clock(),
                        }
                        // Once the released loop has gone on, its end is known.
                        if vo.released()
                            && let Some(at) = vo.tail_begins()
                        {
                            a.duration = Some(a.seek_base + at + vo.tail_len());
                        }
                        if vo.finished()
                            && !taking_up
                            && !(short_of_clock && !goes_round && !levels_wait)
                        {
                            // Out of sound before its timeline moves on: silence
                            // (or round again).
                            if goes_round && !levels_wait && !a.held {
                                a.held = true;
                                restarts.push(a.instance);
                            } else if keep || levels_wait {
                                a.held = true;
                            } else {
                                completed = true;
                            }
                        }
                    }
                }
                ActiveKind::Matte(mt) => {
                    if !paused {
                        a.elapsed += dt;
                    }
                    if !mt.fired && !a.stopping && !a.opacity.ramping() {
                        mt.fired = true;
                        mt.fired_at = a.elapsed;
                        midpoints.push((a.cue_id, a.instance, mt.half, mt.start.clone()));
                    }
                    if mt.fired && !a.stopping && a.elapsed - mt.fired_at > REVEAL_TIMEOUT {
                        a.opacity.ramp_to(0.0, mt.half, mt.curve);
                        a.opacity.follow(on_clock_of(mt.start.run));
                        a.stopping = true;
                    }
                }
                ActiveKind::Fade | ActiveKind::Wait | ActiveKind::Timecode(_) => {
                    if let ActiveKind::Timecode(out) = &mut a.kind {
                        out.set_paused(paused);
                        // Its LTC's device gone (an interface unplugged):
                        // said once, in words, and let go (an audio cue on a
                        // lost device ends; the cue goes on for its MTC and
                        // its time). A device that comes back doesn't bring
                        // it back, as it doesn't an audio cue.
                        if let Some(why) = out.ltc.as_ref().and_then(|v| v.device_lost()) {
                            out.ltc = None;
                            messages.push(format!(
                                "Cue {}: its LTC stopped: the audio device was lost ({why})",
                                cue.map(|c| c.number.as_str()).unwrap_or("?")
                            ));
                        }
                    }
                    if let ActiveKind::Timecode(TimecodeOut {
                        mtc: Some(clock), ..
                    }) = &a.kind
                        && let Some(e) = clock.take_error()
                    {
                        messages.push(format!(
                            "Cue {}: {e}",
                            cue.map(|c| c.number.as_str()).unwrap_or("?")
                        ));
                    }
                    if let Some(t) = pinned {
                        a.elapsed = t;
                    } else if !paused {
                        a.elapsed += fade_dt;
                    }
                    if a.duration.is_some_and(|d| a.elapsed >= d) {
                        completed = true;
                    }
                }
                ActiveKind::Group(_) => {
                    if let Some(t) = pinned {
                        a.elapsed = t;
                    } else if !paused {
                        a.elapsed += dt;
                    }
                    completed = done_groups.iter().any(|d| d.0 == a.instance);
                }
            }
            // Ticking by a shared clock, a sound or a film the clock has taken
            // to its length has ended there, the same on every computer: its
            // device may play its last buffers out a few frames later. So has
            // a timeline's clip on its clock (one whose end the clock keeps
            // ends by `ends_at`), or its group would end when each computer's
            // card had played it out.
            if !completed
                && pinned.is_some()
                && shared.is_some()
                && a.started
                && !a.stopping
                && !a.held
                && !a.over_by_clock
                && !a.clocked
                && !levels_wait
                && matches!(a.kind, ActiveKind::Audio(_) | ActiveKind::Video(_))
                && a.duration.is_some_and(|d| a.elapsed >= d)
            {
                a.over_by_clock = true;
                let end = ended_at(a, shared, on_clock);
                if let Some(end) = end {
                    ended.push((a.cue_id, end));
                }
                completed_follow(a, cue, end, &mut follow, &mut credits);
            }

            if a.started && !paused {
                a.opacity.step(dt, &steps);
                a.volume.step(dt, &steps);
                if let Some(w) = &mut a.wipe {
                    w.progress.step(dt, &steps);
                    if !w.progress.ramping() {
                        a.wipe = None;
                    }
                }
                if let Some(lt) = &mut a.live_transform {
                    lt.step(dt, &steps);
                }
            }
            // Leaving one of its displays alone: that goes on while a control
            // cue holds it (the other displays keep it, held).
            if a.started && !show_paused {
                a.step_screens(dt, &steps);
            }
            if a.started
                && !a.run.is_some_and(|r| unseen.contains(&r))
                && let Some(e) = a.entry.take()
            {
                entries.push((a.instance, e));
            }

            if let Some(m) = media {
                // Live level edits apply until a fade cue takes over.
                // So does position, scale, rotation and crop, so a cue can be
                // lined up while it plays.
                // (A timeline's clip: at its time by its run's clock.)
                let kt = a.key_time();
                let geometry = match &a.live_transform {
                    Some(lt) => lt.apply(&m.transform),
                    None => m.motion.transform_at(&m.transform, kt),
                };
                let geometry = outside.geometry(a.instance, geometry);
                // Its blend mode and masks, and its mask file read here.
                if matches!(a.kind, ActiveKind::Video(_) | ActiveKind::Image(_)) {
                    for why in a.mix.follow(m, finder.as_ref(), mix_now) {
                        let (n, name) = cue.map_or_else(Default::default, |c| {
                            (c.number.clone(), c.name.clone())
                        });
                        mask_said.push(format!("Cue {n} ({name}): {why}"));
                    }
                }
                match &mut a.kind {
                    ActiveKind::Video(v) => {
                        v.output = m.output;
                        displays::sync(&mut a.screens, &m.displays(show));
                        v.fit = m.fit;
                        // A camera runs for the time set, which can be changed while it is up.
                        if v.player.is_live() && !a.stopping {
                            a.duration = m.end.filter(|d| *d > 0.0).map(|d| d + a.extra_hold);
                        }
                        v.transform = geometry;
                        v.color = m.color;
                        v.fx = VideoFx::at(&m.effects, kt);
                        if let Some(voice) = v.voice.as_ref().or_else(|| v.player.sound()) {
                            voice.set_effects(&m.effects, kt);
                        }
                    }
                    ActiveKind::Image(i) => {
                        i.output = m.output;
                        displays::sync(&mut a.screens, &m.displays(show));
                        // Text and shapes are drawn at the display's size, never fitted.
                        if matches!(cue.map(|c| &c.kind), Some(CueKind::Image(_) | CueKind::Shader(_))) {
                            i.fit = m.fit;
                        }
                        // The time a picture is held, changed while it is up.
                        // (A card keeps the length of what it stands for.)
                        if !a.stopping && a.card.is_none() {
                            a.duration = m.end.filter(|d| *d > 0.0).map(|d| d + a.extra_hold);
                        }
                        i.transform = geometry;
                        i.color = m.color;
                        i.fx = VideoFx::at(&m.effects, kt);
                    }
                    ActiveKind::Audio(voice) => voice.set_effects(&m.effects, kt),
                    _ => {}
                }
                if a.relevel {
                    a.relevel = false;
                    if !a.faded && !a.stopping {
                        a.opacity = Param::new(m.opacity);
                        a.volume = Param::level(m.volume_db);
                    }
                }
                if !a.faded && !a.stopping && !a.auto_faded {
                    if !a.opacity.ramping() {
                        a.opacity.value = outside
                            .opacity(a.instance)
                            .unwrap_or_else(|| m.motion.opacity_at(m.opacity, kt));
                    }
                    if !a.volume.ramping() {
                        a.volume.value = outside.level(a.instance).unwrap_or(m.volume_db);
                    }
                }
                // Automatic fade-out before the media ends (a clip whose end its
                // timeline's clock keeps fades by the clock instead, below).
                // Crossed by a later clip of its timeline: the crossfade takes it out.
                let crossed = a.crossed_by.is_some_and(|b| running.contains(&b));
                if let Some(d) = a.duration
                    && !a.clocked
                    && !crossed
                    && m.fade_out > 0.0
                    && !cue
                        .and_then(|c| {
                            shuffled_next
                                .get(&c.id)
                                .copied()
                                .or_else(|| crossfade_into_next(show, c))
                        })
                        .is_some_and(|(next, t)| {
                            // The next picture's crossfade fades this one: not before it
                            // has begun, and not for good if it is very late.
                            let left = d - a.elapsed;
                            (left > t || running.contains(&next)) && left > 0.2
                        })
                    && !a.auto_faded
                    && !a.stopping
                    && a.started
                {
                    let remaining = d - a.elapsed;
                    if remaining <= m.fade_out {
                        a.auto_faded = true;
                        a.opacity.ramp_to(0.0, remaining.max(0.0), m.curve);
                        a.volume.ramp_to(MIN_DB, remaining.max(0.0), m.curve);
                        // Begun as its timeline runs: it waits if the clock stops.
                        let run = on_clock_of(a.run.filter(|r| moving.contains(r)));
                        a.opacity.follow(run);
                        a.volume.follow(run);
                    }
                }
                if a.clocked && a.started && !a.stopping {
                    // (A clip held on its own still ends when its clock gets there.)
                    let moving = !show_paused && a.run.is_some_and(|r| moving.contains(&r));
                    let clock = on_clock_of(a.run).filter(|_| moving);
                    if timeline::clock_end(a, m, on_clock, clock, !crossed) {
                        if joins {
                            a.joined = true;
                        } else {
                            completed = true;
                        }
                    }
                }
            }

            // A frozen live sound is muted, its input let go meanwhile.
            let gain = a.voice().map(|vo| gain_of(a, vo));
            let device_lost = a.voice().and_then(|vo| {
                vo.set_gain(gain.unwrap_or(0.0));
                vo.device_lost()
            });
            if let Some(why) = device_lost
                && !a.lost_logged
            {
                a.lost_logged = true;
                messages.push(format!(
                    "Cue {}: the audio device was lost ({why})",
                    cue.map(|c| c.number.as_str()).unwrap_or("?")
                ));
            }

            // A loop that has been given an end (a devamp) is over when it gets there: its
            // decoders would go round for ever.
            // (Along slices only once its last slice was devamped with nothing
            // after it: otherwise its readers end by themselves, and holding
            // the last frame or a timeline's keep decide, as for a file.)
            if (a.pass_len.is_some()
                || a.course.as_ref().is_some_and(|c| c.course.ends_by_devamp()))
                && a.started
                && a.duration.is_some_and(|d| a.elapsed >= d)
            {
                completed = true;
            }
            // Ended under a wipe, and said so: it holds till the wipe is over
            // (an automatic fade-out's end or a stop's doesn't drop it).
            let under_wipe = a.under_wipe();
            if a.wipe_ended && under_wipe {
                return true;
            }
            // Its wipes over (here or on another display): it ended then, and
            // was said to (never held on, frozen, where nothing wipes it).
            if a.wipe_ended {
                return false;
            }
            // (One a wipe takes off goes when the wipe does: `tend_wiped`.)
            if a.stopping && !a.opacity.ramping() && !a.volume.ramping() && !under_wipe {
                return false;
            }
            // Held for the clip that abuts it, which isn't coming after all.
            if a.joined && !joins && !a.stopping {
                completed = true;
            }
            // Replaced on the last of its displays.
            if a.gone_everywhere() {
                return false;
            }
            if a.auto_faded && a.held && !a.opacity.ramping() {
                return false;
            }
            if completed {
                // Where it ended by the shared clock: a group, where its last
                // child did.
                let end = match &a.kind {
                    ActiveKind::Group(_) => done_groups
                        .iter()
                        .find(|d| d.0 == a.instance)
                        .and_then(|d| d.1)
                        .or(shared),
                    _ => ended_at(a, shared, on_clock),
                };
                // (One the clock took past its length ended then.)
                if let Some(end) = end.filter(|_| !a.over_by_clock) {
                    ended.push((a.cue_id, end));
                }
                completed_follow(a, cue, end, &mut follow, &mut credits);
                // Under a wipe, a film holds its last frame (and anything
                // else what it shows) till the wipe is over: never black
                // where the wipe hasn't reached.
                if under_wipe {
                    a.wipe_ended = true;
                    a.held = true;
                    return true;
                }
                return false;
            }
            true
        });
        note(&mut turn);
        for (child, t) in credits {
            self.credit_loop(child, t);
        }
        self.seeks += seeks_done.get();
        self.keeping.add(keeping);
        self.slowest_cue = slowest.get();
        self.crumbs
            .lap("playing the cues (and dropping those that ended)");
        for m in messages.into_iter().chain(mask_said) {
            self.problem(m);
        }
        self.tend_mask_cards();
        self.tend_wiped();
        for (instance, e) in entries {
            self.apply_entry(instance, e);
        }
        for instance in restarts {
            self.timeline_go_round(show, instance);
        }
        for (id, matte, half, at) in midpoints {
            self.start_with(show, id, Some((matte, half)), at);
        }
        if let Some(now) = shared {
            self.net_ended.retain(|_, t| now - *t <= ENDED_KEPT);
        }
        let any_ended = !ended.is_empty();
        self.net_ended.extend(ended);
        // Ticking by a shared clock, a group whose last child ended this tick
        // ends now, and a playlist's next child starts now: a tick later, at
        // 60 Hz, what follows was often further back than it may be placed
        // (`chain_backdate`), and started at a tick of its own on each
        // computer.
        if shared.is_some() && any_ended && !paused {
            for (instance, end) in self.advance_groups(show) {
                let Some(i) = self.active.iter().position(|a| a.instance == instance) else {
                    continue;
                };
                let mut a = self.active.remove(i);
                let end = end.or(shared);
                if let Some(end) = end {
                    self.net_ended.insert(a.cue_id, end);
                }
                let cue = show.cue(a.cue_id);
                completed_follow(&mut a, cue, end, &mut follow, &mut Vec::new());
            }
        }
        // What follows a cue starts where it ended by the shared clock, the
        // same on every computer whatever frame each noticed the end in.
        for (id, end) in follow {
            let mark = self.net_mark();
            // (What it starts acts at the shared time it was due: a devamp.)
            let was_late = self.net.late;
            if let (Some(end), Some(now)) = (end, self.sync.map(|s| s.now)) {
                self.net.late = due_late(now - end);
            }
            self.fire_next(show, id);
            self.net.late = was_late;
            if let Some(end) = end {
                self.chain_backdate(show, &mark, end);
            }
        }
        self.crumbs.lap("starting what follows");
        // The timelines: their groups' times, and the runs that have ended.
        self.timeline_after_tick(show);
        self.timeline_hold_crosspoints(show);
        self.crumbs.lap("the timelines' groups and ends");

        self.update_preload(show);
        self.crumbs.lap("getting cues ready ahead");
        self.log_cue_changes(show);
        self.crumbs.lap("noting what changed");
    }

    /// Where the last tick's time went, for a stall's warning: its slow parts
    /// and the cue that took longest.
    pub fn tick_breakdown(&mut self, show: &Show) -> String {
        let mut out = self.crumbs.summary();
        if let Some((id, took)) = self.slowest_cue
            && took >= Duration::from_millis(15)
        {
            let name = show.cue(id).map_or_else(
                || format!("cue {id:?}"),
                |c| format!("cue {} ({})", c.number, c.name),
            );
            out.push_str(&format!(
                "; the slowest cue was {name}, {} ms",
                took.as_millis()
            ));
        }
        out
    }

    /// At the Detailed level, say in the log when each cue is started, when
    /// its first picture or sound is there, when it begins to go and when it
    /// is gone: the story of a show, for finding what went wrong in one.
    fn log_cue_changes(&mut self, show: &Show) {
        if !log::log_enabled!(log::Level::Debug) {
            self.logged.clear();
            return;
        }
        for a in &self.active {
            let said = self.logged.entry(a.instance).or_insert_with(|| {
                let label = match show.cue(a.cue_id) {
                    Some(c) => format!("cue {} ({})", c.number, c.name),
                    None => "a cue that is no longer in the show".to_string(),
                };
                log::debug!(
                    "{label} started: {}, instance {}",
                    a.kind.label(),
                    a.instance
                );
                (label, false, false)
            });
            if a.started && !said.1 {
                said.1 = true;
                log::debug!(
                    "{} is playing (ready after {:.0} ms)",
                    said.0,
                    a.age * 1000.0
                );
            }
            if a.stopping && !said.2 {
                said.2 = true;
                log::debug!("{} is on its way out at {:.2} s", said.0, a.elapsed);
            }
        }
        if self.logged.len() != self.active.len() {
            let live: HashSet<u64> = self.active.iter().map(|a| a.instance).collect();
            self.logged.retain(|instance, (label, started, _)| {
                let there = live.contains(instance);
                if !there {
                    log::debug!(
                        "{label} ended{}",
                        if *started {
                            ""
                        } else {
                            " without ever playing"
                        }
                    );
                }
                there
            });
        }
    }

    /// A cue that is waiting out a pre-wait or still playing. A video that is
    /// holding its last frame has finished, and so has a sound the shared
    /// clock has taken past its length (`over_by_clock`).
    fn is_running(&self, id: CueId) -> bool {
        self.pending.iter().any(|p| p.cue_id == id)
            || self
                .active
                .iter()
                .any(|a| a.cue_id == id && !a.held && !a.over_by_clock)
    }

    /// The child after `cue` in the playing group `g` and how long it
    /// crossfades in over it, if it does: in this pass's order for a shuffled
    /// playlist, the list's for one in order (`crossfade_into_next`).
    fn crossfade_next(&self, show: &Show, g: &GroupState, cue: &Cue) -> Option<(CueId, f64)> {
        if !g.shuffled {
            return crossfade_into_next(show, cue);
        }
        let at = g.children.iter().position(|c| *c == cue.id)?;
        let next = show.cue(*g.children.get(at + 1)?)?;
        crossfade_to(show, cue, next).map(|t| (next.id, t))
    }

    /// `crossfade_next` for every child of a shuffled playlist playing.
    fn shuffled_crossfades(&self, show: &Show) -> HashMap<CueId, (CueId, f64)> {
        let mut out = HashMap::new();
        for a in &self.active {
            if let ActiveKind::Group(g) = &a.kind
                && g.shuffled
                && !a.stopping
            {
                for c in g.children.iter().filter_map(|c| show.cue(*c)) {
                    if let Some(x) = self.crossfade_next(show, g, c) {
                        out.insert(c.id, x);
                    }
                }
            }
        }
        out
    }

    /// The groups' random state (tests: what a show network shares).
    #[cfg(test)]
    pub fn draws(&self) -> &draws::Draws {
        &self.draws
    }

    /// The groups' random state, to change (tests).
    #[cfg(test)]
    pub fn draws_mut(&mut self) -> &mut draws::Draws {
        &mut self.draws
    }

    /// Give the groups' random draws this seed (tests).
    #[cfg(test)]
    pub fn set_draw_seed(&mut self, seed: u64) {
        self.draws.seed = seed;
    }

    /// The child a group fired now would start first: a random group's next
    /// pick, a shuffled playlist's next pass's first, the first of the others
    /// (None for "start all together", which starts them all, or an empty
    /// group). Known before it is fired: the draws are the seed's and count's.
    pub fn group_first(&self, show: &Show, group: CueId) -> Option<CueId> {
        let CueKind::Group(g) = &show.cue(group)?.kind else {
            return None;
        };
        let armed = show.armed_children(group);
        let count = self.draws.count(group);
        let at = match g.mode {
            GroupMode::Random => {
                draws::pick(self.draws.seed, group, count, armed.len(), g.no_repeat)?
            }
            GroupMode::Playlist if g.shuffles() => {
                *draws::order(self.draws.seed, group, count, armed.len(), g.loops()).first()?
            }
            GroupMode::Playlist | GroupMode::Enter => 0,
            GroupMode::Timeline | GroupMode::Other(_) => return None,
        };
        armed.get(at).map(|c| c.id)
    }

    /// The child a group plays next: while it plays, its next in this pass
    /// (or a looping one's next pass's first); else what it would start
    /// first (`group_first`). For the cue list's "next" and getting it ready.
    pub fn group_next(&self, show: &Show, group: CueId) -> Option<CueId> {
        let playing = self.active.iter().rev().find_map(|a| match &a.kind {
            ActiveKind::Group(g) if a.cue_id == group && !a.stopping => Some((a, g)),
            _ => None,
        });
        match playing {
            Some((a, g)) if g.mode == GroupMode::Playlist => self.playing_next(show, a, g),
            // A random group playing has played its pick: the next is the next draw's.
            _ => self.group_first(show, group),
        }
    }

    /// The next child of a playlist playing.
    fn playing_next(&self, show: &Show, a: &ActiveCue, g: &GroupState) -> Option<CueId> {
        if let Some(&c) = g.children.get(g.next) {
            return Some(c);
        }
        if !g.looping {
            return None;
        }
        self.group_first(show, a.cue_id)
    }

    /// The children a group fired now would start at once.
    fn starts_with(&self, show: &Show, group: CueId) -> Vec<CueId> {
        let Some(CueKind::Group(g)) = show.cue(group).map(|c| &c.kind) else {
            return Vec::new();
        };
        if g.slides.is_some_and(|s| s.advance == Advance::OnGo) || g.mode != GroupMode::Timeline {
            // (A slide show's first slide, and the next of one on GO; the
            // others' first or pick.)
            let deck = g.slides.is_some_and(|s| s.advance == Advance::OnGo);
            return match g.slides {
                Some(_) => show
                    .armed_children(group)
                    .iter()
                    .take(if deck { 2 } else { 1 })
                    .map(|c| c.id)
                    .collect(),
                None => self.group_first(show, group).into_iter().collect(),
            };
        }
        show.armed_children(group).iter().map(|c| c.id).collect()
    }

    /// Count `t` seconds a child played (its whole time where it ended, or
    /// its pre-wait once it started) into the pass of the looping playlist
    /// playing it, if any: a pass under `MIN_LOOP_PASS` in all doesn't go
    /// round again.
    fn credit_loop(&mut self, child: CueId, t: f64) {
        if t.is_nan() || t <= 0.0 {
            return;
        }
        for a in &mut self.active {
            if let ActiveKind::Group(g) = &mut a.kind
                && g.looping
                && !a.stopping
                && g.children.contains(&child)
            {
                g.played += t;
                return;
            }
        }
    }

    /// This pass's order of a shuffled playlist's children (`armed`, in the
    /// list's order), the group's next pass taken (`engine/draws.rs`).
    /// `join`: a loop's pass, which mustn't start with the child the last
    /// one ended with.
    fn shuffled(&mut self, group: CueId, armed: &[CueId], join: bool) -> Vec<CueId> {
        let pass = self.draws.take(group);
        draws::order(self.draws.seed, group, pass, armed.len(), join)
            .into_iter()
            .map(|i| armed[i])
            .collect()
    }

    /// Fire the next child of every playlist whose current child has finished.
    /// Returns the groups (instances) whose children have all finished.
    /// Ticking by a shared clock, each is placed at the shared time it was due
    /// (`ended_at`): a child where the one before it ended (or, crossfading
    /// in, that much before), a group where its last child ended.
    fn advance_groups(&mut self, show: &Show) -> Vec<(u64, Option<f64>)> {
        let mut done = Vec::new();
        let mut to_fire = Vec::new();
        let mut early = Vec::new();
        // Looping playlists past their last child: (instance, group, how long
        // the pass took, the group's time, where its last child ended).
        let mut rounds = Vec::new();
        let ended = |id: &CueId| self.sync.and(self.net_ended.get(id).copied());
        for a in &self.active {
            let ActiveKind::Group(g) = &a.kind else {
                continue;
            };
            // The child before the next one is nearly over and the next crossfades in:
            // start it now, so the two fade across.
            if !a.stopping
                && g.mode == GroupMode::Playlist
                && let Some(&next) = g.children.get(g.next)
                && let Some(&current) = g.next.checked_sub(1).and_then(|n| g.children.get(n))
                && let Some((aimed, t)) = show
                    .cue(current)
                    .and_then(|c| self.crossfade_next(show, g, c))
                && aimed == next
                && let Some(c) = self.active.iter().find(|c| {
                    c.cue_id == current
                        && !c.stopping
                        && c.started
                        && c.duration.is_some_and(|d| d - c.elapsed <= t)
                })
            {
                // (Never before the child itself began: a crossfade longer
                // than the child.)
                let due = c
                    .anchor
                    .zip(c.duration)
                    .map(|(zero, d)| (zero + d - t).max(zero));
                early.push((next, t));
                to_fire.push((a.instance, next, due));
                continue;
            }
            if a.stopping {
                continue;
            }
            if g.children.iter().any(|c| self.is_running(*c)) {
                continue;
            }
            // A timeline group is over only while its run is running, once
            // nothing its clock still keeps is left.
            if !self.timeline_group_may_end(a.instance) {
                continue;
            }
            let last_ended = || g.children.iter().filter_map(ended).reduce(f64::max);
            match g.children.get(g.next) {
                Some(&child) if g.mode.in_turn() => {
                    let before = g.next.checked_sub(1).and_then(|n| g.children.get(n));
                    to_fire.push((a.instance, child, before.and_then(ended)));
                }
                // A looping playlist past its last child goes round.
                None if g.looping => rounds.push((a.instance, a.cue_id, g.played, last_ended())),
                _ => done.push((a.instance, last_ended())),
            }
        }
        for (instance, group, played, due) in rounds {
            // Its children now (the show may have changed), in this pass's order.
            let (armed, shuffle) = match show.cue(group).map(|c| &c.kind) {
                Some(CueKind::Group(gc)) if gc.loops() => (
                    show.armed_children(group)
                        .iter()
                        .map(|c| c.id)
                        .collect::<Vec<_>>(),
                    gc.shuffles(),
                ),
                _ => (Vec::new(), false),
            };
            if armed.is_empty() || played < MIN_LOOP_PASS {
                if !armed.is_empty() {
                    let name = show
                        .cue(group)
                        .map_or_else(String::new, |c| format!("{} ({})", c.number, c.name));
                    self.problem(format!(
                        "Cue {name}: no child of the loop played (they take no time, or none \
                         could start), so it doesn't go round again"
                    ));
                }
                done.push((instance, due));
                continue;
            }
            let children = if shuffle {
                self.shuffled(group, &armed, true)
            } else {
                armed
            };
            let first = children[0];
            if let Some(ActiveKind::Group(g)) = self
                .active
                .iter_mut()
                .find(|a| a.instance == instance)
                .map(|a| &mut a.kind)
            {
                g.children = children;
                g.next = 0;
                g.played = 0.0;
            }
            to_fire.push((instance, first, due));
        }
        // A held cue started early is held that much longer, so it ends when it
        // would have and the group keeps its timing (a video can't be: see
        // `crossfade_into_next`).
        for (cue, t) in early {
            if show.cue(cue).is_some_and(|c| holds(&c.kind)) {
                self.started_early.insert(cue, t);
            }
        }
        for (instance, child, due) in to_fire {
            if let Some(a) = self.active.iter_mut().find(|a| a.instance == instance)
                && let ActiveKind::Group(g) = &mut a.kind
            {
                g.next += 1;
            }
            let mark = self.net_mark();
            let was_late = self.net.late;
            if let (Some(due), Some(now)) = (due, self.sync.map(|s| s.now)) {
                self.net.late = due_late(now - due);
            }
            self.fire(show, child);
            self.net.late = was_late;
            if let Some(due) = due {
                self.chain_backdate(show, &mark, due);
            }
        }
        done
    }

    /// What a cue that ended (or a group's child that is due) started since
    /// `mark` is placed at `due`, where it ended by the shared clock, when that
    /// is no more than `ENDED_LATE_MAX` before this tick, or `SOUND_SLACK`
    /// when any of it has a sound (a sound further behind skips ahead:
    /// `Voice::keep_to`).
    fn chain_backdate(&mut self, show: &Show, mark: &net::StartMark, due: f64) {
        let Some(now) = self.net_shared_time() else {
            return;
        };
        let late = now - due;
        let sounds = self.net_started_sound(show, mark, late);
        let most = if sounds {
            crate::media::audio::SOUND_SLACK.min(ENDED_LATE_MAX)
        } else {
            ENDED_LATE_MAX
        };
        if late <= most {
            self.net_backdate(mark, due);
        }
    }

    /// Keep the next cue(s) at the playhead decoded and ready, so GO is instant.
    fn update_preload(&mut self, show: &Show) {
        // Cues that have already been fired but not started yet: in a
        // pre-wait, or waiting for a dip's midpoint. A timeline's clips only as
        // the clock nears them (`timeline_wanted`).
        // (A start part way in that waits for its file gets decoders of its
        // own when it is read: what would be got ready starts at the in point.)
        let mut wanted: Vec<CueId> = self
            .pending
            .iter()
            .filter(|p| p.run.is_none() && !(p.reading.is_some() && p.start.part_way()))
            .map(|p| p.cue_id)
            .collect();
        for id in self.timeline_wanted(show) {
            if !wanted.contains(&id) {
                wanted.push(id);
            }
        }
        // What a timeline's jump the clock is nearing lands in: files part
        // way in (`jumps`), the rest as at their in points.
        let (land, jumps) = self.timeline_jump_wanted(show);
        for id in land {
            if !wanted.contains(&id) {
                wanted.push(id);
            }
        }
        // A timeline's clip that goes round again when its content runs out
        // (`RunOut::Loop`, detached at run time), as its end nears.
        let rounds = self.timeline_round_wanted(show);
        for &id in &rounds {
            if !wanted.contains(&id) {
                wanted.push(id);
            }
        }
        // Cues a control cue asked to have ready (the ones that exist and can be).
        self.loads
            .retain(|id| show.cue(*id).is_some_and(|c| c.kind.preloads()));
        wanted.extend(self.loads.iter().copied());
        for a in &self.active {
            if let ActiveKind::Matte(m) = &a.kind
                && !m.fired
            {
                wanted.push(a.cue_id);
            }
            // The cue an auto-follow will fire when this one ends.
            if !a.followed
                && let Some(i) = show.cue_index(a.cue_id)
                && show.playhead_stop(i)
                && !show.is_enter_group(i)
                && show.cues[i].continue_mode == ContinueMode::AutoFollow
                && let Some(next) = show.next_go(i)
            {
                if show.cues[next].kind.preloads() {
                    wanted.push(show.cues[next].id);
                }
                // A group that follows starts its children with it: have them
                // decoded and ready too, or all of them start cold at once.
                if let CueKind::Group(g) = &show.cues[next].kind {
                    let room =
                        MAX_PRELOAD_CHILDREN.saturating_sub(group_children_wanted(&wanted, show));
                    let starts = self.starts_with(show, show.cues[next].id);
                    for child in show
                        .armed_children(show.cues[next].id)
                        .into_iter()
                        .filter(|c| starts.contains(&c.id))
                        .take(room)
                    {
                        if child.kind.preloads()
                            && timeline::starts_soon(g, child)
                            && !wanted.contains(&child.id)
                        {
                            wanted.push(child.id);
                        }
                    }
                }
            }
            // The slides on either side of the one a slide show is on.
            if let ActiveKind::Group(g) = &a.kind
                && g.deck
            {
                for n in [Some(g.next), g.next.checked_sub(2)].into_iter().flatten() {
                    if let Some(&c) = g.children.get(n)
                        && show.cue(c).is_some_and(|c| c.kind.preloads())
                        && !wanted.contains(&c)
                    {
                        wanted.push(c);
                    }
                }
            }
            // The child a playlist will play next (a looping one's next
            // pass's first too).
            if let ActiveKind::Group(g) = &a.kind
                && g.mode == GroupMode::Playlist
                && !a.stopping
                && let Some(next) = self.playing_next(show, a, g)
                && show.cue(next).is_some_and(|c| c.kind.preloads())
            {
                wanted.push(next);
            }
        }
        if let Some(mut idx) = self
            .playhead
            .and_then(|p| show.cue_index(p))
            .and_then(|i| show.go_from(i))
        {
            // As GO goes: into an entered group by its first child, along
            // what each continues into (`Show::go_chain`).
            let mut chain = show.go_chain(idx).skip(1);
            loop {
                let cue = &show.cues[idx];
                if cue.kind.preloads() && !wanted.contains(&cue.id) {
                    wanted.push(cue.id);
                }
                // A group at the playhead: the children that start with it.
                if let CueKind::Group(g) = &cue.kind {
                    let starts = self.starts_with(show, cue.id);
                    for child in show
                        .armed_children(cue.id)
                        .into_iter()
                        .filter(|c| starts.contains(&c.id))
                    {
                        if child.kind.preloads()
                            && timeline::starts_soon(g, child)
                            && group_children_wanted(&wanted, show) < MAX_PRELOAD_CHILDREN
                        {
                            wanted.push(child.id);
                        }
                    }
                }
                match chain.next() {
                    Some(n)
                        if wanted.len() - group_children_wanted(&wanted, show) < MAX_PRELOAD =>
                    {
                        idx = n
                    }
                    _ => break,
                }
            }
        }
        // A timeline's clip that is to loop until the clock ends it is got
        // ready as a loop; a cue following a variant set, with the file (or
        // words) of the choice in use, so a switch lets go of what was ready.
        let looped: Vec<Cue> = wanted
            .iter()
            .chain(jumps.iter().map(|j| &j.0))
            .filter_map(|id| show.cue(*id))
            .filter_map(|c| {
                // A clip going round, or one a jump carries on, plays on with
                // the choice its playing instance started with.
                let live = rounds.contains(&c.id) || jumps.iter().any(|j| j.0 == c.id);
                let played = c.played(self.clip_choice(show, c, live));
                self.timeline_clip(show, &played, 0.0)
                    .looped
                    .or(match played {
                        std::borrow::Cow::Owned(c) => Some(c),
                        std::borrow::Cow::Borrowed(_) => None,
                    })
            })
            .collect();
        let as_played = |id: CueId| looped.iter().find(|c| c.id == id).or_else(|| show.cue(id));
        let sigs: Vec<(CueId, Option<PrepSig>)> = wanted
            .iter()
            .map(|id| (*id, as_played(*id).and_then(|c| self.signature(c))))
            .collect();
        let jump_sigs: Vec<(CueId, f64, f64, Option<PrepSig>)> = jumps
            .iter()
            .map(|&(id, from, lead)| {
                let sig = as_played(id).and_then(|c| self.signature(c));
                (id, from, lead, sig)
            })
            .collect();
        self.prepared.retain(|p| {
            let keep = if p.at_in_point() {
                sigs.iter()
                    .any(|(id, sig)| *id == p.cue_id && sig.as_ref() == Some(&p.sig))
            } else {
                jump_sigs.iter().any(|(id, from, lead, sig)| {
                    *id == p.cue_id && sig.as_ref() == Some(&p.sig) && p.fits(*from, *lead)
                })
            };
            if !keep {
                log::trace!("what was got ready for cue {:?} is let go", p.cue_id);
            }
            keep
        });
        self.preload_masks(show, &wanted);
        if self.ff.is_none() {
            return;
        }
        self.failed_preps.retain(|id, (_, at)| {
            (wanted.contains(id) || jumps.iter().any(|j| j.0 == *id)) && at.elapsed() < PREP_RETRY
        });
        for id in wanted {
            if self
                .prepared
                .iter()
                .any(|p| p.cue_id == id && p.at_in_point())
            {
                continue;
            }
            let Some(cue) = as_played(id) else { continue };
            // The audition opens no camera or live input, ahead or not.
            if self.audition && audition_refuses(&cue.kind).is_some() {
                continue;
            }
            let sig = self.signature(cue);
            if let (Some(sig), Some((failed, _))) = (&sig, self.failed_preps.get(&id))
                && sig == failed
            {
                continue;
            }
            if let CueKind::Camera(c) = &cue.kind {
                // Two cues can't have one camera open at once on every system.
                if self.camera_in_use(show, &c.device) {
                    continue;
                }
                match self.prepare_camera(cue, c) {
                    Ok(p) => self.prepared.push(p),
                    Err(e) => {
                        log::debug!("preload of cue {} failed: {e}", cue.number);
                        if let Some(sig) = sig {
                            self.failed_preps.insert(id, (sig, Instant::now()));
                        }
                    }
                }
                continue;
            }
            let Some(m) = cue.kind.file_media() else {
                continue;
            };
            // (A file still on its way to this computer is got ready once here.)
            if !self.local_media(m).is_here() {
                continue;
            }
            let info = match self.probe.get_urgent(self.ff.as_ref(), &m.probe_file()) {
                ProbeState::Ready(info) => m.as_read(info),
                _ => continue,
            };
            // A timeline's clip that waits for its fade-in, with a keyframed
            // speed, is got ready to follow it from its lead-in.
            let t0 = self.timeline_preload_t0(id);
            match self.prepare_from(cue, &info, t0, t0) {
                Ok(p) => {
                    log::trace!("cue {} ({}) is being got ready", cue.number, cue.name);
                    self.prepared.push(p)
                }
                Err(e) => {
                    log::debug!("preload of cue {} failed: {e}", cue.number);
                    if let Some(sig) = sig {
                        self.failed_preps.insert(id, (sig, Instant::now()));
                    }
                }
            }
        }
        // A jump's files, each got ready at the place it lands in.
        for (id, from, lead) in jumps {
            if self
                .prepared
                .iter()
                .any(|p| p.cue_id == id && p.fits(from, lead))
            {
                continue;
            }
            let Some(cue) = as_played(id) else { continue };
            let sig = self.signature(cue);
            if let (Some(sig), Some((failed, _))) = (&sig, self.failed_preps.get(&id))
                && sig == failed
            {
                continue;
            }
            let Some(m) = cue.kind.file_media() else {
                continue;
            };
            // (A file still on its way to this computer is got ready once here.)
            if !self.local_media(m).is_here() {
                continue;
            }
            let info = match self.probe.get_urgent(self.ff.as_ref(), &m.probe_file()) {
                ProbeState::Ready(info) => m.as_read(info),
                _ => continue,
            };
            match self.prepare_from(cue, &info, from, lead) {
                Ok(p) => {
                    log::trace!("cue {} is being got ready for a jump", cue.number);
                    self.prepared.push(p)
                }
                Err(e) => {
                    log::debug!("preload of cue {} for a jump failed: {e}", cue.number);
                    if let Some(sig) = sig {
                        self.failed_preps.insert(id, (sig, Instant::now()));
                    }
                }
            }
        }
    }

    /// A playing camera cue has this device open.
    fn camera_in_use(&self, show: &Show, device: &str) -> bool {
        device != TEST_PATTERN_DEVICE
            && self.active.iter().any(|a| {
                matches!(
                    show.cue(a.cue_id).map(|c| &c.kind),
                    Some(CueKind::Camera(c)) if c.device == device
                )
            })
    }

    /// How many pictures are being drawn, and how many reads of them each
    /// pixel of those layers takes in all (a plain picture is one): when the
    /// second is well above the first, effects are costing the graphics card.
    /// How many cues have been started since the program began.
    pub fn started_total(&self) -> u64 {
        self.next_instance - 1
    }

    /// Cues started and jumps landed since the program began: the moments a
    /// display's picture changes all at once, whose missed refreshes the
    /// previews' governor doesn't count (`preview_pace::Governor::GRACE`).
    pub fn jolts(&self) -> u64 {
        self.started_total() + self.seeks
    }

    /// A show was opened (or Test Mode gave the operator's show back): the
    /// cues started before it don't count as this show having started
    /// (`started_since_show`).
    pub fn show_opened(&mut self) {
        self.started_before_show = self.started_total();
        // Its cues have played nothing yet.
        self.played.clear();
        // Every screen at home (a restart mid-show likewise: *Put at* puts
        // them where they were).
        self.screens_home();
        // Every bus at its own level.
        self.buses.clear();
        // The show's own variant choices.
        self.forget_choices();
    }

    /// Whether cue `id` has started since the show was opened or the marks
    /// were last cleared: the cue list's played mark. (Every way of starting
    /// a cue counts: GO, a hotkey, a group's child, a timeline's clip, a
    /// remote, the show network.)
    pub fn has_played(&self, id: CueId) -> bool {
        self.played.contains(&id)
    }

    /// Mark a cue started held (`ActiveCue::unmarked`) as played on its
    /// change into running: let go, and its timeline (its run, or a group's
    /// own) running. Once: a clear of the marks clears it too until it starts
    /// again.
    fn mark_played(&mut self) {
        let mut ran = Vec::new();
        for (i, a) in self.active.iter().enumerate() {
            if !a.unmarked || a.hold || a.stopping {
                continue;
            }
            let run = a.run.unwrap_or(a.instance);
            if self.run_is_running(run).unwrap_or(true) {
                ran.push(i);
            }
        }
        for i in ran {
            let a = &mut self.active[i];
            a.unmarked = false;
            self.played.insert(a.cue_id);
        }
    }

    /// How many cues have played (`has_played`).
    #[cfg(test)]
    pub fn played_count(&self) -> usize {
        self.played.len()
    }

    /// Forget which cues have played (Cue ▸ Clear played marks). On a show
    /// network it is the primary's to do, and every computer does it.
    pub fn clear_played(&mut self) {
        if self.gated(|_| crate::net::play::Command::ClearPlayed) {
            return;
        }
        self.forget_played();
    }

    /// Forget the played marks here alone, never sent to a show network (a
    /// follower given another show, or starting to follow).
    pub fn forget_played(&mut self) {
        self.played.clear();
    }

    /// Whether a cue has been started (or a timeline's picture put up) since
    /// the show was opened: a primary's heartbeat says so
    /// (`PlayState::started`), and its display computers' start-up cards go.
    pub fn started_since_show(&self) -> bool {
        self.started_total() > self.started_before_show
    }

    /// How every clip's frames kept up with their clocks since this engine
    /// began (`media::video::Keeping`; the worst lag since `restart_worst_lag`).
    pub fn keeping(&self) -> crate::media::video::Keeping {
        self.keeping
    }

    /// Count the worst lag afresh from now (a measured stretch begins).
    pub fn restart_worst_lag(&mut self) {
        self.keeping.worst_lag = 0.0;
    }

    /// How many of `ids` are playing: a video showing a frame, anything
    /// else started.
    pub fn playing_of(&self, ids: &[CueId]) -> usize {
        self.active
            .iter()
            .filter(|a| ids.contains(&a.cue_id) && a.started)
            .filter(|a| match &a.kind {
                ActiveKind::Video(v) => v.player.current().is_some(),
                _ => true,
            })
            .count()
    }

    pub fn picture_layers(&self) -> u32 {
        self.active
            .iter()
            .filter(|a| matches!(a.kind, ActiveKind::Video(_) | ActiveKind::Image(_)))
            .count() as u32
    }

    pub fn picture_reads(&self) -> u32 {
        self.active
            .iter()
            .map(|a| match &a.kind {
                ActiveKind::Video(v) => v.fx.taps_per_pixel(),
                ActiveKind::Image(i) => i.fx.taps_per_pixel(),
                _ => 0,
            })
            .sum()
    }

    /// Whether a shader cue is playing (the app starts the thread that draws
    /// them only then).
    pub fn plays_shaders(&self) -> bool {
        self.active
            .iter()
            .any(|a| matches!(&a.kind, ActiveKind::Image(i) if i.shader.is_some()))
    }

    /// Visual layers on an output, bottom to top. A cue on several displays is
    /// on each of them with its one instance, at its level on that display.
    pub fn layers(&self, output: OutputId) -> Vec<LayerRef<'_>> {
        let mut layers: Vec<(i32, LayerRef)> = Vec::new();
        for a in &self.active {
            // Held back until its delay has passed, or (a seek's new clip) until
            // its run is cued, what it replaces staying up meanwhile.
            if !a.started || a.age < a.video_lag || self.timeline_unseen(a) {
                continue;
            }
            let Some(level) = a.level_on(output) else {
                continue;
            };
            let (layer, fit, transform, color, fx, source) = match &a.kind {
                // (A fit a newer NewQ wrote is `Contain` here: `Fit::here`.)
                ActiveKind::Video(v) => (
                    v.layer,
                    v.fit.here(),
                    v.transform,
                    v.color,
                    v.fx,
                    LayerSource::Video(&v.player),
                ),
                ActiveKind::Image(i) => match (&i.shader, &i.image) {
                    (Some(s), _) if s.source.is_some() => (
                        i.layer,
                        i.fit.here(),
                        i.transform,
                        i.color,
                        i.fx,
                        LayerSource::Shader(s),
                    ),
                    (None, Some(img)) => (
                        i.layer,
                        i.fit.here(),
                        i.transform,
                        i.color,
                        i.fx,
                        LayerSource::Image(img, i.version),
                    ),
                    _ => continue,
                },
                // Mattes cover everything on the output.
                ActiveKind::Matte(m) => (
                    i32::MAX,
                    Fit::Stretch,
                    LayerTransform::default(),
                    ColorAdjust::default(),
                    VideoFx::default(),
                    LayerSource::Solid(m.color),
                ),
                _ => continue,
            };
            // Its mask file isn't on this computer yet: the card in its
            // place (none till drawn), as for its own file (`cards.rs`).
            let mask_away = a.mix.image.away.is_some() && !matches!(a.kind, ActiveKind::Matte(_));
            let (fit, color, fx, source) = if mask_away {
                let Some((img, v)) = a.mix.image.card() else {
                    continue;
                };
                (
                    Fit::Stretch,
                    ColorAdjust::default(),
                    VideoFx::default(),
                    LayerSource::Image(img, v),
                )
            } else {
                (fit, color, fx, source)
            };
            layers.push((
                layer,
                LayerRef {
                    instance: a.instance,
                    opacity: a.opacity.value.clamp(0.0, 1.0) * level.clamp(0.0, 1.0),
                    fit,
                    transform,
                    color,
                    fx,
                    source,
                    cue: a.cue_id,
                    mix: &a.mix,
                    // (A card standing in for a file not here yet is shown
                    // whole, and is no track matte.)
                    carded: a.card.is_some() || mask_away,
                    mask_card: mask_away,
                    matte_cycle: false,
                    matte: None,
                    is_matte: false,
                    // Its own wipe in; or the wipe of the cue covering it
                    // here, inverted, taking it off.
                    wipe: a.wipe.as_ref().map(WipeRun::at).or_else(|| {
                        let w = a.wiper_on(output)?;
                        let by = self.active.iter().find(|x| x.instance == w)?;
                        by.wipe.as_ref().map(|r| r.at().inverse())
                    }),
                },
            ));
        }
        layers.sort_by_key(|(layer, l)| (*layer, l.instance));
        let mut layers: Vec<LayerRef> = layers.into_iter().map(|(_, l)| l).collect();
        masks::find_mattes(&mut layers);
        layers
    }
}

fn draw_shape_on_thread(cue: ShapeCue, size: (u32, u32)) -> Receiver<Result<RgbaImage, String>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let sender = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("shape-render".into())
        .spawn(move || {
            let _ = sender.send(Ok(crate::shape::render(&cue, size)));
        });
    if let Err(e) = spawned {
        // No thread to draw on: the cue reports it rather than hanging.
        let _ = tx.send(Err(format!("could not start drawing the shape: {e}")));
    }
    rx
}

/// Draw a text cue on a thread, with its font file as this computer has it
/// (`font`, found through `local_file`).
/// What came of a picture being drawn on a thread.
enum Drawn {
    /// Nothing yet, or nothing being drawn.
    Not,
    Picture(RgbaImage),
    /// The drawing couldn't start (no thread): said, and tried again once.
    Failed(String),
}

/// A picture being drawn on a thread, once it is done: taken (`pending`
/// emptied). A thread that died without one (a panic) empties `pending` too,
/// so the next change is drawn; what it was drawing for stays the key, so it
/// isn't started again and again.
fn take_drawn(pending: &mut Option<Receiver<Result<RgbaImage, String>>>) -> Drawn {
    let Some(rx) = pending.as_ref() else {
        return Drawn::Not;
    };
    let got = match rx.try_recv() {
        Ok(Ok(i)) => Drawn::Picture(i),
        Ok(Err(e)) => Drawn::Failed(e),
        Err(crossbeam_channel::TryRecvError::Empty) => return Drawn::Not,
        Err(crossbeam_channel::TryRecvError::Disconnected) => Drawn::Not,
    };
    *pending = None;
    got
}

fn draw_text_on_thread(
    cue: TextCue,
    size: (u32, u32),
    font: Option<PathBuf>,
) -> Receiver<Result<RgbaImage, String>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let spawned = std::thread::Builder::new()
        .name("text-render".into())
        .spawn(move || {
            let _said = crate::crash::OnPanic(|| log::warn!("drawing a text cue stopped"));
            let _ = tx.send(Ok(crate::text::render_with(&cue, size, font.as_deref())));
        });
    if let Err(e) = spawned {
        // No thread to draw on: the cue reports it rather than hanging.
        let (tx, rx) = crossbeam_channel::bounded(1);
        let _ = tx.send(Err(format!("could not start drawing the text: {e}")));
        return rx;
    }
    rx
}

/// Switch a cue to its new decoders once they have something to show. Says
/// so if it had to leave the sound out.
/// `master_of`: what the sound masters multiply a voice by now; each voice it
/// brings in is given its gain (the cue's level times that) before it is let
/// go, so its first buffer is at it.
fn apply_seek(
    a: &mut ActiveCue,
    paused: bool,
    master_of: &dyn Fn(&crate::media::audio::Voice) -> f32,
) -> Option<&'static str> {
    let level = if a.live_frozen {
        0.0
    } else {
        db_to_gain(a.volume.value)
    };
    let s = a.seeking.as_mut()?;
    // One that keeps its time (a file taken up from its card, slices put
    // right) comes in only once the cue's time has reached where its
    // decoders begin: its sound and picture neither ahead nor waited for, the
    // old ones (or the card) playing until then (R21).
    if s.keep_time && a.elapsed < s.base - 1e-9 {
        // Paused or held meanwhile, its time standing short of where they
        // begin: it would never get there, and coming in now would put the
        // picture and sound ahead of it. Dropped, and started again where it
        // is (no lead while it stands): a card looks again at once, an owed
        // restart is owed again.
        if paused {
            a.seeking = None;
            match a.card.as_deref_mut() {
                Some(c) => c.look_again(),
                None => a.restart_owed = true,
            }
        }
        return None;
    }
    let mut video_ready = s.player.as_mut().is_none_or(|p| p.ready());
    // A file taken up from its card (`cards.rs`): its decoders were started a
    // little ahead of the cue, but may have taken longer than that to start.
    // The card stays while the new picture passes over the frames the cue's
    // time has gone by (they are never shown), so it comes in in step rather
    // than behind and then running fast (R21: nothing waits or jumps). A
    // picture that can't catch up comes in all the same in the end.
    if video_ready
        && s.keep_time
        && let Some(p) = s.player.as_mut()
    {
        let k = p.update((a.elapsed - s.base - a.video_lag).max(0.0));
        if k.looks == 0 || k.behind > 0 {
            if s.spawned_at.elapsed() < cards::TAKE_UP_PATIENCE {
                return None;
            }
            log::info!(
                "a file taken up from its card is still {:.2} s behind its cue after {:?}: \
                 it is shown all the same",
                k.worst_lag,
                cards::TAKE_UP_PATIENCE
            );
            video_ready = true;
        }
    }
    let audio_ready = s.voice.as_ref().is_none_or(|v| v.ready());
    if s.player
        .as_mut()
        .is_some_and(|p| !p.ready() && p.finished())
        || (s.player.is_none() && s.voice.as_ref().is_some_and(|v| v.finished() && !v.ready()))
    {
        // Nothing to show there: stay where we were.
        a.seeking = None;
        return None;
    }
    let mut note = None;
    match video_start(
        video_ready,
        s.voice.is_some(),
        audio_ready,
        s.spawned_at.elapsed(),
    ) {
        VideoStart::Wait => return None,
        VideoStart::Go => {}
        // Only a picture has a clock of its own to go on with; a sound alone
        // is just waited for.
        VideoStart::GoSilent if s.player.is_some() => {
            s.voice = None;
            note = Some("its sound wasn't ready in time after the jump, so it plays without it");
        }
        VideoStart::GoSilent => {}
    }
    let mut s = a.seeking.take()?;
    // Its new decoders' course is its course now.
    if let Some(c) = s.course.take() {
        a.course = Some(c);
    }
    let lead = a.audio_lead;
    // A file that arrived while its card was up: the card makes way.
    if let Some(card) = a.card.take() {
        match &a.kind {
            ActiveKind::Image(i) if s.player.is_some() => {
                let player = s.player.take()?;
                a.kind = ActiveKind::Video(Box::new(VideoState {
                    player,
                    voice: None,
                    output: i.output,
                    layer: i.layer,
                    fit: card.fit,
                    transform: i.transform,
                    color: i.color,
                    fx: i.fx,
                    spawned_at: s.spawned_at,
                    picture_at: 0.0,
                }));
            }
            ActiveKind::Wait if s.voice.is_some() => {
                let voice = s.voice.take()?;
                voice.set_lead(lead);
                voice.set_gain(level * master_of(&voice));
                voice.set_paused(paused);
                a.kind = ActiveKind::Audio(voice);
            }
            _ => {}
        }
    }
    match &mut a.kind {
        ActiveKind::Video(v) => {
            if let Some(p) = s.player {
                v.player = p;
            }
            v.voice = s.voice;
            v.spawned_at = s.spawned_at;
            if let Some(vo) = &v.voice {
                vo.set_lead(lead);
                vo.set_gain(level * master_of(vo));
                vo.set_paused(paused);
            }
        }
        ActiveKind::Audio(vo) => {
            if let Some(new) = s.voice {
                new.set_lead(lead);
                new.set_gain(level * master_of(&new));
                new.set_paused(paused);
                *vo = new;
            }
        }
        _ => return None,
    }
    a.seek_base = s.base;
    if !s.keep_time {
        a.elapsed = s.base;
    }
    a.file_from = s.file_from;
    // (A clip gone round again from its last frame.)
    a.held = false;
    if let Some(d) = s.duration {
        a.duration = d;
    }
    // (A take-up keeps its time: an automatic fade-out under way goes on.)
    if !s.keep_time {
        a.restart_auto_fade();
    }
    note
}

/// A sound kept to a shared clock skipped ahead (`Voice::keep_to`).
fn sound_caught_up(cue: Option<&Cue>, behind: f64) {
    log::debug!(
        "cue {}: its sound was {:.0} ms behind the shared clock and skipped ahead",
        cue.map(|c| c.number.as_str()).unwrap_or("?"),
        behind * 1000.0
    );
}

/// Whether a file playing by a shared clock (`pinned`: its time by it) has
/// a little of its length still to go by the clock (`SHORT_OF_CLOCK_MAX`).
fn short_of_clock(pinned: Option<f64>, shared: Option<f64>, duration: Option<f64>) -> bool {
    shared.is_some()
        && pinned
            .zip(duration)
            .is_some_and(|(t, d)| t < d && d - t <= SHORT_OF_CLOCK_MAX)
}

/// It came to its end (`end`: where, by the shared clock): what auto-follows
/// it is due.
fn completed_follow(
    a: &mut ActiveCue,
    cue: Option<&Cue>,
    end: Option<f64>,
    follow: &mut Vec<(CueId, Option<f64>)>,
    credits: &mut Vec<(CueId, f64)>,
) {
    if a.followed || a.stopping {
        return;
    }
    a.followed = true;
    // Its whole time, for a looping playlist it is a child of (`credit_loop`).
    // (No more than its length: the tick that sees it end may be past it.)
    let t = a.duration.map_or(a.elapsed, |d| d.min(a.elapsed));
    credits.push((a.cue_id, t.max(0.0)));
    if cue.is_some_and(|c| c.continue_mode == ContinueMode::AutoFollow) {
        follow.push((a.cue_id, end));
    }
}

/// How late (seconds) what a cue that ended, or a group's child that came
/// due, starts acts (`NetGate::late`: a devamp worked out then): as late as
/// it is, when that is no more than `ENDED_LATE_MAX`; further behind, what
/// it starts is placed at this tick (`chain_backdate`), and so it acts then.
fn due_late(late: f64) -> f64 {
    if late.is_finite() && late <= ENDED_LATE_MAX {
        late.max(0.0)
    } else {
        0.0
    }
}

/// Ticking by a shared clock (`now`, this tick's), the shared time at which a
/// cue that came to its end this tick got there: its time past its length
/// (a clip kept by its timeline's clock: the clock past its end) is taken
/// off, up to `ENDED_LATE_MAX`. The engine sees an end only at a tick, and
/// each computer ticks at its own frame rate: what follows the cue starts
/// from here, so it starts at the same shared time on all of them.
fn ended_at(a: &ActiveCue, now: Option<f64>, on_clock: Option<f64>) -> Option<f64> {
    let now = now?;
    let over = match on_clock {
        Some(left) if a.clocked => -left,
        _ => a.duration.map_or(0.0, |d| a.elapsed - d),
    };
    // Further past it than a frame or two is a stall, or a file that ran on
    // past its length: what follows starts at this tick, as it always did.
    let over = if over.is_finite() && over <= ENDED_LATE_MAX {
        over.max(0.0)
    } else {
        0.0
    };
    Some(now - over)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_without_media() -> Engine {
        Engine::for_tests()
    }

    fn wait_cue(show: &mut Show, secs: f64, mode: ContinueMode) -> CueId {
        let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
        if let CueKind::Wait(w) = &mut c.kind {
            w.duration = secs;
        }
        c.continue_mode = mode;
        let id = c.id;
        show.cues.push(c);
        id
    }

    /// Cues 1 and 2 in the main list, 3 and 4 in a second list.
    fn two_lists() -> (Show, u32, [CueId; 4]) {
        let mut show = Show::default();
        let other = show.add_list("Second");
        let mut ids = [CueId(0); 4];
        for (n, list) in [0, 0, other, other].into_iter().enumerate() {
            let id = wait_cue(&mut show, 30.0, ContinueMode::DoNotContinue);
            let i = show.cue_index(id).unwrap();
            show.cues[i].list = list;
            ids[n] = id;
        }
        show.normalize_lists();
        (show, other, ids)
    }

    #[test]
    fn a_cue_held_by_a_control_cue_can_still_be_faded_out() {
        let mut show = Show::default();
        let id = wait_cue(&mut show, 30.0, ContinueMode::DoNotContinue);
        let mut e = Engine::for_tests();
        e.fire(&show, id);
        e.control_target(&show, ControlAction::Pause, id, "test");
        assert!(e.active[0].hold);
        e.stop_cue(id, 0.5);
        assert!(!e.active[0].hold, "a fade lets it go");
        let t0 = Instant::now();
        // (A wait has no levels of its own; the stop is what is being checked.)
        e.stop_instance(e.active[0].instance, 0.0);
        assert!(t0.elapsed().as_secs() < 1 && e.active.is_empty());
    }

    #[test]
    fn keyframed_speed_lengths_are_kept_and_follow_the_keyframes() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Video, Some("x.mp4".into()), 0);
        c.kind.media_mut().unwrap().rate.set_key(0.0, 2.0);
        let mut e = Engine::for_tests();
        let m = c.kind.media().unwrap().clone();
        let a = e.speed_map_cached(c.id, &m).unwrap();
        let b = e.speed_map_cached(c.id, &m).unwrap();
        assert!(
            std::sync::Arc::ptr_eq(&a, &b),
            "the same table while the keys are"
        );
        let mut m2 = m.clone();
        m2.rate.set_key(10.0, 3.0);
        let c2 = e.speed_map_cached(c.id, &m2).unwrap();
        assert!(!std::sync::Arc::ptr_eq(&a, &c2), "new keys, a new table");
        // A loop follows its keyframes too; with none the map is let go.
        m2.loop_media = true;
        assert!(e.speed_map_cached(c.id, &m2).is_some());
        m2.rate.keys.clear();
        assert!(e.speed_map_cached(c.id, &m2).is_none() && e.speed_maps.is_empty());
    }

    #[test]
    fn each_cue_list_has_a_playhead_of_its_own() {
        let (show, other, ids) = two_lists();
        let mut e = Engine::for_tests();
        e.playhead = Some(ids[0]);
        e.go(&show);
        assert_eq!(e.playhead, Some(ids[1]));
        e.go(&show);
        assert_eq!(
            e.playhead, None,
            "the end of the main list: GO doesn't run into the next"
        );
        assert!(matches!(e.status(ids[2]), CueStatus::Idle));
        // Another list starts at its first cue and keeps its place when left.
        e.switch_list(&show, other);
        assert_eq!((e.active_list, e.playhead), (other, Some(ids[2])));
        e.go(&show);
        assert_eq!(e.playhead, Some(ids[3]));
        e.switch_list(&show, 0);
        assert_eq!(e.playhead, None, "the main list is where it was left");
        e.switch_list(&show, other);
        assert_eq!(e.playhead, Some(ids[3]));
        // A list that isn't there is the main list.
        e.switch_list(&show, 42);
        assert_eq!(e.active_list, 0);
    }

    #[test]
    fn go_on_another_list_leaves_the_one_being_worked_alone() {
        let (show, other, ids) = two_lists();
        let mut e = Engine::for_tests();
        e.playhead = Some(ids[0]);
        e.go_list(&show, other);
        assert!(matches!(e.status(ids[2]), CueStatus::Playing { .. }));
        assert!(matches!(e.status(ids[0]), CueStatus::Idle));
        assert_eq!((e.active_list, e.playhead), (0, Some(ids[0])));
        // And its playhead has moved on for next time.
        e.switch_list(&show, other);
        assert_eq!(e.playhead, Some(ids[3]));
    }

    #[test]
    fn reset_and_go_to_know_about_every_list() {
        let (show, other, ids) = two_lists();
        let mut e = Engine::for_tests();
        e.playhead = Some(ids[1]);
        e.switch_list(&show, other);
        e.go(&show);
        e.reset_all(&show);
        assert_eq!(e.playhead, Some(ids[2]));
        e.switch_list(&show, 0);
        assert_eq!(
            e.playhead,
            Some(ids[0]),
            "every list was put back to its top"
        );
        // Go to a cue in the other list sets that list's playhead, not this one's.
        e.control_target(&show, ControlAction::GoTo, ids[3], "test");
        assert_eq!(e.playhead, Some(ids[0]));
        e.switch_list(&show, other);
        assert_eq!(e.playhead, Some(ids[3]));
        // Opening another show forgets all of it.
        e.forget_lists();
        assert_eq!(e.active_list, 0);
    }

    #[test]
    fn param_ramps_and_finishes() {
        let mut p = Param::new(0.0);
        p.ramp_to(1.0, 2.0, Curve::Linear);
        p.advance(1.0);
        assert!((p.value - 0.5).abs() < 1e-6);
        p.advance(1.5);
        assert_eq!(p.value, 1.0);
        assert!(!p.ramping());
    }

    #[test]
    fn go_skips_continue_chain_and_auto_follow_fires() {
        let mut show = Show::default();
        let a = wait_cue(&mut show, 1.0, ContinueMode::AutoFollow);
        let b = wait_cue(&mut show, 1.0, ContinueMode::DoNotContinue);
        let c = wait_cue(&mut show, 1.0, ContinueMode::DoNotContinue);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        assert_eq!(e.playhead, Some(c));
        assert!(matches!(e.status(a), CueStatus::Playing { .. }));
        assert!(matches!(e.status(b), CueStatus::Idle));
        e.tick(&show, 1.1);
        assert!(matches!(e.status(a), CueStatus::Idle));
        assert!(matches!(e.status(b), CueStatus::Playing { .. }));
    }

    #[test]
    fn auto_continue_and_pre_wait() {
        let mut show = Show::default();
        let a = wait_cue(&mut show, 5.0, ContinueMode::AutoContinue);
        let b = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        show.cues[1].pre_wait = 2.0;
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        assert!(matches!(e.status(b), CueStatus::PreWait { .. }));
        e.tick(&show, 1.0);
        assert!(matches!(e.status(b), CueStatus::PreWait { .. }));
        e.tick(&show, 1.5);
        assert!(matches!(e.status(b), CueStatus::Playing { .. }));
        assert_eq!(e.playhead, None);
    }

    #[test]
    fn pause_freezes_time_and_stop_all_clears() {
        let mut show = Show::default();
        let a = wait_cue(&mut show, 2.0, ContinueMode::DoNotContinue);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        e.set_paused(true);
        e.tick(&show, 5.0);
        assert!(matches!(e.status(a), CueStatus::Playing { elapsed, .. } if elapsed == 0.0));
        e.panic(&show); // unpauses; wait cues stop immediately
        assert!(!e.is_active());
    }

    // ----- Groups ---------------------------------------------------------------

    /// A group of wait cues lasting `secs` each. Returns the group and its children.
    fn group(show: &mut Show, mode: GroupMode, secs: &[f64]) -> (CueId, Vec<CueId>) {
        let mut g = show.make_cue(CueType::Group, None, show.cues.len());
        if let CueKind::Group(gc) = &mut g.kind {
            gc.mode = mode;
        }
        let gid = g.id;
        show.cues.push(g);
        let kids = secs
            .iter()
            .map(|s| {
                let id = wait_cue(show, *s, ContinueMode::DoNotContinue);
                let i = show.cue_index(id).unwrap();
                show.cues[i].parent = Some(gid);
                id
            })
            .collect();
        (gid, kids)
    }

    impl Engine {
        fn go_again(&mut self, show: &Show, id: CueId) {
            self.playhead = Some(id);
            self.go(show);
        }
    }

    fn playing(e: &Engine, id: CueId) -> bool {
        matches!(e.status(id), CueStatus::Playing { .. })
    }

    fn idle(e: &Engine, id: CueId) -> bool {
        matches!(e.status(id), CueStatus::Idle)
    }

    #[test]
    fn timeline_group_starts_every_child_and_ends_with_the_last() {
        let mut show = Show::default();
        let (g, kids) = group(&mut show, GroupMode::Timeline, &[1.0, 3.0]);
        show.cues[0].continue_mode = ContinueMode::AutoFollow;
        let after = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        let mut e = engine_without_media();
        e.playhead = Some(g);
        e.go(&show);
        assert!(playing(&e, g) && playing(&e, kids[0]) && playing(&e, kids[1]));
        // The group is auto-follow, so GO chains on to the cue after it, not into its children.
        assert_eq!(e.playhead, None);
        assert!(idle(&e, after));

        e.tick(&show, 1.1);
        assert!(idle(&e, kids[0]) && playing(&e, kids[1]) && playing(&e, g));
        e.tick(&show, 2.0);
        assert!(idle(&e, kids[1]));
        assert!(playing(&e, g), "the group notices on the next tick");
        e.tick(&show, 0.01);
        assert!(idle(&e, g));
        assert!(
            playing(&e, after),
            "auto-follow fires once the whole group is done"
        );
    }

    #[test]
    fn timeline_children_pre_wait_is_their_offset() {
        let mut show = Show::default();
        let (g, kids) = group(&mut show, GroupMode::Timeline, &[1.0, 3.0]);
        show.cues[2].pre_wait = 2.0;
        let mut e = engine_without_media();
        e.playhead = Some(g);
        e.go(&show);
        assert!(playing(&e, kids[0]));
        assert!(matches!(e.status(kids[1]), CueStatus::PreWait { .. }));
        e.tick(&show, 1.1);
        assert!(
            idle(&e, kids[0]) && playing(&e, g),
            "still waiting for the second child"
        );
        e.tick(&show, 1.0);
        assert!(playing(&e, kids[1]));
        e.tick(&show, 3.1);
        e.tick(&show, 0.01);
        assert!(!e.is_active());
    }

    #[test]
    fn playlist_group_plays_children_in_order() {
        let mut show = Show::default();
        let (g, kids) = group(&mut show, GroupMode::Playlist, &[1.0, 1.0, 1.0]);
        let mut e = engine_without_media();
        e.playhead = Some(g);
        e.go(&show);
        assert!(playing(&e, kids[0]) && idle(&e, kids[1]) && idle(&e, kids[2]));
        for n in 1..3 {
            e.tick(&show, 1.1); // child n-1 ends
            e.tick(&show, 0.01); // the group starts the next
            assert!(idle(&e, kids[n - 1]));
            assert!(playing(&e, kids[n]), "child {n} should be playing");
        }
        e.tick(&show, 1.1);
        e.tick(&show, 0.01);
        assert!(!e.is_active(), "the group ends with its last child");
    }

    #[test]
    fn group_durations_add_up_by_mode() {
        let mut show = Show::default();
        let (t, _) = group(&mut show, GroupMode::Timeline, &[1.0, 3.0]);
        let (p, _) = group(&mut show, GroupMode::Playlist, &[1.0, 3.0]);
        let first_child = show.cue_index(p).unwrap() + 1;
        show.cues[first_child].pre_wait = 0.5;
        let (empty, _) = group(&mut show, GroupMode::Timeline, &[]);
        let mut e = engine_without_media();
        let dur = |e: &mut Engine, id: CueId| e.cue_duration(&show, show.cue(id).unwrap());
        assert_eq!(dur(&mut e, t), Some(Some(3.0)));
        assert_eq!(dur(&mut e, p), Some(Some(4.5)));
        assert_eq!(dur(&mut e, empty), Some(Some(0.0)));
    }

    #[test]
    fn stopping_a_group_stops_its_children() {
        let mut show = Show::default();
        let (g, kids) = group(&mut show, GroupMode::Timeline, &[5.0, 5.0]);
        show.cues[2].pre_wait = 2.0;
        let mut e = engine_without_media();
        e.playhead = Some(g);
        e.go(&show);
        e.stop_cue(g, 0.0);
        assert!(idle(&e, g) && idle(&e, kids[0]) && idle(&e, kids[1]));
        assert!(!e.is_active(), "the pending child is gone too");

        // The same from the Active panel's Stop button.
        e.go_again(&show, g);
        let instance = e.active.iter().find(|a| a.cue_id == g).unwrap().instance;
        e.stop_instance(instance, 0.0);
        assert!(!e.is_active());
    }

    #[test]
    fn playhead_on_a_child_fires_the_whole_group() {
        let mut show = Show::default();
        let (g, kids) = group(&mut show, GroupMode::Timeline, &[1.0, 1.0]);
        let after = wait_cue(&mut show, 1.0, ContinueMode::DoNotContinue);
        let mut e = engine_without_media();
        e.playhead = Some(kids[1]);
        e.go(&show);
        assert!(playing(&e, g) && playing(&e, kids[0]) && playing(&e, kids[1]));
        assert_eq!(e.playhead, Some(after));
    }

    #[test]
    fn an_empty_group_still_continues() {
        let mut show = Show::default();
        let (g, _) = group(&mut show, GroupMode::Playlist, &[]);
        show.cues[0].continue_mode = ContinueMode::AutoFollow;
        let after = wait_cue(&mut show, 1.0, ContinueMode::DoNotContinue);
        let mut e = engine_without_media();
        e.playhead = Some(g);
        e.go(&show);
        assert!(playing(&e, after));
    }

    /// A chain this long once nested a call per cue and ran out of stack
    /// (in a test's 2 MB at about 500 cues; Windows gives the main thread 1 MB).
    const LONG_CHAIN: usize = 3000;

    #[test]
    fn a_long_chain_of_auto_continues_starts_every_cue_in_order() {
        let mut show = Show::default();
        let ids: Vec<CueId> = (0..LONG_CHAIN)
            .map(|_| wait_cue(&mut show, 5.0, ContinueMode::AutoContinue))
            .collect();
        let mut e = engine_without_media();
        e.playhead = Some(ids[0]);
        e.go(&show);
        let started: Vec<CueId> = e.active.iter().map(|a| a.cue_id).collect();
        assert_eq!(started, ids);
        assert_eq!(e.playhead, None);
    }

    #[test]
    fn a_long_chain_of_auto_follows_that_fail_at_once_is_walked_to_its_end() {
        // Video cues with no ffmpeg fail as they start, and each follows on
        // to the next: a show whose media drive has gone, say.
        let mut show = Show::default();
        for _ in 0..LONG_CHAIN {
            let mut c = show.make_cue(CueType::Video, None, show.cues.len());
            c.continue_mode = ContinueMode::AutoFollow;
            show.cues.push(c);
        }
        let last = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        let mut e = engine_without_media();
        e.playhead = Some(show.cues[0].id);
        e.go(&show);
        assert!(playing(&e, last), "the wait at the end of the chain runs");
        assert_eq!(e.active.len(), 1);
    }

    #[test]
    fn a_fade_with_a_nonsense_time_is_instant_not_endless() {
        for bad in [f64::NAN, f64::INFINITY, -1.0] {
            let mut p = Param::new(0.0);
            p.ramp_to(1.0, bad, Curve::Linear);
            assert_eq!(p.value, 1.0, "{bad}");
            assert!(!p.ramping(), "{bad}");
        }
    }

    #[test]
    fn children_do_not_chain_on_their_own() {
        let mut show = Show::default();
        let (g, kids) = group(&mut show, GroupMode::Timeline, &[1.0, 1.0]);
        // Stale continue modes on children (e.g. a cue dragged in) are ignored.
        show.cues[1].continue_mode = ContinueMode::AutoFollow;
        show.cues[2].continue_mode = ContinueMode::AutoContinue;
        let mut e = engine_without_media();
        e.playhead = Some(g);
        e.go(&show);
        e.tick(&show, 0.01);
        assert!(playing(&e, kids[0]) && playing(&e, kids[1]));
        assert_eq!(e.active.len(), 3, "group and two children, nothing extra");
        e.tick(&show, 1.1);
        assert!(
            idle(&e, kids[0]) && idle(&e, kids[1]),
            "no child fired another"
        );
    }

    // ----- Arming ---------------------------------------------------------------

    fn disarm(show: &mut Show, id: CueId) {
        let i = show.cue_index(id).unwrap();
        show.cues[i].armed = false;
    }

    #[test]
    fn go_passes_over_a_disarmed_cue() {
        let mut show = Show::default();
        let a = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        let b = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        let c = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        disarm(&mut show, b);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        assert!(playing(&e, a) && idle(&e, b));
        assert_eq!(
            e.playhead,
            Some(c),
            "the playhead lands on the next armed cue"
        );
        e.go(&show);
        assert!(playing(&e, c) && idle(&e, b));
        assert_eq!(e.playhead, None);
    }

    #[test]
    fn go_on_a_disarmed_cue_fires_the_next_armed_one() {
        let mut show = Show::default();
        let a = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        let b = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        disarm(&mut show, a);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        assert!(idle(&e, a) && playing(&e, b));
    }

    #[test]
    fn go_with_nothing_armed_explains_and_stays_put() {
        let mut show = Show::default();
        let a = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        let b = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        disarm(&mut show, a);
        disarm(&mut show, b);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        assert!(!e.is_active());
        assert_eq!(e.playhead, Some(a));
        assert!(e.messages.back().unwrap().1.contains("disarmed"));
    }

    #[test]
    fn continues_pass_over_disarmed_cues() {
        // Auto-continue: GO fires a and c together; b is not fired.
        let mut show = Show::default();
        let a = wait_cue(&mut show, 5.0, ContinueMode::AutoContinue);
        let b = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        let c = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        disarm(&mut show, b);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        assert!(playing(&e, a) && idle(&e, b) && playing(&e, c));
        assert_eq!(e.playhead, None);

        // Auto-follow: c starts when a ends, skipping b.
        let mut show = Show::default();
        let a = wait_cue(&mut show, 1.0, ContinueMode::AutoFollow);
        let b = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        let c = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        disarm(&mut show, b);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        e.tick(&show, 1.1);
        assert!(idle(&e, a) && idle(&e, b) && playing(&e, c));
    }

    #[test]
    fn a_disarmed_cue_will_not_fire_even_when_asked() {
        let mut show = Show::default();
        let a = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        disarm(&mut show, a);
        let mut e = engine_without_media();
        e.fire(&show, a);
        assert!(!e.is_active());
        let msg = &e.messages.back().unwrap().1;
        assert!(msg.contains("disarmed"), "{msg}");
        // Arming it again lets it go.
        show.cues[0].armed = true;
        e.fire(&show, a);
        assert!(playing(&e, a));
    }

    #[test]
    fn groups_skip_disarmed_children_and_disarmed_groups_do_nothing() {
        // Timeline: only the armed children start.
        let mut show = Show::default();
        let (g, kids) = group(&mut show, GroupMode::Timeline, &[1.0, 5.0, 3.0]);
        disarm(&mut show, kids[1]);
        let mut e = engine_without_media();
        assert_eq!(
            e.cue_duration(&show, show.cue(g).unwrap()),
            Some(Some(3.0)),
            "a disarmed child doesn't lengthen the group"
        );
        e.playhead = Some(g);
        e.go(&show);
        assert!(playing(&e, kids[0]) && idle(&e, kids[1]) && playing(&e, kids[2]));

        // Playlist: the disarmed child is stepped over.
        let mut show = Show::default();
        let (g, kids) = group(&mut show, GroupMode::Playlist, &[1.0, 5.0, 3.0]);
        disarm(&mut show, kids[1]);
        let mut e = engine_without_media();
        e.playhead = Some(g);
        e.go(&show);
        e.tick(&show, 1.1);
        e.tick(&show, 0.01);
        assert!(idle(&e, kids[0]) && idle(&e, kids[1]) && playing(&e, kids[2]));

        // A disarmed group skips its children too, and GO moves past it.
        let mut show = Show::default();
        let (g, kids) = group(&mut show, GroupMode::Timeline, &[5.0, 5.0]);
        let after = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        disarm(&mut show, g);
        let mut e = engine_without_media();
        e.playhead = Some(g);
        e.go(&show);
        assert!(!playing(&e, g) && idle(&e, kids[0]) && idle(&e, kids[1]));
        assert!(playing(&e, after));
        // Firing one of its children directly is refused as well.
        e.fire(&show, kids[0]);
        assert!(idle(&e, kids[0]));
    }

    #[test]
    fn a_group_with_every_child_disarmed_still_continues() {
        let mut show = Show::default();
        let (g, kids) = group(&mut show, GroupMode::Playlist, &[5.0]);
        show.cues[0].continue_mode = ContinueMode::AutoFollow;
        let after = wait_cue(&mut show, 5.0, ContinueMode::DoNotContinue);
        disarm(&mut show, kids[0]);
        let mut e = engine_without_media();
        e.playhead = Some(g);
        e.go(&show);
        assert!(idle(&e, kids[0]));
        assert!(playing(&e, after));
    }

    // ----- Text cues ---------------------------------------------------------------

    fn text_cue(show: &mut Show, text: &str, transition: Transition) -> CueId {
        let mut c = show.make_cue(CueType::Text, None, show.cues.len());
        if let CueKind::Text(t) = &mut c.kind {
            t.text = text.into();
            t.media.transition = transition;
            t.media.fade_in = 0.0;
            t.media.fade_out = 0.0;
        }
        let id = c.id;
        show.cues.push(c);
        id
    }

    fn first_output(show: &Show) -> OutputId {
        show.outputs[0].id
    }

    /// Titles are drawn on a thread: wait until everything playing has its picture.
    fn drawn(e: &mut Engine, show: &Show) {
        run_until(e, show, "the text to be drawn", |e| {
            !e.active.is_empty() && e.active.iter().all(|a| a.started)
        });
    }

    #[test]
    fn a_text_cue_plays_as_a_full_output_layer_without_ffmpeg() {
        let mut show = Show::default();
        let t = text_cue(&mut show, "Hello", Transition::FadeIn);
        let out = first_output(&show);
        let mut e = engine_without_media();
        e.playhead = Some(t);
        e.go(&show);
        drawn(&mut e, &show);
        let layers = e.layers(out);
        assert_eq!(layers.len(), 1, "text should be on the output");
        let LayerSource::Image(img, _) = &layers[0].source else {
            panic!("text should present as an image");
        };
        assert_eq!((img.width, img.height), DEFAULT_OUTPUT_SIZE);
        assert!(img.data.chunks(4).any(|p| p[3] > 200), "nothing was drawn");
        assert_eq!(layers[0].fit, Fit::Stretch);
    }

    fn first_picture(e: &Engine, show: &Show) -> Vec<u8> {
        let layers = e.layers(first_output(show));
        let LayerSource::Image(img, _) = &layers[0].source else {
            panic!("text should present as an image");
        };
        img.data.to_vec()
    }

    #[test]
    fn a_timer_redraws_as_it_counts_and_a_plain_text_cue_does_not() {
        let mut show = Show::default();
        let t = text_cue(&mut show, "{time}", Transition::FadeIn);
        if let CueKind::Text(c) = &mut show.cues[0].kind {
            c.source = TextSource::Timer {
                total: 600.0,
                up: false,
                warn: 60.0,
            };
        }
        let mut e = engine_without_media();
        e.playhead = Some(t);
        e.go(&show);
        drawn(&mut e, &show);
        let before = first_picture(&e, &show);
        // A tenth of a second is still 10:00: nothing is redrawn.
        e.tick(&show, 0.1);
        run_for(&mut e, &show, 0.2);
        assert_eq!(first_picture(&e, &show), before);
        // Ninety seconds in it reads 8:30 (and the minute has changed).
        e.tick(&show, 90.0);
        run_until(&mut e, &show, "the new time to be drawn", |e| {
            first_picture(e, &show) != before
        });
        // The picture stays up while the next one is drawn: still one layer.
        assert_eq!(e.layers(first_output(&show)).len(), 1);

        let mut show = Show::default();
        let t = text_cue(&mut show, "static", Transition::FadeIn);
        let mut e = engine_without_media();
        e.playhead = Some(t);
        e.go(&show);
        drawn(&mut e, &show);
        let before = first_picture(&e, &show);
        e.tick(&show, 90.0);
        run_for(&mut e, &show, 0.2);
        assert_eq!(first_picture(&e, &show), before);
    }

    #[test]
    fn a_paused_timer_stands_still() {
        let mut show = Show::default();
        let t = text_cue(&mut show, "{time}", Transition::FadeIn);
        if let CueKind::Text(c) = &mut show.cues[0].kind {
            c.source = TextSource::Timer {
                total: 600.0,
                up: false,
                warn: 60.0,
            };
        }
        let mut e = engine_without_media();
        e.playhead = Some(t);
        e.go(&show);
        drawn(&mut e, &show);
        let before = first_picture(&e, &show);
        e.paused = true;
        e.tick(&show, 90.0);
        run_for(&mut e, &show, 0.2);
        assert_eq!(first_picture(&e, &show), before);
    }

    #[test]
    fn text_holds_for_its_time_then_ends() {
        let mut show = Show::default();
        let t = text_cue(&mut show, "Hi", Transition::FadeIn);
        if let CueKind::Text(c) = &mut show.cues[0].kind {
            c.media.end = Some(2.0);
        }
        let mut e = engine_without_media();
        assert_eq!(
            e.cue_duration(&show, &show.cues[0].clone()),
            Some(Some(2.0))
        );
        e.playhead = Some(t);
        e.go(&show);
        drawn(&mut e, &show);
        e.tick(&show, 1.0);
        assert!(playing(&e, t));
        e.tick(&show, 1.5);
        assert!(idle(&e, t));
        // With no hold time it stays until stopped.
        if let CueKind::Text(c) = &mut show.cues[0].kind {
            c.media.end = None;
        }
        assert_eq!(e.cue_duration(&show, &show.cues[0].clone()), Some(None));
        e.go_again(&show, t);
        drawn(&mut e, &show);
        e.tick(&show, 30.0);
        assert!(playing(&e, t));
    }

    #[test]
    fn text_layers_or_replaces_by_its_transition() {
        let out_layers = |show: &Show, e: &Engine| e.layers(first_output(show)).len();
        // A fade in leaves what is there showing; a cut replaces it.
        let mut show = Show::default();
        let a = text_cue(&mut show, "one", Transition::FadeIn);
        let b = text_cue(&mut show, "two", Transition::FadeIn);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        e.go(&show);
        drawn(&mut e, &show);
        assert!(playing(&e, a) && playing(&e, b));
        assert_eq!(out_layers(&show, &e), 2);

        let mut show = Show::default();
        let a = text_cue(&mut show, "one", Transition::FadeIn);
        let b = text_cue(&mut show, "two", Transition::Cut);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        drawn(&mut e, &show);
        e.go(&show);
        drawn(&mut e, &show);
        e.tick(&show, 0.1);
        assert!(idle(&e, a) && playing(&e, b));
        assert_eq!(out_layers(&show, &e), 1);
    }

    #[test]
    fn text_fades_with_its_own_fade_in() {
        let mut show = Show::default();
        let t = text_cue(&mut show, "Hi", Transition::FadeIn);
        if let CueKind::Text(c) = &mut show.cues[0].kind {
            c.media.fade_in = 2.0;
        }
        let out = first_output(&show);
        let mut e = engine_without_media();
        e.playhead = Some(t);
        e.go(&show);
        drawn(&mut e, &show);
        let early = e.layers(out)[0].opacity;
        e.tick(&show, 1.0);
        let mid = e.layers(out)[0].opacity;
        e.tick(&show, 2.0);
        let late = e.layers(out)[0].opacity;
        assert!(
            early < mid && mid < late && late > 0.99,
            "{early} {mid} {late}"
        );
    }

    #[test]
    fn a_preparation_that_failed_is_not_tried_again_every_tick() {
        let mut show = Show::default();
        // A camera cue with no camera chosen cannot be prepared.
        let c = show.make_cue(CueType::Camera, None, 0);
        let id = c.id;
        show.cues.push(c);
        let mut e = engine_without_media();
        e.ff = Some(Ffmpeg {
            ffmpeg: "no-such-ffmpeg".into(),
            ffprobe: "no-such-ffprobe".into(),
        });
        e.playhead = Some(id);
        e.tick(&show, 0.1);
        let (_, first) = e.failed_preps[&id].clone();
        std::thread::sleep(Duration::from_millis(20));
        e.tick(&show, 0.1);
        assert_eq!(e.failed_preps[&id].1, first, "it was not tried again");
        // Change what it would try and it is tried at once.
        if let CueKind::Camera(c) = &mut show.cues[0].kind {
            c.fps += 1;
        }
        e.tick(&show, 0.1);
        assert_ne!(e.failed_preps[&id].1, first);
        // Once the playhead moves on it is forgotten.
        e.playhead = None;
        e.tick(&show, 0.1);
        assert!(e.failed_preps.is_empty());
    }

    #[test]
    fn text_is_not_preloaded_as_a_file() {
        let mut show = Show::default();
        let t = text_cue(&mut show, "Hi", Transition::FadeIn);
        let mut e = engine_without_media();
        e.playhead = Some(t);
        e.tick(&show, 0.1);
        assert!(!e.is_prepared(t));
        assert!(e.messages.is_empty());
    }

    // ----- Transitions, driven with real ffmpeg on a still image -------------

    /// An engine with ffmpeg and the test image, or None to skip.
    fn engine_with_image() -> Option<(Engine, std::path::PathBuf)> {
        let (ff, img) = crate::media::test_media("color_red.png")?;
        let mut e = engine_without_media();
        e.ff = Some(ff);
        Some((e, img))
    }

    fn image_cue(show: &mut Show, img: &Path, t: Transition, time: f64) -> CueId {
        let mut c = show.make_cue(CueType::Image, Some(img.to_path_buf()), show.cues.len());
        let m = c.kind.media_mut().unwrap();
        m.transition = t;
        m.fade_in = time;
        m.fade_out = 1.0;
        let id = c.id;
        show.cues.push(c);
        id
    }

    /// (cue id or None for a matte, matte colour, opacity) for each layer, bottom to top.
    fn stack(e: &Engine, out: OutputId) -> Vec<(Option<CueId>, Option<[u8; 4]>, f32)> {
        e.layers(out)
            .iter()
            .map(|l| {
                let a = e.active.iter().find(|a| a.instance == l.instance).unwrap();
                match l.source {
                    LayerSource::Solid(c) => (None, Some(c), l.opacity),
                    _ => (Some(a.cue_id), None, l.opacity),
                }
            })
            .collect()
    }

    /// Tick in real time (decoders run on threads) until `cond` holds.
    fn run_until(e: &mut Engine, show: &Show, what: &str, cond: impl FnMut(&Engine) -> bool) {
        run_until_within(e, show, what, 10, cond);
    }

    /// `run_until`, for something that takes real time (a sound that plays
    /// for several seconds) on a slow machine.
    fn run_until_within(
        e: &mut Engine,
        show: &Show,
        what: &str,
        secs: u64,
        mut cond: impl FnMut(&Engine) -> bool,
    ) {
        let t0 = Instant::now();
        let mut last = Instant::now();
        while !cond(e) {
            assert!(
                t0.elapsed() < Duration::from_secs(secs),
                "timed out waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(5));
            let now = Instant::now();
            e.tick(show, now.duration_since(last).as_secs_f64());
            last = now;
        }
    }

    fn run_for(e: &mut Engine, show: &Show, secs: f64) {
        let t0 = Instant::now();
        run_until(e, show, "time", |_| t0.elapsed().as_secs_f64() >= secs);
    }

    #[test]
    fn built_in_transitions() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let a = image_cue(&mut show, &img, Transition::Cut, 0.0);
        let b = image_cue(&mut show, &img, Transition::DipToWhite, 1.0);
        let c = image_cue(&mut show, &img, Transition::Crossfade, 0.6);
        let d = image_cue(&mut show, &img, Transition::Cut, 0.0);
        e.playhead = Some(a);

        // Cut: straight to full opacity.
        e.go(&show);
        run_until(&mut e, &show, "A on screen", |e| stack(e, out).len() == 1);
        assert_eq!(stack(&e, out), vec![(Some(a), None, 1.0)]);

        // Dip to white: the white matte fades up over A...
        e.go(&show);
        run_for(&mut e, &show, 0.25);
        let s = stack(&e, out);
        assert_eq!(s.len(), 2, "{s:?}");
        assert_eq!(s[0].0, Some(a));
        assert_eq!(s[1].1, Some([255, 255, 255, 255]));
        assert!(s[1].2 > 0.05 && s[1].2 < 0.95, "matte mid-fade: {s:?}");
        // ...then B replaces A underneath and the matte fades away.
        run_until(&mut e, &show, "B under matte", |e| {
            stack(e, out).first().map(|l| l.0) == Some(Some(b))
        });
        let s = stack(&e, out);
        assert!(s.iter().all(|l| l.0 != Some(a)), "A gone: {s:?}");
        run_until(&mut e, &show, "dip finished", |e| stack(e, out).len() == 1);
        assert_eq!(stack(&e, out), vec![(Some(b), None, 1.0)]);

        // Crossfade: C fades in over B while B fades out, then B is gone.
        e.go(&show);
        run_until(&mut e, &show, "C on screen", |e| stack(e, out).len() == 2);
        run_for(&mut e, &show, 0.3);
        let s = stack(&e, out);
        assert_eq!((s[0].0, s[1].0), (Some(b), Some(c)), "{s:?}");
        assert!(
            s[0].2 < 1.0 && s[1].2 > 0.0 && s[1].2 < 1.0,
            "mid crossfade: {s:?}"
        );
        run_until(&mut e, &show, "crossfade finished", |e| {
            stack(e, out).len() == 1
        });
        assert_eq!(stack(&e, out), vec![(Some(c), None, 1.0)]);

        // Cut replaces instantly once D's frame is ready.
        e.go(&show);
        run_until(&mut e, &show, "D on screen", |e| {
            stack(e, out).iter().any(|l| l.0 == Some(d))
        });
        assert_eq!(stack(&e, out), vec![(Some(d), None, 1.0)]);

        // Built-in fade-out (1 s) on demand.
        e.fade_out_cue(&show, d);
        run_for(&mut e, &show, 0.5);
        let s = stack(&e, out);
        assert!(
            s.len() == 1 && s[0].2 > 0.1 && s[0].2 < 0.9,
            "fading: {s:?}"
        );
        run_until(&mut e, &show, "D faded out", |e| stack(e, out).is_empty());
    }

    #[test]
    fn dip_to_black_from_empty_output() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let a = image_cue(&mut show, &img, Transition::DipToBlack, 0.4);
        e.playhead = Some(a);
        e.go(&show);
        let s = stack(&e, out);
        assert_eq!(s, vec![(None, Some([0, 0, 0, 255]), 0.0)]);
        run_until(&mut e, &show, "dip finished", |e| {
            stack(e, out) == vec![(Some(a), None, 1.0)]
        });
    }

    #[test]
    fn stop_cue_uses_each_cues_own_fade() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let a = image_cue(&mut show, &img, Transition::Cut, 0.0);
        let stop = show.make_cue(CueType::Stop, None, 1);
        show.cues.push(stop);
        e.playhead = Some(a);
        e.go(&show);
        run_until(&mut e, &show, "A on screen", |e| stack(e, out).len() == 1);
        e.go(&show); // Stop all, own fades (A fades over 1 s)
        run_for(&mut e, &show, 0.4);
        let s = stack(&e, out);
        assert!(s.len() == 1 && s[0].2 < 1.0 && s[0].2 > 0.0, "{s:?}");
        run_until(&mut e, &show, "stopped", |e| !e.is_active());
    }

    #[test]
    fn fired_cues_stay_preloaded_through_pre_wait_and_dip() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let a = image_cue(&mut show, &img, Transition::DipToBlack, 1.0);
        let b = image_cue(&mut show, &img, Transition::Cut, 0.0);
        show.cues[1].pre_wait = 1.0;
        e.playhead = Some(a);
        run_until(&mut e, &show, "A preloaded", |e| e.is_prepared(a));
        e.go(&show);
        run_for(&mut e, &show, 0.2);
        assert!(
            e.is_prepared(a),
            "dip target must stay preloaded until its midpoint"
        );
        run_until(&mut e, &show, "B preloaded", |e| e.is_prepared(b));
        e.go(&show);
        run_for(&mut e, &show, 0.3);
        assert!(e.is_prepared(b), "pre-wait cue must stay preloaded");
    }

    /// A group of `n` pictures to one display, each with `transition`.
    fn picture_group(
        show: &mut Show,
        img: &Path,
        mode: GroupMode,
        transition: Transition,
        n: usize,
    ) -> (CueId, Vec<CueId>) {
        let mut g = show.make_cue(CueType::Group, None, show.cues.len());
        if let CueKind::Group(gc) = &mut g.kind {
            gc.mode = mode;
        }
        let gid = g.id;
        show.cues.push(g);
        let mut kids = Vec::new();
        for _ in 0..n {
            let k = image_cue(show, img, transition, 0.2);
            let i = show.cue_index(k).unwrap();
            show.cues[i].parent = Some(gid);
            kids.push(k);
        }
        (gid, kids)
    }

    #[test]
    fn pictures_a_group_starts_together_stay_on_screen_together_cut_or_crossfaded() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        // (A dip to black or white is not covered: each child of the group dips by itself.)
        for transition in [Transition::Crossfade, Transition::Cut] {
            let mut show = Show::default();
            let out = show.outputs[0].id;
            let (gid, kids) = picture_group(&mut show, &img, GroupMode::Timeline, transition, 3);
            // Something else on the display first: the group's pictures still replace that.
            let before = image_cue(&mut show, &img, Transition::Cut, 0.0);
            e.stop_all(0.0);
            e.playhead = Some(before);
            e.go(&show);
            run_until(&mut e, &show, "the first picture", |e| {
                stack(e, out).len() == 1
            });
            e.fire(&show, gid);
            run_until(&mut e, &show, "the three pictures", |e| {
                kids.iter()
                    .all(|k| stack(e, out).iter().any(|l| l.0 == Some(*k)))
            });
            run_for(&mut e, &show, 0.6);
            let s = stack(&e, out);
            assert!(
                kids.iter().all(|k| s.iter().any(|l| l.0 == Some(*k))),
                "{transition:?}: {s:?}"
            );
            assert!(
                s.iter().all(|l| l.0 != Some(before)),
                "{transition:?}: the earlier picture is replaced: {s:?}"
            );
            assert!(
                s.iter()
                    .filter(|l| l.0.is_some_and(|c| kids.contains(&c)))
                    .all(|l| l.2 > 0.99)
            );
        }
    }

    #[test]
    fn a_picture_replaces_only_what_is_on_its_own_layer_and_a_higher_layer_is_on_top() {
        if engine_with_image().is_none() {
            return;
        }
        for transition in [Transition::Cut, Transition::Crossfade] {
            let (mut e, img) = engine_with_image().unwrap();
            let mut show = Show::default();
            let out = show.outputs[0].id;
            // Layers 5, -2 and 0 (listed in that order), then a second cue on layer 0.
            let mut ids = Vec::new();
            for layer in [5, -2, 0, 0] {
                let c = image_cue(&mut show, &img, transition, 0.1);
                let i = show.cue_index(c).unwrap();
                show.cues[i].kind.media_mut().unwrap().layer = layer;
                ids.push(c);
            }
            let on_screen = |e: &Engine| {
                stack(e, out)
                    .iter()
                    .filter(|l| l.2 > 0.99)
                    .map(|l| l.0.unwrap())
                    .collect::<Vec<_>>()
            };
            for (n, &c) in ids[..3].iter().enumerate() {
                e.fire(&show, c);
                run_until(&mut e, &show, "on screen", |e| on_screen(e).len() == n + 1);
            }
            run_for(&mut e, &show, 0.4);
            // Bottom to top: layer -2, 0, 5, whatever order they started in.
            assert_eq!(
                on_screen(&e),
                vec![ids[1], ids[2], ids[0]],
                "{transition:?}"
            );
            // Another cue on layer 0 takes the place of the one there, and only that.
            e.fire(&show, ids[3]);
            run_until(&mut e, &show, "replaced", |e| {
                on_screen(e).contains(&ids[3]) && !on_screen(e).contains(&ids[2])
            });
            run_for(&mut e, &show, 0.4);
            assert_eq!(
                on_screen(&e),
                vec![ids[1], ids[3], ids[0]],
                "{transition:?}: the other layers stay and the order holds"
            );
        }
    }

    #[test]
    fn a_show_from_before_layers_were_kept_apart_replaces_everything_as_it_did() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        for transition in [Transition::Cut, Transition::Crossfade] {
            // As a 0.18.0 file loads: no `own_layers`.
            let mut show = Show {
                own_layers: false,
                ..Show::default()
            };
            let out = show.outputs[0].id;
            // A title on layer 1, then a picture on layer 0 that cuts or crossfades in.
            let title = image_cue(&mut show, &img, Transition::FadeIn, 0.1);
            let i = show.cue_index(title).unwrap();
            show.cues[i].kind.media_mut().unwrap().layer = 1;
            let picture = image_cue(&mut show, &img, transition, 0.1);
            e.fire(&show, title);
            run_until(&mut e, &show, "the title", |e| {
                stack(e, out).iter().any(|l| l.0 == Some(title))
            });
            e.fire(&show, picture);
            run_until(&mut e, &show, "the title to go", |e| {
                let s = stack(e, out);
                s.iter().any(|l| l.0 == Some(picture)) && !s.iter().any(|l| l.0 == Some(title))
            });
            e.stop_all(0.0);
        }
        // The children of a "start all together" group replace each other too.
        let mut show = Show {
            own_layers: false,
            ..Show::default()
        };
        let out = show.outputs[0].id;
        let (gid, _) = picture_group(&mut show, &img, GroupMode::Timeline, Transition::Cut, 2);
        e.fire(&show, gid);
        run_until(&mut e, &show, "one child left", |e| {
            stack(e, out).len() == 1
        });
        run_for(&mut e, &show, 0.4);
        assert_eq!(stack(&e, out).len(), 1, "they replaced each other");
    }

    #[test]
    fn a_cut_whose_cue_has_already_gone_does_not_clear_the_display() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let show = {
            let mut show = Show {
                own_layers: false,
                ..Show::default()
            };
            image_cue(&mut show, &img, Transition::Cut, 0.0);
            show
        };
        let out = show.outputs[0].id;
        e.fire(&show, show.cues[0].id);
        run_until(&mut e, &show, "the picture", |e| stack(e, out).len() == 1);
        // Two cuts on one tick: the first replaced the second's cue, and then the
        // second's entry runs with its cue gone.
        let gone = e.next_instance + 100;
        e.apply_entry(gone, EntryAction::Cut);
        e.apply_entry(
            gone,
            EntryAction::Crossfade {
                time: 0.5,
                curve: Curve::default(),
            },
        );
        assert_eq!(stack(&e, out).len(), 1, "the display was cleared");
    }

    #[test]
    fn a_child_fired_on_its_own_while_its_group_plays_replaces_its_earlier_run() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let (gid, kids) = picture_group(&mut show, &img, GroupMode::Timeline, Transition::Cut, 2);
        e.fire(&show, gid);
        run_until(&mut e, &show, "both", |e| stack(e, out).len() == 2);
        // GO on one child again (a hotkey, OSC): it takes the place of what is on
        // its layer, its own earlier run included, rather than piling a copy on.
        e.fire(&show, kids[0]);
        run_until(&mut e, &show, "one left", |e| {
            e.active.iter().filter(|a| a.cue_id == kids[0]).count() == 1 && stack(e, out).len() == 1
        });
    }

    #[test]
    fn a_layer_changed_while_a_cue_plays_moves_it_at_once() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let a = image_cue(&mut show, &img, Transition::Cut, 0.0);
        let b = image_cue(&mut show, &img, Transition::Cut, 0.0);
        for (n, id) in [a, b].into_iter().enumerate() {
            let i = show.cue_index(id).unwrap();
            show.cues[i].kind.media_mut().unwrap().layer = n as i32;
            e.fire(&show, id);
            run_until(&mut e, &show, "on screen", |e| stack(e, out).len() == n + 1);
        }
        let order = |e: &Engine| {
            stack(e, out)
                .iter()
                .map(|l| l.0.unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(order(&e), vec![a, b], "b is on layer 1, over a");
        // Layer -1 for b, in the show only: the playing cue goes under a without a refire.
        let i = show.cue_index(b).unwrap();
        show.cues[i].kind.media_mut().unwrap().layer = -1;
        e.tick(&show, 0.02);
        assert_eq!(order(&e), vec![b, a]);
        let i = show.cue_index(b).unwrap();
        show.cues[i].kind.media_mut().unwrap().layer = 7;
        e.tick(&show, 0.02);
        assert_eq!(order(&e), vec![a, b]);
    }

    #[test]
    fn the_items_of_a_group_crossfade_into_each_other_and_do_not_dip_to_black() {
        let Some((ff, clip)) = crate::media::test_media("smpte_8s.mp4") else {
            return;
        };
        let mut e = engine_without_media();
        e.ff = Some(ff);
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let mut g = show.make_cue(CueType::Group, None, 0);
        if let CueKind::Group(gc) = &mut g.kind {
            gc.mode = GroupMode::Playlist;
        }
        let gid = g.id;
        show.cues.push(g);
        let mut kids = Vec::new();
        for _ in 0..2 {
            let mut c = show.make_cue(CueType::Video, Some(clip.clone()), show.cues.len());
            c.parent = Some(gid);
            let m = c.kind.media_mut().unwrap();
            m.end = Some(2.5);
            m.transition = Transition::Crossfade;
            m.fade_in = 1.0;
            m.fade_out = 1.0;
            kids.push(c.id);
            show.cues.push(c);
        }
        e.fire(&show, gid);
        // Watch the picture until the second one has finished: the opacities
        // of what is on screen add up to about 1 once the first is in.
        let mut worst = f32::MAX;
        let mut both = false;
        let mut seen_second = false;
        let mut armed = false;
        let t0 = Instant::now();
        let mut last = Instant::now();
        while t0.elapsed().as_secs_f64() < 9.0 {
            std::thread::sleep(Duration::from_millis(10));
            let now = Instant::now();
            e.tick(&show, now.duration_since(last).as_secs_f64());
            last = now;
            let s = stack(&e, out);
            let total: f32 = s.iter().map(|l| l.2).sum();
            let on = |k: CueId| s.iter().any(|l| l.0 == Some(k));
            both |= on(kids[0]) && on(kids[1]);
            seen_second |= on(kids[1]);
            // From when the first is fully up until it has gone: nothing dips.
            armed |= total >= 0.99;
            if armed && on(kids[0]) {
                worst = worst.min(total);
            }
            if seen_second && !on(kids[1]) && !on(kids[0]) {
                break;
            }
        }
        assert!(both, "the two are on screen together while they cross");
        // (A slow start of the second clip on a busy computer can make a short dip.)
        assert!(worst > 0.7, "the picture dipped: {worst}");
    }

    #[test]
    fn a_shape_cue_is_drawn_at_the_displays_size_in_its_colour_and_layer() {
        let mut e = engine_without_media();
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let mut cues = Vec::new();
        for (shape, layer, color) in [
            (ShapeKind::Circle, 0, [10, 200, 30, 255]),
            (ShapeKind::Square, 3, [250, 0, 0, 255]),
        ] {
            let mut c = show.make_cue(CueType::Shape, None, show.cues.len());
            if let CueKind::Shape(s) = &mut c.kind {
                s.shape = shape;
                s.color = color;
                s.media.layer = layer;
                s.media.transition = Transition::Cut;
                s.media.output = Some(out);
            }
            cues.push(c.id);
            show.cues.push(c);
        }
        let size = e.output_size(Some(out));
        for (n, id) in cues.iter().enumerate() {
            e.fire(&show, *id);
            run_until(&mut e, &show, "the shape", |e| {
                e.layers(out)
                    .iter()
                    .filter(|l| matches!(l.source, LayerSource::Image(..)))
                    .count()
                    == n + 1
            });
        }
        run_for(&mut e, &show, 0.2);
        let layers = e.layers(out);
        assert_eq!(layers.len(), 2, "a cut on another layer leaves the first");
        let colours: Vec<[u8; 4]> = layers
            .iter()
            .map(|l| match l.source {
                LayerSource::Image(img, _) => {
                    assert_eq!((img.width, img.height), (size.0.max(2), size.1.max(2)));
                    let i = (((img.height / 2) * img.width + img.width / 2) * 4) as usize;
                    [
                        img.data[i],
                        img.data[i + 1],
                        img.data[i + 2],
                        img.data[i + 3],
                    ]
                }
                _ => panic!("a picture"),
            })
            .collect();
        // Bottom to top: the circle on layer 0, then the square on layer 3.
        assert_eq!(colours, vec![[10, 200, 30, 255], [250, 0, 0, 255]]);
    }

    #[test]
    fn a_shape_or_text_that_is_playing_follows_every_change_made_to_its_cue() {
        let mut e = engine_without_media();
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let mut shape = show.make_cue(CueType::Shape, None, 0);
        if let CueKind::Shape(s) = &mut shape.kind {
            s.media.transition = Transition::Cut;
            s.media.output = Some(out);
            s.color = [255, 0, 0, 255];
        }
        let sid = shape.id;
        show.cues.push(shape);
        let mut text = show.make_cue(CueType::Text, None, 0);
        if let CueKind::Text(t) = &mut text.kind {
            t.media.transition = Transition::Cut;
            t.media.output = Some(out);
            t.media.layer = 1;
            t.text = "Hello".into();
        }
        let tid = text.id;
        show.cues.push(text);
        for id in [sid, tid] {
            e.fire(&show, id);
        }
        run_until(&mut e, &show, "both up", |e| e.layers(out).len() == 2);
        // What each picture holds: the pixels with something in them, and the
        // colour in the middle.
        let ink = |e: &Engine, layer: usize| -> (usize, [u8; 4], u64, Fit, XformScale) {
            let l = &e.layers(out)[layer];
            let LayerSource::Image(img, version) = l.source else {
                panic!("a picture");
            };
            let i = (((img.height / 2) * img.width + img.width / 2) * 4) as usize;
            (
                img.data.chunks(4).filter(|p| p[3] > 127).count(),
                [
                    img.data[i],
                    img.data[i + 1],
                    img.data[i + 2],
                    img.data[i + 3],
                ],
                version,
                l.fit,
                l.transform.scale_x,
            )
        };
        type XformScale = f32;
        // Wait for a change to reach the picture.
        fn settle(e: &mut Engine, show: &Show, out: OutputId, layer: usize, from: u64) {
            run_until(
                e,
                show,
                "a new picture",
                |e| matches!(e.layers(out)[layer].source, LayerSource::Image(_, v) if v > from),
            );
        }
        let (area0, colour0, v0, _, scale0) = ink(&e, 0);
        assert_eq!(colour0, [255, 0, 0, 255]);
        assert_eq!(scale0, 1.0);
        // The scale and position of the geometry follow at once.
        let i = show.cue_index(sid).unwrap();
        show.cues[i].kind.media_mut().unwrap().transform.scale_x = 2.0;
        e.tick(&show, 0.02);
        assert_eq!(ink(&e, 0).4, 2.0);
        // The size, the colour and the shape are drawn again.
        if let CueKind::Shape(s) = &mut show.cues[i].kind {
            s.height = 0.8;
            s.color = [0, 0, 255, 255];
        }
        settle(&mut e, &show, out, 0, v0);
        let (area1, colour1, v1, _, _) = ink(&e, 0);
        assert!(area1 > area0 * 3, "{area1} is not much bigger than {area0}");
        assert_eq!(colour1, [0, 0, 255, 255]);
        if let CueKind::Shape(s) = &mut show.cues[i].kind {
            s.shape = ShapeKind::Circle;
        }
        settle(&mut e, &show, out, 0, v1);
        let (area2, _, v2, _, _) = ink(&e, 0);
        assert!(
            area2 < area1,
            "a circle is less than its square: {area2} {area1}"
        );
        // Nothing is drawn again when nothing it is drawn from changed.
        show.cues[i].kind.media_mut().unwrap().opacity = 0.5;
        run_for(&mut e, &show, 0.3);
        assert_eq!(ink(&e, 0).2, v2);
        // The words and the size of typed text.
        let (areat, _, vt, _, _) = ink(&e, 1);
        let ti = show.cue_index(tid).unwrap();
        if let CueKind::Text(t) = &mut show.cues[ti].kind {
            t.size = 0.2;
        }
        settle(&mut e, &show, out, 1, vt);
        let (areat2, _, vt2, _, _) = ink(&e, 1);
        assert!(areat2 > areat * 2, "bigger letters: {areat2} vs {areat}");
        if let CueKind::Text(t) = &mut show.cues[ti].kind {
            t.text = "Hello there, all of you".into();
        }
        settle(&mut e, &show, out, 1, vt2);
        assert!(ink(&e, 1).0 > areat2);
        // The layer, as before.
        show.cues[ti].kind.media_mut().unwrap().layer = -4;
        e.tick(&show, 0.02);
        assert!(matches!(e.layers(out)[0].source, LayerSource::Image(..)));
        let order: Vec<CueId> = stack(&e, out).iter().map(|l| l.0.unwrap()).collect();
        assert_eq!(order, vec![tid, sid]);
    }

    #[test]
    fn a_picture_follows_its_fit_and_hold_time_and_display_while_it_plays() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let second = show.add_display();
        let c = image_cue(&mut show, &img, Transition::Cut, 0.0);
        e.fire(&show, c);
        run_until(&mut e, &show, "on screen", |e| e.layers(out).len() == 1);
        let i = show.cue_index(c).unwrap();
        let fit_before = e.layers(out)[0].fit;
        let other_fit = if fit_before == Fit::Cover {
            Fit::Stretch
        } else {
            Fit::Cover
        };
        show.cues[i].kind.media_mut().unwrap().fit = other_fit;
        e.tick(&show, 0.02);
        assert_eq!(e.layers(out)[0].fit, other_fit);
        // Moved to another display.
        show.cues[i].kind.media_mut().unwrap().output = Some(second);
        e.tick(&show, 0.02);
        assert!(e.layers(out).is_empty());
        assert_eq!(e.layers(second).len(), 1);
        // A hold time set while it is up ends it.
        show.cues[i].kind.media_mut().unwrap().end = Some(0.3);
        run_until(&mut e, &show, "it to end", |e| e.layers(second).is_empty());
    }

    #[test]
    fn crossfades_in_a_play_in_order_group_overlap_and_the_group_keeps_its_length() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        // Three pictures held 1.2 s each, each crossfading in over 0.4 s.
        let (gid, kids) = picture_group(
            &mut show,
            &img,
            GroupMode::Playlist,
            Transition::Crossfade,
            3,
        );
        for &k in &kids {
            let i = show.cue_index(k).unwrap();
            let m = show.cues[i].kind.media_mut().unwrap();
            m.end = Some(1.2);
            m.fade_in = 0.4;
            m.fade_out = 0.4;
        }
        let gcue = show.cue(gid).unwrap().clone();
        let shown = e.cue_duration(&show, &gcue).flatten().unwrap();
        assert!((shown - 3.6).abs() < 1e-9, "the length shown: {shown}");
        e.fire(&show, gid);
        let t0 = Instant::now();
        let mut starts = [None::<f64>; 3];
        let mut overlapped = false;
        run_until_within(&mut e, &show, "the group to end", 15, |e| {
            let now = t0.elapsed().as_secs_f64();
            let s = stack(e, out);
            for (n, &k) in kids.iter().enumerate() {
                if starts[n].is_none() && s.iter().any(|l| l.0 == Some(k)) {
                    starts[n] = Some(now);
                }
            }
            overlapped |= s.len() >= 2;
            !e.active.iter().any(|a| a.cue_id == gid)
        });
        let ended = t0.elapsed().as_secs_f64();
        assert!(overlapped, "the pictures crossfade over each other");
        let starts = starts.map(|s| s.expect("every picture was shown"));
        // Each starts one crossfade before the one ahead of it ends (1.2 s in,
        // less 0.4 s), and is held 0.4 s longer, so the group still lasts 3.6 s
        // and not 2.8 s. (Generous margins: the ticks are real time.)
        assert!((starts[1] - starts[0] - 0.8).abs() < 0.25, "{starts:?}");
        assert!((starts[2] - starts[1] - 1.2).abs() < 0.25, "{starts:?}");
        assert!((ended - 3.6).abs() < 0.5, "the group ended at {ended:.2} s");
    }

    #[test]
    fn a_crossfade_into_a_video_shortens_its_group_and_a_waiting_child_does_not_crossfade() {
        let mut e = engine_without_media();
        let mut show = Show::default();
        let mut g = show.make_cue(CueType::Group, None, 0);
        if let CueKind::Group(gc) = &mut g.kind {
            gc.mode = GroupMode::Playlist;
        }
        let gid = g.id;
        show.cues.push(g);
        let mut kids = Vec::new();
        for ty in [CueType::Video, CueType::Video, CueType::Image] {
            let mut c = show.make_cue(ty, None, show.cues.len());
            c.parent = Some(gid);
            let m = c.kind.media_mut().unwrap();
            m.end = Some(3.0);
            m.transition = Transition::Crossfade;
            m.fade_in = 1.0;
            kids.push(c.id);
            show.cues.push(c);
        }
        let length = |e: &mut Engine, show: &Show| {
            let g = show.cue(gid).unwrap().clone();
            e.cue_duration(show, &g)
        };
        // 3 + 3 + 3, less the crossfade into the second video (the picture is
        // held longer to make up for its own).
        assert_eq!(length(&mut e, &show), Some(Some(8.0)));
        // A child with its own wait comes in after it: nothing overlaps there.
        let i = show.cue_index(kids[1]).unwrap();
        show.cues[i].pre_wait = 0.5;
        assert_eq!(crossfade_into_next(&show, show.cue(kids[0]).unwrap()), None);
        assert_eq!(length(&mut e, &show), Some(Some(9.5)));
    }

    #[test]
    fn a_cue_skips_its_own_fade_out_only_for_a_crossfade_that_will_fade_it() {
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let other = show.add_display();
        let mut g = show.make_cue(CueType::Group, None, 0);
        if let CueKind::Group(gc) = &mut g.kind {
            gc.mode = GroupMode::Playlist;
        }
        let gid = g.id;
        show.cues.push(g);
        let add = |show: &mut Show, ty: CueType, output: OutputId, layer: i32, fade: f64| {
            let mut c = show.make_cue(ty, None, show.cues.len());
            c.parent = Some(gid);
            let m = c.kind.media_mut().unwrap();
            m.output = Some(output);
            m.layer = layer;
            m.transition = Transition::Crossfade;
            m.fade_in = fade;
            let id = c.id;
            show.cues.push(c);
            id
        };
        let video = add(&mut show, CueType::Video, out, 0, 1.0);
        let next = add(&mut show, CueType::Video, out, 0, 1.0);
        let at = |show: &Show, id: CueId| crossfade_into_next(show, show.cue(id).unwrap());
        assert_eq!(
            at(&show, video),
            Some((next, 1.0)),
            "the same display and layer"
        );
        // Another layer or display: the next crossfade does not touch it.
        let i = show.cue_index(next).unwrap();
        show.cues[i].kind.media_mut().unwrap().layer = 2;
        assert_eq!(at(&show, video), None);
        show.cues[i].kind.media_mut().unwrap().layer = 0;
        show.cues[i].kind.media_mut().unwrap().output = Some(other);
        assert_eq!(at(&show, video), None);
        show.cues[i].kind.media_mut().unwrap().output = Some(out);
        // A sound is not faded by a picture's crossfade, and no fade-in time, no crossfade.
        let mut s2 = show.clone();
        let sound = add(&mut s2, CueType::Audio, out, 0, 0.0);
        let after = add(&mut s2, CueType::Video, out, 0, 1.0);
        assert_eq!(at(&s2, sound), None);
        let _ = after;
        show.cues[i].kind.media_mut().unwrap().fade_in = 0.0;
        assert_eq!(at(&show, video), None);
        show.cues[i].kind.media_mut().unwrap().fade_in = 1.0;
        show.cues[i].kind.media_mut().unwrap().transition = Transition::Cut;
        assert_eq!(at(&show, video), None);
        // The last child has nothing after it.
        assert_eq!(at(&show, next), None);
    }

    #[test]
    fn a_group_fired_again_replaces_its_own_earlier_run_and_a_child_with_a_pre_wait_replaces() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let (gid, kids) = picture_group(&mut show, &img, GroupMode::Timeline, Transition::Cut, 2);
        e.fire(&show, gid);
        run_until(&mut e, &show, "both", |e| stack(e, out).len() == 2);
        // Fired again while the first run is up: the new pictures take their place.
        e.fire(&show, gid);
        run_until(&mut e, &show, "the run replaced", |e| {
            let s = stack(e, out);
            s.len() == 2 && e.active.iter().filter(|a| kids.contains(&a.cue_id)).count() == 2
        });
        run_for(&mut e, &show, 0.4);
        assert_eq!(stack(&e, out).len(), 2, "not four");
        // A child that waits its own time comes in on its own and replaces the others.
        e.stop_all(0.0);
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let (gid, kids) = picture_group(&mut show, &img, GroupMode::Timeline, Transition::Cut, 2);
        let late = show.cue_index(kids[1]).unwrap();
        show.cues[late].pre_wait = 0.4;
        e.fire(&show, gid);
        run_until(&mut e, &show, "the first", |e| stack(e, out).len() == 1);
        run_until(&mut e, &show, "the second takes over", |e| {
            let s = stack(e, out);
            s.len() == 1 && s[0].0 == Some(kids[1])
        });
    }

    #[test]
    fn the_children_of_the_group_that_follows_are_preloaded_with_it() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        // A cue that hands over to a group of six pictures that start together.
        let first = image_cue(&mut show, &img, Transition::Cut, 0.0);
        show.cues[0].continue_mode = ContinueMode::AutoFollow;
        let mut g = show.make_cue(CueType::Group, None, show.cues.len());
        if let CueKind::Group(gc) = &mut g.kind {
            gc.mode = GroupMode::Timeline;
        }
        let gid = g.id;
        show.cues.push(g);
        let mut kids = Vec::new();
        for _ in 0..6 {
            let k = image_cue(&mut show, &img, Transition::FadeIn, 0.5);
            let i = show.cue_index(k).unwrap();
            show.cues[i].parent = Some(gid);
            kids.push(k);
        }
        e.playhead = Some(first);
        e.go(&show);
        run_until(&mut e, &show, "the group's children preloaded", |e| {
            kids.iter().all(|k| e.is_prepared(*k))
        });
    }

    // ----- Camera cues, using the built-in test picture as the "camera" ------------

    fn camera_cue(show: &mut Show, device: &str) -> CueId {
        let mut c = show.make_cue(CueType::Camera, None, show.cues.len());
        if let CueKind::Camera(cam) = &mut c.kind {
            cam.device = device.into();
            cam.width = 320;
            cam.height = 180;
            cam.media.transition = Transition::Cut;
            cam.media.fade_in = 0.0;
            cam.media.fade_out = 0.0;
        }
        let id = c.id;
        show.cues.push(c);
        id
    }

    fn shown_frames(e: &Engine, id: CueId) -> u64 {
        e.active
            .iter()
            .find(|a| a.cue_id == id)
            .and_then(|a| match &a.kind {
                ActiveKind::Video(v) => Some(v.player.serial),
                _ => None,
            })
            .unwrap_or(0)
    }

    #[test]
    fn a_camera_cue_shows_a_live_picture_and_stops_when_asked() {
        let Some((mut e, _)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let cam = camera_cue(&mut show, TEST_PATTERN_DEVICE);
        e.playhead = Some(cam);
        e.go(&show);
        run_until(&mut e, &show, "camera on screen", |e| {
            stack(e, out).len() == 1
        });
        assert_eq!(stack(&e, out), vec![(Some(cam), None, 1.0)]);
        // Live: no length, and new pictures keep arriving.
        assert_eq!(e.active[0].duration, None);
        let first = shown_frames(&e, cam);
        run_for(&mut e, &show, 0.6);
        assert!(shown_frames(&e, cam) >= first + 8, "picture is not moving");
        assert!(stack(&e, out).len() == 1);
        e.stop_all(0.0);
        e.tick(&show, 0.01);
        assert!(stack(&e, out).is_empty());
    }

    #[test]
    fn a_camera_cue_can_run_for_a_set_time() {
        let Some((mut e, _)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let cam = camera_cue(&mut show, TEST_PATTERN_DEVICE);
        if let CueKind::Camera(c) = &mut show.cues[0].kind {
            c.media.end = Some(0.5);
        }
        e.playhead = Some(cam);
        e.go(&show);
        run_until(&mut e, &show, "camera running", |e| {
            shown_frames(e, cam) > 0
        });
        run_until(&mut e, &show, "camera cue to end", |e| e.active.is_empty());
    }

    #[test]
    fn a_camera_is_opened_ahead_of_go() {
        let Some((mut e, _)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let cam = camera_cue(&mut show, TEST_PATTERN_DEVICE);
        e.playhead = Some(cam);
        e.tick(&show, 0.1);
        assert!(e.is_prepared(cam), "the camera should be open before GO");
        e.go(&show);
        // GO takes the open camera rather than opening a second one.
        assert!(!e.is_prepared(cam));
        run_until(&mut e, &show, "camera on screen", |e| {
            shown_frames(e, cam) > 0
        });
        // Changing the mode closes the preloaded camera and opens it again.
        let mut show2 = Show::default();
        let next = camera_cue(&mut show2, TEST_PATTERN_DEVICE);
        let mut e2 = engine_without_media();
        e2.ff = e.ff.clone();
        e2.playhead = Some(next);
        e2.tick(&show2, 0.1);
        assert!(e2.is_prepared(next));
        if let CueKind::Camera(c) = &mut show2.cues[0].kind {
            c.fps = 15;
        }
        e2.tick(&show2, 0.1);
        assert!(e2.is_prepared(next));
        assert_eq!(e2.prepared.len(), 1);
        assert_eq!(e2.prepared[0].sig.camera.as_ref().map(|c| c.3), Some(15));
    }

    #[test]
    fn a_camera_cue_without_a_camera_says_so() {
        let Some((mut e, _)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let cam = camera_cue(&mut show, "");
        e.playhead = Some(cam);
        e.go(&show);
        assert!(e.active.is_empty());
        let (_, msg) = e.messages.back().expect("a message");
        assert!(msg.contains("no camera chosen"), "{msg}");
    }

    #[test]
    fn a_camera_that_cannot_be_opened_ends_the_cue_with_the_reason() {
        let Some((mut e, _)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        // Not a device on any system: ffmpeg fails to open it.
        let cam = camera_cue(&mut show, "/dev/no-such-camera");
        e.playhead = Some(cam);
        e.go(&show);
        run_until(&mut e, &show, "the failure", |e| e.active.is_empty());
        let (_, msg) = e.messages.back().expect("a message");
        assert!(msg.contains("video failed"), "{msg}");
    }

    // ----- Timecode triggers -----------------------------------------------------

    fn at(h: u8, m: u8, sec: u8, f: u8) -> Timecode {
        Timecode::new(h, m, sec, f)
    }

    fn tc_cue(show: &mut Show, tc: Timecode) -> CueId {
        let id = wait_cue(show, 30.0, ContinueMode::DoNotContinue);
        show.cue_mut(id).unwrap().timecode = Some(tc);
        id
    }

    /// Run the clock from `from` for `frames`, two frames at a time.
    fn run_clock(e: &mut Engine, show: &Show, from: Timecode, frames: u32) {
        let mut n = from.frame_number(25);
        for _ in 0..frames / 2 {
            n += 2;
            let t = at(
                (n / (25 * 3600)) as u8,
                (n / (25 * 60) % 60) as u8,
                (n / 25 % 60) as u8,
                (n % 25) as u8,
            );
            e.on_timecode(show, t, Rate::Fps25);
        }
    }

    #[test]
    fn cues_fire_as_the_timecode_reaches_them() {
        let mut show = Show::default();
        let a = tc_cue(&mut show, at(1, 0, 1, 0));
        let b = tc_cue(&mut show, at(1, 0, 3, 0));
        let untimed = wait_cue(&mut show, 30.0, ContinueMode::DoNotContinue);
        let mut e = engine_without_media();
        e.playhead = Some(untimed);
        e.timecode.locate(at(1, 0, 0, 0), Rate::Fps25);

        run_clock(&mut e, &show, at(1, 0, 0, 0), 2 * 25);
        assert!(playing(&e, a) && idle(&e, b), "a fired, b not yet");
        run_clock(&mut e, &show, at(1, 0, 2, 0), 2 * 25);
        assert!(playing(&e, b));
        assert!(idle(&e, untimed), "cues with no timecode are left alone");
        assert_eq!(e.playhead, Some(untimed), "the playhead doesn't move");
    }

    #[test]
    fn mtc_at_2997_from_a_default_timecode_cue_is_counted_without_a_step_each_minute() {
        use crate::timecode::{Generator, QuarterFrames};
        let mut show = Show::default();
        let cue = show.make_cue(CueType::Timecode, None, 0);
        let CueKind::Timecode(t) = &cue.kind else {
            panic!()
        };
        let follow = crate::timeline::FollowTimecode::default();
        // Another NewQ's timecode cue at 29.97, as it is made (and as
        // `Engine::start` sends it), across two minutes, the second a tenth.
        for (start, mtc_drop) in [(at(0, 0, 58, 0), false), (at(0, 9, 58, 0), false)] {
            show.remote.mtc_drop = mtc_drop;
            let mut g = Generator::with_drop(start, Rate::Fps2997, t.drop_frame);
            let mut q = QuarterFrames::default();
            let mut e = engine_without_media();
            let mut said = Vec::new();
            for _ in 0..4 * 30 * 5 {
                let [_, byte] = g.next_quarter();
                if let Some((tc, rate)) = q.push(byte) {
                    e.on_timecode(&show, tc, rate);
                    let (code, _) = e.incoming.last().unwrap();
                    said.push(follow.clock_at(code.tc, code.rate, code.drop));
                }
            }
            assert!(said.len() > 60);
            // Every position two frames of real time after the last.
            for w in said.windows(2) {
                let step = (w[1] - w[0]) / Rate::Fps2997.frame_seconds();
                assert!(
                    (step - 2.0).abs() < 1e-6,
                    "a step of {step} frames from {start}"
                );
            }
        }
        // Drop frame, when the show says MTC's 29.97 is: a drop-frame
        // sender's minute is counted as it counts.
        show.remote.mtc_drop = true;
        let mut g = Generator::with_drop(at(0, 0, 58, 0), Rate::Fps2997, true);
        let mut q = QuarterFrames::default();
        let mut e = engine_without_media();
        let mut said = Vec::new();
        for _ in 0..4 * 30 * 5 {
            let [_, byte] = g.next_quarter();
            if let Some((tc, rate)) = q.push(byte) {
                e.on_timecode(&show, tc, rate);
                let (code, _) = e.incoming.last().unwrap();
                assert!(
                    code.drop && code.tc.possible(Rate::Fps2997, true),
                    "{}",
                    code.tc
                );
                said.push(follow.clock_at(code.tc, code.rate, code.drop));
            }
        }
        for w in said.windows(2) {
            let step = (w[1] - w[0]) / Rate::Fps2997.frame_seconds();
            assert!(
                (step - 2.0).abs() < 1e-6,
                "a step of {step} frames, drop frame"
            );
        }
    }

    #[test]
    fn ltc_fires_the_same_triggers_and_either_source_keeps_to_the_one_running() {
        let mut show = Show::default();
        let a = tc_cue(&mut show, at(1, 0, 1, 0));
        let b = tc_cue(&mut show, at(1, 0, 3, 0));
        let mut e = engine_without_media();
        // LTC, a frame at a time, from 1:00:00:00.
        let ltc = |e: &mut Engine, show: &Show, n: u64| {
            let t = at(1, 0, 0, 0).later(n, Rate::Fps25, false);
            e.on_code(show, Source::Ltc, t, Rate::Fps25, false);
            e.tick(show, 0.04);
        };
        for n in 0..30 {
            ltc(&mut e, &show, n);
            // MTC half an hour away all the while: never taken while LTC runs
            // (it would read as a jump, and fire what is around it).
            e.on_timecode(&show, at(1, 30, 0, 0), Rate::Fps25);
        }
        assert!(playing(&e, a) && idle(&e, b));
        assert_eq!(e.incoming.source(), Some(Source::Ltc));
        for n in 30..80 {
            ltc(&mut e, &show, n);
        }
        assert!(playing(&e, b));
        // LTC stops; MTC is taken up once LTC has been quiet half a second.
        e.tick(&show, 0.6);
        e.on_timecode(&show, at(2, 0, 0, 0), Rate::Fps25);
        assert_eq!(e.incoming.source(), Some(Source::Mtc));
        assert_eq!(e.timecode.position(), Some((at(2, 0, 0, 0), Rate::Fps25)));
    }

    #[test]
    fn a_timecode_cue_that_is_disarmed_is_skipped_and_a_group_fires_whole() {
        let mut show = Show::default();
        let off = tc_cue(&mut show, at(0, 0, 1, 0));
        disarm(&mut show, off);
        let (g, kids) = group(&mut show, GroupMode::Timeline, &[5.0, 5.0]);
        show.cue_mut(g).unwrap().timecode = Some(at(0, 0, 2, 0));
        let mut e = engine_without_media();
        e.timecode.locate(at(0, 0, 0, 0), Rate::Fps25);
        run_clock(&mut e, &show, at(0, 0, 0, 0), 3 * 25);
        assert!(idle(&e, off), "a disarmed cue isn't fired");
        assert!(playing(&e, g) && playing(&e, kids[0]) && playing(&e, kids[1]));
    }

    #[test]
    fn jumping_the_clock_does_not_fire_the_cues_it_skips() {
        let mut show = Show::default();
        let early = tc_cue(&mut show, at(0, 0, 10, 0));
        let late = tc_cue(&mut show, at(0, 1, 0, 0));
        let mut e = engine_without_media();
        e.timecode.locate(at(0, 0, 0, 0), Rate::Fps25);
        run_clock(&mut e, &show, at(0, 0, 0, 0), 2 * 25);
        // The source jumps to 00:00:59:00, past the first cue and just short of the second.
        e.on_timecode(&show, at(0, 0, 59, 0), Rate::Fps25);
        assert!(idle(&e, early) && idle(&e, late));
        run_clock(&mut e, &show, at(0, 0, 59, 0), 2 * 25);
        assert!(playing(&e, late) && idle(&e, early));
    }

    #[test]
    fn the_follower_reports_whether_timecode_is_arriving() {
        let show = Show::default();
        let mut e = engine_without_media();
        assert!(!e.timecode.running() && e.timecode.position().is_none());
        e.on_timecode(&show, at(0, 0, 5, 0), Rate::Fps30);
        assert!(e.timecode.running());
        assert_eq!(e.timecode.position(), Some((at(0, 0, 5, 0), Rate::Fps30)));
        e.tick(&show, 0.6);
        assert!(!e.timecode.running(), "half a second of silence is a stop");
    }

    // ----- Send cues -----------------------------------------------------------

    fn send_cue(show: &mut Show, address: &str, mode: ContinueMode) -> CueId {
        let mut c = show.make_cue(CueType::Send, None, show.cues.len());
        if let CueKind::Send(s) = &mut c.kind {
            s.target = SendTarget::Osc(OscOut {
                address: address.into(),
                ..OscOut::default()
            });
        }
        c.continue_mode = mode;
        let id = c.id;
        show.cues.push(c);
        id
    }

    fn sent_addresses(e: &Engine) -> Vec<String> {
        e.outbox
            .sent()
            .iter()
            .filter_map(|m| match m {
                Outgoing::Osc { packet, .. } => {
                    let end = packet.iter().position(|&b| b == 0)?;
                    Some(String::from_utf8_lossy(&packet[..end]).into_owned())
                }
                Outgoing::Midi { .. }
                | Outgoing::Projector(_)
                | Outgoing::Tcp { .. }
                | Outgoing::Script { .. } => None,
            })
            .collect()
    }

    #[test]
    fn a_send_cue_sends_when_fired_and_takes_no_time() {
        let mut show = Show::default();
        let a = send_cue(&mut show, "/one", ContinueMode::DoNotContinue);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        assert_eq!(sent_addresses(&e), ["/one"]);
        assert!(e.active.is_empty(), "nothing is left running");
        assert_eq!(e.cue_duration(&show, show.cue(a).unwrap()), Some(Some(0.0)));
    }

    #[test]
    fn a_timecode_cue_starts_its_clock_and_ends_after_its_time() {
        use crate::timecode::{Rate, Timecode, parse_full_frame};
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Timecode, None, 0);
        if let CueKind::Timecode(t) = &mut c.kind {
            t.port = Some("Desk".into());
            t.start = Timecode::new(1, 0, 0, 0);
            t.rate = Rate::Fps30;
            t.duration = 2.0;
        }
        let id = c.id;
        show.cues.push(c);
        let mut forever = show.make_cue(CueType::Timecode, None, 1);
        if let CueKind::Timecode(t) = &mut forever.kind {
            t.duration = 0.0;
        }
        let forever_id = forever.id;
        show.cues.push(forever);
        let mut e = engine_without_media();
        e.playhead = Some(id);
        e.go(&show);
        let sent = e.outbox.sent();
        let Some(Outgoing::Midi { port, bytes }) = sent.first() else {
            panic!("no clock was started: {sent:?}")
        };
        assert_eq!(port.as_deref(), Some("Desk"));
        assert_eq!(
            parse_full_frame(bytes),
            Some((Timecode::new(1, 0, 0, 0), Rate::Fps30))
        );
        e.tick(&show, 1.0);
        assert!(playing(&e, id));
        e.tick(&show, 1.1);
        assert!(idle(&e, id), "it ends when its time is up");
        // With no time given it runs until it is stopped.
        e.playhead = Some(forever_id);
        e.go(&show);
        e.tick(&show, 100.0);
        assert!(playing(&e, forever_id));
        e.stop_all(0.0);
        assert!(idle(&e, forever_id));
    }

    #[test]
    fn a_timecode_cues_ltc_whose_device_is_lost_is_said_in_words_once() {
        use crate::media::audio::AudioOut;
        use crate::show::TimecodeSends;
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Timecode, None, 0);
        if let CueKind::Timecode(t) = &mut c.kind {
            t.sends = TimecodeSends::Ltc;
        }
        let id = c.id;
        show.cues.push(c);
        let (audio, lost) = AudioOut::with_working_device();
        let mut e = engine_without_media();
        e.audio = audio;
        e.playhead = Some(id);
        e.go(&show);
        e.tick(&show, 0.01);
        let ltc = |e: &Engine| {
            e.active.iter().any(|a| {
                matches!(
                    &a.kind,
                    ActiveKind::Timecode(TimecodeOut { ltc: Some(_), .. })
                )
            })
        };
        assert!(ltc(&e), "its LTC is made");
        let said = |e: &Engine| {
            e.messages
                .iter()
                .filter(|(_, m)| m.contains("its LTC stopped: the audio device was lost"))
                .count()
        };
        assert_eq!(said(&e), 0);
        // The interface is unplugged.
        lost.set("The audio device is not available".into());
        for _ in 0..10 {
            e.tick(&show, 0.01);
        }
        assert_eq!(said(&e), 1, "{:?}", e.messages);
        assert!(!ltc(&e), "its dead voice is let go");
        // The cue itself goes on (its time, and MTC if it sends that too).
        assert!(playing(&e, id));
    }

    #[test]
    fn a_timecode_cue_sends_ltc_on_its_channel_at_its_rate_and_pause_holds_it() {
        use crate::ltc::Decoder;
        use crate::media::audio::AudioOut;
        use crate::show::TimecodeSends;
        use crate::timecode::{Rate, Timecode};
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Timecode, None, 0);
        if let CueKind::Timecode(t) = &mut c.kind {
            t.sends = TimecodeSends::Ltc;
            t.start = Timecode::new(0, 59, 59, 20);
            t.rate = Rate::Fps25;
            t.ltc_channel = 1;
        }
        let id = c.id;
        show.cues.push(c);
        let (audio, mut card) = AudioOut::with_manual_device();
        let mut e = engine_without_media();
        e.audio = audio;
        e.playhead = Some(id);
        e.go(&show);
        assert!(
            e.outbox.sent().is_empty(),
            "no MIDI Time Code was asked for"
        );
        e.tick(&show, 0.0);
        // The card plays four seconds in 480-frame buffers; LTC is on the
        // second channel alone.
        let rate = 48_000u32;
        let mut decoder = Decoder::new(rate);
        let mut reads = Vec::new();
        let mut take = |card: &mut crate::media::audio::ManualMix, buffers: usize| {
            let mut got = Vec::new();
            for _ in 0..buffers {
                card.mix(480);
                let mix = card.last();
                assert!(
                    mix.iter().step_by(2).all(|s| *s == 0.0),
                    "nothing on channel 1"
                );
                let ch2: Vec<f32> = mix.iter().skip(1).step_by(2).copied().collect();
                decoder.feed(&ch2, &mut |r| got.push((r.tc, r.rate, r.drop, card.frames)));
            }
            got
        };
        reads.extend(take(&mut card, 400));
        assert!(reads.len() >= 95, "{} frames read", reads.len());
        // From its start (a decoder that has heard nothing before needs the
        // first frame's edges to learn the bit length, so may read from the
        // second, and holds back two more until it knows the rate).
        let start = Timecode::new(0, 59, 59, 20);
        assert!(
            (0..=3).any(|n| reads[0].0 == start.later(n, Rate::Fps25, false)),
            "first read {:?}",
            reads[0].0
        );
        for w in reads.windows(2) {
            assert_eq!(
                w[1].0,
                w[0].0.later(1, Rate::Fps25, false),
                "frame by frame"
            );
            assert_eq!((w[1].1, w[1].2), (Rate::Fps25, false));
        }
        assert!(reads.iter().any(|r| r.0 == Timecode::new(1, 0, 0, 0)));
        // 25 frames a second of the card's samples: n frames read by about
        // n / 25 seconds of mixed sound (within a buffer).
        let (first, last) = (reads[0], *reads.last().unwrap());
        let frames = (reads.len() - 1) as f64;
        let secs = (last.3 - first.3) as f64 / f64::from(rate);
        assert!(
            (secs - frames / 25.0).abs() <= 480.0 / f64::from(rate) + 1e-9,
            "{frames} frames in {secs} s"
        );
        // Paused with the show, it makes nothing and goes on from where it was.
        e.set_paused(true);
        e.tick(&show, 0.0);
        let held = take(&mut card, 50);
        assert!(held.is_empty(), "LTC while paused: {held:?}");
        assert!(card.last().iter().all(|s| *s == 0.0));
        e.set_paused(false);
        e.tick(&show, 0.0);
        let after = take(&mut card, 100);
        assert!(!after.is_empty());
        let next = last.0.later(1, Rate::Fps25, false);
        assert!(
            (0..=2).any(|n| after[0].0 == next.later(n, Rate::Fps25, false)),
            "after {:?} came {:?}",
            last.0,
            after[0].0
        );
        // Stopped, its voice ends.
        e.stop_all(0.0);
        assert!(idle(&e, id));
    }

    #[test]
    fn send_cues_chain_like_stop_cues_and_respect_arming() {
        let mut show = Show::default();
        let a = send_cue(&mut show, "/a", ContinueMode::AutoContinue);
        send_cue(&mut show, "/b", ContinueMode::AutoFollow);
        let c = send_cue(&mut show, "/c", ContinueMode::AutoContinue);
        let d = send_cue(&mut show, "/d", ContinueMode::DoNotContinue);
        disarm(&mut show, c);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.go(&show);
        // a continues into b, which follows into the next armed cue, passing c.
        assert_eq!(sent_addresses(&e), ["/a", "/b", "/d"]);
        assert!(e.active.is_empty());
        let _ = d;
        // A disarmed send cue is not sent by hand either.
        e.fire(&show, c);
        assert_eq!(sent_addresses(&e).len(), 3);
    }

    #[test]
    fn a_send_cue_can_follow_a_wait() {
        let mut show = Show::default();
        let w = wait_cue(&mut show, 2.0, ContinueMode::AutoFollow);
        let s = send_cue(&mut show, "/after", ContinueMode::DoNotContinue);
        let mut e = engine_without_media();
        e.playhead = Some(w);
        e.go(&show);
        e.tick(&show, 1.0);
        assert!(sent_addresses(&e).is_empty());
        e.tick(&show, 1.1);
        assert_eq!(sent_addresses(&e), ["/after"]);
        let _ = s;
    }

    #[test]
    fn colour_edits_reach_a_playing_layer_live() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let a = image_cue(&mut show, &img, Transition::Cut, 0.0);
        e.playhead = Some(a);
        e.go(&show);
        run_until(&mut e, &show, "on screen", |e| e.layers(out).len() == 1);
        assert!(e.layers(out)[0].color.is_default());
        // Edit the cue while it plays: the layer follows on the next tick.
        let i = show.cue_index(a).unwrap();
        let m = show.cues[i].kind.media_mut().unwrap();
        m.color.brightness = 0.3;
        m.color.key = Some(ChromaKey::default());
        e.tick(&show, 0.01);
        let c = e.layers(out)[0].color;
        assert_eq!(c.brightness, 0.3);
        assert!(c.key.is_some());
    }

    // ----- Clock triggers --------------------------------------------------------

    fn clock_cue(show: &mut Show, at: TimeOfDay) -> CueId {
        let id = wait_cue(show, 30.0, ContinueMode::DoNotContinue);
        show.cue_mut(id).unwrap().clock = Some(at);
        id
    }

    fn tod(h: u32, m: u32, s: u32) -> TimeOfDay {
        TimeOfDay::new(h, m, s).unwrap()
    }

    #[test]
    fn a_clock_cue_fires_when_the_time_of_day_reaches_it() {
        let mut show = Show::default();
        let house = clock_cue(&mut show, tod(18, 30, 0));
        let untimed = wait_cue(&mut show, 30.0, ContinueMode::DoNotContinue);
        let mut e = engine_without_media();
        e.playhead = Some(untimed);
        e.on_clock(&show, tod(18, 29, 58), 0.0);
        e.on_clock(&show, tod(18, 29, 59), 0.0);
        assert!(idle(&e, house), "not yet");
        e.on_clock(&show, tod(18, 30, 0), 0.0);
        assert!(playing(&e, house));
        assert!(idle(&e, untimed), "cues with no time are left alone");
        assert_eq!(e.playhead, Some(untimed), "the playhead doesn't move");
        // Looking again in the same second, or later, doesn't fire it again.
        e.stop_all(0.0);
        e.on_clock(&show, tod(18, 30, 0), 0.0);
        e.on_clock(&show, tod(18, 30, 1), 0.0);
        assert!(idle(&e, house));
    }

    #[test]
    fn clock_cues_skip_disarmed_cues_start_groups_and_ignore_jumps() {
        let mut show = Show::default();
        let off = clock_cue(&mut show, tod(9, 0, 1));
        disarm(&mut show, off);
        let (g, kids) = group(&mut show, GroupMode::Timeline, &[5.0, 5.0]);
        show.cue_mut(g).unwrap().clock = Some(tod(9, 0, 2));
        let late = clock_cue(&mut show, tod(9, 30, 0));
        let mut e = engine_without_media();
        e.on_clock(&show, tod(9, 0, 0), 0.0);
        e.on_clock(&show, tod(9, 0, 1), 0.0);
        e.on_clock(&show, tod(9, 0, 2), 0.0);
        assert!(idle(&e, off), "a disarmed cue isn't fired");
        assert!(playing(&e, g) && playing(&e, kids[0]) && playing(&e, kids[1]));
        // The machine sleeps for twenty minutes: the 9:30 cue is not started late.
        e.on_clock(&show, tod(9, 22, 0), 0.0);
        assert!(idle(&e, late));
        e.on_clock(&show, tod(9, 29, 59), 0.0);
        e.on_clock(&show, tod(9, 30, 0), 0.0);
        assert!(
            playing(&e, late),
            "and it still fires on time when it plays through"
        );
    }

    // ----- Scrubbing ---------------------------------------------------------

    /// A playing video cue on the default output, or None to skip.
    fn playing_video(looping: bool) -> Option<(Engine, Show, OutputId, u64)> {
        let (ff, clip) = crate::media::test_media("testsrc_10s.mp4")?;
        let mut e = engine_without_media();
        e.ff = Some(ff);
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let mut c = show.make_cue(CueType::Video, Some(clip), 0);
        c.kind.media_mut().unwrap().loop_media = looping;
        let id = c.id;
        show.cues.push(c);
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the clip to start", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        let instance = e.active[0].instance;
        Some((e, show, out, instance))
    }

    fn elapsed(e: &Engine, instance: u64) -> f64 {
        e.active
            .iter()
            .find(|a| a.instance == instance)
            .unwrap()
            .elapsed
    }

    #[test]
    fn a_matrix_keeps_the_channels_the_file_has() {
        use crate::show::Crosspoint;
        let mut m = crate::show::MediaCue::new("a.wav".into(), None);
        assert!(
            Engine::matrix_for(&m, 6).is_none(),
            "no matrix, the stereo pair"
        );
        m.matrix = vec![
            Crosspoint {
                from: 0,
                to: 1,
                db: 0.0,
            },
            Crosspoint {
                from: 5,
                to: 2,
                db: -6.0,
            },
            // Not in a stereo file, and so dropped; and a level that is silence
            // (kept, as a gain of nothing, for a fade cue to bring up).
            Crosspoint {
                from: 3,
                to: 0,
                db: 0.0,
            },
            Crosspoint {
                from: 1,
                to: 0,
                db: -200.0,
            },
        ];
        let x = Engine::matrix_for(&m, 6).unwrap();
        assert_eq!(x.source_channels, 6);
        assert!(!x.crop);
        assert_eq!(x.points.len(), 4);
        assert_eq!(x.points[3], (1, 0, 0.0));
        assert_eq!(x.keys[1], (5, 2));
        let stereo = Engine::matrix_for(&m, 2).unwrap();
        assert_eq!((stereo.source_channels, stereo.points.len()), (2, 2));
        // Sixteen channels are all kept; past 64, the first 64.
        assert!(!Engine::matrix_for(&m, 16).unwrap().crop);
        assert!(Engine::matrix_for(&m, 70).unwrap().crop);
    }

    #[test]
    fn a_fade_cue_moves_a_picture_and_an_animated_track_is_followed() {
        let Some((ff, clip)) = crate::media::test_media("testsrc_10s.mp4") else {
            return;
        };
        let mut e = engine_without_media();
        e.ff = Some(ff);
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let mut c = show.make_cue(CueType::Video, Some(clip), 0);
        let m = c.kind.media_mut().unwrap();
        m.transform.x = 0.1;
        // Slides across from 0 to 0.5 over the first second of the cue.
        m.motion.x = Some(Animated::new(0.0));
        m.motion.x.as_mut().unwrap().set_key(0.0, 0.0);
        m.motion.x.as_mut().unwrap().set_key(1.0, 0.5);
        let id = c.id;
        show.cues.push(c);
        let mut fade = show.make_cue(CueType::Fade, None, 0);
        if let CueKind::Fade(f) = &mut fade.kind {
            f.target = Some(id);
            f.duration = 1.0;
            f.curve = Curve::Linear;
            f.opacity = None;
            f.volume_db = None;
            f.stop_target = false;
            f.geometry.x = Some(1.0);
            f.geometry.scale_x = Some(2.0);
        }
        let fade_id = fade.id;
        show.cues.push(fade);
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the clip to start", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        let x_at = |e: &Engine| e.layers(out)[0].transform;
        let t = x_at(&e);
        assert!(t.x <= 0.5 && (t.scale_x - 1.0).abs() < 1e-6, "{t:?}");
        // The fade starts from wherever the track has got to.
        e.playhead = Some(fade_id);
        e.go(&show);
        e.tick(&show, 0.0);
        let start = x_at(&e).x;
        e.tick(&show, 0.5);
        let mid = x_at(&e);
        assert!(mid.x > start && mid.x < 1.0, "{start} -> {}", mid.x);
        assert!(mid.scale_x > 1.0 && mid.scale_x < 2.0, "{}", mid.scale_x);
        e.tick(&show, 0.6);
        let end = x_at(&e);
        assert_eq!((end.x, end.scale_x), (1.0, 2.0));
        assert_eq!(end.y, 0.0, "what the fade did not name is left");
    }

    #[test]
    fn a_fade_cue_reaches_a_looping_cue_whose_speed_and_position_are_keyframed() {
        let Some((ff, clip)) = crate::media::test_media("testsrc_10s.mp4") else {
            return;
        };
        let mut e = engine_without_media();
        e.ff = Some(ff);
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let mut c = show.make_cue(CueType::Video, Some(clip), 0);
        let m = c.kind.media_mut().unwrap();
        m.end = Some(3.0);
        m.loop_media = true;
        m.loop_count = 3;
        m.rate.set_key(0.0, 0.8);
        m.rate.set_key(4.0, 1.25);
        m.rate.set_key(8.0, 0.8);
        let mut x = Animated::new(0.0);
        x.set_key(0.0, -0.3);
        x.set_key(8.0, 0.3);
        m.motion.x = Some(x);
        let id = c.id;
        show.cues.push(c);
        let mut fade = show.make_cue(CueType::Fade, None, 1);
        if let CueKind::Fade(f) = &mut fade.kind {
            f.target = Some(id);
            f.duration = 2.0;
            f.opacity = Some(0.4);
            f.volume_db = None;
            f.stop_target = false;
            f.geometry.y = Some(0.3);
        }
        let fade_id = fade.id;
        show.cues.push(fade);
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the loop to start", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        let started = std::time::Instant::now();
        while started.elapsed() < Duration::from_secs(2) {
            e.tick(&show, 1.0 / 60.0);
            std::thread::sleep(Duration::from_millis(16));
        }
        assert!(playing(&e, id), "the loop is still playing after 2 s");
        e.playhead = Some(fade_id);
        e.go(&show);
        e.tick(&show, 0.0);
        assert!(
            e.messages.iter().all(|m| !m.1.contains("is not playing")),
            "{:?}",
            e.messages
        );
        e.tick(&show, 2.1);
        let l = &e.layers(out)[0];
        assert!((l.transform.y - 0.3).abs() < 1e-4, "{:?}", l.transform);
        assert!((l.opacity - 0.4).abs() < 1e-4, "{}", l.opacity);
    }

    #[test]
    fn a_ramped_speed_sets_the_length_and_the_cue_plays_to_its_end() {
        let Some((ff, clip)) = crate::media::test_media("testsrc_10s.mp4") else {
            return;
        };
        let mut e = engine_without_media();
        e.ff = Some(ff);
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Video, Some(clip), 0);
        let m = c.kind.media_mut().unwrap();
        // 1x for the first second, rising to 3x at 3 s, then 3x: 5 s of the
        // file by 3 s, and the other 5 in 5/3 s more.
        m.rate.set_key(0.0, 1.0);
        m.rate.set_key(1.0, 1.0);
        m.rate.set_key(3.0, 3.0);
        let id = c.id;
        show.cues.push(c.clone());
        let expect = (m_speed_time(&c, 10.0) * 1000.0).round() / 1000.0;
        assert!((expect - (3.0 + 5.0 / 3.0)).abs() < 0.05, "{expect}");
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the clip to start", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        let d = e.active[0].duration.expect("a known length");
        assert!((d - expect).abs() < 0.05, "{d}");
        assert_eq!(
            e.cue_duration(&show, &c).flatten().map(|d| d.round()),
            Some(5.0)
        );
        run_until(&mut e, &show, "the cue to end", |e| {
            matches!(e.status(id), CueStatus::Idle)
        });
    }

    #[test]
    fn a_loop_with_a_keyframed_speed_knows_where_it_is_and_how_to_end() {
        let Some((ff, clip)) = crate::media::test_media("testsrc_10s.mp4") else {
            return;
        };
        let mut e = engine_without_media();
        e.ff = Some(ff);
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Video, Some(clip), 0);
        let m = c.kind.media_mut().unwrap();
        m.loop_media = true;
        m.end = Some(2.0);
        // 2x all the way: a 2 s pass takes 1 s of the cue.
        m.rate.set_key(0.0, 2.0);
        let id = c.id;
        show.cues.push(c.clone());
        let devamp = control_cue(&mut show, ControlAction::Devamp, id);
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the loop to start", |e| {
            e.active
                .first()
                .is_some_and(|a| a.started && a.elapsed > 0.3)
        });
        let a = &e.active[0];
        assert!(a.loops_forever() && a.speed.is_some());
        // The bar is in the file's seconds, one pass of them, and moves with the speed.
        assert_eq!(a.pass_len, Some(2.0));
        let (pos, el) = (a.bar_position(), a.elapsed);
        assert!((pos - (el * 2.0) % 2.0).abs() < 1e-6, "{pos} at {el}");
        assert_eq!(a.scrub_length(&show), Some(2.0));
        // A jump to 0.5 s into the pass stays in this pass of the cue's time.
        let instance = a.instance;
        e.seek(&show, instance, 0.5).unwrap();
        run_until(&mut e, &show, "the seek to land", |e| {
            e.active.iter().all(|a| !a.seeking())
        });
        let a = &e.active[0];
        assert!((a.bar_position() - 0.5).abs() < 0.4, "{}", a.bar_position());
        // Devamp ends it at the end of the pass, in the cue's time.
        e.fire(&show, devamp);
        let a = &e.active[0];
        assert!(!a.loops_forever());
        let end = a.duration.unwrap();
        assert!(end > a.elapsed && end <= a.elapsed + 1.0 + 1e-6, "{end}");
        run_until(&mut e, &show, "the cue to end", |e| {
            matches!(e.status(id), CueStatus::Idle)
        });
    }

    #[test]
    fn a_loop_with_a_set_number_of_plays_and_a_ramped_speed_has_the_length_the_map_says() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Video, Some("x.mp4".into()), 0);
        let m = c.kind.media_mut().unwrap();
        m.loop_media = true;
        m.loop_count = 3;
        m.end = Some(2.0);
        m.rate.set_key(0.0, 1.0);
        m.rate.set_key(4.0, 2.0);
        let want = m.speed_map().unwrap().time_for(6.0);
        assert!(want > 3.0 && want < 6.0, "{want}");
        let total = Some(10.0);
        let map = m.speed_map().unwrap();
        assert_eq!(
            m.playback(total).total(None).map(|d| map.time_for(d)),
            Some(want)
        );
    }

    fn m_speed_time(c: &Cue, file: f64) -> f64 {
        c.kind.media().unwrap().speed_map().unwrap().time_for(file)
    }

    #[test]
    fn a_hap_cue_plays_as_hap_and_has_the_length_of_the_file() {
        let Some((ff, src)) = crate::media::test_media_with_hap("testsrc_10s.mp4") else {
            return;
        };
        let dir = std::env::temp_dir().join("newq_test_hap_engine");
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mov");
        let ok = ff
            .command()
            .args(["-y", "-i"])
            .arg(&src)
            .args(["-t", "2", "-vf", "scale=320:180", "-c:v", "hap", "-an"])
            .arg(&clip)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        video::set_bc_supported(true);
        let mut e = engine_without_media();
        e.ff = Some(ff);
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Video, Some(clip.clone()), 0);
        c.kind.media_mut().unwrap().rate.value = 2.0;
        let id = c.id;
        show.cues.push(c.clone());
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the clip to start", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        // Two seconds of file at double speed.
        let d = e.active[0].duration.expect("a known length");
        assert!((d - 1.0).abs() < 0.1, "{d}");
        match &e.active[0].kind {
            ActiveKind::Video(v) => {
                assert_eq!((v.player.width, v.player.height), (320, 180));
                assert!(
                    v.player.current().is_some_and(|f| f.hap.is_some()),
                    "its frames are Hap's"
                );
            }
            _ => panic!("a video cue"),
        }
        run_until(&mut e, &show, "the cue to end", |e| {
            matches!(e.status(id), CueStatus::Idle)
        });
        video::set_bc_supported(false);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_faster_cue_is_shorter_and_ends_when_its_picture_does() {
        let Some((ff, clip)) = crate::media::test_media("testsrc_10s.mp4") else {
            return;
        };
        let mut e = engine_without_media();
        e.ff = Some(ff);
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Video, Some(clip), 0);
        let m = c.kind.media_mut().unwrap();
        m.end = Some(4.0);
        m.rate.value = 2.0;
        let id = c.id;
        show.cues.push(c.clone());
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the clip to start", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        let d = e.active[0].duration.expect("a known length");
        assert!(
            (d - 2.0).abs() < 0.1,
            "4 s of file at double speed is 2 s, not {d}"
        );
        assert_eq!(e.cue_duration(&show, &c), Some(Some(2.0)));
        run_until(&mut e, &show, "the cue to end", |e| {
            matches!(e.status(id), CueStatus::Idle)
        });
    }

    #[test]
    fn seeking_jumps_a_playing_video() {
        let Some((mut e, show, out, instance)) = playing_video(false) else {
            return;
        };
        let a = e.active.iter().find(|a| a.instance == instance).unwrap();
        assert!((a.scrub_length(&show).expect("a video can be scrubbed") - 10.0).abs() < 0.5);
        assert!(elapsed(&e, instance) < 2.0);

        e.seek(&show, instance, 6.0).unwrap();
        run_until(&mut e, &show, "the seek to land", |e| {
            e.active.iter().all(|a| !a.seeking()) && elapsed(e, instance) >= 6.0
        });
        let now = elapsed(&e, instance);
        assert!((6.0..7.5).contains(&now), "elapsed {now}");
        // The picture is the one for the new position, not the old one.
        let layers = e.layers(out);
        let LayerSource::Video(player) = &layers[0].source else {
            panic!("a video layer");
        };
        assert!(player.current().is_some());
        drop(layers);

        // It keeps playing from there, and a seek past the end lands at the end.
        run_for(&mut e, &show, 0.3);
        assert!(elapsed(&e, instance) > now);
        e.seek(&show, instance, 100.0).unwrap();
        run_until(&mut e, &show, "the clip to end", |e| e.active.is_empty());
    }

    #[test]
    fn a_video_output_with_a_delay_shows_its_pictures_late() {
        let Some((mut e, mut show, out, _)) = playing_video(false) else {
            return;
        };
        // One that is already playing keeps the delay it started with.
        assert!(!e.layers(out).is_empty());
        e.stop_all(0.0);
        run_until(&mut e, &show, "the clip to stop", |e| e.active.is_empty());

        show.sync.video_ms = 600;
        let id = show.cues[0].id;
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the clip to start", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        assert!(e.layers(out).is_empty(), "held back at first");
        assert_eq!(e.active[0].video_lag, 0.6);
        run_until(&mut e, &show, "the picture to show", |e| {
            !e.layers(out).is_empty()
        });
        assert!(e.active[0].age >= 0.6, "{}", e.active[0].age);
    }

    #[test]
    fn a_later_seek_replaces_an_earlier_one() {
        let Some((mut e, show, _, instance)) = playing_video(false) else {
            return;
        };
        // The cue's start was a jolt (the previews' governor lets its misses
        // be), and so is the jump landing, once.
        let before = e.jolts();
        assert!(before >= 1);
        e.seek(&show, instance, 8.0).unwrap();
        e.seek(&show, instance, 3.0).unwrap();
        run_until(&mut e, &show, "the seek to land", |e| {
            e.active.iter().all(|a| !a.seeking())
        });
        let now = elapsed(&e, instance);
        assert!((3.0..4.5).contains(&now), "elapsed {now}");
        assert_eq!(e.jolts(), before + 1);
        run_for(&mut e, &show, 0.3);
        assert_eq!(e.jolts(), before + 1, "playing on is no jolt");
    }

    #[test]
    fn seeking_works_while_paused() {
        let Some((mut e, show, _, instance)) = playing_video(false) else {
            return;
        };
        e.set_paused(true);
        e.seek(&show, instance, 5.0).unwrap();
        run_until(&mut e, &show, "the seek to land", |e| {
            e.active.iter().all(|a| !a.seeking())
        });
        let now = elapsed(&e, instance);
        assert!((5.0..5.5).contains(&now), "elapsed {now}");
        run_for(&mut e, &show, 0.3);
        assert_eq!(elapsed(&e, instance), now, "still paused");
    }

    #[test]
    fn a_loop_that_never_ends_shows_and_jumps_within_its_pass() {
        let Some((mut e, show, out, instance)) = playing_video(true) else {
            return;
        };
        let cue = show.cues[0].id;
        // The bar is one pass long (the whole 10 s clip) and moves as it plays.
        let a = &e.active[0];
        assert!(a.loops_forever());
        let length = a.scrub_length(&show).expect("a loop can be scrubbed");
        assert!((length - 10.0).abs() < 0.5, "{length}");
        let before = e.active[0].bar_position();
        run_for(&mut e, &show, 0.4);
        assert!(e.active[0].bar_position() > before, "the bar advances");
        assert_eq!(e.active[0].pass_number(), Some(1));
        // Jump to 8 s in: the bar is there, and the cue is still playing.
        e.seek(&show, instance, 8.0).unwrap();
        run_until(&mut e, &show, "the jump", |e| {
            e.active[0].bar_position() >= 8.0 && !e.active[0].seeking()
        });
        let at = e.active[0].bar_position();
        assert!((8.0..9.0).contains(&at), "{at}");
        // The pass runs out at the end of the clip and the loop begins again:
        // the bar wraps to the start instead of the cue ending.
        run_until(&mut e, &show, "the loop to come round", |e| {
            e.active
                .first()
                .is_some_and(|a| a.bar_position() < 3.0 && a.elapsed > 8.5)
        });
        assert_eq!(e.active.len(), 1, "it is still playing");
        assert!(e.active[0].started && e.active[0].loops_forever());
        let _ = (cue, out);
    }

    #[test]
    fn a_loop_with_a_set_number_of_plays_is_scrubbed_over_all_of_them() {
        let Some((mut e, mut show, _, _)) = playing_video(false) else {
            return;
        };
        e.stop_all(0.0);
        let id = show.cues[0].id;
        {
            let m = show.cue_mut(id).unwrap().kind.media_mut().unwrap();
            m.loop_media = true;
            m.loop_count = 3;
            m.end = Some(2.0);
        }
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the clip to start", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        let a = &e.active[0];
        assert!(!a.loops_forever());
        let length = a.scrub_length(&show).unwrap();
        assert!((length - 6.0).abs() < 0.1, "three 2 s plays: {length}");
        // 5 s in is 1 s into the third play.
        let instance = a.instance;
        e.seek(&show, instance, 5.0).unwrap();
        run_until(&mut e, &show, "the jump", |e| !e.active[0].seeking());
        assert!((5.0..5.6).contains(&elapsed(&e, instance)));
        // Only a second of it is left to play.
        run_until(&mut e, &show, "the cue to end", |e| e.active.is_empty());
    }

    #[test]
    fn a_finished_cue_is_not_scrubbable() {
        let Some((mut e, show, _, instance)) = playing_video(false) else {
            return;
        };
        assert!(e.seek(&show, instance + 99, 2.0).is_err());
        e.stop_all(0.0);
        assert!(e.seek(&show, instance, 2.0).is_err());
    }

    #[test]
    fn a_timed_still_can_be_scrubbed() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let id = image_cue(&mut show, &img, Transition::Cut, 0.0);
        show.cue_mut(id).unwrap().kind.media_mut().unwrap().end = Some(10.0);
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the image", |e| stack(e, out).len() == 1);
        let instance = e.active[0].instance;
        e.seek(&show, instance, 4.0).unwrap();
        assert!((4.0..4.5).contains(&elapsed(&e, instance)));
        // A still with no time has nothing to scrub.
        let open = image_cue(&mut show, &img, Transition::Cut, 0.0);
        e.fire(&show, open);
        run_until(&mut e, &show, "the second image", |e| e.active.len() == 2);
        let second = e.active.iter().find(|a| a.cue_id == open).unwrap();
        assert!(second.scrub_length(&show).is_none());
    }

    // ----- Fixes from the review -------------------------------------------

    #[test]
    fn editing_levels_keeps_a_preload_but_editing_the_slice_does_not() {
        let mut show = Show::default();
        let c = show.make_cue(
            CueType::Video,
            Some(std::path::PathBuf::from("clip.mp4")),
            0,
        );
        let e = engine_without_media();
        let base = e.signature(&c).unwrap();
        let sig_after = |edit: &dyn Fn(&mut MediaCue)| {
            let mut c = c.clone();
            edit(c.kind.media_mut().unwrap());
            e.signature(&c).unwrap()
        };
        // None of these change what is decoded.
        assert!(base == sig_after(&|m| m.opacity = 0.3));
        assert!(base == sig_after(&|m| m.volume_db = -20.0));
        assert!(base == sig_after(&|m| m.fade_in = 2.0));
        assert!(base == sig_after(&|m| m.fade_out = 2.0));
        assert!(base == sig_after(&|m| m.hold_last_frame = true));
        // These do.
        assert!(base != sig_after(&|m| m.start = 1.0));
        assert!(base != sig_after(&|m| m.end = Some(4.0)));
        assert!(base != sig_after(&|m| m.loop_media = true));
        assert!(base != sig_after(&|m| m.file = std::path::PathBuf::from("other.mp4")));
        assert!(base != sig_after(&|m| m.audio_channel = 3));
    }

    /// A film's preload is made again when a 16-bit display comes to show
    /// it only if the film may have more than 8 bits: an 8-bit film read
    /// already keeps its preload (its decode wouldn't change); a 10-bit one,
    /// or one not read yet, doesn't.
    #[test]
    fn a_16_bit_display_remakes_only_the_preloads_of_films_of_more_than_8_bits() {
        use crate::media::ffmpeg::{ColorMatrix, MediaInfo, VideoInfo};
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let cue = |file: &str, show: &mut Show| {
            show.make_cue(CueType::Video, Some(std::path::PathBuf::from(file)), 0)
        };
        let (eight, ten, unread) = (
            cue("eight.mp4", &mut show),
            cue("ten.mov", &mut show),
            cue("unread.mov", &mut show),
        );
        let info = |bits: u8| MediaInfo {
            duration: Some(4.0),
            video: Some(VideoInfo {
                width: 64,
                height: 36,
                fps: 25.0,
                matrix: ColorMatrix::Bt709,
                has_alpha: false,
                bits,
                codec: "test".into(),
                pix_fmt: String::new(),
                coded: (64, 36),
                interlaced: false,
                sequence: None,
            }),
            has_audio: false,
            audio_channels: 0,
            is_still: false,
        };
        let mut e = engine_without_media();
        e.probe.put(std::path::Path::new("eight.mp4"), info(8));
        e.probe.put(std::path::Path::new("ten.mov"), info(10));
        let before: Vec<_> = [&eight, &ten, &unread]
            .map(|c| e.signature(c).unwrap())
            .into();
        e.deep_outputs.insert(out);
        let after: Vec<_> = [&eight, &ten, &unread]
            .map(|c| e.signature(c).unwrap())
            .into();
        assert!(before[0] == after[0], "an 8-bit film's preload is kept");
        assert!(before[1] != after[1], "a 10-bit film's is made again");
        assert!(before[2] != after[2], "a film not read yet: made again");
        assert!(after[1].deep && !after[0].deep);
    }

    #[test]
    fn scrubbing_back_out_of_the_automatic_fade_restores_the_levels() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let id = image_cue(&mut show, &img, Transition::Cut, 0.0);
        show.cue_mut(id).unwrap().kind.media_mut().unwrap().end = Some(10.0);
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the image", |e| stack(e, out).len() == 1);
        let instance = e.active[0].instance;
        let level = |e: &Engine| {
            e.active
                .iter()
                .find(|a| a.instance == instance)
                .unwrap()
                .opacity
                .value
        };

        // Into the last second (the cue fades out over it), and let it fade.
        e.seek(&show, instance, 9.4).unwrap();
        run_for(&mut e, &show, 0.3);
        assert!(level(&e) < 0.9, "fading out: {}", level(&e));

        // Back to the start: full level again, and it stays there.
        e.seek(&show, instance, 1.0).unwrap();
        run_for(&mut e, &show, 0.4);
        assert!(level(&e) > 0.99, "restored: {}", level(&e));
    }

    #[test]
    fn fading_out_a_group_cancels_children_still_waiting() {
        let mut show = Show::default();
        let (gid, kids) = group(&mut show, GroupMode::Timeline, &[5.0, 5.0]);
        show.cue_mut(kids[1]).unwrap().pre_wait = 10.0;
        let mut f = show.make_cue(CueType::Fade, None, show.cues.len());
        if let CueKind::Fade(c) = &mut f.kind {
            c.target = Some(gid);
            c.duration = 0.5;
            c.opacity = None;
            c.volume_db = None;
            c.stop_target = true;
        }
        let fade = f.id;
        show.cues.push(f);
        let mut e = engine_without_media();
        e.playhead = Some(gid);
        e.go(&show);
        assert!(
            e.pending.iter().any(|p| p.cue_id == kids[1]),
            "second child waits"
        );
        e.fire(&show, fade);
        e.tick(&show, 1.0);
        assert!(e.pending.is_empty(), "nothing left waiting to start");
        e.tick(&show, 11.0);
        assert!(
            matches!(e.status(kids[1]), CueStatus::Idle),
            "the second child never starts"
        );
    }

    #[test]
    fn a_video_whose_sound_cannot_start_says_so() {
        let Some((ff, clip)) = crate::media::test_media("smpte_8s.mp4") else {
            return;
        };
        assert!(ff.probe(&clip).unwrap().has_audio, "the clip has sound");
        let broken = AudioOutputId(7);
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Video, Some(clip), 0);
        c.kind.media_mut().unwrap().audio_output = Some(broken);
        let id = c.id;
        show.cues.push(c);
        let mut e = engine_without_media();
        e.ff = Some(ff);
        // Another device is open, so sound is expected; this cue's is not.
        e.audio = AudioOut::with_broken_output(broken);
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the video", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        assert!(
            e.messages.iter().any(|(_, m)| m.contains("without sound")),
            "{:?}",
            e.messages
        );
    }

    #[test]
    fn an_audio_cue_whose_device_is_lost_ends_and_the_show_goes_on() {
        let Some((ff, wav)) = crate::media::test_media("tone_5s.wav") else {
            return;
        };
        let mut show = Show::default();
        let a = show.make_cue(CueType::Audio, Some(wav), 0);
        let a_id = a.id;
        show.cues.push(a);
        let (mut e, lost) = {
            let mut e = engine_without_media();
            let (audio, lost) = AudioOut::with_working_device();
            e.audio = audio;
            (e, lost)
        };
        e.ff = Some(ff);
        show.cues[0].continue_mode = ContinueMode::AutoFollow;
        let b_id = wait_cue(&mut show, 30.0, ContinueMode::DoNotContinue);
        e.playhead = Some(a_id);
        e.go(&show);
        run_until(&mut e, &show, "the sound to be ready", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        // The interface is unplugged mid-cue: nothing will play again, and the
        // cue must not hang the show waiting for it.
        lost.set("The audio device is not available".into());
        run_until(&mut e, &show, "the cue to end", |e| {
            matches!(e.status(a_id), CueStatus::Idle)
        });
        assert!(
            matches!(e.status(b_id), CueStatus::Playing { .. }),
            "the cue that follows it started"
        );
        assert!(
            e.messages
                .iter()
                .any(|(_, m)| m.contains("audio device was lost")),
            "{:?}",
            e.messages
        );
    }

    #[test]
    fn a_video_waits_for_its_sound_but_not_for_ever() {
        use VideoStart::*;
        let s = Duration::from_secs;
        // No picture yet: wait, whatever the sound is doing.
        assert_eq!(video_start(false, true, true, s(0)), Wait);
        assert_eq!(video_start(false, true, false, s(60)), Wait);
        // A picture and its sound: go. A picture with no sound at all: go.
        assert_eq!(video_start(true, true, true, s(0)), Go);
        assert_eq!(video_start(true, false, false, s(0)), Go);
        // A picture and a sound still coming: wait a while...
        assert_eq!(video_start(true, true, false, s(1)), Wait);
        // ...then go without it, rather than start it late and let it lag.
        assert_eq!(video_start(true, true, false, s(4)), GoSilent);
    }

    // ----- Starting a cue whose file isn't read yet ----------------------------

    /// An engine with a video cue that has not been read ahead, the probe held
    /// up so the cue is waiting on it. None to skip.
    fn waiting_on_the_probe() -> Option<(Engine, Show, CueId)> {
        let (ff, clip) = crate::media::test_media("smpte_8s.mp4")?;
        let mut e = engine_without_media();
        e.ff = Some(ff);
        let mut show = Show::default();
        let c = show.make_cue(CueType::Video, Some(clip), 0);
        let id = c.id;
        show.cues.push(c);
        e.probe.hold(true);
        e.playhead = Some(id);
        e.go(&show);
        Some((e, show, id))
    }

    #[test]
    fn going_to_a_cue_that_is_not_read_yet_does_not_wait_for_ffprobe() {
        let Some((mut e, show, id)) = waiting_on_the_probe() else {
            return;
        };
        // GO has returned, with the cue waiting for its file and nothing playing.
        assert!(e.active.is_empty());
        assert!(
            e.pending
                .iter()
                .any(|p| p.cue_id == id && p.reading.is_some())
        );
        assert!(e.is_active(), "the loop keeps running for it");
        assert!(matches!(e.status(id), CueStatus::PreWait { .. }));
        // Time passes meanwhile, and nothing else is held up.
        for _ in 0..5 {
            e.tick(&show, 0.1);
        }
        assert!(e.active.is_empty(), "still waiting for the file");
        // The answer comes in and the cue starts.
        e.probe.hold(false);
        run_until(&mut e, &show, "the cue to start", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        assert!(e.pending.is_empty(), "no longer waiting");
    }

    #[test]
    fn a_cue_waiting_for_its_file_can_be_stopped() {
        let Some((mut e, show, id)) = waiting_on_the_probe() else {
            return;
        };
        e.stop_cue(id, 0.0);
        assert!(e.pending.is_empty());
        e.probe.hold(false);
        run_for(&mut e, &show, 0.6);
        assert!(e.active.is_empty(), "it never starts once stopped");
        // Stop All does the same.
        let Some((mut e, show, _)) = waiting_on_the_probe() else {
            return;
        };
        e.stop_all(0.0);
        e.probe.hold(false);
        run_for(&mut e, &show, 0.6);
        assert!(e.active.is_empty() && !e.is_active());
    }

    #[test]
    fn a_file_that_cannot_be_read_says_so_instead_of_waiting_for_ever() {
        let mut e = engine_without_media();
        let Some((ff, _)) = crate::media::test_media("smpte_8s.mp4") else {
            return;
        };
        e.ff = Some(ff);
        let mut show = Show::default();
        let c = show.make_cue(CueType::Video, Some(PathBuf::from("/nowhere/gone.mp4")), 0);
        let id = c.id;
        show.cues.push(c);
        e.playhead = Some(id);
        e.go(&show);
        // A missing file is answered at once, so nothing waits.
        assert!(e.pending.is_empty() && e.active.is_empty());
        assert!(
            e.messages.iter().any(|(_, m)| m.contains("file not found")),
            "{:?}",
            e.messages
        );
    }

    #[test]
    fn a_slide_show_crossfades_through_its_slides_and_ends() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let slot = show.insert_slot(None, true, 0);
        let mut g = show.make_cue(CueType::Group, None, slot.at);
        if let CueKind::Group(gc) = &mut g.kind {
            gc.slides = Some(SlideShow {
                fade: 0.2,
                duration: 0.3,
                ..SlideShow::default()
            });
        }
        let gid = g.id;
        show.insert_cue(slot, g);
        show.add_slides(gid, vec![img.clone(), img.clone(), img]);
        let slides: Vec<CueId> = show.children(gid).iter().map(|c| c.id).collect();
        e.playhead = Some(gid);
        e.go(&show);
        // The first is up, alone.
        run_until(&mut e, &show, "slide 1 on screen", |e| {
            stack(e, out).iter().any(|l| l.0 == Some(slides[0]))
        });
        // The second fades in over it, and then the first is gone.
        run_until(&mut e, &show, "slide 2 on screen", |e| {
            stack(e, out).iter().any(|l| l.0 == Some(slides[1]))
        });
        run_until(&mut e, &show, "slide 1 gone", |e| {
            stack(e, out).iter().all(|l| l.0 != Some(slides[0]))
        });
        run_until(&mut e, &show, "slide 3 on screen", |e| {
            stack(e, out).iter().any(|l| l.0 == Some(slides[2]))
        });
        // The last is shown, fades out, and the show ends with nothing on screen.
        run_until(&mut e, &show, "the slide show to end", |e| {
            stack(e, out).is_empty() && !e.is_active()
        });
    }

    #[test]
    fn a_slide_show_that_advances_on_go_steps_forward_and_back_and_then_lets_go() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let slot = show.insert_slot(None, true, 0);
        let mut g = show.make_cue(CueType::Group, None, slot.at);
        if let CueKind::Group(gc) = &mut g.kind {
            gc.slides = Some(SlideShow {
                fade: 0.1,
                duration: 0.1,
                advance: Advance::OnGo,
            });
        }
        let gid = g.id;
        show.insert_cue(slot, g);
        show.add_slides(gid, vec![img.clone(), img.clone(), img]);
        let slides: Vec<CueId> = show.children(gid).iter().map(|c| c.id).collect();
        let only = |e: &Engine, n: usize| {
            let l = stack(e, out);
            l.iter().any(|l| l.0 == Some(slides[n]))
                && slides
                    .iter()
                    .enumerate()
                    .all(|(i, s)| i == n || l.iter().all(|l| l.0 != Some(*s)))
        };
        e.playhead = Some(gid);
        e.go(&show);
        // The first slide is up, and waits: nothing advances by itself.
        run_until(&mut e, &show, "slide 1 alone", |e| only(e, 0));
        for _ in 0..40 {
            e.tick(&show, 0.1);
        }
        assert!(only(&e, 0) && e.is_active(), "still on slide 1 after 4 s");
        // GO is the next slide; the one before is gone once it has faded in.
        e.go(&show);
        run_until(&mut e, &show, "slide 2 alone", |e| only(e, 1));
        // Back is the slide before.
        assert_eq!(e.deck_step(&show, false), DeckStep::Moved);
        run_until(&mut e, &show, "slide 1 alone again", |e| only(e, 0));
        // Back on the first slide stays there.
        assert_eq!(e.deck_step(&show, false), DeckStep::AtEnd);
        e.go(&show);
        e.go(&show);
        run_until(&mut e, &show, "slide 3 alone", |e| only(e, 2));
        // On the last slide, forward lets go (GO is for the next cue) and the
        // deck no longer takes the buttons.
        assert_eq!(e.deck_step(&show, true), DeckStep::AtEnd);
        assert_eq!(e.deck_step(&show, false), DeckStep::NoDeck);
    }

    #[test]
    fn go_to_a_cue_and_a_lists_own_go_fire_that_cue_not_the_next_slide_of_a_deck() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let slot = show.insert_slot(None, true, 0);
        let mut g = show.make_cue(CueType::Group, None, slot.at);
        if let CueKind::Group(gc) = &mut g.kind {
            gc.slides = Some(SlideShow {
                fade: 0.1,
                duration: 0.1,
                advance: Advance::OnGo,
            });
        }
        let gid = g.id;
        show.insert_cue(slot, g);
        show.add_slides(gid, vec![img.clone(), img.clone(), img.clone()]);
        let slides: Vec<CueId> = show.children(gid).iter().map(|c| c.id).collect();
        let other = image_cue(&mut show, &img, Transition::Crossfade, 0.1);
        e.playhead = Some(gid);
        e.go(&show);
        run_until(&mut e, &show, "slide 1 on screen", |e| {
            stack(e, out).iter().any(|l| l.0 == Some(slides[0]))
        });
        // The playhead is on `other` now. A plain GO would show slide 2; a GO
        // that asks for this cue (OSC "go cue", MSC, the list's own GO) fires it.
        assert_eq!(e.playhead, Some(other));
        e.go_playhead(&show);
        run_until(&mut e, &show, "the asked-for cue on screen", |e| {
            stack(e, out).iter().any(|l| l.0 == Some(other))
        });
        assert!(
            stack(&e, out).iter().all(|l| l.0 != Some(slides[1])),
            "the deck must not have stepped"
        );
    }

    #[test]
    fn a_cue_lists_own_go_fires_its_cue_while_a_deck_in_another_list_is_on() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let slot = show.insert_slot(None, true, 0);
        let mut g = show.make_cue(CueType::Group, None, slot.at);
        if let CueKind::Group(gc) = &mut g.kind {
            gc.slides = Some(SlideShow {
                fade: 0.1,
                duration: 0.1,
                advance: Advance::OnGo,
            });
        }
        let gid = g.id;
        show.insert_cue(slot, g);
        show.add_slides(gid, vec![img.clone(), img.clone()]);
        let slides: Vec<CueId> = show.children(gid).iter().map(|c| c.id).collect();
        // A cue of its own in a second list.
        let second = show.add_list("Second");
        let other = image_cue(&mut show, &img, Transition::Crossfade, 0.1);
        show.cues.iter_mut().find(|c| c.id == other).unwrap().list = second;
        show.normalize_lists();
        e.playhead = Some(gid);
        e.go(&show);
        run_until(&mut e, &show, "slide 1 on screen", |e| {
            stack(e, out).iter().any(|l| l.0 == Some(slides[0]))
        });
        e.go_list(&show, second);
        run_until(&mut e, &show, "the second list's cue on screen", |e| {
            stack(e, out).iter().any(|l| l.0 == Some(other))
        });
        assert!(
            stack(&e, out).iter().all(|l| l.0 != Some(slides[1])),
            "the deck must not have stepped"
        );
        assert_eq!(e.active_list, 0, "the list being worked is left as it was");
    }

    #[test]
    fn a_live_audio_cue_with_no_input_says_so_and_ends() {
        let mut show = Show::default();
        let mut cue = show.make_cue(CueType::LiveAudio, None, 0);
        if let CueKind::LiveAudio(c) = &mut cue.kind {
            // An input that no computer has.
            c.device = Some("no such input".into());
        }
        let id = cue.id;
        show.cues.push(cue);
        let (audio, _lost) = AudioOut::with_working_device();
        let mut e = Engine::for_tests();
        e.audio = audio;
        e.playhead = Some(id);
        e.go(&show);
        e.tick(&show, 0.01);
        assert!(!e.is_active(), "it can't play, so it is not left running");
        assert!(
            e.messages.iter().any(|(_, l)| l.contains("no such input")),
            "{:?}",
            e.messages
        );
    }

    #[test]
    fn picture_effects_follow_their_keyframes_as_the_cue_plays() {
        use crate::show::{Effect, EffectKind};
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        let a = image_cue(&mut show, &img, Transition::Cut, 0.0);
        let i = show.cue_index(a).unwrap();
        let mut blur = Effect::new(EffectKind::Blur);
        blur.p[0].set_key(0.0, 0.0);
        blur.p[0].set_key(1.0, 40.0);
        show.cues[i]
            .kind
            .media_mut()
            .unwrap()
            .effects
            .push(blur.clone());
        e.playhead = Some(a);
        e.go(&show);
        run_until(&mut e, &show, "the picture on screen", |e| {
            !e.layers(out).is_empty()
        });
        let early = e.layers(out)[0].fx.blur;
        run_for(&mut e, &show, 0.5);
        let mid = e.layers(out)[0].fx.blur;
        run_for(&mut e, &show, 0.8);
        let late = e.layers(out)[0].fx.blur;
        assert!(
            early < 15.0 && mid > early && late >= mid,
            "{early} {mid} {late}"
        );
        assert!((late - 40.0).abs() < 0.5, "held at the last key: {late}");
        // Editing an effect while it plays reaches the picture at once.
        blur.p[0].keys.clear();
        blur.p[0].value = 3.0;
        show.cues[i].kind.media_mut().unwrap().effects = vec![blur];
        run_for(&mut e, &show, 0.1);
        assert_eq!(e.layers(out)[0].fx.blur, 3.0);
        show.cues[i].kind.media_mut().unwrap().effects.clear();
        run_for(&mut e, &show, 0.1);
        assert!(e.layers(out)[0].fx.is_none());
    }

    /// A control cue acting on `target`, appended to the list.
    fn control_cue(show: &mut Show, action: ControlAction, target: CueId) -> CueId {
        let mut c = show.make_cue(CueType::Control, None, show.cues.len());
        c.kind = CueKind::Control(ControlCue {
            action,
            target: Some(target),
            ..Default::default()
        });
        let id = c.id;
        show.cues.push(c);
        id
    }

    #[test]
    fn a_start_cue_fires_its_target_and_a_memo_does_nothing() {
        let mut show = Show::default();
        let w = wait_cue(&mut show, 30.0, ContinueMode::DoNotContinue);
        let start = control_cue(&mut show, ControlAction::Start, w);
        let mut memo = show.make_cue(CueType::Control, None, show.cues.len());
        memo.kind = CueKind::Control(ControlCue {
            action: ControlAction::Memo,
            target: None,
            ..Default::default()
        });
        let memo_id = memo.id;
        show.cues.push(memo);
        let mut e = engine_without_media();
        // The playhead is on the memo; the start cue is fired from elsewhere.
        e.playhead = Some(memo_id);
        e.go(&show);
        assert!(e.active.is_empty(), "a memo does nothing");
        e.fire(&show, start);
        assert!(playing(&e, w));
        // It took no time itself and left nothing running.
        assert!(!playing(&e, start));
    }

    /// The one problem a circle of cues reported, naming the cue `id`.
    fn said_circle(e: &Engine, show: &Show, id: CueId) {
        let number = &show.cue(id).unwrap().number;
        let circles: Vec<&String> = e
            .messages
            .iter()
            .map(|m| &m.1)
            .filter(|m| m.contains("no wait"))
            .collect();
        assert_eq!(circles.len(), 1, "said once: {:?}", e.messages);
        assert!(
            circles[0].starts_with(&format!("Cue {number} (")),
            "names the cue: {}",
            circles[0]
        );
    }

    /// After a circle was cut, the engine goes on as before: nothing is left
    /// queued, and the next cue fired starts.
    fn goes_on_after_a_circle(e: &mut Engine, show: &mut Show) {
        assert!(!e.firing && e.fire_queue.is_empty());
        for _ in 0..3 {
            e.tick(show, 0.1);
        }
        let w = wait_cue(show, 30.0, ContinueMode::DoNotContinue);
        e.fire(show, w);
        assert!(playing(e, w));
    }

    #[test]
    fn two_start_cues_that_start_each_other_stop_and_say_so() {
        let mut show = Show::default();
        let a = control_cue(&mut show, ControlAction::Start, CueId(0));
        let b = control_cue(&mut show, ControlAction::Start, a);
        let i = show.cue_index(a).unwrap();
        if let CueKind::Control(c) = &mut show.cues[i].kind {
            c.target = Some(b);
        }
        let mut e = engine_without_media();
        // Before R1's guard this never returned.
        e.fire(&show, a);
        said_circle(&e, &show, a);
        goes_on_after_a_circle(&mut e, &mut show);
    }

    #[test]
    fn a_looped_section_of_instant_cues_stops_and_says_so() {
        let mut show = Show::default();
        // A memo, a send, an empty group, each going on to the next, and a
        // Start cue back to the top: nothing in the circle waits.
        let mut memo = show.make_cue(CueType::Control, None, show.cues.len());
        memo.kind = CueKind::Control(ControlCue {
            action: ControlAction::Memo,
            target: None,
            ..Default::default()
        });
        let top = memo.id;
        show.cues.push(memo);
        let send = show.make_cue(CueType::Send, None, show.cues.len());
        show.cues.push(send);
        let empty = show.make_cue(CueType::Group, None, show.cues.len());
        show.cues.push(empty);
        for c in &mut show.cues {
            c.continue_mode = ContinueMode::AutoContinue;
        }
        control_cue(&mut show, ControlAction::Start, top);
        let mut e = engine_without_media();
        e.playhead = Some(top);
        // Before R1's guard this never returned.
        e.go(&show);
        said_circle(&e, &show, top);
        goes_on_after_a_circle(&mut e, &mut show);
    }

    #[test]
    fn a_long_chain_of_auto_continues_fires_every_cue() {
        // Longer than a cap of 1,000 cues a press would allow.
        let mut show = Show::default();
        let ids: Vec<CueId> = (0..1500)
            .map(|_| wait_cue(&mut show, 30.0, ContinueMode::AutoContinue))
            .collect();
        let mut e = engine_without_media();
        e.playhead = Some(ids[0]);
        e.go(&show);
        assert!(ids.iter().all(|id| playing(&e, *id)));
        assert!(!e.messages.iter().any(|m| m.1.contains("no wait")));
    }

    #[test]
    fn a_group_with_many_children_starts_them_all() {
        // Started all together by its timeline's run, and, as a slide show
        // set to start all together, through the queue `fire` keeps.
        for slides in [false, true] {
            let mut show = Show::default();
            let (g, kids) = group(&mut show, GroupMode::Timeline, &[30.0; 1500]);
            if slides {
                let i = show.cue_index(g).unwrap();
                if let CueKind::Group(gc) = &mut show.cues[i].kind {
                    gc.slides = Some(SlideShow {
                        fade: 0.0,
                        duration: 5.0,
                        advance: Advance::Automatic,
                    });
                }
            }
            let mut e = engine_without_media();
            e.fire(&show, g);
            assert!(kids.iter().all(|id| playing(&e, *id)), "slides: {slides}");
            assert!(!e.messages.iter().any(|m| m.1.contains("no wait")));
        }
    }

    #[test]
    fn a_cue_may_be_started_twice_by_one_go() {
        // GO on a memo that goes on to two Start cues, each starting the
        // same cue (already playing once when the second does).
        let mut show = Show::default();
        let w = wait_cue(&mut show, 30.0, ContinueMode::DoNotContinue);
        let mut memo = show.make_cue(CueType::Control, None, show.cues.len());
        memo.kind = CueKind::Control(ControlCue {
            action: ControlAction::Memo,
            target: None,
            ..Default::default()
        });
        memo.continue_mode = ContinueMode::AutoContinue;
        let top = memo.id;
        show.cues.push(memo);
        let s1 = control_cue(&mut show, ControlAction::Start, w);
        control_cue(&mut show, ControlAction::Start, w);
        let i = show.cue_index(s1).unwrap();
        show.cues[i].continue_mode = ContinueMode::AutoContinue;
        let mut e = engine_without_media();
        e.playhead = Some(top);
        e.go(&show);
        let copies = e.active.iter().filter(|a| a.cue_id == w).count();
        assert_eq!(copies, 2, "each Start cue's");
        assert!(!e.messages.iter().any(|m| m.1.contains("no wait")));
    }

    #[test]
    fn pause_holds_one_cue_while_the_rest_go_on_and_resume_lets_it_go() {
        let mut show = Show::default();
        let a = wait_cue(&mut show, 30.0, ContinueMode::DoNotContinue);
        let b = wait_cue(&mut show, 30.0, ContinueMode::DoNotContinue);
        let pause = control_cue(&mut show, ControlAction::Pause, a);
        let resume = control_cue(&mut show, ControlAction::Resume, a);
        let mut e = engine_without_media();
        e.fire(&show, a);
        e.fire(&show, b);
        e.tick(&show, 1.0);
        e.fire(&show, pause);
        e.tick(&show, 1.0);
        e.tick(&show, 1.0);
        let at = |e: &Engine, id| e.active.iter().find(|x| x.cue_id == id).unwrap().elapsed;
        assert_eq!(at(&e, a), 1.0, "held");
        assert_eq!(at(&e, b), 3.0, "the other goes on");
        // A global pause and resume leaves the held one held.
        e.set_paused(true);
        e.set_paused(false);
        e.tick(&show, 1.0);
        assert_eq!(at(&e, a), 1.0);
        e.fire(&show, resume);
        e.tick(&show, 1.0);
        assert_eq!(at(&e, a), 2.0);
        // Pausing what isn't playing says so and nothing breaks.
        e.stop_all(0.0);
        e.fire(&show, pause);
        assert!(e.messages.iter().any(|(_, m)| m.contains("is not playing")));
    }

    #[test]
    fn goto_moves_the_playhead_and_arm_and_disarm_ask_the_show_for_the_change() {
        let mut show = Show::default();
        let a = wait_cue(&mut show, 1.0, ContinueMode::DoNotContinue);
        let b = wait_cue(&mut show, 1.0, ContinueMode::DoNotContinue);
        let goto = control_cue(&mut show, ControlAction::GoTo, b);
        let disarm = control_cue(&mut show, ControlAction::Disarm, a);
        let arm = control_cue(&mut show, ControlAction::Arm, a);
        let mut e = engine_without_media();
        e.playhead = Some(a);
        e.fire(&show, goto);
        assert_eq!(e.playhead, Some(b));
        assert!(!playing(&e, b), "go to does not fire it");
        e.fire(&show, disarm);
        e.fire(&show, arm);
        assert_eq!(
            e.take_show_edits(),
            vec![ShowEdit::Arm(a, false), ShowEdit::Arm(a, true)]
        );
        assert!(e.take_show_edits().is_empty());
        // A control cue with no target says so.
        let mut none = show.make_cue(CueType::Control, None, show.cues.len());
        none.kind = CueKind::Control(ControlCue::default());
        let none_id = none.id;
        show.cues.push(none);
        e.fire(&show, none_id);
        assert!(
            e.messages
                .iter()
                .any(|(_, m)| m.contains("no cue to act on"))
        );
    }

    #[test]
    fn load_gets_a_cue_ready_and_reset_forgets_it_and_stops_it() {
        let Some((mut e, img)) = engine_with_image() else {
            return;
        };
        let mut show = Show::default();
        let out = show.outputs[0].id;
        // Far down the list, so the playhead doesn't prepare it by itself.
        let first = wait_cue(&mut show, 1.0, ContinueMode::DoNotContinue);
        let target = image_cue(&mut show, &img, Transition::Cut, 0.0);
        let load = control_cue(&mut show, ControlAction::Load, target);
        let reset = control_cue(&mut show, ControlAction::Reset, target);
        e.playhead = Some(first);
        e.update_preload(&show);
        assert!(!e.is_prepared(target));
        e.fire(&show, load);
        run_until(&mut e, &show, "the load", |e| e.is_prepared(target));
        // Fired, it uses what was ready; it is on screen.
        e.fire(&show, target);
        run_until(&mut e, &show, "on screen", |e| stack(e, out).len() == 1);
        // Reset stops it and forgets any load.
        e.fire(&show, load);
        e.fire(&show, reset);
        run_for(&mut e, &show, 0.1);
        assert!(stack(&e, out).is_empty() && !e.is_prepared(target));
        e.update_preload(&show);
        assert!(!e.is_prepared(target), "the reset cancelled the load");
    }

    #[test]
    fn devamp_plays_a_looping_sound_on_past_its_out_point() {
        let Some((ff, wav)) = crate::media::test_media("tone_5s.wav") else {
            return;
        };
        let mut e = engine_without_media();
        e.audio = AudioOut::with_playing_device();
        e.ff = Some(ff);
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Audio, Some(wav), 0);
        let m = c.kind.media_mut().unwrap();
        m.loop_media = true;
        m.end = Some(1.0);
        m.play_on = true;
        let id = c.id;
        show.cues.push(c);
        let devamp = control_cue(&mut show, ControlAction::Devamp, id);
        e.playhead = Some(id);
        e.go(&show);
        run_until(&mut e, &show, "the loop to start", |e| {
            e.active.first().is_some_and(|a| a.started)
        });
        assert!(e.active[0].loops_forever());
        e.fire(&show, devamp);
        let a = &e.active[0];
        assert!(!a.loops_forever(), "it has an end now");
        // The end of this pass and then the 4 s that are left of the file.
        let end = a.duration.unwrap();
        assert!((5.0 - 1e-6..7.0).contains(&end), "{end}");
        run_until_within(&mut e, &show, "it to play to the end", 40, |e| {
            matches!(e.status(id), CueStatus::Idle)
        });
    }

    #[test]
    fn devamp_lets_a_loop_finish_its_pass_and_end() {
        let Some((mut e, mut show, _, _)) = playing_video(true) else {
            return;
        };
        let id = show.cues[0].id;
        let devamp = control_cue(&mut show, ControlAction::Devamp, id);
        run_for(&mut e, &show, 0.3);
        assert!(e.active[0].loops_forever());
        e.fire(&show, devamp);
        assert!(!e.active[0].loops_forever(), "it now has an end");
        let end = e.active[0].duration.unwrap();
        assert!((end - 10.0).abs() < 0.5, "the end of the pass: {end}");
        // ...and it does end there, rather than going round unseen.
        e.active[0].elapsed = end;
        run_for(&mut e, &show, 1.5);
        assert!(e.active.is_empty(), "the devamped loop ended");
        // Devamping what is not a loop says so.
        e.stop_all(0.0);
        e.fire(&show, devamp);
        assert!(e.messages.iter().any(|(_, m)| m.contains("not a loop")));
    }
}
