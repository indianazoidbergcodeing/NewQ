//! Two-way OSC in QLab's shape, for Bitfocus Companion, Stream Deck, TouchOSC
//! and the operators' tools that speak to QLab: a client sends a message, and
//! NewQ answers the sender (its address and port over UDP, or its TCP
//! connection) on `/reply/<address>` with a JSON string
//! `{"workspace_id", "address", "status": "ok"|"error"|"denied", "data"}`.
//! A client that asks `/updates 1` is told of changes
//! (`/update/workspace/<id>/cue_id/<id>`, `…/cueList/<id>/playbackPosition`,
//! `…/dashboard`) until it says `/updates 0`, closes its connection, or (UDP)
//! goes quiet for `SILENCE` (QLab's 61 seconds).
//!
//! What it understands beside the actions `remote::osc_command` already took
//! (`/go`, `/cue/3/start` and the rest): the queries `/workspaces`,
//! `/version`, `/cueLists`, `/runningCues`, `/runningOrPausedCues`,
//! `/selectedCues`, `/playheadID`, `/cue/<n>/<key>` with no argument
//! (`CUE_KEYS`), `/cue/<n>/valuesForKeys ["…"]`, `/cue/<n>/children`; the
//! session's `/connect` (no passcode: anything is let in), `/updates`,
//! `/thump`, `/alwaysReply`, `/disconnect`; and the values a controller sets
//! (`outside.rs`): `/cue/<n>/sliderLevel/0`, `opacity`, `translation x y`,
//! `translationX`, `translationY`, `scale` (one number or two), `scaleX`,
//! `scaleY`, and NewQ's `level` (dB), each with `/+` or `/-` after it to add
//! or take away. `/workspace/<id>` in front of any is let through.
//!
//! Like QLab, an action (`/go`) or a set is answered only for a client that
//! asked `/alwaysReply 1`; a query is always answered.
//!
//! Everything here is pure (the sockets are `qlab/server.rs`, the running of
//! it `qlab/run.rs`), so it is tested without a network or a Companion.

use crate::engine::{CueStatus, Engine};
use crate::output::{OscArg, osc_message};
use crate::remote::{Command, OscValue, osc_command};
use crate::show::{ContinueMode, Cue, CueColor, CueId, CueKind, Show, ValueTarget};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

pub mod run;
pub mod server;
#[cfg(test)]
mod tests;

/// A UDP client not heard from for this long is forgotten (QLab's rule).
pub const SILENCE: Duration = Duration::from_secs(61);
/// The most clients remembered at once; the one heard from longest ago makes room.
pub const MAX_CLIENTS: usize = 32;
/// More cues changed than this at one look is told as the workspace changed.
pub const MANY_CHANGED: usize = 20;
/// Updates are worked out and sent at most this often.
pub const UPDATE_EVERY: Duration = Duration::from_millis(250);
/// What `/version` says: the dialect of QLab's OSC NewQ speaks first (a
/// client reads the number in front: Companion takes it to talk as to QLab
/// 5), then NewQ's own version.
pub fn version_text() -> String {
    format!("5 (NewQ {})", env!("CARGO_PKG_VERSION"))
}

/// Who sent a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Peer {
    /// A UDP sender's address and port: the reply goes back there.
    Udp(SocketAddr),
    /// A TCP connection, by its number.
    Tcp(u64),
}

/// An OSC message as it came, with every argument.
#[derive(Clone, Debug, PartialEq)]
pub struct Incoming {
    pub peer: Peer,
    pub address: String,
    pub args: Vec<OscValue>,
}

// ----- Reading -------------------------------------------------------------

fn osc_string(data: &[u8]) -> Option<(&str, &[u8])> {
    let end = data.iter().position(|&b| b == 0)?;
    let s = std::str::from_utf8(&data[..end]).ok()?;
    let used = (end + 4) & !3;
    Some((s, data.get(used..).unwrap_or(&[])))
}

/// Every argument of a message (what follows its address): ints, floats,
/// doubles, 64-bit ints, strings and symbols, true, false, nil and infinity
/// (as 1, 0, and nothing). Reading stops at a kind it doesn't know (a blob).
pub fn osc_args(rest: &[u8]) -> Vec<OscValue> {
    let mut out = Vec::new();
    let Some((tags, mut data)) = osc_string(rest) else {
        return out;
    };
    let Some(tags) = tags.strip_prefix(',') else {
        return out;
    };
    fn take<'a>(n: usize, data: &mut &'a [u8]) -> Option<&'a [u8]> {
        let bytes = data.get(..n)?;
        *data = &data[n..];
        Some(bytes)
    }
    for tag in tags.chars() {
        let v = match tag {
            'T' => OscValue::Number(1.0),
            'F' => OscValue::Number(0.0),
            'N' | 'I' => continue,
            'i' => match take(4, &mut data).and_then(|b| b.try_into().ok()) {
                Some(b) => OscValue::Number(f64::from(i32::from_be_bytes(b))),
                None => break,
            },
            'f' => match take(4, &mut data).and_then(|b| b.try_into().ok()) {
                Some(b) => OscValue::Number(f64::from(f32::from_be_bytes(b))),
                None => break,
            },
            'd' => match take(8, &mut data).and_then(|b| b.try_into().ok()) {
                Some(b) => OscValue::Number(f64::from_be_bytes(b)),
                None => break,
            },
            'h' => match take(8, &mut data).and_then(|b| b.try_into().ok()) {
                Some(b) => OscValue::Number(i64::from_be_bytes(b) as f64),
                None => break,
            },
            's' | 'S' => match osc_string(data) {
                Some((s, rest)) => {
                    data = rest;
                    OscValue::Text(s.to_string())
                }
                None => break,
            },
            _ => break,
        };
        out.push(v);
    }
    out
}

/// The messages in a packet: one, or a bundle's (bundles in bundles too, four deep).
pub fn messages(packet: &[u8]) -> Vec<(String, Vec<OscValue>)> {
    let mut out = Vec::new();
    read_packet(packet, &mut out, 0);
    out
}

fn read_packet(packet: &[u8], out: &mut Vec<(String, Vec<OscValue>)>, depth: u32) {
    if packet.starts_with(b"#bundle\0") {
        if depth > 4 {
            return;
        }
        let mut rest = packet.get(16..).unwrap_or(&[]);
        while rest.len() >= 4 {
            let len = i32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]);
            let Ok(len) = usize::try_from(len) else {
                return;
            };
            let Some(element) = rest.get(4..4 + len) else {
                return;
            };
            read_packet(element, out, depth + 1);
            rest = &rest[4 + len..];
        }
        return;
    }
    if let Some((address, rest)) = osc_string(packet)
        && address.starts_with('/')
    {
        out.push((address.to_string(), osc_args(rest)));
    }
}

// ----- What a message asks ---------------------------------------------------

/// What a message asks of NewQ.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// An action, run as any remote's (`ui::run_remote`).
    Do(Command),
    /// GO on a cue list (`/cue_id/L<id>/go`), by its id.
    ListGo(u32),
    /// Pause if anything plays and nothing is paused, else go on.
    TogglePause,
    /// A property of a cue (`CUE_KEYS`, lower-cased).
    Get {
        cue: String,
        key: String,
    },
    /// Several properties of a cue (or of each cue `active` names), as they were asked.
    Values {
        cue: String,
        keys: Vec<String>,
    },
    /// A group's or a cue list's cues.
    Children(String),
    /// The uniqueID of the cue at a list's playhead (None: the list being worked).
    PlayheadId(Option<String>),
    /// Values set from outside (`outside.rs`); with `relative`, added.
    Set {
        cue: String,
        sets: Vec<(ValueTarget, f32)>,
        relative: bool,
    },
    Workspaces,
    /// Where replies to this client go.
    UdpReplyPort,
    Version,
    Connect,
    Disconnect,
    /// `/updates 1` or `0`; with no argument, whether this client gets them.
    Updates(Option<bool>),
    Thump,
    /// A message only to say the client is there (`/udpKeepAlive`, `/forgetMeNot`).
    KeepAlive,
    AlwaysReply(bool),
    CueLists,
    RunningCues,
    RunningOrPausedCues,
    SelectedCues,
    /// A workspace setting a QLab client asks about, by its lower-cased name
    /// (`showmode`, `mingotime`, …): `setting`.
    Setting(String),
    /// Understood, but it can't be done as asked: an error with these words.
    Bad(String),
}

/// The cue properties a query (`/cue/<n>/<key>`) or `valuesForKeys` answers,
/// as QLab names them.
pub const CUE_KEYS: [&str; 39] = [
    "uniqueID",
    "number",
    "name",
    "listName",
    "displayName",
    "notes",
    "type",
    "colorName",
    "flagged",
    "isChildFlagged",
    "armed",
    "isRunning",
    "isPaused",
    "isLoaded",
    "isBroken",
    "isAuditioning",
    "duration",
    "actionElapsed",
    "percentActionElapsed",
    "preWait",
    "postWait",
    "continueMode",
    "parent",
    "mode",
    "playlistLoop",
    "playlistShuffle",
    "autoLoad",
    "infiniteLoop",
    "sliceMarkers",
    "lastSlicePlayCount",
    "lastSliceInfiniteLoop",
    "holdLastFrame",
    "cartPosition",
    "sliderLevel",
    "opacity",
    "translation",
    "translationX",
    "translationY",
    "scale",
];

fn is_cue_key(lower: &str) -> bool {
    CUE_KEYS.iter().any(|k| k.eq_ignore_ascii_case(lower))
        || matches!(lower, "scalex" | "scaley" | "level")
}

/// The settings a QLab client asks about and what NewQ has for them.
const SETTINGS: [&str; 8] = [
    "showmode",
    "alwaysaudition",
    "auditionwindow",
    "auditionmonitors",
    "overridewindow",
    "livefadepreview",
    "mingotime",
    "doublegowindowremaining",
];

/// A number from the arguments, if it is one.
fn number(v: &OscValue) -> Option<f32> {
    let n = match v {
        OscValue::Number(n) => *n,
        OscValue::Text(t) => t.trim().parse().ok()?,
    };
    let n = n as f32;
    n.is_finite().then_some(n)
}

/// The values a settable key sets from its arguments (`translation x y`).
fn sets_for(key: &str, args: &[OscValue]) -> Result<Vec<(ValueTarget, f32)>, String> {
    let nums: Vec<Option<f32>> = args.iter().map(number).collect();
    let first = || nums.first().copied().flatten();
    let need = |n: usize| -> Result<Vec<f32>, String> {
        let v: Option<Vec<f32>> = nums.iter().take(n).copied().collect();
        match v {
            Some(v) if v.len() == n => Ok(v),
            _ => Err(format!(
                "{key} wants {n} number{}",
                if n > 1 { "s" } else { "" }
            )),
        }
    };
    Ok(match key {
        "sliderlevel" | "level" => vec![(ValueTarget::Level, need(1)?[0])],
        "opacity" => vec![(ValueTarget::Opacity, need(1)?[0])],
        "translationx" => vec![(ValueTarget::X, need(1)?[0])],
        "translationy" => vec![(ValueTarget::Y, need(1)?[0])],
        "translation" => {
            let v = need(2)?;
            vec![(ValueTarget::X, v[0]), (ValueTarget::Y, v[1])]
        }
        "scalex" => vec![(ValueTarget::ScaleX, need(1)?[0])],
        "scaley" => vec![(ValueTarget::ScaleY, need(1)?[0])],
        "scale" => match (first(), nums.get(1).copied().flatten()) {
            (Some(a), Some(b)) => vec![(ValueTarget::ScaleX, a), (ValueTarget::ScaleY, b)],
            (Some(a), None) => vec![(ValueTarget::Scale, a)],
            _ => return Err("scale wants a number (or two)".into()),
        },
        _ => return Err(format!("{key} can't be set")),
    })
}

/// What `address` with `args` asks for, if it is something NewQ understands.
pub fn ask(address: &str, args: &[OscValue]) -> Option<Ask> {
    let mut parts: Vec<&str> = address.split('/').skip(1).collect();
    if parts.len() >= 3 && parts[0].eq_ignore_ascii_case("workspace") {
        parts.drain(..2);
    }
    let lower: Vec<String> = parts.iter().map(|p| p.to_ascii_lowercase()).collect();
    let words: Vec<&str> = lower.iter().map(String::as_str).collect();
    let flag = || args.first().and_then(number).map(|n| n != 0.0);
    match words.as_slice() {
        ["workspaces"] => return Some(Ask::Workspaces),
        ["udpreplyport"] if args.is_empty() => return Some(Ask::UdpReplyPort),
        ["version"] => return Some(Ask::Version),
        ["connect"] => return Some(Ask::Connect),
        ["disconnect"] => return Some(Ask::Disconnect),
        ["updates"] => return Some(Ask::Updates(flag())),
        ["thump"] => return Some(Ask::Thump),
        ["udpkeepalive", ..] | ["forgetmenot", ..] => return Some(Ask::KeepAlive),
        ["alwaysreply"] => return Some(Ask::AlwaysReply(flag().unwrap_or(true))),
        ["cuelists"] => return Some(Ask::CueLists),
        ["runningcues"] => return Some(Ask::RunningCues),
        ["runningorpausedcues"] => return Some(Ask::RunningOrPausedCues),
        ["selectedcues"] => return Some(Ask::SelectedCues),
        ["playheadid"] => return Some(Ask::PlayheadId(None)),
        ["togglepause"] => return Some(Ask::TogglePause),
        [s] if SETTINGS.contains(s) => return Some(Ask::Setting((*s).to_string())),
        ["settings", "general", "mingotime"] => {
            return Some(Ask::Setting("mingotime".into()));
        }
        _ => {}
    }
    if let ["cue" | "cue_id", _, rest @ ..] = words.as_slice()
        && !parts[1].is_empty()
        && !rest.is_empty()
    {
        let cue = if words[0] == "cue_id" {
            format!("#{}", parts[1])
        } else if matches!(words[1], "selected" | "playhead" | "active") {
            words[1].to_string()
        } else {
            parts[1].to_string()
        };
        if let Some(a) = cue_ask(&cue, rest, args) {
            return Some(a);
        }
    }
    osc_command(address, args.first()).map(Ask::Do)
}

/// The cue reference `cue` as a cue list's id (`#L2`, from `/cue_id/L2/…`).
pub fn list_ref(cue: &str) -> Option<u32> {
    cue.strip_prefix("#L")
        .or_else(|| cue.strip_prefix("#l"))?
        .parse()
        .ok()
}

fn cue_ask(cue: &str, rest: &[&str], args: &[OscValue]) -> Option<Ask> {
    // A cue list: what Companion does to the list it is set to work.
    if let Some(list) = list_ref(cue) {
        return Some(match rest {
            ["go" | "start"] => Ask::ListGo(list),
            ["stop" | "hardstop"] => Ask::Do(Command::StopAll),
            ["panic" | "panicintime"] => Ask::Do(Command::Panic),
            ["reset"] => Ask::Do(Command::Reset),
            ["next"] => Ask::Do(Command::PlayheadNext),
            ["previous"] => Ask::Do(Command::PlayheadPrevious),
            ["pause"] => Ask::Do(Command::Pause),
            ["resume"] => Ask::Do(Command::Resume),
            ["togglepause"] => Ask::TogglePause,
            ["playheadid"] => Ask::PlayheadId(Some(cue.to_string())),
            ["children"] => Ask::Children(cue.to_string()),
            ["valuesforkeys"] => values_ask(cue, args),
            [key] if args.is_empty() && is_cue_key(key) => Ask::Get {
                cue: cue.to_string(),
                key: (*key).to_string(),
            },
            _ => return None,
        });
    }
    // `/+` or `/-` at the end: add to (or take from) the value.
    let (rest, sign) = match rest {
        [head @ .., "+"] => (head, Some(1.0)),
        [head @ .., "-"] => (head, Some(-1.0)),
        _ => (rest, None),
    };
    let settable = match rest {
        ["sliderlevel", ch] => {
            if *ch != "0" {
                return Some(if args.is_empty() && sign.is_none() {
                    Ask::Bad("NewQ has the main level only (sliderLevel/0)".into())
                } else {
                    Ask::Bad("NewQ sets the main level only (sliderLevel/0)".into())
                });
            }
            Some("sliderlevel")
        }
        [
            k @ ("level" | "opacity" | "translation" | "translationx" | "translationy" | "scale"
            | "scalex" | "scaley"),
        ] => Some(*k),
        _ => None,
    };
    if let Some(key) = settable {
        if args.is_empty() {
            if sign.is_some() {
                return Some(Ask::Bad(format!("{key}/+ wants a number")));
            }
            return Some(Ask::Get {
                cue: cue.to_string(),
                key: key.to_string(),
            });
        }
        return Some(match sets_for(key, args) {
            Ok(mut sets) => {
                if let Some(s) = sign {
                    for (_, v) in &mut sets {
                        *v *= s;
                    }
                }
                Ask::Set {
                    cue: cue.to_string(),
                    sets,
                    relative: sign.is_some(),
                }
            }
            Err(e) => Ask::Bad(e),
        });
    }
    if sign.is_some() {
        return None;
    }
    // A flag set (QLab 5: a boolean, `toggle`, or `/flagged/toggle`); with
    // no argument it is read, below.
    match rest {
        ["flagged", "toggle"] if args.is_empty() => {
            return Some(Ask::Do(Command::Flag(cue.to_string(), None)));
        }
        ["flagged"] if !args.is_empty() => {
            return Some(match qlab_bool(&args[0]) {
                Some(Flip::To(b)) => Ask::Do(Command::Flag(cue.to_string(), Some(b))),
                Some(Flip::Toggle) => Ask::Do(Command::Flag(cue.to_string(), None)),
                None => {
                    Ask::Bad("flagged wants true or false (1 or 0, yes or no) or toggle".into())
                }
            });
        }
        _ => {}
    }
    match rest {
        ["valuesforkeys"] => Some(values_ask(cue, args)),
        ["children"] => Some(Ask::Children(cue.to_string())),
        ["playheadid"] => Some(Ask::PlayheadId(Some(cue.to_string()))),
        // QLab 5's spelling of a playlist's Loop and Shuffle (read only here).
        ["playlist", what @ ("doloop" | "doshuffle")] if args.is_empty() => Some(Ask::Get {
            cue: cue.to_string(),
            key: if *what == "doloop" {
                "playlistLoop"
            } else {
                "playlistShuffle"
            }
            .to_string(),
        }),
        // A slice marker (QLab 5's `sliceMarker/{index}[/time|/playCount]`,
        // or the index as the argument): read only here.
        ["slicemarker", i, what @ ("time" | "playcount")] if args.is_empty() => Some(Ask::Get {
            cue: cue.to_string(),
            key: format!("slicemarker/{i}/{what}"),
        }),
        ["slicemarker", i] if args.is_empty() => Some(Ask::Get {
            cue: cue.to_string(),
            key: format!("slicemarker/{i}"),
        }),
        ["slicemarker"] if args.len() == 1 => Some(Ask::Get {
            cue: cue.to_string(),
            key: format!("slicemarker/{}", number(&args[0]).map_or(-1, |n| n as i64)),
        }),
        [
            "slicemarker"
            | "slicemarkers"
            | "lastsliceplaycount"
            | "lastsliceinfiniteloop"
            | "addslicemarker"
            | "deleteslicemarker"
            | "deleteslicemarkers",
            ..,
        ] if !(rest.len() == 1 && args.is_empty() && is_cue_key(rest[0])) => Some(Ask::Bad(
            "NewQ answers a cue's slice markers but doesn't set them over OSC".into(),
        )),
        [key] if args.is_empty() && is_cue_key(key) => Some(Ask::Get {
            cue: cue.to_string(),
            key: (*key).to_string(),
        }),
        _ => None,
    }
}

/// A boolean argument as QLab 5 reads one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Flip {
    To(bool),
    Toggle,
}

/// QLab 5's booleans: a number is true unless 0; a string is false when it
/// begins with N, F or 0, true with Y, T or 1-9, and `toggle` turns it over.
/// None for anything else (an empty string, "maybe").
fn qlab_bool(v: &OscValue) -> Option<Flip> {
    match v {
        OscValue::Number(n) => (!n.is_nan()).then_some(Flip::To(*n != 0.0)),
        OscValue::Text(t) => {
            let t = t.trim();
            if t.eq_ignore_ascii_case("toggle") {
                return Some(Flip::Toggle);
            }
            match t.chars().next()? {
                'N' | 'n' | 'F' | 'f' | '0' => Some(Flip::To(false)),
                'Y' | 'y' | 'T' | 't' | '1'..='9' => Some(Flip::To(true)),
                _ => None,
            }
        }
    }
}

/// A cue's slice marker as QLab 5 gives it: the end of a slice and that
/// slice's play count (-1 = until devamped).
fn slice_marker_json(at: f64, plays: u32) -> Value {
    json!({
        "time": at,
        "playCount": if plays == 0 { -1 } else { i64::from(plays) },
    })
}

/// A cue's slice markers as they are played (`MediaCue::slice_plan`: in
/// order, without those too near another or outside the in and out points),
/// each `(time, plays)`; as written, in order, while neither the out point
/// nor the file's length is known.
fn played_markers(w: &mut World, c: &Cue) -> Option<Vec<(f64, u32)>> {
    // (Its file as the variant choice in use has it: the length is that file's.)
    let choice = w.engine.choice_for(w.show, c);
    let c = c.played(choice);
    let m = c.kind.media()?;
    let total = match w.engine.probe_state(&m.file) {
        crate::media::ProbeState::Ready(i) => i.duration,
        _ => None,
    };
    let sound = matches!(c.kind, CueKind::Audio(_));
    Some(match m.slice_plan(total, sound) {
        Some(plan) => plan.slices[..plan.slices.len() - 1]
            .iter()
            .map(|s| (s.to, s.plays.unwrap_or(0)))
            .collect(),
        None => {
            let mut v: Vec<(f64, u32)> = m
                .slice_markers
                .iter()
                .filter(|s| s.at.is_finite())
                .map(|s| (s.at, s.plays))
                .collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            v
        }
    })
}

/// `valuesForKeys` with its argument, a JSON array of keys.
fn values_ask(cue: &str, args: &[OscValue]) -> Ask {
    let keys = match args.first() {
        Some(OscValue::Text(t)) => serde_json::from_str::<Vec<String>>(t).ok(),
        _ => None,
    };
    match keys {
        Some(keys) => Ask::Values {
            cue: cue.to_string(),
            keys,
        },
        None => Ask::Bad("valuesForKeys wants a JSON array of keys".into()),
    }
}

/// Whether an answer goes back unasked for: queries are always answered,
/// actions and sets only for a client that asked `/alwaysReply 1`.
pub fn always_answered(ask: &Ask) -> bool {
    !matches!(
        ask,
        Ask::Do(_) | Ask::ListGo(_) | Ask::TogglePause | Ask::Set { .. } | Ask::KeepAlive
    )
}

// ----- Answering ------------------------------------------------------------

/// What a query is answered from.
pub struct World<'a> {
    pub show: &'a Show,
    pub engine: &'a mut Engine,
    /// The cue selected in the list.
    pub selected: Option<CueId>,
    pub show_mode: bool,
    /// The open show's id as a workspace (`workspace_id`).
    pub workspace: &'a str,
    /// The UDP port OSC is heard on.
    pub port: u16,
    /// Where replies go to the client asking: its UDP source port (None over
    /// TCP).
    pub reply_port: Option<u16>,
}

/// The open show's id as a QLab workspace: the same while the show is open
/// (a first save, a Save As or a new name don't change it), another for each
/// show opened (`UiState::show_epoch`) and each run of NewQ. A client asks
/// `/workspaces` again when it reconnects.
pub fn workspace_id(epoch: u64) -> String {
    static RUN: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let run = *RUN.get_or_init(crate::net::node::random_u64);
    let mut h = Fnv::default();
    (run, epoch).hash(&mut h);
    format!("newq-{:016x}", h.finish())
}

/// FNV-1a: the same everywhere and every run, unlike the standard hasher.
#[derive(Default)]
struct Fnv(u64);

impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        if self.0 == 0 {
            self.0 = 0xcbf2_9ce4_8422_2325;
        }
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
}

/// A cue's id as a client knows it.
pub fn unique_id(id: CueId) -> String {
    id.0.to_string()
}

/// A cue list's id as a client knows it (beside the cues' numbers).
pub fn list_unique_id(list: u32) -> String {
    format!("L{list}")
}

/// The cue type a QLab client knows that is nearest each of NewQ's (a client
/// leaves out a cue of a type it doesn't know).
pub fn type_name(kind: &CueKind) -> &'static str {
    match kind {
        CueKind::Video(_) | CueKind::Image(_) | CueKind::Shape(_) | CueKind::Shader(_) => "Video",
        CueKind::Audio(_) => "Audio",
        CueKind::Fade(_) | CueKind::Screen(_) => "Fade",
        CueKind::Stop(_) => "Stop",
        CueKind::Wait(_) => "Wait",
        CueKind::Group(_) => "Group",
        CueKind::Text(_) => "Text",
        CueKind::Camera(_) => "Camera",
        CueKind::Send(_) => "Network",
        CueKind::LiveAudio(_) => "Mic",
        CueKind::Control(_) => "Target",
        CueKind::Timecode(_) => "Timecode",
        CueKind::Unknown(_) => "Memo",
    }
}

/// A colour's name as QLab's.
pub fn color_name(c: Option<CueColor>) -> &'static str {
    match c {
        None | Some(CueColor::Other(_)) => "none",
        Some(CueColor::Red) => "red",
        Some(CueColor::Orange) => "orange",
        Some(CueColor::Yellow) => "yellow",
        Some(CueColor::Green) => "green",
        Some(CueColor::Blue) => "blue",
        Some(CueColor::Purple) => "purple",
        Some(CueColor::Pink) => "hotpink",
    }
}

/// The cues `cue` names: a number as written, `selected`, `playhead`,
/// `active` (each playing or waiting), or `#<id>`.
pub fn cues_named(w: &World, cue: &str) -> Vec<CueId> {
    let show = w.show;
    let known = |id: &CueId| show.cue(*id).is_some();
    match cue {
        "selected" => w.selected.filter(known).into_iter().collect(),
        "playhead" => w.engine.playhead.filter(known).into_iter().collect(),
        "active" => {
            let mut ids: Vec<CueId> = Vec::new();
            for id in w
                .engine
                .pending
                .iter()
                .map(|p| p.cue_id)
                .chain(w.engine.active.iter().map(|a| a.cue_id))
            {
                if known(&id) && !ids.contains(&id) {
                    ids.push(id);
                }
            }
            ids
        }
        _ => match cue.strip_prefix('#') {
            Some(id) => id
                .trim()
                .parse::<u64>()
                .ok()
                .map(CueId)
                .filter(known)
                .into_iter()
                .collect(),
            None => show
                .cues
                .iter()
                .find(|c| c.number == cue.trim())
                .map(|c| c.id)
                .into_iter()
                .collect(),
        },
    }
}

/// Whether a cue is playing (or waiting) and whether it stands paused.
fn running(w: &World, id: CueId) -> (bool, bool) {
    let e = &*w.engine;
    let on = !matches!(e.status(id), CueStatus::Idle);
    let held = e.active.iter().any(|a| a.cue_id == id && a.hold);
    (on && !(e.paused || held), on && (e.paused || held))
}

/// One property of a cue, or None for a key it has no answer for.
pub fn cue_value(w: &mut World, c: &Cue, key: &str) -> Option<Value> {
    let media = c.kind.media();
    let held = |w: &World, t: ValueTarget| {
        crate::outside::fits(&c.kind, t).ok()?;
        crate::outside::current(w.show, w.engine, c.id, t)
    };
    let elapsed = || match w.engine.status(c.id) {
        CueStatus::Playing { elapsed, duration } => (elapsed, duration),
        _ => (0.0, None),
    };
    Some(match key.to_ascii_lowercase().as_str() {
        "uniqueid" => json!(unique_id(c.id)),
        "number" => json!(c.number),
        "name" | "listname" | "displayname" => json!(c.name),
        "notes" => json!(c.notes),
        "type" => json!(type_name(&c.kind)),
        "colorname" => json!(color_name(c.color)),
        "flagged" => json!(c.flagged),
        // A group's: whether one of its cues is flagged (QLab: a list's,
        // cart's or group's only).
        "ischildflagged" => {
            if !matches!(c.kind, CueKind::Group(_)) {
                return None;
            }
            json!(
                w.show
                    .cues
                    .iter()
                    .any(|k| k.parent == Some(c.id) && k.flagged)
            )
        }
        "isloaded" | "isauditioning" | "autoload" => json!(false),
        "armed" => json!(c.armed),
        "isrunning" => json!(running(w, c.id).0),
        "ispaused" => json!(running(w, c.id).1),
        "isbroken" => json!(!c.kind.plays_here()),
        "duration" => {
            let d = w.engine.cue_duration(w.show, c).flatten().unwrap_or(0.0);
            json!(if d.is_finite() { d } else { 0.0 })
        }
        "actionelapsed" => json!(elapsed().0),
        "percentactionelapsed" => {
            let (e, d) = elapsed();
            json!(match d {
                Some(d) if d > 0.0 => (e / d).clamp(0.0, 1.0),
                _ => 0.0,
            })
        }
        "prewait" => json!(c.pre_wait),
        "postwait" => json!(0.0),
        "continuemode" => json!(match c.continue_mode {
            ContinueMode::AutoContinue => 1,
            ContinueMode::AutoFollow => 2,
            _ => 0,
        }),
        "parent" => json!(match c.parent {
            Some(p) => unique_id(p),
            None => list_unique_id(c.list),
        }),
        // A group's as QLab 5 numbers them (`GroupMode::qlab_number`); 0 (a
        // list's) for any other cue, as before.
        "mode" => json!(match &c.kind {
            CueKind::Group(g) => g.mode.qlab_number().unwrap_or(0),
            _ => 0,
        }),
        // A playlist's Loop and Shuffle (QLab 5's `/playlist/doLoop`,
        // `/playlist/doShuffle` and the older names); false for anything else.
        "playlistloop" => json!(matches!(&c.kind, CueKind::Group(g) if g.loops())),
        "playlistshuffle" => json!(matches!(&c.kind, CueKind::Group(g) if g.shuffles())),
        "cartposition" => json!([0, 0]),
        "infiniteloop" => json!(media?.loop_media),
        "slicemarkers" => json!(
            played_markers(w, c)?
                .into_iter()
                .map(|(at, plays)| slice_marker_json(at, plays))
                .collect::<Vec<_>>()
        ),
        // The last slice plays as the cue's Loop says.
        "lastsliceplaycount" => {
            let m = media?;
            json!(match (m.loop_media, m.loop_count) {
                (false, _) => 1,
                (true, 0) => -1,
                (true, n) => i64::from(n),
            })
        }
        "lastsliceinfiniteloop" => {
            let m = media?;
            json!(m.loop_media && m.loop_count == 0)
        }
        k if k.starts_with("slicemarker/") => {
            let mut parts = k.split('/').skip(1);
            let i: usize = parts.next()?.parse().ok()?;
            let (at, plays) = *played_markers(w, c)?.get(i)?;
            let whole = slice_marker_json(at, plays);
            match parts.next() {
                None => json!([whole]),
                Some("time") => whole["time"].clone(),
                Some("playcount") => whole["playCount"].clone(),
                Some(_) => return None,
            }
        }
        "holdlastframe" => json!(media?.hold_last_frame),
        "sliderlevel" | "level" => json!(held(w, ValueTarget::Level)?),
        "opacity" => json!(held(w, ValueTarget::Opacity)?),
        "translationx" => json!(held(w, ValueTarget::X)?),
        "translationy" => json!(held(w, ValueTarget::Y)?),
        "translation" => json!([held(w, ValueTarget::X)?, held(w, ValueTarget::Y)?]),
        "scalex" => json!(held(w, ValueTarget::ScaleX)?),
        "scaley" => json!(held(w, ValueTarget::ScaleY)?),
        "scale" => json!([held(w, ValueTarget::ScaleX)?, held(w, ValueTarget::ScaleY)?]),
        _ => return None,
    })
}

/// The keys a cue's summary has (in `/cueLists`, `/runningCues`, …), as QLab's.
const SUMMARY: [&str; 8] = [
    "uniqueID",
    "number",
    "name",
    "listName",
    "type",
    "colorName",
    "flagged",
    "armed",
];

/// A cue as a dictionary of `keys` (each it has an answer for), and its
/// cues (a group's) with `children`.
fn cue_dict(w: &mut World, c: &Cue, keys: &[&str], children: bool) -> Value {
    let mut map = serde_json::Map::new();
    for k in keys {
        if let Some(v) = cue_value(w, c, k) {
            map.insert((*k).to_string(), v);
        }
    }
    if children && matches!(c.kind, CueKind::Group(_)) {
        let kids: Vec<Cue> = w
            .show
            .cues
            .iter()
            .filter(|k| k.parent == Some(c.id))
            .cloned()
            .collect();
        let kids: Vec<Value> = kids.iter().map(|k| cue_dict(w, k, keys, true)).collect();
        map.insert("cues".into(), Value::Array(kids));
    }
    Value::Object(map)
}

/// A cue list as a dictionary, with its top-level cues (and their children).
fn list_dict(w: &mut World, list: u32) -> Value {
    let name = w.show.list_name(list);
    let top: Vec<Cue> = w
        .show
        .cues
        .iter()
        .filter(|c| c.list == list && c.parent.is_none())
        .cloned()
        .collect();
    let cues: Vec<Value> = top.iter().map(|c| cue_dict(w, c, &SUMMARY, true)).collect();
    json!({
        "uniqueID": list_unique_id(list),
        "number": "",
        "name": name,
        "listName": name,
        "type": "Cue List",
        "colorName": "none",
        "flagged": false,
        "armed": true,
        "cues": cues,
    })
}

fn summaries(w: &mut World, ids: &[CueId]) -> Value {
    let cues: Vec<Cue> = ids
        .iter()
        .filter_map(|id| w.show.cue(*id))
        .cloned()
        .collect();
    Value::Array(
        cues.iter()
            .map(|c| cue_dict(w, c, &SUMMARY, false))
            .collect(),
    )
}

/// The cue at a list's playhead, if any.
pub fn playhead_of(engine: &Engine, list: u32) -> Option<CueId> {
    if list == engine.active_list {
        return engine.playhead;
    }
    engine
        .other_playheads()
        .into_iter()
        .find(|(l, _)| *l == list)
        .and_then(|(_, p)| p)
}

/// The answer to a query: `Ok(data)` or `Err(why)`. None for what isn't
/// answered here (actions, sets and the session's messages, `run.rs`).
pub fn answer(ask: &Ask, w: &mut World) -> Option<Result<Value, String>> {
    let no_cue = |cue: &str| Err(format!("there is no cue {cue}"));
    Some(match ask {
        Ask::Workspaces => Ok(json!([{
            "uniqueID": w.workspace,
            "displayName": w.show.name,
            "hasPasscode": false,
            "version": version_text(),
            "port": w.port,
            // Where replies to this client go: the port it sends from (where
            // Companion's QLab module listens, 53001, as QLab's default).
            "udpReplyPort": w.reply_port,
        }])),
        Ask::UdpReplyPort => match w.reply_port {
            Some(p) => Ok(json!(p)),
            None => Err("replies go back over this TCP connection".into()),
        },
        Ask::Version => Ok(json!(version_text())),
        // QLab's documentation says `ok`; Companion's QLab module takes
        // exactly `ok:` (QLab 5's, with no permissions to name) as
        // connected, and goes on either way. `ok:` starts with `ok`.
        Ask::Connect => Ok(json!("ok:")),
        Ask::Thump => Ok(json!("thump")),
        Ask::CueLists => {
            let lists = w.show.list_ids();
            Ok(Value::Array(
                lists.into_iter().map(|l| list_dict(w, l)).collect(),
            ))
        }
        Ask::RunningCues | Ask::RunningOrPausedCues => {
            let paused_too = matches!(ask, Ask::RunningOrPausedCues);
            let ids: Vec<CueId> = cues_named(w, "active")
                .into_iter()
                .filter(|id| {
                    let (on, paused) = running(w, *id);
                    on || (paused_too && paused)
                })
                .collect();
            Ok(summaries(w, &ids))
        }
        Ask::SelectedCues => {
            let ids: Vec<CueId> = w.selected.into_iter().collect();
            Ok(summaries(w, &ids))
        }
        Ask::PlayheadId(list) => {
            let list = match list {
                Some(l) => match list_ref(l) {
                    Some(l) if w.show.has_list(l) => l,
                    _ => return Some(Err(format!("{} is not a cue list", &l[1..]))),
                },
                None => w.engine.active_list,
            };
            Ok(json!(
                playhead_of(w.engine, list).map_or_else(|| "none".to_string(), unique_id)
            ))
        }
        Ask::Children(cue) => {
            if let Some(l) = list_ref(cue).filter(|l| w.show.has_list(*l)) {
                return Some(Ok(list_dict(w, l)["cues"].clone()));
            }
            let Some(id) = cues_named(w, cue).first().copied() else {
                return Some(no_cue(cue));
            };
            let kids: Vec<CueId> = w
                .show
                .cues
                .iter()
                .filter(|k| k.parent == Some(id))
                .map(|k| k.id)
                .collect();
            Ok(summaries(w, &kids))
        }
        Ask::Get { cue, key } => {
            if let Some(l) = list_ref(cue).filter(|l| w.show.has_list(*l)) {
                if key.eq_ignore_ascii_case("isChildFlagged") {
                    let any = w.show.cues.iter().any(|c| c.list == l && c.flagged);
                    return Some(Ok(json!(any)));
                }
                let d = list_dict(w, l);
                let found = d
                    .as_object()
                    .and_then(|m| m.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)))
                    .map(|(_, v)| v.clone());
                return Some(found.ok_or_else(|| format!("a cue list has no {key}")));
            }
            let Some(c) = cues_named(w, cue)
                .first()
                .and_then(|id| w.show.cue(*id))
                .cloned()
            else {
                return Some(no_cue(cue));
            };
            cue_value(w, &c, key).ok_or_else(|| format!("cue {} has no {key}", c.number))
        }
        Ask::Values { cue, keys } => {
            let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
            if let Some(l) = list_ref(cue).filter(|l| w.show.has_list(*l)) {
                let d = list_dict(w, l);
                let mut map = serde_json::Map::new();
                for k in &keys {
                    if let Some(v) = d.get(*k) {
                        map.insert((*k).to_string(), v.clone());
                    }
                }
                return Some(Ok(Value::Object(map)));
            }
            let ids = cues_named(w, cue);
            let cues: Vec<Cue> = ids
                .iter()
                .filter_map(|id| w.show.cue(*id))
                .cloned()
                .collect();
            match cues.as_slice() {
                [] => no_cue(cue),
                [one] if cue != "active" => Ok(cue_dict(w, one, &keys, false)),
                many => Ok(Value::Array(
                    many.iter().map(|c| cue_dict(w, c, &keys, false)).collect(),
                )),
            }
        }
        Ask::Setting(name) => Ok(match name.as_str() {
            "showmode" => json!(w.show_mode),
            "mingotime" => json!(f64::from(w.show.go_guard_ms) / 1000.0),
            "doublegowindowremaining" => json!(0.0),
            _ => json!(false),
        }),
        Ask::Bad(why) => Err(why.clone()),
        _ => return None,
    })
}

/// A reply: `/reply<address>` with QLab's JSON.
pub fn reply(workspace: &str, address: &str, answer: Result<Option<Value>, String>) -> Vec<u8> {
    let mut body = serde_json::Map::new();
    body.insert("workspace_id".into(), json!(workspace));
    body.insert("address".into(), json!(address));
    match answer {
        Ok(data) => {
            body.insert("status".into(), json!("ok"));
            if let Some(d) = data {
                body.insert("data".into(), d);
            }
        }
        Err(why) => {
            body.insert("status".into(), json!("error"));
            body.insert("data".into(), json!(why));
        }
    }
    osc_message(
        &format!("/reply{address}"),
        &[OscArg::Text(Value::Object(body).to_string())],
    )
}

// ----- Clients ----------------------------------------------------------------

/// A client NewQ has heard from.
#[derive(Clone, Debug, PartialEq)]
pub struct Client {
    pub peer: Peer,
    pub heard: Instant,
    /// Asked `/updates 1`.
    pub updates: bool,
    /// Asked `/alwaysReply 1`.
    pub always_reply: bool,
}

/// The clients heard from, at most `MAX_CLIENTS`.
#[derive(Default, Debug)]
pub struct Clients {
    list: Vec<Client>,
}

impl Clients {
    /// Note that `peer` was heard from `now`, if it is remembered (only a
    /// client that asked for something kept: updates or every reply).
    pub fn heard(&mut self, peer: Peer, now: Instant) {
        if let Some(c) = self.list.iter_mut().find(|c| c.peer == peer) {
            c.heard = now;
        }
    }

    /// Set what `peer` asked for, remembering it (or forgetting it once it
    /// asks for nothing). A new one makes room by forgetting the UDP client
    /// heard from longest ago; an open TCP connection is never forgotten so
    /// (there are at most `server::MAX_CONNECTIONS`), and with no room among
    /// UDP clients a new UDP one isn't remembered. Whether it is.
    pub fn ask_for(
        &mut self,
        peer: Peer,
        now: Instant,
        updates: Option<bool>,
        always_reply: Option<bool>,
    ) -> bool {
        let i = match self.list.iter().position(|c| c.peer == peer) {
            Some(i) => i,
            None => {
                if updates != Some(true) && always_reply != Some(true) {
                    return false;
                }
                if self.list.len() >= MAX_CLIENTS {
                    let oldest = (0..self.list.len())
                        .filter(|&i| matches!(self.list[i].peer, Peer::Udp(_)))
                        .min_by_key(|&i| self.list[i].heard);
                    match oldest {
                        Some(i) => {
                            self.list.remove(i);
                        }
                        None if matches!(peer, Peer::Tcp(_)) => {}
                        None => return false,
                    }
                }
                self.list.push(Client {
                    peer,
                    heard: now,
                    updates: false,
                    always_reply: false,
                });
                self.list.len() - 1
            }
        };
        let c = &mut self.list[i];
        c.heard = now;
        if let Some(u) = updates {
            c.updates = u;
        }
        if let Some(a) = always_reply {
            c.always_reply = a;
        }
        if !c.updates && !c.always_reply {
            self.list.remove(i);
            return false;
        }
        true
    }

    pub fn get(&self, peer: Peer) -> Option<&Client> {
        self.list.iter().find(|c| c.peer == peer)
    }

    pub fn forget(&mut self, peer: Peer) {
        self.list.retain(|c| c.peer != peer);
    }

    /// Forget the UDP clients not heard from for `SILENCE` (a TCP client
    /// stays while its connection is open, as QLab's). Those forgotten.
    pub fn drop_silent(&mut self, now: Instant) -> Vec<Peer> {
        let mut gone = Vec::new();
        self.list.retain(|c| {
            let quiet = now.saturating_duration_since(c.heard) >= SILENCE;
            let keep = !(quiet && matches!(c.peer, Peer::Udp(_)));
            if !keep {
                gone.push(c.peer);
            }
            keep
        });
        gone
    }

    /// The clients that asked for updates.
    pub fn subscribed(&self) -> Vec<Peer> {
        self.list
            .iter()
            .filter(|c| c.updates)
            .map(|c| c.peer)
            .collect()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.list.len()
    }
}

// ----- Updates ---------------------------------------------------------------

/// What the updates are worked out from: each list's playhead, each cue's
/// settings and state, each list's cues, and the dashboard (paused, the
/// selection, Show mode).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Watch {
    playheads: BTreeMap<u32, Option<CueId>>,
    /// Each cue's settings (its JSON, hashed) and whether it plays and stands paused.
    cues: HashMap<CueId, (u64, (bool, bool))>,
    lists: BTreeMap<u32, u64>,
    dashboard: (bool, Option<CueId>, bool),
}

/// What is to be told, from `w`. `before`: the last look, whose cues'
/// settings are taken again when the show hasn't changed since
/// (`show_changed` false), so a big show isn't serialised four times a second.
pub fn watch(w: &World, before: Option<&Watch>, show_changed: bool) -> Watch {
    let mut playheads = BTreeMap::new();
    let mut lists = BTreeMap::new();
    for l in w.show.list_ids() {
        playheads.insert(l, playhead_of(w.engine, l));
        let mut h = Fnv::default();
        for c in w.show.cues.iter().filter(|c| c.list == l) {
            (c.id.0, c.parent.map(|p| p.0)).hash(&mut h);
        }
        lists.insert(l, h.finish());
    }
    let mut cues = HashMap::new();
    for c in &w.show.cues {
        let settings = before
            .filter(|_| !show_changed)
            .and_then(|b| b.cues.get(&c.id))
            .map(|v| v.0)
            .unwrap_or_else(|| {
                let mut h = Fnv::default();
                serde_json::to_string(c).unwrap_or_default().hash(&mut h);
                h.finish()
            });
        cues.insert(c.id, (settings, running(w, c.id)));
    }
    Watch {
        playheads,
        cues,
        lists,
        dashboard: (w.engine.paused, w.selected, w.show_mode),
    }
}

/// The update messages that tell a client who knew `old` of `now`. With no
/// `old` (the first look) nothing: a client asks for what it wants to know.
pub fn updates(workspace: &str, old: Option<&Watch>, now: &Watch) -> Vec<Vec<u8>> {
    let Some(old) = old else {
        return Vec::new();
    };
    let base = format!("/update/workspace/{workspace}");
    let mut out = Vec::new();
    for (list, at) in &now.playheads {
        if old.playheads.get(list) != Some(at) {
            let args: Vec<OscArg> = at
                .map(|id| OscArg::Text(unique_id(id)))
                .into_iter()
                .collect();
            out.push(osc_message(
                &format!("{base}/cueList/{}/playbackPosition", list_unique_id(*list)),
                &args,
            ));
        }
    }
    let mut changed: Vec<CueId> = now
        .cues
        .iter()
        .filter(|(id, h)| old.cues.get(id) != Some(h))
        .map(|(id, _)| *id)
        .chain(
            old.cues
                .keys()
                .filter(|id| !now.cues.contains_key(id))
                .copied(),
        )
        .collect();
    changed.sort();
    let lists: Vec<u32> = now
        .lists
        .iter()
        .filter(|(l, h)| old.lists.get(l) != Some(h))
        .map(|(l, _)| *l)
        .collect();
    if changed.len() > MANY_CHANGED || old.lists.keys().ne(now.lists.keys()) {
        // Many at once (a list renumbered, a show opened): the workspace as a
        // whole, which a client reads again, rather than a flood.
        out.push(osc_message(&base, &[]));
    } else {
        for id in changed {
            out.push(osc_message(
                &format!("{base}/cue_id/{}", unique_id(id)),
                &[],
            ));
        }
        for list in lists {
            out.push(osc_message(
                &format!("{base}/cue_id/{}", list_unique_id(list)),
                &[],
            ));
        }
    }
    if old.dashboard != now.dashboard {
        out.push(osc_message(&format!("{base}/dashboard"), &[]));
    }
    out
}

// ----- SLIP (OSC over TCP) ---------------------------------------------------

const END: u8 = 0xC0;
const ESC: u8 = 0xDB;
const ESC_END: u8 = 0xDC;
const ESC_ESC: u8 = 0xDD;

/// A packet framed for a TCP stream: double-ended SLIP, as OSC 1.1 and QLab.
pub fn slip(packet: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(packet.len() + 8);
    out.push(END);
    for &b in packet {
        match b {
            END => out.extend_from_slice(&[ESC, ESC_END]),
            ESC => out.extend_from_slice(&[ESC, ESC_ESC]),
            _ => out.push(b),
        }
    }
    out.push(END);
    out
}

/// Reads SLIP frames from a stream's bytes as they come.
#[derive(Default)]
pub struct Unslip {
    frame: Vec<u8>,
    escaped: bool,
    /// The frame under way grew past `MAX_FRAME`: it is skipped to its end.
    skipping: bool,
}

/// The biggest packet taken over TCP; a bigger one is dropped.
pub const MAX_FRAME: usize = 256 * 1024;

impl Unslip {
    /// The whole packets in `bytes` (and those before it, kept till now).
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for &b in bytes {
            if b == END {
                if !self.frame.is_empty() && !self.skipping {
                    out.push(std::mem::take(&mut self.frame));
                }
                self.frame.clear();
                self.escaped = false;
                self.skipping = false;
                continue;
            }
            let b = if self.escaped {
                self.escaped = false;
                match b {
                    ESC_END => END,
                    ESC_ESC => ESC,
                    other => other,
                }
            } else if b == ESC {
                self.escaped = true;
                continue;
            } else {
                b
            };
            if self.frame.len() >= MAX_FRAME {
                self.skipping = true;
                self.frame.clear();
            }
            if !self.skipping {
                self.frame.push(b);
            }
        }
        out
    }
}
