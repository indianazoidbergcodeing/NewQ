//! A camera cue's sound (*Play its sound*, `media::live_sound`): the voice
//! it plays on and what its source's process is asked to add to send it.
//!
//! The voice belongs to the picture's player (`VideoPlayer::with_sound`):
//! it is never the picture's clock, never holds up its start or its end, and
//! follows the cue's level, fades, pause and sound effects through
//! `ActiveCue::voice`. On a show network each computer opens the source
//! itself, as for its picture, and plays the sound only if the cue's audio
//! output plays here (R21: nothing waits for the primary).

use super::Engine;
use crate::media::audio::Voice;
use crate::media::live_sound::{self, SoundFrom};
use crate::show::{CameraCue, db_to_gain};

/// What a camera's sound adds to the opening of its source.
#[derive(Default)]
pub(super) struct LiveSound {
    pub voice: Option<Voice>,
    /// Added after the camera's FFmpeg input (the test pattern's tone).
    pub ffmpeg_in: Vec<String>,
    /// FFmpeg's second output, the sound.
    pub ffmpeg_out: Vec<String>,
    /// Added to the NDI helper's arguments.
    pub ndi: Vec<String>,
    /// Why it plays without its sound.
    pub warning: Option<String>,
}

impl Engine {
    /// The sound for camera cue `c`, if it is to play one here. Without
    /// *Play its sound* it is nothing at all: the source is opened exactly as
    /// it always was.
    pub(super) fn live_sound(&self, c: &CameraCue) -> LiveSound {
        let m = &c.media;
        if !c.sound
            || self
                .audio
                .is_elsewhere(self.audio.sound_output(m.audio_output, m.audio_bus))
        {
            return LiveSound::default();
        }
        let without = |why: String| LiveSound {
            warning: Some(format!("playing without its sound: {why}")),
            ..LiveSound::default()
        };
        if !self.audio.available() {
            return without("there is no audio output device".into());
        }
        let from = SoundFrom::of(&c.device);
        if from == SoundFrom::None {
            return without(
                "a screen has no sound to take here (a Live audio cue can play a sound input)"
                    .into(),
            );
        }
        let gain = if m.fade_in > 0.0 {
            0.0
        } else {
            db_to_gain(m.volume_db) * self.master_gain(m)
        };
        let matrix = Self::matrix_for(m, 2);
        let (mut voice, live, rate) = match self.audio.spawn_live_voice(
            gain,
            (m.audio_output, m.audio_channel),
            &m.sound_chain(),
            matrix.as_ref(),
            m.audio_bus,
        ) {
            Ok(v) => v,
            Err(e) => return without(format!("{e:#}")),
        };
        if from == SoundFrom::Input {
            return match voice.take_input(c.sound_input.as_deref(), c.sound_channel, live) {
                Ok(()) => LiveSound {
                    voice: Some(voice),
                    ..LiveSound::default()
                },
                Err(e) => without(format!("its sound input: {e:#}")),
            };
        }
        let (listener, port) = match live_sound::listen() {
            Ok(l) => l,
            Err(e) => return without(format!("{e:#}")),
        };
        if let Err(e) = live_sound::spawn_reader(listener, live) {
            return without(format!("{e:#}"));
        }
        if crate::ndi::source_of(&c.device).is_some() {
            LiveSound {
                voice: Some(voice),
                ndi: vec![live_sound::ndi_sound_arg(port, rate)],
                ..LiveSound::default()
            }
        } else {
            LiveSound {
                voice: Some(voice),
                ffmpeg_in: live_sound::extra_input(&c.device, rate),
                ffmpeg_out: live_sound::sound_output_args(
                    live_sound::sound_input_index(&c.device),
                    rate,
                    port,
                ),
                ..LiveSound::default()
            }
        }
    }
}
