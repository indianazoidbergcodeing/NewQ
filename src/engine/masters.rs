//! The override controls' masters in the engine (`crate::masters`): set by
//! the operator (the Overrides panel, OSC, a MIDI fader) on this computer or
//! a show network's primary, taken from the primary on a follower; glided by
//! the app with this computer's own time (`masters_glide`, never the shared
//! clock's; a paused show's masters move too); the sound ones multiplied into each voice's gain each tick (and its
//! first, `master_gain`), the picture ones read by the app, which covers each
//! display with black at `1 - display_master` (`app.rs`).
//!
//! Not the audition's (its engine's masters stay at normal: it is heard on
//! this computer alone), and not an LTC timecode voice's (a signal, not the
//! show's sound).

use super::Engine;
use crate::masters::{Master, MasterNow};
use crate::show::{MediaCue, OutputId};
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

    /// Move the masters' glides on by `dt` seconds of this computer's own
    /// time (the app, each pass, whatever plays or is paused). Never by a
    /// shared clock (R21): a follower's shared time put right backwards
    /// would hold a blackout, forwards make it jump. Not done by `tick`.
    pub fn masters_glide(&mut self, dt: f64) {
        self.masters.tick(dt);
    }

    /// A master is gliding, or moved since the last ask (so the last step
    /// of a glide is always drawn): draw again.
    pub fn masters_moving(&mut self) -> bool {
        self.masters.take_moving()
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

    /// The sound masters as they are this tick, to work out a voice's gain
    /// when it is set (`SoundMasters::of`), whatever voice is there then
    /// (one a seek or a take-up made during the tick too).
    pub(super) fn sound_masters(&self) -> SoundMasters {
        if !self.masters.moves_sound() {
            return SoundMasters::default();
        }
        SoundMasters {
            on: true,
            masters: self.masters.clone(),
            buses: self.audio.bus_outputs(),
            first: self.audio.first_output(),
        }
    }
}

/// The sound masters of one tick (`Engine::sound_masters`). All at normal
/// (`on` false): every gain is 1.
#[derive(Default)]
pub(super) struct SoundMasters {
    on: bool,
    masters: crate::masters::Masters,
    buses: HashMap<crate::show::BusId, Option<crate::show::AudioOutputId>>,
    first: Option<crate::show::AudioOutputId>,
}

impl SoundMasters {
    /// What voice `vo` of a cue playing on `own` (its media's audio output)
    /// is multiplied by: a voice on a bus by the bus's output as it was when
    /// it was made (`Voice::bus`), else the cue's, else the first.
    pub(super) fn of(
        &self,
        vo: &crate::media::audio::Voice,
        own: Option<crate::show::AudioOutputId>,
    ) -> f32 {
        if !self.on {
            return 1.0;
        }
        let out = match vo.bus() {
            Some(b) => self.buses.get(&b).copied().flatten(),
            None => own,
        };
        self.masters.sound_gain(out.or(self.first))
    }
}
