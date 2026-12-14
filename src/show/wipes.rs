//! Wipes: a picture cue that enters by a wipe (`Transition::Wipe`, `Iris`,
//! `ClockWipe`) and how it looks (`MediaCue::wipe`: its direction and soft
//! edge).
//!
//! A wipe hands over as a crossfade does, but by place instead of by level:
//! the incoming picture is drawn at its own opacity from the start, and
//! shows only where the wipe has reached (`layer_mix`'s `wipe_cover`, in the
//! display's own frame, 0..1 across it); what it replaces stays fully up
//! under it, its sound fading, and stops when the wipe ends. The wipe's
//! progress follows the cue's fade curve over its fade-in time.
//!
//! A later NewQ's direction is kept as it was written (`Other(Kept)`) and
//! wipes here the shape's first way; a later NewQ's transition is
//! `Transition::Other` (it fades in, `show::compat`). An older NewQ reads
//! these transitions as its `Other` too (0.27.2 on: before, a value it
//! didn't know stopped the show loading), and drops `wipe`.

use super::*;

/// The shape a wipe's edge has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WipeShape {
    /// A straight edge crossing the display.
    Line,
    /// A circle from (or to) the middle of the display.
    Iris,
    /// A hand sweeping round the middle, from twelve o'clock.
    Clock,
}

impl WipeShape {
    /// The shader's code for it (`MixUniform::wipe`'s first number).
    pub fn code(self) -> u32 {
        match self {
            WipeShape::Line => 1,
            WipeShape::Iris => 2,
            WipeShape::Clock => 3,
        }
    }
    /// The ways it can go, its usual one first.
    pub fn directions(self) -> &'static [WipeDirection] {
        match self {
            WipeShape::Line => &[
                WipeDirection::Right,
                WipeDirection::Left,
                WipeDirection::Down,
                WipeDirection::Up,
                WipeDirection::DownRight,
                WipeDirection::DownLeft,
                WipeDirection::UpRight,
                WipeDirection::UpLeft,
            ],
            WipeShape::Iris => &[WipeDirection::Open, WipeDirection::Close],
            WipeShape::Clock => &[WipeDirection::Clockwise, WipeDirection::Anticlockwise],
        }
    }
}

/// Which way a wipe goes: for a straight wipe, the way its edge travels; for
/// an iris, opening or closing; for a clock wipe, which way round.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WipeDirection {
    /// From the left edge to the right.
    #[default]
    Right,
    Left,
    /// From the top to the bottom.
    Down,
    Up,
    /// From the top left corner to the bottom right.
    DownRight,
    DownLeft,
    UpRight,
    UpLeft,
    /// An iris opening from the middle.
    Open,
    /// An iris closing to the middle (the new picture comes in from the edges).
    Close,
    Clockwise,
    Anticlockwise,
    /// One a newer NewQ wrote, kept as it was written (`show::compat`): it
    /// wipes here the shape's first way.
    #[serde(untagged)]
    Other(Kept),
}

impl WipeDirection {
    pub fn label(self) -> &'static str {
        match self {
            WipeDirection::Right => "Left to right",
            WipeDirection::Left => "Right to left",
            WipeDirection::Down => "Top to bottom",
            WipeDirection::Up => "Bottom to top",
            WipeDirection::DownRight => "Top left to bottom right",
            WipeDirection::DownLeft => "Top right to bottom left",
            WipeDirection::UpRight => "Bottom left to top right",
            WipeDirection::UpLeft => "Bottom right to top left",
            WipeDirection::Open => "Opening from the middle",
            WipeDirection::Close => "Closing to the middle",
            WipeDirection::Clockwise => "Clockwise",
            WipeDirection::Anticlockwise => "Anticlockwise",
            WipeDirection::Other(_) => "A newer NewQ's",
        }
    }
    /// A straight wipe's way as steps across and down (-1, 0 or 1 each).
    pub fn steps(self) -> (i8, i8) {
        match self {
            WipeDirection::Left => (-1, 0),
            WipeDirection::Down => (0, 1),
            WipeDirection::Up => (0, -1),
            WipeDirection::DownRight => (1, 1),
            WipeDirection::DownLeft => (-1, 1),
            WipeDirection::UpRight => (1, -1),
            WipeDirection::UpLeft => (-1, -1),
            _ => (1, 0),
        }
    }
    /// The second way of an iris or a clock (closing, anticlockwise).
    pub fn reversed(self) -> bool {
        matches!(self, WipeDirection::Close | WipeDirection::Anticlockwise)
    }
}

/// The most a wipe's soft edge can be, as a share of its travel.
pub const MAX_SOFT: f32 = 0.5;

/// How a cue's wipe looks (`MediaCue::wipe`), whichever wipe it is: unwritten
/// at its default (a hard edge, the shape's first way).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WipeLook {
    #[serde(default, skip_serializing_if = "is_default_direction")]
    pub direction: WipeDirection,
    /// The soft edge, as a share of the wipe's travel (0 hard, up to
    /// `MAX_SOFT`).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub soft: f32,
    /// Fields a newer NewQ wrote that this one doesn't know, kept as they
    /// were written (`show::compat`).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

fn is_default_direction(d: &WipeDirection) -> bool {
    *d == WipeDirection::default()
}

fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}

impl WipeLook {
    pub fn is_default(&self) -> bool {
        *self == WipeLook::default()
    }
    /// Its direction for `shape`: one that isn't that shape's (a straight
    /// wipe's way kept on an iris, a newer NewQ's) is the shape's first.
    pub fn direction_for(&self, shape: WipeShape) -> WipeDirection {
        let ways = shape.directions();
        if ways.contains(&self.direction) {
            self.direction
        } else {
            ways[0]
        }
    }
    /// Its soft edge as drawn: 0 to `MAX_SOFT` (one that isn't a number, 0).
    pub fn soft(&self) -> f32 {
        if self.soft.is_finite() {
            self.soft.clamp(0.0, MAX_SOFT)
        } else {
            0.0
        }
    }
}

/// A wipe as drawn at one moment: its shape, way, soft edge and how far it
/// has gone (0: nothing of the picture shows; 1: all of it).
/// `inverse`: the same wipe on what it covers, which it takes off as it
/// goes (all of that shows at 0, none at 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WipeAt {
    pub shape: WipeShape,
    pub direction: WipeDirection,
    pub soft: f32,
    pub progress: f32,
    pub inverse: bool,
}

impl WipeAt {
    pub fn new(shape: WipeShape, look: &WipeLook, progress: f32) -> WipeAt {
        WipeAt {
            shape,
            direction: look.direction_for(shape),
            soft: look.soft(),
            progress: if progress.is_finite() {
                progress.clamp(0.0, 1.0)
            } else {
                1.0
            },
            inverse: false,
        }
    }
    /// The same wipe on what it covers.
    pub fn inverse(self) -> WipeAt {
        WipeAt {
            inverse: true,
            ..self
        }
    }
}

impl Transition {
    /// The shape of a wipe, or None for a transition that isn't one.
    pub fn wipe_shape(self) -> Option<WipeShape> {
        match self {
            Transition::Wipe => Some(WipeShape::Line),
            Transition::Iris => Some(WipeShape::Iris),
            Transition::ClockWipe => Some(WipeShape::Clock),
            _ => None,
        }
    }
    /// It takes what is showing away by the end of its time (a crossfade or
    /// a wipe), rather than at once or not at all.
    pub fn hands_over(self) -> bool {
        self == Transition::Crossfade || self.wipe_shape().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_wipe_is_written_and_read_back() {
        let mut m = MediaCue::new_visual("a.png".into(), None);
        m.transition = Transition::Iris;
        m.wipe = WipeLook {
            direction: WipeDirection::Close,
            soft: 0.1,
            ..Default::default()
        };
        let v = serde_json::to_value(&m).unwrap();
        assert_eq!(v["transition"], json!("Iris"));
        assert_eq!(v["wipe"]["direction"], json!("Close"));
        assert!((v["wipe"]["soft"].as_f64().unwrap() - 0.1).abs() < 1e-6);
        let back: MediaCue = serde_json::from_value(v).unwrap();
        assert_eq!(back, m);
        for t in [Transition::Wipe, Transition::Iris, Transition::ClockWipe] {
            let j = serde_json::to_string(&t).unwrap();
            assert_eq!(serde_json::from_str::<Transition>(&j).unwrap(), t);
            assert!(t.hands_over() && t.uses_time() && t.dip_color().is_none());
        }
    }

    #[test]
    fn a_cue_without_a_wipe_is_written_as_before() {
        // An old file (no `wipe`) loads with the default look, and the
        // default look isn't written.
        let m = MediaCue::new_visual("a.png".into(), None);
        let v = serde_json::to_value(&m).unwrap();
        assert!(v.get("wipe").is_none(), "{v}");
        let back: MediaCue = serde_json::from_value(v).unwrap();
        assert!(back.wipe.is_default());
        // A wipe with the default look writes only its transition.
        let mut w = m.clone();
        w.transition = Transition::Wipe;
        let v = serde_json::to_value(&w).unwrap();
        assert!(v.get("wipe").is_none(), "{v}");
    }

    #[test]
    fn a_newer_newqs_wipe_is_read_and_kept() {
        let mut m = MediaCue::new_visual("a.png".into(), None);
        m.transition = Transition::Wipe;
        let mut v = serde_json::to_value(&m).unwrap();
        // A way this NewQ doesn't know, and a field it doesn't know.
        v["wipe"] = json!({"direction": "Spiral", "soft": 0.2, "twist": 3});
        let read: MediaCue = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(read.transition, Transition::Wipe);
        assert!(matches!(read.wipe.direction, WipeDirection::Other(k) if k.name() == "Spiral"));
        assert_eq!(read.wipe.soft, 0.2);
        // It wipes the shape's first way, and the way is written back.
        assert_eq!(
            read.wipe.direction_for(WipeShape::Line),
            WipeDirection::Right
        );
        let again = serde_json::to_value(&read).unwrap();
        assert_eq!(again["wipe"]["direction"], json!("Spiral"));
        // A look that can't be read at all is the default, not a failure.
        v["wipe"] = json!(["not", "a", "look"]);
        let read: MediaCue = serde_json::from_value(v.clone()).unwrap();
        assert!(read.wipe.is_default());
        // A wipe of a kind a newer NewQ has is its `Other`: kept, and it
        // fades in here.
        v["transition"] = json!("Venetian");
        let read: MediaCue = serde_json::from_value(v).unwrap();
        assert!(matches!(read.transition, Transition::Other(k) if k.name() == "Venetian"));
        assert!(read.transition.wipe_shape().is_none());
        assert_eq!(
            serde_json::to_value(&read).unwrap()["transition"],
            json!("Venetian")
        );
    }

    #[test]
    fn a_newer_newqs_fields_in_a_wipe_are_kept_as_written() {
        let mut m = MediaCue::new_visual("a.png".into(), None);
        m.transition = Transition::Wipe;
        let mut v = serde_json::to_value(&m).unwrap();
        v["wipe"] = json!({"direction": "Left", "twist": 3, "glow": {"on": true}});
        let read: MediaCue = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(read.wipe.direction, WipeDirection::Left);
        assert_eq!(serde_json::to_value(&read).unwrap()["wipe"], v["wipe"]);
        assert!(!read.wipe.is_default());
    }

    #[test]
    fn a_direction_is_the_shapes_own() {
        let look = WipeLook {
            direction: WipeDirection::UpLeft,
            soft: f32::NAN,
            ..Default::default()
        };
        assert_eq!(look.direction_for(WipeShape::Line), WipeDirection::UpLeft);
        assert_eq!(look.direction_for(WipeShape::Iris), WipeDirection::Open);
        assert_eq!(
            look.direction_for(WipeShape::Clock),
            WipeDirection::Clockwise
        );
        assert_eq!(look.soft(), 0.0);
        let wide = WipeLook {
            soft: 9.0,
            ..look.clone()
        };
        assert_eq!(wide.soft(), MAX_SOFT);
        let at = WipeAt::new(WipeShape::Iris, &wide, f32::NAN);
        assert_eq!((at.progress, at.direction), (1.0, WipeDirection::Open));
    }
}
