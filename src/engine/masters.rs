//! The override controls' masters in the engine (`crate::masters`): set by
//! the operator (the Overrides panel, OSC, a MIDI fader) on this computer or
//! a show network's primary, taken from the primary on a follower; ticked at
//! the top of `tick` by the time that passed (a paused show's masters move
//! too); the sound ones multiplied into each voice's gain each tick (and its
//! first, `master_gain`), the picture ones read by the app, which covers each
//! display with black at `1 - display_master` (`app.rs`).
//!
//! Not the audition's (its engine's masters stay at normal: it is heard on
//! this computer alone), and not an LTC timecode voice's (a signal, not the
//! show's sound).

use super::Engine;
use crate::masters::{Master, MasterNow};
use crate::show::{MediaCue, OutputId, Show};
use std::collections::HashMap;

impl Engine {
    /// A master's setting.
    pub fn master(&self, m: Master) -> crate::masters::Fader {
        self.masters.fader(m)
    }

    /// Set a master's level and/or mute or black, as the operator does (the
    /// panel, OSC, a MIDI fader). Never a show edit. Refused (false) on a show
    /// network's follower: its masters are the primary's.
    pub fn set_master(&mut self, m: Master, level: Option<f32>, off: Option<bool>) -> bool {
        if self.net_follows() {
            return false;
        }
        self.masters.set(m, level, off)
    }

    /// Put a master back to normal (refused on a follower, as `set_master`).
    pub fn reset_master(&mut self, m: Master) -> bool {
        if self.net_follows() {
            return false;
        }
        self.masters.reset(m)
    }

    /// Every master straight back to normal: a show opened or a new one
    /// (`ui::load_into`), so a sound pulled down is never carried into it.
    pub fn masters_reset(&mut self) {
        self.masters.clear();
    }

    /// A master is gliding (or ended at the last tick): draw again.
    pub fn masters_moving(&self) -> bool {
        self.masters.moving()
    }

    /// The masters away from normal, by their setting (the status bar).
    pub fn masters_away(&self) -> Vec<MasterNow> {
        self.masters.away()
    }

    /// Bumped at each change of a setting (a primary sends them then).
    pub fn masters_mark(&self) -> u64 {
        self.masters.mark()
    }

    /// The settings, for the network (each computer glides by its own clock).
    pub fn masters_now(&self) -> Vec<MasterNow> {
        self.masters.away()
    }

    /// A follower takes the primary's settings (never refused: this is how
    /// its masters move).
    pub fn masters_follow(&mut self, list: &[MasterNow]) {
        self.masters.follow(list);
    }

    /// How bright display `display` is drawn now (`source`: the display it
    /// shows part of, else itself), 0 to 1.
    pub fn display_master(&self, display: OutputId, source: OutputId) -> f32 {
        self.masters.picture_level(display, source)
    }

    /// Display `display`'s own master alone (its picture is made of other
    /// displays' pictures, theirs already in them), 0 to 1.
    pub fn display_master_own(&self, display: OutputId) -> f32 {
        self.masters.now(Master::Display(display)).clamp(0.0, 1.0)
    }

    /// What the sound masters multiply cue `m`'s sound by now: the sound
    /// master's and that of the audio output it plays on (its bus's, else its
    /// own, else the first).
    pub(super) fn master_gain(&self, m: &MediaCue) -> f32 {
        let out = self.audio.sound_output(m.audio_output, m.audio_bus);
        self.masters
            .sound_gain(out.or_else(|| self.audio.first_output()))
    }

    /// Each playing cue's sound master gain, by instance; empty while every
    /// sound master is at normal and still. A voice on a bus plays on the
    /// bus's output as it was when it was made (`Voice::bus`).
    pub(super) fn sound_masters(&self, show: &Show) -> HashMap<u64, f32> {
        if !self.masters.moves_sound() {
            return HashMap::new();
        }
        self.active
            .iter()
            .filter_map(|a| {
                let vo = a.voice()?;
                let media = show.cue(a.cue_id).and_then(|c| c.kind.media());
                let out = match vo.bus() {
                    Some(b) => self.audio.sound_output(None, Some(b)),
                    None => media.and_then(|m| m.audio_output),
                };
                Some((
                    a.instance,
                    self.masters
                        .sound_gain(out.or_else(|| self.audio.first_output())),
                ))
            })
            .collect()
    }
}
