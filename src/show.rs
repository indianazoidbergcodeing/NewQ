//! Show file data model: cues, outputs, and (de)serialization.

use crate::clock::TimeOfDay;
use crate::media::playback::Playback;
use crate::timecode::Timecode;
pub use crate::timeline::{PauseFreeze, RunOut, TimelineKey, TimelinePoint, TimelineSettings};
// Tests name a marker through the show's types.
/// A computer of a show network (a display's or a sound output's).
pub use crate::net::node::NodeId;
#[cfg(test)]
pub use crate::timeline::Marker;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub mod compat;
pub use compat::{Kept, THIS_NEWQ};
pub mod screen;
pub use screen::{ScreenCue, ScreenTarget};
pub mod shader;
pub use shader::{ParamValue, ShaderCue};
pub mod buses;
pub mod faders;
pub mod masks;
pub mod props;
pub mod text_style;
pub mod variants;
pub mod wipes;
pub use faders::{MidiFader, ValueTarget};
pub use masks::{BlendMode, CueMask, MaskChannel, MaskFrom, MaskKind, MaskPicture, MaskShape};
pub use text_style::{TextBox, TextFont, TextOutline, TextSpan};
pub use variants::{CueVariants, VariantSet};
pub use wipes::{WipeAt, WipeDirection, WipeLook, WipeShape};
pub mod room;
pub use room::{Panning, PartMove, Place, PlaceTarget, Placed, Speaker};
#[cfg(test)]
mod pictures_tests;
pub use buses::{AudioBus, BusId, Duck, EqBand, EqKind, Limiter, Processing};
#[cfg(test)]
mod masks_tests;
#[cfg(test)]
mod precision_tests;
#[cfg(test)]
mod range_tests;
#[cfg(test)]
mod sequence_tests;
#[cfg(test)]
mod slices_tests;

pub const SHOW_EXTENSION: &str = "newq";
/// Volumes at or below this are treated as silence.
pub const MIN_DB: f32 = -60.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub struct CueId(pub u64);

/// A display or a sub display of the show: what a cue is sent to. (Code calls
/// both outputs.)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OutputId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AudioOutputId(pub u64);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Show {
    /// 1 = shows with outputs placed on displays (before displays and
    /// outputs were one thing), 2 = displays and sub displays.
    pub version: u32,
    /// The NewQ that saved the file this show was read from, as the file says
    /// (None: a file from before there was this field, or a show made here). `Show::save`
    /// always writes this NewQ's version into the file, whatever the show holds,
    /// so that whichever NewQ opens it next can tell whether a newer one wrote
    /// it (`compat::newer_than_this`): only the writer can say, and an older
    /// NewQ can't know what it is missing. In memory it stays as read and is
    /// written only when set, so a show sent over the network, kept for undo or
    /// compared for unsaved changes is as it was before there was this field.
    /// Older NewQs ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_with: Option<String>,
    pub name: String,
    /// The show's displays and sub displays, which cues are sent to. A
    /// display is assigned by the user to a monitor and stays assigned: if
    /// the monitor goes away it shows nothing until it is back or is
    /// assigned to another.
    pub outputs: Vec<OutputConfig>,
    /// Shows from before displays and outputs were one thing kept these
    /// lists; `migrate_legacy` folds them into `outputs`.
    #[serde(default, rename = "displays", skip_serializing)]
    pub(crate) legacy_displays: Vec<LegacyDisplaySlot>,
    #[serde(
        default,
        rename = "sub_displays",
        alias = "virtual_displays",
        skip_serializing
    )]
    pub(crate) legacy_sub_displays: Vec<LegacySubDisplay>,
    /// Named destinations for sound, each on an audio device. With none, all
    /// sound goes to the system's default device. The first is the default
    /// for cues that don't choose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audio_outputs: Vec<AudioOutputConfig>,
    /// Named buses between cues and the audio outputs (`show::buses`). None
    /// in a show that doesn't use them: cues go straight to their outputs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audio_buses: Vec<AudioBus>,
    pub cues: Vec<Cue>,
    /// Cue lists besides the main one, each with a playhead of its own. The
    /// cues of a list are together in `cues`, the main list first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lists: Vec<CueList>,
    /// What the main list is called, if not "Main".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_list_name: Option<String>,
    pub next_id: u64,
    /// Fade time used by the Panic / Stop All button.
    #[serde(default = "default_panic_fade")]
    pub panic_fade: f64,
    /// A second GO this many milliseconds or less after one is ignored (a
    /// bouncing button, a nervous finger): the GO key, the GO button and a
    /// remote's GO alike. 0 is off, as shows from before it have it.
    #[serde(default, skip_serializing_if = "no_delay")]
    pub go_guard_ms: u32,
    /// A picture that cuts or crossfades in replaces only what is on its own
    /// layer of its display, and the cues a "start all together" group starts
    /// share the display. Off for shows from before this was so (a file without
    /// it): there a cut or crossfade replaced everything on the display and the
    /// children of such a group replaced each other, and they still do. New
    /// shows have it on; Settings turns it on or off.
    #[serde(default, skip_serializing_if = "is_false")]
    pub own_layers: bool,
    /// Lining sound up with picture. Nothing is held back unless set.
    #[serde(default, skip_serializing_if = "SyncSettings::is_default")]
    pub sync: SyncSettings,
    /// OSC and MIDI control. Off unless the show asks for it.
    #[serde(default, skip_serializing_if = "RemoteSettings::is_default")]
    pub remote: RemoteSettings,
    /// The media manager's library: folders whose media goes to every
    /// computer of a show network, used by a cue or not (rulings R15, R19).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library_folders: Vec<PathBuf>,
    /// In a show network, a display whose cue's file hasn't reached its
    /// computer shows black instead of the "Media transferring" card.
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_transfer_cards: bool,
    /// What a display computer's screens show while they wait for the show
    /// (its name, address and how it stands): `WaitCards`.
    /// (One a newer NewQ wrote reads as the default, `compat::lenient`.)
    #[serde(
        default,
        skip_serializing_if = "WaitCards::is_default",
        deserialize_with = "compat::lenient"
    )]
    pub wait_cards: WaitCards,
    /// Whether a backup takes control by itself when the primary has been
    /// silent for its grace time (`net::failover`, R7). Off unless set; read
    /// leniently, unwritten at its default.
    #[serde(
        default,
        skip_serializing_if = "crate::net::failover::Takeover::is_default",
        deserialize_with = "compat::lenient"
    )]
    pub takeover: crate::net::failover::Takeover,
    /// The 3D stage: a venue model and the screens in it (`stage3d`).
    #[serde(default, skip_serializing_if = "crate::stage3d::Stage3d::is_empty")]
    pub stage3d: crate::stage3d::Stage3d,
    /// The Preview pane's multiview as the user arranged it (`multiview.rs`):
    /// how many tiles and which output each shows. None: every output in an
    /// automatic grid, as before there was a choice.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::multiview::lenient"
    )]
    pub multiview: Option<crate::multiview::Layout>,
    /// Cue templates (`show::props`): for each kind that has one, the cue
    /// whose settings new cues of that kind start with. None at first, and
    /// then nothing is written. (A template of a kind a later NewQ made is
    /// kept and never used; one that can't be read at all is left out.)
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "props::lenient_templates"
    )]
    pub templates: Vec<Cue>,
    /// Content variants (`show::variants`): named sets of choices ("Language":
    /// English, French), one in use each, that cues follow. None at first, and
    /// then nothing is written; one that can't be read is left out.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "compat::lenient_vec"
    )]
    pub variants: Vec<VariantSet>,
    /// The highest variant set or choice id ever given, when a set or choice
    /// taken out held it (`show::variants`): never given again, so a cue or a
    /// control cue that named the one taken out never names another. None,
    /// and unwritten, while the ids there show it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant_high: Option<u32>,
    /// The show's fields that a newer NewQ wrote and this one doesn't know,
    /// kept as they were and written back (`show::compat`). Empty for a show
    /// this NewQ wrote, and then nothing is written.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// When a display computer shows its start-up card (its name, address, who
/// runs the show and how it stands) on its screens. Once the show has started
/// (the primary played its first cue), a screen with nothing playing is black
/// for the rest of the run whatever this says; Identify shows the name
/// whatever it says. (The variants keep their names, which are in show files.)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WaitCards {
    /// From start-up until the show starts (`app/play.rs::card_shows`).
    #[default]
    UntilReady,
    /// As `UntilReady`, and always on screens the show doesn't use.
    AlsoUnused,
    /// Never once the computer is in a show network: black from start-up.
    Never,
}

impl WaitCards {
    pub const ALL: [WaitCards; 3] = [
        WaitCards::UntilReady,
        WaitCards::AlsoUnused,
        WaitCards::Never,
    ];

    pub fn is_default(&self) -> bool {
        *self == WaitCards::UntilReady
    }

    /// What the setting's menu says.
    pub fn label(self) -> &'static str {
        match self {
            WaitCards::UntilReady => "From start-up until the first cue",
            WaitCards::AlsoUnused => "Until the first cue, and on screens the show doesn't use",
            WaitCards::Never => "Never (black)",
        }
    }
}

/// A named audio output, on one of the machine's audio devices.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioOutputConfig {
    pub id: AudioOutputId,
    pub name: String,
    /// The device's name; None = the system's default device.
    #[serde(default)]
    pub device: Option<String>,
    /// Milliseconds this output's sound is held back, to line it up with the
    /// picture (a Bluetooth speaker, a long cable run, a slow display).
    #[serde(default, skip_serializing_if = "no_delay")]
    pub delay_ms: u32,
    /// The computers of a show network that play it (R10); none = the
    /// primary alone, as a show without a network has it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computers: Vec<NodeId>,
    /// The device it plays on, on each of those computers that doesn't use its
    /// system default (the primary uses `device`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub devices_on: BTreeMap<NodeId, String>,
    /// EQ, a delay to line the speakers up, a limiter and ducking
    /// (`show::buses`); all off unless set.
    #[serde(default, skip_serializing_if = "Processing::is_default")]
    pub processing: Processing,
    /// Its device channels placed in the room (`show::room`), for the buses
    /// whose cues are placed in the room. None unless set.
    /// (Read leniently: a speaker a later NewQ wrote that this one can't
    /// read is left out, never the show.)
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "compat::lenient_vec"
    )]
    pub speakers: Vec<Speaker>,
}

impl AudioOutputConfig {
    /// The device it plays on on computer `me` (`Some(None)`: the system's
    /// default), or None when it is given only to other computers. `primary`:
    /// `me` runs the show (the primary, or a computer in no network). One given
    /// to no computer plays on the primary alone (and on a computer in no
    /// network, as before networks): a display computer leaves it to the primary.
    pub fn device_here(&self, me: NodeId, primary: bool) -> Option<Option<String>> {
        if self.computers.is_empty() {
            return primary.then(|| self.device.clone());
        }
        if !self.computers.contains(&me) {
            return None;
        }
        Some(match self.devices_on.get(&me) {
            Some(d) => Some(d.clone()),
            None if primary => self.device.clone(),
            None => None,
        })
    }

    /// Whether computer `id` plays it; `primary` is the primary's id (which
    /// plays it when no computer is named).
    pub fn plays_on(&self, id: NodeId, primary: NodeId) -> bool {
        if self.computers.is_empty() {
            id == primary
        } else {
            self.computers.contains(&id)
        }
    }

    /// Give it to computer `id`, or take it away, as ticked on the primary
    /// `primary`. The primary alone is written as no computer; the last one
    /// can't be taken away.
    pub fn set_plays_on(&mut self, id: NodeId, on: bool, primary: NodeId) {
        if self.computers.is_empty() {
            self.computers.push(primary);
        }
        if on {
            if !self.computers.contains(&id) {
                self.computers.push(id);
            }
        } else if self.computers.len() > 1 {
            self.computers.retain(|c| *c != id);
            self.devices_on.remove(&id);
        }
        if self.computers == [primary] {
            self.computers.clear();
        }
    }

    /// After a takeover (stage 5): whether it is given by name to `old`, the
    /// primary `me` took control from, and not to `me`, so the new primary
    /// plays none of it. One given to no computer follows the primary and
    /// isn't. A named one stays where it was put (the old primary may still be
    /// there with the sound system on it): the page offers `move_to`.
    pub fn left_with(&self, old: NodeId, me: NodeId) -> bool {
        old != me && self.computers.contains(&old) && !self.computers.contains(&me)
    }

    /// Played by the primary `me` in place of computer `old` (its *Play it
    /// here instead*): the other computers given it keep it. Left with this
    /// one alone it is written as no computer, and a device chosen for it on
    /// `me` becomes the primary's `device`.
    pub fn move_to(&mut self, old: NodeId, me: NodeId) {
        if !self.computers.contains(&old) {
            return;
        }
        if !self.computers.contains(&me) {
            self.computers.push(me);
        }
        self.computers.retain(|c| *c != old);
        self.devices_on.remove(&old);
        if self.computers == [me] {
            self.computers.clear();
            if let Some(d) = self.devices_on.remove(&me) {
                self.device = Some(d);
            }
        }
    }

    /// The device it is set to on computer `me` when this computer hasn't one
    /// of that name (`devices`: those it has; none listed yet: unknown).
    pub fn device_missing(&self, me: NodeId, primary: bool, devices: &[String]) -> Option<String> {
        let name = self.device_here(me, primary)??;
        (!devices.is_empty() && !devices.contains(&name)).then_some(name)
    }
}

fn no_delay(v: &u32) -> bool {
    *v == 0
}

/// The most a delay can be set to, in milliseconds.
pub const MAX_DELAY_MS: u32 = 2000;

/// How sound and picture are lined up. Each is a delay, so whichever is
/// ahead is the one to hold back. These apply to everything; each audio output
/// and each video output can add its own on top.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncSettings {
    /// Milliseconds all sound is held back.
    pub audio_ms: u32,
    /// Milliseconds all pictures are held back.
    pub video_ms: u32,
}

impl SyncSettings {
    pub fn is_default(&self) -> bool {
        *self == SyncSettings::default()
    }
}

/// Which remote-control listeners run while this show is open.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteSettings {
    /// Listen for OSC over UDP.
    pub osc: bool,
    pub osc_port: u16,
    /// Listen to a MIDI input.
    pub midi: bool,
    /// Name of the MIDI input to use.
    pub midi_port: Option<String>,
    /// Only accept channel messages on this channel (0 to 15); None = any.
    pub midi_channel: Option<u8>,
    /// Only act on MIDI Show Control messages for this device id (0 to 111;
    /// messages to everyone, 127, always count); None = any.
    pub msc_device: Option<u8>,
    /// Follow MIDI Time Code on that input, firing cues at their timecodes.
    pub mtc: bool,
    /// Follow LTC from an audio input (which input and channel is this
    /// computer's, `Prefs::ltc_device`). With `mtc` too, whichever is running.
    #[serde(skip_serializing_if = "is_false")]
    pub ltc: bool,
    /// MIDI Time Code at 29.97 counts as drop frame. MTC's rate says 29.97
    /// and nothing of how its frames are numbered; NewQ's own timecode cue
    /// numbers 29.97 non-drop unless asked, so off (non-drop) by default.
    #[serde(skip_serializing_if = "is_false")]
    pub mtc_drop: bool,
    /// Serve the web remote (a page for a phone or tablet) on `web_port`.
    pub web: bool,
    pub web_port: u16,
    /// Asked for by the web remote; empty = none. Kept in the show file.
    pub web_pin: String,
    /// Send the show's state as OSC to this `host:port` (see `feedback.rs`); empty = off.
    pub osc_feedback: String,
    /// Control changes on the MIDI input that move a cue's value (`show::faders`).
    /// The input and the cues are the show's, so the mappings are too.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "compat::lenient_vec"
    )]
    pub midi_faders: Vec<MidiFader>,
}

impl Default for RemoteSettings {
    fn default() -> Self {
        RemoteSettings {
            osc: false,
            osc_port: 53000,
            midi: false,
            midi_port: None,
            midi_channel: None,
            msc_device: None,
            mtc: false,
            ltc: false,
            mtc_drop: false,
            web: false,
            web_port: 8080,
            web_pin: String::new(),
            osc_feedback: String::new(),
            midi_faders: Vec::new(),
        }
    }
}

impl RemoteSettings {
    pub fn is_default(&self) -> bool {
        *self == RemoteSettings::default()
    }

    /// Timecode is followed from somewhere: MTC (on a MIDI input that is
    /// listened to) or LTC.
    #[cfg(test)]
    pub fn follows_timecode(&self) -> bool {
        (self.midi && self.mtc) || self.ltc
    }
}

fn default_panic_fade() -> f64 {
    1.0
}

impl Default for Show {
    fn default() -> Self {
        let mut show = Show {
            version: 2,
            name: "Untitled Show".into(),
            outputs: Vec::new(),
            legacy_displays: Vec::new(),
            legacy_sub_displays: Vec::new(),
            audio_outputs: Vec::new(),
            audio_buses: Vec::new(),
            lists: Vec::new(),
            main_list_name: None,
            cues: Vec::new(),
            next_id: 1,
            panic_fade: default_panic_fade(),
            go_guard_ms: 0,
            own_layers: true,
            sync: SyncSettings::default(),
            remote: RemoteSettings::default(),
            library_folders: Vec::new(),
            no_transfer_cards: false,
            wait_cards: WaitCards::UntilReady,
            takeover: Default::default(),
            stage3d: Default::default(),
            multiview: None,
            templates: Vec::new(),
            variants: Vec::new(),
            variant_high: None,
            saved_with: None,
            extra: serde_json::Map::new(),
        };
        let id = OutputId(show.alloc_id());
        show.outputs.push(OutputConfig::new(id, "Display 1".into()));
        show
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct DisplayRef {
    /// What the monitor was called: its model where the system says, else the
    /// name the system reported.
    pub name: String,
    /// Index in the OS monitor list, which tells look-alike monitors apart.
    pub index: usize,
    /// What stays the same for this monitor (make, model, serial number), where
    /// the system tells it; the display is found by this when it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware: Option<String>,
}

/// A connected monitor as the operating system describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorKey {
    /// What to call it and recognise it by: its make and model when the
    /// system says, else the name it reports.
    pub identity: String,
    /// The name the system reports (all that older shows recorded).
    pub raw: String,
    /// Its make, model and serial number, where the system tells them.
    pub hardware: Option<String>,
}

impl MonitorKey {
    fn matches(&self, name: &str) -> bool {
        self.identity == name || self.raw == name
    }

    /// The reference a display assigned to this monitor keeps.
    pub fn reference(&self, index: usize) -> DisplayRef {
        DisplayRef {
            name: self.identity.clone(),
            index,
            hardware: self.hardware.clone(),
        }
    }
}

/// How many of the connected monitors look just like monitor `i` (the same
/// make and model, or when the system says nothing, the same name).
pub fn twins_of(monitors: &[MonitorKey], i: usize) -> u32 {
    let m = &monitors[i];
    monitors
        .iter()
        .filter(|k| match (&m.hardware, &k.hardware) {
            (Some(a), Some(b)) => hardware_model(a) == hardware_model(b),
            _ => k.identity == m.identity,
        })
        .count()
        .max(1) as u32
}

/// The make-and-model part of a hardware id: what look-alikes share.
fn hardware_model(id: &str) -> &str {
    id.split(':').next().unwrap_or(id)
}

/// What a display of the show is attached to right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayState {
    /// No monitor chosen for it.
    Unassigned,
    /// The monitor it was assigned to isn't connected.
    Missing,
    /// Assigned to this connected monitor (an index into the list of monitors).
    Connected(usize),
    /// Assigned to the monitor the main window is on, which outputs never
    /// cover.
    OnMainWindowDisplay(usize),
}

/// Find the monitor a display of the show was assigned to. Only that monitor
/// will do: when it isn't there, no other is picked in its place. `twins` is
/// how many look-alikes there were when it was assigned.
pub fn display_state(
    monitor: Option<&DisplayRef>,
    twins: u32,
    monitors: &[MonitorKey],
    control: Option<usize>,
) -> DisplayState {
    let Some(r) = monitor else {
        return DisplayState::Unassigned;
    };
    // By hardware identity when both have one; by name when the system
    // didn't say (an older show, or a system that tells nothing).
    let by_hardware = r.hardware.is_some() && monitors.iter().any(|m| m.hardware.is_some());
    let same: Vec<usize> = (0..monitors.len())
        .filter(|&i| match (&r.hardware, by_hardware) {
            (Some(h), true) => monitors[i].hardware.as_ref() == Some(h),
            _ => monitors[i].matches(&r.name),
        })
        .collect();
    let found = match same.len() {
        0 => None,
        1 if twins <= 1 => Some(same[0]),
        // A hardware id with a serial number names one monitor outright, even
        // when other monitors of its model were there (`twins` counts those).
        1 if by_hardware && r.hardware.as_deref().is_some_and(|h| h.contains(':')) => Some(same[0]),
        // Look-alikes can only be told apart by their order, and then only
        // when they are all there.
        n if n >= twins as usize && same.contains(&r.index) => Some(r.index),
        _ => None,
    };
    match found {
        None => DisplayState::Missing,
        Some(i) if Some(i) == control => DisplayState::OnMainWindowDisplay(i),
        Some(i) => DisplayState::Connected(i),
    }
}

/// What shows from before displays and outputs were one thing recorded.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct LegacyDisplaySlot {
    id: u64,
    name: String,
    #[serde(default)]
    monitor: Option<DisplayRef>,
    #[serde(default = "one_twin")]
    twins: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct LegacySubDisplay {
    id: u64,
    name: String,
    #[serde(default)]
    display: Option<u64>,
    #[serde(default)]
    parent: DisplayRef,
    area: Corners,
}

#[derive(Clone, Debug, Default, Deserialize)]
enum LegacyPlacement {
    /// Picked automatically: a monitor other than the main window's.
    #[default]
    Auto,
    MainWindow,
    Display(DisplayRef),
    Slot(u64),
    #[serde(alias = "Virtual")]
    SubDisplay(u64),
}

fn one_twin() -> u32 {
    1
}

fn is_one(v: &u32) -> bool {
    *v == 1
}

fn is_unnamed(d: &DisplayRef) -> bool {
    *d == DisplayRef::default()
}

fn is_whole(c: &Corners) -> bool {
    *c == Corners::default()
}

fn is_default_pattern(p: &PatternKind) -> bool {
    *p == PatternKind::default()
}

/// The pictures a display can show to line it up (see `pattern`). The first
/// is the one a display starts with: the HD colour bars (SMPTE RP 219 / ARIB
/// STD-B28), 4:3 in the middle of whatever shape the display is. A pattern a later NewQ
/// writes (in a show file, or in one a show network sends) reads as the
/// default, so the rest of the show still loads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub enum PatternKind {
    /// The HD colour bars (SMPTE RP 219, ARIB STD-B28), the default since 0.24.7.
    #[default]
    SmpteHd,
    /// The classic SMPTE bars (ECR 1-1978), the default in 0.24.6.
    Smpte,
    Bars,
    Grid,
    Crosshatch,
    Checkerboard,
    Circles,
    GreySteps,
    Ramp,
    White,
    Black,
    Colours,
    Frame,
    Focus,
}

impl<'de> Deserialize<'de> for PatternKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        // Written under the variant's own name, which is also its Debug name.
        Ok(PatternKind::ALL
            .into_iter()
            .find(|k| format!("{k:?}") == name)
            .unwrap_or_default())
    }
}

impl PatternKind {
    pub const ALL: [PatternKind; 14] = [
        PatternKind::SmpteHd,
        PatternKind::Smpte,
        PatternKind::Bars,
        PatternKind::Grid,
        PatternKind::Crosshatch,
        PatternKind::Checkerboard,
        PatternKind::Circles,
        PatternKind::GreySteps,
        PatternKind::Ramp,
        PatternKind::White,
        PatternKind::Black,
        PatternKind::Colours,
        PatternKind::Frame,
        PatternKind::Focus,
    ];

    /// Whether the pattern draws the display's number over itself (see
    /// `pattern::colour`); the others have no room for it.
    pub fn draws_number(self) -> bool {
        matches!(
            self,
            PatternKind::SmpteHd
                | PatternKind::Smpte
                | PatternKind::Bars
                | PatternKind::Grid
                | PatternKind::Circles
                | PatternKind::Frame
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            PatternKind::SmpteHd => "SMPTE colour bars (HD)",
            PatternKind::Smpte => "SMPTE colour bars, classic",
            PatternKind::Bars => "Colour bars and number",
            PatternKind::Grid => "Grid",
            PatternKind::Crosshatch => "Crosshatch",
            PatternKind::Checkerboard => "Checkerboard",
            PatternKind::Circles => "Circles",
            PatternKind::GreySteps => "Grey steps",
            PatternKind::Ramp => "Grey ramp",
            PatternKind::White => "White",
            PatternKind::Black => "Black",
            PatternKind::Colours => "Red, green, blue, cyan, magenta, yellow",
            PatternKind::Frame => "Edges and safe areas",
            PatternKind::Focus => "Focus lines",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            PatternKind::SmpteHd => {
                "The HD colour bars (SMPTE RP 219) and the display's number: 75% bars, full colours, a grey ramp and black-level strips, 4:3 in the middle with grey beside them: colour, brightness, banding and black level"
            }
            PatternKind::Smpte => {
                "SMPTE colour bars and the display's number, the bars 4:3 in the middle and grey beside them on a wider display: colour, brightness and black level"
            }
            PatternKind::Bars => {
                "Colour bars with a grid and the display's number: which screen is which, and colour"
            }
            PatternKind::Grid => {
                "A coarse grid with a centre cross and the number: squareness, keystone and where the picture lands"
            }
            PatternKind::Crosshatch => {
                "A fine grid of square cells, one pixel lines: straightness and warp, mesh and corner pin"
            }
            PatternKind::Checkerboard => {
                "Black and white squares: edges, sharpness and the shape of a warped picture"
            }
            PatternKind::Circles => {
                "Concentric circles and diagonals: they are round when the picture has the right shape"
            }
            PatternKind::GreySteps => {
                "Eleven steps from black to white: brightness and contrast, and that dark greys can be told apart"
            }
            PatternKind::Ramp => {
                "A smooth ramp from black to white: banding and whether the whole range shows"
            }
            PatternKind::White => {
                "All white: uniformity, hot spots, dust, and how bright the screen is"
            }
            PatternKind::Black => {
                "All black: black level and light leaking from the projector or panel"
            }
            PatternKind::Colours => {
                "Pure red, green and blue over cyan, magenta and yellow: colour balance and dead pixels"
            }
            PatternKind::Frame => {
                "Frames at the very edge, at 90% (action safe) and at 80% (title safe), with diagonals: overscan and cropping"
            }
            PatternKind::Focus => {
                "Lines one and two pixels wide in both directions: focus, and whether pixels are shown one for one"
            }
        }
    }

    /// Whether the pattern is made of single pixels, so it is drawn at the
    /// display's own size rather than a smaller one scaled up.
    pub fn pixel_exact(self) -> bool {
        matches!(self, PatternKind::Crosshatch | PatternKind::Focus)
    }
}

/// A display, assigned to a monitor, or a sub display, an area of one. Cues
/// are sent to either.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutputConfig {
    pub id: OutputId,
    pub name: String,
    /// Whether it is shown at all.
    pub enabled: bool,
    #[serde(default)]
    pub test_pattern: bool,
    /// Which test pattern it shows when `test_pattern` is on.
    #[serde(default, skip_serializing_if = "is_default_pattern")]
    pub pattern: PatternKind,
    /// Whether the patterns that have room for it draw the display's number.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub pattern_number: bool,
    /// Keystone / corner pin applied to everything on a display. (A sub
    /// display's area is its keystone.)
    #[serde(default)]
    pub corners: Corners,
    /// A finer warp than four corners (see `mesh`). When there is one it takes
    /// the place of `corners` on a display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<crate::mesh::Mesh>,
    /// Display: it shows part of another display's picture instead of its own,
    /// so several projectors can show one wide picture between them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_of: Option<PartOf>,
    /// The size of the picture in pixels when it isn't the size of the monitor
    /// the display is on: a wide picture that projectors share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<(u32, u32)>,
    /// Display: edges that fade out where projectors overlap.
    #[serde(default, skip_serializing_if = "EdgeBlend::is_unset")]
    pub blend: EdgeBlend,
    /// Display: an MPCDI file's warp and blend for one of its regions, in
    /// place of its own corner pin, mesh and edge blend while on. Only the
    /// reference: the file is read by the app (`mpcdi_live.rs`). (One this
    /// NewQ can't read reads as none, `compat::lenient`.)
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "compat::lenient"
    )]
    pub mpcdi: Option<MpcdiRef>,
    /// Display: its picture is also sent out as a video stream. (One of a
    /// kind a newer NewQ wrote reads as none, `compat::lenient`.)
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "compat::lenient"
    )]
    pub stream: Option<StreamOut>,
    /// Milliseconds everything on it is held back (a slow projector).
    #[serde(default, skip_serializing_if = "no_delay")]
    pub delay_ms: u32,
    /// Display: the monitor it is assigned to; None = not assigned, so it is
    /// shown only in the main window's preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<DisplayRef>,
    /// Display: the computer of a show network whose monitor that is; None =
    /// the primary's (or, outside a network, this computer's). A display on
    /// another computer opens no window here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<NodeId>,
    /// How many look-alike monitors (the same make and model) were connected
    /// when it was assigned. With identical monitors the display can only be
    /// told apart by their order, so it is not used unless they are all
    /// connected: a guess could put the picture on the wrong one.
    #[serde(default = "one_twin", skip_serializing_if = "is_one")]
    pub twins: u32,
    /// Sub display: the display it is an area of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<OutputId>,
    /// Sub display: its four corners on that display. Any convex shape; the
    /// whole display by default.
    #[serde(default, skip_serializing_if = "is_whole")]
    pub area: Corners,
    /// Display: its picture is the 3D stage seen from a viewpoint, not its
    /// cues (`stage3d::StageSource`). None, and unwritten, for a display that
    /// shows its cues as always. A source a later NewQ wrote that this one
    /// doesn't know reads as None (`stage3d::lenient_option`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::stage3d::lenient_option"
    )]
    pub source: Option<crate::stage3d::StageSource>,
    /// A canvas: how its picture lands on the screens that show it
    /// (`stage3d::layout`): each screen its part (the default, unwritten),
    /// or thrown from a seat. Only a canvas (`Show::is_canvas`) is laid out;
    /// any other display keeps it unused. A layout a later NewQ wrote is kept
    /// as written and drawn as each screen its part.
    #[serde(
        default,
        skip_serializing_if = "crate::stage3d::layout::CanvasLayout::is_default"
    )]
    pub layout: crate::stage3d::layout::CanvasLayout,
    /// Display: how finely its picture is composited (`deep.rs`): 8 bits a
    /// channel, as always (the default, unwritten), or 16 (half floats), so
    /// dark gradients don't band through the fades, the edge blend and the
    /// black-level lift. A sub display is drawn at its display's.
    #[serde(default, skip_serializing_if = "Precision::is_default")]
    pub precision: Precision,
    /// Display: SDR as always (the default, unwritten), or HDR in PQ or HLG
    /// where its monitor's computer offers it (`deep.rs`); only at 16 bits
    /// (`Show::range_of`). A sub display is drawn at its display's.
    #[serde(default, skip_serializing_if = "DynamicRange::is_default")]
    pub range: DynamicRange,
    /// Display, in HDR: how bright the SDR picture's white is, in nits
    /// (`SDR_WHITE`, BT.2408's 203, the default, unwritten). Read through
    /// `sdr_white_nits`: a file's value out of range is kept within it.
    #[serde(
        default = "sdr_white_default",
        skip_serializing_if = "is_sdr_white_default",
        deserialize_with = "sdr_white_lenient"
    )]
    pub sdr_white: f32,
    /// What a later NewQ wrote that this one doesn't know: kept as it was
    /// (from 0.29; an older NewQ drops them when it saves).
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, serde_json::Value>,
    /// Older shows: where an output was placed, folded into the fields
    /// above by `Show::migrate_legacy`.
    #[serde(default, skip_serializing)]
    placement: Option<LegacyPlacement>,
    /// Older shows: the monitor chosen before there were placements.
    #[serde(default, skip_serializing)]
    display: Option<DisplayRef>,
    /// Set by `migrate_legacy` for an output that was picked a monitor
    /// automatically, until `assign_automatic_displays` has chosen once.
    #[serde(skip)]
    needs_monitor: bool,
}

impl OutputConfig {
    /// A display, not assigned to a monitor yet.
    pub fn new(id: OutputId, name: String) -> Self {
        OutputConfig {
            id,
            name,
            enabled: true,
            test_pattern: false,
            pattern: PatternKind::default(),
            pattern_number: true,
            corners: Corners::default(),
            mesh: None,
            part_of: None,
            picture: None,
            blend: EdgeBlend::default(),
            mpcdi: None,
            stream: None,
            delay_ms: 0,
            monitor: None,
            computer: None,
            twins: 1,
            within: None,
            area: Corners::default(),
            source: None,
            layout: Default::default(),
            precision: Precision::default(),
            range: DynamicRange::default(),
            sdr_white: SDR_WHITE,
            extra: Default::default(),
            placement: None,
            display: None,
            needs_monitor: false,
        }
    }

    pub fn is_sub_display(&self) -> bool {
        self.within.is_some()
    }

    /// Whether this display is shown on computer `me` (not on another
    /// computer of a show network).
    pub fn is_on(&self, me: NodeId) -> bool {
        self.computer.is_none_or(|c| c == me)
    }
}

/// A display showing part of another display's picture: which display, and
/// which part, as fractions of that picture (left, top, width, height).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartOf {
    pub display: OutputId,
    pub area: [f32; 4],
}

/// A display's picture sent out as video, to a virtual camera or over the
/// network, so a video call or a streaming program can use it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StreamOut {
    pub enabled: bool,
    pub kind: StreamKind,
    pub fps: u32,
    /// How tall the picture is sent; the width follows its shape.
    pub height: u32,
}

impl Default for StreamOut {
    fn default() -> Self {
        StreamOut {
            enabled: false,
            kind: StreamKind::default(),
            fps: 30,
            height: 720,
        }
    }
}

impl StreamOut {
    /// The same with its numbers in a range FFmpeg and the machine can take.
    pub fn clamped(&self) -> StreamOut {
        StreamOut {
            fps: self.fps.clamp(1, 60),
            height: self.height.clamp(16, 2160),
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StreamKind {
    /// A Video4Linux loopback device (Linux): what Zoom, Teams and OBS
    /// see as a camera.
    VirtualCamera { device: String },
    /// MPEG-TS over UDP, which OBS can take as a media source.
    Udp { host: String, port: u16 },
    /// Any FFmpeg output: the arguments that follow the input.
    Custom { args: String },
    /// An NDI source of this name on the network (needs NDI's runtime).
    Ndi { name: String },
    /// A recording to a file on this computer. The picture's size is the
    /// stream's height setting; `area` keeps only part of it.
    Record {
        /// Where the file goes; empty is the Downloads folder. The file is named
        /// by the day and time the recording started.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        folder: String,
        #[serde(default)]
        codec: RecordCodec,
        #[serde(default)]
        container: RecordContainer,
        /// The video bitrate, in kilobits a second.
        #[serde(
            default = "default_record_kbps",
            skip_serializing_if = "is_default_record_kbps"
        )]
        kbps: u32,
        /// None records the whole picture.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        area: Option<RecordArea>,
        /// Sound to record with it: None records the picture alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audio: Option<RecordAudio>,
    },
    /// A Blackmagic output (an UltraStudio Express Monitor or Mini Monitor, a
    /// DeckLink card): SDI or HDMI, not a display of the computer. FFmpeg
    /// reaches it with its `decklink` output, which only some builds have.
    /// `size` (`1920x1080`) scales the picture to a mode the device has; empty
    /// sends the display's own size.
    DeckLink {
        device: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        size: String,
        /// The rate is the display's divided by 1.001 (29.97, 59.94).
        #[serde(default, skip_serializing_if = "is_false")]
        ntsc: bool,
    },
    /// Publishing to a streaming server such as MediaMTX, which then serves the
    /// picture to any number of viewers (RTSP, RTMP or SRT). H.264, picture only.
    Server {
        protocol: ServerProtocol,
        host: String,
        /// 0 means the protocol's usual port.
        port: u16,
        /// The stream's name on the server (`newq` in `rtsp://host:8554/newq`).
        path: String,
        /// The video bitrate, in kilobits a second.
        kbps: u32,
        /// The network connection viewers reach this stream by: its address
        /// is what the player link and its QR code carry, and the server's
        /// address when MediaMTX runs on this computer. Empty means any.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        adapter: String,
        /// The port of MediaMTX's web player (WebRTC; 8889 by default).
        #[serde(
            default = "default_player_port",
            skip_serializing_if = "is_default_player_port"
        )]
        player_port: u16,
        /// Run MediaMTX inside NewQ (it comes with NewQ) rather than using one
        /// that is already running: the address above is then this computer.
        #[serde(default, skip_serializing_if = "is_false")]
        host_here: bool,
        /// The H.264 encoder to use (FFmpeg's name, `h264_amf`), or empty to
        /// let NewQ pick the first one that works.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        encoder: String,
    },
}

/// The video codec of a recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordCodec {
    #[default]
    H264,
    H265,
}

impl RecordCodec {
    pub const ALL: [RecordCodec; 2] = [Self::H264, Self::H265];

    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::H265 => "H.265 (HEVC)",
        }
    }
}

/// The file a recording is written to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordContainer {
    Mov,
    /// Survives NewQ or the computer stopping mid-recording; the others are
    /// unplayable if it stops before they are closed.
    #[default]
    Mkv,
    Mp4,
}

impl RecordContainer {
    pub const ALL: [RecordContainer; 3] = [Self::Mov, Self::Mkv, Self::Mp4];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mov => "MOV",
            Self::Mkv => "MKV",
            Self::Mp4 => "MP4",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mov => "mov",
            Self::Mkv => "mkv",
            Self::Mp4 => "mp4",
        }
    }

    /// FFmpeg's name for the muxer that writes this container.
    pub fn muxer(self) -> &'static str {
        match self {
            Self::Mov => "mov",
            Self::Mkv => "matroska",
            Self::Mp4 => "mp4",
        }
    }
}

/// The part of a display's picture that is recorded, as fractions of the
/// picture from its top left corner (0 to 1).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecordArea {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Default for RecordArea {
    fn default() -> Self {
        RecordArea {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        }
    }
}

impl RecordArea {
    /// The same kept inside the picture and at least 1% across.
    pub fn clamped(self) -> RecordArea {
        // A number that isn't one (NaN) is the whole picture's, not a panic in
        // `clamp` (which refuses a NaN bound, and `1.0 - x` would be one).
        let sane = |v: f32, whole: f32| if v.is_finite() { v } else { whole };
        let (x, y) = (sane(self.x, 0.0), sane(self.y, 0.0));
        let (w, h) = (sane(self.w, 1.0), sane(self.h, 1.0));
        let x = x.clamp(0.0, 0.99);
        let y = y.clamp(0.0, 0.99);
        RecordArea {
            x,
            y,
            w: w.clamp(0.01, 1.0 - x),
            h: h.clamp(0.01, 1.0 - y),
        }
    }
}

/// Which sound goes into a recording: a copy of what one of the show's audio
/// outputs plays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordAudio {
    /// The show's audio output; None is the one cues use when they choose none.
    #[serde(default)]
    pub output: Option<AudioOutputId>,
    /// The first of the two channels of that device that are recorded, from 0.
    #[serde(default)]
    pub channel: u16,
}

fn default_record_kbps() -> u32 {
    16_000
}

fn is_default_record_kbps(k: &u32) -> bool {
    *k == default_record_kbps()
}

/// MediaMTX's usual port for its WebRTC web player.
pub fn default_player_port() -> u16 {
    8889
}

fn is_default_player_port(p: &u16) -> bool {
    *p == default_player_port()
}

/// How a picture is published to a streaming server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerProtocol {
    Rtsp,
    Rtmp,
    /// Needs an FFmpeg with libsrt (NewQ's bundled Mac one hasn't).
    Srt,
}

impl ServerProtocol {
    pub const ALL: [ServerProtocol; 3] = [Self::Rtsp, Self::Rtmp, Self::Srt];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rtsp => "RTSP",
            Self::Rtmp => "RTMP",
            Self::Srt => "SRT",
        }
    }

    /// The port MediaMTX listens on for this protocol by default.
    pub fn default_port(self) -> u16 {
        match self {
            Self::Rtsp => 8554,
            Self::Rtmp => 1935,
            Self::Srt => 8890,
        }
    }
}

impl StreamKind {
    /// A server stream with MediaMTX's defaults.
    pub fn server(protocol: ServerProtocol) -> StreamKind {
        StreamKind::Server {
            protocol,
            host: "127.0.0.1".into(),
            port: protocol.default_port(),
            path: "newq".into(),
            kbps: 6000,
            adapter: String::new(),
            player_port: default_player_port(),
            host_here: false,
            encoder: String::new(),
        }
    }
}

impl Default for StreamKind {
    fn default() -> Self {
        if cfg!(target_os = "linux") {
            StreamKind::VirtualCamera {
                device: String::new(),
            }
        } else {
            StreamKind::Udp {
                host: "127.0.0.1".into(),
                port: 5000,
            }
        }
    }
}

/// How far in from each edge of a display its picture fades to black, as
/// fractions of the display's width (left and right) and height (top and
/// bottom), so that where two projectors overlap their light adds up to one
/// even picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeBlend {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    /// The projector's gamma, which the fade allows for (2.2 is typical).
    #[serde(default = "default_blend_gamma")]
    pub gamma: f32,
    /// The black-level lift: how bright this projector's black is, as a
    /// share of its white (0 = off). Outside the faded edges the picture's
    /// floor is raised by that much light again, so it matches the overlap,
    /// where two projectors' black adds up (`blend::lift`). Written only when
    /// set.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub black: f32,
    /// A blend map (`blend::BlendMap`): the share of its light over the
    /// display, made by camera alignment where the overlap isn't a straight
    /// band; it multiplies with the edges' fades. None, and unwritten, as
    /// before; one this NewQ can't read reads as none.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::blend::map_serde"
    )]
    pub map: Option<Arc<crate::blend::BlendMap>>,
    /// A brightness and colour match (`blend::LightMatch`, camera
    /// alignment's): gains over the display and per channel, and maybe a
    /// 3 × 3, in light, never above 1. None, and unwritten, as before; one
    /// this NewQ can't read is kept as it was and not drawn.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::blend::light_serde"
    )]
    pub light: Option<Arc<crate::blend::LightMatch>>,
}

fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}

/// The most black-level lift a display takes (a fifth of its white: no
/// projector's black is near it).
pub const MOST_BLACK: f32 = 0.2;

fn default_blend_gamma() -> f32 {
    2.2
}

impl Default for EdgeBlend {
    fn default() -> Self {
        EdgeBlend {
            left: 0.0,
            right: 0.0,
            top: 0.0,
            bottom: 0.0,
            gamma: default_blend_gamma(),
            black: 0.0,
            map: None,
            light: None,
        }
    }
}

impl EdgeBlend {
    /// No fade at all: no faded edges, no blend map and no brightness and
    /// colour match.
    pub fn is_off(&self) -> bool {
        self.edges_off() && !self.has_map() && !self.has_light()
    }

    /// A brightness and colour match this NewQ draws, that changes something.
    pub fn has_light(&self) -> bool {
        self.light
            .as_ref()
            .is_some_and(|l| l.is_valid() && !l.is_identity())
    }

    /// A blend map this NewQ draws (one kept from a later NewQ isn't).
    pub fn has_map(&self) -> bool {
        self.map.as_ref().is_some_and(|m| m.is_valid())
    }

    /// What tells one blend from another, cheaply: the numbers' bits and the
    /// map's stamp (every map made has its own, never reused, unlike an
    /// address), for keys that are made every pass.
    pub fn key(&self) -> [u64; 5] {
        let bits = |a: f32, b: f32| ((a.to_bits() as u64) << 32) | b.to_bits() as u64;
        [
            bits(self.left, self.right),
            bits(self.top, self.bottom),
            bits(self.gamma, self.black),
            self.map.as_ref().map_or(0, |m| m.stamp()),
            self.light.as_ref().map_or(0, |m| m.stamp()),
        ]
    }

    /// No faded edges (a blend map may still fade it).
    pub fn edges_off(&self) -> bool {
        self.left <= 0.0 && self.right <= 0.0 && self.top <= 0.0 && self.bottom <= 0.0
    }

    /// Nothing to write: no fades and no black-level lift (a lift kept with
    /// no fades does nothing, but is not forgotten).
    pub fn is_unset(&self) -> bool {
        self.is_off() && self.black == 0.0 && self.map.is_none() && self.light.is_none()
    }

    /// Whether the black-level lift is drawn: a level, and faded edges for it
    /// to match (outside the fades is where it goes). Not with a blend map:
    /// its overlap isn't a band the lift could stay out of.
    pub fn lifts(&self) -> bool {
        let b = self.clamped();
        !b.edges_off() && b.black > 0.0 && !b.has_map()
    }

    /// The same with every width kept in range (0 to half the display) and
    /// the gamma sensible. A show file may hold anything.
    pub fn clamped(&self) -> EdgeBlend {
        let w = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 0.5)
            } else {
                0.0
            }
        };
        EdgeBlend {
            left: w(self.left),
            right: w(self.right),
            top: w(self.top),
            bottom: w(self.bottom),
            gamma: if self.gamma.is_finite() {
                self.gamma.clamp(1.0, 4.0)
            } else {
                default_blend_gamma()
            },
            black: if self.black.is_finite() {
                self.black.clamp(0.0, MOST_BLACK)
            } else {
                0.0
            },
            map: self.map.clone().filter(|m| m.is_valid()),
            light: self.light.clone().filter(|l| l.is_valid()),
        }
    }
}

/// A display's MPCDI file (`mpcdi.rs`): which file, which of its regions
/// (projectors) the display is, and whether it is used. Turned off, the
/// display's own corner pin, mesh and blend are used again, as they were
/// (they are never changed by it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MpcdiRef {
    #[serde(default)]
    pub path: PathBuf,
    /// The region's id in the file.
    #[serde(default)]
    pub region: String,
    /// Used (written only when off).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub on: bool,
    /// What a later NewQ wrote that this one doesn't know, kept.
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl MpcdiRef {
    pub fn new(path: PathBuf, region: String) -> MpcdiRef {
        MpcdiRef {
            path,
            region,
            on: true,
            extra: Default::default(),
        }
    }

    /// Whether it is to be used: on, with a file and a region.
    pub fn in_use(&self) -> bool {
        self.on && !self.path.as_os_str().is_empty() && !self.region.is_empty()
    }
}

/// Where the corners of an output's picture land on its screen, as fractions
/// of the screen (0,0 = top-left, 1,1 = bottom-right), in the order
/// top-left, top-right, bottom-right, bottom-left.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Corners(pub [[f32; 2]; 4]);

impl Default for Corners {
    fn default() -> Self {
        Corners([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]])
    }
}

impl Corners {
    pub const LABELS: [&'static str; 4] = ["Top left", "Top right", "Bottom right", "Bottom left"];

    /// An axis-aligned rectangle: left, top, width, height.
    pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Corners {
        Corners([[x, y], [x + w, y], [x + w, y + h], [x, y + h]])
    }

    /// Left, top, width and height if the corners form an axis-aligned rectangle.
    pub fn as_rect(&self) -> Option<[f32; 4]> {
        let [tl, tr, br, bl] = self.0;
        let rect = tl[1] == tr[1]
            && bl[1] == br[1]
            && tl[0] == bl[0]
            && tr[0] == br[0]
            && tr[0] > tl[0]
            && bl[1] > tl[1];
        rect.then(|| [tl[0], tl[1], tr[0] - tl[0], bl[1] - tl[1]])
    }

    /// The smallest rectangle containing the corners: left, top, width, height.
    pub fn bounds(&self) -> [f32; 4] {
        let min = |v: [f32; 4]| v.into_iter().fold(f32::MAX, f32::min);
        let max = |v: [f32; 4]| v.into_iter().fold(f32::MIN, f32::max);
        let (xs, ys) = (self.0.map(|c| c[0]), self.0.map(|c| c[1]));
        [min(xs), min(ys), max(xs) - min(xs), max(ys) - min(ys)]
    }

    /// Size in pixels of the shape on a `screen`-sized display. For shapes that
    /// aren't rectangles, opposite edge lengths are averaged.
    pub fn size_on(&self, screen: (u32, u32)) -> (u32, u32) {
        let (sw, sh) = (screen.0 as f32, screen.1 as f32);
        let len = |a: [f32; 2], b: [f32; 2]| ((b[0] - a[0]) * sw).hypot((b[1] - a[1]) * sh);
        let [tl, tr, br, bl] = self.0;
        let w = (len(tl, tr) + len(bl, br)) / 2.0;
        let h = (len(tl, bl) + len(tr, br)) / 2.0;
        (w.round().max(1.0) as u32, h.round().max(1.0) as u32)
    }

    pub fn is_identity(&self) -> bool {
        *self == Corners::default()
    }

    /// The four corners form a convex quadrilateral in order (no twists or
    /// dents), which a projector keystone needs.
    pub fn is_convex(&self) -> bool {
        let p = self.0;
        let mut sign = 0.0f32;
        for i in 0..4 {
            let (a, b, c) = (p[i], p[(i + 1) % 4], p[(i + 2) % 4]);
            let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
            if cross.abs() < 1e-6 {
                return false;
            }
            if sign == 0.0 {
                sign = cross.signum();
            } else if cross.signum() != sign {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ContinueMode {
    #[default]
    DoNotContinue,
    /// Fire the next cue as soon as this one starts.
    AutoContinue,
    /// Fire the next cue when this one finishes.
    AutoFollow,
    /// One a newer NewQ wrote, kept as it was written (`show::compat`). It
    /// doesn't continue here: this NewQ never fires a cue on a rule it doesn't
    /// know.
    #[serde(untagged)]
    Other(Kept),
}

impl ContinueMode {
    pub const ALL: [ContinueMode; 3] = [
        ContinueMode::DoNotContinue,
        ContinueMode::AutoContinue,
        ContinueMode::AutoFollow,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ContinueMode::DoNotContinue => "Do not continue",
            ContinueMode::AutoContinue => "Auto-continue",
            ContinueMode::AutoFollow => "Auto-follow",
            ContinueMode::Other(_) => "A newer NewQ's (doesn't continue here)",
        }
    }
    /// Whether the next cue is fired by this one (`Other` never is here).
    pub fn continues(self) -> bool {
        matches!(self, ContinueMode::AutoContinue | ContinueMode::AutoFollow)
    }
}

/// Whether an interlaced picture (a broadcast 1080i or 576i: two half-pictures
/// a frame, a field apart in time) is made whole before it is shown. FFmpeg's
/// `bwdif` (or `yadif` where it is missing) does it for a file or a camera;
/// NewQ's own line doubling for an NDI source (`ndi.rs`). One picture comes
/// out for each frame, at the frame rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Deinterlace {
    Off,
    /// When the source says it is interlaced: a file whose stream has a field
    /// order, a Blackmagic card asked for an interlaced mode. A progressive
    /// source is decoded exactly as before. For an NDI source it is Off: its
    /// frames' own flag can't be trusted (`ndi::ndi_deinterlaces`).
    #[default]
    Auto,
    /// Always (a source that is interlaced and doesn't say so).
    On,
    /// One a newer NewQ wrote, kept as it was written (`show::compat`). It
    /// acts as `Auto` here.
    #[serde(untagged)]
    Other(Kept),
}

/// How finely a display's picture is composited (`OutputConfig::precision`,
/// `deep.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Precision {
    /// 8 bits a channel: every pixel as NewQ has always drawn it.
    #[default]
    Eight,
    /// 16 bits a channel (half floats), dithered to 8 bits for the monitor;
    /// sources of more than 8 bits are decoded at 10.
    Sixteen,
    /// `Sixteen`, sent to the monitor at 10 bits where the window's surface
    /// offers a 10-bit format (else dithered to 8, as `Sixteen`). For a
    /// monitor known to take 10 bits: a surface offers 10 bits whatever the
    /// link carries (Direct3D 12 always, Metal whenever the card has the
    /// format), and an 8-bit link left to the system may not be dithered.
    SixteenTo10,
    /// One a newer NewQ wrote, kept as it was written (`show::compat`). It
    /// is drawn at 8 bits here.
    #[serde(untagged)]
    Other(Kept),
}

impl Precision {
    pub const ALL: [Precision; 3] = [Precision::Eight, Precision::Sixteen, Precision::SixteenTo10];
    pub fn label(self) -> &'static str {
        match self {
            Precision::Eight => "8-bit",
            Precision::Sixteen => "16-bit",
            Precision::SixteenTo10 => "16-bit, to a 10-bit monitor",
            Precision::Other(_) => "A newer NewQ's (8-bit here)",
        }
    }
    /// Whether it is composited at 16 bits here (one this NewQ doesn't
    /// know is drawn as always).
    pub fn is_deep(self) -> bool {
        matches!(self, Precision::Sixteen | Precision::SixteenTo10)
    }
    /// Whether it is sent to the monitor at 10 bits where the surface
    /// offers them.
    pub fn sends_ten_bits(self) -> bool {
        self == Precision::SixteenTo10
    }
    pub fn is_default(&self) -> bool {
        *self == Precision::Eight
    }
}

/// A display's dynamic range (`OutputConfig::range`, `deep.rs`): what its
/// window sends the monitor at 16 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DynamicRange {
    /// Standard dynamic range: the picture as NewQ has always sent it.
    #[default]
    Sdr,
    /// HDR, BT.2100 PQ (SMPTE ST 2084, "HDR10"): absolute, the SDR white at
    /// `OutputConfig::sdr_white` nits.
    HdrPq,
    /// HDR, BT.2100 HLG: relative to the monitor's peak, the SDR white at
    /// 75% of the signal at BT.2408's 203 nits.
    HdrHlg,
    /// One a newer NewQ wrote, kept as it was written (`show::compat`). It
    /// is sent as SDR here.
    #[serde(untagged)]
    Other(Kept),
}

impl DynamicRange {
    pub const ALL: [DynamicRange; 3] =
        [DynamicRange::Sdr, DynamicRange::HdrPq, DynamicRange::HdrHlg];
    pub fn label(self) -> &'static str {
        match self {
            DynamicRange::Sdr => "SDR",
            DynamicRange::HdrPq => "HDR (PQ)",
            DynamicRange::HdrHlg => "HDR (HLG)",
            DynamicRange::Other(_) => "A newer NewQ's (SDR here)",
        }
    }
    /// Whether it asks for HDR here (one this NewQ doesn't know is SDR).
    pub fn is_hdr(self) -> bool {
        matches!(self, DynamicRange::HdrPq | DynamicRange::HdrHlg)
    }
    pub fn is_default(&self) -> bool {
        *self == DynamicRange::Sdr
    }
}

/// The SDR white an HDR display places the picture's white at, in nits:
/// ITU-R BT.2408's reference ("graphics white").
pub const SDR_WHITE: f32 = 203.0;
/// The SDR white's range, in nits.
pub const SDR_WHITE_RANGE: (f32, f32) = (80.0, 1000.0);

fn sdr_white_default() -> f32 {
    SDR_WHITE
}

fn is_sdr_white_default(v: &f32) -> bool {
    *v == SDR_WHITE
}

/// `OutputConfig::sdr_white` as read: any number kept within
/// `SDR_WHITE_RANGE` (one too big for an `f32`, as `1e39`, would read as an
/// infinity and be written back as `null`), anything else `SDR_WHITE`; no
/// value stops a show loading.
fn sdr_white_lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v.as_f64() {
        Some(n) if n.is_nan() => SDR_WHITE,
        Some(n) if n > f64::from(f32::MAX) => SDR_WHITE_RANGE.1,
        Some(n) if n < -f64::from(f32::MAX) => SDR_WHITE_RANGE.0,
        Some(n) => sdr_white_nits(n as f32),
        None => SDR_WHITE,
    })
}

/// A white level from a file, in nits, within `SDR_WHITE_RANGE` (pure; no
/// `clamp`: a value that is no number is `SDR_WHITE`, an infinity the end
/// it is beyond).
pub fn sdr_white_nits(v: f32) -> f32 {
    let (lo, hi) = SDR_WHITE_RANGE;
    if v.is_nan() {
        SDR_WHITE
    } else if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

impl Deinterlace {
    pub const ALL: [Deinterlace; 3] = [Deinterlace::Off, Deinterlace::Auto, Deinterlace::On];
    pub fn label(self) -> &'static str {
        match self {
            Deinterlace::Off => "Off",
            Deinterlace::Auto => "Automatic",
            Deinterlace::On => "On",
            Deinterlace::Other(_) => "A newer NewQ's (automatic here)",
        }
    }
    /// What it does here: itself, or `Auto` for one this NewQ doesn't know.
    pub fn here(self) -> Deinterlace {
        match self {
            Deinterlace::Other(_) => Deinterlace::Auto,
            known => known,
        }
    }
    /// Whether to deinterlace a source that says it is interlaced
    /// (`interlaced`) or doesn't.
    pub fn wanted(self, interlaced: bool) -> bool {
        match self.here() {
            Deinterlace::On => true,
            Deinterlace::Auto => interlaced,
            _ => false,
        }
    }
    pub fn is_auto(&self) -> bool {
        *self == Deinterlace::Auto
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Fit {
    #[default]
    Contain,
    Cover,
    Stretch,
    /// One a newer NewQ wrote, kept as it was written (`show::compat`). It is
    /// fitted as `Contain` here, which shows all of the picture.
    #[serde(untagged)]
    Other(Kept),
}

impl Fit {
    pub const ALL: [Fit; 3] = [Fit::Contain, Fit::Cover, Fit::Stretch];
    pub fn label(self) -> &'static str {
        match self {
            Fit::Contain => "Fit (letterbox)",
            Fit::Cover => "Fill (crop)",
            Fit::Stretch => "Stretch",
            Fit::Other(_) => "A newer NewQ's (fitted here)",
        }
    }
    /// How it is fitted here: itself, or `Contain` for one this NewQ doesn't know.
    pub fn here(self) -> Fit {
        match self {
            Fit::Other(_) => Fit::Contain,
            known => known,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[allow(clippy::enum_variant_names)]
pub enum Curve {
    Linear,
    #[default]
    SCurve,
    /// Equal power: a sound fading in rises as a sine and one fading out
    /// falls as a cosine, in gain, so a crossfade keeps the loudness (each
    /// side is at -3 dB half way). A picture or a position follows the same
    /// shape.
    EqualPower,
    /// Slow at first, fast at the end.
    Exponential,
    /// Fast at first, slow at the end.
    Logarithmic,
    /// One a newer NewQ wrote, kept as it was written (`show::compat`). It is
    /// an S-curve here.
    #[serde(untagged)]
    Other(Kept),
}

/// How steep `Curve::Exponential` and `Curve::Logarithmic` are.
const CURVE_STEEP: f64 = 4.0;

impl Curve {
    /// The curves a keyframe or a screen's move takes.
    pub const ALL: [Curve; 2] = [Curve::Linear, Curve::SCurve];
    /// The curves a fade takes (a fade cue's, a cue's own fade in and out).
    pub const FADES: [Curve; 5] = [
        Curve::SCurve,
        Curve::Linear,
        Curve::EqualPower,
        Curve::Exponential,
        Curve::Logarithmic,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Curve::Linear => "Linear",
            Curve::SCurve => "S-curve",
            Curve::EqualPower => "Equal power",
            Curve::Exponential => "Exponential",
            Curve::Logarithmic => "Logarithmic",
            Curve::Other(_) => "A newer NewQ's (S-curve here)",
        }
    }
    /// How far along (0 to 1) a change that rises is at `t` (0 to 1) of
    /// its time (in what changes; a sound's level: see `value`).
    pub fn apply(self, t: f64) -> f64 {
        self.shape(t, true)
    }
    /// `apply`, for a change that rises (`rising`) or falls. A fall is the
    /// rise played backwards (`1 - rise(1 - t)`), so each curve is the same
    /// shape both ways; Linear and the S-curve are their own reverse and are
    /// worked out as they always were.
    pub fn shape(self, t: f64, rising: bool) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Curve::Linear => t,
            Curve::SCurve | Curve::Other(_) => t * t * (3.0 - 2.0 * t),
            _ if rising => self.rise(t),
            _ => 1.0 - self.rise(1.0 - t),
        }
    }
    /// The rise of the curves that aren't their own reverse (not a sound's level).
    fn rise(self, t: f64) -> f64 {
        match self {
            Curve::EqualPower => (t * std::f64::consts::FRAC_PI_2).sin(),
            Curve::Exponential => (CURVE_STEEP * t).exp_m1() / CURVE_STEEP.exp_m1(),
            Curve::Logarithmic => (t * CURVE_STEEP.exp_m1()).ln_1p() / CURVE_STEEP,
            Curve::Linear => t,
            Curve::SCurve | Curve::Other(_) => t * t * (3.0 - 2.0 * t),
        }
    }
    /// The rise of a sound's gain (0 to 1 of the way from silence) for the
    /// curves that move a sound's level in gain: equal power a sine (-3 dB
    /// half way), exponential the fourth power of the time (-24 dB half way:
    /// slow at first), logarithmic straight in gain (-6 dB half way: fast at
    /// first, as heard).
    fn gain_rise(self, t: f64) -> f64 {
        match self {
            Curve::EqualPower => (t * std::f64::consts::FRAC_PI_2).sin(),
            Curve::Exponential => t.powi(4),
            Curve::Logarithmic => t,
            other => other.rise(t),
        }
    }
    /// Whether a sound's level follows it in gain rather than in dB.
    pub fn in_gain(self) -> bool {
        matches!(
            self,
            Curve::EqualPower | Curve::Exponential | Curve::Logarithmic
        )
    }
    /// Where a change from `from` to `to` is at `t` (0 to 1) of its time:
    /// the one sum a ramp as it plays (`engine::Param`) and a timeline's
    /// chase (`timeline::chase`) both use. `level`: a sound's level in dB,
    /// which the curves `in_gain` move in gain.
    pub fn value(self, from: f32, to: f32, t: f64, level: bool) -> f32 {
        if level && self.in_gain() {
            let (a, b) = (db_to_gain(from), db_to_gain(to));
            let t = t.clamp(0.0, 1.0);
            let k = if b >= a {
                self.gain_rise(t)
            } else {
                1.0 - self.gain_rise(1.0 - t)
            } as f32;
            return gain_to_db(a + (b - a) * k);
        }
        let k = self.shape(t, to >= from) as f32;
        from + (to - from) * k
    }
}

/// A gain as dB, silence (or less) at `MIN_DB`.
pub fn gain_to_db(g: f32) -> f32 {
    if g.is_finite() && g > 0.0 {
        (20.0 * g.log10()).max(MIN_DB)
    } else {
        MIN_DB
    }
}

/// How a visual cue enters, relative to what is already on its output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Transition {
    /// Fade in on top of whatever is showing, leaving it running.
    #[default]
    FadeIn,
    /// Replace what is showing instantly.
    Cut,
    /// Fade in while everything else on the output fades out and stops.
    Crossfade,
    /// Fade what is showing to black, then fade up the new content.
    DipToBlack,
    /// Fade what is showing to white, then fade up the new content.
    DipToWhite,
    /// Wipe the new content on with a straight edge (`MediaCue::wipe`: its
    /// way and soft edge); what it covers stops when it ends (`show::wipes`).
    Wipe,
    /// Wipe the new content on with a circle, opening or closing.
    Iris,
    /// Wipe the new content on with a hand sweeping round the middle.
    ClockWipe,
    /// One a newer NewQ wrote, kept as it was written (`show::compat`). It
    /// enters as `FadeIn` here, over its fade-in time: it takes nothing away
    /// from what is showing, which a transition this NewQ doesn't know could
    /// mean to keep.
    #[serde(untagged)]
    Other(Kept),
}

impl Transition {
    pub const ALL: [Transition; 8] = [
        Transition::Crossfade,
        Transition::DipToBlack,
        Transition::DipToWhite,
        Transition::Wipe,
        Transition::Iris,
        Transition::ClockWipe,
        Transition::Cut,
        Transition::FadeIn,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Transition::FadeIn => "Fade in over",
            Transition::Cut => "Cut",
            Transition::Crossfade => "Crossfade",
            Transition::DipToBlack => "Dip to black",
            Transition::DipToWhite => "Dip to white",
            Transition::Wipe => "Wipe",
            Transition::Iris => "Iris",
            Transition::ClockWipe => "Clock wipe",
            Transition::Other(_) => "A newer NewQ's (fades in here)",
        }
    }
    pub fn short_label(self) -> &'static str {
        match self {
            Transition::FadeIn => "Fade in",
            Transition::Cut => "Cut",
            Transition::Crossfade => "X-fade",
            Transition::DipToBlack => "Dip black",
            Transition::DipToWhite => "Dip white",
            Transition::Wipe => "Wipe",
            Transition::Iris => "Iris",
            Transition::ClockWipe => "Clock",
            Transition::Other(_) => "Newer",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Transition::FadeIn => {
                "Fades in on top of whatever is already showing and leaves it running."
            }
            Transition::Cut => {
                "Replaces what is on this output instantly (on its own layer, if the show's \
                 layers are kept apart)."
            }
            Transition::Crossfade => {
                "Fades in while what else is on this output (on its own layer, if the show's \
                 layers are kept apart) fades out and stops."
            }
            Transition::DipToBlack => {
                "Fades the output to black (first half), then fades this cue up (second half)."
            }
            Transition::DipToWhite => {
                "Fades the output to white (first half), then fades this cue up (second half)."
            }
            Transition::Wipe => {
                "Wipes this cue on across the display with a straight edge; what it covers \
                 (on its own layer, if the show's layers are kept apart) stops when it ends."
            }
            Transition::Iris => {
                "Wipes this cue on with a circle opening from the middle or closing to it; what \
                 it covers stops when it ends."
            }
            Transition::ClockWipe => {
                "Wipes this cue on with a hand sweeping round the middle from twelve o'clock; \
                 what it covers stops when it ends."
            }
            Transition::Other(_) => {
                "A transition a newer NewQ wrote, which this one doesn't know: here it fades in \
                 on top of what is showing, and it is saved as it was."
            }
        }
    }
    /// The colour a dip passes through.
    pub fn dip_color(self) -> Option<[u8; 4]> {
        match self {
            Transition::DipToBlack => Some([0, 0, 0, 255]),
            Transition::DipToWhite => Some([255, 255, 255, 255]),
            _ => None,
        }
    }
    pub fn uses_time(self) -> bool {
        self != Transition::Cut
    }
}

/// The word Find takes for a flagged cue (`Cue::flagged`), as it takes a
/// colour label's name.
pub const FLAGGED_WORD: &str = "flagged";

/// Fade used when fading out a cue by hand whose own fade-out time is zero.
pub const DEFAULT_FADE_OUT: f64 = 2.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Cue {
    pub id: CueId,
    pub number: String,
    pub name: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub pre_wait: f64,
    #[serde(default)]
    pub continue_mode: ContinueMode,
    /// A disarmed cue is skipped as if it weren't in the list: GO passes
    /// over it, continues don't fire it, and a group doesn't start it.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub armed: bool,
    /// The group this cue belongs to. A group's children follow it
    /// directly in `Show::cues`, and groups don't nest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<CueId>,
    /// A key that fires this cue (an egui key name such as "F1" or "Q"); see
    /// `Show::set_hotkey`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
    /// A MIDI note that fires this cue; see `Show::set_midi_note`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_note: Option<u8>,
    /// Show this cue as a button on the cart.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cart: bool,
    /// Fire this cue when incoming MIDI Time Code reaches this position. (One
    /// written in a way this NewQ can't read is none, `compat::lenient`.)
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "compat::lenient"
    )]
    pub timecode: Option<Timecode>,
    /// Fire this cue when the time of day reaches this time. (As `timecode`.)
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "compat::lenient"
    )]
    pub clock: Option<TimeOfDay>,
    /// A colour label, to find it by in the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<CueColor>,
    /// Flagged to come back to (a rehearsal's note to self): shown in the
    /// list, found by Find ("flagged"), stepped to with Ctrl+G. Unwritten
    /// when not flagged, so an older NewQ's file and this one's agree.
    #[serde(default, skip_serializing_if = "is_false")]
    pub flagged: bool,
    /// The cue list it is in: 0 is the main list, others are `Show::lists`.
    /// A group's children are in its list.
    #[serde(default, skip_serializing_if = "is_main_list")]
    pub list: u32,
    pub kind: CueKind,
    /// The variant set it follows and what it plays for some of its choices
    /// (`show::variants`). None, and unwritten, for a cue that follows none.
    /// One this NewQ can't read makes the cue `CueKind::Unknown` (see
    /// `Cue`'s `Deserialize`): kept as written, never played.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variants: Option<CueVariants>,
    /// The cue's fields that a newer NewQ wrote and this one doesn't know,
    /// kept as they were and written back (`show::compat`). Empty for a cue
    /// this NewQ wrote, and then nothing is written.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Serialize for Cue {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Cue::serialize(self, s)
    }
}

/// A cue as written, except that one whose `variants` a later NewQ wrote in
/// a way this one can't read (`show::variants`) is `CueKind::Unknown`: its
/// kind and its variants kept as written (the variants in `extra`), written
/// back so, and never played, as a cue whose kind can't be read is. (Not read
/// as following no set: it would play a file the show didn't mean.)
impl<'de> Deserialize<'de> for Cue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Cue, D::Error> {
        use serde::de::Error;
        let mut v = serde_json::Value::deserialize(d)?;
        let unread = match v.as_object_mut() {
            Some(obj)
                if obj
                    .get("variants")
                    .is_some_and(|raw| Option::<CueVariants>::deserialize(raw).is_err()) =>
            {
                let raw = obj.remove("variants").unwrap_or_default();
                let kind = obj.get("kind").cloned().unwrap_or_default();
                log::warn!(
                    "show: a cue's variants {raw} aren't known to this NewQ; the cue is kept \
                     and not played"
                );
                Some((raw, kind))
            }
            _ => None,
        };
        let mut cue = Cue::deserialize(v).map_err(D::Error::custom)?;
        if let Some((raw, kind)) = unread {
            cue.kind = CueKind::Unknown(kind);
            cue.extra.insert("variants".into(), raw);
        }
        Ok(cue)
    }
}

fn is_main_list(l: &u32) -> bool {
    *l == 0
}

/// A cue list besides the main one. Each has its own playhead, and its cues
/// are kept together in `Show::cues`, the lists in the order they are
/// listed, the main list first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CueList {
    pub id: u32,
    pub name: String,
    /// Set for a timeline list: its top-level cues are clips on one clock,
    /// each starting at its pre-wait (see `timeline`). `{}` at least.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<TimelineSettings>,
}

/// The colours a cue can be labelled with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CueColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
    /// One a newer NewQ wrote, kept as it was written (`show::compat`), shown
    /// grey here.
    #[serde(untagged)]
    Other(Kept),
}

impl CueColor {
    pub const ALL: [CueColor; 7] = [
        CueColor::Red,
        CueColor::Orange,
        CueColor::Yellow,
        CueColor::Green,
        CueColor::Blue,
        CueColor::Purple,
        CueColor::Pink,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CueColor::Red => "Red",
            CueColor::Orange => "Orange",
            CueColor::Yellow => "Yellow",
            CueColor::Green => "Green",
            CueColor::Blue => "Blue",
            CueColor::Purple => "Purple",
            CueColor::Pink => "Pink",
            CueColor::Other(_) => "A newer NewQ's colour",
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            CueColor::Red => [226, 72, 72],
            CueColor::Orange => [232, 140, 52],
            CueColor::Yellow => [222, 196, 60],
            CueColor::Green => [84, 184, 96],
            CueColor::Blue => [76, 140, 232],
            CueColor::Purple => [158, 104, 216],
            CueColor::Pink => [226, 112, 176],
            CueColor::Other(_) => [150, 150, 150],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum CueKind {
    Video(MediaCue),
    Image(MediaCue),
    Audio(MediaCue),
    Fade(FadeCue),
    Stop(StopCue),
    Wait(WaitCue),
    Group(GroupCue),
    Text(TextCue),
    Shape(ShapeCue),
    Camera(CameraCue),
    Send(SendCue),
    LiveAudio(LiveAudioCue),
    Control(ControlCue),
    Timecode(TimecodeCue),
    /// Moves a 3D stage screen (`show::screen`, mapping plan 4.2).
    Screen(ScreenCue),
    /// A picture drawn by a WGSL shader (`show::shader`).
    Shader(ShaderCue),
    /// A cue this NewQ can't read: of a kind a newer NewQ made, or of a kind
    /// it knows with settings it doesn't (`show::compat`). The kind is kept as
    /// it was written (`{"Kind": {...}}`) and written back so; the cue keeps its
    /// number, name and place, and never plays here (`Engine::fire`,
    /// `Engine::start_with`). Last, so that every kind this NewQ knows is
    /// tried first.
    #[serde(untagged)]
    Unknown(serde_json::Value),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CueType {
    Video,
    Image,
    Audio,
    Fade,
    Stop,
    Wait,
    Group,
    Text,
    Shape,
    Camera,
    Send,
    LiveAudio,
    Control,
    /// Ways to make a text cue that shows the time (a cue's own type is
    /// still `Text`).
    Clock,
    Timer,
    /// Makes MIDI Time Code on a MIDI output while it runs.
    Timecode,
    /// Moves a 3D stage screen.
    Screen,
    /// Draws a picture with a WGSL shader.
    Shader,
    /// A cue this NewQ can't read (`CueKind::Unknown`). Never made here.
    Unknown,
}

impl CueType {
    pub fn label(self) -> &'static str {
        match self {
            CueType::Video => "Video",
            CueType::Image => "Image",
            CueType::Audio => "Audio",
            CueType::Fade => "Fade",
            CueType::Stop => "Stop",
            CueType::Wait => "Wait",
            CueType::Group => "Group",
            CueType::Text => "Text",
            CueType::Shape => "Shape",
            CueType::Camera => "Camera",
            CueType::Send => "Send",
            CueType::LiveAudio => "Live audio",
            CueType::Control => "Control",
            CueType::Clock => "Clock",
            CueType::Timer => "Timer",
            CueType::Timecode => "Timecode",
            CueType::Screen => "Move a screen",
            CueType::Shader => "Shader",
            CueType::Unknown => "Unknown",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            CueType::Video => "🎬",
            CueType::Image => "🖼",
            CueType::Audio => "🔊",
            CueType::Fade => "📉",
            CueType::Stop => "⏹",
            CueType::Wait => "⏱",
            CueType::Group => "📁",
            CueType::Text => "📝",
            CueType::Shape => "🔷",
            CueType::Camera => "📷",
            CueType::Send => "📡",
            CueType::LiveAudio => "🎤",
            CueType::Control => "⚙",
            CueType::Clock => "🕒",
            CueType::Timer => "⏳",
            CueType::Timecode => "🎞",
            CueType::Screen => "🔀",
            CueType::Shader => "🌈",
            CueType::Unknown => "❓",
        }
    }
}

impl CueKind {
    pub fn cue_type(&self) -> CueType {
        match self {
            CueKind::Video(_) => CueType::Video,
            CueKind::Image(_) => CueType::Image,
            CueKind::Audio(_) => CueType::Audio,
            CueKind::Fade(_) => CueType::Fade,
            CueKind::Stop(_) => CueType::Stop,
            CueKind::Wait(_) => CueType::Wait,
            CueKind::Group(_) => CueType::Group,
            CueKind::Text(_) => CueType::Text,
            CueKind::Shape(_) => CueType::Shape,
            CueKind::Camera(_) => CueType::Camera,
            CueKind::Send(_) => CueType::Send,
            CueKind::LiveAudio(_) => CueType::LiveAudio,
            CueKind::Control(_) => CueType::Control,
            CueKind::Timecode(_) => CueType::Timecode,
            CueKind::Screen(_) => CueType::Screen,
            CueKind::Shader(_) => CueType::Shader,
            CueKind::Unknown(_) => CueType::Unknown,
        }
    }
    /// Whether this NewQ can read the cue, and so play it (`CueKind::Unknown`).
    pub fn is_known(&self) -> bool {
        !matches!(self, CueKind::Unknown(_))
    }
    /// For a cue this NewQ can't read, what to say of it in the cue list.
    /// Whether this NewQ plays it: a kind it knows, and not a group in a
    /// mode a later NewQ made (`GroupMode::Other`). What the "can't play here"
    /// counts and QLab's `isBroken` read.
    pub fn plays_here(&self) -> bool {
        self.is_known()
            && !matches!(self, CueKind::Group(g) if matches!(g.mode, GroupMode::Other(_)))
    }

    pub fn unknown_note(&self) -> Option<String> {
        let CueKind::Unknown(raw) = self else {
            return None;
        };
        let name = compat::kind_name(raw);
        Some(if compat::KNOWN_KINDS.contains(&name.as_str()) {
            format!("Settings from a newer NewQ: can't play here (a {name} cue)")
        } else {
            format!("Made in a newer NewQ: can't play here (a {name} cue)")
        })
    }
    /// The playback settings of a cue that plays something: transitions,
    /// fades, output, layer and so on. A text cue has them too.
    pub fn media(&self) -> Option<&MediaCue> {
        match self {
            CueKind::Video(m) | CueKind::Image(m) | CueKind::Audio(m) => Some(m),
            CueKind::Text(t) => Some(&t.media),
            CueKind::Shape(s) => Some(&s.media),
            CueKind::Shader(s) => Some(&s.media),
            CueKind::Camera(c) => Some(&c.media),
            CueKind::LiveAudio(c) => Some(&c.media),
            _ => None,
        }
    }
    /// The cue a fade, stop or control cue aims at.
    pub fn target_mut(&mut self) -> Option<&mut Option<CueId>> {
        match self {
            CueKind::Fade(f) => Some(&mut f.target),
            CueKind::Stop(s) => Some(&mut s.target),
            CueKind::Control(c) => Some(&mut c.target),
            _ => None,
        }
    }
    pub fn media_mut(&mut self) -> Option<&mut MediaCue> {
        match self {
            CueKind::Video(m) | CueKind::Image(m) | CueKind::Audio(m) => Some(m),
            CueKind::Text(t) => Some(&mut t.media),
            CueKind::Shape(s) => Some(&mut s.media),
            CueKind::Shader(s) => Some(&mut s.media),
            CueKind::Camera(c) => Some(&mut c.media),
            CueKind::LiveAudio(c) => Some(&mut c.media),
            _ => None,
        }
    }
    /// True for the cues whose decoders can be started ahead of GO.
    pub fn preloads(&self) -> bool {
        matches!(
            self,
            CueKind::Video(_) | CueKind::Image(_) | CueKind::Audio(_) | CueKind::Camera(_)
        )
    }
    /// Like `media`, but only for cues that read a media file.
    pub fn file_media(&self) -> Option<&MediaCue> {
        match self {
            CueKind::Video(m) | CueKind::Image(m) | CueKind::Audio(m) => Some(m),
            _ => None,
        }
    }
    /// The settings of a cue that names a file the show needs: a media
    /// file's (`file_media`), a shader's, or a text cue's font file. These
    /// travel to the other computers of a show network and are found
    /// missing, relinked and copied together by the Media manager; only
    /// `file_media`'s are decoded by FFmpeg.
    pub fn linked_media(&self) -> Option<&MediaCue> {
        match self {
            CueKind::Shader(s) => Some(&s.media),
            CueKind::Text(t) if !t.media.file.as_os_str().is_empty() => Some(&t.media),
            other => other.file_media(),
        }
    }
}

/// Where a visual cue sits on its output, beyond its fit mode: moved, scaled,
/// rotated and cropped. The default leaves the cue exactly as fitted.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LayerTransform {
    /// Offset of the cue's centre, as a fraction of the output's width/height
    /// (right and down are positive).
    pub x: f32,
    pub y: f32,
    /// 1.0 = as fitted; negative values mirror.
    pub scale_x: f32,
    pub scale_y: f32,
    /// Degrees, clockwise.
    pub rotation: f32,
    /// Fractions of the picture cut from the left, top, right and bottom.
    pub crop: [f32; 4],
}

impl Default for LayerTransform {
    fn default() -> Self {
        LayerTransform {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            crop: [0.0; 4],
        }
    }
}

impl LayerTransform {
    pub fn is_identity(&self) -> bool {
        *self == LayerTransform::default()
    }
}

/// Position, scale, rotation and opacity that change over a cue's time: each
/// with keyframes takes the place of the steady value in `MediaCue::transform`
/// (or `opacity`) while the cue plays.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Motion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<Animated>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<Animated>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_x: Option<Animated>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_y: Option<Animated>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<Animated>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<Animated>,
}

/// The tracks of a `Motion`, for editing and for walking over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionTrack {
    X,
    Y,
    ScaleX,
    ScaleY,
    Rotation,
    Opacity,
}

impl MotionTrack {
    pub const ALL: [MotionTrack; 6] = [
        MotionTrack::X,
        MotionTrack::Y,
        MotionTrack::ScaleX,
        MotionTrack::ScaleY,
        MotionTrack::Rotation,
        MotionTrack::Opacity,
    ];

    pub fn spec(self) -> ParamSpec {
        match self {
            MotionTrack::X => spec("Across", -2.0, 2.0, 0.0, "", 3),
            MotionTrack::Y => spec("Down", -2.0, 2.0, 0.0, "", 3),
            MotionTrack::ScaleX => spec("Width scale", -5.0, 5.0, 1.0, "×", 2),
            MotionTrack::ScaleY => spec("Height scale", -5.0, 5.0, 1.0, "×", 2),
            MotionTrack::Rotation => spec("Rotation", -720.0, 720.0, 0.0, "°", 1),
            MotionTrack::Opacity => spec("Opacity", 0.0, 1.0, 1.0, "", 3),
        }
    }
}

impl Motion {
    pub fn is_empty(&self) -> bool {
        MotionTrack::ALL.iter().all(|t| self.track(*t).is_none())
    }

    pub fn track(&self, t: MotionTrack) -> &Option<Animated> {
        match t {
            MotionTrack::X => &self.x,
            MotionTrack::Y => &self.y,
            MotionTrack::ScaleX => &self.scale_x,
            MotionTrack::ScaleY => &self.scale_y,
            MotionTrack::Rotation => &self.rotation,
            MotionTrack::Opacity => &self.opacity,
        }
    }

    pub fn track_mut(&mut self, t: MotionTrack) -> &mut Option<Animated> {
        match t {
            MotionTrack::X => &mut self.x,
            MotionTrack::Y => &mut self.y,
            MotionTrack::ScaleX => &mut self.scale_x,
            MotionTrack::ScaleY => &mut self.scale_y,
            MotionTrack::Rotation => &mut self.rotation,
            MotionTrack::Opacity => &mut self.opacity,
        }
    }

    /// Put a loaded `Motion` right: keyframes in order and finite, a track
    /// with none dropped (it would only be the steady value).
    pub fn sanitize(&mut self) {
        for t in MotionTrack::ALL {
            let default = t.spec().default;
            let slot = self.track_mut(t);
            if let Some(a) = slot {
                a.sanitize(default);
                if !a.is_animated() {
                    *slot = None;
                }
            }
        }
    }

    /// `base` with the animated tracks' values `t` seconds into the cue.
    pub fn transform_at(&self, base: &LayerTransform, t: f64) -> LayerTransform {
        let mut out = *base;
        let at = |a: &Option<Animated>, v: &mut f32| {
            if let Some(a) = a {
                *v = a.at(t);
            }
        };
        at(&self.x, &mut out.x);
        at(&self.y, &mut out.y);
        at(&self.scale_x, &mut out.scale_x);
        at(&self.scale_y, &mut out.scale_y);
        at(&self.rotation, &mut out.rotation);
        out
    }

    pub fn opacity_at(&self, base: f32, t: f64) -> f32 {
        self.opacity.as_ref().map_or(base, |a| a.at(t))
    }
}

/// A colour to make clear (a green or blue screen).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChromaKey {
    /// The colour of the screen.
    pub color: [u8; 3],
    /// How far from that colour (on the chroma plane, 0 to about 0.7) is
    /// made fully clear.
    pub tolerance: f32,
    /// A soft edge beyond the tolerance, where it fades back in.
    pub softness: f32,
    /// How much of the key colour's spill is pulled out of what is kept (0 to 1).
    pub spill: f32,
}

impl Default for ChromaKey {
    fn default() -> Self {
        ChromaKey {
            color: [0, 255, 0],
            tolerance: 0.2,
            softness: 0.1,
            spill: 0.5,
        }
    }
}

/// Colour correction for a visual cue, and an optional chroma key. The
/// default leaves the picture as it is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorAdjust {
    /// −1 to 1, added to each colour (0 = none).
    pub brightness: f32,
    /// 0 to 2 about mid grey (1 = none).
    pub contrast: f32,
    /// 0 (grey) to 2 (vivid); 1 = none.
    pub saturation: f32,
    /// Degrees around the colour wheel (0 = none).
    pub hue: f32,
    pub key: Option<ChromaKey>,
}

impl Default for ColorAdjust {
    fn default() -> Self {
        ColorAdjust {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            hue: 0.0,
            key: None,
        }
    }
}

impl ColorAdjust {
    pub fn is_default(&self) -> bool {
        *self == ColorAdjust::default()
    }
}

/// One keyframe of an animated parameter: its value `v` at `t` seconds into
/// the cue, easing to the next keyframe by `curve`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    pub t: f64,
    pub v: f32,
    #[serde(default = "linear", skip_serializing_if = "is_linear")]
    pub curve: Curve,
}

fn linear() -> Curve {
    Curve::Linear
}

fn is_linear(c: &Curve) -> bool {
    *c == Curve::Linear
}

/// A number that can change over the length of a cue: `value` while it has no
/// keyframes, otherwise the keyframes (kept in time order) say.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Animated {
    pub value: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Keyframe>,
}

impl Animated {
    pub fn new(value: f32) -> Animated {
        Animated {
            value,
            keys: Vec::new(),
        }
    }

    pub fn is_animated(&self) -> bool {
        !self.keys.is_empty()
    }

    /// The value `t` seconds into the cue: the first keyframe's before it,
    /// the last's after the last, and between two the first's value eased
    /// towards the second's.
    pub fn at(&self, t: f64) -> f32 {
        let (Some(first), Some(last)) = (self.keys.first(), self.keys.last()) else {
            return self.value;
        };
        if t <= first.t || t.is_nan() {
            return first.v;
        }
        if t >= last.t {
            return last.v;
        }
        // Strictly between the first and the last, so there are two to ease
        // between (kept in range should the keys be out of order).
        let i = self
            .keys
            .partition_point(|k| k.t <= t)
            .clamp(1, self.keys.len() - 1)
            - 1;
        let (a, b) = (self.keys[i], self.keys[i + 1]);
        let f = a.curve.apply((t - a.t) / (b.t - a.t).max(1e-9)) as f32;
        a.v + (b.v - a.v) * f
    }

    /// Put a keyframe at `t` (replacing the value of one already there, to
    /// the nearest millisecond). Returns its index.
    pub fn set_key(&mut self, t: f64, v: f32) -> usize {
        let t = t.max(0.0);
        if let Some(i) = self.keys.iter().position(|k| (k.t - t).abs() < 0.001) {
            self.keys[i].v = v;
            return i;
        }
        let i = self.keys.partition_point(|k| k.t < t);
        self.keys.insert(
            i,
            Keyframe {
                t,
                v,
                curve: Curve::Linear,
            },
        );
        i
    }

    /// Move keyframe `i` to `t` and `v`, keeping the order. Returns where it
    /// is now.
    pub fn move_key(&mut self, i: usize, t: f64, v: f32) -> usize {
        if i >= self.keys.len() {
            return i;
        }
        let mut key = self.keys.remove(i);
        key.t = t.max(0.0);
        key.v = v;
        let at = self.keys.partition_point(|k| k.t < key.t);
        self.keys.insert(at, key);
        at
    }

    pub fn remove_key(&mut self, i: usize) {
        if i < self.keys.len() {
            self.keys.remove(i);
        }
    }

    /// Put the keyframes in time order, which `at` relies on and a
    /// hand-edited file may not keep. A value that isn't a number becomes
    /// `default` and keyframes that aren't are dropped (a file can't hold
    /// those, but nothing else here should have to check).
    pub fn sanitize(&mut self, default: f32) {
        if !self.value.is_finite() {
            self.value = default;
        }
        self.keys.retain(|k| k.t.is_finite() && k.v.is_finite());
        self.keys.sort_by(|a, b| a.t.total_cmp(&b.t));
    }
}

/// What an effect on a cue does. The first five act on the picture, the rest
/// on the sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EffectKind {
    Blur,
    Sharpen,
    Vignette,
    Pixelate,
    Negative,
    Eq,
    Filter,
    Compressor,
    Echo,
    Reverb,
    /// One a newer NewQ wrote, kept as it was written with its numbers
    /// (`show::compat`). It does nothing here, to the picture or the sound:
    /// the cue plays as if it were switched off.
    #[serde(untagged)]
    Other(Kept),
}

/// One number an effect takes.
pub struct ParamSpec {
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: &'static str,
    pub decimals: usize,
}

const fn spec(
    name: &'static str,
    min: f32,
    max: f32,
    default: f32,
    unit: &'static str,
    decimals: usize,
) -> ParamSpec {
    ParamSpec {
        name,
        min,
        max,
        default,
        unit,
        decimals,
    }
}

impl EffectKind {
    pub const VIDEO: [EffectKind; 5] = [
        EffectKind::Blur,
        EffectKind::Sharpen,
        EffectKind::Vignette,
        EffectKind::Pixelate,
        EffectKind::Negative,
    ];
    pub const AUDIO: [EffectKind; 5] = [
        EffectKind::Eq,
        EffectKind::Filter,
        EffectKind::Compressor,
        EffectKind::Echo,
        EffectKind::Reverb,
    ];

    pub fn is_video(self) -> bool {
        Self::VIDEO.contains(&self)
    }

    /// One of the sound effects. (One a newer NewQ wrote is neither: it is
    /// left out of the picture's effects and the sound's.)
    pub fn is_sound(self) -> bool {
        Self::AUDIO.contains(&self)
    }

    pub fn label(self) -> &'static str {
        match self {
            EffectKind::Blur => "Blur",
            EffectKind::Sharpen => "Sharpen",
            EffectKind::Vignette => "Vignette",
            EffectKind::Pixelate => "Pixelate",
            EffectKind::Negative => "Negative",
            EffectKind::Eq => "3-band EQ",
            EffectKind::Filter => "High / low-pass filter",
            EffectKind::Compressor => "Compressor",
            EffectKind::Echo => "Echo",
            EffectKind::Reverb => "Reverb",
            EffectKind::Other(_) => "A newer NewQ's effect",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            EffectKind::Blur => "Softens the picture (a disc blur, drawn on the graphics card)",
            EffectKind::Sharpen => "Brings out edges and detail",
            EffectKind::Vignette => "Darkens the edges of the picture",
            EffectKind::Pixelate => "Turns the picture into big blocks",
            EffectKind::Negative => "Inverts the colours",
            EffectKind::Eq => "Boosts or cuts the low, middle and high of the sound",
            EffectKind::Filter => "Cuts the lows (high-pass) and the highs (low-pass)",
            EffectKind::Compressor => "Evens out loud and quiet",
            EffectKind::Echo => "Repeats the sound after a delay",
            EffectKind::Reverb => "Puts the sound in a room",
            EffectKind::Other(_) => {
                "An effect a newer NewQ wrote, which this one doesn't know: it does nothing here, \
                 and it is saved as it was"
            }
        }
    }

    /// The numbers it takes, in order (at most four).
    pub fn params(self) -> &'static [ParamSpec] {
        match self {
            EffectKind::Blur => &BLUR,
            EffectKind::Sharpen => &SHARPEN,
            EffectKind::Vignette => &VIGNETTE,
            EffectKind::Pixelate => &PIXELATE,
            EffectKind::Negative => &NEGATIVE,
            EffectKind::Eq => &EQ,
            EffectKind::Filter => &FILTER,
            EffectKind::Compressor => &COMPRESSOR,
            EffectKind::Echo => &ECHO,
            EffectKind::Reverb => &REVERB,
            EffectKind::Other(_) => &[],
        }
    }
}

static BLUR: [ParamSpec; 1] = [spec("Radius", 0.0, 100.0, 8.0, " px", 1)];
static SHARPEN: [ParamSpec; 1] = [spec("Amount", 0.0, 5.0, 1.0, "", 2)];
static VIGNETTE: [ParamSpec; 2] = [
    spec("Amount", 0.0, 1.0, 0.6, "", 2),
    spec("Softness", 0.05, 1.0, 0.5, "", 2),
];
static PIXELATE: [ParamSpec; 1] = [spec("Block size", 1.0, 200.0, 16.0, " px", 0)];
static NEGATIVE: [ParamSpec; 1] = [spec("Amount", 0.0, 1.0, 1.0, "", 2)];
static EQ: [ParamSpec; 3] = [
    spec("Low", -18.0, 18.0, 0.0, " dB", 1),
    spec("Mid", -18.0, 18.0, 0.0, " dB", 1),
    spec("High", -18.0, 18.0, 0.0, " dB", 1),
];
static FILTER: [ParamSpec; 2] = [
    spec("High-pass at", 20.0, 20_000.0, 20.0, " Hz", 0),
    spec("Low-pass at", 20.0, 20_000.0, 20_000.0, " Hz", 0),
];
static COMPRESSOR: [ParamSpec; 4] = [
    spec("Threshold", -60.0, 0.0, -18.0, " dB", 1),
    spec("Ratio", 1.0, 20.0, 4.0, " : 1", 1),
    spec("Make-up gain", 0.0, 24.0, 0.0, " dB", 1),
    spec("Release", 20.0, 1000.0, 150.0, " ms", 0),
];
static ECHO: [ParamSpec; 3] = [
    spec("Time", 20.0, 2000.0, 350.0, " ms", 0),
    spec("Feedback", 0.0, 0.95, 0.4, "", 2),
    spec("Mix", 0.0, 1.0, 0.35, "", 2),
];
static REVERB: [ParamSpec; 3] = [
    spec("Size", 0.0, 1.0, 0.6, "", 2),
    spec("Damping", 0.0, 1.0, 0.5, "", 2),
    spec("Mix", 0.0, 1.0, 0.25, "", 2),
];

/// An effect on a cue, with each of its numbers (which can be animated).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub kind: EffectKind,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub enabled: bool,
    pub p: Vec<Animated>,
}

impl Effect {
    pub fn new(kind: EffectKind) -> Effect {
        Effect {
            kind,
            enabled: true,
            p: kind
                .params()
                .iter()
                .map(|s| Animated::new(s.default))
                .collect(),
        }
    }

    /// Its numbers `t` seconds into the cue, each kept within its range;
    /// missing ones (a hand-edited file) are the defaults.
    pub fn values(&self, t: f64) -> [f32; 4] {
        let mut out = [0.0; 4];
        for (i, spec) in self.kind.params().iter().enumerate() {
            let v = self.p.get(i).map_or(spec.default, |a| a.at(t));
            // Not a number (keys at infinity): the default rather than a
            // NaN, which the sound filters would never recover from.
            out[i] = if v.is_finite() { v } else { spec.default }.clamp(spec.min, spec.max);
        }
        out
    }

    /// Put a hand-edited file's numbers right (see `Animated::sanitize`).
    pub fn sanitize(&mut self) {
        for (a, spec) in self.p.iter_mut().zip(self.kind.params()) {
            a.sanitize(spec.default);
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MediaCue {
    pub file: PathBuf,
    /// Output for visual cues. Ignored for audio cues.
    pub output: Option<OutputId>,
    /// Higher layers draw on top.
    #[serde(default)]
    pub layer: i32,
    #[serde(default)]
    pub fit: Fit,
    /// How a visual cue enters. Audio cues always fade in.
    #[serde(default)]
    pub transition: Transition,
    /// Transition (or fade-in) time in seconds. For dips, the total of the
    /// fade to the colour and the fade up from it.
    #[serde(default)]
    pub fade_in: f64,
    /// This cue's own fade-out: used before the media ends naturally, and
    /// whenever the cue is faded out by hand or by a Stop cue using own fades.
    #[serde(default)]
    pub fade_out: f64,
    #[serde(default)]
    pub curve: Curve,
    /// How a wipe looks, when `transition` is one (`show::wipes`): its way
    /// and soft edge. Unwritten at its default; one written in a way this
    /// NewQ can't read is the default.
    #[serde(
        default,
        skip_serializing_if = "WipeLook::is_default",
        deserialize_with = "compat::lenient"
    )]
    pub wipe: WipeLook,
    #[serde(default = "one")]
    pub opacity: f32,
    /// Where the sound goes (None = the show's first audio output).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_output: Option<AudioOutputId>,
    /// The bus the sound goes to, in place of going straight to
    /// `audio_output` (`show::buses`): `audio_channel` and `matrix` are then
    /// the bus's channels. None = straight to the output, as before buses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_bus: Option<BusId>,
    /// Where its sound is in the room, on a bus placed in the room
    /// (`show::room`); None = at 0, 0, 0. Not used on any other bus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// The first device channel the sound goes to, counting from 0: the left
    /// channel plays there and the right on the next.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub audio_channel: u16,
    /// A looping sound that is devamped plays on from its out point to the
    /// end of the file, rather than ending where the loop does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub play_on: bool,
    /// A grid of crosspoints in place of `audio_channel`: which channel of the
    /// file plays on which channel of the device, and how loud. Empty = the
    /// stereo pair at `audio_channel`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matrix: Vec<Crosspoint>,
    /// Position, scale, rotation and crop on the output (visual cues).
    #[serde(default, skip_serializing_if = "LayerTransform::is_identity")]
    pub transform: LayerTransform,
    /// Parts of the position, scale, rotation and opacity that change over the cue.
    #[serde(default, skip_serializing_if = "Motion::is_empty")]
    pub motion: Motion,
    /// Colour correction and chroma key (visual cues).
    #[serde(default, skip_serializing_if = "ColorAdjust::is_default")]
    pub color: ColorAdjust,
    /// How the picture meets what is under it on its display (`show::masks`).
    /// Unwritten at Normal.
    #[serde(default, skip_serializing_if = "BlendMode::is_normal")]
    pub blend: BlendMode,
    /// Its shape mask and mask picture (`show::masks`). Unwritten without;
    /// one written in a way this NewQ can't read is none.
    #[serde(
        default,
        skip_serializing_if = "CueMask::is_empty",
        deserialize_with = "masks::read_mask_field",
        serialize_with = "masks::write_mask_field"
    )]
    pub mask: CueMask,
    #[serde(default)]
    pub volume_db: f32,
    /// In point, seconds.
    #[serde(default)]
    pub start: f64,
    /// Out point, seconds. For images: how long to hold (None = until stopped).
    #[serde(default)]
    pub end: Option<f64>,
    /// Repeat the slice between the in and out points (the whole file if there is no out point).
    #[serde(default)]
    pub loop_media: bool,
    /// How many times a looping cue plays in all; 0 = until stopped.
    #[serde(default)]
    pub loop_count: u32,
    /// Video: hold the last frame when the media ends instead of stopping.
    #[serde(default)]
    pub hold_last_frame: bool,
    /// Effects on the picture and the sound, in order (see `EffectKind`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// Video and audio files: playback speed, 1.0 = as recorded. Sound keeps
    /// its pitch.
    /// It can be keyframed over the cue's own time (a ramp, a slow-down), which
    /// a cue that doesn't loop plays; `value` is it while it has no keyframes.
    #[serde(default = "unit_rate", skip_serializing_if = "is_unit_rate")]
    pub rate: Animated,
    /// In a slide show: this slide's own fade-in time, in place of the show's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide_fade: Option<f64>,
    /// In a slide show: how long this slide is shown in full before the next
    /// one starts to fade in, in place of the show's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide_duration: Option<f64>,
    /// What a clip does if its content runs out before the timeline moves on
    /// (read only for a clip whose end the timeline's clock keeps). Default:
    /// end, fading.
    #[serde(default, skip_serializing_if = "RunOut::is_end")]
    pub run_out: RunOut,
    /// The fade when it ends that way, finishing as the content ends. None =
    /// the cue's own fade-out, or the default fade (`manual_fade_out()`);
    /// `Some(0.0)` = a cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_out_fade: Option<f64>,
    /// On a timeline whose clips wait for their fade-in: this one is already
    /// running when it fades in (it starts at its place, unseen).
    #[serde(default, skip_serializing_if = "is_false")]
    pub runs_unseen: bool,
    /// Video files and cameras: whether an interlaced picture is made whole
    /// (`Deinterlace`). Unwritten at Automatic, which changes nothing for a
    /// progressive source.
    #[serde(default, skip_serializing_if = "Deinterlace::is_auto")]
    pub deinterlace: Deinterlace,
    /// Further displays this cue is shown on, besides `output` (its home).
    /// Empty = only `output`. One instance plays, drawn on each of them
    /// (`displays`); what enters on one of them replaces it there only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_on: Vec<OutputId>,
    /// A video cue made of numbered stills (`media::sequence`): `file` is
    /// then the frames' pattern (`shot_%04d.png`), which an older NewQ finds
    /// missing. None (unwritten) for every other cue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<ImageSequence>,
    /// Video and audio files: slice markers (QLab's), each the end of a slice
    /// of the file between the in and out points and how many times that
    /// slice plays. The last slice (the last marker to the out point) plays
    /// as the cue's Loop says. Empty (unwritten): the cue is one slice, as
    /// before slices. Kept as written; `slice_plan` is what is played.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slice_markers: Vec<SliceMarker>,
    /// Video and audio files: the level envelope, dB over the file's own
    /// seconds (so a slice going round plays its part each pass), on top of
    /// the cue's level and fades. Empty (unwritten): none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub envelope: Vec<Keyframe>,
    /// Legacy (pre-transition) crossfade flag, migrated on load.
    #[serde(default, skip_serializing)]
    crossfade: bool,
}

fn one() -> f32 {
    1.0
}

fn is_zero(v: &u16) -> bool {
    *v == 0
}

fn yes() -> bool {
    true
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_true(v: &bool) -> bool {
    *v
}

/// A video cue's numbered stills (`media::sequence`): the first number, how
/// many frames (one unbroken run) and the rate they play at. The pattern is
/// the cue's `file`. Read as written; `safe` is what is played.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageSequence {
    pub start: u32,
    pub count: u32,
    /// Frames a second.
    #[serde(default = "sequence_fps")]
    pub fps: f64,
}

fn sequence_fps() -> f64 {
    crate::media::sequence::DEFAULT_FPS
}

impl ImageSequence {
    /// The sequence made safe to play, whatever the file said: at least one
    /// frame and at most `MAX_FRAMES`, numbers that don't run past the
    /// largest FFmpeg takes (`-start_number` is a signed 32-bit number), a
    /// finite rate within `MIN_FPS`..=`MAX_FPS` (else the default).
    pub fn safe(&self) -> ImageSequence {
        use crate::media::sequence::{DEFAULT_FPS, MAX_FPS, MAX_FRAMES, MIN_FPS};
        const LARGEST: u32 = i32::MAX as u32;
        let count = self.count.clamp(1, MAX_FRAMES);
        let start = self.start.min(LARGEST - count);
        let fps = if self.fps.is_finite() && self.fps > 0.0 {
            self.fps.clamp(MIN_FPS, MAX_FPS)
        } else {
            DEFAULT_FPS
        };
        ImageSequence { start, count, fps }
    }

    /// How long it plays, in seconds.
    pub fn duration(&self) -> f64 {
        let s = self.safe();
        f64::from(s.count) / s.fps
    }
}

/// A slice marker: the end of a slice of a cue's file, in the file's
/// seconds, and how many times the slice before it plays (0 = until it is
/// devamped). QLab's `sliceMarkers` (whose infinite is -1).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SliceMarker {
    pub at: f64,
    #[serde(default = "one_play", skip_serializing_if = "is_one_play")]
    pub plays: u32,
}

fn one_play() -> u32 {
    1
}

fn is_one_play(n: &u32) -> bool {
    *n == 1
}

/// The loudest and quietest an envelope point is set to, dB (at `MIN_DB` it is silent).
pub const ENVELOPE_MAX_DB: f32 = 12.0;

/// One crosspoint of a cue's audio matrix: file channel `from` (counting
/// from 0) plays on device channel `to` at `db`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crosspoint {
    pub from: u8,
    pub to: u16,
    pub db: f32,
}

pub const MIN_RATE: f64 = 0.25;
pub const MAX_RATE: f64 = 4.0;

fn unit_rate() -> Animated {
    Animated::new(1.0)
}

fn is_unit_rate(v: &Animated) -> bool {
    v.value == 1.0 && v.keys.is_empty()
}

/// The playback speed, as the speed of a cue is edited.
pub const SPEED_SPEC: ParamSpec = spec("Speed", MIN_RATE as f32, MAX_RATE as f32, 1.0, "×", 2);

impl MediaCue {
    pub fn new(file: PathBuf, output: Option<OutputId>) -> Self {
        MediaCue {
            file,
            output,
            layer: 0,
            fit: Fit::Contain,
            transition: Transition::FadeIn,
            fade_in: 0.0,
            fade_out: 0.0,
            curve: Curve::SCurve,
            wipe: WipeLook::default(),
            opacity: 1.0,
            audio_output: None,
            audio_bus: None,
            place: None,
            audio_channel: 0,
            matrix: Vec::new(),
            play_on: false,
            motion: Motion::default(),
            transform: LayerTransform::default(),
            color: ColorAdjust::default(),
            blend: BlendMode::Normal,
            mask: CueMask::default(),
            volume_db: 0.0,
            start: 0.0,
            end: None,
            loop_media: false,
            loop_count: 0,
            hold_last_frame: false,
            effects: Vec::new(),
            rate: unit_rate(),
            slide_fade: None,
            slide_duration: None,
            run_out: RunOut::End,
            run_out_fade: None,
            runs_unseen: false,
            deinterlace: Deinterlace::Auto,
            also_on: Vec::new(),
            sequence: None,
            slice_markers: Vec::new(),
            envelope: Vec::new(),
            crossfade: false,
        }
    }

    /// New visual cues crossfade by default, so changing content needs no extra cues.
    pub fn new_visual(file: PathBuf, output: Option<OutputId>) -> Self {
        MediaCue {
            transition: Transition::Crossfade,
            fade_in: 1.0,
            fade_out: 1.0,
            ..MediaCue::new(file, output)
        }
    }

    /// The playback speed, kept to what FFmpeg's filters do well.
    pub fn speed(&self) -> f64 {
        if self.rate.value.is_finite() {
            f64::from(self.rate.value).clamp(MIN_RATE, MAX_RATE)
        } else {
            1.0
        }
    }

    /// The speed over the cue's time, when it is keyframed.
    pub fn speed_map(&self) -> Option<std::sync::Arc<crate::speed::SpeedMap>> {
        self.rate
            .is_animated()
            .then(|| std::sync::Arc::new(crate::speed::SpeedMap::new(&self.rate)))
    }

    /// How many passes a looping cue makes; None = forever.
    pub fn loop_passes(&self) -> Option<u32> {
        (self.loop_count > 0).then_some(self.loop_count)
    }

    /// The displays its picture is on: its home (`output`), then each of
    /// `also_on` this show has (one that is the home, or listed twice, counts once).
    pub fn displays(&self, show: &Show) -> Vec<OutputId> {
        let mut on: Vec<OutputId> = self.output.into_iter().collect();
        for o in &self.also_on {
            if show.output(*o).is_some() && !on.contains(o) {
                on.push(*o);
            }
        }
        on
    }

    /// Whether a decoder started for `other` would do for this cue too: the
    /// same file, the same slice of it, looped the same way, fitted and
    /// routed the same way. Levels, fades, geometry and colour don't change
    /// what is decoded, so editing them leaves a preload alone. Nor does
    /// `also_on`: where it changes the decode size, the preload's size says so.
    pub fn decodes_like(&self, other: &MediaCue) -> bool {
        self.file == other.file
            && self.fit == other.fit
            && self.start == other.start
            && self.end == other.end
            && self.loop_media == other.loop_media
            && self.loop_count == other.loop_count
            && self.rate == other.rate
            && self.audio_output == other.audio_output
            && self.audio_bus == other.audio_bus
            && self.audio_channel == other.audio_channel
            && self.matrix == other.matrix
            && self.play_on == other.play_on
            && self.sound_chain() == other.sound_chain()
            && self.deinterlace == other.deinterlace
            && self.sequence == other.sequence
            && self.slice_markers == other.slice_markers
            && self.envelope == other.envelope
    }

    /// The slices this cue plays, when it plays as slices: it has slice
    /// markers or an envelope, and the file's length (`total`) is known. None
    /// plays it as before slices (`playback`). The last slice plays as Loop
    /// says; a sound's *Devamp plays on* goes on past it to the end of the
    /// file. A cue's speed keyframed is played over it as over a loop (written
    /// to, not yet tried).
    pub fn slice_plan(
        &self,
        total: Option<f64>,
        sound: bool,
    ) -> Option<crate::media::slices::Plan> {
        // (A level envelope alone is played as before slices: `Sliced`.)
        if self.slice_markers.is_empty() {
            return None;
        }
        if self.sequence.is_some() {
            return None;
        }
        // (The file's length or the out point bounds it: either will do.)
        let total = total.filter(|t| t.is_finite() && *t > 0.0);
        let end = self.end.filter(|e| e.is_finite());
        let out = match (end, total) {
            (Some(e), Some(t)) => e.min(t),
            (e, t) => e.or(t)?,
        };
        let start = if self.start.is_finite() {
            self.start.max(0.0)
        } else {
            0.0
        };
        if out - start < crate::media::playback::MIN_SLICE {
            return None;
        }
        let last = if self.loop_media {
            self.loop_passes()
        } else {
            Some(1)
        };
        let markers: Vec<(f64, u32)> = self.slice_markers.iter().map(|m| (m.at, m.plays)).collect();
        let tail = total.filter(|_| sound && self.play_on && !self.rate.is_animated());
        Some(crate::media::slices::Plan::new(
            start, out, &markers, last, tail,
        ))
    }

    /// The level envelope as played (None without one).
    pub fn envelope_curve(&self) -> Option<crate::media::slices::Envelope> {
        crate::media::slices::Envelope::new(&self.envelope)
    }

    /// The files this cue's media is: its file, or every frame of its image
    /// sequence (`media::sequence`). Empty with no file.
    pub fn files_used(&self) -> Vec<PathBuf> {
        if self.file.as_os_str().is_empty() {
            return Vec::new();
        }
        match self.sequence_here() {
            Some(seq) => crate::media::sequence::frame_paths(&self.file, seq),
            None => vec![self.file.clone()],
        }
    }

    /// The image sequence this NewQ plays: `sequence` when `file` is a
    /// pattern it reads (`media::sequence::pattern_of`).
    pub fn sequence_here(&self) -> Option<&ImageSequence> {
        self.sequence
            .as_ref()
            .filter(|_| crate::media::sequence::pattern_of(&self.file).is_some())
    }

    /// A sequence whose file is no pattern this NewQ reads (a hand-edited
    /// file, or a newer NewQ's other form): kept as written and never played
    /// (`Engine::prepare_from` refuses it), not played as a film of its file.
    pub fn unreadable_sequence(&self) -> bool {
        self.sequence.is_some() && self.sequence_here().is_none()
    }

    /// What the cue's media is, from what FFprobe read of `probe_file`:
    /// as read, or (a sequence) a video of its frames at its rate.
    pub fn as_read(
        &self,
        info: &crate::media::ffmpeg::MediaInfo,
    ) -> crate::media::ffmpeg::MediaInfo {
        match self.sequence_here() {
            Some(seq) => crate::media::sequence::info(info, seq),
            None => info.clone(),
        }
    }

    /// The file FFprobe reads for this cue: the file, or the first frame
    /// of its sequence.
    pub fn probe_file(&self) -> PathBuf {
        match self.sequence_here() {
            Some(seq) => crate::media::sequence::frame_path(&self.file, seq.safe().start)
                .unwrap_or_else(|| self.file.clone()),
            None => self.file.clone(),
        }
    }

    /// The sound effects, in order, whether or not they are on. A voice is
    /// built with them (switching one on or off is done live), so a change
    /// here is a change to what must be decoded for.
    pub fn sound_chain(&self) -> Vec<EffectKind> {
        self.effects
            .iter()
            .filter(|e| e.kind.is_sound())
            .map(|e| e.kind)
            .collect()
    }

    /// How this cue's decoders should run, given the file's duration if known.
    pub fn playback(&self, total: Option<f64>) -> Playback {
        Playback::plan(
            self.start,
            self.end,
            total,
            self.loop_media,
            self.loop_passes(),
        )
    }

    /// The fade time to use when this cue is faded out by hand.
    pub fn manual_fade_out(&self) -> f64 {
        if self.fade_out > 0.0 {
            self.fade_out
        } else {
            DEFAULT_FADE_OUT
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FadeCue {
    pub target: Option<CueId>,
    pub duration: f64,
    #[serde(default)]
    pub curve: Curve,
    /// Target opacity (visual cues), None = leave unchanged.
    pub opacity: Option<f32>,
    /// Target volume in dB, None = leave unchanged.
    pub volume_db: Option<f32>,
    /// Stop the target when the fade completes.
    pub stop_target: bool,
    /// Where to move the target's picture (visual cues); what is not given is left.
    #[serde(default, skip_serializing_if = "GeometryTarget::is_empty")]
    pub geometry: GeometryTarget,
    /// Levels (dB) to fade the target's matrix crosspoints to; each names a
    /// crosspoint the target already has.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matrix: Vec<Crosspoint>,
    /// Values to move a shader cue's parameters to, by name (`show::shader`);
    /// a parameter not named is left where it is.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shader: BTreeMap<String, ParamValue>,
    /// A bus to fade (its level to `volume_db`) in place of a cue: `target`
    /// is then not used. The bus keeps the level it is faded to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bus: Option<BusId>,
    /// Where to move the target's sound in the room (a cue on a bus placed
    /// in the room, `show::room`); what is not given is left.
    #[serde(default, skip_serializing_if = "PlaceTarget::is_empty")]
    pub place: PlaceTarget,
}

/// The position, scale and rotation a fade cue moves a picture to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GeometryTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_x: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_y: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<f32>,
}

impl GeometryTarget {
    pub fn is_empty(&self) -> bool {
        *self == GeometryTarget::default()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StopCue {
    /// None = stop everything.
    pub target: Option<CueId>,
    pub fade: f64,
    /// Fade each stopped cue out with its own fade-out time instead of `fade`.
    #[serde(default)]
    pub use_own_fade: bool,
}

/// What a control cue does to its target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlAction {
    /// Fire the target, as if it were fired by hand (honouring its pre-wait).
    #[default]
    Start,
    /// Hold the target (and a group's children) where it is.
    Pause,
    /// Let a paused target go on.
    Resume,
    /// Get the target ready ahead of time, so starting it is instant.
    Load,
    /// Stop the target at once and forget what was ready of it.
    Reset,
    /// Put the playhead on the target (without firing it).
    GoTo,
    /// Arm the target, so GO and continues fire it.
    Arm,
    /// Disarm the target, so it is passed over as if it weren't there.
    Disarm,
    /// Let a loop that is playing finish its pass and go on, instead of going round again.
    Devamp,
    /// Does nothing: a note in the cue list.
    Memo,
    /// Put a variant set's choice in use (`ControlCue::variant`,
    /// `show::variants`): cues started from then on play that choice's files.
    SetVariant,
    /// Run a timeline: from where its playhead is, or from `ControlCue::at`.
    TimelineRun,
    /// Stop a timeline's clock here; what plays goes on unless `freeze` says.
    TimelinePause,
    /// Fade out a timeline's clips (`ControlCue::fade`) and stop it, keeping its
    /// playhead where it is.
    TimelineStop,
    /// Move a timeline's playhead to `ControlCue::at`.
    TimelineJump,
}

impl ControlAction {
    /// Every action, as the cue inspector offers them: those on a cue, then
    /// those on a timeline (`TIMELINE`, the inspector's menu puts a line
    /// between). Test Mode's full check uses each.
    pub const ALL: [ControlAction; 15] = [
        ControlAction::Start,
        ControlAction::Pause,
        ControlAction::Resume,
        ControlAction::Load,
        ControlAction::Reset,
        ControlAction::GoTo,
        ControlAction::Arm,
        ControlAction::Disarm,
        ControlAction::Devamp,
        ControlAction::Memo,
        ControlAction::SetVariant,
        ControlAction::TimelineRun,
        ControlAction::TimelinePause,
        ControlAction::TimelineStop,
        ControlAction::TimelineJump,
    ];

    /// The actions on a timeline (the end of `ALL`).
    pub const TIMELINE: [ControlAction; 4] = [
        ControlAction::TimelineRun,
        ControlAction::TimelinePause,
        ControlAction::TimelineStop,
        ControlAction::TimelineJump,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ControlAction::Start => "Start",
            ControlAction::Pause => "Pause",
            ControlAction::Resume => "Resume",
            ControlAction::Load => "Load",
            ControlAction::Reset => "Reset",
            ControlAction::GoTo => "Go to",
            ControlAction::Arm => "Arm",
            ControlAction::Disarm => "Disarm",
            ControlAction::Devamp => "Devamp",
            ControlAction::Memo => "Memo",
            ControlAction::SetVariant => "Set variant",
            ControlAction::TimelineRun => "Run timeline",
            ControlAction::TimelinePause => "Pause timeline",
            ControlAction::TimelineStop => "Stop timeline",
            ControlAction::TimelineJump => "Jump in timeline",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ControlAction::Start => "Fire the target as if by hand, whatever the playhead is on",
            ControlAction::Pause => "Hold the target where it is, picture and sound",
            ControlAction::Resume => "Let a paused target carry on",
            ControlAction::Load => "Get the target ready ahead of time, so it starts at once",
            ControlAction::Reset => "Stop the target at once and forget what was ready of it",
            ControlAction::GoTo => "Put the playhead on the target, without firing it",
            ControlAction::Arm => "Arm the target so GO and continues fire it",
            ControlAction::Disarm => "Disarm the target so it is passed over",
            ControlAction::Devamp => {
                "Let a loop that is playing finish its pass and go on, rather than go round again"
            }
            ControlAction::Memo => "Does nothing: a note in the cue list",
            ControlAction::SetVariant => {
                "Put a variant set's choice in use: cues started from then on play its files \
                 or words, and what is playing plays on"
            }
            ControlAction::TimelineRun => {
                "Run a timeline from where its playhead is, or from the point chosen"
            }
            ControlAction::TimelinePause => {
                "Stop a timeline's clock here: nothing later starts until GO. What is \
                 playing goes on unless it is set to hold"
            }
            ControlAction::TimelineStop => {
                "Fade out what a timeline is playing and stop it, leaving its playhead where \
                 it is"
            }
            ControlAction::TimelineJump => {
                "Move a timeline's playhead to a time, a marker or the start of a clip"
            }
        }
    }

    /// Whether it acts on a cue. (The timeline actions act on a timeline.)
    pub fn needs_target(self) -> bool {
        !matches!(self, ControlAction::Memo | ControlAction::SetVariant) && !self.is_timeline()
    }

    /// One of the actions on a timeline (`TIMELINE`).
    pub fn is_timeline(self) -> bool {
        Self::TIMELINE.contains(&self)
    }
}

/// A cue that controls other cues (or the list). It takes no time.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ControlCue {
    #[serde(default)]
    pub action: ControlAction,
    pub target: Option<CueId>,
    /// The timeline a timeline action is for: None = the one this cue is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<TimelineKey>,
    /// Where a Run starts from, or where a Jump goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<TimelinePoint>,
    /// What a timeline pause holds while the clock is stopped.
    #[serde(default, skip_serializing_if = "PauseFreeze::is_nothing")]
    pub freeze: PauseFreeze,
    /// The clips that hold, for `PauseFreeze::Clips`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<CueId>,
    /// A pause that freezes content also freezes live inputs (camera, NDI,
    /// live sound). Default false: they carry on live.
    #[serde(default, skip_serializing_if = "is_false")]
    pub freeze_live: bool,
    /// A timeline Stop's fade: what the timeline plays fades out over this many
    /// seconds before its run ends (0 = a cut). None = `TIMELINE_STOP_FADE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade: Option<f64>,
    /// A timeline pause that loops a section (`is_loop`): reached, the
    /// timeline jumps back to this place (earlier on it) and plays the section
    /// again, round and round until GO. None: a pause that stops the clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_from: Option<TimelinePoint>,
    /// A loop's GO leaves it at once, going on from the cue; unset, GO lets
    /// the pass that is playing finish and the timeline carries straight on.
    #[serde(default, skip_serializing_if = "is_false")]
    pub leave_at_once: bool,
    /// A Set variant's set and choice (`show::variants`). Unwritten for any
    /// other action. Read strictly: one this NewQ can't read makes the cue
    /// `CueKind::Unknown` (kept as written, never played), never a cue that
    /// sets nothing or something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<VariantPick>,
}

/// A set and one of its choices (a Set variant control cue's).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantPick {
    pub set: u32,
    pub choice: u32,
    /// What a later NewQ wrote here that this one doesn't know.
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl VariantPick {
    pub fn new(set: u32, choice: u32) -> VariantPick {
        VariantPick {
            set,
            choice,
            extra: Default::default(),
        }
    }
}

/// How long a timeline Stop fades the timeline out unless the cue says.
pub const TIMELINE_STOP_FADE: f64 = 3.0;

impl ControlCue {
    /// A timeline pause that loops a section (`loop_from`) rather than stopping
    /// the clock.
    pub fn is_loop(&self) -> bool {
        self.action == ControlAction::TimelinePause && self.loop_from.is_some()
    }

    /// What the cue does, for the inspector: its action's description, but a
    /// loop pause says what a loop does (it never stops the clock).
    pub fn description(&self) -> &'static str {
        if self.is_loop() {
            "Play a section of the timeline again and again: reaching this cue, the \
             timeline goes back to where the section starts, round and round, until GO. \
             The clock never stops, so nothing holds"
        } else {
            self.action.description()
        }
    }

    /// The fade of a timeline Stop (`fade`, or `TIMELINE_STOP_FADE`), in seconds.
    pub fn stop_fade(&self) -> f64 {
        match self.fade {
            Some(f) if f.is_finite() => f.max(0.0),
            _ => TIMELINE_STOP_FADE,
        }
    }

    /// Aim the timeline fields (`timeline`, a clip's start in `at`, `clips`)
    /// anew, as `target` is when cues are pasted: `cue` gives the id a cue has
    /// now (None: there is no such cue to aim at), and `list` whether a list is
    /// still there. A timeline that is no longer there is forgotten, and so is a
    /// marker on it; with `markers` false a marker is forgotten too unless the
    /// timeline it is on came along (this cue's own, or a group copied with it).
    pub fn remap_timeline(
        &mut self,
        cue: &dyn Fn(CueId) -> Option<CueId>,
        list: &dyn Fn(u32) -> bool,
        markers: bool,
    ) {
        let (mut carried, mut lost) = (self.timeline.is_none(), false);
        self.timeline = match self.timeline {
            Some(TimelineKey::Group(g)) => match cue(g) {
                Some(n) => {
                    carried = n != g;
                    Some(TimelineKey::Group(n))
                }
                None => {
                    lost = true;
                    None
                }
            },
            Some(TimelineKey::List(n)) if list(n) => Some(TimelineKey::List(n)),
            Some(TimelineKey::List(_)) => {
                lost = true;
                None
            }
            None => None,
        };
        let point = |p: Option<TimelinePoint>| match p {
            Some(TimelinePoint::Cue(c)) => cue(c).map(TimelinePoint::Cue),
            Some(TimelinePoint::Marker(_)) if lost || (!markers && !carried) => None,
            other => other,
        };
        self.at = point(self.at);
        self.loop_from = point(self.loop_from);
        self.clips = self.clips.iter().filter_map(|c| cue(*c)).collect();
    }
}

/// Sends timecode from `start` until it has run for `duration` seconds (0 =
/// until it is stopped): MIDI Time Code on a MIDI output, LTC on a channel of
/// an audio output, or both, with the same start, rate and counting.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TimecodeCue {
    pub port: Option<String>,
    #[serde(default)]
    pub rate: crate::timecode::Rate,
    #[serde(default)]
    pub start: Timecode,
    #[serde(default)]
    pub duration: f64,
    /// At 29.97, count drop frame (two numbers left out a minute, so the
    /// clock keeps to the wall). Off: 29.97 counts without dropping, as cues
    /// made before this setting did.
    #[serde(default, skip_serializing_if = "is_false")]
    pub drop_frame: bool,
    /// What it sends.
    #[serde(default, skip_serializing_if = "TimecodeSends::is_mtc")]
    pub sends: TimecodeSends,
    /// The audio output LTC plays on (None: the first, as for any cue) and
    /// its channel there, from 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ltc_output: Option<AudioOutputId>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ltc_channel: u16,
    /// LTC's level at its peak, in dB below full scale.
    #[serde(default = "default_ltc_db", skip_serializing_if = "is_default_ltc_db")]
    pub ltc_db: f32,
}

impl Default for TimecodeCue {
    fn default() -> TimecodeCue {
        TimecodeCue {
            port: None,
            rate: Default::default(),
            start: Timecode::default(),
            duration: 0.0,
            drop_frame: false,
            sends: TimecodeSends::Mtc,
            ltc_output: None,
            ltc_channel: 0,
            ltc_db: default_ltc_db(),
        }
    }
}

/// LTC's level unless set: -12 dBFS, a common line level for it.
pub const LTC_DB: f32 = -12.0;

fn default_ltc_db() -> f32 {
    LTC_DB
}

fn is_default_ltc_db(v: &f32) -> bool {
    *v == LTC_DB
}

/// What a timecode cue sends. A kind a later NewQ writes reads as `Mtc`, what
/// every timecode cue sent before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum TimecodeSends {
    /// MIDI Time Code on a MIDI output.
    #[default]
    Mtc,
    /// LTC on an audio output's channel.
    Ltc,
    /// Both at once.
    Both,
}

impl<'de> Deserialize<'de> for TimecodeSends {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // Any value at all: a later NewQ's choice may carry settings.
        Ok(match serde_json::Value::deserialize(d)? {
            serde_json::Value::String(s) if s == "Ltc" => TimecodeSends::Ltc,
            serde_json::Value::String(s) if s == "Both" => TimecodeSends::Both,
            _ => TimecodeSends::Mtc,
        })
    }
}

impl TimecodeSends {
    pub const ALL: [TimecodeSends; 3] =
        [TimecodeSends::Mtc, TimecodeSends::Ltc, TimecodeSends::Both];

    pub fn is_mtc(&self) -> bool {
        *self == TimecodeSends::Mtc
    }

    pub fn mtc(self) -> bool {
        self != TimecodeSends::Ltc
    }

    pub fn ltc(self) -> bool {
        self != TimecodeSends::Mtc
    }

    pub fn label(self) -> &'static str {
        match self {
            TimecodeSends::Mtc => "MIDI Time Code",
            TimecodeSends::Ltc => "LTC (sound)",
            TimecodeSends::Both => "Both",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WaitCue {
    pub duration: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

impl TextAlign {
    pub const ALL: [TextAlign; 3] = [TextAlign::Left, TextAlign::Center, TextAlign::Right];
    pub fn label(self) -> &'static str {
        match self {
            TextAlign::Left => "Left",
            TextAlign::Center => "Centre",
            TextAlign::Right => "Right",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextVAlign {
    Top,
    Middle,
    #[default]
    Bottom,
}

impl TextVAlign {
    pub const ALL: [TextVAlign; 3] = [TextVAlign::Top, TextVAlign::Middle, TextVAlign::Bottom];
    pub fn label(self) -> &'static str {
        match self {
            TextVAlign::Top => "Top",
            TextVAlign::Middle => "Middle",
            TextVAlign::Bottom => "Bottom",
        }
    }
}

/// Text drawn over an output, such as a title or surtitle. It plays like an
/// image cue (its `media` holds the output, layer, transition, fades and
/// hold time), with the picture made from the text instead of a file.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TextCue {
    pub text: String,
    /// Font size as a fraction of the output's height.
    pub size: f32,
    /// Straight (not premultiplied) RGBA.
    pub color: [u8; 4],
    pub align: TextAlign,
    /// Where the block of text sits on the output (before any geometry).
    pub valign: TextVAlign,
    /// Width available to the text before it wraps, as a fraction of the output's width.
    pub width: f32,
    /// A dark shadow behind the letters, so they read over video.
    pub shadow: bool,
    /// Bold: the font's bold face, or the letters thickened where it has
    /// none (NewQ's own font is a light weight and has none).
    #[serde(default)]
    pub bold: bool,
    /// Italic: the font's italic face, or the letters slanted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// The font: a family on this computer or in the font file (`media.file`).
    #[serde(
        default,
        skip_serializing_if = "TextFont::is_default",
        deserialize_with = "compat::lenient"
    )]
    pub font: TextFont,
    /// Words styled apart from the rest (bold, italic, colour, size), by
    /// character. A clock or timer has none: it is all in the cue's style.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "compat::lenient_vec"
    )]
    pub spans: Vec<TextSpan>,
    /// A line round the letters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "compat::lenient"
    )]
    pub outline: Option<TextOutline>,
    /// Room added between letters, as a fraction of the size.
    #[serde(default, skip_serializing_if = "text_style::is_zero")]
    pub letter_spacing: f32,
    /// Lines' spacing as a multiple of the font's own (1: as before).
    #[serde(
        default = "text_style::one",
        skip_serializing_if = "text_style::is_one"
    )]
    pub line_spacing: f32,
    /// A box filled behind the words.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "compat::lenient"
    )]
    pub background: Option<TextBox>,
    /// Where the words come from: typed in, or the time of day or a timer
    /// that the text shows as it runs. See `live_text`.
    #[serde(default, skip_serializing_if = "TextSource::is_static")]
    pub source: TextSource,
    pub media: MediaCue,
}

/// The solid shapes a shape cue can draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShapeKind {
    #[default]
    Square,
    Rectangle,
    Circle,
    Oval,
    Star,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 5] = [
        ShapeKind::Square,
        ShapeKind::Rectangle,
        ShapeKind::Circle,
        ShapeKind::Oval,
        ShapeKind::Star,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ShapeKind::Square => "Square",
            ShapeKind::Rectangle => "Rectangle",
            ShapeKind::Circle => "Circle",
            ShapeKind::Oval => "Oval",
            ShapeKind::Star => "Star",
        }
    }

    /// Whether the shape has a width of its own. A square, circle or star is as
    /// wide as it is tall.
    pub fn has_width(self) -> bool {
        matches!(self, ShapeKind::Rectangle | ShapeKind::Oval)
    }
}

fn default_star_points() -> u8 {
    5
}

fn is_five(p: &u8) -> bool {
    *p == 5
}

/// A solid shape drawn on an output: a square, rectangle, circle, oval or
/// star in a colour. It plays like an image cue (its `media` holds the
/// output, layer, transition, fades and hold time, and its geometry moves
/// and scales it), with the picture drawn instead of read from a file.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ShapeCue {
    pub shape: ShapeKind,
    /// Straight (not premultiplied) RGBA.
    pub color: [u8; 4],
    /// Width as a fraction of the output's height (a rectangle or oval).
    pub width: f32,
    /// Height as a fraction of the output's height (also the size of a square,
    /// circle or star).
    pub height: f32,
    /// How many points a star has.
    #[serde(default = "default_star_points", skip_serializing_if = "is_five")]
    pub points: u8,
    pub media: MediaCue,
}

impl ShapeCue {
    pub fn new(output: Option<OutputId>) -> ShapeCue {
        let mut media = MediaCue::new(PathBuf::new(), output);
        media.fit = Fit::Stretch;
        media.fade_in = 0.5;
        media.fade_out = 0.5;
        ShapeCue {
            shape: ShapeKind::Square,
            color: [255, 255, 255, 255],
            width: 0.6,
            height: 0.4,
            points: 5,
            media,
        }
    }
}

/// What a text cue shows. A live source replaces `{time}` in the cue's text
/// with the time (or is the whole text when there is no `{time}`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum TextSource {
    #[default]
    Static,
    /// The time of day on this computer.
    Clock { hour24: bool, seconds: bool },
    /// A speaker timer: counts `total` seconds down (turning amber at `warn`
    /// seconds left and red at zero, then counting the overrun), or up.
    Timer { total: f64, up: bool, warn: f64 },
}

impl TextSource {
    pub fn is_static(&self) -> bool {
        matches!(self, TextSource::Static)
    }
    pub fn is_live(&self) -> bool {
        !self.is_static()
    }
}

impl TextCue {
    pub fn new(output: Option<OutputId>) -> TextCue {
        let mut media = MediaCue::new(PathBuf::new(), output);
        media.fit = Fit::Stretch;
        media.fade_in = 0.5;
        media.fade_out = 0.5;
        TextCue {
            text: "Text".into(),
            size: 0.07,
            color: [255, 255, 255, 255],
            align: TextAlign::Center,
            valign: TextVAlign::Bottom,
            width: 0.9,
            shadow: true,
            bold: false,
            italic: false,
            font: TextFont::default(),
            spans: Vec::new(),
            outline: None,
            letter_spacing: 0.0,
            line_spacing: 1.0,
            background: None,
            source: TextSource::Static,
            media,
        }
    }

    /// A clock: the time of day, large and centred.
    pub fn clock(output: Option<OutputId>) -> TextCue {
        let mut t = TextCue::new(output);
        t.text = crate::live_text::PLACEHOLDER.into();
        t.source = TextSource::Clock {
            hour24: true,
            seconds: false,
        };
        t.size = 0.2;
        t.valign = TextVAlign::Middle;
        t
    }

    /// A ten minute countdown for a speaker, amber for the last minute.
    pub fn timer(output: Option<OutputId>) -> TextCue {
        let mut t = TextCue::clock(output);
        t.source = TextSource::Timer {
            total: 600.0,
            up: false,
            warn: 60.0,
        };
        t
    }
}

/// A cue that sends a message out when it fires: OSC to another program or
/// desk, or MIDI to a device. It takes no time; Continue works as for a Stop cue.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SendCue {
    pub target: SendTarget,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SendTarget {
    Osc(OscOut),
    Midi(MidiOut),
    /// Power, shutter or input of a projector, over PJLink.
    Projector(ProjectorOut),
    /// Bytes to any device on the network, over TCP or UDP.
    Network(NetworkOut),
    /// A program run on this computer (only if this computer allows it).
    Script(ScriptOut),
}

impl Default for SendTarget {
    fn default() -> Self {
        SendTarget::Osc(OscOut::default())
    }
}

/// A command for a projector that speaks PJLink (class 1, TCP port 4352).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectorOut {
    pub host: String,
    pub port: u16,
    /// The PJLink password, if the projector has one. It is kept in the show
    /// file as typed.
    #[serde(default)]
    pub password: String,
    pub action: ProjectorAction,
}

impl Default for ProjectorOut {
    fn default() -> Self {
        ProjectorOut {
            host: "192.168.0.100".into(),
            port: 4352,
            password: String::new(),
            action: ProjectorAction::PowerOn,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProjectorAction {
    PowerOn,
    PowerOff,
    /// Close the shutter: mute the picture (the lamp stays on).
    ShutterClosed,
    ShutterOpen,
    /// Select an input: PJLink's two digits, the kind (1 RGB, 2 video, 3
    /// digital, 4 storage, 5 network) then its number.
    Input(u8),
}

impl ProjectorAction {
    pub fn label(self) -> String {
        match self {
            ProjectorAction::PowerOn => "Power on".into(),
            ProjectorAction::PowerOff => "Power off".into(),
            ProjectorAction::ShutterClosed => "Shutter closed".into(),
            ProjectorAction::ShutterOpen => "Shutter open".into(),
            ProjectorAction::Input(code) => format!("Input {}", input_name(code)),
        }
    }
}

/// An input as PJLink numbers it: "HDMI/DVI 1" for 31.
pub fn input_name(code: u8) -> String {
    let kind = match code / 10 {
        1 => "RGB",
        2 => "Video",
        3 => "Digital",
        4 => "Storage",
        5 => "Network",
        _ => "?",
    };
    format!("{kind} {}", code % 10)
}

/// A program to run: its path or name and its arguments, as typed (quotes group
/// words; there is no shell, so no pipes or wildcards).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScriptOut {
    pub command: String,
    #[serde(default)]
    pub args: String,
}

/// Bytes sent to a host and port, as typed with escapes (see `output::unescape`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetworkOut {
    pub host: String,
    pub port: u16,
    /// TCP (connect, send, close) or, when false, UDP (one packet).
    pub tcp: bool,
    pub payload: String,
}

impl Default for NetworkOut {
    fn default() -> Self {
        NetworkOut {
            host: "192.168.0.100".into(),
            port: 23,
            tcp: true,
            payload: String::new(),
        }
    }
}

/// An OSC message to a UDP address.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OscOut {
    /// An address or a name; an address avoids a name lookup.
    pub host: String,
    pub port: u16,
    pub address: String,
    /// Arguments separated by spaces: whole numbers, decimals, or text (in
    /// double quotes if it has spaces).
    #[serde(default)]
    pub args: String,
}

impl Default for OscOut {
    fn default() -> Self {
        OscOut {
            host: "127.0.0.1".into(),
            port: 53000,
            address: "/go".into(),
            args: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MscCommand {
    Go,
    Stop,
    Resume,
    Load,
    AllOff,
    Reset,
}

impl MscCommand {
    pub fn label(self) -> &'static str {
        match self {
            MscCommand::Go => "GO",
            MscCommand::Stop => "STOP",
            MscCommand::Resume => "RESUME",
            MscCommand::Load => "LOAD",
            MscCommand::AllOff => "ALL OFF",
            MscCommand::Reset => "RESET",
        }
    }
    /// Whether the command takes a cue number.
    pub fn takes_cue(self) -> bool {
        !matches!(
            self,
            MscCommand::Resume | MscCommand::AllOff | MscCommand::Reset
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MidiKind {
    NoteOn,
    NoteOff,
    ControlChange,
    ProgramChange,
    /// MIDI Show Control, which lighting and sound desks understand.
    ShowControl(MscCommand),
}

impl MidiKind {
    pub const ALL: [MidiKind; 10] = [
        MidiKind::NoteOn,
        MidiKind::NoteOff,
        MidiKind::ControlChange,
        MidiKind::ProgramChange,
        MidiKind::ShowControl(MscCommand::Go),
        MidiKind::ShowControl(MscCommand::Stop),
        MidiKind::ShowControl(MscCommand::Resume),
        MidiKind::ShowControl(MscCommand::Load),
        MidiKind::ShowControl(MscCommand::AllOff),
        MidiKind::ShowControl(MscCommand::Reset),
    ];
    pub fn label(self) -> String {
        match self {
            MidiKind::NoteOn => "Note on".into(),
            MidiKind::NoteOff => "Note off".into(),
            MidiKind::ControlChange => "Control change".into(),
            MidiKind::ProgramChange => "Program change".into(),
            MidiKind::ShowControl(c) => format!("Show Control {}", c.label()),
        }
    }
}

/// A MIDI message to an output port.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MidiOut {
    /// The output's name; None until one is chosen.
    pub port: Option<String>,
    pub kind: MidiKind,
    /// Channel 0 to 15 (shown as 1 to 16).
    pub channel: u8,
    /// Note, controller or program number (0 to 127).
    pub data1: u8,
    /// Velocity or controller value (0 to 127).
    pub data2: u8,
    /// The cue number for Show Control; empty for the desk's next cue.
    #[serde(default)]
    pub cue: String,
}

impl Default for MidiOut {
    fn default() -> Self {
        MidiOut {
            port: None,
            kind: MidiKind::NoteOn,
            channel: 0,
            data1: 60,
            data2: 100,
            cue: String::new(),
        }
    }
}

/// The device name that stands for NewQ's built-in moving test picture, so a
/// camera cue can be tried without a camera.
pub const TEST_PATTERN_DEVICE: &str = "NewQ test pattern";

/// How a camera or capture card is asked to send its picture. Many capture
/// cards offer their top modes (4K at 60 frames a second, say) in only some
/// formats, so the one to ask for can matter; `Auto` leaves it to the system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureFormat {
    #[default]
    Auto,
    Nv12,
    Yuy2,
    Uyvy,
    Mjpeg,
    H264,
}

impl CaptureFormat {
    pub const ALL: [CaptureFormat; 6] = [
        CaptureFormat::Auto,
        CaptureFormat::Nv12,
        CaptureFormat::Yuy2,
        CaptureFormat::Uyvy,
        CaptureFormat::Mjpeg,
        CaptureFormat::H264,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CaptureFormat::Auto => "Automatic",
            CaptureFormat::Nv12 => "NV12",
            CaptureFormat::Yuy2 => "YUY2 (YUYV)",
            CaptureFormat::Uyvy => "UYVY",
            CaptureFormat::Mjpeg => "Motion-JPEG",
            CaptureFormat::H264 => "H.264",
        }
    }

    /// FFmpeg's name for a raw pixel format, for the formats that are one.
    pub fn pixel_format(self) -> Option<&'static str> {
        match self {
            CaptureFormat::Nv12 => Some("nv12"),
            CaptureFormat::Yuy2 => Some("yuyv422"),
            CaptureFormat::Uyvy => Some("uyvy422"),
            _ => None,
        }
    }

    /// FFmpeg's name for a compressed format, for the formats that are one.
    pub fn codec(self) -> Option<&'static str> {
        match self {
            CaptureFormat::Mjpeg => Some("mjpeg"),
            CaptureFormat::H264 => Some("h264"),
            _ => None,
        }
    }

    fn is_auto(&self) -> bool {
        *self == CaptureFormat::Auto
    }
}

/// A live picture from a camera or capture card, shown as a layer. It has the
/// same output, layer, geometry and transition settings as a video cue.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraCue {
    /// The device as the operating system names it (see `media::camera`);
    /// `TEST_PATTERN_DEVICE` for the test picture, empty if none is chosen.
    pub device: String,
    /// The mode asked of the device. It must be one the device supports.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The format asked of the device (a capture card's 4K modes may need a
    /// particular one). Older shows have none: automatic.
    #[serde(default, skip_serializing_if = "CaptureFormat::is_auto")]
    pub format: CaptureFormat,
    /// A device that is asked for its mode by name rather than by size and
    /// rate (a Blackmagic card's `Hp60`, 1080p60) is asked with this code;
    /// empty lets the device detect what it is given.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode_code: String,
    /// Play the source's sound with its picture, routed, levelled and faded
    /// by `media` as any cue's sound is: an NDI source's, a Blackmagic card's
    /// embedded sound, or for a camera that has none of its own the audio
    /// input `sound_input` (`media::live_sound`). Off in older shows.
    #[serde(default, skip_serializing_if = "is_false")]
    pub sound: bool,
    /// For a camera whose sound comes in on an audio input of this computer:
    /// the input by name; None is the system's default input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound_input: Option<String>,
    /// That input's first channel, counting from 0 (it and the next are the
    /// left and the right).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sound_channel: u16,
    /// Where, when and how it shows. `end` is how long it runs (None = until stopped).
    pub media: MediaCue,
}

/// Sound from an audio input (a Dante Virtual Soundcard, a mixer, a line
/// input) played live on one of the show's audio outputs. Routing, volume,
/// fades and a time to run for are the shared media settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveAudioCue {
    /// The input device by its name; None is the system's default input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// The first input channel, counting from 0: it is the left, the next the
    /// right (the same again if there is no next).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub input_channel: u16,
    /// `end` is how long it runs (None = until stopped).
    pub media: MediaCue,
}

impl Default for LiveAudioCue {
    fn default() -> Self {
        LiveAudioCue {
            device: None,
            input_channel: 0,
            media: MediaCue::new(PathBuf::new(), None),
        }
    }
}

impl CameraCue {
    pub fn new(output: Option<OutputId>) -> CameraCue {
        let mut media = MediaCue::new_visual(PathBuf::new(), output);
        media.fit = Fit::Contain;
        CameraCue {
            device: String::new(),
            width: 1280,
            height: 720,
            fps: 30,
            format: CaptureFormat::Auto,
            mode_code: String::new(),
            sound: false,
            sound_input: None,
            sound_channel: 0,
            media,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GroupMode {
    /// Every child is fired when the group is; a child's pre-wait is its
    /// offset from the start of the group.
    #[default]
    Timeline,
    /// The children play one after another: each is fired when the one
    /// before it has finished. `GroupCue::looping` starts it again after the
    /// last; `GroupCue::shuffle` plays them in a new order each pass.
    Playlist,
    /// The first child is fired and the playhead goes into the group, onto
    /// the child after it: each GO then fires the next child, as QLab's
    /// "Start first child and enter into group".
    Enter,
    /// One child, picked at random each time the group is fired
    /// (`GroupCue::no_repeat`: none again until all have played).
    Random,
    /// One a newer NewQ wrote, kept as it was written (`show::compat`). The
    /// group is never played here (its children still can be, each on its
    /// own): this NewQ won't play it as a different mode.
    #[serde(untagged)]
    Other(Kept),
}

impl GroupMode {
    pub const ALL: [GroupMode; 4] = [
        GroupMode::Timeline,
        GroupMode::Playlist,
        GroupMode::Enter,
        GroupMode::Random,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GroupMode::Timeline => "Start all together",
            GroupMode::Playlist => "Play in order",
            GroupMode::Enter => "Start first and enter",
            GroupMode::Random => "Start one at random",
            GroupMode::Other(_) => "A newer NewQ's (not played here)",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            GroupMode::Timeline => {
                "Every child starts with the group; a child's pre-wait is its offset from the start."
            }
            GroupMode::Playlist => {
                "Each child starts when the one before it finishes (after its own pre-wait)."
            }
            GroupMode::Enter => {
                "GO starts the first child and the playhead goes into the group: each GO then \
                 starts the next child."
            }
            GroupMode::Random => {
                "Each time the group is started, one of its children starts, picked at random."
            }
            GroupMode::Other(_) => {
                "A mode a newer NewQ made. This NewQ doesn't play the group; its children can \
                 still be started on their own."
            }
        }
    }

    /// One child after another (a playlist, or the one a random group picked):
    /// the group fires the next when the one before has finished.
    pub fn in_turn(self) -> bool {
        matches!(self, GroupMode::Playlist | GroupMode::Random)
    }

    /// The number QLab's OSC `/cue/{id}/mode` has for it (QLab 5's OSC
    /// dictionary: 1 start first and enter, 3 timeline, 4 start random, 6
    /// playlist). None for one this NewQ doesn't know.
    pub fn qlab_number(self) -> Option<u8> {
        match self {
            GroupMode::Enter => Some(1),
            GroupMode::Timeline => Some(3),
            GroupMode::Random => Some(4),
            GroupMode::Playlist => Some(6),
            GroupMode::Other(_) => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct GroupCue {
    #[serde(default)]
    pub mode: GroupMode,
    /// Hide the children in the cue list.
    #[serde(default)]
    pub collapsed: bool,
    /// A slide show: a group of images that crossfade one into the next. The
    /// group's children are timed from these settings (and each slide's own,
    /// if it has them); see `Show::relay_slides`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slides: Option<SlideShow>,
    /// A "start all together" group's timeline settings (markers, tracks, the
    /// rules made in the editor). None while they are the defaults (see
    /// `timeline::model::settle`), so an untouched group is written as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<TimelineSettings>,
    /// A "play in order" group: after the last child it starts again from
    /// the first, until it is stopped. (Not a slide show's.)
    #[serde(default, rename = "loop", skip_serializing_if = "std::ops::Not::not")]
    pub looping: bool,
    /// A "play in order" group: the children in a new order each time it
    /// starts (and each pass of a loop), never the same child twice in a row
    /// across a pass's join. (Not a slide show's.)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shuffle: bool,
    /// A random group: no child is picked again until every child has been.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_repeat: bool,
    /// What a later NewQ wrote in a group that this one doesn't know (a new
    /// mode's settings), kept as it was and written back; nothing when empty.
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl GroupCue {
    /// It goes round after its last child (a playlist that isn't a slide show).
    pub fn loops(&self) -> bool {
        self.looping && self.mode == GroupMode::Playlist && self.slides.is_none()
    }

    /// Its children in a new order each pass (a playlist that isn't a slide show).
    pub fn shuffles(&self) -> bool {
        self.shuffle && self.mode == GroupMode::Playlist && self.slides.is_none()
    }

    /// It draws from the engine's random state (`engine/draws.rs`), which the
    /// show network shares.
    pub fn draws(&self) -> bool {
        self.mode == GroupMode::Random || self.shuffles()
    }
}

/// What starts the next slide of a slide show.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Advance {
    /// By itself, after each slide's duration.
    #[default]
    Automatic,
    /// When GO (or the remote's forward button) is pressed; back goes to the
    /// slide before. A speaker's presentation.
    OnGo,
}

impl Advance {
    fn is_automatic(&self) -> bool {
        *self == Advance::Automatic
    }
}

/// What every slide in a slide show gets unless it has its own.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct SlideShow {
    /// Seconds each slide takes to fade in over the one before.
    pub fade: f64,
    /// Seconds each slide is shown in full, between its fade and the next.
    pub duration: f64,
    /// What starts the next slide. (With `OnGo` the durations aren't used.)
    #[serde(default, skip_serializing_if = "Advance::is_automatic")]
    pub advance: Advance,
}

impl Default for SlideShow {
    fn default() -> Self {
        SlideShow {
            fade: 1.0,
            duration: 5.0,
            advance: Advance::Automatic,
        }
    }
}

impl Show {
    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn cue(&self, id: CueId) -> Option<&Cue> {
        self.cues.iter().find(|c| c.id == id)
    }

    #[cfg(test)]
    pub fn cue_mut(&mut self, id: CueId) -> Option<&mut Cue> {
        self.cues.iter_mut().find(|c| c.id == id)
    }

    pub fn cue_index(&self, id: CueId) -> Option<usize> {
        self.cues.iter().position(|c| c.id == id)
    }

    pub fn output(&self, id: OutputId) -> Option<&OutputConfig> {
        self.outputs.iter().find(|o| o.id == id)
    }

    /// Next unused integer cue number, following the highest numeric one.
    pub fn next_cue_number(&self) -> String {
        let max = self
            .cues
            .iter()
            .filter_map(|c| c.number.trim().parse::<f64>().ok())
            // "inf" and "1e30" parse, and `as i64` would saturate and then
            // overflow on the + 1.
            .filter(|v| v.is_finite() && *v < 1e15)
            .fold(0.0_f64, f64::max);
        format!("{}", max.floor() as i64 + 1)
    }

    /// The display an output is on: itself, or for a sub display the display
    /// it is an area of.
    pub fn display_of<'a>(&'a self, o: &'a OutputConfig) -> Option<&'a OutputConfig> {
        match o.within {
            None => Some(o),
            Some(d) => self
                .outputs
                .iter()
                .find(|x| x.id == d && x.within.is_none()),
        }
    }

    /// Add a display, not assigned to a monitor yet.
    pub fn add_display(&mut self) -> OutputId {
        let id = OutputId(self.alloc_id());
        let n = self.outputs.iter().filter(|o| !o.is_sub_display()).count() + 1;
        self.outputs
            .push(OutputConfig::new(id, format!("Display {n}")));
        id
    }

    /// Add a display meant as a canvas (mapping plan 4.3): no monitor, a
    /// picture of its own size (1920 × 1080 to start with), named "Canvas N".
    /// It is a canvas once a screen of the 3D stage shows it (`is_canvas`).
    pub fn add_canvas(&mut self) -> OutputId {
        let id = OutputId(self.alloc_id());
        let n = (1..)
            .find(|n| {
                let name = format!("Canvas {n}");
                !self.outputs.iter().any(|o| o.name == name)
            })
            .unwrap_or(1);
        let mut o = OutputConfig::new(id, format!("Canvas {n}"));
        o.monitor = None;
        o.picture = Some((1920, 1080));
        self.outputs.push(o);
        id
    }

    /// Give screen `surface` a new canvas to show, the size of the picture it
    /// showed (or 1920 × 1080): the way out when its display is to become a
    /// mapped projector's. The canvas's id.
    pub fn new_canvas_for(&mut self, surface: crate::stage3d::SurfaceId) -> Option<OutputId> {
        let was = self.stage3d.surface(surface)?.feed.output();
        let size = was.and_then(|o| self.output(o)).and_then(|o| o.picture);
        let id = self.add_canvas();
        if let Some(size) = size
            && let Some(o) = self.outputs.iter_mut().find(|o| o.id == id)
        {
            o.picture = Some(size);
        }
        let feed = crate::stage3d::Feed::whole_picture(self, id);
        if let Some(s) = self.stage3d.surface_mut(surface) {
            s.feed = feed;
        }
        Some(id)
    }

    /// Set up two projectors that share one wide picture: a display for the
    /// picture (a `width` wide `height` tall one, `overlap` of a projector's
    /// width of it shown by both), and a display for each projector showing
    /// its half, fading out where they overlap. Returns the picture's display
    /// and the left and right projector's. They still need monitors.
    pub fn add_blended_pair(
        &mut self,
        width: u32,
        height: u32,
        overlap: f32,
    ) -> (OutputId, OutputId, OutputId) {
        let overlap_px = (width as f32 * overlap).round().max(0.0);
        let total = (2 * width) as f32 - overlap_px;
        let share = width as f32 / total;
        let picture = self.add_display();
        let left = self.add_display();
        let right = self.add_display();
        let set = |show: &mut Show, id: OutputId, name: &str, f: &dyn Fn(&mut OutputConfig)| {
            if let Some(o) = show.outputs.iter_mut().find(|o| o.id == id) {
                o.name = name.to_string();
                f(o);
            }
        };
        set(self, picture, "Wide picture", &|o| {
            o.picture = Some((total as u32, height));
        });
        set(self, left, "Left projector", &|o| {
            o.part_of = Some(PartOf {
                display: picture,
                area: [0.0, 0.0, share, 1.0],
            });
            o.blend.right = overlap;
        });
        set(self, right, "Right projector", &|o| {
            o.part_of = Some(PartOf {
                display: picture,
                area: [1.0 - share, 0.0, share, 1.0],
            });
            o.blend.left = overlap;
        });
        (picture, left, right)
    }

    /// The part of another display's picture that display `id` shows, if it
    /// shows one: only a display can be shown from, not a sub display, and not
    /// one that itself shows part of another (nor itself).
    pub fn part_of(&self, id: OutputId) -> Option<PartOf> {
        let part = self.output(id)?.part_of?;
        let source = self.output(part.display)?;
        (part.display != id && !source.is_sub_display() && source.part_of.is_none()).then_some(part)
    }

    /// The precision display `id` is composited at (`deep.rs`): its own, or
    /// for a sub display its display's.
    pub fn precision_of(&self, id: OutputId) -> Precision {
        let Some(o) = self.output(id) else {
            return Precision::Eight;
        };
        match o.within.and_then(|w| self.output(w)) {
            Some(parent) => parent.precision,
            None => o.precision,
        }
    }

    /// The dynamic range display `id`'s window sends (`deep.rs`): its own,
    /// or for a sub display its display's; HDR only at 16 bits, a newer
    /// NewQ's value as SDR.
    pub fn range_of(&self, id: OutputId) -> DynamicRange {
        let Some(o) = self.output(id) else {
            return DynamicRange::Sdr;
        };
        let o = o.within.and_then(|w| self.output(w)).unwrap_or(o);
        if o.precision.is_deep() && o.range.is_hdr() {
            o.range
        } else {
            DynamicRange::Sdr
        }
    }

    /// The SDR white display `id` is sent at in HDR, in nits (its display's,
    /// for a sub display), within `SDR_WHITE_RANGE`.
    pub fn sdr_white_of(&self, id: OutputId) -> f32 {
        let Some(o) = self.output(id) else {
            return SDR_WHITE;
        };
        let o = o.within.and_then(|w| self.output(w)).unwrap_or(o);
        sdr_white_nits(o.sdr_white)
    }

    /// Whether display `id`'s own picture is drawn by a 16-bit window: the
    /// display itself (a sub display's display) when it has a monitor, or a
    /// display with a monitor that shows part of its picture. (Not counting
    /// the 3D stage's feeds: `decodes_deep`.) A display that shows the stage
    /// gets a 16-bit target for it by this (`app.rs`).
    pub fn drawn_deep(&self, id: OutputId) -> bool {
        let Some(o) = self.output(id) else {
            return false;
        };
        let top = o.within.and_then(|w| self.output(w)).unwrap_or(o);
        let deep = |d: &OutputConfig| self.precision_of(d.id).is_deep();
        (top.monitor.is_some() && deep(top))
            || self.outputs.iter().any(|d| {
                d.monitor.is_some()
                    && d.part_of.as_ref().is_some_and(|p| p.display == top.id)
                    && deep(d)
            })
    }

    /// Whether what is sent to display `id` is composited by a 16-bit
    /// display's window, so a source of more than 8 bits is worth decoding
    /// deep (`deep.rs`): the display itself (a sub display's display) when
    /// it has a monitor, or a display that shows part of its picture, or
    /// (0.38) a display whose picture a screen of the 3D stage shows while a
    /// 16-bit display with a monitor shows the stage (its feed is then drawn
    /// at 16 bits, `stage_render::FeedJob::deep`). Otherwise a display with
    /// no monitor (a canvas, a preview) is not, whatever its own setting:
    /// nothing composites a preview at 16.
    pub fn decodes_deep(&self, id: OutputId) -> bool {
        let Some(o) = self.output(id) else {
            return false;
        };
        let top = o.within.and_then(|w| self.output(w)).unwrap_or(o);
        let deep = |d: &OutputConfig| self.precision_of(d.id).is_deep();
        self.drawn_deep(id)
            || (self.stage3d.surfaces.iter().filter(|s| s.visible).any(|s| {
                s.feed
                    .output()
                    .is_some_and(|f| self.whole_picture(f) == top.id)
            }) && self
                .outputs
                .iter()
                .any(|d| d.monitor.is_some() && deep(d) && self.shows_stage(d.id)))
    }

    /// The MPCDI file display `id` uses in place of its own corner pin, mesh
    /// and edge blend, if it uses one: on, with a file and a region, a
    /// display (not a sub display) and not a mapped projector's (the 3D
    /// stage decides where that one's picture goes).
    pub fn mpcdi_of(&self, id: OutputId) -> Option<&MpcdiRef> {
        let o = self.output(id)?;
        let m = o.mpcdi.as_ref().filter(|m| m.in_use())?;
        (!o.is_sub_display() && self.mapped_projector(id).is_none()).then_some(m)
    }

    /// The displays' MPCDI files (on or off), each once, in the displays'
    /// order: the show's files as a cue's are (the manifest, the Media
    /// manager).
    /// The computers of a show network the show gives a display or a sound
    /// output to (a backup expects to hear them: `net::failover`).
    pub fn named_computers(&self) -> Vec<crate::net::node::NodeId> {
        let mut v: Vec<_> = self
            .outputs
            .iter()
            .filter_map(|o| o.computer)
            .chain(
                self.audio_outputs
                    .iter()
                    .flat_map(|a| a.computers.iter().copied()),
            )
            .collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn mpcdi_paths(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for m in self.outputs.iter().filter_map(|o| o.mpcdi.as_ref()) {
            if !m.path.as_os_str().is_empty() && !out.contains(&m.path) {
                out.push(m.path.clone());
            }
        }
        out
    }

    /// Every display's MPCDI file, to be pointed elsewhere (made relative
    /// or absolute, relinked).
    pub fn mpcdi_paths_mut(&mut self) -> impl Iterator<Item = &mut PathBuf> {
        self.outputs
            .iter_mut()
            .filter_map(|o| o.mpcdi.as_mut().map(|m| &mut m.path))
    }

    /// Whether any display shows part of display `id`'s picture.
    pub fn is_shared(&self, id: OutputId) -> bool {
        self.outputs
            .iter()
            .any(|o| o.part_of.is_some_and(|p| p.display == id) && self.part_of(o.id).is_some())
    }

    /// Put right what a hand-edited show file may hold: shared pictures that
    /// don't make sense, widths and sizes out of range.
    fn sanitize_blending(&mut self) {
        let valid: Vec<(OutputId, bool)> = self
            .outputs
            .iter()
            .map(|o| (o.id, self.part_of(o.id).is_some()))
            .collect();
        for o in &mut self.outputs {
            if o.part_of.is_some() && !valid.iter().any(|(id, ok)| *id == o.id && *ok) {
                o.part_of = None;
            }
            if let Some(p) = &mut o.part_of {
                let [x, y, w, h] = p.area;
                if ![x, y, w, h].iter().all(|v| v.is_finite()) || w <= 0.0 || h <= 0.0 {
                    p.area = [0.0, 0.0, 1.0, 1.0];
                }
            }
            o.blend = o.blend.clamped();
            o.stream = o.stream.as_ref().map(StreamOut::clamped);
            if let Some((w, h)) = &mut o.picture {
                (*w, *h) = ((*w).clamp(1, 16_384), (*h).clamp(1, 16_384));
            }
        }
    }

    /// Add a sub display on `display`: the left half of it, then the right
    /// half, then a centred area.
    pub fn add_sub_display(&mut self, display: OutputId) -> OutputId {
        let id = OutputId(self.alloc_id());
        let siblings = self
            .outputs
            .iter()
            .filter(|o| o.within == Some(display))
            .count();
        let area = match siblings {
            0 => Corners::rect(0.0, 0.0, 0.5, 1.0),
            1 => Corners::rect(0.5, 0.0, 0.5, 1.0),
            _ => Corners::rect(0.25, 0.25, 0.5, 0.5),
        };
        let n = self.outputs.iter().filter(|o| o.is_sub_display()).count() + 1;
        let mut o = OutputConfig::new(id, format!("Sub display {n}"));
        o.within = Some(display);
        o.area = area;
        self.outputs.push(o);
        id
    }

    /// Remove a display or sub display (and a display's sub displays). Cues
    /// that were sent to what went are sent to the first display left.
    pub fn remove_output(&mut self, id: OutputId) {
        // The multiview's tiles that showed it (or one of its sub displays) are empty.
        if let Some(layout) = &mut self.multiview {
            for o in &self.outputs {
                if o.id == id || o.within == Some(id) {
                    layout.forget(o.id);
                }
            }
        }
        self.outputs.retain(|o| o.id != id && o.within != Some(id));
        // What showed part of a display that has gone shows its own picture.
        for o in &mut self.outputs {
            if o.part_of.is_some_and(|p| p.display == id) {
                o.part_of = None;
            }
        }
        // Nor does a screen of the 3D stage show it (or a sub display of it).
        self.forget_missing_feeds();
        let fallback = self.outputs.first().map(|o| o.id);
        let gone =
            |out: Option<OutputId>| out.is_some_and(|o| self.outputs.iter().all(|x| x.id != o));
        let retarget: Vec<CueId> = self
            .cues
            .iter()
            .filter(|c| {
                c.kind.cue_type() != CueType::Audio
                    && c.kind.media().is_some_and(|m| gone(m.output))
            })
            .map(|c| c.id)
            .collect();
        for c in &mut self.cues {
            if let Some(m) = c.kind.media_mut() {
                if retarget.contains(&c.id) {
                    m.output = fallback;
                }
                // Nor is it on the display that has gone, or twice on its home.
                let known = |o: &OutputId| self.outputs.iter().any(|x| x.id == *o);
                let home = m.output;
                m.also_on.retain(|o| known(o) && Some(*o) != home);
            }
        }
    }

    /// Whether some output is waiting for a monitor to be picked for it (see
    /// `assign_automatic_displays`).
    pub fn needs_automatic_assignment(&self) -> bool {
        self.outputs.iter().any(|o| o.needs_monitor)
    }

    /// Give each output of an older show that was "automatic" a monitor, once:
    /// the first one the main window isn't on, as it used to pick, which is
    /// then its monitor for good. Returns what it did, for the log.
    pub fn assign_automatic_displays(
        &mut self,
        monitors: &[MonitorKey],
        control: Option<usize>,
    ) -> Vec<String> {
        let mut notes = Vec::new();
        let mut claimed: std::collections::HashSet<usize> = self
            .outputs
            .iter()
            .filter(|o| !o.is_sub_display() && o.computer.is_none())
            .filter_map(
                |o| match display_state(o.monitor.as_ref(), o.twins, monitors, control) {
                    DisplayState::Connected(i) | DisplayState::OnMainWindowDisplay(i) => Some(i),
                    _ => None,
                },
            )
            .collect();
        for o in &mut self.outputs {
            if !std::mem::take(&mut o.needs_monitor) {
                continue;
            }
            let free = (0..monitors.len()).find(|m| Some(*m) != control && !claimed.contains(m));
            match free {
                Some(m) => {
                    claimed.insert(m);
                    o.twins = twins_of(monitors, m);
                    notes.push(format!("{} is on {}", o.name, monitors[m].identity));
                    o.monitor = Some(monitors[m].reference(m));
                }
                None => notes.push(format!(
                    "{} stays in the main window (no other display)",
                    o.name
                )),
            }
        }
        notes
    }

    /// A display assigned to a monitor before hardware ids were known learns its
    /// monitor's, once it is connected, so that it is found by them from now on.
    /// Returns what it learned, for the log.
    pub fn learn_hardware_ids(
        &mut self,
        monitors: &[MonitorKey],
        control: Option<usize>,
    ) -> Vec<String> {
        let mut notes = Vec::new();
        // (A display on another computer is that computer's monitor, not one of these.)
        for o in self
            .outputs
            .iter_mut()
            .filter(|o| o.within.is_none() && o.computer.is_none())
        {
            let state = display_state(o.monitor.as_ref(), o.twins, monitors, control);
            let (DisplayState::Connected(i) | DisplayState::OnMainWindowDisplay(i)) = state else {
                continue;
            };
            if let Some(r) = &mut o.monitor
                && r.hardware.is_none()
                && let Some(h) = &monitors[i].hardware
            {
                r.hardware = Some(h.clone());
                r.name = monitors[i].identity.clone();
                o.twins = twins_of(monitors, i);
                notes.push(format!("{} is monitor {}", o.name, monitors[i].identity));
            }
        }
        notes
    }

    /// A display of the show for `monitor`, made if there isn't one.
    fn display_for(&mut self, name: String, monitor: Option<DisplayRef>, twins: u32) -> OutputId {
        let id = OutputId(self.alloc_id());
        let mut o = OutputConfig::new(id, name);
        o.monitor = monitor;
        o.twins = twins;
        self.outputs.push(o);
        id
    }

    /// Fold what shows from before displays and outputs were one thing
    /// recorded into displays and sub displays. Outputs become displays (or
    /// sub displays, if they were on one) with the same ids, so cues keep
    /// pointing at them; a second output that shared a display becomes a
    /// sub display covering all of it.
    pub(crate) fn migrate_legacy(&mut self) {
        if self.version >= 2 {
            return;
        }
        self.version = 2;
        let slots = std::mem::take(&mut self.legacy_displays);
        let subs = std::mem::take(&mut self.legacy_sub_displays);
        // The display that stands for each older display, and the output
        // that took over each older sub display.
        let mut slot_display: HashMap<u64, OutputId> = HashMap::new();
        let mut sub_output: HashMap<u64, OutputId> = HashMap::new();
        let mut on_subs: Vec<(usize, u64)> = Vec::new();
        for i in 0..self.outputs.len() {
            let o = &mut self.outputs[i];
            // What such an old file has that isn't read (`fullscreen`) is
            // retired, never a later NewQ's: not kept.
            o.extra.clear();
            let placement = match (o.placement.take(), o.display.take()) {
                (Some(p), _) => p,
                (None, Some(d)) => LegacyPlacement::Display(d),
                (None, None) => LegacyPlacement::Auto,
            };
            let id = o.id;
            match placement {
                LegacyPlacement::Display(r) => o.monitor = Some(r),
                LegacyPlacement::MainWindow => {}
                LegacyPlacement::Auto => o.needs_monitor = true,
                LegacyPlacement::Slot(s) => match slot_display.get(&s) {
                    Some(&first) => o.within = Some(first),
                    None => {
                        if let Some(sl) = slots.iter().find(|x| x.id == s) {
                            o.monitor = sl.monitor.clone();
                            o.twins = sl.twins;
                        }
                        slot_display.insert(s, id);
                    }
                },
                LegacyPlacement::SubDisplay(v) => on_subs.push((i, v)),
            }
        }
        // The display an older sub display was part of.
        let mut parent_of = |show: &mut Show, sub: &LegacySubDisplay| -> OutputId {
            if let Some(s) = sub.display {
                if let Some(&d) = slot_display.get(&s) {
                    return d;
                }
                let sl = slots.iter().find(|x| x.id == s);
                let d = show.display_for(
                    sl.map_or("Display".to_string(), |x| x.name.clone()),
                    sl.and_then(|x| x.monitor.clone()),
                    sl.map_or(1, |x| x.twins),
                );
                slot_display.insert(s, d);
                return d;
            }
            if !is_unnamed(&sub.parent) {
                let found = show
                    .outputs
                    .iter()
                    .find(|o| !o.is_sub_display() && o.monitor.as_ref() == Some(&sub.parent));
                if let Some(o) = found {
                    return o.id;
                }
                return show.display_for(sub.parent.name.clone(), Some(sub.parent.clone()), 1);
            }
            show.display_for("Display".into(), None, 1)
        };
        for (i, v) in on_subs {
            let Some(sub) = subs.iter().find(|x| x.id == v) else {
                // Its sub display was removed: only the preview shows it.
                continue;
            };
            let parent = parent_of(self, sub);
            let id = self.outputs[i].id;
            self.outputs[i].within = Some(parent);
            self.outputs[i].area = sub.area;
            sub_output.entry(v).or_insert(id);
        }
        // Sub displays nothing was on still exist.
        for sub in &subs {
            if sub_output.contains_key(&sub.id) {
                continue;
            }
            let parent = parent_of(self, sub);
            let id = OutputId(self.alloc_id());
            let mut o = OutputConfig::new(id, sub.name.clone());
            o.within = Some(parent);
            o.area = sub.area;
            self.outputs.push(o);
        }
        // Displays nothing was on still exist, with their monitors.
        for sl in &slots {
            if let std::collections::hash_map::Entry::Vacant(e) = slot_display.entry(sl.id) {
                e.insert(self.display_for(sl.name.clone(), sl.monitor.clone(), sl.twins));
            }
        }
    }

    /// Milliseconds sound is held back on an audio output (None = the first,
    /// which is the default): the show's own plus the output's.
    pub fn audio_delay_ms(&self, output: Option<AudioOutputId>) -> u32 {
        let own = output
            .and_then(|id| self.audio_outputs.iter().find(|o| o.id == id))
            .or_else(|| self.audio_outputs.first())
            .map_or(0, |o| o.delay_ms);
        (self.sync.audio_ms + own).min(MAX_DELAY_MS)
    }

    /// Milliseconds pictures are held back on a video output.
    pub fn video_delay_ms(&self, output: Option<OutputId>) -> u32 {
        let own = output
            .and_then(|id| self.outputs.iter().find(|o| o.id == id))
            .map_or(0, |o| o.delay_ms);
        (self.sync.video_ms + own).min(MAX_DELAY_MS)
    }

    pub fn add_audio_output(&mut self) -> AudioOutputId {
        let id = AudioOutputId(self.alloc_id());
        let n = self.audio_outputs.len() + 1;
        self.audio_outputs.push(AudioOutputConfig {
            id,
            name: format!("Audio {n}"),
            device: None,
            delay_ms: 0,
            computers: Vec::new(),
            devices_on: BTreeMap::new(),
            processing: Processing::default(),
            speakers: Vec::new(),
        });
        id
    }

    /// Remove an audio output; cues that used it go back to the default.
    pub fn remove_audio_output(&mut self, id: AudioOutputId) {
        self.audio_outputs.retain(|o| o.id != id);
        for c in &mut self.cues {
            if let Some(m) = c.kind.media_mut()
                && m.audio_output == Some(id)
            {
                m.audio_output = None;
            }
        }
        for b in &mut self.audio_buses {
            if b.output == Some(id) {
                b.output = None;
            }
        }
    }

    /// Build a new cue of the given type, inserting sensible defaults
    /// based on the cue that precedes `insert_at`, with the settings of its
    /// kind's template if the show has one (`show::props`).
    pub fn make_cue(&mut self, ty: CueType, file: Option<PathBuf>, insert_at: usize) -> Cue {
        let mut cue = self.plain_cue(ty, file, insert_at);
        self.apply_template(&mut cue);
        cue
    }

    /// A new cue as NewQ makes it, without the show's template.
    pub fn plain_cue(&mut self, ty: CueType, file: Option<PathBuf>, insert_at: usize) -> Cue {
        let id = CueId(self.alloc_id());
        let number = self.next_cue_number();
        let default_output = self.outputs.first().map(|o| o.id);
        let previous_media = self.cues[..insert_at.min(self.cues.len())]
            .iter()
            .rev()
            .find(|c| c.kind.media().is_some())
            .map(|c| c.id);
        let file_name = file
            .as_ref()
            .and_then(|f| f.file_stem())
            .map(|s| s.to_string_lossy().into_owned());
        let (name, kind) = match ty {
            CueType::Video => (
                file_name.unwrap_or_else(|| "Video".into()),
                CueKind::Video(MediaCue::new_visual(
                    file.unwrap_or_default(),
                    default_output,
                )),
            ),
            CueType::Image => (
                file_name.unwrap_or_else(|| "Image".into()),
                CueKind::Image(MediaCue::new_visual(
                    file.unwrap_or_default(),
                    default_output,
                )),
            ),
            CueType::Audio => (
                file_name.unwrap_or_else(|| "Audio".into()),
                CueKind::Audio(MediaCue::new(file.unwrap_or_default(), None)),
            ),
            CueType::Fade => (
                "Fade out".into(),
                CueKind::Fade(FadeCue {
                    target: previous_media,
                    duration: 3.0,
                    curve: Curve::SCurve,
                    opacity: Some(0.0),
                    volume_db: Some(MIN_DB),
                    stop_target: true,
                    geometry: GeometryTarget::default(),
                    matrix: Vec::new(),
                    shader: BTreeMap::new(),
                    bus: None,
                    place: PlaceTarget::default(),
                }),
            ),
            CueType::Stop => (
                "Stop all".into(),
                CueKind::Stop(StopCue {
                    target: None,
                    fade: 0.0,
                    use_own_fade: true,
                }),
            ),
            // (No list offers to make an Unknown cue: asked for one, a wait.)
            CueType::Wait | CueType::Unknown => {
                ("Wait".into(), CueKind::Wait(WaitCue { duration: 5.0 }))
            }
            CueType::Group => ("Group".into(), CueKind::Group(GroupCue::default())),
            CueType::Text => ("Text".into(), CueKind::Text(TextCue::new(default_output))),
            CueType::Shape => (
                "Shape".into(),
                CueKind::Shape(ShapeCue::new(default_output)),
            ),
            CueType::Shader => (
                "Shader".into(),
                CueKind::Shader(ShaderCue::new(default_output)),
            ),
            CueType::Clock => (
                "Clock".into(),
                CueKind::Text(TextCue::clock(default_output)),
            ),
            CueType::Timecode => ("Timecode".into(), CueKind::Timecode(TimecodeCue::default())),
            CueType::Screen => (
                "Move a screen".into(),
                CueKind::Screen(ScreenCue {
                    screen: self.stage3d.surfaces.first().map(|s| s.id),
                    duration: 5.0,
                    ..ScreenCue::default()
                }),
            ),
            CueType::Timer => (
                "Speaker timer".into(),
                CueKind::Text(TextCue::timer(default_output)),
            ),
            CueType::Camera => (
                "Camera".into(),
                CueKind::Camera(CameraCue::new(default_output)),
            ),
            CueType::Send => ("Send".into(), CueKind::Send(SendCue::default())),
            CueType::LiveAudio => (
                "Live audio".into(),
                CueKind::LiveAudio(LiveAudioCue::default()),
            ),
            CueType::Control => (
                ControlAction::default().label().into(),
                CueKind::Control(ControlCue::default()),
            ),
        };
        Cue {
            id,
            number,
            name,
            notes: String::new(),
            pre_wait: 0.0,
            continue_mode: ContinueMode::DoNotContinue,
            armed: true,
            parent: None,
            hotkey: None,
            midi_note: None,
            cart: false,
            timecode: None,
            clock: None,
            color: None,
            flagged: false,
            list: 0,
            kind,
            variants: None,
            extra: serde_json::Map::new(),
        }
    }

    /// The cue a key fires.
    pub fn cue_for_hotkey(&self, key: &str) -> Option<CueId> {
        self.cues
            .iter()
            .find(|c| c.hotkey.as_deref() == Some(key))
            .map(|c| c.id)
    }

    /// The cue a MIDI note fires.
    pub fn cue_for_note(&self, note: u8) -> Option<CueId> {
        self.cues
            .iter()
            .find(|c| c.midi_note == Some(note))
            .map(|c| c.id)
    }

    /// Give a cue a hotkey (or take it away). A key fires one cue, so any
    /// other cue that had it loses it.
    pub fn set_hotkey(&mut self, id: CueId, key: Option<String>) {
        if key.is_some() {
            for c in &mut self.cues {
                if c.hotkey == key {
                    c.hotkey = None;
                }
            }
        }
        if let Some(c) = self.cues.iter_mut().find(|c| c.id == id) {
            c.hotkey = key;
        }
    }

    /// Give a cue a MIDI note (or take it away), taking it from any other cue.
    pub fn set_midi_note(&mut self, id: CueId, note: Option<u8>) {
        if note.is_some() {
            for c in &mut self.cues {
                if c.midi_note == note {
                    c.midi_note = None;
                }
            }
        }
        if let Some(c) = self.cues.iter_mut().find(|c| c.id == id) {
            c.midi_note = note;
        }
    }

    pub fn load(path: &Path) -> anyhow::Result<Show> {
        let text = std::fs::read_to_string(path)?;
        let mut show: Show = serde_json::from_str(&text)?;
        let base = path.parent().unwrap_or(Path::new("."));
        for cue in &mut show.cues {
            if let Some(m) = cue.kind.media_mut()
                && std::mem::take(&mut m.crossfade)
            {
                m.transition = Transition::Crossfade;
            }
            if let Some(m) = cue.kind.media_mut()
                && m.file.is_relative()
                && !m.file.as_os_str().is_empty()
            {
                m.file = base.join(&m.file);
            }
            if let Some(m) = cue.kind.media_mut() {
                for e in &mut m.effects {
                    e.sanitize();
                }
                m.rate.sanitize(1.0);
                m.motion.sanitize();
            }
        }
        // A template's numbers, as a cue's, and its file (a text template's
        // font; no other template keeps one) beside the show as a cue's is.
        for t in &mut show.templates {
            if let Some(m) = t.kind.media_mut()
                && m.file.is_relative()
                && !m.file.as_os_str().is_empty()
            {
                m.file = base.join(&m.file);
            }
            if let Some(m) = t.kind.media_mut() {
                for e in &mut m.effects {
                    e.sanitize();
                }
                m.rate.sanitize(1.0);
                m.motion.sanitize();
            }
        }
        if let Some(v) = &mut show.stage3d.venue
            && v.path.is_relative()
            && !v.path.as_os_str().is_empty()
        {
            v.path = base.join(&v.path);
        }
        // Model screens' files, as the venue's.
        for p in show.stage3d.model_paths_mut() {
            if p.is_relative() && !p.as_os_str().is_empty() {
                *p = base.join(&*p);
            }
        }
        // Displays' MPCDI files, as a cue's.
        for p in show.mpcdi_paths_mut() {
            if p.is_relative() && !p.as_os_str().is_empty() {
                *p = base.join(&*p);
            }
        }
        // Cues' and templates' mask files, as a cue's file.
        for p in show.mask_paths_mut() {
            if p.is_relative() {
                *p = base.join(&*p);
            }
        }
        // Cues' alternative files (`show::variants`), as a cue's file.
        for p in show.variant_paths_mut() {
            if p.is_relative() {
                *p = base.join(&*p);
            }
        }
        show.sanitize_variants();
        show.normalize_groups();
        show.normalize_lists();
        show.relay_slides();
        // A mesh that doesn't make sense (a hand-edited file) is dropped, not
        // trusted with the picture.
        for o in &mut show.outputs {
            if o.mesh.as_ref().is_some_and(|m| !m.is_valid()) {
                o.mesh = None;
            }
        }
        show.sanitize_blending();
        show.sanitize_stage();
        show.forget_missing_feeds();
        // Guard against hand-edited files with stale counters.
        let max_id = show
            .cues
            .iter()
            .chain(&show.templates)
            .map(|c| c.id.0)
            .chain(show.outputs.iter().map(|o| o.id.0))
            .chain(show.audio_outputs.iter().map(|o| o.id.0))
            .chain(show.stage3d.surfaces.iter().map(|s| s.id.0))
            .chain(show.stage3d.projectors.iter().map(|p| p.id.0))
            .max()
            .unwrap_or(0);
        show.next_id = show.next_id.max(max_id + 1);
        show.number_projectors();
        show.migrate_legacy();
        Ok(show)
    }

    /// Save with media paths made relative to the show file where possible,
    /// so a show folder can be moved between machines.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let base = path.parent().unwrap_or(Path::new("."));
        let mut copy = self.clone();
        for cue in copy.cues.iter_mut().chain(&mut copy.templates) {
            if let Some(m) = cue.kind.media_mut()
                && let Ok(rel) = m.file.strip_prefix(base)
            {
                m.file = rel.to_path_buf();
            }
        }
        if let Some(v) = &mut copy.stage3d.venue
            && let Ok(rel) = v.path.strip_prefix(base)
        {
            v.path = rel.to_path_buf();
        }
        for p in copy.stage3d.model_paths_mut() {
            if let Ok(rel) = p.strip_prefix(base) {
                *p = rel.to_path_buf();
            }
        }
        for p in copy.mpcdi_paths_mut() {
            if let Ok(rel) = p.strip_prefix(base) {
                *p = rel.to_path_buf();
            }
        }
        for p in copy.mask_paths_mut() {
            if let Ok(rel) = p.strip_prefix(base) {
                *p = rel.to_path_buf();
            }
        }
        for p in copy.variant_paths_mut() {
            if let Ok(rel) = p.strip_prefix(base) {
                *p = rel.to_path_buf();
            }
        }
        // Every file says which NewQ wrote it (see `saved_with`).
        copy.saved_with = Some(THIS_NEWQ.to_string());
        let text = serde_json::to_string_pretty(&copy)?;
        // Write beside the file and rename over it, so a crash mid-write
        // can't leave a half-written show.
        let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
        tmp_name.push(".tmp");
        let tmp = path.with_file_name(tmp_name);
        let written = (|| {
            use std::io::Write;
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(text.as_bytes())?;
            // On the disk before it replaces the old show: a power cut just
            // after the rename can't leave an empty file where the show was.
            file.sync_all()
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(())
    }
}

// ----- Groups ---------------------------------------------------------------
//
// Cues are one flat list. A group is followed directly by its children (cues
// whose `parent` is the group), and groups don't nest; together they form a
// "block" that moves, duplicates and deletes as a unit.

/// Where a new cue goes, and which group it joins.
pub struct Slot {
    pub at: usize,
    pub parent: Option<CueId>,
    /// The cue list it goes in.
    pub list: u32,
}

impl Show {
    /// The ids of the cue lists, in the order they are listed: the main
    /// list, 0, first.
    pub fn list_ids(&self) -> Vec<u32> {
        std::iter::once(0)
            .chain(self.lists.iter().map(|l| l.id))
            .collect()
    }

    pub fn list_name(&self, id: u32) -> String {
        if id == 0 {
            self.main_list_name.clone().unwrap_or_else(|| "Main".into())
        } else {
            self.lists
                .iter()
                .find(|l| l.id == id)
                .map_or_else(|| "?".into(), |l| l.name.clone())
        }
    }

    pub fn has_list(&self, id: u32) -> bool {
        id == 0 || self.lists.iter().any(|l| l.id == id)
    }

    /// Where list `id` comes in the order of lists.
    fn list_order(&self, id: u32) -> usize {
        if id == 0 {
            0
        } else {
            self.lists
                .iter()
                .position(|l| l.id == id)
                .map_or(0, |p| p + 1)
        }
    }

    /// The places in `cues` of the cues of list `id` (empty, at the right
    /// place, if there are none).
    pub fn list_range(&self, id: u32) -> std::ops::Range<usize> {
        let order = self.list_order(id);
        let before = self
            .cues
            .iter()
            .filter(|c| self.list_order(c.list) < order)
            .count();
        let inside = self.cues.iter().filter(|c| c.list == id).count();
        before..before + inside
    }

    /// Where a cue added at the end of list `id` goes.
    pub fn list_end(&self, id: u32) -> usize {
        self.list_range(id).end
    }

    /// Add a cue list, named `name`. Returns its id.
    pub fn add_list(&mut self, name: &str) -> u32 {
        let id = self.lists.iter().map(|l| l.id).max().unwrap_or(0) + 1;
        self.lists.push(CueList {
            id,
            name: name.to_string(),
            timeline: None,
        });
        id
    }

    /// Remove a list and its cues. The main list can't be removed. Returns
    /// the ids of the cues removed.
    pub fn remove_list(&mut self, id: u32) -> Vec<CueId> {
        if id == 0 || !self.has_list(id) {
            return Vec::new();
        }
        let gone: Vec<CueId> = self
            .cues
            .iter()
            .filter(|c| c.list == id)
            .map(|c| c.id)
            .collect();
        self.cues.retain(|c| c.list != id);
        self.lists.retain(|l| l.id != id);
        // What aimed at the list's timeline, or at a clip of it, no longer does.
        let removed: std::collections::HashSet<CueId> = gone.iter().copied().collect();
        for c in &mut self.cues {
            if let CueKind::Control(ctl) = &mut c.kind {
                ctl.remap_timeline(
                    &|t| (!removed.contains(&t)).then_some(t),
                    &|l| l != id,
                    true,
                );
            }
        }
        gone
    }

    /// Move the cue at `idx` (a group with its children) to the end of list
    /// `list`. Returns where it is now.
    pub fn move_to_list(&mut self, idx: usize, list: u32) -> Option<usize> {
        if !self.has_list(list) {
            return None;
        }
        let top = self.top_index(idx);
        if self.cues[top].list == list {
            return None;
        }
        let end = self.block_end(top);
        let mut block: Vec<Cue> = self.cues.drain(top..end).collect();
        for c in &mut block {
            c.list = list;
        }
        let at = self.list_end(list);
        for (n, c) in block.into_iter().enumerate() {
            self.cues.insert(at + n, c);
        }
        Some(at)
    }

    /// Repair the lists of a loaded show: a cue is in a list that exists, a
    /// group's children are in its list, and the cues of a list are together
    /// in the order of the lists.
    pub fn normalize_lists(&mut self) {
        let known: std::collections::HashSet<u32> = self.list_ids().into_iter().collect();
        let mut group_list = None;
        for c in &mut self.cues {
            if !known.contains(&c.list) {
                c.list = 0;
            }
            match c.parent {
                None => group_list = Some(c.list),
                Some(_) => {
                    if let Some(l) = group_list {
                        c.list = l;
                    }
                }
            }
        }
        // Stable, so the cues of a list stay as they were, groups with their children.
        let orders: Vec<usize> = self.cues.iter().map(|c| self.list_order(c.list)).collect();
        if orders.windows(2).any(|w| w[0] > w[1]) {
            let mut keyed: Vec<(usize, Cue)> =
                orders.into_iter().zip(self.cues.drain(..)).collect();
            keyed.sort_by_key(|(o, _)| *o);
            self.cues = keyed.into_iter().map(|(_, c)| c).collect();
        }
    }

    pub fn is_group(&self, idx: usize) -> bool {
        matches!(self.cues[idx].kind, CueKind::Group(_))
    }

    /// Index of the top-level cue that `idx` belongs to: its group, or itself.
    pub fn top_index(&self, idx: usize) -> usize {
        self.cues[idx]
            .parent
            .and_then(|p| self.cue_index(p))
            .unwrap_or(idx)
    }

    /// The top-level cue `id` belongs to: its group, or itself.
    pub fn top_id(&self, id: CueId) -> CueId {
        self.cue_index(id)
            .map_or(id, |i| self.cues[self.top_index(i)].id)
    }

    /// One past the last cue of the block starting at top-level cue `idx`.
    pub fn block_end(&self, idx: usize) -> usize {
        let id = self.cues[idx].id;
        let mut end = idx + 1;
        // A group's children, or those a cue this NewQ can't read keeps (a
        // newer NewQ's kind of group): no other cue has any.
        while end < self.cues.len() && self.cues[end].parent == Some(id) {
            end += 1;
        }
        end
    }

    /// The top-level cue after the block containing `idx`.
    pub fn next_top(&self, idx: usize) -> Option<usize> {
        let end = self.block_end(self.top_index(idx));
        (end < self.cues.len() && self.cues[end].list == self.cues[idx].list).then_some(end)
    }

    /// Whether the cue at `idx` will run: it and its group are armed.
    pub fn is_armed(&self, idx: usize) -> bool {
        self.cues[idx].armed
            && self.cues[idx]
                .parent
                .and_then(|p| self.cue(p))
                .is_none_or(|g| g.armed)
    }

    /// The first top-level cue at or after `idx` (or after the block holding
    /// it) that is armed.
    pub fn armed_top_from(&self, idx: usize) -> Option<usize> {
        let mut i = self.top_index(idx);
        loop {
            if self.cues[i].armed {
                return Some(i);
            }
            i = self.next_top(i)?;
        }
    }

    /// The next armed top-level cue after the block containing `idx`.
    pub fn next_armed_top(&self, idx: usize) -> Option<usize> {
        self.next_top(idx).and_then(|n| self.armed_top_from(n))
    }

    /// The "start first and enter" group the cue at `idx` is a child of: GO
    /// can be on it (the playhead goes into such a group).
    pub fn entered_group(&self, idx: usize) -> Option<usize> {
        let g = self.cue_index(self.cues[idx].parent?)?;
        matches!(&self.cues[g].kind, CueKind::Group(gc) if gc.mode == GroupMode::Enter).then_some(g)
    }

    /// The cue GO fires with the playhead at `idx`: inside a "start first and
    /// enter" group, the first armed child from there (none left: the armed
    /// cue after the group); else the first armed top-level cue from there.
    pub fn go_from(&self, idx: usize) -> Option<usize> {
        let Some(g) = self.entered_group(idx) else {
            return self.armed_top_from(idx);
        };
        if self.cues[g].armed {
            let end = self.block_end(g);
            if let Some(i) = (idx..end).find(|&i| self.cues[i].armed) {
                return Some(i);
            }
        }
        self.next_armed_top(g)
    }

    /// The cue after the one at `idx` in the order GO goes through the list:
    /// inside a "start first and enter" group the next armed child (after the
    /// last, the armed cue after the group), and otherwise the next armed
    /// top-level cue. A cue's continue fires this one too (`Engine::fire_next`).
    pub fn next_go(&self, idx: usize) -> Option<usize> {
        if let Some(g) = self.entered_group(idx) {
            let end = self.block_end(g);
            return ((idx + 1)..end)
                .find(|&i| self.cues[i].armed)
                .or_else(|| self.next_armed_top(g));
        }
        self.next_armed_top(idx)
    }

    /// Where the playhead goes for cue `id` (picked, moved, its group
    /// changed): the cue itself when it is a child of a "start first and
    /// enter" group (GO goes through those), else the top-level cue it is in.
    pub fn playhead_for(&self, id: CueId) -> CueId {
        match self.cue_index(id) {
            Some(i) if self.entered_group(i).is_some() => id,
            _ => self.top_id(id),
        }
    }

    /// Whether the playhead can stand on the cue at `idx`: a top-level cue,
    /// or a child of a "start first and enter" group.
    pub fn playhead_stop(&self, idx: usize) -> bool {
        self.cues[idx].parent.is_none() || self.entered_group(idx).is_some()
    }

    /// The playhead's next (or previous) place from `idx` in its list, as
    /// Next and Previous move it: over whole groups, through the children of
    /// a "start first and enter" one. None from nothing forwards; from nothing
    /// back, the last place of the list's end.
    pub fn playhead_step(&self, idx: Option<usize>, forward: bool) -> Option<usize> {
        let stop = |i: usize| self.playhead_stop(i);
        match (idx, forward) {
            (Some(i), true) => {
                let list = self.cues[i].list;
                ((i + 1)..self.cues.len())
                    .take_while(|&j| self.cues[j].list == list)
                    .find(|&j| stop(j))
            }
            (Some(i), false) => {
                let list = self.cues[i].list;
                (0..i)
                    .rev()
                    .take_while(|&j| self.cues[j].list == list)
                    .find(|&j| stop(j))
            }
            (None, false) => (0..self.cues.len()).rev().find(|&j| stop(j)),
            (None, true) => None,
        }
    }

    /// Whether the cue at `idx` is a "start first and enter" group at the top
    /// of its list. Its own continue is never followed (it is kept in the
    /// file): firing it fires its first child, whose continue is.
    pub fn is_enter_group(&self, idx: usize) -> bool {
        self.cues[idx].parent.is_none()
            && matches!(&self.cues[idx].kind, CueKind::Group(g) if g.mode == GroupMode::Enter)
    }

    /// The last cue firing the one at `idx` starts through continues: along
    /// `next_go` while each continues, into a "start first and enter" group
    /// through its first child (its own continue is not followed). GO puts
    /// the playhead on the `next_go` of it.
    pub fn chain_end(&self, idx: usize) -> usize {
        let mut e = idx;
        while let Some(n) = self.chain_next(e) {
            e = n;
        }
        e
    }

    /// The cue firing the one at `idx` starts next through its continue
    /// (`chain_end`'s step): a "start first and enter" group's first armed
    /// child, else `next_go` when it continues.
    pub fn chain_next(&self, idx: usize) -> Option<usize> {
        if self.is_enter_group(idx) {
            let end = self.block_end(idx);
            return ((idx + 1)..end).find(|&i| self.cues[i].armed);
        }
        if self.cues[idx].continue_mode.continues() {
            return self.next_go(idx);
        }
        None
    }

    /// The cues firing the one at `idx` starts, in order (it first), as GO
    /// and continues go (`chain_next`): what is got ready ahead of a GO.
    pub fn go_chain(&self, idx: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(idx), move |&i| self.chain_next(i))
    }

    /// A group's children that will run, in order.
    pub fn armed_children(&self, group: CueId) -> Vec<&Cue> {
        self.children(group).iter().filter(|c| c.armed).collect()
    }

    /// A group's children, in order.
    pub fn children(&self, group: CueId) -> &[Cue] {
        match self.cue_index(group) {
            Some(i) if self.is_group(i) => &self.cues[i + 1..self.block_end(i)],
            _ => &[],
        }
    }

    /// `id` and, for a group, its children.
    pub fn with_children(&self, id: CueId) -> Vec<CueId> {
        std::iter::once(id)
            .chain(self.children(id).iter().map(|c| c.id))
            .collect()
    }

    /// Shown in the cue list (not inside a collapsed group).
    pub fn is_visible(&self, idx: usize) -> bool {
        self.cues[idx]
            .parent
            .and_then(|p| self.cue(p))
            .is_none_or(|g| !matches!(&g.kind, CueKind::Group(g) if g.collapsed))
    }

    /// The indices of the cues shown in the cue list, in order, found in one
    /// pass (`is_visible` for each cue looks its group up by id, which for a
    /// long list is a search per cue).
    pub fn visible_indices(&self) -> Vec<usize> {
        let collapsed: std::collections::HashSet<CueId> = self
            .cues
            .iter()
            .filter(|c| matches!(&c.kind, CueKind::Group(g) if g.collapsed))
            .map(|c| c.id)
            .collect();
        self.cues
            .iter()
            .enumerate()
            .filter(|(_, c)| c.parent.is_none_or(|p| !collapsed.contains(&p)))
            .map(|(i, _)| i)
            .collect()
    }

    /// The visible cue `d` rows (+1/-1) from `idx`, if any.
    pub fn step_visible(&self, idx: usize, d: i32) -> Option<usize> {
        let mut i = idx as i32;
        loop {
            i += d.signum();
            if i < 0
                || i as usize >= self.cues.len()
                || self.cues[i as usize].list != self.cues[idx].list
            {
                return None;
            }
            if self.is_visible(i as usize) {
                return Some(i as usize);
            }
        }
    }

    /// Repair the group structure of a loaded show: children must follow
    /// their group directly, and only groups have children.
    pub fn normalize_groups(&mut self) {
        for i in 0..self.cues.len() {
            let Some(p) = self.cues[i].parent else {
                continue;
            };
            let follows_parent = i > 0
                && (self.cues[i - 1].id == p || self.cues[i - 1].parent == Some(p))
                && self
                    .cue(p)
                    // A cue this NewQ can't read keeps what a newer NewQ put
                    // in it (a group of a kind it doesn't know): its children
                    // stay its own, never fired by GO here, and saved so.
                    .is_some_and(|g| matches!(g.kind, CueKind::Group(_) | CueKind::Unknown(_)));
            if !follows_parent || matches!(self.cues[i].kind, CueKind::Group(_)) {
                self.cues[i].parent = None;
            }
        }
    }

    /// Where a new cue goes when `selected` is selected: after a child, as a
    /// sibling; into a selected group, at the end of it; otherwise after the cue.
    pub fn insert_slot(&self, selected: Option<CueId>, new_is_group: bool, list: u32) -> Slot {
        let selected = selected
            .and_then(|id| self.cue_index(id))
            .filter(|&i| self.cues[i].list == list);
        let Some(i) = selected else {
            return Slot {
                at: self.list_end(list),
                parent: None,
                list,
            };
        };
        if let Some(p) = self.cues[i].parent {
            return Slot {
                at: if new_is_group {
                    self.block_end(self.top_index(i))
                } else {
                    i + 1
                },
                parent: if new_is_group { None } else { Some(p) },
                list,
            };
        }
        if self.is_group(i) && !new_is_group {
            return Slot {
                at: self.block_end(i),
                parent: Some(self.cues[i].id),
                list,
            };
        }
        Slot {
            at: self.block_end(i),
            parent: None,
            list,
        }
    }

    /// Insert a cue made by `make_cue` into `slot`.
    pub fn insert_cue(&mut self, slot: Slot, mut cue: Cue) {
        cue.parent = slot.parent;
        cue.list = slot.list;
        self.cues.insert(slot.at.min(self.cues.len()), cue);
    }

    /// Give the cues numbers in order: 1, 2, 3 down the list, and a group's
    /// children 3.1, 3.2 inside group 3. Returns how many numbers changed.
    pub fn renumber(&mut self) -> usize {
        let mut changed = 0;
        let (mut top, mut child) = (0u32, 0u32);
        let mut group = String::new();
        let mut list = 0;
        for c in &mut self.cues {
            // Each list is numbered from 1.
            if c.list != list {
                list = c.list;
                top = 0;
                child = 0;
            }
            let number = if c.parent.is_some() {
                child += 1;
                format!("{group}.{child}")
            } else {
                top += 1;
                child = 0;
                group = top.to_string();
                group.clone()
            };
            if c.number != number {
                c.number = number;
                changed += 1;
            }
        }
        changed
    }

    /// The flagged cue after `after` in list `list`, in the order of the
    /// list (a group's children too, folded away or not), going round from
    /// the top past the last; the first flagged one when `after` is None or
    /// not in that list. None when the list has none flagged but `after`.
    pub fn next_flagged(&self, after: Option<CueId>, list: u32) -> Option<CueId> {
        let in_list: Vec<&Cue> = self.cues.iter().filter(|c| c.list == list).collect();
        let start = after
            .and_then(|a| in_list.iter().position(|c| c.id == a))
            .map_or(0, |i| i + 1);
        (0..in_list.len())
            .map(|k| in_list[(start + k) % in_list.len()])
            .find(|c| c.flagged && Some(c.id) != after)
            .map(|c| c.id)
    }

    /// Take every flag off; how many there were.
    pub fn clear_flags(&mut self) -> usize {
        let mut n = 0;
        for c in self.cues.iter_mut().filter(|c| c.flagged) {
            c.flagged = false;
            n += 1;
        }
        n
    }

    /// The cues that answer a search for `query` (lower case), in order, wherever
    /// they are (folded away or not), and a group that has one of its children
    /// among them.
    pub fn matching_indices(&self, query: &str) -> Vec<usize> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.cues.len() {
            if self.is_group(i) {
                let end = self.block_end(i);
                let children: Vec<usize> = (i + 1..end)
                    .filter(|&k| self.cue_matches(k, query))
                    .collect();
                if self.cue_matches(i, query) || !children.is_empty() {
                    out.push(i);
                    out.extend(children);
                }
                i = end;
            } else {
                if self.cue_matches(i, query) {
                    out.push(i);
                }
                i += 1;
            }
        }
        out
    }

    /// Whether the cue at `idx` answers a search for `query` (lower case): its
    /// number, name, notes, what kind of cue it is or its file's name.
    pub fn cue_matches(&self, idx: usize, query: &str) -> bool {
        let c = &self.cues[idx];
        let has = |text: &str| text.to_lowercase().contains(query);
        has(&c.number)
            || has(&c.name)
            || has(&c.notes)
            || has(c.kind.cue_type().label())
            || c.color.is_some_and(|k| has(k.label()))
            || (c.flagged && query.chars().count() >= 3 && FLAGGED_WORD.starts_with(query))
            || c.kind
                .file_media()
                .and_then(|m| m.file.file_name())
                .is_some_and(|f| has(&f.to_string_lossy()))
    }

    /// Copy the cue at `idx` (a group is copied with its children) just after
    /// the original. Returns the copy's id.
    pub fn duplicate(&mut self, idx: usize) -> CueId {
        let (range, at) = if self.is_group(idx) {
            (idx..self.block_end(idx), self.block_end(idx))
        } else {
            (idx..idx + 1, idx + 1)
        };
        let mut copies: Vec<Cue> = self.cues[range].to_vec();
        let old_group = copies[0].id;
        let mut new_group = None;
        let first_number: i64 = self.next_cue_number().parse().unwrap_or(1);
        let mut renamed: HashMap<CueId, CueId> = HashMap::new();
        for (n, c) in copies.iter_mut().enumerate() {
            let old = c.id;
            c.id = CueId(self.alloc_id());
            renamed.insert(old, c.id);
            c.number = (first_number + n as i64).to_string();
            // A key or note fires one cue: the copy doesn't take it over.
            c.hotkey = None;
            c.midi_note = None;
            if n == 0 && matches!(c.kind, CueKind::Group(_)) {
                new_group = Some(c.id);
            } else if c.parent == Some(old_group)
                && let Some(g) = new_group
            {
                c.parent = Some(g);
            }
        }
        // A copied group's cues aim at the copy and its clips: a fade, stop or
        // control cue's target (a clip's Pause cue), and a timeline cue's
        // timeline, point and clips. A cue copied alone keeps its aim.
        for c in &mut copies {
            if let Some(target) = c.kind.target_mut()
                && let Some(n) = target.and_then(|t| renamed.get(&t))
            {
                *target = Some(*n);
            }
            if let CueKind::Control(ctl) = &mut c.kind {
                ctl.remap_timeline(
                    &|t| Some(renamed.get(&t).copied().unwrap_or(t)),
                    &|_| true,
                    true,
                );
            }
        }
        let first = copies[0].id;
        for (n, c) in copies.into_iter().enumerate() {
            self.cues.insert(at + n, c);
        }
        first
    }

    /// The cues to copy for `ids`: each one, a group with its children, in the
    /// order of the show (a child whose group is copied too isn't added again).
    pub fn copy_cues(&self, ids: &[CueId]) -> Vec<Cue> {
        let mut out: Vec<Cue> = Vec::new();
        let mut i = 0;
        while i < self.cues.len() {
            let c = &self.cues[i];
            let end = self.block_end(i);
            let group_picked = ids.contains(&c.id);
            if group_picked && self.is_group(i) {
                out.extend_from_slice(&self.cues[i..end]);
                i = end;
                continue;
            }
            if group_picked {
                out.push(c.clone());
            }
            i += 1;
        }
        out
    }

    /// Put copies of `cues` (from `copy_cues`, of this show or another) in the
    /// list `list`, where a new cue goes when `selected` is selected (see
    /// `insert_slot`): they get new ids and numbers, and a hotkey or note is
    /// left off as with a duplicate. A display or audio output this show
    /// doesn't have is replaced by its first (or the default).
    ///
    /// A fade, stop or control cue that aims at one of the cues pasted aims at
    /// its copy. One that aims at another cue keeps its aim when the cues are
    /// from this show (`same_show`) and loses it when they are from another,
    /// where the numbers mean other cues. With `keep_ids` (what was cut is being
    /// put back) the cues keep their ids if nothing else has them, so what aimed
    /// at them still does.
    ///
    /// Returns the ids of the cues pasted (a group, not its children).
    pub fn paste_cues(
        &mut self,
        cues: &[Cue],
        selected: Option<CueId>,
        list: u32,
        same_show: bool,
        keep_ids: bool,
    ) -> Vec<CueId> {
        // A group is followed by its children; a child on its own pastes as a cue.
        let mut blocks: Vec<Vec<Cue>> = Vec::new();
        for c in cues {
            match (c.parent, blocks.last_mut()) {
                (Some(p), Some(b)) if b[0].id == p && matches!(b[0].kind, CueKind::Group(_)) => {
                    b.push(c.clone())
                }
                _ => blocks.push(vec![c.clone()]),
            }
        }
        let Some(first) = blocks.first() else {
            return Vec::new();
        };
        let slot = self.insert_slot(selected, matches!(first[0].kind, CueKind::Group(_)), list);
        let (at, mut parent) = (slot.at.min(self.cues.len()), slot.parent);
        // Where a group goes when the cues start inside a group: after that group.
        let after_group = parent
            .and_then(|g| self.cue_index(g))
            .map(|gi| self.block_end(gi));
        let mut number: i64 = self.next_cue_number().parse().unwrap_or(1);
        // New ids, by the id the cue had.
        let mut renamed: std::collections::HashMap<CueId, CueId> = std::collections::HashMap::new();
        let mut heads = Vec::new();
        let (mut inside, mut after) = (Vec::new(), Vec::new());
        for mut block in blocks {
            let is_group = matches!(block[0].kind, CueKind::Group(_));
            // Groups don't nest: it goes after the group that was being filled.
            if is_group {
                parent = None;
            }
            let run = if parent.is_some() {
                &mut inside
            } else {
                &mut after
            };
            let mut new_group = None;
            for (n, c) in block.iter_mut().enumerate() {
                let old = c.id;
                c.id = if keep_ids
                    && self.cue(old).is_none()
                    && !renamed.values().any(|v| *v == old)
                {
                    self.next_id = self.next_id.max(old.0 + 1);
                    old
                } else {
                    CueId(self.alloc_id())
                };
                renamed.insert(old, c.id);
                c.number = number.to_string();
                number += 1;
                c.hotkey = None;
                c.midi_note = None;
                c.list = list;
                // Another show's variant sets aren't this one's (their ids
                // would name others here): the cue keeps its own file.
                if !same_show || c.follows().is_some_and(|v| self.variant_set(v).is_none()) {
                    c.variants = None;
                }
                // A Set variant cue's set and choice likewise.
                if let CueKind::Control(k) = &mut c.kind
                    && k.variant.as_ref().is_some_and(|p| {
                        !same_show
                            || self
                                .variant_set(p.set)
                                .is_none_or(|s| s.choice(p.choice).is_none())
                    })
                {
                    k.variant = None;
                }
                if n == 0 {
                    heads.push(c.id);
                    c.parent = if is_group { None } else { parent };
                    new_group = is_group.then_some(c.id);
                } else {
                    c.parent = new_group;
                }
                if let Some(m) = c.kind.media_mut() {
                    if m.output.is_some_and(|o| self.output(o).is_none()) {
                        m.output = self.outputs.first().map(|o| o.id);
                    }
                    // Further displays this show doesn't have have no counterpart:
                    // they go, as does one that is now the home display.
                    let home = m.output;
                    let mut also: Vec<OutputId> = Vec::new();
                    for o in m.also_on.drain(..) {
                        if self.output(o).is_some() && Some(o) != home && !also.contains(&o) {
                            also.push(o);
                        }
                    }
                    m.also_on = also;
                    if m.audio_output
                        .is_some_and(|a| !self.audio_outputs.iter().any(|o| o.id == a))
                    {
                        m.audio_output = None;
                    }
                    // A bus is this show's (another show's ids name other buses).
                    if m.audio_bus
                        .is_some_and(|b| !same_show || self.bus(b).is_none())
                    {
                        m.audio_bus = None;
                    }
                }
                if let CueKind::Fade(f) = &mut c.kind
                    && f.bus.is_some_and(|b| !same_show || self.bus(b).is_none())
                {
                    f.bus = None;
                }
            }
            run.extend(block);
        }
        // A screen is this show's: one from another show (where the same id
        // is another screen, or none) is chosen again.
        for c in inside.iter_mut().chain(after.iter_mut()) {
            if let CueKind::Screen(s) = &mut c.kind
                && (!same_show
                    || s.screen
                        .is_some_and(|id| self.stage3d.surface(id).is_none()))
            {
                s.screen = None;
            }
        }
        // What the pasted cues aim at.
        for c in inside.iter_mut().chain(after.iter_mut()) {
            if let Some(target) = c.kind.target_mut() {
                *target = match *target {
                    Some(t) if renamed.contains_key(&t) => Some(renamed[&t]),
                    Some(_) if !same_show => None,
                    other => other,
                };
            }
            // A track matte pasted with its cue takes the pasted one; from
            // another show (where the id is another cue, or none) it goes.
            let matte = c.kind.media().and_then(|m| m.mask.matte_cue());
            if let Some(t) = matte
                && let Some(m) = c.kind.media_mut()
            {
                match (renamed.get(&t), m.mask.picture.as_mut()) {
                    (Some(n), Some(p)) => p.from = MaskFrom::Cue(*n),
                    (None, _) if !same_show => m.mask.picture = None,
                    _ => {}
                }
            }
            if let CueKind::Control(ctl) = &mut c.kind {
                ctl.remap_timeline(
                    &|t| match renamed.get(&t) {
                        Some(n) => Some(*n),
                        None => same_show.then_some(t),
                    },
                    &|_| same_show,
                    same_show,
                );
            }
        }
        // The run after the group first, so the other's place doesn't move.
        let inside_len = inside.len();
        if !after.is_empty() {
            let place = after_group.unwrap_or(at + inside_len);
            self.cues.splice(place..place, after);
        }
        self.cues.splice(at..at, inside);
        debug_assert!(inside_len <= self.cues.len());
        heads
    }

    /// Remove the cues `ids` in one pass (a group goes with its children).
    /// Returns where the first of them was and the ids removed.
    pub fn delete_many(&mut self, ids: &[CueId]) -> Option<(usize, Vec<CueId>)> {
        let gone: std::collections::HashSet<CueId> = ids.iter().copied().collect();
        let first = self.cues.iter().position(|c| gone.contains(&c.id))?;
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.cues.len());
        for c in std::mem::take(&mut self.cues) {
            let out = gone.contains(&c.id) || c.parent.is_some_and(|p| gone.contains(&p));
            if out {
                removed.push(c.id);
            } else {
                kept.push(c);
            }
        }
        self.cues = kept;
        Some((first, removed))
    }

    /// Remove the cue at `idx`; a group goes with its children. Returns the
    /// ids removed.
    pub fn delete(&mut self, idx: usize) -> Vec<CueId> {
        let end = if self.is_group(idx) {
            self.block_end(idx)
        } else {
            idx + 1
        };
        self.cues.drain(idx..end).map(|c| c.id).collect()
    }

    /// Time the slides of every slide show: a slide starts when the one before
    /// has faded in and been shown for its duration, and crossfades in over it.
    /// The last one is shown for its duration and fades out. Run after any
    /// change to a slide show or its slides. Returns whether anything changed.
    pub fn relay_slides(&mut self) -> bool {
        let mut changed = false;
        let groups: Vec<(usize, SlideShow)> = self
            .cues
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match &c.kind {
                CueKind::Group(g) => g.slides.map(|s| (i, s)),
                _ => None,
            })
            .collect();
        for (g, defaults) in groups {
            let end = self.block_end(g);
            let slides: Vec<usize> = (g + 1..end)
                .filter(|&i| self.cues[i].armed && matches!(self.cues[i].kind, CueKind::Image(_)))
                .collect();
            let on_go = defaults.advance == Advance::OnGo;
            let mut t = 0.0;
            for (n, &i) in slides.iter().enumerate() {
                let last = n + 1 == slides.len();
                let cue = &mut self.cues[i];
                let CueKind::Image(m) = &mut cue.kind else {
                    continue;
                };
                // Within what the inspector allows, so that no value from outside
                // can make a start time infinite (which a saved show can't hold).
                let fade = m.slide_fade.unwrap_or(defaults.fade).clamp(0.0, 36_000.0);
                let hold = m
                    .slide_duration
                    .unwrap_or(defaults.duration)
                    .clamp(0.0, 36_000.0);
                // On GO, a slide stays until the next one has faded in over it, and
                // the last stays until something else takes its place.
                let finish = if on_go {
                    None
                } else {
                    last.then_some(fade + hold + fade)
                };
                if cue.pre_wait != t
                    || m.transition != Transition::Crossfade
                    || m.fade_in != fade
                    || m.fade_out != fade
                    || m.end != finish
                    || m.loop_media
                {
                    cue.pre_wait = t;
                    m.transition = Transition::Crossfade;
                    m.fade_in = fade;
                    m.fade_out = fade;
                    m.end = finish;
                    m.loop_media = false;
                    changed = true;
                }
                if !on_go {
                    t += fade + hold;
                }
            }
        }
        changed
    }

    /// Add the images `files` to the end of the slide show `group`, in order.
    pub fn add_slides(&mut self, group: CueId, files: Vec<PathBuf>) {
        let Some(g) = self.cue_index(group) else {
            return;
        };
        let output = self
            .children(group)
            .iter()
            .find_map(|c| c.kind.media().and_then(|m| m.output))
            .or_else(|| self.outputs.first().map(|o| o.id));
        let number = self.cues[g].number.clone();
        let mut n = self.children(group).len();
        for file in files {
            n += 1;
            let g = self.cue_index(group).unwrap_or(g);
            let at = self.block_end(g);
            let name = file
                .file_stem()
                .map_or_else(|| "Slide".into(), |s| s.to_string_lossy().into_owned());
            let id = CueId(self.alloc_id());
            self.cues.insert(
                at,
                Cue {
                    id,
                    number: format!("{number}.{n}"),
                    name,
                    notes: String::new(),
                    pre_wait: 0.0,
                    continue_mode: ContinueMode::default(),
                    armed: true,
                    parent: Some(group),
                    hotkey: None,
                    midi_note: None,
                    cart: false,
                    timecode: None,
                    clock: None,
                    color: None,
                    flagged: false,
                    list: self.cues[g].list,
                    kind: CueKind::Image(MediaCue::new_visual(file, output)),
                    variants: None,
                    extra: serde_json::Map::new(),
                },
            );
        }
        self.relay_slides();
    }

    /// Add `slides` to the slide show `group`, each with its own hold time and
    /// fade where it has them (a slide's own timing is kept apart from the
    /// show's, which the rest follow).
    pub fn add_slides_timed(
        &mut self,
        group: CueId,
        slides: Vec<(PathBuf, Option<f64>, Option<f64>)>,
    ) {
        let n = slides.len();
        let files: Vec<PathBuf> = slides.iter().map(|s| s.0.clone()).collect();
        let timings = slides.iter().map(|s| (s.1, s.2));
        self.add_slides(group, files);
        let kids: Vec<CueId> = self.children(group).iter().map(|c| c.id).collect();
        let new = &kids[kids.len().saturating_sub(n)..];
        for (id, (hold, fade)) in new.iter().zip(timings) {
            if let Some(i) = self.cue_index(*id)
                && let CueKind::Image(m) = &mut self.cues[i].kind
            {
                m.slide_duration = hold;
                m.slide_fade = fade;
            }
        }
        self.relay_slides();
    }

    /// Total seconds a slide show runs, with the slides as timed now.
    pub fn slides_length(&self, group: CueId) -> f64 {
        let Some(CueKind::Group(g)) = self.cue(group).map(|c| &c.kind) else {
            return 0.0;
        };
        let Some(d) = g.slides else { return 0.0 };
        let slides: Vec<&MediaCue> = self
            .children(group)
            .iter()
            .filter(|c| c.armed)
            .filter_map(|c| match &c.kind {
                CueKind::Image(m) => Some(m),
                _ => None,
            })
            .collect();
        let each = |m: &MediaCue| {
            (
                m.slide_fade.unwrap_or(d.fade).max(0.0),
                m.slide_duration.unwrap_or(d.duration).max(0.0),
            )
        };
        let mut t: f64 = slides.iter().map(|m| each(m).0 + each(m).1).sum();
        if let Some(l) = slides.last() {
            t += each(l).0;
        }
        t
    }

    /// Wrap the (top-level, non-group) cue at `idx` in a new group that takes
    /// over its pre-wait and continue mode, so timing is unchanged.
    pub fn group_cue(&mut self, idx: usize) -> Option<CueId> {
        if self.is_group(idx) || self.cues[idx].parent.is_some() {
            return None;
        }
        // (Timing unchanged: the group template doesn't reach a wrap.)
        let mut group = self.plain_cue(CueType::Group, None, idx);
        group.list = self.cues[idx].list;
        group.name = format!("Group of {}", self.cues[idx].name);
        group.pre_wait = std::mem::take(&mut self.cues[idx].pre_wait);
        group.continue_mode = std::mem::take(&mut self.cues[idx].continue_mode);
        group.armed = std::mem::replace(&mut self.cues[idx].armed, true);
        let gid = group.id;
        self.cues[idx].parent = Some(gid);
        self.cues.insert(idx, group);
        Some(gid)
    }

    /// Wrap the cues `ids` in one new group, where the first of them is. Groups
    /// can't be inside a group, so any group among `ids` is left out, and the
    /// cues must be in the first one's list. The first cue's timing goes to the
    /// group (as with `group_cue`). Returns the new group, or None if no cue could
    /// be put in one.
    pub fn group_cues(&mut self, ids: &[CueId]) -> Option<CueId> {
        let mut picked: Vec<CueId> = self
            .cues
            .iter()
            .filter(|c| ids.contains(&c.id) && !matches!(c.kind, CueKind::Group(_)))
            .map(|c| c.id)
            .collect();
        let list = self.cue(*picked.first()?)?.list;
        picked.retain(|&id| self.cue(id).is_some_and(|c| c.list == list));
        let first = picked[0];
        // One that is inside another group comes out of it first.
        let i = self.cue_index(first)?;
        if self.cues[i].parent.is_some() {
            self.move_out(i);
        }
        let group = self.group_cue(self.cue_index(first)?)?;
        for &id in &picked[1..] {
            let mut i = self.cue_index(id)?;
            if self.cues[i].parent.is_some() {
                self.move_out(i);
                i = self.cue_index(id)?;
            }
            self.move_into(i, group);
        }
        Some(group)
    }

    /// Dissolve the group at `idx`; its children become top-level cues.
    pub fn ungroup(&mut self, idx: usize) {
        if !self.is_group(idx) {
            return;
        }
        let end = self.block_end(idx);
        for c in &mut self.cues[idx + 1..end] {
            c.parent = None;
        }
        self.cues.remove(idx);
    }

    /// Move the top-level, non-group cue at `idx` into the end of `group`.
    pub fn move_into(&mut self, idx: usize, group: CueId) -> bool {
        let Some(g) = self.cue_index(group) else {
            return false;
        };
        if !self.is_group(g) || self.is_group(idx) || self.cues[idx].parent.is_some() {
            return false;
        }
        let mut cue = self.cues.remove(idx);
        cue.parent = Some(group);
        let g = self.cue_index(group).unwrap_or(g);
        let at = self.block_end(g);
        self.cues.insert(at, cue);
        true
    }

    /// Move the child at `idx` out to just after its group.
    pub fn move_out(&mut self, idx: usize) -> bool {
        let Some(p) = self.cues[idx].parent else {
            return false;
        };
        let mut cue = self.cues.remove(idx);
        cue.parent = None;
        let at = self.cue_index(p).map_or(idx, |g| self.block_end(g));
        self.cues.insert(at, cue);
        true
    }

    /// Move the cue at `idx` one place up (-1) or down (+1) the list. A group
    /// moves with its children; a top-level cue steps over a whole group; a
    /// child swaps with its siblings and leaves the group from either end.
    /// Returns the cue's new index.
    pub fn move_cue(&mut self, idx: usize, d: i32) -> Option<usize> {
        let up = d < 0;
        if let Some(p) = self.cues[idx].parent {
            let first = idx > 0 && self.cues[idx - 1].id == p;
            let last = self.cues.get(idx + 1).is_none_or(|c| c.parent != Some(p));
            return match (up, first, last) {
                (true, true, _) => {
                    let g = self.cue_index(p)?;
                    let mut cue = self.cues.remove(idx);
                    cue.parent = None;
                    self.cues.insert(g, cue);
                    Some(g)
                }
                (false, _, true) => {
                    self.cues[idx].parent = None;
                    Some(idx)
                }
                (true, false, _) => {
                    self.cues.swap(idx, idx - 1);
                    Some(idx - 1)
                }
                (false, _, false) => {
                    self.cues.swap(idx, idx + 1);
                    Some(idx + 1)
                }
            };
        }
        let end = self.block_end(idx);
        if up {
            if idx == 0 || self.cues[idx - 1].list != self.cues[idx].list {
                return None;
            }
            let prev = self.top_index(idx - 1);
            let block: Vec<Cue> = self.cues.drain(idx..end).collect();
            for (n, c) in block.into_iter().enumerate() {
                self.cues.insert(prev + n, c);
            }
            Some(prev)
        } else {
            if end >= self.cues.len() || self.cues[end].list != self.cues[idx].list {
                return None;
            }
            let next_end = self.block_end(end);
            let len = end - idx;
            let block: Vec<Cue> = self.cues.drain(idx..end).collect();
            let at = next_end - len;
            for (n, c) in block.into_iter().enumerate() {
                self.cues.insert(at + n, c);
            }
            Some(at)
        }
    }

    /// Move cues to where they were dropped: before or after another cue, or
    /// into the end of a group. A group goes with its children and a child
    /// whose group is moving too stays in it. Dropped next to a child, a cue
    /// joins that group (a group can't, so it goes beside the group instead);
    /// dropped into a group, groups are left where they are. The cues take the
    /// list of the cue they are dropped by. Returns whether anything moved
    /// (false for a target that is itself being moved, or one that is gone).
    pub fn move_cues(&mut self, ids: &[CueId], at: DropAt) -> bool {
        let want: std::collections::HashSet<CueId> = ids.iter().copied().collect();
        let target = match at {
            DropAt::Before(t) | DropAt::After(t) | DropAt::Into(t) => t,
        };
        let Some(ti) = self.cue_index(target) else {
            return false;
        };
        let into = matches!(at, DropAt::Into(_));
        if into && !self.is_group(ti) {
            return false;
        }
        // The cues that lead: those not carried along by a group that moves.
        let heads: Vec<usize> = (0..self.cues.len())
            .filter(|&i| {
                let c = &self.cues[i];
                want.contains(&c.id)
                    && !c.parent.is_some_and(|p| want.contains(&p))
                    && !(into && matches!(c.kind, CueKind::Group(_)))
            })
            .collect();
        // A cue can't be put inside, or next to, itself.
        if heads.is_empty()
            || heads
                .iter()
                .any(|&h| h == ti || (h == self.top_index(ti) && self.is_group(h)))
        {
            return false;
        }
        let with_a_group = heads.iter().any(|&h| self.is_group(h));
        let mut moving: Vec<Cue> = Vec::new();
        let mut lead: std::collections::HashSet<CueId> = std::collections::HashSet::new();
        for &h in &heads {
            lead.insert(self.cues[h].id);
            moving.extend_from_slice(&self.cues[h..self.block_end(h)]);
        }
        let gone: std::collections::HashSet<CueId> = moving.iter().map(|c| c.id).collect();
        self.cues.retain(|c| !gone.contains(&c.id));
        let Some(ti) = self.cue_index(target) else {
            return false;
        };
        let list = self.cues[ti].list;
        let beside = self.cues[ti].parent;
        // (where, which group they join)
        let (place, parent) = match at {
            DropAt::Into(_) => (self.block_end(ti), Some(target)),
            DropAt::Before(_) => match beside {
                Some(p) if with_a_group => (self.cue_index(p).unwrap_or(ti), None),
                Some(p) => (ti, Some(p)),
                None => (ti, None),
            },
            DropAt::After(_) => match beside {
                Some(p) if with_a_group => {
                    let g = self.cue_index(p).unwrap_or(ti);
                    (self.block_end(g), None)
                }
                Some(p) => (ti + 1, Some(p)),
                None => (self.block_end(ti), None),
            },
        };
        for c in &mut moving {
            c.list = list;
            if lead.contains(&c.id) && !matches!(c.kind, CueKind::Group(_)) {
                c.parent = parent;
            }
        }
        self.cues.splice(place..place, moving);
        true
    }
}

/// Where cues are dropped (see `Show::move_cues`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropAt {
    Before(CueId),
    After(CueId),
    /// Into the end of this group.
    Into(CueId),
}

pub fn db_to_gain(db: f32) -> f32 {
    if db <= MIN_DB {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

pub fn guess_cue_type(path: &Path) -> Option<CueType> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    match ext.as_str() {
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "mpg" | "mpeg" | "mxf" | "wmv" | "flv"
        | "ts" | "m2ts" | "gif" => Some(CueType::Video),
        "png" | "jpg" | "jpeg" | "bmp" | "tif" | "tiff" | "webp" | "tga" | "dpx" | "exr" => {
            Some(CueType::Image)
        }
        "wav" | "mp3" | "aif" | "aiff" | "flac" | "ogg" | "m4a" | "aac" | "opus" | "wma" => {
            Some(CueType::Audio)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_relative_paths() {
        let dir = std::env::temp_dir().join("newq_test_roundtrip");
        std::fs::create_dir_all(&dir).unwrap();
        let mut show = Show::default();
        let cue = show.make_cue(CueType::Video, Some(dir.join("media").join("a.mp4")), 0);
        show.cues.push(cue);
        let path = dir.join("show.newq");
        show.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let raw: Show = serde_json::from_str(&text).unwrap();
        assert!(raw.cues[0].kind.media().unwrap().file.is_relative());
        let loaded = Show::load(&path).unwrap();
        assert_eq!(
            loaded.cues[0].kind.media().unwrap().file,
            dir.join("media").join("a.mp4")
        );
    }

    #[test]
    fn legacy_crossfade_flag_migrates() {
        let dir = std::env::temp_dir().join("newq_test_legacy");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.newq");
        std::fs::write(
            &path,
            r#"{"version":1,"name":"x","outputs":[],"next_id":5,"cues":[
              {"id":1,"number":"1","name":"a","kind":{"Video":{"file":"a.mp4","output":null,
               "fade_in":2.0,"crossfade":true}}},
              {"id":2,"number":"2","name":"b","kind":{"Image":{"file":"b.png","output":null}}}]}"#,
        )
        .unwrap();
        let show = Show::load(&path).unwrap();
        assert_eq!(
            show.cues[0].kind.media().unwrap().transition,
            Transition::Crossfade
        );
        assert_eq!(
            show.cues[1].kind.media().unwrap().transition,
            Transition::FadeIn
        );
        let saved = serde_json::to_string(&show).unwrap();
        assert!(!saved.contains("crossfade"));
    }

    #[test]
    fn a_blended_pair_is_set_up_and_round_trips_and_plain_shows_are_unchanged() {
        let mut show = Show::default();
        let plain = serde_json::to_string(&show).unwrap();
        assert!(
            !plain.contains("part_of") && !plain.contains("blend") && !plain.contains("picture"),
            "{plain}"
        );
        let (wide, left, right) = show.add_blended_pair(1920, 1080, 0.15);
        let o = |id| show.output(id).unwrap().clone();
        assert_eq!(o(wide).picture, Some((3552, 1080)));
        assert_eq!(o(wide).name, "Wide picture");
        let (l, r) = (o(left), o(right));
        let (lp, rp) = (show.part_of(left).unwrap(), show.part_of(right).unwrap());
        assert_eq!((lp.display, rp.display), (wide, wide));
        // Each shows 1920 of the 3552 pixels, and they share 288 of them.
        let share = 1920.0 / 3552.0;
        assert!((lp.area[2] - share).abs() < 1e-6 && (rp.area[2] - share).abs() < 1e-6);
        assert!((lp.area[0] + lp.area[2] - (rp.area[0] + 288.0 / 3552.0)).abs() < 1e-5);
        assert_eq!((l.blend.right, l.blend.left), (0.15, 0.0));
        assert_eq!((r.blend.left, r.blend.right), (0.15, 0.0));
        assert!(show.is_shared(wide) && !show.is_shared(left));

        let back: Show = serde_json::from_str(&serde_json::to_string(&show).unwrap()).unwrap();
        assert_eq!(back.part_of(left), Some(lp));
        assert_eq!(back.output(right).unwrap().blend, r.blend);
        assert_eq!(back.output(wide).unwrap().picture, Some((3552, 1080)));

        // Taking the picture's display away leaves the projectors on their own pictures.
        show.remove_output(wide);
        assert!(show.output(left).unwrap().part_of.is_none());
        assert!(!show.is_shared(wide));
    }

    #[test]
    fn nonsense_sharing_and_blends_in_a_file_are_put_right() {
        let dir = std::env::temp_dir().join("newq_test_blend");
        std::fs::create_dir_all(&dir).unwrap();
        let mut show = Show::default();
        let (wide, left, right) = show.add_blended_pair(1920, 1080, 0.1);
        let sub = show.add_sub_display(left);
        // A display showing part of itself, of a display that shows part of
        // another, and of a sub display; and a zero-sized part.
        show.outputs
            .iter_mut()
            .find(|o| o.id == wide)
            .unwrap()
            .part_of = Some(PartOf {
            display: wide,
            area: [0.0, 0.0, 1.0, 1.0],
        });
        let sub_part = PartOf {
            display: sub,
            area: [0.0, 0.0, 0.5, 1.0],
        };
        show.outputs
            .iter_mut()
            .find(|o| o.id == left)
            .unwrap()
            .part_of = Some(sub_part);
        let right_o = show.outputs.iter_mut().find(|o| o.id == right).unwrap();
        right_o.part_of = Some(PartOf {
            display: wide,
            area: [0.2, 0.0, 0.0, 1.0],
        });
        right_o.blend = EdgeBlend {
            left: 9.0,
            right: 7.0,
            top: -1.0,
            bottom: 0.2,
            gamma: 99.0,
            black: 9.0,
            map: None,
            light: None,
        };
        right_o.picture = Some((0, 100_000));
        let path = dir.join("bad.newq");
        show.save(&path).unwrap();
        let back = Show::load(&path).unwrap();
        let o = |id| back.output(id).unwrap();
        // The wide display now shows part of itself (nonsense): its own picture.
        assert!(o(wide).part_of.is_none());
        assert!(o(left).part_of.is_none());
        // Right showed part of wide, which was part of itself at the time of
        // the check, so that's gone too; the numbers are in range regardless.
        let b = o(right).blend.clone();
        assert_eq!(
            (b.left, b.right, b.top, b.bottom, b.gamma, b.black),
            (0.5, 0.5, 0.0, 0.2, 4.0, crate::show::MOST_BLACK)
        );
        assert_eq!(o(right).picture, Some((1, 16_384)));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_black_level_lift_is_written_only_when_set_and_old_blends_load_without_it() {
        let mut show = Show::default();
        show.outputs[0].blend.right = 0.1;
        let plain = serde_json::to_string(&show).unwrap();
        assert!(plain.contains("\"blend\""), "{plain}");
        assert!(
            !plain.contains("\"black\""),
            "the default isn't written: {plain}"
        );
        // A 0.29 show's blend (no level) loads with none.
        let back: Show = serde_json::from_str(&plain).unwrap();
        assert_eq!(back.outputs[0].blend, show.outputs[0].blend);
        assert_eq!(back.outputs[0].blend.black, 0.0);
        assert_eq!(serde_json::to_string(&back).unwrap(), plain);
        // Set, it round-trips.
        show.outputs[0].blend.black = 0.004;
        let lifted = serde_json::to_string(&show).unwrap();
        assert!(lifted.contains("\"black\":0.004"), "{lifted}");
        let back: Show = serde_json::from_str(&lifted).unwrap();
        assert_eq!(back.outputs[0].blend.black, 0.004);
        // A level kept with no fades is kept too (it does nothing until a fade
        // comes back), and no blend at all is still not written.
        show.outputs[0].blend.right = 0.0;
        let kept = serde_json::to_string(&show).unwrap();
        assert!(kept.contains("\"black\":0.004"), "{kept}");
        show.outputs[0].blend.black = 0.0;
        assert!(!serde_json::to_string(&show).unwrap().contains("\"blend\""));
    }

    /// A blend's key changes with its map, even when a new map takes an
    /// old one's place in memory (after Undo and Apply again).
    #[test]
    fn a_blends_key_tells_maps_apart_by_their_stamps() {
        let make = || {
            Some(Arc::new(
                crate::blend::BlendMap::new(2, 2, &[1.0, 0.5, 0.5, 0.0]).unwrap(),
            ))
        };
        let a = EdgeBlend {
            map: make(),
            ..EdgeBlend::default()
        };
        let key = a.key();
        assert_eq!(a.clone().key(), key, "a clone is the same map");
        drop(a);
        let b = EdgeBlend {
            map: make(),
            ..EdgeBlend::default()
        };
        assert_ne!(b.key(), key, "a new map, wherever it lands");
        assert_eq!(b.map, make(), "alike maps are still equal");
        assert_eq!(EdgeBlend::default().key()[3], 0);
    }

    /// A blend map (camera alignment): unwritten when none (a 0.35 show is
    /// written byte for byte as it was), written alone when it is the only
    /// fade, round-trips, and one this NewQ can't read (a later NewQ's, or
    /// broken) loads, isn't drawn, and is written back as it was.
    #[test]
    fn a_blend_map_is_written_only_when_set_and_one_not_understood_is_kept() {
        let mut show = Show::default();
        show.outputs[0].blend.left = 0.1;
        let plain = serde_json::to_string(&show).unwrap();
        assert!(!plain.contains("\"map\""), "{plain}");
        let back: Show = serde_json::from_str(&plain).unwrap();
        assert_eq!(back.outputs[0].blend.map, None);
        assert_eq!(serde_json::to_string(&back).unwrap(), plain);
        // A map alone is a blend that is written.
        let map = crate::blend::BlendMap::new(3, 2, &[0.0, 0.5, 1.0, 1.0, 0.25, 0.0]).unwrap();
        show.outputs[0].blend = EdgeBlend {
            map: Some(Arc::new(map.clone())),
            gamma: 2.4,
            ..EdgeBlend::default()
        };
        assert!(!show.outputs[0].blend.is_off() && !show.outputs[0].blend.is_unset());
        assert!(!show.outputs[0].blend.lifts());
        let set = serde_json::to_string(&show).unwrap();
        assert!(
            set.contains("\"map\":{\"cols\":3,\"rows\":2,\"shares\":\""),
            "{set}"
        );
        let back: Show = serde_json::from_str(&set).unwrap();
        assert_eq!(back.outputs[0].blend.map.as_deref(), Some(&map));
        assert_eq!(serde_json::to_string(&back).unwrap(), set);
        // Not understood: the show loads, the map isn't drawn (no fade),
        // its other blend settings are kept, and it is written back as it
        // was.
        for odd in [
            r#"{"cols":3,"rows":2,"shares":"not base64!"}"#,
            r#"{"cols":300,"rows":200,"shares":""}"#,
            r#"{"cols":3,"rows":2,"shares":"AAAA"}"#,
            r#"{"kind":"per-pixel","file":"x.exr"}"#,
            r#"42"#,
        ] {
            let text = set.replacen(
                &set[set.find("\"map\":").unwrap()..set.find("}}").unwrap() + 1],
                &format!("\"map\":{odd}"),
                1,
            );
            let back: Show = serde_json::from_str(&text)
                .unwrap_or_else(|e| panic!("{odd} stopped the show loading: {e}\n{text}"));
            let b = &back.outputs[0].blend;
            assert!(b.map.as_ref().is_some_and(|m| m.is_kept()), "{odd}");
            assert!(
                !b.has_map() && b.is_off() && b.clamped().map.is_none(),
                "{odd}"
            );
            assert_eq!(b.gamma, 2.4, "{odd}");
            assert_eq!(crate::blend::mask(b, 0.5, 0.5), 1.0, "{odd}");
            let written = serde_json::to_string(&back).unwrap();
            let want: serde_json::Value = serde_json::from_str(odd).unwrap();
            let got: serde_json::Value = serde_json::from_str(&written).unwrap();
            assert_eq!(got["outputs"][0]["blend"]["map"], want, "{odd}");
        }
    }

    /// A brightness and colour match (camera alignment, 0.39): unwritten when
    /// none (a 0.38 show is written byte for byte as it was), written alone
    /// when it is the only part of the blend, round-trips, keys apart, and
    /// one this NewQ can't read (a later NewQ's, or broken) loads, isn't
    /// drawn, and is written back as it was.
    #[test]
    fn a_light_match_is_written_only_when_set_and_one_not_understood_is_kept() {
        use crate::blend::{BlendMap, LightMatch};
        let mut show = Show::default();
        show.outputs[0].blend.left = 0.1;
        let plain = serde_json::to_string(&show).unwrap();
        assert!(!plain.contains("\"light\""), "{plain}");
        let back: Show = serde_json::from_str(&plain).unwrap();
        assert_eq!(back.outputs[0].blend.light, None);
        assert_eq!(serde_json::to_string(&back).unwrap(), plain);
        // A match alone is a blend that is written and drawn.
        let gains = BlendMap::new(2, 2, &[1.0, 0.8, 0.9, 0.7]).unwrap();
        let light = LightMatch::new(Some(gains), [1.0, 0.9, 0.95], None);
        show.outputs[0].blend = EdgeBlend {
            light: Some(Arc::new(light.clone())),
            gamma: 2.4,
            ..EdgeBlend::default()
        };
        let b = &show.outputs[0].blend;
        assert!(!b.is_off() && !b.is_unset() && b.has_light() && !b.lifts());
        let set = serde_json::to_string(&show).unwrap();
        assert!(
            set.contains("\"light\":{\"gains\":{\"cols\":2,\"rows\":2,\"shares\":\"")
                && set.contains("\"channels\":[1.0,0.9,0.95]")
                && !set.contains("\"matrix\""),
            "{set}"
        );
        let back: Show = serde_json::from_str(&set).unwrap();
        assert_eq!(back.outputs[0].blend.light.as_deref(), Some(&light));
        assert_eq!(serde_json::to_string(&back).unwrap(), set);
        // Channel gains of 1 aren't written; a matrix is.
        let m = [0.9, 0.05, 0.0, 0.0, 0.95, 0.02, 0.01, 0.0, 0.9];
        show.outputs[0].blend.light = Some(Arc::new(LightMatch::new(None, [1.0; 3], Some(m))));
        let with_matrix = serde_json::to_string(&show).unwrap();
        assert!(
            with_matrix
                .contains("\"light\":{\"matrix\":[0.9,0.05,0.0,0.0,0.95,0.02,0.01,0.0,0.9]}"),
            "{with_matrix}"
        );
        let back: Show = serde_json::from_str(&with_matrix).unwrap();
        assert_eq!(
            back.outputs[0].blend.light.as_ref().unwrap().matrix(),
            Some(m)
        );
        // A match that changes nothing is kept but draws nothing.
        show.outputs[0].blend.light = Some(Arc::new(LightMatch::new(None, [1.0; 3], None)));
        assert!(show.outputs[0].blend.is_off() && !show.outputs[0].blend.is_unset());
        // Every match has its own key.
        let key = |l: LightMatch| {
            EdgeBlend {
                light: Some(Arc::new(l)),
                ..EdgeBlend::default()
            }
            .key()
        };
        let one = LightMatch::new(None, [0.9; 3], None);
        assert_ne!(key(one.clone()), key(LightMatch::new(None, [0.9; 3], None)));
        assert_eq!(key(one.clone()), key(one));
        assert_eq!(EdgeBlend::default().key()[4], 0);
        // Not understood: the show loads, the match isn't drawn, the rest of
        // the blend is kept, and it is written back as it was.
        for odd in [
            r#"{"gains":{"cols":3,"rows":2,"shares":"not base64!"}}"#,
            r#"{"channels":[1.0,0.9]}"#,
            r#"{"channels":[1.0,0.9,0.8],"per_pixel":"x.exr"}"#,
            r#"{"matrix":"wide"}"#,
            r#"42"#,
        ] {
            let start = set.find("\"light\":").unwrap();
            let end = start + set[start..].find("]}").unwrap() + 2;
            let text = set.replacen(&set[start..end], &format!("\"light\":{odd}"), 1);
            let back: Show = serde_json::from_str(&text)
                .unwrap_or_else(|e| panic!("{odd} stopped the show loading: {e}\n{text}"));
            let b = &back.outputs[0].blend;
            assert!(b.light.as_ref().is_some_and(|l| l.is_kept()), "{odd}");
            assert!(
                !b.has_light() && b.is_off() && b.clamped().light.is_none() && !b.is_unset(),
                "{odd}"
            );
            assert_eq!(b.gamma, 2.4, "{odd}");
            assert_eq!(
                crate::blend::drawn_rgb(b, 0.5, 0.5, [0.5; 3]),
                [0.5; 3],
                "{odd}"
            );
            let written = serde_json::to_string(&back).unwrap();
            let want: serde_json::Value = serde_json::from_str(odd).unwrap();
            let got: serde_json::Value = serde_json::from_str(&written).unwrap();
            assert_eq!(got["outputs"][0]["blend"]["light"], want, "{odd}");
        }
    }

    #[test]
    fn a_displays_mpcdi_file_is_only_a_reference_written_when_set_and_old_shows_load_without_it() {
        let show = Show::default();
        let plain = serde_json::to_string(&show).unwrap();
        assert!(
            !plain.contains("mpcdi"),
            "the default isn't written: {plain}"
        );
        // A 0.29 show loads with none, and is written again as it was.
        let back: Show = serde_json::from_str(&plain).unwrap();
        assert_eq!(back.outputs[0].mpcdi, None);
        assert_eq!(serde_json::to_string(&back).unwrap(), plain);
        // Set: the path and region only (never the maps); on isn't written.
        let mut show = Show::default();
        let id = show.outputs[0].id;
        show.outputs[0].mpcdi = Some(MpcdiRef::new("/cal/wall.mpcdi".into(), "proj1".into()));
        let set = serde_json::to_string(&show).unwrap();
        assert!(
            set.contains(r#""mpcdi":{"path":"/cal/wall.mpcdi","region":"proj1"}"#),
            "{set}"
        );
        let back: Show = serde_json::from_str(&set).unwrap();
        assert_eq!(back.outputs[0].mpcdi, show.outputs[0].mpcdi);
        assert!(back.mpcdi_of(id).is_some());
        // Off is written, kept, and not in use; the display's own warp stays.
        show.outputs[0].mpcdi.as_mut().unwrap().on = false;
        let off = serde_json::to_string(&show).unwrap();
        assert!(off.contains(r#""on":false"#), "{off}");
        let back: Show = serde_json::from_str(&off).unwrap();
        assert!(!back.outputs[0].mpcdi.as_ref().unwrap().on);
        assert!(back.mpcdi_of(id).is_none());
        // What a later NewQ writes beside it is kept; a value this one can't
        // read at all is none (the show still loads).
        let later = set.replace(
            r#""region":"proj1""#,
            r#""region":"proj1","colour":{"a":1}"#,
        );
        let back: Show = serde_json::from_str(&later).unwrap();
        assert!(
            serde_json::to_string(&back)
                .unwrap()
                .contains(r#""colour":{"a":1}"#)
        );
        let odd = set.replace(
            r#"{"path":"/cal/wall.mpcdi","region":"proj1"}"#,
            r#""a file""#,
        );
        let back: Show = serde_json::from_str(&odd).unwrap();
        assert_eq!(back.outputs[0].mpcdi, None);
        let empty = set.replace(r#"{"path":"/cal/wall.mpcdi","region":"proj1"}"#, "{}");
        let back: Show = serde_json::from_str(&empty).unwrap();
        assert!(back.mpcdi_of(id).is_none(), "no file: not in use");
    }

    #[test]
    fn a_displays_mpcdi_file_is_saved_beside_the_show_and_loaded_back_whole() {
        let dir = std::env::temp_dir().join(format!("newq_mpcdi_rel_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut show = Show::default();
        let file = dir.join("cal").join("wall.mpcdi");
        show.outputs[0].mpcdi = Some(MpcdiRef::new(file.clone(), "proj1".into()));
        let path = dir.join("show.newq");
        show.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&*dir.to_string_lossy()), "relative: {text}");
        let back = Show::load(&path).unwrap();
        assert_eq!(back.outputs[0].mpcdi.as_ref().unwrap().path, file);
        assert_eq!(back.mpcdi_paths(), vec![file]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_test_pattern_choice_round_trips_and_the_default_is_not_written() {
        let mut show = Show::default();
        let plain = serde_json::to_string(&show).unwrap();
        assert!(!plain.contains("\"pattern\""), "{plain}");
        // A show from before there was a choice loads with the SMPTE bars.
        let back: Show = serde_json::from_str(&plain).unwrap();
        assert_eq!(back.outputs[0].pattern, PatternKind::SmpteHd);
        // A show that chose the older colour bars keeps them.
        let old = plain.replacen(
            "\"test_pattern\":false",
            "\"test_pattern\":false,\"pattern\":\"Bars\"",
            1,
        );
        assert_ne!(old, plain, "the test edits the file");
        let kept: Show = serde_json::from_str(&old).unwrap();
        assert_eq!(kept.outputs[0].pattern, PatternKind::Bars);
        // The number is on unless turned off, and only "off" is written.
        assert!(back.outputs[0].pattern_number);
        assert!(!plain.contains("pattern_number"), "{plain}");
        show.outputs[0].pattern_number = false;
        let json = serde_json::to_string(&show).unwrap();
        assert!(json.contains("\"pattern_number\":false"), "{json}");
        let off: Show = serde_json::from_str(&json).unwrap();
        assert!(!off.outputs[0].pattern_number);
        show.outputs[0].pattern_number = true;
        // Every pattern survives a save and load, and is written under its name.
        for kind in PatternKind::ALL {
            show.outputs[0].pattern = kind;
            show.outputs[0].test_pattern = true;
            let json = serde_json::to_string(&show).unwrap();
            let back: Show = serde_json::from_str(&json).unwrap();
            assert_eq!(back.outputs[0].pattern, kind);
            assert!(back.outputs[0].test_pattern);
            assert_eq!(json.contains("\"pattern\""), kind != PatternKind::SmpteHd);
        }
    }

    #[test]
    fn a_pattern_a_later_newq_adds_reads_as_the_default_and_the_show_still_loads() {
        let mut show = Show::default();
        show.outputs[0].pattern = PatternKind::Grid;
        show.outputs[0].test_pattern = true;
        let json = serde_json::to_string(&show).unwrap();
        let later = json.replacen("\"pattern\":\"Grid\"", "\"pattern\":\"Zoneplate\"", 1);
        assert_ne!(later, json, "the test edits the file");
        let back: Show = serde_json::from_str(&later).unwrap();
        assert_eq!(back.outputs[0].pattern, PatternKind::default());
        assert!(back.outputs[0].test_pattern);
        assert_eq!(back.outputs.len(), show.outputs.len());
        // Every pattern still reads back as itself, and only a name is a pattern.
        for kind in PatternKind::ALL {
            let j = serde_json::to_string(&kind).unwrap();
            assert_eq!(j, format!("\"{kind:?}\""));
            assert_eq!(serde_json::from_str::<PatternKind>(&j).unwrap(), kind);
        }
        assert!(serde_json::from_str::<PatternKind>("3").is_err());
    }

    #[test]
    fn computers_of_a_show_network_are_kept_and_unwritten_when_none() {
        let mut show = Show::default();
        show.add_audio_output();
        let plain = serde_json::to_string(&show).unwrap();
        for word in ["computer", "devices_on"] {
            assert!(!plain.contains(word), "{word} isn't written: {plain}");
        }
        // A show from before networks (these fields absent) loads with none.
        let old = r#"{"version":2,"name":"Old","outputs":[{"id":1,"name":"Display 1",
            "enabled":true}],"audio_outputs":[{"id":2,"name":"Audio 1","device":null}],
            "cues":[],"next_id":3}"#;
        let back: Show = serde_json::from_str(old).unwrap();
        assert_eq!(back.outputs[0].computer, None);
        assert!(back.audio_outputs[0].computers.is_empty());
        assert!(back.audio_outputs[0].devices_on.is_empty());
        // Given to computers, they are kept.
        let (a, b) = (NodeId(0xa), NodeId(0xb));
        show.outputs[0].computer = Some(b);
        show.audio_outputs[0].computers = vec![a, b];
        show.audio_outputs[0].devices_on.insert(b, "USB".into());
        let json = serde_json::to_string(&show).unwrap();
        assert!(json.contains("\"computer\":\"000000000000000b\""), "{json}");
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.outputs[0].computer, Some(b));
        assert_eq!(back.audio_outputs[0].computers, vec![a, b]);
        assert_eq!(
            back.audio_outputs[0].devices_on.get(&b).map(String::as_str),
            Some("USB")
        );
    }

    #[test]
    fn where_a_display_and_a_sound_output_play() {
        let (me, other) = (NodeId(1), NodeId(2));
        let mut d = OutputConfig::new(OutputId(1), "D".into());
        assert!(d.is_on(me), "no computer: here");
        d.computer = Some(other);
        assert!(!d.is_on(me));
        d.computer = Some(me);
        assert!(d.is_on(me));
        let mut show = Show::default();
        show.add_audio_output();
        let o = &mut show.audio_outputs[0];
        o.device = Some("Desk".into());
        assert_eq!(o.device_here(me, true), Some(Some("Desk".into())));
        // Given to no computer: the primary's alone (stage 4a), so a display
        // computer opens no device for it.
        assert_eq!(o.device_here(other, false), None);
        o.computers = vec![other];
        assert_eq!(o.device_here(me, true), None, "only on the other computer");
        assert_eq!(
            o.device_here(other, false),
            Some(None),
            "its default device"
        );
        o.devices_on.insert(other, "USB".into());
        assert_eq!(o.device_here(other, false), Some(Some("USB".into())));
        o.computers = vec![me, other];
        assert_eq!(o.device_here(me, true), Some(Some("Desk".into())));
        // Ticked on the primary (`me`): the primary alone is no computer at all.
        o.computers.clear();
        o.devices_on.clear();
        assert!(o.plays_on(me, me) && !o.plays_on(other, me));
        o.set_plays_on(other, true, me);
        assert_eq!(o.computers, vec![me, other]);
        o.set_plays_on(me, false, me);
        assert_eq!(o.computers, vec![other]);
        assert!(!o.plays_on(me, me));
        o.set_plays_on(other, false, me);
        assert_eq!(o.computers, vec![other], "the last one stays");
        o.devices_on.insert(other, "USB".into());
        o.set_plays_on(me, true, me);
        o.set_plays_on(other, false, me);
        assert!(o.computers.is_empty(), "back to the primary alone");
        assert!(o.devices_on.is_empty(), "its device forgotten");
    }

    /// What a takeover does to sound (stage 5): `old` ran the show, `new`
    /// (its backup) took control, `display` is a display computer.
    #[test]
    fn after_a_takeover_sound_named_for_the_old_primary_stays_and_can_be_moved() {
        let (old, new, display) = (NodeId(1), NodeId(2), NodeId(3));
        let mut show = Show::default();
        show.add_audio_output();
        let mut o = show.audio_outputs[0].clone();
        o.device = Some("Desk".into());
        // Given to no computer: the primary's, whoever it is. The old one,
        // now the backup (a follower), plays none of it.
        assert_eq!(o.device_here(new, true), Some(Some("Desk".into())));
        assert_eq!(o.device_here(old, false), None);
        assert!(!o.left_with(old, new));
        // Given to the primary and a display computer on the old primary
        // (`set_plays_on` writes the primary by its id then): the new primary
        // got none of it, and the old one, back as the backup, plays it on its
        // system default (`device` is the primary's).
        o.set_plays_on(display, true, old);
        assert_eq!(o.computers, vec![old, display]);
        assert_eq!(
            o.device_here(new, true),
            None,
            "no sound on the new primary"
        );
        assert_eq!(o.device_here(old, false), Some(None));
        assert!(o.left_with(old, new));
        assert!(!o.left_with(old, old));
        // Moved: the new primary plays it on `device`, the display keeps it.
        let mut moved = o.clone();
        moved.devices_on.insert(old, "Old USB".into());
        moved.move_to(old, new);
        assert_eq!(moved.computers, vec![display, new]);
        assert!(!moved.devices_on.contains_key(&old));
        assert_eq!(moved.device_here(new, true), Some(Some("Desk".into())));
        assert!(!moved.left_with(old, new));
        // Given to the old primary alone but for one display that was
        // unticked since: back to "the primary", with the device chosen here.
        let mut alone = o.clone();
        alone.computers = vec![old, new];
        alone.devices_on.insert(new, "Booth USB".into());
        assert!(
            !alone.left_with(old, new),
            "the new primary plays it already"
        );
        alone.move_to(old, new);
        assert!(alone.computers.is_empty());
        assert!(alone.devices_on.is_empty());
        assert_eq!(alone.device_here(new, true), Some(Some("Booth USB".into())));
        // Not given to the old primary: nothing moves.
        let mut other = o.clone();
        other.computers = vec![display];
        other.move_to(old, new);
        assert_eq!(other.computers, vec![display]);
        // A device this computer hasn't (the old primary's): said, but only
        // once the devices here are known.
        let here = ["Built-in".to_string()];
        assert_eq!(moved.device_missing(new, true, &here), Some("Desk".into()));
        assert_eq!(moved.device_missing(new, true, &[]), None);
        assert_eq!(moved.device_missing(new, true, &["Desk".to_string()]), None);
        assert_eq!(o.device_missing(new, true, &here), None, "not played here");
    }

    #[test]
    fn a_display_on_another_computer_is_not_matched_to_monitors_here() {
        let mut show = Show::default();
        show.outputs[0].computer = Some(NodeId(9));
        show.outputs[0].monitor = Some(DisplayRef {
            name: "DELL".into(),
            index: 0,
            hardware: None,
        });
        let here = vec![MonitorKey {
            identity: "DELL".into(),
            raw: "DP-1".into(),
            hardware: Some("DEL:5".into()),
        }];
        assert!(show.learn_hardware_ids(&here, None).is_empty());
        assert_eq!(show.outputs[0].monitor.as_ref().unwrap().hardware, None);
    }

    #[test]
    fn a_stream_round_trips_plain_shows_have_none_and_numbers_are_kept_in_range() {
        let mut show = Show::default();
        let plain = serde_json::to_string(&show).unwrap();
        assert!(!plain.contains("stream"), "{plain}");
        show.outputs[0].stream = Some(StreamOut {
            enabled: true,
            kind: StreamKind::Udp {
                host: "10.0.0.2".into(),
                port: 5004,
            },
            fps: 25,
            height: 540,
        });
        let back: Show = serde_json::from_str(&serde_json::to_string(&show).unwrap()).unwrap();
        assert_eq!(back.outputs[0].stream, show.outputs[0].stream);

        let dir = std::env::temp_dir().join("newq_test_stream_show");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wild.newq");
        show.outputs[0].stream = Some(StreamOut {
            enabled: true,
            kind: StreamKind::Custom {
                args: "-f null -".into(),
            },
            fps: 9000,
            height: 1,
        });
        show.save(&path).unwrap();
        let s = Show::load(&path).unwrap().outputs[0]
            .stream
            .clone()
            .unwrap();
        assert_eq!((s.fps, s.height), (60, 16));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_recording_area_that_is_not_a_number_is_the_whole_picture_not_a_panic() {
        let a = RecordArea {
            x: f32::NAN,
            y: 0.5,
            w: f32::INFINITY,
            h: f32::NAN,
        }
        .clamped();
        assert_eq!((a.x, a.y, a.w, a.h), (0.0, 0.5, 1.0, 0.5));
    }

    #[test]
    fn a_show_from_before_layers_were_kept_apart_keeps_the_old_replacing() {
        // A new show keeps its layers apart, and says so in its file.
        let show = Show::default();
        assert!(show.own_layers);
        let json = serde_json::to_string(&show).unwrap();
        assert!(json.contains("\"own_layers\":true"), "{json}");
        let back: Show = serde_json::from_str(&json).unwrap();
        assert!(back.own_layers);
        // A file without it (0.18.0 and before) replaces everything, as it did.
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v.as_object_mut().unwrap().remove("own_layers");
        let old: Show = serde_json::from_value(v).unwrap();
        assert!(!old.own_layers);
        // Turned off, it isn't written, so an older NewQ reads the file as before.
        let off = Show {
            own_layers: false,
            ..Show::default()
        };
        assert!(!serde_json::to_string(&off).unwrap().contains("own_layers"));
    }

    #[test]
    fn a_streaming_server_output_round_trips() {
        let mut show = Show::default();
        show.outputs[0].stream = Some(StreamOut {
            enabled: true,
            kind: StreamKind::Server {
                protocol: ServerProtocol::Rtmp,
                host: "media.local".into(),
                port: 0,
                path: "live/show".into(),
                kbps: 4500,
                adapter: "en0".into(),
                player_port: 8890,
                host_here: true,
                encoder: "libopenh264".into(),
            },
            fps: 30,
            height: 1080,
        });
        let json = serde_json::to_string(&show).unwrap();
        assert!(json.contains("Server") && json.contains("Rtmp"), "{json}");
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.outputs[0].stream, show.outputs[0].stream);
        assert_eq!(ServerProtocol::Rtsp.default_port(), 8554);
        assert_eq!(ServerProtocol::Rtmp.default_port(), 1935);
        assert_eq!(ServerProtocol::Srt.default_port(), 8890);
    }

    #[test]
    fn a_server_stream_from_an_older_show_loads_and_defaults_are_not_written() {
        // As 0.18.0 wrote it: none of the server-hosting fields.
        let old = r#"{"enabled":true,"kind":{"Server":{"protocol":"Rtsp","host":"media.local",
            "port":8554,"path":"newq","kbps":6000}},"fps":30,"height":720}"#;
        let s: StreamOut = serde_json::from_str(old).unwrap();
        let StreamKind::Server {
            adapter,
            player_port,
            host_here,
            ..
        } = &s.kind
        else {
            panic!("not a server stream");
        };
        assert_eq!(
            (adapter.as_str(), *player_port, *host_here),
            ("", 8889, false)
        );
        // Written again, the new fields are left out while they hold their defaults...
        let json = serde_json::to_string(&s).unwrap();
        for field in ["adapter", "player_port", "host_here", "encoder"] {
            assert!(!json.contains(field), "{field} written: {json}");
        }
        // ...and kept once they are set.
        let mut set = s.clone();
        if let StreamKind::Server {
            adapter,
            player_port,
            host_here,
            encoder,
            ..
        } = &mut set.kind
        {
            *encoder = "h264_amf".into();
            *adapter = "en0".into();
            *player_port = 8890;
            *host_here = true;
        }
        let json = serde_json::to_string(&set).unwrap();
        for field in ["adapter", "player_port", "host_here", "encoder"] {
            assert!(json.contains(field), "{field} lost: {json}");
        }
        assert_eq!(serde_json::from_str::<StreamOut>(&json).unwrap(), set);
    }

    #[test]
    fn a_mesh_round_trips_old_shows_have_none_and_a_bad_one_is_dropped() {
        let mut show = Show::default();
        let plain = serde_json::to_string(&show).unwrap();
        assert!(!plain.contains("mesh"), "{plain}");
        let mut m = crate::mesh::Mesh::grid(4, 3);
        *m.point_mut(1, 1) = [0.3, 0.4];
        show.outputs[0].mesh = Some(m.clone());
        let json = serde_json::to_string(&show).unwrap();
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.outputs[0].mesh, Some(m));

        let dir = std::env::temp_dir().join("newq_test_mesh");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad.newq");
        show.outputs[0].mesh.as_mut().unwrap().points.pop();
        show.save(&path).unwrap();
        assert!(Show::load(&path).unwrap().outputs[0].mesh.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn keyframes_out_of_order_or_off_the_scale_are_put_right_on_load() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Video, None, 0);
        let mut blur = Effect::new(EffectKind::Blur);
        blur.p[0].keys = vec![
            Keyframe {
                t: 2.0,
                v: 40.0,
                curve: Curve::Linear,
            },
            Keyframe {
                t: 0.0,
                v: 0.0,
                curve: Curve::Linear,
            },
        ];
        // Out of order, they still read without a panic...
        assert!(blur.values(1.0)[0].is_finite());
        c.kind.media_mut().unwrap().effects.push(blur);
        show.cues.push(c);
        let dir = std::env::temp_dir().join("newq_test_keyframes");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keys.newq");
        show.save(&path).unwrap();
        // ...and come back from the file in order. (JSON has no NaN or
        // infinity, and a number too big for a float fails to load, so the
        // numbers themselves can be trusted; the order can't.)
        let back = Show::load(&path).unwrap();
        let e = &back.cues[0].kind.media().unwrap().effects[0];
        let times: Vec<f64> = e.p[0].keys.iter().map(|k| k.t).collect();
        assert_eq!(times, vec![0.0, 2.0]);
        assert_eq!(e.values(1.0)[0], 20.0);
        // A NaN time asks for the first key, never a panic.
        assert_eq!(e.p[0].at(f64::NAN), 0.0);
        // Nonsense from elsewhere is put right too.
        let mut a = Animated::new(f32::NAN);
        a.keys.push(Keyframe {
            t: f64::INFINITY,
            v: 1.0,
            curve: Curve::Linear,
        });
        a.sanitize(3.0);
        assert_eq!((a.value, a.keys.len()), (3.0, 0));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corners_default_and_convexity() {
        let c = Corners::default();
        assert!(c.is_identity() && c.is_convex());
        let keystone = Corners([[0.1, 0.0], [0.9, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        assert!(keystone.is_convex() && !keystone.is_identity());
        // Swapping two corners twists the quad.
        let twisted = Corners([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]);
        assert!(!twisted.is_convex());
        // A dent.
        let concave = Corners([[0.0, 0.0], [1.0, 0.0], [0.4, 0.4], [0.0, 1.0]]);
        assert!(!concave.is_convex());
        // Old shows without corners load with the full screen.
        let o: OutputConfig =
            serde_json::from_str(r#"{"id":1,"name":"A","enabled":true}"#).unwrap();
        assert!(o.corners.is_identity());
    }

    #[test]
    fn displays_and_sub_displays_round_trip_and_stay_lean() {
        let mut show = Show::default();
        let json = serde_json::to_string(&show).unwrap();
        for absent in [
            "monitor",
            "within",
            "area",
            "twins",
            "placement",
            "sub_displays",
        ] {
            assert!(!json.contains(absent), "{absent} in {json}");
        }
        assert_eq!(
            (show.version, show.outputs[0].name.as_str()),
            (2, "Display 1")
        );
        let d = show.outputs[0].id;
        show.outputs[0].monitor = Some(DisplayRef {
            name: "Samsung".into(),
            index: 1,
            hardware: None,
        });
        let sub = show.add_sub_display(d);
        let sub2 = show.add_sub_display(d);
        assert_eq!(
            show.output(sub).unwrap().area.as_rect(),
            Some([0.0, 0.0, 0.5, 1.0])
        );
        assert_eq!(
            show.output(sub2).unwrap().area.as_rect(),
            Some([0.5, 0.0, 0.5, 1.0])
        );
        let back: Show = serde_json::from_str(&serde_json::to_string(&show).unwrap()).unwrap();
        assert_eq!(back.outputs.len(), 3);
        assert_eq!(back.outputs[0].monitor, show.outputs[0].monitor);
        assert_eq!(back.outputs[1].within, Some(d));
        assert_eq!(back.outputs[2].area, show.outputs[2].area);
        // A saved version 2 show is never treated as an older one.
        let mut back = back;
        back.migrate_legacy();
        assert!(!back.needs_automatic_assignment());
        let text = serde_json::to_string(&show).unwrap();
        assert!(
            !text.contains("twins"),
            "one monitor is the default: {text}"
        );
    }

    #[test]
    fn removing_a_display_removes_its_sub_displays_and_retargets_cues() {
        let mut show = Show::default();
        let first = show.outputs[0].id;
        let second = show.add_display();
        let sub = show.add_sub_display(second);
        let mut cue = show.make_cue(CueType::Image, Some("a.png".into()), 0);
        cue.kind.media_mut().unwrap().output = Some(sub);
        let image = cue.id;
        show.cues.push(cue);
        let mut audio = show.make_cue(CueType::Audio, Some("a.wav".into()), 1);
        audio.kind.media_mut().unwrap().output = Some(second);
        let sound = audio.id;
        show.cues.push(audio);
        show.remove_output(second);
        assert_eq!(show.outputs.len(), 1);
        assert!(show.output(sub).is_none());
        // What was sent to it goes to the first display; sound has no display.
        assert_eq!(
            show.cue(image).unwrap().kind.media().unwrap().output,
            Some(first)
        );
        assert_eq!(
            show.cue(sound).unwrap().kind.media().unwrap().output,
            Some(second),
            "sound never had a display"
        );
    }

    fn legacy(json: &str) -> Show {
        let mut show: Show = serde_json::from_str(json).unwrap();
        show.migrate_legacy();
        show
    }

    #[test]
    fn shows_from_before_placements_keep_their_monitor_or_wait_for_one() {
        let show = legacy(
            r#"{"version":1,"name":"x","next_id":5,"cues":[],"outputs":[
              {"id":1,"name":"A","display":{"name":"DELL","index":1},"fullscreen":true,"enabled":true},
              {"id":2,"name":"B","display":null,"fullscreen":false,"enabled":true}]}"#,
        );
        assert_eq!(
            show.outputs[0].monitor,
            Some(DisplayRef {
                name: "DELL".into(),
                index: 1,
                hardware: None
            })
        );
        assert_eq!(show.outputs[1].monitor, None);
        assert!(show.needs_automatic_assignment());
        let saved = serde_json::to_string(&show).unwrap();
        assert!(!saved.contains("fullscreen") && !saved.contains("\"display\""));

        // The automatic one gets the first monitor the main window isn't on, once.
        let mut show = show;
        let keys = [key("Laptop"), key("DELL"), key("TV")];
        let notes = show.assign_automatic_displays(&keys, Some(0));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(show.outputs[1].monitor.as_ref().unwrap().name, "TV");
        assert!(!show.needs_automatic_assignment());
        assert!(
            show.assign_automatic_displays(&[key("Laptop")], Some(0))
                .is_empty()
        );
        assert_eq!(show.outputs[1].monitor.as_ref().unwrap().name, "TV");

        // With no monitor to spare it stays in the main window, and stays unassigned.
        let mut show = legacy(
            r#"{"version":1,"name":"x","next_id":5,"cues":[],"outputs":[
              {"id":1,"name":"A","enabled":true}]}"#,
        );
        let notes = show.assign_automatic_displays(&[key("Laptop")], Some(0));
        assert!(notes[0].contains("main window"), "{notes:?}");
        assert_eq!(show.outputs[0].monitor, None);
        assert!(!show.needs_automatic_assignment());
    }

    #[test]
    fn shows_with_numbered_displays_fold_into_displays_and_sub_displays() {
        // 0.6.0: outputs placed on displays and sub displays kept in lists.
        let show = legacy(
            r#"{"version":1,"name":"x","next_id":1000,"cues":[],
              "displays":[
                {"id":900,"name":"Stage TV","monitor":{"name":"SAMSUNG","index":1},"twins":2},
                {"id":901,"name":"Lobby"},
                {"id":902,"name":"Spare","monitor":{"name":"Dell","index":2}}],
              "sub_displays":[
                {"id":50,"name":"Left","display":900,"area":[[0,0],[0.5,0],[0.5,1],[0,1]]},
                {"id":51,"name":"Right","display":901,"area":[[0.5,0],[1,0],[1,1],[0.5,1]]}],
              "outputs":[
                {"id":1,"name":"Main","enabled":true,"placement":{"Slot":900}},
                {"id":2,"name":"Second","enabled":true,"placement":{"Slot":900}},
                {"id":3,"name":"Titles","enabled":true,"placement":{"SubDisplay":50}},
                {"id":4,"name":"Preview","enabled":true,"placement":"MainWindow"}]}"#,
        );
        let o = |id: u64| show.output(OutputId(id)).unwrap();
        // The first output on a display is the display, with its monitor.
        assert_eq!(o(1).monitor.as_ref().unwrap().name, "SAMSUNG");
        assert_eq!((o(1).twins, o(1).within), (2, None));
        // A second one on the same display is a sub display covering all of it.
        assert_eq!(o(2).within, Some(OutputId(1)));
        assert_eq!(o(2).area, Corners::default());
        // An output on a sub display took its place.
        assert_eq!(o(3).within, Some(OutputId(1)));
        assert_eq!(o(3).area.as_rect(), Some([0.0, 0.0, 0.5, 1.0]));
        assert_eq!((o(4).monitor.clone(), o(4).within), (None, None));
        // A sub display nothing was on, and the display it was on, are kept.
        let right = show.outputs.iter().find(|x| x.name == "Right").unwrap();
        assert_eq!(right.area.as_rect(), Some([0.5, 0.0, 0.5, 1.0]));
        let lobby = show.output(right.within.unwrap()).unwrap();
        assert_eq!(
            (lobby.name.as_str(), lobby.monitor.is_none()),
            ("Lobby", true)
        );
        // A display nothing was on keeps its monitor.
        let spare = show.outputs.iter().find(|x| x.name == "Spare").unwrap();
        assert_eq!(spare.monitor.as_ref().unwrap().name, "Dell");
        // Ids stay unique, nothing is waiting for a monitor, and it is saved as new.
        let mut ids: Vec<u64> = show.outputs.iter().map(|x| x.id.0).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), show.outputs.len());
        assert!(!show.needs_automatic_assignment() && show.version == 2);
        let text = serde_json::to_string(&show).unwrap();
        assert!(
            !text.contains("placement") && !text.contains("\"displays\""),
            "{text}"
        );
    }

    #[test]
    fn a_display_assigned_before_hardware_ids_learns_its_monitors_once() {
        let mut show = Show::default();
        show.outputs[0].monitor = Some(DisplayRef {
            name: "SAMSUNG".into(),
            index: 1,
            hardware: None,
        });
        let monitors = [
            key("Laptop"),
            MonitorKey {
                identity: "SAMSUNG".into(),
                raw: "Monitor #2".into(),
                hardware: Some("SAM0F6B:00012345".into()),
            },
        ];
        // Not there: nothing to learn from.
        assert!(show.learn_hardware_ids(&monitors[..1], Some(0)).is_empty());
        assert_eq!(show.outputs[0].monitor.as_ref().unwrap().hardware, None);
        // There: it learns, and says so once.
        let notes = show.learn_hardware_ids(&monitors, Some(0));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(
            show.outputs[0]
                .monitor
                .as_ref()
                .unwrap()
                .hardware
                .as_deref(),
            Some("SAM0F6B:00012345")
        );
        assert!(show.learn_hardware_ids(&monitors, Some(0)).is_empty());
        // The id is saved with the show, and left out when there is none.
        let text = serde_json::to_string(&show).unwrap();
        assert!(text.contains("SAM0F6B:00012345"));
        let plain = serde_json::to_string(&Show::default()).unwrap();
        assert!(!plain.contains("hardware"));
    }

    #[test]
    fn sub_displays_that_named_a_monitor_get_a_display_for_it() {
        let show = legacy(
            r#"{"version":1,"name":"x","next_id":100,"cues":[],
              "virtual_displays":[
                {"id":5,"name":"L","parent":{"name":"Projector","index":1},
                 "area":[[0,0],[0.5,0],[0.5,1],[0,1]]}],
              "outputs":[
                {"id":1,"name":"A","enabled":true,"placement":{"Display":{"name":"Projector","index":1}}},
                {"id":2,"name":"B","enabled":true,"placement":{"Virtual":5}}]}"#,
        );
        // The output on the monitor is the display; the sub display is on it.
        let b = show.output(OutputId(2)).unwrap();
        assert_eq!(b.within, Some(OutputId(1)));
        assert_eq!(b.area.as_rect(), Some([0.0, 0.0, 0.5, 1.0]));
        assert_eq!(show.outputs.len(), 2, "no second display was made");
    }

    fn key(name: &str) -> MonitorKey {
        MonitorKey {
            identity: name.into(),
            raw: name.into(),
            hardware: None,
        }
    }

    #[test]
    fn corner_shapes_measure_and_square_up() {
        let r = Corners::rect(0.25, 0.0, 0.5, 0.5);
        assert_eq!(r.as_rect(), Some([0.25, 0.0, 0.5, 0.5]));
        assert_eq!(r.size_on((1920, 1080)), (960, 540));
        assert_eq!(Corners::default().size_on((1920, 1080)), (1920, 1080));
        let quad = Corners([[0.1, 0.0], [0.9, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        assert_eq!(quad.as_rect(), None);
        assert_eq!(quad.bounds(), [0.0, 0.0, 1.0, 1.0]);
        // Top edge 0.8, bottom edge 1.0 of 1000 px: averaged.
        assert_eq!(quad.size_on((1000, 1000)).0, 900);
    }

    #[test]
    fn new_visual_cues_crossfade_by_default() {
        let mut show = Show::default();
        let v = show.make_cue(CueType::Video, Some("a.mp4".into()), 0);
        assert_eq!(v.kind.media().unwrap().transition, Transition::Crossfade);
        let a = show.make_cue(CueType::Audio, Some("a.wav".into()), 0);
        assert_eq!(a.kind.media().unwrap().transition, Transition::FadeIn);
    }

    #[test]
    fn cue_numbers_increment() {
        let mut show = Show::default();
        for _ in 0..3 {
            let c = show.make_cue(CueType::Wait, None, show.cues.len());
            show.cues.push(c);
        }
        let nums: Vec<_> = show.cues.iter().map(|c| c.number.clone()).collect();
        assert_eq!(nums, vec!["1", "2", "3"]);
    }

    #[test]
    fn a_huge_or_infinite_cue_number_does_not_break_numbering_the_next() {
        let mut show = Show::default();
        for n in ["7", "inf", "1e30", "NaN", "-inf", "2.5"] {
            let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
            c.number = n.into();
            show.cues.push(c);
        }
        // Only numbers that mean something count: after 7 comes 8, not an overflow.
        assert_eq!(show.next_cue_number(), "8");
        let c = show.make_cue(CueType::Wait, None, show.cues.len());
        assert_eq!(c.number, "8");
    }

    #[test]
    fn fade_targets_previous_media() {
        let mut show = Show::default();
        let v = show.make_cue(CueType::Video, Some("a.mp4".into()), 0);
        let vid = v.id;
        show.cues.push(v);
        let f = show.make_cue(CueType::Fade, None, 1);
        match f.kind {
            CueKind::Fade(f) => assert_eq!(f.target, Some(vid)),
            _ => unreachable!(),
        }
    }

    /// A show of wait cues named by `names`.
    fn named(names: &str) -> Show {
        let mut show = Show::default();
        for n in names.chars() {
            let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
            c.name = n.to_string();
            show.cues.push(c);
        }
        show
    }

    /// The list as text: names, with children in brackets after their group.
    fn layout(show: &Show) -> String {
        show.cues
            .iter()
            .map(|c| {
                let n = c.name.as_str();
                match (&c.kind, c.parent) {
                    (CueKind::Group(_), _) => format!("G{n}:"),
                    (_, Some(_)) => format!("[{n}]"),
                    _ => n.to_string(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// `abcd` with b and c grouped into one group.
    fn grouped() -> Show {
        let mut show = named("abcd");
        let g = show.group_cue(1).unwrap();
        let gi = show.cue_index(g).unwrap();
        show.cues[gi].name = "1".into();
        assert!(show.move_into(3, g));
        show
    }

    #[test]
    fn grouping_wraps_a_cue_and_keeps_its_timing() {
        let mut show = named("abc");
        show.cues[1].pre_wait = 2.0;
        show.cues[1].continue_mode = ContinueMode::AutoFollow;
        let g = show.group_cue(1).unwrap();
        let gi = show.cue_index(g).unwrap();
        assert_eq!(layout(&show), "a GGroup of b: [b] c");
        assert_eq!(show.cues[gi].pre_wait, 2.0);
        assert_eq!(show.cues[gi].continue_mode, ContinueMode::AutoFollow);
        assert_eq!(show.cues[gi + 1].pre_wait, 0.0);
        assert_eq!(show.cues[gi + 1].continue_mode, ContinueMode::DoNotContinue);
        // Groups don't nest, and a child can't be wrapped again.
        assert!(show.group_cue(gi).is_none());
        assert!(show.group_cue(gi + 1).is_none());
    }

    #[test]
    fn blocks_and_navigation() {
        let show = grouped();
        assert_eq!(layout(&show), "a G1: [b] [c] d");
        assert_eq!(show.block_end(1), 4);
        assert_eq!(show.block_end(0), 1);
        assert_eq!(show.top_index(3), 1);
        assert_eq!(show.top_index(4), 4);
        assert_eq!(show.top_id(show.cues[3].id), show.cues[1].id);
        assert_eq!(show.next_top(2), Some(4));
        assert_eq!(show.next_top(4), None);
        assert_eq!(show.children(show.cues[1].id).len(), 2);
        assert_eq!(show.with_children(show.cues[1].id).len(), 3);
        assert!(show.children(show.cues[0].id).is_empty());
    }

    #[test]
    fn collapsed_children_are_skipped_when_stepping() {
        let mut show = grouped();
        assert_eq!(show.step_visible(1, 1), Some(2));
        if let CueKind::Group(g) = &mut show.cues[1].kind {
            g.collapsed = true;
        }
        assert!(!show.is_visible(2));
        assert_eq!(show.step_visible(1, 1), Some(4));
        assert_eq!(show.step_visible(4, -1), Some(1));
        assert_eq!(show.step_visible(4, 1), None);
    }

    #[test]
    fn the_visible_indices_are_what_is_visible_found_in_one_pass() {
        let mut show = grouped();
        let by_asking = |show: &Show| -> Vec<usize> {
            (0..show.cues.len())
                .filter(|&i| show.is_visible(i))
                .collect()
        };
        assert_eq!(show.visible_indices(), by_asking(&show));
        assert_eq!(show.visible_indices(), [0, 1, 2, 3, 4]);
        if let CueKind::Group(g) = &mut show.cues[1].kind {
            g.collapsed = true;
        }
        assert_eq!(show.visible_indices(), by_asking(&show));
        assert_eq!(
            show.visible_indices(),
            [0, 1, 4],
            "the group's children are hidden"
        );
        // A child whose group has gone is shown, as `is_visible` says.
        show.cues[2].parent = Some(CueId(9999));
        assert_eq!(show.visible_indices(), by_asking(&show));
        assert!(Show::default().visible_indices().is_empty());
    }

    #[test]
    fn new_cues_join_the_selected_group() {
        let show = grouped();
        let ids: Vec<CueId> = show.cues.iter().map(|c| c.id).collect();
        let (a, g, b, c, d) = (ids[0], ids[1], ids[2], ids[3], ids[4]);
        let slot = |sel, group| {
            let s = show.insert_slot(sel, group, 0);
            (s.at, s.parent)
        };
        assert_eq!(slot(None, false), (5, None));
        assert_eq!(slot(Some(a), false), (1, None));
        assert_eq!(slot(Some(d), false), (5, None));
        // Selecting a group adds to the end of it; a new group goes after it.
        assert_eq!(slot(Some(g), false), (4, Some(g)));
        assert_eq!(slot(Some(g), true), (4, None));
        // After a child: next to it, in its group; a new group goes after the group.
        assert_eq!(slot(Some(b), false), (3, Some(g)));
        assert_eq!(slot(Some(c), true), (4, None));
    }

    fn id_of(show: &Show, name: &str) -> CueId {
        show.cues.iter().find(|c| c.name == name).unwrap().id
    }

    #[test]
    fn dropping_cues_moves_them_and_joins_groups() {
        // Before and after another cue, several at once, in their list order.
        let mut show = grouped();
        let (a, d) = (id_of(&show, "a"), id_of(&show, "d"));
        let g = id_of(&show, "1");
        assert!(show.move_cues(&[d, a], DropAt::After(g)));
        assert_eq!(
            layout(&show),
            "G1: [b] [c] a d",
            "they keep their own order"
        );
        let mut show = grouped();
        assert!(show.move_cues(&[a], DropAt::After(d)));
        assert_eq!(layout(&show), "G1: [b] [c] d a");
        let mut show = grouped();
        assert!(show.move_cues(&[d], DropAt::Before(a)));
        assert_eq!(layout(&show), "d a G1: [b] [c]");
        // A group takes its children along; a selected child of it stays in it.
        let mut show = grouped();
        let (g, b) = (id_of(&show, "1"), id_of(&show, "b"));
        assert!(show.move_cues(&[g, b], DropAt::After(d)));
        assert_eq!(layout(&show), "a d G1: [b] [c]");
        // Into a group: at its end.
        let mut show = grouped();
        assert!(show.move_cues(&[a, d], DropAt::Into(g)));
        assert_eq!(layout(&show), "G1: [b] [c] [a] [d]");
        // Dropped by a child, a cue joins its group; a group goes beside the group.
        let mut show = grouped();
        assert!(show.move_cues(&[a], DropAt::After(b)));
        assert_eq!(layout(&show), "G1: [b] [a] [c] d");
        let mut show = named("abcd");
        let g = show.group_cue(3).unwrap();
        let (b, c) = (id_of(&show, "b"), id_of(&show, "c"));
        assert!(show.move_into(2, g));
        assert_eq!(layout(&show), "a b GGroup of d: [d] [c]");
        assert!(show.move_cues(&[b], DropAt::Before(c)));
        assert_eq!(layout(&show), "a GGroup of d: [d] [b] [c]");
        let a = id_of(&show, "a");
        // A group dropped by one of its own children stays where it is.
        assert!(!show.move_cues(&[g], DropAt::After(b)));
        // Beside a child, a group goes beside the group, not into it.
        let mut again = show.clone();
        assert!(again.move_cues(&[a], DropAt::After(c)));
        assert_eq!(layout(&again), "GGroup of d: [d] [b] [c] [a]");
        let mut grouped_a = named("abc");
        let ga = grouped_a.group_cue(0).unwrap();
        let (b2, c2) = (id_of(&grouped_a, "b"), id_of(&grouped_a, "c"));
        assert!(grouped_a.move_into(2, ga));
        assert_eq!(layout(&grouped_a), "GGroup of a: [a] [b] c");
        assert!(grouped_a.move_cues(&[c2], DropAt::Before(b2)));
        assert_eq!(layout(&grouped_a), "GGroup of a: [a] [c] [b]");
        assert!(show.move_cues(&[g], DropAt::Before(a)));
        assert_eq!(layout(&show), "GGroup of d: [d] [b] [c] a");
        // A child dropped by a top-level cue leaves its group.
        let mut show = grouped();
        assert!(show.move_cues(&[b], DropAt::After(d)));
        assert_eq!(layout(&show), "a G1: [c] d b");
    }

    #[test]
    fn shape_cues_are_saved_with_only_what_was_chosen() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Shape, None, 0);
        assert_eq!(c.kind.cue_type(), CueType::Shape);
        assert!(c.kind.media().is_some() && c.kind.file_media().is_none());
        if let CueKind::Shape(s) = &mut c.kind {
            s.shape = ShapeKind::Oval;
            s.color = [1, 2, 3, 4];
        }
        show.cues.push(c);
        let text = serde_json::to_string(&show).unwrap();
        assert!(!text.contains("\"points\""), "five points is not written");
        let back: Show = serde_json::from_str(&text).unwrap();
        let CueKind::Shape(s) = &back.cues[0].kind else {
            panic!("a shape");
        };
        assert_eq!(
            (s.shape, s.color, s.points),
            (ShapeKind::Oval, [1, 2, 3, 4], 5)
        );
        if let CueKind::Shape(s) = &mut show.cues[0].kind {
            s.points = 7;
        }
        let back: Show = serde_json::from_str(&serde_json::to_string(&show).unwrap()).unwrap();
        assert!(matches!(&back.cues[0].kind, CueKind::Shape(s) if s.points == 7));
    }

    #[test]
    fn pasted_fades_and_stops_aim_at_the_copies_or_nothing_and_a_cut_comes_back_as_it_was() {
        let mut show = named("abc");
        let ids: Vec<CueId> = show.cues.iter().map(|c| c.id).collect();
        // A stop cue aimed at "a", one aimed at "c" (outside what is copied).
        let mut stop_a = show.make_cue(CueType::Stop, None, 0);
        if let CueKind::Stop(s) = &mut stop_a.kind {
            s.target = Some(ids[0]);
        }
        let mut stop_c = show.make_cue(CueType::Stop, None, 0);
        if let CueKind::Stop(s) = &mut stop_c.kind {
            s.target = Some(ids[2]);
        }
        let (sa, sc) = (stop_a.id, stop_c.id);
        show.cues.push(stop_a);
        show.cues.push(stop_c);
        let aim = |show: &Show, id: CueId| match &show.cue(id).unwrap().kind {
            CueKind::Stop(s) => s.target,
            _ => panic!("a stop"),
        };
        // Copied with the cue it stops: the copy stops the copy.
        let copied = show.copy_cues(&[ids[0], sa]);
        let heads = show.paste_cues(&copied, None, 0, true, false);
        assert_eq!(heads.len(), 2);
        assert_eq!(
            aim(&show, heads[1]),
            Some(heads[0]),
            "aims at the pasted copy"
        );
        // Copied without it: the same show keeps the aim, another show loses it.
        let copied = show.copy_cues(&[sc]);
        let same = show.paste_cues(&copied, None, 0, true, false);
        assert_eq!(aim(&show, same[0]), Some(ids[2]));
        let mut other = named("xyz");
        let elsewhere = other.paste_cues(&copied, None, 0, false, false);
        assert_eq!(
            aim(&other, elsewhere[0]),
            None,
            "another show's cue 3 is not this one"
        );
        // A cut put back keeps its id, so what aimed at it still does.
        let mut show = named("abc");
        let ids: Vec<CueId> = show.cues.iter().map(|c| c.id).collect();
        let mut stop = show.make_cue(CueType::Stop, None, 0);
        if let CueKind::Stop(s) = &mut stop.kind {
            s.target = Some(ids[1]);
        }
        let stop_id = stop.id;
        show.cues.push(stop);
        let cut = show.copy_cues(&[ids[1]]);
        show.delete_many(&[ids[1]]);
        let back = show.paste_cues(&cut, Some(ids[0]), 0, true, true);
        assert_eq!(back, vec![ids[1]], "the same id");
        assert_eq!(aim(&show, stop_id), Some(back[0]), "still aimed at it");
        assert_eq!(layout(&show), "a b c Stop all");
        // If something else has the id, it gets a new one.
        let again = show.paste_cues(&cut, Some(ids[0]), 0, true, true);
        assert_ne!(again[0], ids[1]);
        let all: std::collections::HashSet<_> = show.cues.iter().map(|c| c.id).collect();
        assert_eq!(all.len(), show.cues.len());
        // Ids made later never collide with a kept one.
        let fresh = show.alloc_id();
        assert!(show.cues.iter().all(|c| c.id.0 != fresh));
    }

    #[test]
    fn deleting_many_cues_takes_each_group_with_its_children_in_one_pass() {
        let mut show = grouped();
        let (a, g, b, d) = (
            id_of(&show, "a"),
            id_of(&show, "1"),
            id_of(&show, "b"),
            id_of(&show, "d"),
        );
        // The group and its child, and a: the child is not removed twice.
        let (first, removed) = show.delete_many(&[g, b, a]).unwrap();
        assert_eq!(first, 0);
        assert_eq!(removed.len(), 4, "a, the group, b and c");
        assert_eq!(layout(&show), "d");
        assert!(show.cue(d).is_some());
        assert!(show.delete_many(&[g]).is_none(), "nothing left to remove");
        assert!(show.delete_many(&[]).is_none());
    }

    #[test]
    fn several_cues_are_wrapped_in_one_group_where_the_first_is() {
        // Top-level cues, even with others between them.
        let mut show = named("abcde");
        let ids: Vec<CueId> = show.cues.iter().map(|c| c.id).collect();
        show.cues[1].pre_wait = 2.0;
        let g = show.group_cues(&[ids[3], ids[1], ids[4]]).unwrap();
        assert_eq!(layout(&show), "a GGroup of b: [b] [d] [e] c");
        assert_eq!(
            show.cue(g).unwrap().pre_wait,
            2.0,
            "the first's timing is the group's"
        );
        assert!(show.children(g).iter().all(|c| c.parent == Some(g)));
        // A child of another group comes out of it; groups among them are left out.
        let mut show = grouped();
        let (a, g1, b, d) = (
            id_of(&show, "a"),
            id_of(&show, "1"),
            id_of(&show, "b"),
            id_of(&show, "d"),
        );
        let _group = show.group_cues(&[a, g1, b, d]).unwrap();
        assert_eq!(layout(&show), "GGroup of a: [a] [b] [d] G1: [c]");
        assert!(show.cue(g1).unwrap().parent.is_none());
        // Nothing to group: only groups, or nothing.
        let mut show = grouped();
        let g1 = id_of(&show, "1");
        assert!(show.group_cues(&[g1]).is_none());
        assert!(show.group_cues(&[]).is_none());
        assert_eq!(layout(&show), "a G1: [b] [c] d");
        // A single cue is just wrapped, as before.
        let a = id_of(&show, "a");
        assert!(show.group_cues(&[a]).is_some());
        assert_eq!(layout(&show), "GGroup of a: [a] G1: [b] [c] d");
    }

    #[test]
    fn copied_cues_paste_with_new_ids_after_the_selected_cue_or_into_a_group() {
        let mut show = grouped();
        assert_eq!(layout(&show), "a G1: [b] [c] d");
        let (a, g, b, d) = (
            id_of(&show, "a"),
            id_of(&show, "1"),
            id_of(&show, "b"),
            id_of(&show, "d"),
        );
        show.cue_mut(a).unwrap().hotkey = Some("F".into());
        let copied = show.copy_cues(&[a]);
        assert_eq!(copied.len(), 1);
        // After a top-level cue.
        let heads = show.paste_cues(&copied, Some(d), 0, true, false);
        assert_eq!(layout(&show), "a G1: [b] [c] d a");
        assert_eq!(heads.len(), 1);
        let pasted = show.cue(heads[0]).unwrap();
        assert!(pasted.id != a && pasted.hotkey.is_none() && pasted.parent.is_none());
        assert_eq!(
            show.cue(a).unwrap().hotkey.as_deref(),
            Some("F"),
            "the original keeps its key"
        );
        let ids: std::collections::HashSet<_> = show.cues.iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), show.cues.len(), "every id is its own");
        // Into a selected group: at its end; after a child: beside it.
        let mut show = grouped();
        let copied = show.copy_cues(&[a]);
        show.paste_cues(&copied, Some(g), 0, true, false);
        assert_eq!(layout(&show), "a G1: [b] [c] [a] d");
        let mut show = grouped();
        show.paste_cues(&copied, Some(b), 0, true, false);
        assert_eq!(layout(&show), "a G1: [b] [a] [c] d");
        // A group is copied with its children, and not twice when both are picked.
        let c = show.copy_cues(&[b, g]);
        assert_eq!(c.len(), 4, "the group, b, a (pasted) and c");
        let mut show = grouped();
        let copied = show.copy_cues(&[g, b]);
        assert_eq!(copied.len(), 3);
        // Pasted with a group selected, a group goes after it, not into it.
        let heads = show.paste_cues(&copied, Some(g), 0, true, false);
        assert_eq!(layout(&show), "a G1: [b] [c] G1: [b] [c] d");
        assert_eq!(heads.len(), 1);
        let new_group = show.cue(heads[0]).unwrap();
        assert!(new_group.id != g);
        assert_eq!(show.children(new_group.id).len(), 2, "its own children");
        assert!(show.children(new_group.id).iter().all(|k| k.id != b));
        // Several cues keep their order; a child on its own comes in as a cue.
        let mut show = grouped();
        let copied = show.copy_cues(&[d, a]);
        assert_eq!(
            copied.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["a", "d"]
        );
        show.paste_cues(&copied, Some(d), 0, true, false);
        assert_eq!(layout(&show), "a G1: [b] [c] d a d");
        let lone = show.copy_cues(&[b]);
        show.paste_cues(&lone, Some(d), 0, true, false);
        assert_eq!(layout(&show), "a G1: [b] [c] d b a d");
        assert!(show.paste_cues(&[], Some(d), 0, true, false).is_empty());
    }

    #[test]
    fn a_cue_pasted_into_another_show_gets_a_display_that_show_has() {
        let mut from = Show::default();
        let second = from.add_display();
        let audio = from.add_audio_output();
        let mut c = from.make_cue(CueType::Video, None, 0);
        let m = c.kind.media_mut().unwrap();
        m.output = Some(second);
        m.audio_output = Some(audio);
        let id = c.id;
        from.cues.push(c);
        let copied = from.copy_cues(&[id]);
        let mut to = Show::default();
        let only = to.outputs[0].id;
        let heads = to.paste_cues(&copied, None, 0, false, false);
        let m = to.cue(heads[0]).unwrap().kind.media().unwrap();
        assert_eq!(m.output, Some(only));
        assert_eq!(m.audio_output, None);
        // Into its own show nothing is changed.
        let again = from.paste_cues(&copied, Some(id), 0, true, false);
        let m = from.cue(again[0]).unwrap().kind.media().unwrap();
        assert_eq!((m.output, m.audio_output), (Some(second), Some(audio)));
    }

    #[test]
    fn dropping_cues_where_they_cannot_go_changes_nothing() {
        let mut show = grouped();
        let (g, b, c) = (id_of(&show, "1"), id_of(&show, "b"), id_of(&show, "c"));
        let other = show.group_cue(0).unwrap();
        let before = layout(&show);
        assert!(
            !show.move_cues(&[other], DropAt::Into(g)),
            "groups don't nest"
        );
        assert!(
            !show.move_cues(&[g], DropAt::After(b)),
            "not beside its own child"
        );
        assert!(!show.move_cues(&[b], DropAt::Before(b)));
        assert!(!show.move_cues(&[g], DropAt::Into(g)));
        assert!(!show.move_cues(&[c], DropAt::Into(b)), "b is not a group");
        assert!(!show.move_cues(&[CueId(9999)], DropAt::After(b)));
        assert!(!show.move_cues(&[c], DropAt::After(CueId(9999))));
        assert!(!show.move_cues(&[], DropAt::After(b)));
        assert_eq!(layout(&show), before);
    }

    #[test]
    fn any_drop_keeps_every_cue_once_and_children_in_their_groups() {
        let mut show = grouped();
        let all: Vec<CueId> = show.cues.iter().map(|c| c.id).collect();
        let picks = [
            vec![all[0]],
            vec![all[2], all[4]],
            vec![all[1]],
            vec![all[3], all[0]],
            vec![all[1], all[2], all[4]],
        ];
        for &t in &all {
            for at in [DropAt::Before(t), DropAt::After(t), DropAt::Into(t)] {
                for pick in &picks {
                    show.move_cues(pick, at);
                    let mut now: Vec<u64> = show.cues.iter().map(|c| c.id.0).collect();
                    now.sort();
                    let mut was: Vec<u64> = all.iter().map(|c| c.0).collect();
                    was.sort();
                    assert_eq!(now, was);
                    for (i, c) in show.cues.iter().enumerate() {
                        if let Some(p) = c.parent {
                            let g = show.cue_index(p).expect("a child's group exists");
                            assert!(g < i && show.is_group(g), "{}", layout(&show));
                            assert!(
                                show.cues[g + 1..=i].iter().all(|k| k.parent == Some(p)),
                                "{}",
                                layout(&show)
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn moving_top_level_cues_and_groups() {
        let mut show = grouped();
        // A top-level cue steps over a whole group.
        assert_eq!(show.move_cue(4, -1), Some(1));
        assert_eq!(layout(&show), "a d G1: [b] [c]");
        assert_eq!(show.move_cue(1, 1), Some(4));
        assert_eq!(layout(&show), "a G1: [b] [c] d");
        // A group moves with its children.
        assert_eq!(show.move_cue(1, -1), Some(0));
        assert_eq!(layout(&show), "G1: [b] [c] a d");
        assert_eq!(show.move_cue(0, 1), Some(1));
        assert_eq!(layout(&show), "a G1: [b] [c] d");
        // The ends of the list stop.
        assert_eq!(show.move_cue(0, -1), None);
        assert_eq!(show.move_cue(4, 1), None);
        assert_eq!(layout(&show), "a G1: [b] [c] d");
    }

    #[test]
    fn moving_children_within_and_out_of_a_group() {
        let mut show = grouped();
        assert_eq!(show.move_cue(2, 1), Some(3));
        assert_eq!(layout(&show), "a G1: [c] [b] d");
        assert_eq!(show.move_cue(3, -1), Some(2));
        assert_eq!(layout(&show), "a G1: [b] [c] d");
        // Up from the first child leaves above the group; down from the last, below it.
        assert_eq!(show.move_cue(2, -1), Some(1));
        assert_eq!(layout(&show), "a b G1: [c] d");
        let mut show = grouped();
        assert_eq!(show.move_cue(3, 1), Some(3));
        assert_eq!(layout(&show), "a G1: [b] c d");
    }

    #[test]
    fn moving_cues_into_and_out_of_groups() {
        let mut show = grouped();
        let g = show.cues[1].id;
        assert!(show.move_out(2));
        assert_eq!(layout(&show), "a G1: [c] b d");
        assert!(!show.move_out(3), "already top-level");
        assert!(show.move_into(0, g));
        assert_eq!(layout(&show), "G1: [c] [a] b d");
        assert!(!show.move_into(0, g), "a group can't go into a group");
        let c = show.cues[1].id;
        assert!(!show.move_into(1, c), "target must be a group");
        assert!(!show.move_into(1, g), "already a child");
    }

    #[test]
    fn ungrouping_frees_the_children() {
        let mut show = grouped();
        show.ungroup(1);
        assert_eq!(layout(&show), "a b c d");
        assert!(show.cues.iter().all(|c| c.parent.is_none()));
    }

    #[test]
    fn duplicating_and_deleting_blocks() {
        let mut show = grouped();
        let first = show.duplicate(1);
        assert_eq!(layout(&show), "a G1: [b] [c] G1: [b] [c] d");
        let copy = show.cue_index(first).unwrap();
        assert_eq!(show.children(first).len(), 2);
        assert!(show.children(first).iter().all(|c| c.parent == Some(first)));
        let mut ids: Vec<_> = show.cues.iter().map(|c| c.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), show.cues.len(), "ids must stay unique");
        let mut nums: Vec<_> = show.cues.iter().map(|c| c.number.clone()).collect();
        nums.sort();
        nums.dedup();
        assert_eq!(nums.len(), show.cues.len(), "cue numbers must stay unique");
        assert_eq!(show.delete(copy).len(), 3);
        assert_eq!(layout(&show), "a G1: [b] [c] d");

        // A child copies next to itself, in the same group.
        show.duplicate(2);
        assert_eq!(layout(&show), "a G1: [b] [b] [c] d");
        assert_eq!(show.delete(2).len(), 1);
        assert_eq!(layout(&show), "a G1: [b] [c] d");
    }

    #[test]
    fn load_repairs_broken_groups() {
        let mut show = grouped();
        let g = show.cues[1].id;
        show.cues[0].parent = Some(g); // before its group
        show.cues[4].parent = Some(show.cues[0].id); // parent isn't a group
        show.cues[3].parent = Some(CueId(9999)); // parent doesn't exist
        show.normalize_groups();
        assert_eq!(layout(&show), "a G1: [b] c d");
        // A group inside a group is flattened.
        let mut show = grouped();
        let g = show.cues[1].id;
        let mut inner = show.make_cue(CueType::Group, None, 3);
        inner.parent = Some(g);
        show.cues.insert(3, inner);
        show.normalize_groups();
        assert!(show.cues[3].parent.is_none());
    }

    #[test]
    fn groups_roundtrip_through_the_show_file() {
        let dir = std::env::temp_dir().join("newq_test_groups");
        std::fs::create_dir_all(&dir).unwrap();
        let mut show = grouped();
        if let CueKind::Group(g) = &mut show.cues[1].kind {
            g.mode = GroupMode::Playlist;
            g.collapsed = true;
        }
        let path = dir.join("groups.newq");
        show.save(&path).unwrap();
        let loaded = Show::load(&path).unwrap();
        assert_eq!(layout(&loaded), "a G1: [b] [c] d");
        match &loaded.cues[1].kind {
            CueKind::Group(g) => assert_eq!((g.mode, g.collapsed), (GroupMode::Playlist, true)),
            _ => unreachable!(),
        }
        // Top-level cues don't carry a parent field, so old shows are unchanged.
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("\"parent\"").count(), 2);
    }

    #[test]
    fn transforms_default_to_nothing_and_stay_out_of_old_files() {
        let mut show = Show::default();
        let cue = show.make_cue(CueType::Video, Some("a.mp4".into()), 0);
        let json = serde_json::to_string(&cue).unwrap();
        assert!(
            !json.contains("transform"),
            "identity should not be written: {json}"
        );
        // A file from before transforms loads with the identity.
        let back: Cue = serde_json::from_str(&json).unwrap();
        assert!(back.kind.media().unwrap().transform.is_identity());
        // A partial transform fills in the rest.
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["kind"]["Video"]["transform"] = serde_json::json!({"rotation": 15.0});
        let t = serde_json::from_value::<Cue>(v).unwrap();
        let t = t.kind.media().unwrap().transform;
        assert_eq!((t.rotation, t.scale_x, t.scale_y), (15.0, 1.0, 1.0));
    }

    #[test]
    fn motion_and_fade_targets_default_empty_stay_out_of_old_files_and_evaluate() {
        let mut show = Show::default();
        let mut cue = show.make_cue(CueType::Video, Some("a.mp4".into()), 0);
        let json = serde_json::to_string(&cue).unwrap();
        assert!(!json.contains("motion"), "{json}");
        let fade = show.make_cue(CueType::Fade, None, 0);
        let json = serde_json::to_string(&fade).unwrap();
        assert!(
            !json.contains("geometry") && !json.contains("matrix"),
            "{json}"
        );
        let back: Cue = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&back).unwrap(), json);

        let m = cue.kind.media_mut().unwrap();
        m.transform.x = 0.25;
        m.transform.scale_x = 1.5;
        m.motion.rotation = Some(Animated::new(0.0));
        m.motion.rotation.as_mut().unwrap().set_key(0.0, 0.0);
        m.motion.rotation.as_mut().unwrap().set_key(2.0, 90.0);
        let t = m.motion.transform_at(&m.transform, 1.0);
        assert!((t.rotation - 45.0).abs() < 1.0, "{}", t.rotation);
        assert_eq!((t.x, t.scale_x), (0.25, 1.5), "untracked values stay");
        assert_eq!(m.motion.opacity_at(0.7, 1.0), 0.7);
        // It round-trips.
        let json = serde_json::to_string(&cue).unwrap();
        assert!(json.contains("motion"));
        let back: Cue = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&back).unwrap(), json);
    }

    #[test]
    fn osc_feedback_defaults_off_and_old_files_load() {
        let show = Show::default();
        let json = serde_json::to_string(&show).unwrap();
        assert!(!json.contains("osc_feedback"), "{json}");
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["remote"] = serde_json::json!({"osc": true});
        let old: Show = serde_json::from_value(v).unwrap();
        assert!(old.remote.osc && old.remote.osc_feedback.is_empty());
        let mut on = Show::default();
        on.remote.osc_feedback = "10.0.0.5:9000".into();
        let back: Show = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert_eq!(back.remote.osc_feedback, "10.0.0.5:9000");
    }

    #[test]
    fn a_program_send_cue_round_trips() {
        let mut show = Show::default();
        let mut cue = show.make_cue(CueType::Send, None, 0);
        if let CueKind::Send(s) = &mut cue.kind {
            s.target = SendTarget::Script(ScriptOut {
                command: "lights".into(),
                args: "--scene 4".into(),
            });
        }
        let back: Cue = serde_json::from_str(&serde_json::to_string(&cue).unwrap()).unwrap();
        let CueKind::Send(s) = back.kind else {
            panic!("not a send cue")
        };
        assert!(matches!(s.target, SendTarget::Script(ref x) if x.args == "--scene 4"));
    }

    #[test]
    fn a_timecode_cues_ltc_and_drop_frame_stay_out_of_files_unless_set() {
        // A 0.29 timecode cue: MTC only, 29.97 counted without dropping.
        let old = r#"{"port":"Desk","rate":"Fps2997","start":"01:00:00:00","duration":0.0}"#;
        let t: TimecodeCue = serde_json::from_str(old).unwrap();
        assert_eq!(t.sends, TimecodeSends::Mtc);
        assert!(!t.drop_frame && t.ltc_output.is_none());
        assert_eq!((t.ltc_channel, t.ltc_db), (0, LTC_DB));
        // Written back, it is what it was.
        assert_eq!(
            serde_json::to_value(&t).unwrap(),
            serde_json::from_str::<serde_json::Value>(old).unwrap()
        );
        // LTC on channel 3 of an output, drop frame: written and read back.
        let set = TimecodeCue {
            sends: TimecodeSends::Both,
            drop_frame: true,
            ltc_output: Some(AudioOutputId(7)),
            ltc_channel: 2,
            ltc_db: -18.0,
            ..t
        };
        let json = serde_json::to_string(&set).unwrap();
        assert_eq!(serde_json::from_str::<TimecodeCue>(&json).unwrap(), set);
        // What a later NewQ sends that this one doesn't know is MTC, as before.
        for sends in [r#""Smpte2110""#, r#"{"Aes":{"channel":3}}"#, "2"] {
            let later = format!(r#"{{"port":null,"sends":{sends}}}"#);
            let t: TimecodeCue = serde_json::from_str(&later).unwrap();
            assert_eq!(t.sends, TimecodeSends::Mtc, "{sends}");
        }
    }

    #[test]
    fn a_timecode_cue_round_trips_and_old_files_without_one_are_unaffected() {
        let mut show = Show::default();
        let mut cue = show.make_cue(CueType::Timecode, None, 0);
        assert_eq!(cue.kind.cue_type(), CueType::Timecode);
        if let CueKind::Timecode(t) = &mut cue.kind {
            t.port = Some("Desk".into());
            t.start = Timecode::new(10, 0, 0, 0);
            t.rate = crate::timecode::Rate::Fps2997;
            t.duration = 90.0;
        }
        let json = serde_json::to_string(&cue).unwrap();
        assert!(json.contains("10:00:00:00"), "{json}");
        let back: Cue = serde_json::from_str(&json).unwrap();
        let CueKind::Timecode(t) = back.kind else {
            panic!("not a timecode cue")
        };
        assert_eq!((t.duration, t.rate), (90.0, crate::timecode::Rate::Fps2997));
        // Fields left out take their defaults.
        let bare: TimecodeCue = serde_json::from_str(r#"{"port":null}"#).unwrap();
        assert_eq!((bare.duration, bare.start), (0.0, Timecode::default()));
    }

    #[test]
    fn following_ltc_is_left_out_of_files_unless_set() {
        // Another remote setting on: the file says that, and nothing of LTC.
        let mut show = Show::default();
        show.remote.midi = true;
        show.remote.mtc = true;
        let json = serde_json::to_string(&show).unwrap();
        assert!(
            json.contains("\"mtc\":true") && !json.contains("ltc"),
            "{json}"
        );
        let back: Show = serde_json::from_str(&json).unwrap();
        assert!(!back.remote.ltc && back.remote.follows_timecode());
        // A 0.29 file's remote settings, written in full, load with LTC off.
        let old = r#"{"osc":false,"osc_port":53000,"midi":true,"midi_port":"Desk",
            "midi_channel":null,"msc_device":null,"mtc":true,"web":false,"web_port":8080,
            "web_pin":"","osc_feedback":""}"#;
        let r: RemoteSettings = serde_json::from_str(old).unwrap();
        assert!(r.mtc && !r.ltc);
        show.remote.ltc = true;
        let json = serde_json::to_string(&show).unwrap();
        assert!(json.contains("\"ltc\":true"), "{json}");
        assert!(serde_json::from_str::<Show>(&json).unwrap().remote.ltc);
        // LTC alone needs no MIDI input.
        let ltc_only = RemoteSettings {
            ltc: true,
            ..RemoteSettings::default()
        };
        assert!(ltc_only.follows_timecode());
        assert!(!RemoteSettings::default().follows_timecode());
    }

    #[test]
    fn the_go_guard_is_off_and_left_out_of_files_unless_set() {
        let show = Show::default();
        assert_eq!(show.go_guard_ms, 0);
        let json = serde_json::to_string(&show).unwrap();
        assert!(!json.contains("go_guard"), "{json}");
        // A file from before it loads with it off.
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.go_guard_ms, 0);
        let on = Show {
            go_guard_ms: 250,
            ..Show::default()
        };
        let json = serde_json::to_string(&on).unwrap();
        assert!(json.contains("\"go_guard_ms\":250"), "{json}");
        assert_eq!(
            serde_json::from_str::<Show>(&json).unwrap().go_guard_ms,
            250
        );
    }

    #[test]
    fn remote_settings_default_off_and_stay_out_of_old_files() {
        let show = Show::default();
        assert!(!show.remote.osc && !show.remote.midi);
        let json = serde_json::to_string(&show).unwrap();
        assert!(!json.contains("remote"), "{json}");
        // An old file has no such field and loads with everything off.
        let back: Show = serde_json::from_str(&json).unwrap();
        assert!(back.remote.is_default());
        // Settings survive a round trip, and a partial object fills in the rest.
        let mut on = Show::default();
        on.remote.osc = true;
        on.remote.midi_channel = Some(3);
        let back: Show = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(
            back.remote.osc && back.remote.midi_channel == Some(3) && back.remote.osc_port == 53000
        );
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["remote"] = serde_json::json!({"osc": true});
        let part: Show = serde_json::from_value(v).unwrap();
        assert!(part.remote.osc && !part.remote.midi && part.remote.osc_port == 53000);
        // MTC's 29.97 is non-drop unless set, and written only when set.
        assert!(!part.remote.mtc_drop);
        let mut mtc = Show::default();
        mtc.remote.mtc = true;
        let json = serde_json::to_string(&mtc).unwrap();
        assert!(!json.contains("mtc_drop"), "{json}");
        mtc.remote.mtc_drop = true;
        let json = serde_json::to_string(&mtc).unwrap();
        assert!(json.contains(r#""mtc_drop":true"#), "{json}");
        let back: Show = serde_json::from_str(&json).unwrap();
        assert!(back.remote.mtc_drop);
    }

    #[test]
    fn triggers_default_off_and_stay_out_of_old_files() {
        let mut show = Show::default();
        let a = show.make_cue(CueType::Wait, None, 0);
        let json = serde_json::to_string(&a).unwrap();
        assert!(
            !json.contains("hotkey") && !json.contains("midi_note") && !json.contains("cart"),
            "{json}"
        );
        // An old file (no such fields) loads with none set.
        let back: Cue = serde_json::from_str(&json).unwrap();
        assert!(back.hotkey.is_none() && back.midi_note.is_none() && !back.cart);
        // Set ones round-trip.
        let mut b = a.clone();
        b.hotkey = Some("F4".into());
        b.midi_note = Some(36);
        b.cart = true;
        let back: Cue = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!(back.hotkey.as_deref(), Some("F4"));
        assert_eq!((back.midi_note, back.cart), (Some(36), true));
    }

    #[test]
    fn timecode_triggers_default_off_and_stay_out_of_old_files() {
        let mut show = Show::default();
        let mut cue = show.make_cue(CueType::Wait, None, 0);
        let json = serde_json::to_string(&cue).unwrap();
        assert!(!json.contains("timecode"), "{json}");
        assert!(
            serde_json::from_str::<Cue>(&json)
                .unwrap()
                .timecode
                .is_none()
        );
        cue.timecode = Some(Timecode::new(1, 0, 5, 12));
        let json = serde_json::to_string(&cue).unwrap();
        assert!(json.contains("\"timecode\":\"01:00:05:12\""), "{json}");
        let back: Cue = serde_json::from_str(&json).unwrap();
        assert_eq!(back.timecode, Some(Timecode::new(1, 0, 5, 12)));
        // Following MIDI Time Code is off, and absent from files, by default.
        assert!(!RemoteSettings::default().mtc);
        let part: RemoteSettings = serde_json::from_str("{\"midi\":true}").unwrap();
        assert!(part.midi && !part.mtc);
        let on = RemoteSettings {
            mtc: true,
            ..RemoteSettings::default()
        };
        assert!(!on.is_default());
        let back: RemoteSettings =
            serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.mtc);
    }

    #[test]
    fn send_cues_round_trip_and_old_files_are_unaffected() {
        let mut show = Show::default();
        let wait = show.make_cue(CueType::Wait, None, 0);
        show.cues.push(wait);
        let before = serde_json::to_string(&show).unwrap();
        assert!(!before.contains("Send"), "{before}");

        let mut osc = show.make_cue(CueType::Send, None, 1);
        assert_eq!(osc.kind.cue_type(), CueType::Send);
        if let CueKind::Send(s) = &mut osc.kind {
            s.target = SendTarget::Osc(OscOut {
                host: "10.0.0.9".into(),
                port: 8000,
                address: "/cue/1/start".into(),
                args: "1 hello".into(),
            });
        }
        let mut midi = show.make_cue(CueType::Send, None, 2);
        if let CueKind::Send(s) = &mut midi.kind {
            s.target = SendTarget::Midi(MidiOut {
                port: Some("Desk".into()),
                kind: MidiKind::ShowControl(MscCommand::Go),
                cue: "12".into(),
                ..MidiOut::default()
            });
        }
        show.cues.push(osc.clone());
        show.cues.push(midi.clone());
        let back: Show = serde_json::from_str(&serde_json::to_string(&show).unwrap()).unwrap();
        let (CueKind::Send(a), CueKind::Send(b)) = (&back.cues[1].kind, &back.cues[2].kind) else {
            panic!("not send cues");
        };
        assert_eq!(
            a.target,
            match &osc.kind {
                CueKind::Send(s) => s.target.clone(),
                _ => unreachable!(),
            }
        );
        assert_eq!(
            b.target,
            match &midi.kind {
                CueKind::Send(s) => s.target.clone(),
                _ => unreachable!(),
            }
        );
        // A hand-written OSC cue may leave out the arguments.
        let part: OscOut = serde_json::from_str(r#"{"host":"h","port":1,"address":"/a"}"#).unwrap();
        assert_eq!(part.args, "");
        // They have no media, so nothing is preloaded or probed for them.
        assert!(osc.kind.media().is_none() && !osc.kind.preloads());
    }

    #[test]
    fn web_remote_settings_default_off_and_stay_out_of_old_files() {
        let d = RemoteSettings::default();
        assert!(!d.web && d.web_port == 8080 && d.web_pin.is_empty());
        assert!(d.is_default());
        let part: RemoteSettings = serde_json::from_str("{\"osc\":true}").unwrap();
        assert!(part.osc && !part.web && part.web_port == 8080);
        let on = RemoteSettings {
            web: true,
            web_port: 9000,
            web_pin: "4821".into(),
            ..RemoteSettings::default()
        };
        assert!(!on.is_default());
        let back: RemoteSettings =
            serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.web && back.web_port == 9000 && back.web_pin == "4821");
        // A show that doesn't use it says nothing about it.
        let json = serde_json::to_string(&Show::default()).unwrap();
        assert!(!json.contains("web"), "{json}");
    }

    #[test]
    fn a_key_or_note_fires_one_cue() {
        let mut show = Show::default();
        let mut ids = Vec::new();
        for i in 0..3 {
            let c = show.make_cue(CueType::Wait, None, i);
            ids.push(c.id);
            show.cues.push(c);
        }
        show.set_hotkey(ids[0], Some("Q".into()));
        show.set_midi_note(ids[0], Some(60));
        assert_eq!(show.cue_for_hotkey("Q"), Some(ids[0]));
        assert_eq!(show.cue_for_note(60), Some(ids[0]));
        // Giving the same key or note to another cue takes it over.
        show.set_hotkey(ids[1], Some("Q".into()));
        show.set_midi_note(ids[1], Some(60));
        assert_eq!(show.cue_for_hotkey("Q"), Some(ids[1]));
        assert_eq!(show.cue_for_note(60), Some(ids[1]));
        assert!(show.cues[0].hotkey.is_none() && show.cues[0].midi_note.is_none());
        // Clearing leaves the others alone.
        show.set_hotkey(ids[1], None);
        assert_eq!(show.cue_for_hotkey("Q"), None);
        assert_eq!(show.cue_for_note(60), Some(ids[1]));
        // A copy of a cue doesn't inherit its triggers (it would fight for them).
        show.set_hotkey(ids[2], Some("W".into()));
        show.cues[2].cart = true;
        let copy = show.duplicate(2);
        let c = show.cue(copy).unwrap();
        assert!(c.hotkey.is_none() && c.midi_note.is_none() && c.cart);
        assert_eq!(show.cue_for_hotkey("W"), Some(ids[2]));
    }

    #[test]
    fn clock_and_timer_cues_round_trip_and_plain_text_is_written_as_before() {
        let mut show = Show::default();
        let text = show.make_cue(CueType::Text, None, 0);
        show.cues.push(text);
        let plain = serde_json::to_string(&show).unwrap();
        assert!(!plain.contains("source"), "{plain}");
        // A file from before live text loads as typed text.
        let back: Show = serde_json::from_str(&plain).unwrap();
        let CueKind::Text(t) = &back.cues[0].kind else {
            panic!("not text");
        };
        assert_eq!(t.source, TextSource::Static);

        let clock = show.make_cue(CueType::Clock, None, 1);
        let timer = show.make_cue(CueType::Timer, None, 2);
        assert_eq!(clock.kind.cue_type(), CueType::Text);
        show.cues.push(clock);
        show.cues.push(timer);
        let back: Show = serde_json::from_str(&serde_json::to_string(&show).unwrap()).unwrap();
        let sources: Vec<TextSource> = back
            .cues
            .iter()
            .map(|c| match &c.kind {
                CueKind::Text(t) => t.source,
                _ => panic!("not text"),
            })
            .collect();
        assert_eq!(sources[0], TextSource::Static);
        assert!(matches!(sources[1], TextSource::Clock { hour24: true, .. }));
        assert_eq!(
            sources[2],
            TextSource::Timer {
                total: 600.0,
                up: false,
                warn: 60.0
            }
        );
    }

    #[test]
    fn projector_and_network_cues_round_trip_and_old_send_cues_are_unaffected() {
        let mut show = Show::default();
        let mut osc = show.make_cue(CueType::Send, None, 0);
        osc.name = "osc".into();
        show.cues.push(osc);
        let before = serde_json::to_string(&show).unwrap();
        assert!(
            !before.contains("Projector") && !before.contains("Network"),
            "{before}"
        );

        for target in [
            SendTarget::Projector(ProjectorOut {
                host: "10.1.1.5".into(),
                password: "secret".into(),
                action: ProjectorAction::Input(32),
                ..ProjectorOut::default()
            }),
            SendTarget::Network(NetworkOut {
                host: "10.1.1.6".into(),
                port: 1024,
                tcp: false,
                payload: "\\x02PON\\x03".into(),
            }),
        ] {
            let mut cue = show.make_cue(CueType::Send, None, 1);
            cue.kind = CueKind::Send(SendCue {
                target: target.clone(),
            });
            let mut one = Show::default();
            one.cues.push(cue);
            let back: Show = serde_json::from_str(&serde_json::to_string(&one).unwrap()).unwrap();
            let CueKind::Send(s) = &back.cues[0].kind else {
                panic!("not a send cue");
            };
            assert_eq!(s.target, target);
        }
        // A projector saved with no password field loads without one.
        let json = r#"{"host":"h","port":4352,"action":"PowerOff"}"#;
        let p: ProjectorOut = serde_json::from_str(json).unwrap();
        assert_eq!(
            (p.password.as_str(), p.action),
            ("", ProjectorAction::PowerOff)
        );
        assert_eq!(input_name(31), "Digital 1");
        assert_eq!(ProjectorAction::Input(52).label(), "Input Network 2");
    }

    #[test]
    fn camera_cues_round_trip_and_old_files_are_unaffected() {
        let mut show = Show::default();
        // A show with no camera cue is written exactly as before.
        let wait = show.make_cue(CueType::Wait, None, 0);
        show.cues.push(wait);
        let before = serde_json::to_string(&show).unwrap();
        assert!(!before.contains("Camera"), "{before}");

        let mut cue = show.make_cue(CueType::Camera, None, 1);
        assert_eq!(cue.kind.cue_type(), CueType::Camera);
        if let CueKind::Camera(c) = &mut cue.kind {
            c.device = "/dev/video2".into();
            c.fps = 25;
            c.media.end = Some(10.0);
        }
        show.cues.push(cue);
        let json = serde_json::to_string(&show).unwrap();
        let back: Show = serde_json::from_str(&json).unwrap();
        let CueKind::Camera(c) = &back.cues[1].kind else {
            panic!("not a camera cue");
        };
        assert_eq!(
            (c.device.as_str(), c.width, c.height, c.fps),
            ("/dev/video2", 1280, 720, 25)
        );
        assert_eq!(c.media.end, Some(10.0));
        // It has the media settings other visual cues have, but reads no file.
        assert!(back.cues[1].kind.media().is_some() && back.cues[1].kind.file_media().is_none());
        assert!(back.cues[1].kind.preloads());
    }

    #[test]
    fn delays_default_to_none_stay_out_of_old_files_and_add_up() {
        let mut show = Show::default();
        let json = serde_json::to_string(&show).unwrap();
        assert!(
            !json.contains("sync") && !json.contains("delay_ms"),
            "{json}"
        );
        assert_eq!(
            (show.audio_delay_ms(None), show.video_delay_ms(None)),
            (0, 0)
        );
        // An old file has none of these and loads as no delay.
        let old: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(old.sync, SyncSettings::default());

        let out = show.outputs[0].id;
        let first = show.add_audio_output();
        let second = show.add_audio_output();
        show.sync = SyncSettings {
            audio_ms: 40,
            video_ms: 100,
        };
        show.audio_outputs[1].delay_ms = 25;
        show.outputs[0].delay_ms = 20;
        // No output chosen means the first, the default.
        assert_eq!(show.audio_delay_ms(None), 40);
        assert_eq!(show.audio_delay_ms(Some(first)), 40);
        assert_eq!(show.audio_delay_ms(Some(second)), 65);
        assert_eq!(show.video_delay_ms(Some(out)), 120);
        assert_eq!(show.video_delay_ms(None), 100);
        show.sync.audio_ms = MAX_DELAY_MS;
        assert_eq!(show.audio_delay_ms(Some(second)), MAX_DELAY_MS);

        let back: Show = serde_json::from_str(&serde_json::to_string(&show).unwrap()).unwrap();
        assert_eq!(back.sync, show.sync);
        assert_eq!(back.audio_outputs, show.audio_outputs);
        assert_eq!(back.outputs[0].delay_ms, 20);
    }

    #[test]
    fn audio_outputs_default_empty_and_stay_out_of_old_files() {
        let mut show = Show::default();
        let cue = show.make_cue(CueType::Audio, Some("a.wav".into()), 0);
        let json = serde_json::to_string(&show).unwrap();
        assert!(!json.contains("audio_outputs"), "{json}");
        let cue_json = serde_json::to_string(&cue).unwrap();
        assert!(!cue_json.contains("audio_output") && !cue_json.contains("audio_channel"));
        let back: Cue = serde_json::from_str(&cue_json).unwrap();
        let m = back.kind.media().unwrap();
        assert_eq!((m.audio_output, m.audio_channel), (None, 0));
    }

    #[test]
    fn audio_outputs_round_trip_and_removal_resets_cues() {
        let dir = std::env::temp_dir().join("newq_test_audio_outputs");
        std::fs::create_dir_all(&dir).unwrap();
        let mut show = Show::default();
        let pa = show.add_audio_output();
        let monitor = show.add_audio_output();
        show.audio_outputs[1].device = Some("USB Interface".into());
        let mut cue = show.make_cue(CueType::Audio, Some("a.wav".into()), 0);
        {
            let m = cue.kind.media_mut().unwrap();
            m.audio_output = Some(monitor);
            m.audio_channel = 2;
        }
        show.cues.push(cue);
        let path = dir.join("audio.newq");
        show.save(&path).unwrap();
        let mut loaded = Show::load(&path).unwrap();
        assert_eq!(loaded.audio_outputs, show.audio_outputs);
        assert_eq!(loaded.audio_outputs[0].name, "Audio 1");
        assert_eq!(
            loaded.audio_outputs[1].device.as_deref(),
            Some("USB Interface")
        );
        let m = loaded.cues[0].kind.media().unwrap();
        assert_eq!((m.audio_output, m.audio_channel), (Some(monitor), 2));
        // Ids stay unique across everything the show numbers.
        let fresh = loaded.alloc_id();
        assert!(fresh > pa.0 && fresh > monitor.0);
        // Removing an output sends its cues back to the default.
        loaded.remove_audio_output(monitor);
        assert_eq!(loaded.audio_outputs.len(), 1);
        assert_eq!(loaded.cues[0].kind.media().unwrap().audio_output, None);
        assert!(loaded.audio_outputs.iter().any(|o| o.id == pa));
        assert!(!loaded.audio_outputs.iter().any(|o| o.id == monitor));
    }

    #[test]
    fn armed_defaults_on_and_only_a_disarmed_cue_is_written() {
        let mut show = Show::default();
        let mut cue = show.make_cue(CueType::Wait, None, 0);
        assert!(cue.armed);
        let json = serde_json::to_string(&cue).unwrap();
        assert!(!json.contains("armed"), "{json}");
        let back: Cue = serde_json::from_str(&json).unwrap();
        assert!(back.armed, "old files have no field and load armed");
        cue.armed = false;
        let json = serde_json::to_string(&cue).unwrap();
        assert!(json.contains("\"armed\":false"), "{json}");
        let back: Cue = serde_json::from_str(&json).unwrap();
        assert!(!back.armed);
    }

    #[test]
    fn armed_helpers_skip_disarmed_cues_and_groups() {
        // a G1:[b c] d e, with c, G1 and e disarmed in turn.
        let mut show = grouped();
        let e = {
            let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
            c.name = "e".into();
            show.cues.push(c);
            show.cues.len() - 1
        };
        assert!((0..show.cues.len()).all(|i| show.is_armed(i)));
        assert_eq!(show.next_armed_top(0), Some(1));
        // A disarmed child: the group still runs, with one child fewer.
        show.cues[3].armed = false;
        assert!(show.is_armed(1) && show.is_armed(2) && !show.is_armed(3));
        let g = show.cues[1].id;
        assert_eq!(show.armed_children(g).len(), 1);
        // A disarmed group disarms its children and is passed over.
        show.cues[1].armed = false;
        assert!(!show.is_armed(1) && !show.is_armed(2));
        assert_eq!(show.next_armed_top(0), Some(4));
        assert_eq!(show.armed_top_from(1), Some(4));
        assert_eq!(
            show.armed_top_from(2),
            Some(4),
            "a child counts as its group"
        );
        // From the end: nothing armed after.
        show.cues[e].armed = false;
        assert_eq!(show.armed_top_from(1), Some(4));
        show.cues[4].armed = false;
        assert_eq!(show.armed_top_from(1), None);
        assert_eq!(show.next_armed_top(0), None);
    }

    #[test]
    fn wrapping_a_disarmed_cue_keeps_it_out_of_the_show() {
        let mut show = named("abc");
        show.cues[1].armed = false;
        let g = show.group_cue(1).unwrap();
        let gi = show.cue_index(g).unwrap();
        assert!(!show.cues[gi].armed, "the group takes over the arm state");
        assert!(show.cues[gi + 1].armed);
        assert!(!show.is_armed(gi + 1), "so the child still doesn't run");
    }

    #[test]
    fn colour_settings_default_off_and_stay_out_of_old_files() {
        let mut show = Show::default();
        let cue = show.make_cue(CueType::Video, Some("a.mp4".into()), 0);
        let json = serde_json::to_string(&cue).unwrap();
        assert!(!json.contains("color"), "{json}");
        let back: Cue = serde_json::from_str(&json).unwrap();
        assert!(back.kind.media().unwrap().color.is_default());

        let mut c = cue.clone();
        let m = c.kind.media_mut().unwrap();
        m.color.hue = 30.0;
        m.color.key = Some(ChromaKey {
            color: [10, 200, 30],
            tolerance: 0.3,
            softness: 0.2,
            spill: 0.9,
        });
        let json = serde_json::to_string(&c).unwrap();
        let back: Cue = serde_json::from_str(&json).unwrap();
        let got = back.kind.media().unwrap().color;
        assert_eq!(got.hue, 30.0);
        assert_eq!(got.contrast, 1.0, "the rest keep their defaults");
        assert_eq!(got.key.unwrap().color, [10, 200, 30]);
        // A hand-written file may name only what it changes.
        let part: ColorAdjust = serde_json::from_str(r#"{"saturation":0.0}"#).unwrap();
        assert_eq!((part.saturation, part.contrast, part.key), (0.0, 1.0, None));
        let key: ChromaKey = serde_json::from_str(r#"{"color":[0,0,255]}"#).unwrap();
        assert_eq!((key.color, key.tolerance), ([0, 0, 255], 0.2));
    }

    #[test]
    fn clock_triggers_default_off_and_stay_out_of_old_files() {
        let mut show = Show::default();
        let mut cue = show.make_cue(CueType::Wait, None, 0);
        let json = serde_json::to_string(&cue).unwrap();
        assert!(!json.contains("clock"), "{json}");
        assert!(serde_json::from_str::<Cue>(&json).unwrap().clock.is_none());
        cue.clock = TimeOfDay::new(18, 30, 0);
        let json = serde_json::to_string(&cue).unwrap();
        assert!(json.contains("\"clock\":\"18:30:00\""), "{json}");
        let back: Cue = serde_json::from_str(&json).unwrap();
        assert_eq!(back.clock, TimeOfDay::new(18, 30, 0));
        // Written by hand with no seconds, it still reads.
        let hand = json.replace("18:30:00", "7:05");
        assert_eq!(
            serde_json::from_str::<Cue>(&hand).unwrap().clock,
            TimeOfDay::new(7, 5, 0)
        );
    }

    #[test]
    fn saving_replaces_the_show_whole_and_leaves_no_temporary_file() {
        let dir = std::env::temp_dir().join("newq_save_whole");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("show.newq");
        let mut show = Show {
            name: "First".into(),
            ..Show::default()
        };
        show.save(&path).unwrap();
        show.name = "Second".into();
        show.save(&path).unwrap();
        assert_eq!(Show::load(&path).unwrap().name, "Second");
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["show.newq"], "no .tmp left behind");
        // A save that can't be written fails and touches nothing.
        let nowhere = dir.join("no/such/folder/show.newq");
        assert!(show.save(&nowhere).is_err());
        assert_eq!(Show::load(&path).unwrap().name, "Second");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn slide_show(show: &mut Show, n: usize) -> CueId {
        let slot = show.insert_slot(None, true, 0);
        let mut g = show.make_cue(CueType::Group, None, slot.at);
        if let CueKind::Group(gc) = &mut g.kind {
            gc.slides = Some(SlideShow {
                fade: 2.0,
                duration: 4.0,
                ..SlideShow::default()
            });
        }
        let id = g.id;
        show.insert_cue(slot, g);
        show.add_slides(
            id,
            (0..n).map(|i| PathBuf::from(format!("s{i}.png"))).collect(),
        );
        id
    }

    fn slide_times(show: &Show, g: CueId) -> Vec<(f64, f64, Option<f64>)> {
        show.children(g)
            .iter()
            .map(|c| {
                let m = c.kind.media().unwrap();
                (c.pre_wait, m.fade_in, m.end)
            })
            .collect()
    }

    #[test]
    fn slides_that_advance_on_go_all_start_together_with_no_end_and_are_saved_so() {
        let mut show = Show::default();
        let g = slide_show(&mut show, 3);
        if let Some(i) = show.cue_index(g)
            && let CueKind::Group(gc) = &mut show.cues[i].kind
            && let Some(s) = &mut gc.slides
        {
            s.advance = Advance::OnGo;
        }
        assert!(show.relay_slides());
        // Nothing times them: each is up until the next has faded in over it,
        // and the last stays.
        assert_eq!(
            slide_times(&show, g),
            vec![(0.0, 2.0, None), (0.0, 2.0, None), (0.0, 2.0, None)]
        );
        assert!(!show.relay_slides());
        let json = serde_json::to_string(&show).unwrap();
        assert!(json.contains("OnGo"));
        let back: Show = serde_json::from_str(&json).unwrap();
        assert!(matches!(
            &back.cue(g).unwrap().kind,
            CueKind::Group(g) if g.slides.is_some_and(|s| s.advance == Advance::OnGo)
        ));
        // Back to automatic: timed again, and the file says nothing of it.
        if let Some(i) = show.cue_index(g)
            && let CueKind::Group(gc) = &mut show.cues[i].kind
            && let Some(s) = &mut gc.slides
        {
            s.advance = Advance::Automatic;
        }
        assert!(show.relay_slides());
        assert_eq!(slide_times(&show, g)[1].0, 6.0);
        assert!(!serde_json::to_string(&show).unwrap().contains("advance"));
    }

    #[test]
    fn slides_from_a_presentation_keep_their_own_timing() {
        let mut show = Show::default();
        let g = slide_show(&mut show, 1);
        show.add_slides_timed(
            g,
            vec![
                (PathBuf::from("a.png"), Some(10.0), Some(1.0)),
                (PathBuf::from("b.png"), None, None),
            ],
        );
        let kids: Vec<_> = show
            .children(g)
            .iter()
            .map(|c| c.kind.media().unwrap().clone())
            .collect();
        assert_eq!(kids.len(), 3);
        assert_eq!((kids[0].slide_duration, kids[0].slide_fade), (None, None));
        assert_eq!(
            (kids[1].slide_duration, kids[1].slide_fade),
            (Some(10.0), Some(1.0))
        );
        assert_eq!((kids[2].slide_duration, kids[2].slide_fade), (None, None));
        // The second slide fades in over 1 s, so the third starts 1 + 10 s after it.
        let times = slide_times(&show, g);
        assert_eq!(times[1], (6.0, 1.0, None));
        assert_eq!(times[2].0, 17.0);
    }

    #[test]
    fn slides_start_when_the_one_before_has_faded_in_and_been_shown() {
        let mut show = Show::default();
        let g = slide_show(&mut show, 3);
        // Each takes 2 s to fade in and is shown for 4 s: 6 s apart. The last
        // is shown for its 4 s and fades out over 2 s.
        assert_eq!(
            slide_times(&show, g),
            vec![(0.0, 2.0, None), (6.0, 2.0, None), (12.0, 2.0, Some(8.0))]
        );
        assert_eq!(show.slides_length(g), 20.0);
        assert!(
            show.children(g)
                .iter()
                .all(|c| c.kind.media().unwrap().transition == Transition::Crossfade)
        );
        assert_eq!(
            show.children(g)[1].number,
            format!("{}.2", show.cue(g).unwrap().number)
        );
        // Nothing to do the second time.
        assert!(!show.relay_slides());
    }

    #[test]
    fn a_slide_can_have_its_own_fade_and_duration() {
        let mut show = Show::default();
        let g = slide_show(&mut show, 3);
        let first = show.children(g)[0].id;
        let last = show.children(g)[2].id;
        for (id, fade, dur) in [(first, Some(0.5), Some(1.0)), (last, Some(0.0), None)] {
            let i = show.cue_index(id).unwrap();
            let CueKind::Image(m) = &mut show.cues[i].kind else {
                panic!()
            };
            m.slide_fade = fade;
            m.slide_duration = dur;
        }
        assert!(show.relay_slides());
        // 0.5 + 1.0 = 1.5 for the first, then the default 2 + 4 for the second.
        assert_eq!(
            slide_times(&show, g),
            vec![(0.0, 0.5, None), (1.5, 2.0, None), (7.5, 0.0, Some(4.0))]
        );
        // The show's settings reach only the slides without their own.
        let gi = show.cue_index(g).unwrap();
        if let CueKind::Group(gc) = &mut show.cues[gi].kind {
            gc.slides = Some(SlideShow {
                fade: 1.0,
                duration: 3.0,
                ..SlideShow::default()
            });
        }
        show.relay_slides();
        assert_eq!(
            slide_times(&show, g),
            vec![(0.0, 0.5, None), (1.5, 1.0, None), (5.5, 0.0, Some(3.0))]
        );
    }

    #[test]
    fn disarmed_slides_and_other_cues_in_a_slide_show_are_not_timed() {
        let mut show = Show::default();
        let g = slide_show(&mut show, 3);
        let second = show.children(g)[1].id;
        let i = show.cue_index(second).unwrap();
        show.cues[i].armed = false;
        show.relay_slides();
        let t = slide_times(&show, g);
        assert_eq!((t[0].0, t[2].0), (0.0, 6.0));
        assert_eq!(t[2].2, Some(8.0));
    }

    #[test]
    fn recordings_and_blackmagic_outputs_are_saved_with_only_what_was_chosen() {
        use super::{RecordArea, RecordAudio, RecordCodec, RecordContainer, StreamKind, StreamOut};
        // The default recording is MKV, because it survives a sudden stop.
        assert_eq!(RecordContainer::default(), RecordContainer::Mkv);
        let rec = StreamOut {
            enabled: true,
            kind: StreamKind::Record {
                folder: String::new(),
                codec: RecordCodec::default(),
                container: RecordContainer::default(),
                kbps: 16_000,
                area: None,
                audio: None,
            },
            fps: 30,
            height: 720,
        };
        let json = serde_json::to_string(&rec).unwrap();
        for left_out in ["folder", "kbps", "area", "audio"] {
            assert!(!json.contains(left_out), "{left_out} in {json}");
        }
        assert_eq!(serde_json::from_str::<StreamOut>(&json).unwrap(), rec);
        // Everything chosen comes back.
        let chosen = StreamOut {
            kind: StreamKind::Record {
                folder: "D:/Rec".into(),
                codec: RecordCodec::H265,
                container: RecordContainer::Mov,
                kbps: 30_000,
                area: Some(RecordArea {
                    x: 0.1,
                    y: 0.2,
                    w: 0.5,
                    h: 0.5,
                }),
                audio: Some(RecordAudio {
                    output: Some(AudioOutputId(3)),
                    channel: 2,
                }),
            },
            ..rec.clone()
        };
        let json = serde_json::to_string(&chosen).unwrap();
        assert_eq!(serde_json::from_str::<StreamOut>(&json).unwrap(), chosen);
        // A recording saved with only its kind loads with the defaults.
        let bare: StreamOut =
            serde_json::from_str(r#"{"enabled":true,"kind":{"Record":{}},"fps":30,"height":720}"#)
                .unwrap();
        assert_eq!(bare, rec);
        // A Blackmagic output leaves out its size and rate when not set.
        let dl = StreamOut {
            kind: StreamKind::DeckLink {
                device: "Mini Monitor".into(),
                size: String::new(),
                ntsc: false,
            },
            ..rec.clone()
        };
        let json = serde_json::to_string(&dl).unwrap();
        assert!(!json.contains("size") && !json.contains("ntsc"), "{json}");
        assert_eq!(serde_json::from_str::<StreamOut>(&json).unwrap(), dl);
        // Shows saved before these existed still load.
        let old: StreamOut = serde_json::from_str(
            r#"{"enabled":false,"kind":{"Udp":{"host":"127.0.0.1","port":5000}},"fps":30,"height":720}"#,
        )
        .unwrap();
        assert!(matches!(old.kind, StreamKind::Udp { .. }));
    }

    #[test]
    fn a_cameras_capture_format_is_saved_only_when_chosen_and_old_shows_load() {
        let mut show = Show::default();
        let mut cue = show.make_cue(CueType::Camera, None, 0);
        // Automatic is the default, and the file says nothing of it.
        let json = serde_json::to_string(&show_with(&mut show, cue.clone())).unwrap();
        assert!(!json.contains("\"format\""), "{json}");
        if let CueKind::Camera(c) = &mut cue.kind {
            c.format = CaptureFormat::Mjpeg;
        }
        let json = serde_json::to_string(&show_with(&mut show, cue)).unwrap();
        assert!(json.contains("\"format\":\"Mjpeg\""), "{json}");
        let back: Show = serde_json::from_str(&json).unwrap();
        assert!(matches!(
            &back.cues[0].kind,
            CueKind::Camera(c) if c.format == CaptureFormat::Mjpeg
        ));
        // A mode code (a Blackmagic card's) is saved only when set.
        let mut with_code = back.clone();
        if let CueKind::Camera(c) = &mut with_code.cues[0].kind {
            c.mode_code = "Hp60".into();
        }
        let coded = serde_json::to_string(&with_code).unwrap();
        assert!(coded.contains("\"mode_code\":\"Hp60\""), "{coded}");
        assert!(!json.contains("mode_code"), "{json}");
        // A show saved before there was a format loads as automatic.
        let old = json.replace(",\"format\":\"Mjpeg\"", "");
        assert!(!old.contains("format"), "the edit must remove it: {old}");
        let back: Show = serde_json::from_str(&old).unwrap();
        assert!(matches!(
            &back.cues[0].kind,
            CueKind::Camera(c) if c.format == CaptureFormat::Auto
        ));
    }

    fn show_with(show: &mut Show, cue: Cue) -> Show {
        let mut s = show.clone();
        s.cues = vec![cue];
        s
    }

    #[test]
    fn slide_shows_are_backwards_compatible() {
        let mut show = Show::default();
        let plain = show.make_cue(CueType::Group, None, 0);
        let gid = plain.id;
        show.cues.push(plain);
        let json = serde_json::to_string(&show).unwrap();
        assert!(!json.contains("slides") && !json.contains("slide_fade"));
        // A show saved before there were slide shows loads as plain groups.
        let back: Show = serde_json::from_str(&json).unwrap();
        assert!(matches!(&back.cue(gid).unwrap().kind, CueKind::Group(g) if g.slides.is_none()));
        // A slide show and its slides' own times round-trip.
        let g = slide_show(&mut show, 2);
        let first = show.children(g)[0].id;
        let i = show.cue_index(first).unwrap();
        if let CueKind::Image(m) = &mut show.cues[i].kind {
            m.slide_fade = Some(0.25);
        }
        let back: Show = serde_json::from_str(&serde_json::to_string(&show).unwrap()).unwrap();
        assert_eq!(
            back.children(g)[0].kind.media().unwrap().slide_fade,
            Some(0.25)
        );
        assert!(matches!(&back.cue(g).unwrap().kind, CueKind::Group(g) if g.slides.is_some()));
    }

    #[test]
    fn live_audio_cues_round_trip_and_keep_the_file_format_small() {
        let mut show = Show::default();
        let mut cue = show.make_cue(CueType::LiveAudio, None, 0);
        assert_eq!(cue.kind.cue_type(), CueType::LiveAudio);
        // It has playback settings (volume, fades, output) but reads no file.
        assert!(cue.kind.media().is_some() && cue.kind.file_media().is_none());
        assert!(!cue.kind.preloads());
        let before = serde_json::to_string(&cue).unwrap();
        assert!(
            !before.contains("input_channel") && !before.contains("device"),
            "{before}"
        );
        if let CueKind::LiveAudio(c) = &mut cue.kind {
            c.device = Some("Dante Virtual Soundcard".into());
            c.input_channel = 6;
            c.media.volume_db = -3.0;
        }
        let back: Cue = serde_json::from_str(&serde_json::to_string(&cue).unwrap()).unwrap();
        let CueKind::LiveAudio(c) = &back.kind else {
            panic!()
        };
        assert_eq!(c.device.as_deref(), Some("Dante Virtual Soundcard"));
        assert_eq!((c.input_channel, c.media.volume_db), (6, -3.0));
    }

    #[test]
    fn control_cues_round_trip_and_old_files_still_load() {
        let mut show = Show::default();
        let target = show.make_cue(CueType::Wait, None, 0);
        let tid = target.id;
        show.cues.push(target);
        let mut c = show.make_cue(CueType::Control, None, 1);
        assert_eq!(c.kind.cue_type(), CueType::Control);
        assert_eq!(c.name, "Start");
        assert!(c.kind.media().is_none() && !c.kind.preloads());
        c.kind = CueKind::Control(ControlCue {
            action: ControlAction::Devamp,
            target: Some(tid),
            ..Default::default()
        });
        let back: Cue = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        let CueKind::Control(b) = &back.kind else {
            panic!()
        };
        assert_eq!((b.action, b.target), (ControlAction::Devamp, Some(tid)));
        // An action left out of a file is the default one.
        let old: ControlCue = serde_json::from_str(r#"{"target":null}"#).unwrap();
        assert_eq!(old.action, ControlAction::Start);
        for a in ControlAction::ALL {
            assert!(!a.label().is_empty() && !a.description().is_empty());
        }
        assert!(!ControlAction::Memo.needs_target());
    }

    #[test]
    fn cues_are_renumbered_in_order_with_children_under_their_group() {
        let mut show = Show::default();
        for n in ["7", "3.5", "x"] {
            let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
            c.number = n.into();
            show.cues.push(c);
        }
        let g = show.make_cue(CueType::Group, None, show.cues.len());
        show.cues.push(g);
        for _ in 0..2 {
            let slot = show.insert_slot(Some(show.cues[3].id), false, 0);
            let c = show.make_cue(CueType::Wait, None, slot.at);
            show.insert_cue(slot, c);
        }
        let last = show.make_cue(CueType::Wait, None, show.cues.len());
        show.cues.push(last);
        let changed = show.renumber();
        let numbers: Vec<&str> = show.cues.iter().map(|c| c.number.as_str()).collect();
        assert_eq!(numbers, ["1", "2", "3", "4", "4.1", "4.2", "5"]);
        assert!(changed >= 3);
        // Nothing to change the second time.
        assert_eq!(show.renumber(), 0);
    }

    #[test]
    fn a_search_finds_cues_by_number_name_notes_kind_file_and_colour() {
        let mut show = Show::default();
        let mut a = show.make_cue(CueType::Video, Some("/m/Opening Titles.mp4".into()), 0);
        a.name = "Curtain up".into();
        a.number = "12".into();
        let mut b = show.make_cue(CueType::Wait, None, 1);
        b.notes = "Check the fog machine".into();
        b.color = Some(CueColor::Red);
        let g = show.make_cue(CueType::Group, None, 2);
        let gid = g.id;
        show.cues.extend([a, b, g]);
        let slot = show.insert_slot(Some(gid), false, 0);
        let mut child = show.make_cue(CueType::Audio, Some("storm.wav".into()), slot.at);
        child.name = "Thunder".into();
        show.insert_cue(slot, child);
        let find = |q: &str| show.matching_indices(q);
        assert_eq!(find("curtain"), vec![0]);
        assert_eq!(find("TITLES".to_lowercase().as_str()), vec![0], "by file");
        assert_eq!(find("fog"), vec![1], "by notes");
        assert_eq!(find("red"), vec![1], "by colour");
        assert_eq!(find("12"), vec![0], "by number");
        assert_eq!(find("wait"), vec![1], "by type");
        // A group shows with the child that matched, even if it is folded away.
        assert_eq!(find("thunder"), vec![2, 3]);
        assert!(find("nothing like this").is_empty());
    }

    #[test]
    fn speed_is_kept_in_range_and_not_written_when_normal() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Video, Some("a.mp4".into()), 0);
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("rate"), "the default isn't written: {json}");
        let m = c.kind.media_mut().unwrap();
        assert_eq!(m.speed(), 1.0);
        m.rate.value = 100.0;
        assert_eq!(m.speed(), MAX_RATE);
        m.rate.value = 0.0;
        assert_eq!(m.speed(), MIN_RATE);
        m.rate.value = f32::NAN;
        assert_eq!(m.speed(), 1.0);
        m.rate.value = 1.5;
        let back: Cue = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.kind.media().unwrap().rate.value, 1.5);
        let mut other = back.kind.media().unwrap().clone();
        assert!(other.decodes_like(back.kind.media().unwrap()));
        other.rate.value = 1.0;
        assert!(!other.decodes_like(back.kind.media().unwrap()));
        // Cues saved before speed existed load at normal speed.
        let old =
            serde_json::to_string(&show.make_cue(CueType::Video, Some("a.mp4".into()), 0)).unwrap();
        let old: Cue = serde_json::from_str(&old).unwrap();
        assert_eq!(old.kind.media().unwrap().rate.value, 1.0);
    }

    #[test]
    fn speed_can_be_keyframed() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Video, Some("a.mp4".into()), 0);
        let m = c.kind.media_mut().unwrap();
        assert!(m.speed_map().is_none());
        m.rate.set_key(0.0, 1.0);
        m.rate.set_key(4.0, 2.0);
        assert!(m.speed_map().is_some());
        // It is written, and read back, with its keyframes.
        let back: Cue = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(
            back.kind.media().unwrap().rate,
            c.kind.media().unwrap().rate
        );
        let mut other = back.kind.media().unwrap().clone();
        assert!(other.decodes_like(back.kind.media().unwrap()));
        other.rate.keys[1].v = 3.0;
        assert!(
            !other.decodes_like(back.kind.media().unwrap()),
            "a change is a new decode"
        );
        // A loop follows it too.
        let m = c.kind.media_mut().unwrap();
        m.loop_media = true;
        assert!(m.speed_map().is_some());
    }

    #[test]
    fn a_matrix_round_trips_and_is_not_written_when_empty() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Audio, Some("a.wav".into()), 0);
        assert!(!serde_json::to_string(&c).unwrap().contains("matrix"));
        c.kind.media_mut().unwrap().matrix = vec![Crosspoint {
            from: 2,
            to: 5,
            db: -6.0,
        }];
        let back: Cue = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(
            back.kind.media().unwrap().matrix,
            c.kind.media().unwrap().matrix
        );
        // Another matrix is another decode.
        let mut other = back.kind.media().unwrap().clone();
        other.matrix[0].to = 4;
        assert!(!other.decodes_like(back.kind.media().unwrap()));
    }

    #[test]
    fn play_on_is_not_written_when_off_and_changes_what_is_decoded() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Audio, Some("a.wav".into()), 0);
        assert!(!serde_json::to_string(&c).unwrap().contains("play_on"));
        let off = c.kind.media().unwrap().clone();
        c.kind.media_mut().unwrap().play_on = true;
        let back: Cue = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(back.kind.media().unwrap().play_on);
        assert!(!off.decodes_like(back.kind.media().unwrap()));
    }

    fn three_cues_in_two_lists() -> (Show, u32) {
        let mut show = Show::default();
        let other = show.add_list("Video");
        for (n, list) in [(1, 0), (2, other), (3, 0)] {
            let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
            c.number = n.to_string();
            c.list = list;
            show.cues.push(c);
        }
        show.normalize_lists();
        (show, other)
    }

    #[test]
    fn library_folders_and_the_card_setting_round_trip_and_are_not_written_unset() {
        let show = Show::default();
        let json = serde_json::to_string(&show).unwrap();
        assert!(
            !json.contains("library_folders") && !json.contains("no_transfer_cards"),
            "{json}"
        );
        // A show from before the media manager loads with neither.
        let back: Show = serde_json::from_str(&json).unwrap();
        assert!(back.library_folders.is_empty() && !back.no_transfer_cards);
        let show = Show {
            library_folders: vec![PathBuf::from("/Volumes/Content/Looks")],
            no_transfer_cards: true,
            ..Show::default()
        };
        let json = serde_json::to_string(&show).unwrap();
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.library_folders, show.library_folders);
        assert!(back.no_transfer_cards);
    }

    #[test]
    fn the_wait_card_setting_follows_the_show_and_is_not_written_at_its_default() {
        let show = Show::default();
        let json = serde_json::to_string(&show).unwrap();
        assert!(!json.contains("wait_cards"), "{json}");
        // A show from before the setting: the card until ready, as it was.
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.wait_cards, WaitCards::UntilReady);
        for w in WaitCards::ALL {
            let show = Show {
                wait_cards: w,
                ..Show::default()
            };
            let back: Show = serde_json::from_str(&serde_json::to_string(&show).unwrap()).unwrap();
            assert_eq!(back.wait_cards, w);
        }
    }

    #[test]
    fn automatic_takeover_follows_the_show_and_is_not_written_at_its_default() {
        use crate::net::failover::{DEFAULT_GRACE_MS, Takeover};
        let json = serde_json::to_string(&Show::default()).unwrap();
        assert!(!json.contains("takeover"), "{json}");
        // A show from before the setting: off, with the default grace time.
        let old = r#"{"version": 2, "name": "Old", "outputs": [], "cues": [], "next_id": 1}"#;
        let back: Show = serde_json::from_str(old).unwrap();
        assert_eq!(back.takeover, Takeover::default());
        assert!(!back.takeover.automatic);
        assert_eq!(back.takeover.grace_ms, DEFAULT_GRACE_MS);
        let show = Show {
            takeover: Takeover {
                automatic: true,
                grace_ms: 5000,
            },
            ..Show::default()
        };
        let json = serde_json::to_string(&show).unwrap();
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.takeover, show.takeover);
        // One a later NewQ wrote in a shape this one can't read: the default,
        // and the show still loads.
        let later = r#"{"version": 2, "name": "Later", "outputs": [], "cues": [], "next_id": 1,
                        "takeover": {"automatic": "when quorum"}}"#;
        let back: Show = serde_json::from_str(later).unwrap();
        assert_eq!(back.takeover, Takeover::default());
    }

    #[test]
    fn the_multiview_layout_follows_the_show_and_is_not_written_unset() {
        use crate::multiview::{Layout, Shape};
        // Unset (every show before it, and a new one): not in the file.
        let show = Show::default();
        let json = serde_json::to_string(&show).unwrap();
        assert!(!json.contains("multiview"), "{json}");
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.multiview, None);
        // Set: kept.
        let mut show = Show::default();
        let a = show.add_display();
        show.multiview = Some(Layout::new(Shape::Grid { cols: 3, rows: 3 }, &[a]));
        let json = serde_json::to_string(&show).unwrap();
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.multiview, show.multiview);
        // One a later NewQ wrote, in a shape this one doesn't know: the show opens.
        let later = json.replace(r#"{"grid":{"cols":3,"rows":3}}"#, r#"{"ring":7}"#);
        assert_ne!(later, json);
        let back: Show = serde_json::from_str(&later).unwrap();
        assert_eq!(back.multiview, None);
    }

    #[test]
    fn removing_a_display_empties_its_tiles_and_its_sub_displays_tiles() {
        use crate::multiview::{Layout, Shape};
        let mut show = Show::default();
        let a = show.add_display();
        let b = show.add_display();
        let sub = show.add_sub_display(b);
        show.multiview = Some(Layout::new(
            Shape::Grid { cols: 2, rows: 2 },
            &[a, b, sub, b],
        ));
        show.remove_output(b);
        assert_eq!(
            show.multiview.unwrap().tiles,
            vec![Some(a), None, None, None]
        );
    }

    #[test]
    fn lists_are_not_written_when_there_is_only_the_main_one() {
        let mut show = Show::default();
        let c = show.make_cue(CueType::Wait, None, 0);
        show.cues.push(c);
        let json = serde_json::to_string(&show).unwrap();
        assert!(
            !json.contains("lists")
                && !json.contains("\"list\"")
                && !json.contains("main_list_name")
        );
        // A show from before lists loads with one.
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.list_ids(), [0]);
        assert_eq!(back.list_name(0), "Main");
    }

    #[test]
    fn the_cues_of_a_list_are_kept_together_and_found_by_their_list() {
        let (show, other) = three_cues_in_two_lists();
        let numbers: Vec<&str> = show.cues.iter().map(|c| c.number.as_str()).collect();
        assert_eq!(
            numbers,
            ["1", "3", "2"],
            "the main list first, then the others"
        );
        assert_eq!(show.list_range(0), 0..2);
        assert_eq!(show.list_range(other), 2..3);
        assert_eq!(show.list_end(0), 2);
        // A list with nothing in it has a place too.
        let mut show = show;
        let empty = show.add_list("Empty");
        assert_eq!(show.list_range(empty), 3..3);
        assert_eq!(show.list_end(empty), 3);
        assert_eq!(show.list_ids(), [0, other, empty]);
        assert_eq!(show.list_name(empty), "Empty");
        show.main_list_name = Some("House".into());
        assert_eq!(show.list_name(0), "House");
    }

    #[test]
    fn walking_the_list_stops_at_its_end_and_moves_stay_inside_it() {
        let (mut show, other) = three_cues_in_two_lists();
        // 1, 3 (main) then 2 (the other list).
        assert_eq!(show.next_top(0), Some(1));
        assert_eq!(show.next_top(1), None, "the end of the main list");
        assert_eq!(show.armed_top_from(1), Some(1));
        assert_eq!(show.move_cue(1, 1), None, "can't step into the other list");
        assert_eq!(show.move_cue(2, -1), None, "nor back out of it");
        assert_eq!(show.move_cue(1, -1), Some(0));
        assert_eq!(show.step_visible(1, 1), None);
        // A new cue goes in the list asked for, at its end or after the selection.
        let sel = show.cues[0].id;
        assert_eq!(show.insert_slot(None, false, 0).at, 2);
        assert_eq!(show.insert_slot(None, false, other).at, 3);
        let slot = show.insert_slot(Some(sel), false, 0);
        assert_eq!((slot.at, slot.list), (1, 0));
        // A selection in another list is not where it goes.
        let slot = show.insert_slot(Some(sel), false, other);
        assert_eq!((slot.at, slot.list), (3, other));
        let mut c = show.make_cue(CueType::Wait, None, slot.at);
        c.number = "9".into();
        show.insert_cue(slot, c);
        assert_eq!(show.cues[3].list, other);
    }

    #[test]
    fn cues_move_between_lists_and_lists_are_removed_with_their_cues() {
        let (mut show, other) = three_cues_in_two_lists();
        let g = show.make_cue(CueType::Group, None, 0);
        let gid = g.id;
        show.insert_cue(
            Slot {
                at: 0,
                parent: None,
                list: 0,
            },
            g,
        );
        let mut kid = show.make_cue(CueType::Wait, None, 1);
        kid.number = "k".into();
        show.insert_cue(
            Slot {
                at: 1,
                parent: Some(gid),
                list: 0,
            },
            kid,
        );
        // The group goes with its child, to the end of the other list.
        let at = show.move_to_list(0, other).unwrap();
        assert_eq!(show.cues[at].id, gid);
        assert!(show.cues[at..].iter().all(|c| c.list == other));
        assert_eq!(show.cues[at + 1].parent, Some(gid));
        assert_eq!(show.move_to_list(at, other), None, "already there");
        assert_eq!(show.move_to_list(0, 99), None, "no such list");
        // Removing the list takes its cues; the main list can't go.
        let gone = show.remove_list(other);
        assert_eq!(gone.len(), 3);
        assert!(show.cues.iter().all(|c| c.list == 0));
        assert!(show.remove_list(0).is_empty());
        assert_eq!(show.list_ids(), [0]);
    }

    #[test]
    fn a_hand_edited_show_with_scrambled_lists_is_put_right_on_load() {
        let (mut show, other) = three_cues_in_two_lists();
        // Out of order, a cue in a list that doesn't exist, a child in the wrong list.
        let g = show.make_cue(CueType::Group, None, 0);
        let gid = g.id;
        show.cues.insert(0, g);
        show.cues[0].list = other;
        let mut kid = show.make_cue(CueType::Wait, None, 1);
        kid.parent = Some(gid);
        kid.list = 0;
        show.cues.insert(1, kid);
        show.cues[3].list = 77;
        show.normalize_lists();
        let lists: Vec<u32> = show.cues.iter().map(|c| c.list).collect();
        assert!(lists.windows(2).all(|w| w[0] <= w[1]), "{lists:?}");
        let g = show.cues.iter().find(|c| c.id == gid).unwrap();
        let kid = show.cues.iter().find(|c| c.parent == Some(gid)).unwrap();
        assert_eq!(g.list, kid.list, "a child is in its group's list");
        assert!(show.cues.iter().all(|c| show.has_list(c.list)));
        let at = show.cue_index(gid).unwrap();
        assert_eq!(show.cues[at + 1].parent, Some(gid), "and still follows it");
    }

    #[test]
    fn each_list_is_numbered_from_one() {
        let (mut show, _) = three_cues_in_two_lists();
        show.renumber();
        let numbers: Vec<&str> = show.cues.iter().map(|c| c.number.as_str()).collect();
        assert_eq!(numbers, ["1", "2", "1"]);
    }

    #[test]
    fn a_colour_label_round_trips_and_is_left_out_when_there_is_none() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Wait, None, 0);
        assert!(!serde_json::to_string(&c).unwrap().contains("color"));
        c.color = Some(CueColor::Purple);
        let back: Cue = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.color, Some(CueColor::Purple));
        for k in CueColor::ALL {
            assert!(!k.label().is_empty());
        }
    }

    #[test]
    fn a_flag_is_kept_and_an_unflagged_cue_writes_nothing() {
        let mut show = Show::default();
        let c = show.make_cue(CueType::Wait, None, 0);
        show.cues.push(c);
        // A show as an older NewQ wrote it has no flags, and writes none back.
        let old = serde_json::to_string(&show).unwrap();
        assert!(!old.contains("flagged"), "{old}");
        let back: Show = serde_json::from_str(&old).unwrap();
        assert!(!back.cues[0].flagged);
        assert_eq!(serde_json::to_string(&back).unwrap(), old);
        show.cues[0].flagged = true;
        let json = serde_json::to_string(&show).unwrap();
        assert!(json.contains("\"flagged\":true"), "{json}");
        let back: Show = serde_json::from_str(&json).unwrap();
        assert!(back.cues[0].flagged);
        assert!(back.cues[0].extra.is_empty());
    }

    #[test]
    fn a_flag_on_a_cue_of_a_kind_this_newq_cant_read_is_kept() {
        let json =
            r#"{"id":7,"number":"7","name":"Later","kind":{"Hologram":{"x":1}},"flagged":true}"#;
        let c: Cue = serde_json::from_str(json).unwrap();
        assert!(matches!(c.kind, CueKind::Unknown(_)));
        assert!(c.flagged, "its flag is read");
        let back = serde_json::to_string(&c).unwrap();
        assert!(
            back.contains("\"flagged\":true") && back.contains("Hologram"),
            "{back}"
        );
        let again: Cue = serde_json::from_str(&back).unwrap();
        assert!(again.flagged && matches!(again.kind, CueKind::Unknown(_)));
    }

    #[test]
    fn find_takes_flagged_and_the_next_flagged_goes_round_its_list() {
        let (mut show, _) = three_cues_in_two_lists();
        let ids: Vec<CueId> = show.cues.iter().map(|c| c.id).collect();
        assert_eq!(show.next_flagged(None, 0), None, "none flagged");
        show.cues[0].flagged = true;
        show.cues[2].flagged = true; // in the other list
        assert_eq!(show.matching_indices(FLAGGED_WORD), vec![0, 2]);
        assert_eq!(show.matching_indices("flag"), vec![0, 2]);
        // Not for any few letters of the word ("a", "ed"), nor "fl".
        for q in ["ed", "fl", "lagged"] {
            assert!(show.matching_indices(q).is_empty(), "{q}");
        }
        // From the top, from itself (round to itself: no other), from the next.
        assert_eq!(show.next_flagged(None, 0), Some(ids[0]));
        assert_eq!(show.next_flagged(Some(ids[0]), 0), None);
        assert_eq!(show.next_flagged(Some(ids[1]), 0), Some(ids[0]));
        // Never into another list; a cue of another list starts from the top.
        assert_eq!(show.next_flagged(Some(ids[2]), 0), Some(ids[0]));
        assert_eq!(
            show.next_flagged(Some(ids[0]), show.cues[2].list),
            Some(ids[2])
        );
        show.cues[1].flagged = true;
        assert_eq!(show.next_flagged(Some(ids[0]), 0), Some(ids[1]));
        assert_eq!(show.next_flagged(Some(ids[1]), 0), Some(ids[0]));
        assert_eq!(show.clear_flags(), 3);
        assert!(show.cues.iter().all(|c| !c.flagged));
        assert!(show.matching_indices(FLAGGED_WORD).is_empty());
    }

    // ----- Timelines -----

    /// A show as 0.20.3 wrote it: a timeline group with a clip and a Pause cue
    /// in it, a play-in-order group and a second list.
    const SHOW_0_20_3: &str = r#"{"version":2,"name":"Old","outputs":[{"id":1,"name":"Display 1","enabled":true}],
        "own_layers":true,"next_id":20,"lists":[{"id":1,"name":"Second"}],"cues":[
        {"id":2,"number":"1","name":"Group","kind":{"Group":{"mode":"Timeline","collapsed":false}}},
        {"id":3,"number":"1.1","name":"Clip","parent":2,"pre_wait":1.5,"kind":{"Video":{"file":"a.mp4",
            "output":1,"layer":1,"fade_in":1.0,"fade_out":1.0,"opacity":1.0,"volume_db":0.0,"start":0.0,
            "end":null,"loop_media":false,"loop_count":0,"hold_last_frame":false}}},
        {"id":4,"number":"1.2","name":"Pause","parent":2,"pre_wait":3.0,
            "kind":{"Control":{"action":"Pause","target":3}}},
        {"id":5,"number":"2","name":"Playlist","kind":{"Group":{"mode":"Playlist","collapsed":true}}},
        {"id":6,"number":"1","name":"Other","list":1,"kind":{"Wait":{"duration":2.0}}}]}"#;

    /// The keys the timeline fields are written under.
    const TIMELINE_KEYS: [&str; 10] = [
        "\"timeline\":",
        "\"fade\":",
        "\"also_on\":",
        "\"freeze_live\":",
        "\"run_out\":",
        "\"run_out_fade\":",
        "\"runs_unseen\":",
        "\"freeze\":",
        "\"clips\":",
        "\"at\":",
    ];

    fn control_of(show: &Show, id: CueId) -> &ControlCue {
        match &show.cue(id).unwrap().kind {
            CueKind::Control(c) => c,
            _ => panic!("a control cue"),
        }
    }

    #[test]
    fn a_timeline_stop_fades_three_seconds_unless_it_says_and_writes_only_a_change() {
        // A timeline Stop written before it had a fade (and every older control
        // cue) loads with none set: it fades over the default.
        let old = r#"{"action":"TimelineStop","target":null}"#;
        let c: ControlCue = serde_json::from_str(old).unwrap();
        assert_eq!(c.fade, None);
        assert_eq!(c.stop_fade(), TIMELINE_STOP_FADE);
        assert_eq!(TIMELINE_STOP_FADE, 3.0);
        assert!(!serde_json::to_string(&c).unwrap().contains("\"fade\""));
        let mut show = Show::default();
        let fresh = show.make_cue(CueType::Control, None, 0);
        let CueKind::Control(fresh) = fresh.kind else {
            panic!("a control cue")
        };
        assert_eq!(fresh.stop_fade(), 3.0);
        // A time set is written and read back; 0 is a cut; nonsense is the default.
        for (set, means) in [(0.0, 0.0), (1.25, 1.25), (-2.0, 0.0), (f64::NAN, 3.0)] {
            let c = ControlCue {
                action: ControlAction::TimelineStop,
                fade: Some(set),
                ..Default::default()
            };
            assert_eq!(c.stop_fade(), means, "{set}");
            if set.is_finite() {
                let j = serde_json::to_string(&c).unwrap();
                assert!(j.contains("\"fade\":"), "{j}");
                let back: ControlCue = serde_json::from_str(&j).unwrap();
                assert_eq!(back.fade, Some(set));
            }
        }
    }

    #[test]
    fn a_loop_pause_writes_only_what_it_sets_and_an_older_pause_loads_as_a_plain_one() {
        // A pause written before loops (and every older control cue) is no loop.
        let old = r#"{"action":"TimelinePause","target":null,"freeze":"Everything"}"#;
        let c: ControlCue = serde_json::from_str(old).unwrap();
        assert!(c.loop_from.is_none() && !c.leave_at_once && !c.is_loop());
        let j = serde_json::to_string(&c).unwrap();
        assert!(
            !j.contains("loop_from") && !j.contains("leave_at_once"),
            "{j}"
        );
        let mut show = Show::default();
        let fresh = show.make_cue(CueType::Control, None, 0);
        let CueKind::Control(fresh) = fresh.kind else {
            panic!("a control cue")
        };
        assert!(!fresh.is_loop());
        for (from, at_once) in [
            (TimelinePoint::Time(2.5), false),
            (TimelinePoint::Marker(3), true),
            (TimelinePoint::Cue(CueId(9)), false),
        ] {
            let c = ControlCue {
                action: ControlAction::TimelinePause,
                loop_from: Some(from),
                leave_at_once: at_once,
                ..Default::default()
            };
            assert!(c.is_loop());
            let j = serde_json::to_string(&c).unwrap();
            assert_eq!(j.contains("leave_at_once"), at_once, "{j}");
            assert_eq!(serde_json::from_str::<ControlCue>(&j).unwrap(), c);
        }
        // Only a pause loops.
        let c = ControlCue {
            action: ControlAction::TimelineJump,
            loop_from: Some(TimelinePoint::Time(1.0)),
            ..Default::default()
        };
        assert!(!c.is_loop());
    }

    #[test]
    fn a_show_from_0_20_3_loads_and_is_written_without_the_timeline_fields() {
        use crate::timeline::model;
        let dir = std::env::temp_dir().join(format!("newq_timeline_old_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.newq");
        std::fs::write(&path, SHOW_0_20_3).unwrap();
        let show = Show::load(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(show.cues.len(), 5);
        assert!(show.lists[0].timeline.is_none());
        let CueKind::Group(g) = &show.cue(CueId(2)).unwrap().kind else {
            panic!()
        };
        assert!(g.timeline.is_none());
        let m = show.cue(CueId(3)).unwrap().kind.media().unwrap();
        assert_eq!(
            (m.run_out, m.run_out_fade, m.runs_unseen),
            (RunOut::End, None, false)
        );
        assert!(m.also_on.is_empty());
        let c = control_of(&show, CueId(4));
        assert_eq!((c.action, c.target), (ControlAction::Pause, Some(CueId(3))));
        assert_eq!(
            (c.timeline, c.at, c.freeze, c.clips.len(), c.freeze_live),
            (None, None, PauseFreeze::Nothing, 0, false)
        );
        // An old timeline group is still one (with no settings: today's rules);
        // a list without settings is a plain list.
        assert!(model::is_timeline(&show, TimelineKey::Group(CueId(2))));
        assert!(!model::is_timeline(&show, TimelineKey::List(1)));
        assert!(!model::is_timeline(&show, TimelineKey::Group(CueId(5))));
        let json = serde_json::to_string(&show).unwrap();
        for k in TIMELINE_KEYS {
            assert!(!json.contains(k), "{k} written: {json}");
        }
        // Nor does a new show, or any new cue, write them.
        let mut fresh = Show::default();
        for ty in [
            CueType::Video,
            CueType::Image,
            CueType::Audio,
            CueType::Group,
            CueType::Control,
            CueType::Text,
        ] {
            let c = fresh.make_cue(ty, None, fresh.cues.len());
            fresh.cues.push(c);
        }
        fresh.add_list("Second");
        let json = serde_json::to_string(&fresh).unwrap();
        for k in TIMELINE_KEYS {
            assert!(!json.contains(k), "{k} written: {json}");
        }
    }

    #[test]
    fn the_timeline_fields_round_trip_and_leave_a_preload_alone() {
        let mut show = Show::default();
        let mut v = show.make_cue(CueType::Video, None, 0);
        let before = v.kind.media().unwrap().clone();
        let m = v.kind.media_mut().unwrap();
        m.run_out = RunOut::Loop;
        m.run_out_fade = Some(0.0);
        m.runs_unseen = true;
        m.also_on = vec![OutputId(77)];
        // What the clock does at the end doesn't change what is decoded, nor
        // (until cues are shown on them) the further displays.
        assert!(m.decodes_like(&before));
        let mut c = show.make_cue(CueType::Control, None, 1);
        c.kind = CueKind::Control(ControlCue {
            action: ControlAction::TimelinePause,
            target: None,
            timeline: Some(TimelineKey::List(3)),
            at: Some(TimelinePoint::Marker(2)),
            freeze: PauseFreeze::Clips,
            clips: vec![v.id],
            freeze_live: true,
            fade: None,
            ..Default::default()
        });
        let mut g = show.make_cue(CueType::Group, None, 2);
        if let CueKind::Group(gc) = &mut g.kind {
            gc.timeline = Some(TimelineSettings {
                markers: vec![Marker {
                    id: 2,
                    time: 4.0,
                    name: "Here".into(),
                    color: Some(CueColor::Red),
                }],
                ..TimelineSettings::for_editor()
            });
        }
        show.cues.extend([v, c, g]);
        let id = show.add_list("Timeline");
        show.lists[0].timeline = Some(TimelineSettings::default());
        let json = serde_json::to_string(&show).unwrap();
        assert!(
            json.contains("\"name\":\"Timeline\",\"timeline\":{}"),
            "{json}"
        );
        assert!(json.contains("\"freeze_live\":true"), "{json}");
        assert!(json.contains("\"also_on\":[77]"), "{json}");
        let back: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(back.lists, show.lists);
        assert_eq!(back.lists[0].id, id);
        for (a, b) in back.cues.iter().zip(&show.cues) {
            assert_eq!(
                serde_json::to_value(a).unwrap(),
                serde_json::to_value(b).unwrap()
            );
        }
        let m = back.cues[0].kind.media().unwrap();
        assert_eq!(
            (m.run_out, m.run_out_fade, m.runs_unseen),
            (RunOut::Loop, Some(0.0), true)
        );
        assert_eq!(m.also_on, vec![OutputId(77)]);
        let c = control_of(&back, back.cues[1].id);
        assert_eq!((c.freeze, c.freeze_live), (PauseFreeze::Clips, true));
        // Loop and Hold are written; End, the default, is not.
        for (r, written) in [
            (RunOut::Loop, true),
            (RunOut::Hold, true),
            (RunOut::End, false),
        ] {
            let mut v = Show::default().make_cue(CueType::Video, None, 0);
            v.kind.media_mut().unwrap().run_out = r;
            let j = serde_json::to_string(&v).unwrap();
            assert_eq!(j.contains("\"run_out\":"), written, "{j}");
            let b: Cue = serde_json::from_str(&j).unwrap();
            assert_eq!(b.kind.media().unwrap().run_out, r);
        }
        assert_eq!(c.at, Some(TimelinePoint::Marker(2)));
    }

    /// A later NewQ's kind of timeline or of pause freeze, in a show (or one
    /// sent over a show network), never stops it opening: the timeline is one
    /// no show has, the freeze none.
    #[test]
    fn a_later_kind_of_timeline_or_freeze_still_opens() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Control, None, 0);
        c.kind = CueKind::Control(ControlCue {
            action: ControlAction::TimelinePause,
            timeline: Some(TimelineKey::List(3)),
            freeze: PauseFreeze::Clips,
            ..Default::default()
        });
        show.cues.push(c);
        let json = serde_json::to_string(&show).unwrap();
        assert!(json.contains(r#""timeline":{"List":3}"#), "{json}");
        assert!(json.contains(r#""freeze":"Clips""#), "{json}");
        for timeline in [
            r#""timeline":{"Reel":{"n":3,"side":"A"}}"#,
            r#""timeline":"Everything""#,
        ] {
            let later = json
                .replace(r#""timeline":{"List":3}"#, timeline)
                .replace(r#""freeze":"Clips""#, r#""freeze":"Melt""#);
            let back: Show = serde_json::from_str(&later).expect(&later);
            let c = control_of(&back, back.cues[0].id);
            assert_eq!(
                (c.timeline, c.freeze),
                (Some(TimelineKey::UNKNOWN), PauseFreeze::Nothing),
                "{later}"
            );
        }
        // Both known kinds still read as themselves.
        for key in [TimelineKey::Group(CueId(4)), TimelineKey::List(0)] {
            let j = serde_json::to_string(&key).unwrap();
            assert_eq!(serde_json::from_str::<TimelineKey>(&j).unwrap(), key);
        }
        assert!(serde_json::from_str::<TimelineKey>(r#"{"List":"x"}"#).is_err());
    }

    #[test]
    fn a_timeline_made_in_the_editor_is_written_with_both_rules() {
        use crate::timeline::edit;
        let mut show = Show::default();
        let list = edit::new_timeline_list(&mut show, "Tl");
        let slot = show.insert_slot(None, true, 0);
        let g = edit::new_timeline_group(&mut show, slot);
        let both = "\"timeline\":{\"crossfade_overlaps\":true,\"start_on_fade_in\":true}";
        let json = serde_json::to_string(&show).unwrap();
        assert_eq!(json.matches(both).count(), 2, "{json}");
        assert!(show.cue(g).unwrap().parent.is_none());
        // A list that holds groups can't be made one; the main list never can.
        let plain = show.add_list("Plain");
        let slot = show.insert_slot(None, true, plain);
        let grp = show.make_cue(CueType::Group, None, slot.at);
        show.insert_cue(slot, grp);
        assert!(edit::set_list_timeline(&mut show, plain, true).is_err());
        assert!(edit::set_list_timeline(&mut show, 0, true).is_err());
        assert!(edit::set_list_timeline(&mut show, list, false).is_ok());
        assert!(show.lists[0].timeline.is_none());
    }

    /// A timeline group with a clip and a control cue that names the group,
    /// the clip's start, the clip and a marker; returns (group, clip, control).
    fn timeline_with_a_pause(show: &mut Show, at: TimelinePoint) -> (CueId, CueId, CueId) {
        let slot = show.insert_slot(None, true, 0);
        let g = crate::timeline::edit::new_timeline_group(show, slot);
        let slot = show.insert_slot(Some(g), false, 0);
        let clip = show.make_cue(CueType::Video, None, slot.at);
        let clip_id = clip.id;
        show.insert_cue(slot, clip);
        let slot = show.insert_slot(Some(clip_id), false, 0);
        let mut p = show.make_cue(CueType::Control, None, slot.at);
        p.kind = CueKind::Control(ControlCue {
            action: ControlAction::TimelinePause,
            target: None,
            timeline: Some(TimelineKey::Group(g)),
            at: Some(at),
            freeze: PauseFreeze::Clips,
            clips: vec![clip_id],
            freeze_live: false,
            fade: None,
            ..Default::default()
        });
        let pid = p.id;
        show.insert_cue(slot, p);
        (g, clip_id, pid)
    }

    #[test]
    fn duplicating_a_timeline_group_aims_its_cues_at_the_copy() {
        let mut show = Show::default();
        let (g, clip, p) = timeline_with_a_pause(&mut show, TimelinePoint::Cue(CueId(0)));
        if let CueKind::Control(c) = &mut show.cues.iter_mut().find(|c| c.id == p).unwrap().kind {
            c.at = Some(TimelinePoint::Cue(clip));
        }
        let copy = show.duplicate(show.cue_index(g).unwrap());
        let kids: Vec<CueId> = show.children(copy).iter().map(|c| c.id).collect();
        assert_eq!(kids.len(), 2);
        let c = control_of(&show, kids[1]);
        assert_eq!(c.timeline, Some(TimelineKey::Group(copy)));
        assert_eq!(c.at, Some(TimelinePoint::Cue(kids[0])));
        assert_eq!(c.clips, vec![kids[0]]);
        // The original is as it was.
        let o = control_of(&show, p);
        assert_eq!(o.timeline, Some(TimelineKey::Group(g)));
        assert_eq!(
            (o.at, o.clips.clone()),
            (Some(TimelinePoint::Cue(clip)), vec![clip])
        );
        // A control cue duplicated on its own keeps its aim.
        let alone = show.duplicate(show.cue_index(p).unwrap());
        let a = control_of(&show, alone);
        assert_eq!(a.timeline, Some(TimelineKey::Group(g)));
        assert_eq!(a.clips, vec![clip]);
    }

    #[test]
    fn duplicating_a_group_aims_the_cues_in_it_at_the_copies() {
        let aim_of = |c: &Cue| c.kind.clone().target_mut().and_then(|t| *t);
        let mut show = Show::default();
        let (g, clip, _) = timeline_with_a_pause(&mut show, TimelinePoint::Time(1.0));
        // A clip Pause cue, a fade and a stop in the group aim at its clip; a
        // stop aims at a cue outside it.
        let outside = show.make_cue(CueType::Video, None, show.cues.len());
        let outside_id = outside.id;
        show.cues.push(outside);
        let aim = |show: &mut Show, ty: CueType, at: CueId| {
            let slot = show.insert_slot(Some(clip), false, 0);
            let mut c = show.make_cue(ty, None, slot.at);
            *c.kind.target_mut().unwrap() = Some(at);
            if let CueKind::Control(ctl) = &mut c.kind {
                ctl.action = ControlAction::Pause;
            }
            let id = c.id;
            show.insert_cue(slot, c);
            id
        };
        let pause = aim(&mut show, CueType::Control, clip);
        let fade = aim(&mut show, CueType::Fade, clip);
        let stop = aim(&mut show, CueType::Stop, outside_id);
        for id in [pause, fade, stop] {
            assert_eq!(show.cue(id).unwrap().parent, Some(g));
        }
        let copy = show.duplicate(show.cue_index(g).unwrap());
        let kids = show.children(copy);
        let new_clip = kids
            .iter()
            .find(|c| c.kind.cue_type() == CueType::Video)
            .unwrap()
            .id;
        assert_ne!(new_clip, clip);
        let target = |ty: CueType| {
            let c = kids.iter().find(|c| c.kind.cue_type() == ty).unwrap();
            aim_of(c)
        };
        assert_eq!(
            target(CueType::Control),
            Some(new_clip),
            "the clip's Pause cue"
        );
        assert_eq!(target(CueType::Fade), Some(new_clip));
        assert_eq!(
            target(CueType::Stop),
            Some(outside_id),
            "outside the group: kept"
        );
        // The originals are as they were.
        for id in [pause, fade] {
            assert_eq!(aim_of(show.cue(id).unwrap()), Some(clip));
        }
        // A fade duplicated on its own keeps its aim.
        let alone = show.duplicate(show.cue_index(fade).unwrap());
        assert_eq!(aim_of(show.cue(alone).unwrap()), Some(clip));
    }

    #[test]
    fn pasting_aims_the_timeline_fields_at_the_copies_or_drops_what_another_show_means() {
        let mut show = Show::default();
        let (g, clip, p) = timeline_with_a_pause(&mut show, TimelinePoint::Marker(1));
        // The whole group, in this show: aimed at the copies, the marker kept.
        let cues = show.copy_cues(&[g]);
        let heads = show.paste_cues(&cues, None, 0, true, false);
        let kids: Vec<CueId> = show.children(heads[0]).iter().map(|c| c.id).collect();
        let c = control_of(&show, kids[1]);
        assert_eq!(c.timeline, Some(TimelineKey::Group(heads[0])));
        assert_eq!(
            (c.at, c.clips.clone()),
            (Some(TimelinePoint::Marker(1)), vec![kids[0]])
        );
        // The control cue alone, in this show: it keeps its aim.
        let cues = show.copy_cues(&[p]);
        let alone = show.paste_cues(&cues, None, 0, true, false)[0];
        let a = control_of(&show, alone);
        assert_eq!(a.timeline, Some(TimelineKey::Group(g)));
        assert_eq!(
            (a.at, a.clips.clone()),
            (Some(TimelinePoint::Marker(1)), vec![clip])
        );
        // In another show: the group, its clip and its marker mean nothing there.
        let mut other = Show::default();
        let cues = show.copy_cues(&[p]);
        let there = other.paste_cues(&cues, None, 0, false, false)[0];
        let t = control_of(&other, there);
        assert_eq!((t.timeline, t.at, t.clips.len()), (None, None, 0));
        // A list there is another list too; a time is a time.
        if let CueKind::Control(c) = &mut show.cues.iter_mut().find(|c| c.id == p).unwrap().kind {
            c.timeline = Some(TimelineKey::List(1));
            c.at = Some(TimelinePoint::Time(5.0));
        }
        let cues = show.copy_cues(&[p]);
        let there = other.paste_cues(&cues, None, 0, false, false)[0];
        let t = control_of(&other, there);
        assert_eq!((t.timeline, t.at), (None, Some(TimelinePoint::Time(5.0))));
        // The whole group in another show comes with its marker.
        let cues = show.copy_cues(&[g]);
        let heads = other.paste_cues(&cues, None, 0, false, false);
        let kids: Vec<CueId> = other.children(heads[0]).iter().map(|c| c.id).collect();
        let c = control_of(&other, kids[1]);
        assert_eq!(c.clips, vec![kids[0]]);
        // (Its timeline was made a list above: that list is not in this show.)
        assert_eq!((c.timeline, c.at), (None, Some(TimelinePoint::Time(5.0))));
    }

    #[test]
    fn removing_a_list_forgets_what_aimed_at_its_timeline_and_clips() {
        let mut show = Show::default();
        let gone = crate::timeline::edit::new_timeline_list(&mut show, "Gone");
        let kept = crate::timeline::edit::new_timeline_list(&mut show, "Kept");
        let slot = show.insert_slot(None, false, gone);
        let clip = show.make_cue(CueType::Video, None, slot.at);
        let clip_id = clip.id;
        show.insert_cue(slot, clip);
        let aim = |show: &mut Show, key: TimelineKey, at: TimelinePoint| {
            let mut c = show.make_cue(CueType::Control, None, show.cues.len());
            c.kind = CueKind::Control(ControlCue {
                action: ControlAction::TimelineJump,
                target: None,
                timeline: Some(key),
                at: Some(at),
                freeze: PauseFreeze::Clips,
                clips: vec![clip_id],
                freeze_live: false,
                fade: None,
                ..Default::default()
            });
            let id = c.id;
            let slot = show.insert_slot(None, false, 0);
            show.insert_cue(slot, c);
            id
        };
        let at_gone = aim(&mut show, TimelineKey::List(gone), TimelinePoint::Marker(3));
        let at_kept = aim(
            &mut show,
            TimelineKey::List(kept),
            TimelinePoint::Cue(clip_id),
        );
        let at_kept_marker = aim(&mut show, TimelineKey::List(kept), TimelinePoint::Marker(3));
        assert_eq!(show.remove_list(gone), vec![clip_id]);
        let a = control_of(&show, at_gone);
        assert_eq!((a.timeline, a.at, a.clips.len()), (None, None, 0));
        let b = control_of(&show, at_kept);
        assert_eq!(
            (b.timeline, b.at, b.clips.len()),
            (Some(TimelineKey::List(kept)), None, 0)
        );
        let c = control_of(&show, at_kept_marker);
        assert_eq!(c.at, Some(TimelinePoint::Marker(3)));
    }

    #[test]
    fn a_cues_further_displays_lose_one_that_goes_and_are_mapped_when_pasted() {
        let mut show = Show::default();
        let d1 = show.outputs[0].id;
        let d2 = show.add_display();
        let d3 = show.add_display();
        let mut v = show.make_cue(CueType::Video, None, 0);
        v.kind.media_mut().unwrap().output = Some(d1);
        v.kind.media_mut().unwrap().also_on = vec![d2, d3];
        let vid = v.id;
        show.cues.push(v);
        let also =
            |show: &Show, id: CueId| show.cue(id).unwrap().kind.media().unwrap().also_on.clone();
        show.remove_output(d2);
        assert_eq!(also(&show, vid), vec![d3]);
        // The home going: the cue moves to the first display, and isn't "also" on it.
        show.cues[0].kind.media_mut().unwrap().output = Some(d3);
        show.cues[0].kind.media_mut().unwrap().also_on = vec![d1];
        show.remove_output(d3);
        assert_eq!(
            show.cue(vid).unwrap().kind.media().unwrap().output,
            Some(d1)
        );
        assert!(also(&show, vid).is_empty(), "d1 is its home now");
        // Pasted here, the displays are kept; in a show without them they go,
        // and one that becomes the home display goes too.
        let d4 = show.add_display();
        show.cues[0].kind.media_mut().unwrap().also_on = vec![d4];
        let cues = show.copy_cues(&[vid]);
        let here = show.paste_cues(&cues, None, 0, true, false)[0];
        assert_eq!(also(&show, here), vec![d4]);
        let mut other = Show::default();
        let there = other.paste_cues(&cues, None, 0, false, false)[0];
        assert!(also(&other, there).is_empty());
        let mut other = Show::default();
        let o1 = other.outputs[0].id;
        let mut c = cues.clone();
        c[0].kind.media_mut().unwrap().output = Some(OutputId(999));
        c[0].kind.media_mut().unwrap().also_on = vec![o1, OutputId(998)];
        let there = other.paste_cues(&c, None, 0, false, false)[0];
        assert_eq!(
            other.cue(there).unwrap().kind.media().unwrap().output,
            Some(o1)
        );
        assert!(also(&other, there).is_empty());
    }

    #[test]
    fn every_action_is_in_all_once_with_the_timeline_ones_last() {
        let n = ControlAction::ALL.len();
        for (i, a) in ControlAction::ALL.into_iter().enumerate() {
            assert_eq!(
                ControlAction::ALL.iter().filter(|b| **b == a).count(),
                1,
                "{a:?}"
            );
            // The timeline ones are the last four, in TIMELINE's order.
            assert_eq!(
                a.is_timeline(),
                i >= n - ControlAction::TIMELINE.len(),
                "{a:?}"
            );
            assert!(!a.label().is_empty() && !a.description().is_empty());
            let json = serde_json::to_string(&a).unwrap();
            assert_eq!(serde_json::from_str::<ControlAction>(&json).unwrap(), a);
        }
        assert_eq!(
            ControlAction::ALL[n - ControlAction::TIMELINE.len()..],
            ControlAction::TIMELINE
        );
        for a in ControlAction::TIMELINE {
            assert!(a.is_timeline() && !a.needs_target());
        }
        // Every variant: a new one must be added to ALL (the match fails to
        // compile without its arm here).
        for a in ControlAction::ALL {
            match a {
                ControlAction::Start
                | ControlAction::Pause
                | ControlAction::Resume
                | ControlAction::Load
                | ControlAction::Reset
                | ControlAction::GoTo
                | ControlAction::Arm
                | ControlAction::Disarm
                | ControlAction::Devamp
                | ControlAction::Memo
                | ControlAction::SetVariant
                | ControlAction::TimelineRun
                | ControlAction::TimelinePause
                | ControlAction::TimelineStop
                | ControlAction::TimelineJump => {}
            }
        }
        assert!(ControlAction::Pause.needs_target());
    }
}
