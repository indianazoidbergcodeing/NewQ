//! Cue values set from outside: an OSC message (`/cue/3/opacity 0.5`,
//! `qlab.rs`) or a MIDI fader (`show::faders`) moves a cue's level, opacity,
//! position or scale.
//!
//! The rule, as QLab's: a value set from outside changes the cue itself, as an
//! edit made in the inspector would (so it is saved, marked unsaved, and a
//! burst of moves is one step to undo: `History` takes a run of changes less
//! than `history::SETTLE` apart as one), and every playing instance of the
//! cue glides to it (`engine/outside.rs`, `GLIDE`). Where the show can't be
//! edited (Show mode, a test's copy of the show) the cue is left as it is and
//! the playing instances alone take the value, holding it until they end.
//! A show network's follower listens to no controller (ruling R8); on the
//! primary a change to the cue reaches the followers as any edit does.

use crate::engine::Engine;
use crate::show::{CueId, CueKind, Show, ValueTarget};

/// What a set did.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    /// The value it was set to (after a relative change, and within its limits).
    pub value: f32,
    /// How many playing instances took it.
    pub live: usize,
    /// Whether the stored cue was changed.
    pub stored: bool,
}

/// Whether `target` means something to this kind of cue.
pub fn fits(kind: &CueKind, target: ValueTarget) -> Result<(), String> {
    let sound_only = matches!(kind, CueKind::Audio(_) | CueKind::LiveAudio(_));
    let picture_only = matches!(
        kind,
        CueKind::Image(_) | CueKind::Text(_) | CueKind::Shape(_) | CueKind::Shader(_)
    );
    if kind.media().is_none() {
        return Err("it plays no sound or picture".into());
    }
    if sound_only && target.is_picture() {
        return Err("it is a sound, with no picture".into());
    }
    if picture_only && target == ValueTarget::Level {
        return Err("it is a picture, with no sound".into());
    }
    if matches!(target, ValueTarget::Other(_)) {
        return Err("this NewQ doesn't know that value".into());
    }
    Ok(())
}

/// The value now: what a playing instance holds from outside, else the cue's.
pub fn current(show: &Show, engine: &Engine, cue: CueId, target: ValueTarget) -> Option<f32> {
    let m = show.cue(cue)?.kind.media()?;
    Some(
        engine
            .held_from_outside(cue, target)
            .unwrap_or_else(|| target.stored(m)),
    )
}

/// Set `target` of `cue` to `value` (added to the value now with
/// `relative`). `may_edit`: the stored cue may change (not in Show mode).
pub fn set(
    show: &mut Show,
    engine: &mut Engine,
    cue: CueId,
    target: ValueTarget,
    value: f32,
    relative: bool,
    may_edit: bool,
) -> Result<Done, String> {
    let c = show.cue(cue).ok_or("there is no such cue")?;
    fits(&c.kind, target)?;
    let base = if relative {
        current(show, engine, cue, target).unwrap_or(0.0)
    } else {
        0.0
    };
    let value = target
        .bounded(base + value)
        .ok_or("the value is not a number")?;
    let mut stored = false;
    if may_edit
        && let Some(m) = show
            .cues
            .iter_mut()
            .find(|c| c.id == cue)
            .and_then(|c| c.kind.media_mut())
    {
        // Only a change marks the show unsaved and makes a step to undo.
        if target.stored(m) != value
            || (target == ValueTarget::Scale && m.transform.scale_y != value)
        {
            target.store(m, value);
        }
        stored = true;
    }
    let live = engine.set_from_outside(cue, target, value, !stored);
    if !stored && live == 0 {
        // Nothing changed and nothing shows it: not an "ok".
        return Err(if may_edit {
            "it can't be changed here".into()
        } else {
            "it isn't playing (in Show mode only a playing cue takes a value)".into()
        });
    }
    Ok(Done {
        value,
        live,
        stored,
    })
}

/// A control change from the MIDI input: the show's faders on that channel
/// and controller set their cues. Returns what to say, if anything (a fader
/// whose cue is missing says so once per move, which the log's repeat filter
/// folds).
#[cfg(test)]
pub fn midi_cc(
    show: &mut Show,
    engine: &mut Engine,
    channel: u8,
    cc: u8,
    value: u8,
    may_edit: bool,
    told: &mut Said,
) -> Vec<String> {
    midi_cc_with(show, engine, (channel, cc, value), may_edit, true, told)
}

/// `midi_cc`; `masters`: a fader given a master may move it (not while Test
/// Mode runs, as the Overrides panel is greyed then).
pub fn midi_cc_with(
    show: &mut Show,
    engine: &mut Engine,
    (channel, cc, value): (u8, u8, u8),
    may_edit: bool,
    masters: bool,
    told: &mut Said,
) -> Vec<String> {
    let mut said = Vec::new();
    let faders: Vec<_> = show
        .remote
        .midi_faders
        .iter()
        .filter(|f| f.channel == channel && f.cc == cc)
        .cloned()
        .collect();
    for f in faders {
        // A fader given a master moves it (never a show edit), not a cue.
        if !f.master.trim().is_empty() {
            let Some(v) = f.value_at(value).filter(|_| masters) else {
                continue;
            };
            let found = crate::remote::MasterRef::parse(&f.master)
                .ok_or_else(|| format!("{:?} is no master this NewQ knows", f.master))
                .and_then(|r| crate::masters::find(show, &r));
            let key = Said::missing(&f.master);
            match found {
                Ok(m) => {
                    told.first(key, true);
                    engine.set_master(m, Some(v), None);
                }
                Err(e) => {
                    if told.first(key, false) {
                        said.push(format!(
                            "MIDI fader (CC {cc} on channel {}): {e}",
                            channel + 1
                        ));
                    }
                }
            }
            continue;
        }
        // A fader not yet given a cue moves nothing (never an unnumbered cue).
        if f.cue.trim().is_empty() {
            continue;
        }
        let Some(v) = f.value_at(value) else { continue };
        let Some(id) = show
            .cues
            .iter()
            .find(|c| c.number == f.cue.trim())
            .map(|c| c.id)
        else {
            if told.first(Said::missing(&f.cue), false) {
                said.push(format!(
                    "MIDI fader (CC {cc} on channel {}): there is no cue numbered {}",
                    channel + 1,
                    f.cue
                ));
            }
            continue;
        };
        told.first(Said::missing(&f.cue), true);
        let r = set(show, engine, id, f.target, v, false, may_edit);
        if told.first(Said::key(id, f.target), r.is_ok())
            && let Err(e) = r
        {
            said.push(format!("MIDI fader: cue {}: {e}", f.cue));
        }
    }
    said
}

/// What was said of values from outside that couldn't be set: said once per
/// cue and value until one is set (a fader sends dozens a second).
#[derive(Default, Debug)]
pub struct Said(std::collections::HashSet<String>, u64);

/// The most failures remembered as said; past it, all are forgotten (and
/// said again once each).
pub const MOST_SAID: usize = 256;

impl Said {
    /// Forget what was said of another show (`UiState::show_epoch`).
    pub fn for_show(&mut self, epoch: u64) {
        if self.1 != epoch {
            self.1 = epoch;
            self.0.clear();
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn key(cue: CueId, target: ValueTarget) -> String {
        format!("{}:{target:?}", cue.0)
    }

    /// A cue named that isn't in the show.
    pub fn missing(cue: &str) -> String {
        format!("missing:{}", cue.trim())
    }

    /// Whether to say a failure of `key` now (the first since one
    /// succeeded); `ok` forgets it.
    pub fn first(&mut self, key: String, ok: bool) -> bool {
        if ok {
            self.0.remove(&key);
            false
        } else {
            if self.0.len() >= MOST_SAID && !self.0.contains(&key) {
                self.0.clear();
            }
            self.0.insert(key)
        }
    }
}

/// Learn the next control change for fader `index`: give it this channel and
/// controller. What to say.
pub fn learn(show: &mut Show, index: usize, channel: u8, cc: u8) -> Option<String> {
    let f = show.remote.midi_faders.get_mut(index)?;
    f.channel = channel & 0x0F;
    f.cc = cc & 0x7F;
    Some(format!(
        "MIDI fader {} learnt: CC {} on channel {}",
        index + 1,
        f.cc,
        f.channel + 1
    ))
}

/// A control change from the MIDI input, run on the main thread: learnt by
/// the fader waiting for one (`UiState::fader_learn`), else moving the faders
/// on it.
pub fn midi_command(
    show: &mut Show,
    engine: &mut Engine,
    st: &mut crate::ui::UiState,
    channel: u8,
    cc: u8,
    value: u8,
) {
    // A learn gone stale (another show, Settings closed, Show mode) is let
    // go, and the control change moves the faders as any other.
    let wanted = learning(st, show.remote.midi_faders.len());
    if st.fader_learn.take().is_some()
        && let Some(i) = wanted
    {
        if let Some(said) = learn(show, i, channel, cc) {
            engine.log(said);
        }
        return;
    }
    let edit = crate::qlab::run::may_edit(st);
    st.outside_said.for_show(st.show_epoch);
    let masters = !st.test_locked;
    let told = &mut st.outside_said;
    for said in midi_cc_with(show, engine, (channel, cc, value), edit, masters, told) {
        engine.log(said);
    }
}

/// The fader waiting to learn, if it still may: asked for on this show
/// (`UiState::show_epoch`), with the MIDI settings open, where the show may be
/// edited (not Show mode). Settings draws its button by this too, so a learn
/// that went stale is never shown armed.
pub fn learning(st: &crate::ui::UiState, faders: usize) -> Option<usize> {
    let (i, epoch) = st.fader_learn?;
    let open = st.settings_open() && st.settings_page == crate::ui::SettingsPage::Midi;
    (epoch == st.show_epoch && open && crate::qlab::run::may_edit(st) && i < faders).then_some(i)
}

#[cfg(test)]
mod tests;
