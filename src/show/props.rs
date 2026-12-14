//! A cue's properties by part, as the inspector's tabs group them, and the
//! two things done with those parts: **cue templates** (`Show::templates`:
//! each kind's template cue, whose settings new cues of that kind start with)
//! and **Paste properties** (some parts of one cue made in others).
//!
//! `parts_of` is the one table of which parts a kind has: the inspector draws
//! a tab for each, Paste properties offers each, and a part is pasted only
//! onto a cue that has it too (a video's geometry onto a picture, never onto
//! a sound).

use super::*;

/// A part of a cue's settings: a tab of the inspector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Part {
    /// Number, name, armed, colour, notes and what the cue plays or aims at.
    Basics,
    /// A text's look: font, size, colour, outline, spacing, box, alignment.
    Style,
    /// Pre-wait, continue, hotkey, MIDI note, timecode, clock, cart.
    Triggers,
    /// Transition, fades, in and out points or how long, loops, speed.
    Time,
    /// Volume, where the sound goes, its channels and matrix.
    Levels,
    /// Display, layer, fit, opacity, position, scale, crop, motion.
    Geometry,
    /// The picture's and the sound's effects, colour and key.
    Effects,
}

impl Part {
    #[cfg(test)]
    pub const ALL: [Part; 7] = [
        Part::Basics,
        Part::Style,
        Part::Triggers,
        Part::Time,
        Part::Levels,
        Part::Geometry,
        Part::Effects,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Part::Basics => "Basics",
            Part::Style => "Style",
            Part::Triggers => "Triggers",
            Part::Time => "Time & loops",
            Part::Levels => "Levels",
            Part::Geometry => "Geometry",
            Part::Effects => "Effects",
        }
    }
}

/// The parts (the inspector's tabs) a kind of cue has, in order.
pub fn parts_of(ty: CueType) -> &'static [Part] {
    use Part::*;
    match ty {
        CueType::Video | CueType::Camera => &[Basics, Triggers, Time, Levels, Geometry, Effects],
        CueType::Text | CueType::Clock | CueType::Timer => {
            &[Basics, Style, Triggers, Time, Geometry, Effects]
        }
        CueType::Image | CueType::Shape | CueType::Shader => {
            &[Basics, Triggers, Time, Geometry, Effects]
        }
        CueType::Audio | CueType::LiveAudio => &[Basics, Triggers, Time, Levels, Effects],
        CueType::Fade => &[Basics, Triggers, Levels, Geometry, Effects],
        CueType::Stop
        | CueType::Wait
        | CueType::Group
        | CueType::Send
        | CueType::Control
        | CueType::Timecode
        | CueType::Screen
        | CueType::Unknown => &[Basics, Triggers],
    }
}

/// What Paste properties can paste: the tabs but Basics, and of Basics the
/// colour and the notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PropGroup {
    Style,
    Triggers,
    Time,
    Levels,
    Geometry,
    Effects,
    Colour,
    Notes,
}

impl PropGroup {
    pub const ALL: [PropGroup; 8] = [
        PropGroup::Style,
        PropGroup::Triggers,
        PropGroup::Time,
        PropGroup::Levels,
        PropGroup::Geometry,
        PropGroup::Effects,
        PropGroup::Colour,
        PropGroup::Notes,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PropGroup::Colour => "Colour",
            PropGroup::Notes => "Notes",
            other => other.part().map_or("", Part::label),
        }
    }

    /// What it pastes, said beside its tick.
    pub fn words(self) -> &'static str {
        match self {
            PropGroup::Style => {
                "a text's font (its font file too), size, colour, bold and italic, shadow, \
                 outline, spacing, box, alignment and wrap (never its words or how some of \
                 them are styled)"
            }
            PropGroup::Triggers => {
                "pre-wait, continue, on the cart (never a hotkey, MIDI note or time)"
            }
            PropGroup::Time => "transition, fades, loops, speed; in and out onto the same kind",
            PropGroup::Levels => "volume, audio output, bus, channels, matrix",
            PropGroup::Geometry => "display, layer, fit, opacity, position, scale, crop, motion",
            PropGroup::Effects => {
                "effects, colour and key, blend mode and masks (a mask picture's file too; \
                 a track matte only within one show)"
            }
            PropGroup::Colour => "the cue's colour label",
            PropGroup::Notes => "the cue's notes",
        }
    }

    /// The tab it is on (Colour and Notes are on Basics, which isn't pasted whole).
    pub fn part(self) -> Option<Part> {
        match self {
            PropGroup::Style => Some(Part::Style),
            PropGroup::Triggers => Some(Part::Triggers),
            PropGroup::Time => Some(Part::Time),
            PropGroup::Levels => Some(Part::Levels),
            PropGroup::Geometry => Some(Part::Geometry),
            PropGroup::Effects => Some(Part::Effects),
            PropGroup::Colour | PropGroup::Notes => None,
        }
    }

    /// Whether it makes sense to paste it from a cue of kind `from` onto one
    /// of kind `to`: both have the tab, and both play something (or both are
    /// fades). A cue this NewQ can't read takes only what every cue has.
    pub fn applies(self, from: &CueKind, to: &CueKind) -> bool {
        let Some(part) = self.part() else {
            return true;
        };
        if part == Part::Triggers {
            return true;
        }
        let has = |k: &CueKind| parts_of(k.cue_type()).contains(&part);
        if !has(from) || !has(to) {
            return false;
        }
        match (from, to) {
            (CueKind::Fade(_), CueKind::Fade(_)) => true,
            (CueKind::Text(_), CueKind::Text(_)) => true,
            _ if part == Part::Style => false,
            _ => from.media().is_some() && to.media().is_some(),
        }
    }
}

/// Whether a cue of this kind has a picture (the inspector's Geometry tab).
fn visual(ty: CueType) -> bool {
    parts_of(ty).contains(&Part::Geometry)
}

/// Video, sound and shader cues have a speed.
fn has_speed(ty: CueType) -> bool {
    matches!(ty, CueType::Video | CueType::Audio | CueType::Shader)
}

/// The ids a cue's settings name that a show may not have (a cue copied
/// from another show, a template whose display was removed since).
struct Known {
    outputs: Vec<OutputId>,
    audio_outputs: Vec<AudioOutputId>,
    buses: Vec<BusId>,
}

impl Known {
    fn of(show: &Show) -> Known {
        Known {
            outputs: show.outputs.iter().map(|o| o.id).collect(),
            audio_outputs: show.audio_outputs.iter().map(|o| o.id).collect(),
            buses: show.audio_buses.iter().map(|b| b.id).collect(),
        }
    }

    /// `to`'s routing as `from` has it, where the show has what it names;
    /// else as `to` had it.
    fn display(&self, from: Option<OutputId>, was: Option<OutputId>) -> Option<OutputId> {
        match from {
            Some(o) if !self.outputs.contains(&o) => was,
            other => other,
        }
    }

    fn audio_output(
        &self,
        from: Option<AudioOutputId>,
        was: Option<AudioOutputId>,
    ) -> Option<AudioOutputId> {
        match from {
            Some(o) if !self.audio_outputs.contains(&o) => was,
            other => other,
        }
    }

    fn bus(&self, from: Option<BusId>, was: Option<BusId>) -> Option<BusId> {
        match from {
            Some(b) if !self.buses.contains(&b) => was,
            other => other,
        }
    }
}

/// Whether a cue's pre-wait is its place on a timeline, or in a slide show
/// (set by the slide show): not a pre-wait to paste or to template.
pub fn timed(show: &Show, cue: &Cue) -> bool {
    let in_slides = cue
        .parent
        .and_then(|p| show.cue(p))
        .is_some_and(|g| matches!(&g.kind, CueKind::Group(g) if g.slides.is_some()));
    in_slides || crate::timeline::model::key_of(show, cue.id).is_some()
}

/// What a paste knows of the cue pasted onto.
struct Onto {
    /// On a timeline or a slide: its pre-wait is its place.
    timed: bool,
    /// A group's child: its continue is the group's.
    child: bool,
}

/// Effects a cue of kind `ty` can have: (picture, sound).
fn effect_classes(ty: CueType) -> (bool, bool) {
    (
        visual(ty),
        matches!(ty, CueType::Video | CueType::Audio | CueType::LiveAudio),
    )
}

/// Make `group` of `from` in `to`, where it applies; whether it did.
fn paste_group(
    from: &Cue,
    to: &mut Cue,
    group: PropGroup,
    known: &Known,
    src: Source,
    onto: &Onto,
) -> bool {
    if !group.applies(&from.kind, &to.kind) {
        return false;
    }
    let (from_ty, to_ty) = (from.kind.cue_type(), to.kind.cue_type());
    match group {
        PropGroup::Colour => to.color = from.color,
        PropGroup::Notes => to.notes = from.notes.clone(),
        PropGroup::Style => {
            let (CueKind::Text(a), CueKind::Text(b)) = (&from.kind, &mut to.kind) else {
                return false;
            };
            paste_text_style(a, b);
        }
        // (A hotkey, a MIDI note, a timecode or a time of day fires one cue:
        // pasted to several, they would fire them all.)
        // A clip's or a slide's pre-wait is its place, and a child's continue
        // is its group's: neither is pasted from or onto one.
        PropGroup::Triggers => {
            if !src.timed && !onto.timed {
                to.pre_wait = from.pre_wait;
            }
            if !onto.child && !src.child {
                to.continue_mode = from.continue_mode;
            }
            to.cart = from.cart;
        }
        PropGroup::Time => {
            let (Some(a), Some(b)) = (from.kind.media(), to.kind.media_mut()) else {
                return false;
            };
            if visual(from_ty) && visual(to_ty) {
                b.transition = a.transition;
                b.wipe = a.wipe.clone();
            }
            b.fade_in = a.fade_in;
            b.fade_out = a.fade_out;
            b.curve = a.curve;
            b.loop_media = a.loop_media;
            b.loop_count = a.loop_count;
            b.play_on = a.play_on;
            b.run_out = a.run_out;
            b.run_out_fade = a.run_out_fade;
            b.runs_unseen = a.runs_unseen;
            if to_ty == CueType::Video {
                b.hold_last_frame = a.hold_last_frame;
            }
            if has_speed(from_ty) && has_speed(to_ty) {
                b.rate = a.rate.clone();
            }
            // A picture's hold time is a video's out point: only onto the same kind.
            // So are slice markers: places in the same kind of file.
            if from_ty == to_ty {
                b.start = a.start;
                b.end = a.end;
                b.slice_markers = a.slice_markers.clone();
            }
        }
        PropGroup::Levels => match (&from.kind, &mut to.kind) {
            (CueKind::Fade(a), CueKind::Fade(b)) => {
                b.volume_db = a.volume_db;
                // (A matrix names another show's channels.)
                if src.same_show {
                    b.matrix = a.matrix.clone();
                }
                b.place = a.place;
            }
            (a, b) => {
                if let (CueKind::Camera(a), CueKind::Camera(b)) = (a, &mut *b) {
                    b.sound = a.sound;
                    b.sound_channel = a.sound_channel;
                }
                let same_kind = std::mem::discriminant(a) == std::mem::discriminant(&*b);
                let (Some(a), Some(b)) = (a.media(), b.media_mut()) else {
                    return false;
                };
                b.volume_db = a.volume_db;
                b.place = a.place;
                // The envelope is over the file's time, as the in and out points:
                // only onto the same kind.
                if same_kind {
                    b.envelope = a.envelope.clone();
                }
                // From another show its outputs, buses and channels are that
                // show's, even where an id is the same: the cue keeps its own.
                // A matrix and channels name the output's or bus's channels:
                // where either falls back to the cue's own, they stay its own.
                let output = known.audio_output(a.audio_output, b.audio_output);
                let bus = known.bus(a.audio_bus, b.audio_bus);
                if src.same_show && output == a.audio_output && bus == a.audio_bus {
                    b.audio_output = output;
                    b.audio_bus = bus;
                    b.audio_channel = a.audio_channel;
                    b.matrix = a.matrix.clone();
                }
            }
        },
        PropGroup::Geometry => match (&from.kind, &mut to.kind) {
            (CueKind::Fade(a), CueKind::Fade(b)) => {
                b.opacity = a.opacity;
                b.geometry = a.geometry;
            }
            (a, b) => {
                let (Some(a), Some(b)) = (a.media(), b.media_mut()) else {
                    return false;
                };
                if src.same_show {
                    b.output = known.display(a.output, b.output);
                    b.also_on = a
                        .also_on
                        .iter()
                        .copied()
                        .filter(|o| known.outputs.contains(o) && Some(*o) != b.output)
                        .collect();
                }
                b.layer = a.layer;
                b.fit = a.fit;
                b.opacity = a.opacity;
                b.transform = a.transform;
                b.motion = a.motion.clone();
            }
        },
        PropGroup::Effects => match (&from.kind, &mut to.kind) {
            // (Its numbers are its target shader's: that show's, from another.)
            (CueKind::Fade(a), CueKind::Fade(b)) => {
                if src.same_show {
                    b.shader = a.shader.clone();
                }
            }
            (a, b) => {
                let (Some(a), Some(b)) = (a.media(), b.media_mut()) else {
                    return false;
                };
                // Only the effects the cue can have: the picture's on a
                // picture, the sound's on what has sound. Those of a class the
                // source can't have stay (a picture's paste leaves a video's
                // sound effects), after the pasted ones.
                let (picture, sound) = effect_classes(to_ty);
                let (src_picture, src_sound) = effect_classes(from_ty);
                let can = |e: &Effect, p: bool, s: bool| if e.kind.is_sound() { s } else { p };
                let kept: Vec<Effect> = b
                    .effects
                    .iter()
                    .filter(|e| !can(e, src_picture, src_sound))
                    .cloned()
                    .collect();
                b.effects = a
                    .effects
                    .iter()
                    .filter(|e| can(e, picture, sound))
                    .cloned()
                    .chain(kept)
                    .collect();
                if visual(from_ty) && picture {
                    b.color = a.color;
                    // The blend mode and masks are the picture's look, the
                    // mask file with them (as a text's font file is its
                    // style). A track matte names a cue of this show: from
                    // another, the cue keeps its own.
                    b.blend = a.blend;
                    let own_picture = b.mask.picture.clone();
                    b.mask = a.mask.clone();
                    if !src.same_show && a.mask.matte_cue().is_some() {
                        b.mask.picture = own_picture;
                    }
                }
            }
        },
    }
    true
}

/// A text's look made in another (Paste properties' Style): everything but
/// its words, how some of them are styled (`spans`, which go with the words)
/// and what makes them (`source`). Its font file is its style too.
fn paste_text_style(a: &TextCue, b: &mut TextCue) {
    let TextCue {
        text: _,
        size,
        color,
        align,
        valign,
        width,
        shadow,
        bold,
        italic,
        font,
        spans: _,
        outline,
        letter_spacing,
        line_spacing,
        background,
        source: _,
        media,
    } = a;
    b.size = *size;
    b.color = *color;
    b.align = *align;
    b.valign = *valign;
    b.width = *width;
    b.shadow = *shadow;
    b.bold = *bold;
    b.italic = *italic;
    b.font = font.clone();
    b.outline = *outline;
    b.letter_spacing = *letter_spacing;
    b.line_spacing = *line_spacing;
    b.background = *background;
    b.media.file = media.file.clone();
}

/// Of `groups`, those that apply from `from` to at least one of `to`.
pub fn groups_for(from: &CueKind, to: &[&CueKind]) -> Vec<PropGroup> {
    PropGroup::ALL
        .into_iter()
        .filter(|g| to.iter().any(|t| g.applies(from, t)))
        .collect()
}

/// Where copied properties came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    /// This show (the ids its routing names are this show's).
    pub same_show: bool,
    /// A clip on a timeline or a slide: its pre-wait is its place there.
    pub timed: bool,
    /// A group's child: its continue is its group's.
    pub child: bool,
}

impl Show {
    /// Paste `groups` of `from` (a cue of this show) onto `to`.
    #[cfg(test)]
    pub fn paste_properties(&mut self, from: &Cue, to: &[CueId], groups: &[PropGroup]) -> usize {
        let src = Source {
            same_show: true,
            timed: timed(self, from),
            child: from.parent.is_some(),
        };
        self.paste_properties_from(from, to, groups, src)
    }

    /// Paste `groups` of `from` (a copy of a cue, perhaps from another show:
    /// `src`) onto each of `to`, where they make sense. How many cues changed.
    pub fn paste_properties_from(
        &mut self,
        from: &Cue,
        to: &[CueId],
        groups: &[PropGroup],
        src: Source,
    ) -> usize {
        let known = Known::of(self);
        let onto: HashMap<CueId, Onto> = to
            .iter()
            .filter_map(|id| self.cue(*id))
            .map(|c| {
                (
                    c.id,
                    Onto {
                        timed: timed(self, c),
                        child: c.parent.is_some(),
                    },
                )
            })
            .collect();
        // Each cue's track matte as it is: a paste that would close a ring
        // of mattes (a cue its own, two or more round) leaves it as it was.
        let mattes: HashMap<CueId, CueId> = self
            .cues
            .iter()
            .filter_map(|c| Some((c.id, c.kind.media()?.mask.matte_cue()?)))
            .collect();
        let rings = |cue: CueId, target: CueId| {
            super::masks::would_cycle_by(|c| mattes.get(&c).copied(), cue, target)
        };
        let mut changed = 0;
        for cue in self.cues.iter_mut() {
            let Some(o) = onto.get(&cue.id) else {
                continue;
            };
            let before = cue.kind.media().map(|m| m.mask.picture.clone());
            let mut any = false;
            for g in groups {
                any |= paste_group(from, cue, *g, &known, src, o);
            }
            let id = cue.id;
            if let Some(m) = cue.kind.media_mut()
                && let Some(t) = m.mask.matte_cue()
                && rings(id, t)
            {
                m.mask.picture = before.flatten();
            }
            if any {
                changed += 1;
            }
        }
        changed
    }

    /// The template new cues of kind `ty` start with, if the show has one.
    /// (A template of a kind this NewQ can't read is kept, never used.)
    pub fn template(&self, ty: CueType) -> Option<&Cue> {
        let ty = template_kind(ty);
        self.templates
            .iter()
            .find(|t| t.kind.plays_here() && t.kind.cue_type() == ty)
    }

    pub fn template_mut(&mut self, ty: CueType) -> Option<&mut Cue> {
        let ty = template_kind(ty);
        self.templates
            .iter_mut()
            .find(|t| t.kind.plays_here() && t.kind.cue_type() == ty)
    }

    /// Make `cue` the template for its kind (Make this cue the template):
    /// what is its own (number, name, file, target, the triggers that fire
    /// it alone) is left out.
    pub fn set_template(&mut self, cue: &Cue) {
        let ty = cue.kind.cue_type();
        // (Nor a group in a later NewQ's mode: it can't play here.)
        if !cue.kind.plays_here() {
            return;
        }
        let place = timed(self, cue);
        let mut t = cue.clone();
        // A clip's or a slide's pre-wait is its place, not a template's, and
        // a child's continue is its group's.
        if place {
            t.pre_wait = 0.0;
        }
        if cue.parent.is_some() {
            t.continue_mode = ContinueMode::default();
        }
        strip_own(&mut t);
        t.id = CueId(self.alloc_id());
        t.number = String::new();
        t.name = format!("{} template", ty.label());
        t.parent = None;
        t.list = 0;
        t.hotkey = None;
        t.midi_note = None;
        t.timecode = None;
        t.clock = None;
        // A flag is a note on one cue, never a kind's setting.
        t.flagged = false;
        match self.template_mut(ty) {
            Some(old) => *old = t,
            None => self.templates.push(t),
        }
    }

    /// A template for kind `ty` as NewQ makes such a cue, to edit.
    pub fn new_template(&mut self, ty: CueType) {
        let ty = template_kind(ty);
        let cue = self.plain_cue(ty, None, self.cues.len());
        self.set_template(&cue);
    }

    /// Back to NewQ's own settings for kind `ty`.
    pub fn reset_template(&mut self, ty: CueType) {
        let ty = template_kind(ty);
        self.templates
            .retain(|t| !(t.kind.is_known() && t.kind.cue_type() == ty));
    }

    /// Give a cue just made its kind's template's settings, keeping what is
    /// its own: its id, number, name, place in the list, later NewQs' fields,
    /// its file (with a video's or sound's in and out), target, a control
    /// cue's timeline and points, a camera's or sound input's device and mode,
    /// what a text shows (its source always; its words unless both are plain),
    /// a shader's numbers, a group's timeline and slides, and the triggers that
    /// fire it alone. A display, audio output or bus the show no longer has is
    /// left as the cue had it.
    pub(super) fn apply_template(&self, cue: &mut Cue) {
        let Some(t) = self.template(cue.kind.cue_type()) else {
            return;
        };
        let known = Known::of(self);
        let mut new = t.clone();
        // (A template written by hand with them: guarded here too.)
        strip_own(&mut new);
        new.extra = std::mem::take(&mut cue.extra);
        // (What it plays for a variant choice is its own, as its file is.)
        new.variants = cue.variants.take();
        new.id = cue.id;
        new.number = std::mem::take(&mut cue.number);
        new.name = std::mem::take(&mut cue.name);
        new.parent = cue.parent;
        new.list = cue.list;
        new.hotkey = cue.hotkey.take();
        new.midi_note = cue.midi_note;
        new.timecode = cue.timecode;
        new.clock = cue.clock;
        new.flagged = cue.flagged;
        // A control cue still called what its action is follows the template's.
        if let (CueKind::Control(a), CueKind::Control(b)) = (&cue.kind, &new.kind)
            && new.name == a.action.label()
        {
            new.name = b.action.label().to_string();
        }
        let text = matches!(new.kind, CueKind::Text(_));
        if let (Some(old), Some(m)) = (cue.kind.media(), new.kind.media_mut()) {
            // (A text's file is its font: the template's style.)
            if !text {
                m.file = old.file.clone();
            }
            m.sequence = old.sequence;
            m.slide_fade = old.slide_fade;
            m.slide_duration = old.slide_duration;
            m.output = known.display(m.output, old.output);
            m.also_on.retain(|o| known.outputs.contains(o));
            m.audio_output = known.audio_output(m.audio_output, old.audio_output);
            m.audio_bus = known.bus(m.audio_bus, old.audio_bus);
            // A video's or a sound's in and out are its file's.
            if matches!(new.kind.cue_type(), CueType::Video | CueType::Audio) {
                let m = new.kind.media_mut().expect("a media kind");
                m.start = old.start;
                m.end = old.end;
            }
        }
        match (&cue.kind, &mut new.kind) {
            // What a text shows is the cue's own (a clock stays a clock, a
            // plain text one); a plain text takes a plain template's words.
            // (Its spans go with its words.)
            (CueKind::Text(old), CueKind::Text(t)) => {
                if !old.source.is_static() || !t.source.is_static() {
                    t.text = old.text.clone();
                    t.spans = old.spans.clone();
                }
                t.source = old.source;
            }
            // A camera's and a sound input's device (and its mode) are the cue's own.
            (CueKind::Camera(old), CueKind::Camera(t)) => {
                t.device = old.device.clone();
                t.width = old.width;
                t.height = old.height;
                t.fps = old.fps;
                t.format = old.format;
                t.mode_code = old.mode_code.clone();
                t.sound_input = old.sound_input.clone();
            }
            (CueKind::LiveAudio(old), CueKind::LiveAudio(t)) => t.device = old.device.clone(),
            // A shader's file and numbers are the cue's own.
            (CueKind::Shader(old), CueKind::Shader(t)) => t.params = old.params.clone(),
            (CueKind::Fade(old), CueKind::Fade(t)) => {
                t.bus = known.bus(t.bus, None);
                if t.bus.is_none() {
                    t.target = old.target;
                }
            }
            (CueKind::Stop(old), CueKind::Stop(t)) => t.target = old.target,
            (CueKind::Control(old), CueKind::Control(t)) => {
                t.target = old.target;
                t.timeline = old.timeline;
                t.clips = old.clips.clone();
                t.at = old.at;
                t.loop_from = old.loop_from;
            }
            (CueKind::Screen(old), CueKind::Screen(t)) => {
                t.screen = old.screen;
                t.to = old.to;
            }
            (CueKind::Timecode(old), CueKind::Timecode(t)) => {
                t.ltc_output = known.audio_output(t.ltc_output, old.ltc_output);
            }
            (CueKind::Group(old), CueKind::Group(t)) => {
                t.timeline = old.timeline.clone();
                t.slides = old.slides;
            }
            _ => {}
        }
        *cue = new;
    }
}

/// Take out of a template what is a cue's own (`set_template`, and again in
/// `apply_template` for one written by hand).
fn strip_own(t: &mut Cue) {
    t.extra = serde_json::Map::new();
    // The files and words a cue gives for variant choices are its own.
    t.variants = None;
    let video_or_sound = matches!(t.kind.cue_type(), CueType::Video | CueType::Audio);
    // A text's file is its font: its style, kept.
    let text = matches!(t.kind, CueKind::Text(_));
    if let Some(m) = t.kind.media_mut() {
        if !text {
            m.file = PathBuf::new();
        }
        m.sequence = None;
        m.slide_fade = None;
        m.slide_duration = None;
        // (A picture's hold time can be a template's; a trim is a file's.)
        // So are its slice markers and level envelope (places in the file).
        if video_or_sound {
            m.start = 0.0;
            m.end = None;
            m.slice_markers.clear();
            m.envelope.clear();
        }
    }
    if let Some(target) = t.kind.target_mut() {
        *target = None;
    }
    // A track matte names a cue: the cue's own (a mask file is the look's,
    // kept with the template, as a text's font file is).
    if let Some(m) = t.kind.media_mut()
        && m.mask.matte_cue().is_some()
    {
        m.mask.picture = None;
    }
    match &mut t.kind {
        // (A slide show made the template would make every new group one.)
        CueKind::Group(g) => {
            g.timeline = None;
            g.slides = None;
        }
        CueKind::Shader(s) => s.params.clear(),
        // A fade's crosspoints and numbers name its target's.
        CueKind::Fade(f) => {
            f.matrix.clear();
            f.shader.clear();
        }
        // The screen and where to are the cue's own.
        CueKind::Screen(s) => {
            s.screen = None;
            s.to = Default::default();
        }
        // So are a camera's and a sound input's device (and the mode).
        CueKind::Camera(c) => {
            let plain = CameraCue::new(None);
            c.device = plain.device;
            c.width = plain.width;
            c.height = plain.height;
            c.fps = plain.fps;
            c.format = plain.format;
            c.mode_code = plain.mode_code;
            c.sound_input = None;
        }
        CueKind::LiveAudio(l) => l.device = None,
        CueKind::Control(c) => {
            c.timeline = None;
            c.clips.clear();
            c.at = None;
            c.loop_from = None;
        }
        // What a text shows: a clock made the template is a plain text's look.
        CueKind::Text(x) if !x.source.is_static() => {
            x.source = TextSource::Static;
            x.text = TextCue::new(None).text;
            x.spans.clear();
        }
        _ => {}
    }
}

/// `Show::templates` as the file has it: a list (each one leniently), or
/// anything else read as none, so no value there stops a show from loading.
pub fn lenient_templates<'de, D>(d: D) -> Result<Vec<Cue>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    let v = serde_json::Value::deserialize(d)?;
    if !v.is_array() {
        log::warn!("show: its templates ({v}) aren't a list; left out");
        return Ok(Vec::new());
    }
    compat::lenient_vec(v).map_err(serde::de::Error::custom)
}

/// The kind whose template a way of making a cue takes: a clock or a timer
/// is a text cue.
pub fn template_kind(ty: CueType) -> CueType {
    match ty {
        CueType::Clock | CueType::Timer => CueType::Text,
        other => other,
    }
}

/// The kinds that have a template, in the order the templates page lists them.
pub const TEMPLATE_KINDS: [CueType; 16] = [
    CueType::Video,
    CueType::Image,
    CueType::Audio,
    CueType::Text,
    CueType::Shape,
    CueType::Shader,
    CueType::Camera,
    CueType::LiveAudio,
    CueType::Fade,
    CueType::Stop,
    CueType::Wait,
    CueType::Group,
    CueType::Control,
    CueType::Send,
    CueType::Timecode,
    CueType::Screen,
];

/// Every field of a cue's playback settings, by the part it is pasted with
/// (none: it is the cue's own, or Basics'). A new field doesn't compile here
/// until it is given one.
#[cfg(test)]
pub(super) fn media_field_parts(m: &MediaCue) -> usize {
    let MediaCue {
        file: _,        // Basics: the cue's own (a text's font file: Style)
        sequence: _,    // Basics: goes with the file
        deinterlace: _, // Basics: how the file is read
        slide_fade: _,  // a slide's own (set by its slide show)
        slide_duration: _,
        crossfade: _,  // legacy, read once
        transition: _, // Time
        wipe: _,
        fade_in: _,
        fade_out: _,
        curve: _,
        start: _,
        end: _,
        loop_media: _,
        loop_count: _,
        hold_last_frame: _,
        play_on: _,
        slice_markers: _, // Time (only onto the same kind, as start and end)
        rate: _,
        run_out: _,
        run_out_fade: _,
        runs_unseen: _,
        volume_db: _, // Levels
        envelope: _,  // (only onto the same kind)
        audio_output: _,
        audio_bus: _,
        place: _,
        audio_channel: _,
        matrix: _,
        output: _, // Geometry
        also_on: _,
        layer: _,
        fit: _,
        opacity: _,
        transform: _,
        motion: _,
        effects: _, // Effects
        color: _,
        blend: _,
        mask: _, // Effects (a track matte's cue only within one show)
    } = m;
    39
}

#[cfg(test)]
#[path = "props_tests.rs"]
mod tests;
