//! The computers playing together (stage 4a of `.claude/notes/network-plan.md`,
//! D6): what the primary tells its computers and how each keeps to it.
//!
//! - Every operator input that changes playback on the primary (GO, a cue
//!   fired, stopped or faded, Stop All, pause, each timeline verb, a remote's,
//!   a hotkey's) is caught by the engine's gate (`Engine::net_take`) as a
//!   `Command`, given a shared time `at` a lead ahead, sent to the followers
//!   (`Timed`, acknowledged, sent again until it is) and done by the primary
//!   itself at the same time (`Leader`).
//! - A follower does each at its time by its shared clock (`Follower::step`):
//!   it ticks its engine to that time, does it, then ticks on. One that came
//!   late is done at once and placed as though it had been done in time.
//! - The primary sends what it is playing a few times a second (`PlayState`,
//!   the heartbeat): cues with the shared time their own time was 0, each
//!   timeline's run and clock, the playheads. A follower that differs corrects
//!   itself (`Engine::net_correct`), which is also how a computer that joins or
//!   restarts mid-show comes into step. A difference is acted on only when it
//!   is seen twice in a row and no command is still to be done, so a correction
//!   never fights a command in flight.
//!
//! Nothing here touches a socket: the app (`app.rs::pass_net`, `pass_show`)
//! moves the messages, and the tests (`play_tests.rs`) move them through a
//! simulated network.

use crate::engine::{Engine, NetCorrection};
use crate::net::node::NodeId;
use crate::show::{ControlAction, CueId, Curve, Show};
use crate::stage3d::{Placement, SurfaceId};
use crate::timeline::{PauseFreeze, TimelineKey};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// An operator's input that changes playback, as it is done on every computer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    /// GO on `list` with its playhead at `playhead` (as they were when pressed).
    Go {
        list: u32,
        playhead: Option<CueId>,
    },
    /// The cue at the playhead, whatever slide show is on.
    GoPlayhead {
        list: u32,
        playhead: Option<CueId>,
    },
    GoList {
        list: u32,
    },
    Fire {
        cue: CueId,
    },
    StopCue {
        cue: CueId,
        fade: f64,
    },
    FadeOutCue {
        cue: CueId,
    },
    StopAll {
        fade: f64,
    },
    Panic,
    ResetAll,
    SetPaused {
        paused: bool,
    },
    /// A playing cue's instance, as the `nth` (by start) playing of that cue.
    StopInstance {
        cue: CueId,
        nth: usize,
        fade: f64,
    },
    FadeOutInstance {
        cue: CueId,
        nth: usize,
    },
    Seek {
        cue: CueId,
        nth: usize,
        to: f64,
    },
    /// A control action on a cue from outside the show (a remote, the menu).
    Control {
        /// (An action a later NewQ adds reads as `Memo`: nothing done.)
        #[serde(deserialize_with = "lenient_action")]
        action: ControlAction,
        target: CueId,
        from: String,
    },
    TimelineRun {
        key: TimelineKey,
    },
    TimelineSeek {
        key: TimelineKey,
        pos: f64,
        picture: bool,
    },
    TimelineRunFrom {
        key: TimelineKey,
        pos: f64,
    },
    TimelinePause {
        key: TimelineKey,
        freeze: PauseFreeze,
        clips: Vec<CueId>,
        live: bool,
        waits_for_go: bool,
    },
    TimelineStop {
        key: TimelineKey,
        fade: f64,
    },
    TimelineGoOne {
        key: TimelineKey,
    },
    TimelineContinue {
        key: TimelineKey,
    },
    TimelineLeave {
        key: TimelineKey,
    },
    /// Put a 3D stage screen at a place at once (*Put at*: a jump, no ramp).
    /// An older NewQ reads it as `Unknown` and leaves its screens alone.
    PutScreen {
        screen: SurfaceId,
        at: Placement,
    },
    /// Put a variant set's choice in use (`show::variants`): cues started
    /// after it play that choice's files. An older NewQ reads it as `Unknown`
    /// (and switches with the show it is sent).
    Choose {
        set: u32,
        choice: u32,
    },
    /// Forget which cues have played (the cue list's played marks,
    /// `Engine::played`). An older NewQ reads it as `Unknown`.
    ClearPlayed,
    /// A command a later NewQ sends that this one doesn't know: acknowledged
    /// and not done (a frame that can't be read would close the session).
    #[serde(other)]
    Unknown,
}

/// A control action, or `Memo` (which does nothing) for one a later NewQ adds:
/// the command is still acknowledged and the session stays up.
fn lenient_action<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ControlAction, D::Error> {
    use serde::de::IntoDeserializer;
    let word = String::deserialize(d)?;
    let known: Result<ControlAction, serde::de::value::Error> =
        ControlAction::deserialize(word.as_str().into_deserializer());
    Ok(known.unwrap_or(ControlAction::Memo))
}

impl Command {
    /// Whether it starts something: a GO, a cue fired, a timeline run, put
    /// at a time or gone on (the show has started: `Follower::saw_start`).
    pub fn starts(&self) -> bool {
        matches!(
            self,
            Command::Go { .. }
                | Command::GoPlayhead { .. }
                | Command::GoList { .. }
                | Command::Fire { .. }
                | Command::TimelineRun { .. }
                | Command::TimelineSeek { .. }
                | Command::TimelineRunFrom { .. }
                | Command::TimelineGoOne { .. }
                | Command::TimelineContinue { .. }
        )
    }

    /// The cue it will start, to be got ready on arrival (a cold FFmpeg start
    /// is the real floor of the lead, as the trial found).
    pub fn will_start(&self, show: &Show) -> Option<CueId> {
        match self {
            Command::Fire { cue } => Some(*cue),
            Command::Go { playhead, .. } | Command::GoPlayhead { playhead, .. } => playhead
                .and_then(|p| show.cue_index(p))
                .and_then(|i| show.go_from(i))
                .map(|i| show.cues[i].id),
            _ => None,
        }
    }
}

/// A command and the shared time it is to be done at. `epoch` is the
/// primary's run (a new one each time it starts), `seq` counts its commands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Timed {
    pub epoch: u64,
    pub seq: u64,
    pub at: f64,
    pub cmd: Command,
}

/// A cue playing, as the heartbeat has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CueNow {
    pub cue: CueId,
    /// The shared time its own time was 0 (its time is `now - anchor`).
    pub anchor: f64,
    /// Fading out to its end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopping: bool,
    /// Its sound, playing on this computer: the shared time at which the
    /// sound's own time was 0 by what its device has been sent (it keeps to
    /// `anchor` within `audio::SOUND_SLACK`). For the network test; a NewQ
    /// before 0.24.2 neither sends nor reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<f64>,
    /// A cue playing as slices (`media::slices`): the slices it has left
    /// (devamped), each `[slice, after how many passes]`, so a follower that
    /// starts it part way, or missed a devamp, plays the same course. Unwritten
    /// when none; a value this NewQ can't read is none.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_left"
    )]
    pub left: Vec<[u32; 2]>,
}

/// `CueNow::left`, or none when a later NewQ writes it some other way.
fn lenient_left<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<[u32; 2]>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// Where a timeline's run is, as the heartbeat has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunWord {
    Stopped,
    Cueing,
    Running,
    Paused,
    /// A word a later NewQ sends that this one doesn't know: nothing to
    /// compare with (as while cueing).
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunNow {
    pub key: TimelineKey,
    pub state: RunWord,
    /// Its clock at the heartbeat's time.
    pub pos: f64,
    /// While it runs: the shared time its clock was at 0.
    #[serde(default)]
    pub anchor: Option<f64>,
}

/// The heartbeat: what the primary is playing at shared time `time`, after
/// its command `seq` of run `epoch`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayState {
    pub epoch: u64,
    pub seq: u64,
    pub time: f64,
    /// The hash of the show it plays (`show_hash`): a follower compares only
    /// with the same show.
    pub show: u64,
    pub paused: bool,
    pub list: u32,
    pub playhead: Option<CueId>,
    /// The other lists' playheads.
    #[serde(default)]
    pub playheads: Vec<(u32, Option<CueId>)>,
    pub cues: Vec<CueNow>,
    pub runs: Vec<RunNow>,
    /// The primary has started a cue (or put a timeline's picture up) since
    /// its show was opened (`Engine::started_since_show`: not a test's, not
    /// an earlier show's): the show has started, so a display computer's start-up card
    /// is gone for good (`Follower::saw_start`). A NewQ before 0.24.5 neither
    /// sends nor reads it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub started: bool,
    /// Where each moved screen is (mapping plan 4.2; `Engine::net_state`):
    /// a computer that joins late, or a backup that takes control, has them
    /// from here. Left out when none is moved; an older NewQ neither sends
    /// nor reads it. Read leniently: an entry this NewQ can't read is left
    /// out, never the whole heartbeat.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::show::compat::lenient_vec"
    )]
    pub screens: Vec<ScreenNow>,
    /// Each bus a fade cue has moved (`engine/buses.rs`): a computer that
    /// joins late has it faded too. Left out when none is; read leniently.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::show::compat::lenient_vec"
    )]
    pub buses: Vec<BusNow>,
    /// Each playing cue whose sound a fade cue has moved in the room
    /// (`engine/place.rs`): a computer that joins late has it moved too.
    /// Left out when none is; read leniently.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::show::compat::lenient_vec"
    )]
    pub places: Vec<PlaceNow>,
    /// Each value set from outside (OSC, a MIDI fader) that a playing cue
    /// holds or that is still on its way to the followers
    /// (`engine/outside.rs`): each follower glides there by its own clock,
    /// and one that joins late has it. Left out when none is; read leniently
    /// (an older NewQ neither sends nor reads it).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::show::compat::lenient_vec"
    )]
    pub outside: Vec<OutsideNow>,
    /// The groups' random state (`engine/draws.rs`): the seed and each
    /// group's count. Every computer draws the same child from them; a
    /// follower takes them from here (at once the first time, after that when
    /// they differ at two heartbeats in a row), so one that joins late or
    /// restarts picks as the primary does from its next draw. Read leniently;
    /// an older NewQ neither sends nor reads it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::show::compat::lenient"
    )]
    pub draws: Option<crate::engine::draws::Draws>,
    /// The variant choice each set plays on the primary (`show::variants`,
    /// `Engine::chosen`) as `(set, choice)`: a follower that joins late, takes
    /// another show or missed a switch plays the same choice from then (taken
    /// when it has done what the primary had). Left out when none; read
    /// leniently; an older NewQ neither sends nor reads it.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::show::compat::lenient"
    )]
    pub choices: Vec<(u32, u32)>,
    /// The override controls' masters away from normal (`crate::masters`):
    /// each follower glides to them by its own clock, and one that joins late
    /// has them. Left out while all are normal (so an empty list puts them
    /// all back); read leniently, an entry this NewQ can't read left out; an
    /// older NewQ neither sends nor reads it.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::show::compat::lenient_vec"
    )]
    pub masters: Vec<crate::masters::MasterNow>,
}

/// The masters, sent the moment they change (`Leader::masters`, at most
/// `OUTSIDE_EVERY` apart while a fader is moved), so a blackout reaches the
/// displays without waiting for a heartbeat. The heartbeat carries the same
/// list. An older NewQ reads it as `Msg::Unknown` and lets it go.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MastersBeat {
    pub epoch: u64,
    /// The primary's shared time when it said this: an older list is never
    /// taken after a newer one.
    pub time: f64,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::show::compat::lenient_vec"
    )]
    pub masters: Vec<crate::masters::MasterNow>,
}

/// Values set from outside between heartbeats (`Leader::outside`): every one
/// told now, at most `OUTSIDE_EVERY` apart, so a fader's sweep reaches the
/// followers smoothly without a heartbeat for each move (a heartbeat is
/// judged, and its guards count heartbeats). An older NewQ reads it as
/// `Msg::Unknown` and lets it go; the heartbeat carries the same list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutsideBeat {
    pub epoch: u64,
    /// The last command done on the primary when it said this.
    pub seq: u64,
    pub time: f64,
    /// The primary's show (its hash).
    pub show: u64,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::show::compat::lenient_vec"
    )]
    pub values: Vec<OutsideNow>,
}

/// Values set from outside go at most this often between heartbeats (30 a
/// second: a fader read faster is seen as smoothly, each follower gliding).
pub const OUTSIDE_EVERY: f64 = 1.0 / 30.0;

/// A value set from outside, as the heartbeat has it: on the `nth` instance
/// of `cue` still playing (in the order they started), `target` at `to`;
/// `keep`: held (Show mode: the cue itself says another value).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutsideNow {
    pub cue: CueId,
    pub nth: u32,
    /// The instance's anchor (the shared time its own time was 0): what
    /// names it on every computer, however many of the cue's are fading out
    /// on each. None from an earlier NewQ: `nth` then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<f64>,
    pub target: crate::show::ValueTarget,
    pub to: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep: bool,
}

/// A moved sound, as the heartbeat has it: where it is at the heartbeat's
/// time (x, y, z, spread) and, while a move is under way, each part's move
/// (its own time left and curve).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceNow {
    pub cue: CueId,
    pub at: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moves: Option<[crate::show::PartMove; 4]>,
}

/// A faded bus, as the heartbeat has it: its level at the heartbeat's time
/// and, while a fade is under way, where it goes and how long it has left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BusNow {
    pub bus: crate::show::BusId,
    pub level_db: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f32>,
    #[serde(default)]
    pub left: f64,
    #[serde(default, deserialize_with = "crate::show::compat::lenient")]
    pub curve: Curve,
}

/// A moved screen, as the heartbeat has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScreenNow {
    pub screen: SurfaceId,
    /// Where it is at the heartbeat's time.
    pub at: Placement,
    /// Its numbers still on their way (each from where it was, by its own
    /// cue): with these a computer works out where it is at any time.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::show::compat::lenient_vec"
    )]
    pub moving: Vec<AxisMove>,
}

/// One number of a screen's placement on its way (`show::screen::AXES`'
/// order: x, y, z, turn, tilt, roll): from `from` at shared time `anchor` to
/// `to` at `anchor + duration`, along `curve`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AxisMove {
    /// Which number (one past the six, from a later NewQ, is passed by).
    pub axis: u8,
    pub from: f32,
    pub to: f32,
    pub anchor: f64,
    pub duration: f64,
    /// (A curve a later NewQ adds reads as the S-curve.)
    #[serde(default, deserialize_with = "crate::show::compat::lenient")]
    pub curve: Curve,
    /// Its clock stands (the show paused, its timeline at a pause): it is
    /// where the heartbeat's time has it, not run on to a later one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub standing: bool,
}

impl PlayState {
    /// Whether this heartbeat shows the show has started: said so, or
    /// something plays (an older primary doesn't say).
    pub fn shows_start(&self) -> bool {
        self.started
            || !self.cues.is_empty()
            || self.runs.iter().any(|r| r.state != RunWord::Stopped)
    }
}

/// A piece of the show (its JSON, cut so that a large show never makes one
/// large frame that commands would wait behind).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShowPart {
    pub version: u64,
    /// Of the whole JSON (`show_hash`).
    pub hash: u64,
    pub part: u32,
    pub parts: u32,
    pub data: String,
    /// Which show it is on the primary (`show_identity`): the same through
    /// its edits and saves, another for another show opened (or a run of
    /// the primary). A follower forgets its played marks when it changes.
    /// 0 (unwritten) from an older NewQ, which neither sends nor reads it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub show: u64,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

/// A follower given the primary's show `id` (`ShowPart::show`), having
/// followed `followed` until now: whether it is another show than that one,
/// whose played marks are to be forgotten. Notes `id` as followed. 0 (an
/// older primary's) and the first show taken (the marks went when it started
/// to follow) are not.
pub fn another_show(followed: &mut Option<u64>, id: u64) -> bool {
    if id == 0 {
        return false;
    }
    let other = followed.is_some_and(|old| old != id);
    *followed = Some(id);
    other
}

/// The show the primary has open, as `ShowPart::show` names it: this run of
/// NewQ and its show's epoch (`UiState::show_epoch`), never 0.
pub fn show_identity(epoch: u64) -> u64 {
    static RUN: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let run = *RUN.get_or_init(crate::net::node::random_u64);
    show_hash(&format!("{run:016x}/{epoch}")).max(1)
}

/// The size of a show piece (characters of JSON).
pub const SHOW_PART: usize = 256 * 1024;

/// A hash of the show's JSON (FNV-1a, 64 bits): the same on every computer.
pub fn show_hash(json: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in json.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The show's JSON cut into pieces.
pub fn show_parts(version: u64, json: &str) -> Vec<ShowPart> {
    let hash = show_hash(json);
    let mut pieces = Vec::new();
    let mut rest = json;
    while !rest.is_empty() {
        let mut cut = rest.len().min(SHOW_PART);
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        pieces.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    if pieces.is_empty() {
        pieces.push("");
    }
    let parts = pieces.len() as u32;
    pieces
        .into_iter()
        .enumerate()
        .map(|(i, d)| ShowPart {
            version,
            hash,
            part: i as u32,
            parts,
            data: d.to_string(),
            show: 0,
        })
        .collect()
}

/// A follower putting a show together from its pieces.
#[derive(Default)]
pub struct ShowAssembly {
    version: u64,
    hash: u64,
    got: BTreeMap<u32, String>,
    parts: u32,
}

impl ShowAssembly {
    /// Take a piece; the whole JSON (checked against its hash) once all are in.
    /// A piece of a newer version starts again; of an older one is dropped.
    pub fn take(&mut self, p: ShowPart) -> Option<(u64, u64, String)> {
        if p.version != self.version || p.hash != self.hash {
            if p.version < self.version && !self.got.is_empty() {
                return None;
            }
            self.version = p.version;
            self.hash = p.hash;
            self.parts = p.parts;
            self.got.clear();
        }
        if p.part >= p.parts {
            return None;
        }
        self.got.insert(p.part, p.data);
        if self.got.len() as u32 != self.parts {
            return None;
        }
        let json: String = std::mem::take(&mut self.got).into_values().collect();
        (show_hash(&json) == self.hash).then_some((self.version, self.hash, json))
    }
}

/// A follower reading the show the primary sent (or the one it kept from
/// last time), put right as a loaded show is. A show from a newer primary
/// reads too (`show::compat`): its cues of kinds this NewQ doesn't know are
/// there, can't play, and a command that names one does nothing here; the
/// second number is how many there are.
pub fn read_show(json: &str) -> serde_json::Result<(Show, usize)> {
    let mut show: Show = serde_json::from_str(json)?;
    show.sanitize_stage();
    let unknown = show.cues.iter().filter(|c| !c.kind.plays_here()).count();
    Ok((show, unknown))
}

/// How far ahead a command is timed, from the worst recent round trip to the
/// followers (seconds): 50 ms on a show LAN (the network needs a few; the rest
/// is for a busy main loop and getting media ready), more as the round trip
/// grows, at most 400 ms. On Wi-Fi at least 300 ms (its holds of 100 ms and
/// more, with a packet lost, as the trial found).
pub fn lead_for(worst_rtt: Option<f64>, wifi: bool) -> f64 {
    let rtt = worst_rtt.filter(|r| r.is_finite()).unwrap_or(0.0).max(0.0);
    let lead = (0.04 + 3.0 * rtt).clamp(LEAD_MIN, LEAD_MAX);
    if wifi { lead.max(0.3) } else { lead }
}

pub const LEAD_MIN: f64 = 0.05;
pub const LEAD_MAX: f64 = 0.4;
/// A command not acknowledged is sent again this often (seconds of shared time).
pub const RESEND: f64 = 0.25;
/// And given up on this long after its time (the heartbeat sees to the rest).
pub const GIVE_UP: f64 = 10.0;
/// The heartbeat's pace (seconds).
pub const BEAT: f64 = 0.25;

/// The primary's side.
pub struct Leader {
    pub epoch: u64,
    seq: u64,
    last_at: f64,
    /// Sent and not yet acknowledged by everyone: the command, who still owes
    /// an ack, when it was last sent.
    out: BTreeMap<u64, (Timed, HashSet<NodeId>, f64)>,
    /// Its own commands, to be done at their time.
    own: Vec<Timed>,
    /// The last command done here.
    pub done: u64,
    last_beat: Option<f64>,
    /// A heartbeat is due at once (a command was just done).
    beat_now: bool,
    /// What the engine told of values set from outside last
    /// (`Engine::outside_mark`), and when (`outside`).
    outside_mark: u64,
    last_outside: Option<f64>,
    /// The masters' mark when last sent (`Engine::masters_mark`), and when.
    masters_mark: u64,
    last_masters: Option<f64>,
}

/// A message for the computers: to one (`Some`) or all of the network.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Command(Option<NodeId>, Timed),
    State(Box<PlayState>),
    /// To all: values set from outside (`Leader::outside`).
    Outside(OutsideBeat),
    /// To all: the masters (`Leader::masters`).
    Masters(MastersBeat),
}

impl Leader {
    pub fn new(epoch: u64) -> Leader {
        Leader {
            epoch,
            seq: 0,
            last_at: f64::NEG_INFINITY,
            out: BTreeMap::new(),
            own: Vec::new(),
            done: 0,
            last_beat: None,
            beat_now: false,
            outside_mark: 0,
            last_outside: None,
            masters_mark: 0,
            last_masters: None,
        }
    }

    /// Time the commands the gate took at `now`, `lead` ahead (never before
    /// one sent earlier, so they are done in the order given), to be done here
    /// and by `followers`.
    pub fn issue(
        &mut self,
        cmds: Vec<Command>,
        now: f64,
        lead: f64,
        followers: &[NodeId],
    ) -> Vec<Out> {
        let mut sent = Vec::new();
        for cmd in cmds {
            self.seq += 1;
            let at = (now + lead).max(self.last_at);
            self.last_at = at;
            let t = Timed {
                epoch: self.epoch,
                seq: self.seq,
                at,
                cmd,
            };
            // (For the log: what the primary did, and when, is seen nowhere
            // else; a follower says when one never reached it, `heard`.)
            log::info!(
                "show network: command {} at {:.3} ({:.0} ms ahead) to {} computer(s): {:?}",
                t.seq,
                t.at,
                (at - now) * 1000.0,
                followers.len(),
                t.cmd
            );
            self.own.push(t.clone());
            if !followers.is_empty() {
                self.out
                    .insert(t.seq, (t.clone(), followers.iter().copied().collect(), now));
                sent.push(Out::Command(None, t));
            }
        }
        sent
    }

    /// The earliest of its own commands still to be done.
    pub fn next_due(&self) -> Option<f64> {
        self.own.iter().map(|t| t.at).reduce(f64::min)
    }

    pub fn ack(&mut self, from: NodeId, epoch: u64, seq: u64) {
        if epoch != self.epoch {
            return;
        }
        if let Some((_, owed, _)) = self.out.get_mut(&seq) {
            owed.remove(&from);
            if owed.is_empty() {
                self.out.remove(&seq);
            }
        }
    }

    /// A computer left: it owes nothing.
    pub fn forget(&mut self, gone: NodeId) {
        self.out.retain(|_, (_, owed, _)| {
            owed.remove(&gone);
            !owed.is_empty()
        });
    }

    /// A computer joined (or came back): everything still to be done goes to
    /// it too.
    pub fn joined(&mut self, who: NodeId, now: f64) -> Vec<Out> {
        let mut v = Vec::new();
        for t in self.own.iter().filter(|t| t.at > now) {
            v.push(Out::Command(Some(who), t.clone()));
            self.out
                .entry(t.seq)
                .or_insert_with(|| (t.clone(), HashSet::new(), now))
                .1
                .insert(who);
        }
        v
    }

    /// What is to be sent again (to those that haven't acknowledged), and what
    /// is given up on.
    pub fn resend(&mut self, now: f64) -> Vec<Out> {
        let mut v = Vec::new();
        self.out.retain(|_, (t, owed, last)| {
            if now - t.at > GIVE_UP {
                return false;
            }
            if now - *last >= RESEND {
                *last = now;
                for who in owed.iter() {
                    v.push(Out::Command(Some(*who), t.clone()));
                }
            }
            true
        });
        v
    }

    /// Do its own commands that are due by `now` and tick its engine to `now`
    /// by the shared clock (its own).
    pub fn step(&mut self, engine: &mut Engine, show: &Show, now: f64) {
        self.own
            .sort_by(|a, b| a.at.total_cmp(&b.at).then(a.seq.cmp(&b.seq)));
        while self.own.first().is_some_and(|t| t.at <= now) {
            let t = self.own.remove(0);
            engine.tick_shared(show, t.at);
            engine.net_apply(show, &t.cmd, 0.0);
            self.done = t.seq;
            self.beat_now = true;
        }
        engine.tick_shared(show, now);
    }

    /// The values set from outside, when they changed and the last went
    /// `OUTSIDE_EVERY` ago (the latest of a sweep: those between are left
    /// out). Never a heartbeat: those keep their pace.
    pub fn outside(&mut self, engine: &Engine, show_hash: u64, now: f64) -> Option<OutsideBeat> {
        let mark = engine.outside_mark();
        if mark == self.outside_mark
            || self
                .last_outside
                .is_some_and(|t| now - t < OUTSIDE_EVERY && now >= t)
        {
            return None;
        }
        self.outside_mark = mark;
        self.last_outside = Some(now);
        Some(OutsideBeat {
            epoch: self.epoch,
            seq: self.done,
            time: now,
            show: show_hash,
            values: engine.outside_now(now),
        })
    }

    /// The masters, when they changed and the last went `OUTSIDE_EVERY`
    /// ago (a fader's sweep: the latest; the glide on each computer fills in
    /// between). Never a heartbeat: those keep their pace.
    pub fn masters(&mut self, engine: &Engine, now: f64) -> Option<MastersBeat> {
        let mark = engine.masters_mark();
        if mark == self.masters_mark
            || self
                .last_masters
                .is_some_and(|t| now - t < OUTSIDE_EVERY && now >= t)
        {
            return None;
        }
        self.masters_mark = mark;
        self.last_masters = Some(now);
        Some(MastersBeat {
            epoch: self.epoch,
            time: now,
            masters: engine.masters_now(),
        })
    }

    /// The heartbeat, when one is due.
    pub fn beat(&mut self, engine: &Engine, show_hash: u64, now: f64) -> Option<PlayState> {
        if !self.beat_now && self.last_beat.is_some_and(|t| now - t < BEAT) {
            return None;
        }
        self.beat_now = false;
        self.last_beat = Some(now);
        let mut s = engine.net_state(now);
        s.epoch = self.epoch;
        s.seq = self.done;
        s.show = show_hash;
        Some(s)
    }
}

/// How a follower stands, for its card, its status and the primary's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// No shared clock yet (or not locked): nothing new is played.
    WaitingForClock,
    /// Locked, without the show (or an old one).
    WaitingForShow,
    /// Locked, with the show, not yet agreeing with the primary.
    GettingReady,
    InStep,
}

impl Standing {
    /// For the card and the primary's page.
    pub fn words(self) -> &'static str {
        match self {
            Standing::WaitingForClock => "Waiting for the primary's clock",
            Standing::WaitingForShow => "Getting the show",
            Standing::GettingReady => "Getting ready",
            Standing::InStep => "In step",
        }
    }
}

/// A follower's side.
#[derive(Default)]
pub struct Follower {
    epoch: Option<u64>,
    /// Commands up to here are done or given up for this epoch.
    floor: u64,
    /// Done above the floor.
    done: BTreeSet<u64>,
    queue: Vec<Timed>,
    /// Differences seen at the last heartbeat (`Engine::net_correct`).
    pub doubts: NetCorrection,
    /// The last heartbeat, to be compared at the next step.
    state: Option<PlayState>,
    /// The last values set from outside (`OutsideBeat`), to be taken at the
    /// next step when this computer has done what the primary had.
    outside: Option<OutsideBeat>,
    /// The primary's time of the last values taken (a message's or a
    /// heartbeat's): an older list is never taken after it.
    outside_at: Option<f64>,
    /// The primary's masters to take at the next step (its time and list),
    /// and the time of the last taken: an older list is never taken after a
    /// newer (a heartbeat written before a `MastersBeat` but read after it).
    masters: Option<(f64, Vec<crate::masters::MasterNow>)>,
    masters_at: Option<f64>,
    /// The last heartbeat agreed (nothing was corrected).
    pub in_step: bool,
    /// What the last corrections were (for the log and the tests).
    pub corrected: Vec<String>,
    /// Corrections made in all.
    pub corrections: u64,
    /// The show the primary said it plays at its last heartbeat (its hash).
    pub primary_show: Option<u64>,
    /// The primary has started the show: a command that starts something
    /// came, or a heartbeat said so (`PlayState::shows_start`). Never set
    /// back; a display computer's start-up card goes for good.
    pub saw_start: bool,
    /// The primary's last command said in the log as never had here (`heard`).
    said_missing: Option<(u64, u64)>,
}

impl Follower {
    fn new_epoch(&mut self, epoch: u64) {
        if self.epoch != Some(epoch) {
            self.epoch = Some(epoch);
            self.floor = 0;
            self.done.clear();
            self.queue.clear();
            // Another primary's (or a restart's) clock: its times aren't these.
            self.outside = None;
            self.outside_at = None;
            self.masters = None;
            self.masters_at = None;
        }
    }

    /// The primary's masters at its time `time`, kept to be taken at the
    /// next step unless a newer list is already kept or taken.
    fn note_masters(&mut self, time: f64, list: Vec<crate::masters::MasterNow>) {
        let newer_kept = self.masters.as_ref().is_some_and(|(t, _)| *t > time);
        let newer_taken = self.masters_at.is_some_and(|t| t > time);
        if !newer_kept && !newer_taken {
            self.masters = Some((time, list));
        }
    }

    /// The masters arrived (`Msg::PlayMasters`). Not held for the show, the
    /// commands or the clock: a blackout is taken at the next step.
    pub fn heard_masters(&mut self, b: MastersBeat) {
        if self.epoch.is_some_and(|e| e != b.epoch) {
            return;
        }
        self.note_masters(b.time, b.masters);
    }

    /// Give the engine the primary's masters, if new ones came: each glides
    /// there by this computer's clock (R21).
    fn take_masters(&mut self, engine: &mut Engine) {
        if let Some((t, list)) = self.masters.take() {
            engine.masters_follow(&list);
            self.masters_at = Some(t);
        }
    }

    /// A command arrived: the ack to send (always, so a repeat is acked too).
    /// It is got ready (`load_ahead`) at once.
    pub fn receive(&mut self, t: Timed, engine: &mut Engine, show: &Show) -> (u64, u64) {
        let ack = (t.epoch, t.seq);
        self.new_epoch(t.epoch);
        let known = t.seq <= self.floor
            || self.done.contains(&t.seq)
            || self.queue.iter().any(|q| q.seq == t.seq);
        if !known {
            self.saw_start |= t.cmd.starts();
            if let Some(id) = t.cmd.will_start(show) {
                engine.load_ahead(show, id);
            }
            self.queue.push(t);
        }
        ack
    }

    /// The commands still to be done, taken away. A backup taking control
    /// lets the old primary's go: that one, if it is still there, does them
    /// itself as it steps down (`app/play.rs::play_switch`), so a send cue
    /// never fires twice (R8); if it is gone, a GO pressed in its last
    /// fraction of a second is lost and is pressed again (stage 5).
    pub fn take_queue(&mut self) -> Vec<Timed> {
        std::mem::take(&mut self.queue)
    }

    /// The primary's heartbeat.
    /// Values set from outside arrived (the latest is kept).
    pub fn heard_outside(&mut self, b: OutsideBeat) {
        if self.epoch.is_some_and(|e| e != b.epoch) {
            return;
        }
        // The epoch first: one kept from another run is no measure of time.
        let replaces = self
            .outside
            .as_ref()
            .is_none_or(|o| o.epoch != b.epoch || o.time <= b.time);
        if replaces {
            self.outside = Some(b);
        }
    }

    pub fn heard(&mut self, s: PlayState) {
        self.new_epoch(s.epoch);
        self.saw_start |= s.shows_start();
        self.note_masters(s.time, s.masters.clone());
        // Done there, never here and not on its way: the network test can't
        // compare (`has_done`) until a correction puts this computer where
        // the primary is. Said once, for the log.
        if s.seq > self.floor
            && !self.done.contains(&s.seq)
            && !self.queue.iter().any(|t| t.seq <= s.seq)
            && self.said_missing != Some((s.epoch, s.seq))
        {
            self.said_missing = Some((s.epoch, s.seq));
            log::info!(
                "show network: the primary has done its command {} and this computer only up to {} (one not come here yet, or lost)",
                s.seq,
                self.floor
            );
        }
        self.primary_show = Some(s.show);
        self.state = Some(s);
    }

    /// The earliest command still to be done.
    pub fn next_due(&self) -> Option<f64> {
        self.queue.iter().map(|t| t.at).reduce(f64::min)
    }

    /// Every command the heartbeat `s` counts has been done here (the network
    /// test compares what plays only then: a command still on its way is a
    /// late command, not a difference).
    pub fn has_done(&self, s: &PlayState) -> bool {
        self.epoch == Some(s.epoch) && self.floor >= s.seq
    }

    /// Where it stands, with its clock (`locked`) and show (`hash`).
    pub fn standing(&self, locked: bool, hash: Option<u64>) -> Standing {
        if !locked {
            Standing::WaitingForClock
        } else if hash.is_none() || self.primary_show.is_some_and(|p| Some(p) != hash) {
            Standing::WaitingForShow
        } else if !self.in_step {
            Standing::GettingReady
        } else {
            Standing::InStep
        }
    }

    /// One pass: with the shared time `now` (None: no locked clock, so nothing
    /// new is done and the engine runs on by `dt` alone), do what is due, tick
    /// the engine there, and compare it with the last heartbeat. `show_hash`
    /// is the hash of the show this computer has; corrections are made only
    /// with the primary's.
    pub fn step(
        &mut self,
        engine: &mut Engine,
        show: &Show,
        now: Option<f64>,
        dt: f64,
        show_hash: Option<u64>,
    ) {
        // The masters first, whatever else waits: they don't depend on the
        // show or the commands done.
        self.take_masters(engine);
        let Some(now) = now else {
            // No shared clock (it started again): what plays goes on by this
            // computer's own (R21: never waits for the primary), from the
            // shared time it was at.
            match engine.net_shared_time() {
                Some(was) if dt.is_finite() && dt >= 0.0 => engine.tick_shared(show, was + dt),
                _ => engine.tick(show, dt),
            }
            self.in_step = false;
            return;
        };
        self.queue
            .sort_by(|a, b| a.at.total_cmp(&b.at).then(a.seq.cmp(&b.seq)));
        // Not with another show than the primary's (it is on its way): the
        // commands wait for it, and are done late, placed where they belong.
        let other_show = self.primary_show.is_some_and(|p| Some(p) != show_hash);
        while !other_show && self.queue.first().is_some_and(|t| t.at <= now) {
            let t = self.queue.remove(0);
            // Arrived after its time: done now, placed as if it had been then.
            let before = engine.net_shared_time().unwrap_or(t.at);
            engine.tick_shared(show, t.at);
            let late = (before - t.at).max(0.0);
            engine.net_apply(show, &t.cmd, late);
            self.done.insert(t.seq);
            while self.done.remove(&(self.floor + 1)) {
                self.floor += 1;
            }
        }
        engine.tick_shared(show, now);
        // Values set from outside, taken (never judged: no correction, no
        // doubt) when this computer has done what the primary had.
        let heard_from = |queue: &[Timed], done: &BTreeSet<u64>, floor: u64, seq: u64| {
            let behind = queue.iter().any(|t| t.seq <= seq);
            let ahead = done.iter().any(|d| *d > seq) || floor > seq;
            !behind && !ahead
        };
        if let Some(b) = self.outside.take()
            && Some(b.epoch) == self.epoch
            && self.outside_at.is_none_or(|t| t <= b.time)
        {
            if !other_show
                && show_hash == Some(b.show)
                && heard_from(&self.queue, &self.done, self.floor, b.seq)
            {
                engine.outside_follow(show, &b.values, now, b.time);
                self.outside_at = Some(b.time);
            } else if !other_show {
                // Not yet: kept for a later step (or a newer one).
                self.outside = Some(b);
            }
        }
        let Some(s) = self.state.take() else {
            return;
        };
        // Compared only when this computer has done exactly the commands the
        // primary had when it said this: none is waiting that it had done, and
        // none done here that it hadn't.
        let behind = self.queue.iter().any(|t| t.seq <= s.seq);
        let ahead = self.done.iter().any(|d| *d > s.seq) || self.floor > s.seq;
        if !behind && !ahead && !other_show && show_hash == Some(s.show) {
            // The variant choices the primary plays (a late joiner, another
            // show, a switch given up on).
            engine.take_choices(show, &s.choices, s.time);
            // The full list, for a computer that joined late or lost one;
            // never over a newer one taken.
            let newer = self.outside.as_ref().is_some_and(|b| b.time > s.time)
                || self.outside_at.is_some_and(|t| t > s.time);
            if !newer {
                engine.outside_follow(show, &s.outside, now, s.time);
                self.outside_at = Some(s.time);
            }
        }
        if behind || ahead || show_hash != Some(s.show) {
            self.in_step = false;
            return;
        }
        let fixed = engine.net_correct(show, &s, now, &mut self.doubts);
        self.in_step = fixed.is_empty() && self.doubts.is_empty();
        if !fixed.is_empty() {
            // What it put right is the primary's state after its command
            // `s.seq`: one of those arriving now would be done twice.
            self.floor = self.floor.max(s.seq);
            self.done.retain(|d| *d > s.seq);
            self.queue.retain(|t| t.seq > s.seq);
            self.corrections += fixed.len() as u64;
            for f in &fixed {
                log::info!("show network: in step with the primary again: {f}");
            }
            self.corrected = fixed;
        }
    }
}

#[cfg(test)]
#[path = "play_tests.rs"]
mod tests;
