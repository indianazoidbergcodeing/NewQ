//! Values a controller moves from outside: what an OSC message or a MIDI
//! fader sets on a cue (its level, opacity, position or scale), and the
//! show's MIDI fader mappings (a control change on a channel to a cue's value,
//! over a range). How a value is applied is `crate::outside`; its glide on a
//! playing cue is `engine::outside`.

use super::{MIN_DB, MediaCue};
use crate::show::Kept;
use serde::{Deserialize, Serialize};

/// The loudest a cue's level can be set to from outside, as the inspector's slider.
pub const MAX_DB: f32 = 12.0;

/// A value of a cue that a controller can move.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ValueTarget {
    /// Its level, in dB (`MediaCue::volume_db`).
    Level,
    /// Its opacity, 0 to 1.
    Opacity,
    /// Its centre's offset across, as a fraction of its display's width.
    X,
    /// Its centre's offset down, as a fraction of its display's height.
    Y,
    /// Its size, both ways (1 = as fitted).
    Scale,
    ScaleX,
    ScaleY,
    /// One a newer NewQ wrote: kept as it was, and moves nothing here.
    #[serde(untagged)]
    Other(Kept),
}

impl ValueTarget {
    /// The ones the MIDI page offers.
    pub const OFFERED: [ValueTarget; 5] = [
        ValueTarget::Level,
        ValueTarget::Opacity,
        ValueTarget::X,
        ValueTarget::Y,
        ValueTarget::Scale,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ValueTarget::Level => "Level (dB)",
            ValueTarget::Opacity => "Opacity",
            ValueTarget::X => "Position across",
            ValueTarget::Y => "Position down",
            ValueTarget::Scale => "Scale",
            ValueTarget::ScaleX => "Scale across",
            ValueTarget::ScaleY => "Scale down",
            ValueTarget::Other(_) => "Unknown (a newer NewQ's)",
        }
    }

    /// The range a fader covers by default: the whole of a level, opacity 0
    /// to 1, a position from one edge to the other, a scale to twice the size.
    pub fn default_range(self) -> (f32, f32) {
        match self {
            ValueTarget::Level => (MIN_DB, 0.0),
            ValueTarget::Opacity => (0.0, 1.0),
            ValueTarget::X | ValueTarget::Y => (-0.5, 0.5),
            ValueTarget::Scale | ValueTarget::ScaleX | ValueTarget::ScaleY => (0.0, 2.0),
            ValueTarget::Other(_) => (0.0, 1.0),
        }
    }

    /// The most and least a value may be set to (constants, so a clamp to
    /// them never panics).
    pub fn limits(self) -> (f32, f32) {
        match self {
            ValueTarget::Level => (MIN_DB, MAX_DB),
            ValueTarget::Opacity => (0.0, 1.0),
            ValueTarget::X | ValueTarget::Y => (-10.0, 10.0),
            ValueTarget::Scale | ValueTarget::ScaleX | ValueTarget::ScaleY => (-20.0, 20.0),
            ValueTarget::Other(_) => (0.0, 0.0),
        }
    }

    /// `v` kept within the limits; None for a number that isn't one.
    pub fn bounded(self, v: f32) -> Option<f32> {
        if !v.is_finite() || matches!(self, ValueTarget::Other(_)) {
            return None;
        }
        let (lo, hi) = self.limits();
        Some(v.max(lo).min(hi))
    }

    /// The value as the cue has it stored (for `Scale`, across).
    pub fn stored(self, m: &MediaCue) -> f32 {
        match self {
            ValueTarget::Level => m.volume_db,
            ValueTarget::Opacity => m.opacity,
            ValueTarget::X => m.transform.x,
            ValueTarget::Y => m.transform.y,
            ValueTarget::Scale | ValueTarget::ScaleX => m.transform.scale_x,
            ValueTarget::ScaleY => m.transform.scale_y,
            ValueTarget::Other(_) => 0.0,
        }
    }

    /// Store `v` in the cue.
    pub fn store(self, m: &mut MediaCue, v: f32) {
        match self {
            ValueTarget::Level => m.volume_db = v,
            ValueTarget::Opacity => m.opacity = v,
            ValueTarget::X => m.transform.x = v,
            ValueTarget::Y => m.transform.y = v,
            ValueTarget::Scale => {
                m.transform.scale_x = v;
                m.transform.scale_y = v;
            }
            ValueTarget::ScaleX => m.transform.scale_x = v,
            ValueTarget::ScaleY => m.transform.scale_y = v,
            ValueTarget::Other(_) => {}
        }
    }

    /// Whether it is about the picture (and so means nothing to a sound).
    pub fn is_picture(self) -> bool {
        !matches!(self, ValueTarget::Level | ValueTarget::Other(_))
    }
}

/// A MIDI fader: control change `cc` on `channel` sets `target` of cue
/// `cue`, from `low` (at 0) to `high` (at 127). The range may run either way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MidiFader {
    /// 0 to 15 (channel 1 to 16).
    pub channel: u8,
    /// The controller number, 0 to 127.
    pub cc: u8,
    /// The cue's number, as written.
    #[serde(default)]
    pub cue: String,
    pub target: ValueTarget,
    pub low: f32,
    pub high: f32,
    /// An override master it moves in place of a cue (`crate::masters`):
    /// `sound`, `picture`, `output/<name>`, `display/<name>`
    /// (`remote::MasterRef::parse`). Empty: it moves its cue. Unwritten
    /// when empty; an older NewQ reads the fader as one with no cue, which
    /// moves nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub master: String,
}

impl MidiFader {
    /// A fader for `target`, over its default range, not yet learnt (CC 0 on channel 1).
    pub fn new(target: ValueTarget) -> MidiFader {
        let (low, high) = target.default_range();
        MidiFader {
            channel: 0,
            cc: 0,
            cue: String::new(),
            target,
            low,
            high,
            master: String::new(),
        }
    }

    /// What a control change's value (0 to 127) sets. A range from the file
    /// that isn't numbers sets nothing.
    pub fn value_at(&self, cc_value: u8) -> Option<f32> {
        let t = f32::from(cc_value.min(127)) / 127.0;
        let v = self.low + (self.high - self.low) * t;
        self.target.bounded(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::show::{RemoteSettings, Show};

    #[test]
    fn a_fader_runs_over_its_range_either_way() {
        let mut f = MidiFader::new(ValueTarget::Opacity);
        assert_eq!(f.value_at(0), Some(0.0));
        assert_eq!(f.value_at(127), Some(1.0));
        (f.low, f.high) = (1.0, 0.0);
        assert_eq!(f.value_at(127), Some(0.0));
        assert!((f.value_at(64).unwrap() - 0.496).abs() < 0.01);
        // Inverted, NaN or out-of-range bounds from a hand-edited file don't panic.
        (f.low, f.high) = (f32::NAN, 2.0);
        assert_eq!(f.value_at(10), None);
        (f.low, f.high) = (5.0, -5.0);
        assert_eq!(f.value_at(0), Some(1.0));
        let level = MidiFader::new(ValueTarget::Level);
        assert_eq!(level.value_at(0), Some(MIN_DB));
        assert_eq!(level.value_at(127), Some(0.0));
    }

    #[test]
    fn old_settings_load_and_no_faders_are_not_written() {
        let old = r#"{"osc":true,"osc_port":53000,"midi":false,"midi_port":null,
            "midi_channel":null,"msc_device":null,"mtc":false,"web":false,
            "web_port":8080,"web_pin":"","osc_feedback":""}"#;
        let r: RemoteSettings = serde_json::from_str(old).unwrap();
        assert!(r.midi_faders.is_empty());
        let written = serde_json::to_string(&r).unwrap();
        assert!(!written.contains("midi_faders"), "{written}");
        let show = Show::default();
        assert!(
            !serde_json::to_string(&show)
                .unwrap()
                .contains("midi_faders")
        );
    }

    #[test]
    fn faders_are_kept_and_a_newer_target_is_kept_as_written() {
        let mut r = RemoteSettings::default();
        let mut f = MidiFader::new(ValueTarget::Level);
        f.cue = "3".into();
        f.cc = 7;
        r.midi_faders.push(f.clone());
        let json = serde_json::to_string(&r).unwrap();
        let back: RemoteSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.midi_faders, vec![f]);

        let newer = json.replace("\"Level\"", "{\"Hue\":{\"turns\":1}}");
        let back: RemoteSettings = serde_json::from_str(&newer).unwrap();
        assert!(matches!(back.midi_faders[0].target, ValueTarget::Other(_)));
        assert_eq!(back.midi_faders[0].value_at(127), None, "moves nothing");
        let again = serde_json::to_string(&back).unwrap();
        assert!(again.contains("{\"Hue\":{\"turns\":1}}"), "{again}");

        // A fader this NewQ can't read at all is left out, not a show that fails.
        let broken = json.replace("\"cc\":7", "\"cc\":\"seven\"");
        let back: RemoteSettings = serde_json::from_str(&broken).unwrap();
        assert!(back.midi_faders.is_empty());
    }
}
