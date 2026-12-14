use super::*;

fn show_with(kinds: &[CueType]) -> (Show, Vec<CueId>) {
    let mut show = Show::default();
    show.add_display();
    show.add_audio_output();
    show.add_bus();
    let mut ids = Vec::new();
    for ty in kinds {
        let c = show.make_cue(*ty, None, show.cues.len());
        ids.push(c.id);
        show.cues.push(c);
    }
    (show, ids)
}

fn media(show: &Show, id: CueId) -> &MediaCue {
    show.cue(id).unwrap().kind.media().unwrap()
}

#[test]
fn every_playback_setting_has_a_part() {
    let m = MediaCue::new(PathBuf::new(), None);
    assert_eq!(media_field_parts(&m), 39);
}

#[test]
fn the_tabs_of_each_kind() {
    let all_but_style: Vec<Part> = Part::ALL
        .into_iter()
        .filter(|p| *p != Part::Style)
        .collect();
    assert_eq!(parts_of(CueType::Video), all_but_style);
    assert!(!parts_of(CueType::Audio).contains(&Part::Geometry));
    assert!(!parts_of(CueType::Image).contains(&Part::Levels));
    assert_eq!(parts_of(CueType::Unknown), [Part::Basics, Part::Triggers]);
    // Only a text has a Style, after its Basics.
    for ty in [CueType::Text, CueType::Clock, CueType::Timer] {
        assert_eq!(
            parts_of(ty)[..3],
            [Part::Basics, Part::Style, Part::Triggers]
        );
    }
    for ty in TEMPLATE_KINDS {
        let parts: Vec<Part> = parts_of(ty)
            .iter()
            .copied()
            .filter(|p| *p != Part::Style)
            .collect();
        assert_eq!(parts[..2], [Part::Basics, Part::Triggers], "{ty:?}");
        assert!(ty == CueType::Text || !parts_of(ty).contains(&Part::Style));
    }
}

#[test]
fn a_show_without_templates_loads_and_writes_none() {
    let (show, _) = show_with(&[CueType::Video]);
    let json = serde_json::to_string(&show).unwrap();
    assert!(!json.contains("templates"), "the default isn't written");
    let back: Show = serde_json::from_str(&json).unwrap();
    assert!(back.templates.is_empty());
    // An older show, written before there were templates.
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v.as_object_mut().unwrap().remove("templates");
    let old: Show = serde_json::from_value(v).unwrap();
    assert!(old.templates.is_empty());
}

#[test]
fn templates_are_saved_and_read_back_and_a_later_kind_is_kept_unused() {
    let (mut show, ids) = show_with(&[CueType::Video]);
    let mut c = show.cue(ids[0]).unwrap().clone();
    c.kind.media_mut().unwrap().fade_in = 2.5;
    show.set_template(&c);
    let mut v = serde_json::to_value(&show).unwrap();
    let list = v["templates"].as_array_mut().unwrap();
    assert_eq!(list.len(), 1);
    // A later NewQ's kind, and one that isn't a cue at all.
    list.push(serde_json::json!({
        "id": 9999, "number": "", "name": "Hologram template",
        "kind": {"Hologram": {"depth": 3}}
    }));
    list.push(serde_json::json!("not a cue"));
    let back: Show = serde_json::from_value(v).unwrap();
    assert_eq!(back.templates.len(), 2, "the unreadable one is left out");
    assert_eq!(
        back.template(CueType::Video)
            .unwrap()
            .kind
            .media()
            .unwrap()
            .fade_in,
        2.5
    );
    let json = serde_json::to_string(&back).unwrap();
    assert!(json.contains("Hologram"), "a later kind is written back");
    assert!(back.templates.iter().any(|t| !t.kind.is_known()));
    // Never used: no kind of this NewQ matches it.
    let mut back = back;
    let w = back.make_cue(CueType::Wait, None, 0);
    assert!(matches!(w.kind, CueKind::Wait(_)));
}

#[test]
fn a_new_cue_starts_with_its_kinds_template_and_keeps_its_own() {
    let (mut show, ids) = show_with(&[CueType::Video]);
    let second = show.outputs[1].id;
    let mut t = show.cue(ids[0]).unwrap().clone();
    {
        let m = t.kind.media_mut().unwrap();
        m.fade_in = 1.5;
        m.layer = 4;
        m.output = Some(second);
        m.volume_db = -6.0;
        m.file = PathBuf::from("/media/template.mp4");
    }
    t.pre_wait = 2.0;
    t.color = Some(CueColor::Blue);
    t.notes = "check the projector".into();
    t.hotkey = Some("Q".into());
    t.flagged = true;
    show.set_template(&t);
    let template = show.template(CueType::Video).unwrap().clone();
    assert!(template.kind.media().unwrap().file.as_os_str().is_empty());
    assert_eq!(template.hotkey, None, "a template fires nothing");
    assert!(
        !template.flagged,
        "a flag is one cue's note, not its kind's"
    );

    let c = show.make_cue(CueType::Video, Some(PathBuf::from("/media/new.mp4")), 1);
    assert_ne!(c.id, template.id);
    assert_eq!(c.name, "new");
    assert_eq!(c.number, "2");
    let m = c.kind.media().unwrap();
    assert_eq!(m.file, PathBuf::from("/media/new.mp4"));
    assert_eq!((m.fade_in, m.layer, m.volume_db), (1.5, 4, -6.0));
    assert_eq!(m.output, Some(second));
    assert_eq!((c.pre_wait, c.color), (2.0, Some(CueColor::Blue)));
    assert_eq!(c.notes, "check the projector");
    assert_eq!(c.hotkey, None);
    assert!(!c.flagged);
    // Nor does a template written by hand with a flag flag every new cue.
    show.template_mut(CueType::Video).unwrap().flagged = true;
    assert!(!show.make_cue(CueType::Video, None, 1).flagged);
    // Other kinds are as before.
    let a = show.make_cue(CueType::Audio, None, 1);
    assert_eq!(a.kind.media().unwrap().fade_in, 0.0);
    assert_eq!(a.pre_wait, 0.0);

    // The display removed since: the new cue keeps its own.
    show.outputs.retain(|o| o.id != second);
    let c = show.make_cue(CueType::Video, None, 1);
    assert_eq!(c.kind.media().unwrap().output, Some(show.outputs[0].id));
    assert_eq!(c.kind.media().unwrap().layer, 4);

    // Back to NewQ's own.
    show.reset_template(CueType::Video);
    let c = show.make_cue(CueType::Video, None, 1);
    assert_eq!(c.kind.media().unwrap().fade_in, 1.0, "NewQ's own fade");
    assert!(show.templates.is_empty());
}

#[test]
fn a_fade_keeps_its_target_and_a_clock_its_words() {
    let (mut show, ids) = show_with(&[CueType::Audio, CueType::Fade, CueType::Text]);
    let mut fade = show.cue(ids[1]).unwrap().clone();
    if let CueKind::Fade(f) = &mut fade.kind {
        f.duration = 7.0;
    }
    show.set_template(&fade);
    let mut text = show.cue(ids[2]).unwrap().clone();
    if let CueKind::Text(t) = &mut text.kind {
        t.size = 99.0;
        t.text = "Template words".into();
    }
    show.set_template(&text);

    let f = show.make_cue(CueType::Fade, None, 1);
    let CueKind::Fade(f) = &f.kind else { panic!() };
    assert_eq!(f.duration, 7.0);
    assert_eq!(
        f.target,
        Some(ids[0]),
        "the sound before it, as without a template"
    );

    let clock = show.make_cue(CueType::Clock, None, 3);
    let CueKind::Text(t) = &clock.kind else {
        panic!()
    };
    assert_eq!(t.size, 99.0, "the text template's look");
    assert!(
        matches!(t.source, TextSource::Clock { .. }),
        "still a clock"
    );
    assert_eq!(t.text, crate::live_text::PLACEHOLDER);
    let plain = show.make_cue(CueType::Text, None, 3);
    let CueKind::Text(t) = &plain.kind else {
        panic!()
    };
    assert_eq!(
        t.text, "Template words",
        "a plain text takes the template's words"
    );
    assert_eq!(t.size, 99.0);
}

#[test]
fn a_control_cue_named_for_its_action_follows_the_templates() {
    let (mut show, ids) = show_with(&[CueType::Control]);
    let mut c = show.cue(ids[0]).unwrap().clone();
    let other = ControlAction::ALL
        .into_iter()
        .find(|a| *a != ControlAction::default())
        .unwrap();
    if let CueKind::Control(k) = &mut c.kind {
        k.action = other;
    }
    show.set_template(&c);
    let made = show.make_cue(CueType::Control, None, 1);
    assert_eq!(made.name, other.label());
}

#[test]
fn paste_properties_by_group_onto_mixed_kinds() {
    let (mut show, ids) = show_with(&[
        CueType::Video,
        CueType::Image,
        CueType::Audio,
        CueType::Wait,
        CueType::Video,
    ]);
    let (video, image, audio, wait, video2) = (ids[0], ids[1], ids[2], ids[3], ids[4]);
    let second = show.outputs[1].id;
    let bus = show.audio_buses[0].id;
    let mut from = show.cue(video).unwrap().clone();
    from.pre_wait = 3.0;
    from.hotkey = Some("Z".into());
    from.color = Some(CueColor::Red);
    from.notes = "from".into();
    {
        let m = from.kind.media_mut().unwrap();
        m.output = Some(second);
        m.layer = 7;
        m.transform.x = 0.25;
        m.opacity = 0.5;
        m.fade_in = 4.0;
        m.end = Some(12.0);
        m.loop_media = true;
        m.volume_db = -12.0;
        m.audio_bus = Some(bus);
        m.effects.push(Effect::new(EffectKind::VIDEO[0]));
        m.effects.push(Effect::new(EffectKind::AUDIO[0]));
        m.slice_markers = vec![SliceMarker { at: 2.0, plays: 0 }];
        m.envelope = vec![Keyframe {
            t: 1.0,
            v: -6.0,
            curve: Curve::Linear,
        }];
    }
    let all = [image, audio, wait, video2];
    // Geometry: onto the picture and the other video, never the sound or the wait.
    assert_eq!(
        show.paste_properties(&from, &all, &[PropGroup::Geometry]),
        2
    );
    assert_eq!(media(&show, image).layer, 7);
    assert_eq!(media(&show, image).output, Some(second));
    assert_eq!(media(&show, image).transform.x, 0.25);
    assert_eq!(media(&show, video2).opacity, 0.5);
    assert_eq!(media(&show, audio).layer, 0);
    // Levels: onto what has sound.
    assert_eq!(show.paste_properties(&from, &all, &[PropGroup::Levels]), 2);
    assert_eq!(media(&show, audio).volume_db, -12.0);
    assert_eq!(media(&show, audio).audio_bus, Some(bus));
    assert_eq!(media(&show, image).volume_db, 0.0);
    // The envelope is over the file's time: only onto the same kind.
    assert_eq!(media(&show, video2).envelope.len(), 1);
    assert!(media(&show, audio).envelope.is_empty());
    // Time: fades onto all three; the out point only onto the same kind.
    show.paste_properties(&from, &all, &[PropGroup::Time]);
    assert_eq!(media(&show, image).fade_in, 4.0);
    assert_eq!(media(&show, audio).fade_in, 4.0);
    assert_eq!(media(&show, video2).end, Some(12.0));
    assert_eq!(
        media(&show, image).end,
        None,
        "a picture's hold isn't an out point"
    );
    assert_eq!(media(&show, audio).end, None);
    // Slice markers go with the out point.
    assert_eq!(media(&show, video2).slice_markers.len(), 1);
    assert!(media(&show, audio).slice_markers.is_empty());
    // Effects: each takes the ones it can have.
    show.paste_properties(&from, &all, &[PropGroup::Effects]);
    let kinds = |id| -> Vec<bool> {
        media(&show, id)
            .effects
            .iter()
            .map(|e| e.kind.is_sound())
            .collect()
    };
    assert_eq!(kinds(image), [false]);
    assert_eq!(kinds(audio), [true]);
    assert_eq!(kinds(video2), [false, true]);
    // Triggers, colour and notes: onto every cue; never the hotkey.
    show.paste_properties(
        &from,
        &all,
        &[PropGroup::Triggers, PropGroup::Colour, PropGroup::Notes],
    );
    for id in all {
        let c = show.cue(id).unwrap();
        assert_eq!(c.pre_wait, 3.0);
        assert_eq!(c.color, Some(CueColor::Red));
        assert_eq!(c.notes, "from");
        assert_eq!(c.hotkey, None);
    }
    assert!(!PropGroup::Geometry.applies(&from.kind, &show.cue(audio).unwrap().kind));
    let offered = groups_for(&from.kind, &[&show.cue(wait).unwrap().kind]);
    assert_eq!(
        offered,
        [PropGroup::Triggers, PropGroup::Colour, PropGroup::Notes]
    );
}

#[test]
fn pasting_from_another_show_keeps_the_routing_this_one_has() {
    let (mut show, ids) = show_with(&[CueType::Video]);
    let was = media(&show, ids[0]).output;
    let mut from = show.cue(ids[0]).unwrap().clone();
    {
        let m = from.kind.media_mut().unwrap();
        m.output = Some(OutputId(4242));
        m.also_on = vec![OutputId(4243)];
        m.audio_output = Some(AudioOutputId(4244));
        m.audio_bus = Some(BusId(4245));
        m.layer = 2;
    }
    show.paste_properties(&from, &ids, &[PropGroup::Geometry, PropGroup::Levels]);
    let m = media(&show, ids[0]);
    assert_eq!(m.output, was);
    assert!(m.also_on.is_empty());
    assert_eq!(m.audio_output, None);
    assert_eq!(m.audio_bus, None);
    assert_eq!(m.layer, 2);
}

#[test]
fn fades_paste_onto_fades() {
    let (mut show, ids) = show_with(&[CueType::Fade, CueType::Fade, CueType::Video]);
    let mut from = show.cue(ids[0]).unwrap().clone();
    if let CueKind::Fade(f) = &mut from.kind {
        f.duration = 9.0;
        f.volume_db = Some(-3.0);
        f.geometry.x = Some(0.5);
    }
    let n = show.paste_properties(
        &from,
        &ids[1..],
        &[PropGroup::Time, PropGroup::Levels, PropGroup::Geometry],
    );
    assert_eq!(n, 1, "the fade, not the video");
    // (A fade's duration is on its Basics, which isn't pasted.)
    let CueKind::Fade(f) = &show.cue(ids[1]).unwrap().kind else {
        panic!()
    };
    assert_eq!(
        (f.duration, f.volume_db, f.geometry.x),
        (3.0, Some(-3.0), Some(0.5))
    );
}

#[test]
fn a_slide_show_made_the_template_makes_no_group_a_slide_show() {
    let (mut show, ids) = show_with(&[CueType::Group]);
    let mut g = show.cue(ids[0]).unwrap().clone();
    if let CueKind::Group(gc) = &mut g.kind {
        gc.slides = Some(SlideShow::default());
        gc.mode = GroupMode::Playlist;
    }
    show.set_template(&g);
    let made = show.make_cue(CueType::Group, None, 1);
    let CueKind::Group(gc) = &made.kind else {
        panic!()
    };
    assert!(gc.slides.is_none());
    assert_eq!(gc.mode, GroupMode::Playlist, "the rest is the template's");
}

#[test]
fn every_kind_can_have_a_template_and_new_cues_take_it() {
    let mut show = Show::default();
    for ty in TEMPLATE_KINDS {
        show.new_template(ty);
        let t = show.template_mut(ty).expect("made");
        t.pre_wait = 1.25;
        let made = show.make_cue(ty, None, 0);
        assert_eq!(made.kind.cue_type(), ty);
        assert_eq!(made.pre_wait, 1.25, "{ty:?}");
        assert_eq!(
            made.name,
            show.plain_cue(ty, None, 0).name,
            "{ty:?}: its own name"
        );
    }
    assert_eq!(show.templates.len(), TEMPLATE_KINDS.len());
}

#[test]
fn a_clock_template_never_makes_a_plain_text_a_clock() {
    let (mut show, _) = show_with(&[]);
    let clock = show.make_cue(CueType::Clock, None, 0);
    show.set_template(&clock);
    let plain = show.make_cue(CueType::Text, None, 0);
    let CueKind::Text(t) = &plain.kind else {
        panic!()
    };
    assert!(t.source.is_static(), "{:?}", t.source);
    assert_eq!(t.text, TextCue::new(None).text);
    let timer = show.make_cue(CueType::Timer, None, 0);
    let CueKind::Text(t) = &timer.kind else {
        panic!()
    };
    assert!(matches!(t.source, TextSource::Timer { .. }));
}

#[test]
fn what_is_a_cues_own_never_goes_into_a_template_or_out_of_one() {
    let (mut show, _) = show_with(&[]);
    // A control cue on a timeline, a video trimmed, with a later NewQ's field.
    let mut c = show.plain_cue(CueType::Control, None, 0);
    if let CueKind::Control(k) = &mut c.kind {
        k.timeline = Some(crate::timeline::TimelineKey::List(7));
        k.clips = vec![CueId(42)];
        k.at = Some(crate::timeline::TimelinePoint::Time(3.0));
        k.loop_from = Some(crate::timeline::TimelinePoint::Time(1.0));
    }
    c.extra.insert("later".into(), serde_json::json!(1));
    show.set_template(&c);
    let t = show.template(CueType::Control).unwrap();
    let CueKind::Control(k) = &t.kind else {
        panic!()
    };
    assert!(k.timeline.is_none() && k.clips.is_empty() && k.at.is_none() && k.loop_from.is_none());
    assert!(t.extra.is_empty());
    let mut v = show.plain_cue(CueType::Video, None, 0);
    {
        let m = v.kind.media_mut().unwrap();
        m.start = 2.0;
        m.end = Some(5.0);
        m.slice_markers = vec![SliceMarker { at: 3.0, plays: 0 }];
        m.envelope = vec![Keyframe {
            t: 1.0,
            v: -6.0,
            curve: Curve::Linear,
        }];
    }
    show.set_template(&v);
    let m = show.template(CueType::Video).unwrap().kind.media().unwrap();
    assert_eq!((m.start, m.end), (0.0, None), "a trim is the file's");
    assert!(
        m.slice_markers.is_empty() && m.envelope.is_empty(),
        "so are slices and envelope"
    );
    let mut img = show.plain_cue(CueType::Image, None, 0);
    img.kind.media_mut().unwrap().end = Some(8.0);
    show.set_template(&img);
    let m = show.template(CueType::Image).unwrap().kind.media().unwrap();
    assert_eq!(
        m.end,
        Some(8.0),
        "a picture's hold time can be a template's"
    );
    // A template written by hand with them is guarded on the way out too.
    let t = show.template_mut(CueType::Video).unwrap();
    t.extra.insert("later".into(), serde_json::json!(1));
    t.kind.media_mut().unwrap().end = Some(5.0);
    let made = show.make_cue(CueType::Video, None, 0);
    assert!(made.extra.is_empty());
    assert_eq!(made.kind.media().unwrap().end, None);
    let t = show.template_mut(CueType::Control).unwrap();
    if let CueKind::Control(k) = &mut t.kind {
        k.clips = vec![CueId(42)];
    }
    let made = show.make_cue(CueType::Control, None, 0);
    let CueKind::Control(k) = &made.kind else {
        panic!()
    };
    assert!(k.clips.is_empty());
}

#[test]
fn a_timeline_clips_place_is_no_templates_pre_wait() {
    let (mut show, _) = show_with(&[]);
    let slot = show.insert_slot(None, true, 0);
    let g = crate::timeline::edit::new_timeline_group(&mut show, slot);
    let mut clip = show.plain_cue(CueType::Video, None, show.cues.len());
    clip.parent = Some(g);
    clip.pre_wait = 12.0;
    show.cues.push(clip.clone());
    show.set_template(&clip);
    assert_eq!(show.template(CueType::Video).unwrap().pre_wait, 0.0);
}

#[test]
fn a_new_camera_and_sound_input_keep_their_own_device() {
    let (mut show, _) = show_with(&[]);
    let mut cam = show.plain_cue(CueType::Camera, None, 0);
    if let CueKind::Camera(c) = &mut cam.kind {
        c.device = "Studio cam".into();
        c.width = 640;
        c.mode_code = "x".into();
        c.sound_input = Some("Mic".into());
        c.sound = true;
    }
    show.set_template(&cam);
    let made = show.make_cue(CueType::Camera, None, 0);
    let CueKind::Camera(c) = &made.kind else {
        panic!()
    };
    let plain = CameraCue::new(None);
    assert_eq!(
        (c.device.as_str(), c.width),
        (plain.device.as_str(), plain.width)
    );
    assert_eq!(c.mode_code, plain.mode_code);
    assert_eq!(c.sound_input, None);
    assert!(c.sound, "the rest is the template's");
    let mut live = show.plain_cue(CueType::LiveAudio, None, 0);
    if let CueKind::LiveAudio(l) = &mut live.kind {
        l.device = Some("Desk".into());
    }
    show.set_template(&live);
    let made = show.make_cue(CueType::LiveAudio, None, 0);
    let CueKind::LiveAudio(l) = &made.kind else {
        panic!()
    };
    assert_eq!(l.device, None);
}

#[test]
fn pasting_from_another_show_keeps_the_targets_routing_even_with_ids_both_have() {
    let (mut show, ids) = show_with(&[CueType::Video]);
    let second = show.outputs[1].id;
    let out = show.audio_outputs[0].id;
    let bus = show.audio_buses[0].id;
    let mut from = show.cue(ids[0]).unwrap().clone();
    {
        let m = from.kind.media_mut().unwrap();
        m.output = Some(second);
        m.audio_output = Some(out);
        m.audio_bus = Some(bus);
        m.audio_channel = 4;
        m.matrix = vec![Crosspoint {
            from: 0,
            to: 3,
            db: 0.0,
        }];
        m.layer = 6;
        m.volume_db = -9.0;
    }
    let was = media(&show, ids[0]).clone();
    let other = Source {
        same_show: false,
        timed: false,
        child: false,
    };
    show.paste_properties_from(
        &from,
        &ids,
        &[PropGroup::Geometry, PropGroup::Levels],
        other,
    );
    let m = media(&show, ids[0]);
    assert_eq!(m.output, was.output);
    assert_eq!(m.audio_output, was.audio_output);
    assert_eq!(m.audio_bus, was.audio_bus);
    assert_eq!(m.audio_channel, was.audio_channel);
    assert_eq!(m.matrix, was.matrix);
    assert_eq!((m.layer, m.volume_db), (6, -9.0), "the rest is pasted");
    // From this show: all of it.
    let here = Source {
        same_show: true,
        timed: false,
        child: false,
    };
    show.paste_properties_from(&from, &ids, &[PropGroup::Geometry, PropGroup::Levels], here);
    let m = media(&show, ids[0]);
    assert_eq!(
        (m.output, m.audio_bus, m.audio_channel),
        (Some(second), Some(bus), 4)
    );
}

#[test]
fn pasting_effects_keeps_those_the_source_cannot_have() {
    let (mut show, ids) = show_with(&[CueType::Image, CueType::Video]);
    let (image, video) = (ids[0], ids[1]);
    if let Some(m) = show.cues[1].kind.media_mut() {
        m.effects = vec![Effect::new(EffectKind::AUDIO[0])];
    }
    let mut from = show.cue(image).unwrap().clone();
    from.kind.media_mut().unwrap().effects = vec![Effect::new(EffectKind::VIDEO[0])];
    show.paste_properties(&from, &[video], &[PropGroup::Effects]);
    let kinds: Vec<bool> = media(&show, video)
        .effects
        .iter()
        .map(|e| e.kind.is_sound())
        .collect();
    assert_eq!(
        kinds,
        [false, true],
        "the picture's pasted, the video's sound effect kept"
    );
}

#[test]
fn triggers_leave_a_clips_and_a_slides_place_and_a_childs_continue() {
    let (mut show, ids) = show_with(&[CueType::Video]);
    let slot = show.insert_slot(None, true, 0);
    let g = crate::timeline::edit::new_timeline_group(&mut show, slot);
    let mut clip = show.plain_cue(CueType::Video, None, show.cues.len());
    clip.parent = Some(g);
    clip.pre_wait = 12.0;
    let clip_id = clip.id;
    show.cues.push(clip);
    let mut from = show.cue(ids[0]).unwrap().clone();
    from.pre_wait = 3.0;
    from.continue_mode = ContinueMode::AutoFollow;
    from.cart = true;
    show.paste_properties(&from, &[clip_id], &[PropGroup::Triggers]);
    let c = show.cue(clip_id).unwrap();
    assert_eq!(c.pre_wait, 12.0, "its place on the timeline");
    assert_eq!(
        c.continue_mode,
        ContinueMode::DoNotContinue,
        "a child's continue is its group's"
    );
    assert!(c.cart, "the rest is pasted");
    // From a clip: its place is no pre-wait for a cue in a list.
    let from = show.cue(clip_id).unwrap().clone();
    show.paste_properties(&from, &ids, &[PropGroup::Triggers]);
    assert_eq!(show.cue(ids[0]).unwrap().pre_wait, 0.0);
}

#[test]
fn templates_that_are_not_a_list_dont_stop_a_show_loading() {
    let (show, _) = show_with(&[CueType::Video]);
    let mut v = serde_json::to_value(&show).unwrap();
    v["templates"] = serde_json::json!(5);
    let back: Show = serde_json::from_value(v).expect("it loads");
    assert!(back.templates.is_empty());
    assert_eq!(back.cues.len(), 1);
}

#[test]
fn a_fades_matrix_and_numbers_and_a_screen_cues_screen_and_place_are_its_own() {
    let (mut show, _) = show_with(&[]);
    let mut f = show.plain_cue(CueType::Fade, None, 0);
    if let CueKind::Fade(k) = &mut f.kind {
        k.matrix = vec![Crosspoint {
            from: 0,
            to: 1,
            db: -3.0,
        }];
        k.shader.insert("glow".into(), ParamValue::Number(0.5));
    }
    show.set_template(&f);
    let CueKind::Fade(k) = &show.template(CueType::Fade).unwrap().kind else {
        panic!()
    };
    assert!(k.matrix.is_empty() && k.shader.is_empty());
    let mut sc = show.plain_cue(CueType::Screen, None, 0);
    if let CueKind::Screen(s) = &mut sc.kind {
        s.screen = Some(crate::stage3d::SurfaceId(5));
        s.to.x = Some(2.0);
        s.duration = 9.0;
    }
    show.set_template(&sc);
    let CueKind::Screen(s) = &show.template(CueType::Screen).unwrap().kind else {
        panic!()
    };
    assert_eq!(s.screen, None);
    assert_eq!(s.to, crate::show::screen::ScreenTarget::default());
    let made = show.make_cue(CueType::Screen, None, 0);
    let CueKind::Screen(m) = &made.kind else {
        panic!()
    };
    let CueKind::Screen(plain) = &show.plain_cue(CueType::Screen, None, 0).kind else {
        panic!()
    };
    assert_eq!(
        (m.to, m.duration),
        (plain.to, 9.0),
        "its own place, the template's time"
    );
}

#[test]
fn a_childs_continue_is_neither_pasted_nor_templated() {
    let (mut show, ids) = show_with(&[CueType::Group, CueType::Wait, CueType::Wait]);
    let i = show.cue_index(ids[1]).unwrap();
    show.cues[i].parent = Some(ids[0]);
    show.cues[i].continue_mode = ContinueMode::AutoFollow;
    let from = show.cue(ids[1]).unwrap().clone();
    show.paste_properties(&from, &[ids[2]], &[PropGroup::Triggers]);
    assert_eq!(
        show.cue(ids[2]).unwrap().continue_mode,
        ContinueMode::DoNotContinue
    );
    show.set_template(&from);
    assert_eq!(
        show.template(CueType::Wait).unwrap().continue_mode,
        ContinueMode::DoNotContinue
    );
}

#[test]
fn a_matrix_goes_with_the_routing_it_names() {
    let (mut show, ids) = show_with(&[CueType::Audio, CueType::Audio]);
    let mut from = show.cue(ids[0]).unwrap().clone();
    {
        let m = from.kind.media_mut().unwrap();
        m.audio_bus = Some(BusId(4245));
        m.audio_channel = 3;
        m.matrix = vec![Crosspoint {
            from: 0,
            to: 9,
            db: 0.0,
        }];
    }
    show.paste_properties(&from, &ids[1..], &[PropGroup::Levels]);
    let m = media(&show, ids[1]);
    assert_eq!(m.audio_bus, None, "no such bus here");
    assert!(
        m.matrix.is_empty() && m.audio_channel == 0,
        "nor its channels"
    );
}

#[test]
fn one_template_that_cant_be_read_leaves_the_others() {
    let (mut show, _) = show_with(&[]);
    show.new_template(CueType::Video);
    show.new_template(CueType::Audio);
    let mut v = serde_json::to_value(&show).unwrap();
    v["templates"]
        .as_array_mut()
        .unwrap()
        .insert(1, serde_json::json!({"id": "x"}));
    let back: Show = serde_json::from_value(v).unwrap();
    assert_eq!(back.templates.len(), 2);
    assert!(back.template(CueType::Video).is_some() && back.template(CueType::Audio).is_some());
}

#[test]
fn a_stored_template_holds_no_device() {
    let (mut show, _) = show_with(&[]);
    let mut cam = show.plain_cue(CueType::Camera, None, 0);
    if let CueKind::Camera(c) = &mut cam.kind {
        c.device = "Studio cam".into();
        c.sound_input = Some("Mic".into());
        c.width = 640;
    }
    show.set_template(&cam);
    let CueKind::Camera(c) = &show.template(CueType::Camera).unwrap().kind else {
        panic!()
    };
    let plain = CameraCue::new(None);
    assert_eq!(
        (c.device.as_str(), c.width, c.sound_input.clone()),
        (plain.device.as_str(), plain.width, None)
    );
    let mut live = show.plain_cue(CueType::LiveAudio, None, 0);
    if let CueKind::LiveAudio(l) = &mut live.kind {
        l.device = Some("Desk".into());
    }
    show.set_template(&live);
    let CueKind::LiveAudio(l) = &show.template(CueType::LiveAudio).unwrap().kind else {
        panic!()
    };
    assert_eq!(l.device, None);
}

#[test]
fn a_timecode_templates_ltc_output_must_be_this_shows() {
    let (mut show, _) = show_with(&[]);
    show.new_template(CueType::Timecode);
    if let CueKind::Timecode(t) = &mut show.template_mut(CueType::Timecode).unwrap().kind {
        t.ltc_output = Some(AudioOutputId(4321));
    }
    let made = show.make_cue(CueType::Timecode, None, 0);
    let CueKind::Timecode(t) = &made.kind else {
        panic!()
    };
    assert_eq!(t.ltc_output, None);
}

#[test]
fn a_fades_shader_numbers_dont_cross_from_another_show() {
    let (mut show, ids) = show_with(&[CueType::Fade, CueType::Fade]);
    let mut from = show.cue(ids[0]).unwrap().clone();
    if let CueKind::Fade(f) = &mut from.kind {
        f.shader.insert("glow".into(), ParamValue::Number(0.5));
    }
    let other = Source {
        same_show: false,
        timed: false,
        child: false,
    };
    show.paste_properties_from(&from, &ids[1..], &[PropGroup::Effects], other);
    let CueKind::Fade(f) = &show.cue(ids[1]).unwrap().kind else {
        panic!()
    };
    assert!(
        f.shader.is_empty(),
        "they name that show's shader's numbers"
    );
    show.paste_properties(&from, &ids[1..], &[PropGroup::Effects]);
    let CueKind::Fade(f) = &show.cue(ids[1]).unwrap().kind else {
        panic!()
    };
    assert_eq!(f.shader.len(), 1, "from this show they are pasted");
}

#[test]
fn a_texts_style_pastes_onto_texts_without_their_words() {
    let (mut show, ids) = show_with(&[CueType::Text, CueType::Text, CueType::Image]);
    {
        let c = show.cue_mut(ids[0]).unwrap();
        let CueKind::Text(t) = &mut c.kind else {
            panic!()
        };
        t.text = "Styled words".into();
        t.spans = vec![TextSpan {
            from: 0,
            to: 6,
            bold: Some(true),
            ..TextSpan::default()
        }];
        t.font = TextFont {
            family: "Inter".into(),
            weight: 300,
        };
        t.italic = true;
        t.outline = Some(TextOutline::default());
        t.background = Some(TextBox::default());
        t.letter_spacing = 0.1;
        t.line_spacing = 1.4;
        t.size = 0.2;
        t.media.file = PathBuf::from("/fonts/Inter.ttf");
    }
    let from = show.cue(ids[0]).unwrap().clone();
    assert!(PropGroup::Style.applies(&from.kind, &show.cue(ids[1]).unwrap().kind));
    assert!(!PropGroup::Style.applies(&from.kind, &show.cue(ids[2]).unwrap().kind));
    let n = show.paste_properties(&from, &ids[1..], &[PropGroup::Style]);
    assert_eq!(n, 1);
    let CueKind::Text(t) = &show.cue(ids[1]).unwrap().kind else {
        panic!()
    };
    assert_eq!(t.text, TextCue::new(None).text, "the words are its own");
    assert!(t.spans.is_empty(), "so are their styles");
    assert_eq!(t.font.family, "Inter");
    assert!(t.italic && t.outline.is_some() && t.background.is_some());
    assert_eq!((t.letter_spacing, t.line_spacing, t.size), (0.1, 1.4, 0.2));
    assert_eq!(t.media.file, PathBuf::from("/fonts/Inter.ttf"));

    // A template keeps the look and the font file, and a new text takes them.
    show.set_template(&from);
    let new = show.make_cue(CueType::Text, None, 0);
    let CueKind::Text(t) = &new.kind else {
        panic!()
    };
    assert_eq!(t.font.family, "Inter");
    assert_eq!(t.media.file, PathBuf::from("/fonts/Inter.ttf"));
    // (A plain text takes a plain template's words, and their spans with them.)
    assert_eq!(t.text, "Styled words");
    assert_eq!(t.spans.len(), 1);
    // A clock keeps its own words, with no spans, in the template's look.
    let clock = show.make_cue(CueType::Clock, None, 0);
    let CueKind::Text(t) = &clock.kind else {
        panic!()
    };
    assert!(t.source.is_live() && t.spans.is_empty());
    assert_eq!(t.font.family, "Inter");
}

/// The blend mode and masks are the picture's look: pasted with Effects
/// (the mask file too) onto pictures, never onto sounds; a track matte only
/// within one show. A template keeps them and its mask file, never a track
/// matte (a cue's own).
#[test]
fn blend_mode_and_masks_paste_with_effects_and_go_into_templates() {
    let (mut show, ids) = show_with(&[
        CueType::Image,
        CueType::Text,
        CueType::Audio,
        CueType::Video,
    ]);
    let (image, text, audio, video) = (ids[0], ids[1], ids[2], ids[3]);
    let mut from = show.cue(image).unwrap().clone();
    {
        let m = from.kind.media_mut().unwrap();
        m.blend = BlendMode::Multiply;
        m.mask.shape = Some(MaskShape::default());
        m.mask.picture = Some(MaskPicture::file(PathBuf::from("/m/oval.png")));
    }
    show.paste_properties(&from, &[text, audio], &[PropGroup::Effects]);
    assert_eq!(media(&show, text).blend, BlendMode::Multiply);
    assert_eq!(media(&show, text).mask, from.kind.media().unwrap().mask);
    assert_eq!(
        media(&show, audio).blend,
        BlendMode::Normal,
        "a sound has no picture"
    );
    assert!(media(&show, audio).mask.is_empty());
    // A track matte pastes within the show; from another the cue keeps its own.
    from.kind.media_mut().unwrap().mask.picture = Some(MaskPicture::cue(video));
    show.paste_properties(&from, &[text], &[PropGroup::Effects]);
    assert_eq!(media(&show, text).mask.matte_cue(), Some(video));
    let other = Source {
        same_show: false,
        timed: false,
        child: false,
    };
    let before = media(&show, text).mask.picture.clone();
    from.kind.media_mut().unwrap().mask.picture = Some(MaskPicture::cue(CueId(4242)));
    show.paste_properties_from(&from, &[text], &[PropGroup::Effects], other);
    assert_eq!(media(&show, text).mask.picture, before);
    // Templates: the look and its mask file, never a track matte.
    let mut t = show.cue(image).unwrap().clone();
    {
        let m = t.kind.media_mut().unwrap();
        m.blend = BlendMode::Screen;
        m.mask.picture = Some(MaskPicture::file(PathBuf::from("/m/soft.png")));
    }
    show.set_template(&t);
    let made = show.make_cue(CueType::Image, Some(PathBuf::from("/m/new.png")), 0);
    let m = made.kind.media().unwrap();
    assert_eq!(m.blend, BlendMode::Screen);
    assert_eq!(m.mask.file(), Some(&PathBuf::from("/m/soft.png")));
    assert_eq!(m.file, PathBuf::from("/m/new.png"), "its own file");
    t.kind.media_mut().unwrap().mask.picture = Some(MaskPicture::cue(video));
    show.set_template(&t);
    let made = show.make_cue(CueType::Image, None, 0);
    assert!(made.kind.media().unwrap().mask.picture.is_none());
}

/// A track matte pasted with its cue takes the pasted one; within the show
/// alone it keeps its matte; from another show it goes.
#[test]
fn a_pasted_track_matte_follows_its_cue() {
    let (mut show, ids) = show_with(&[CueType::Image, CueType::Video]);
    let (matte, shown) = (ids[0], ids[1]);
    show.cue_mut(shown)
        .unwrap()
        .kind
        .media_mut()
        .unwrap()
        .mask
        .picture = Some(MaskPicture::cue(matte));
    let both = show.copy_cues(&[matte, shown]);
    let heads = show.paste_cues(&both, None, 0, true, false);
    assert_eq!(
        media(&show, heads[1]).mask.matte_cue(),
        Some(heads[0]),
        "the pasted matte"
    );
    let one = show.copy_cues(&[shown]);
    let heads = show.paste_cues(&one, None, 0, true, false);
    assert_eq!(media(&show, heads[0]).mask.matte_cue(), Some(matte));
    let heads = show.paste_cues(&one, None, 0, false, false);
    assert!(media(&show, heads[0]).mask.picture.is_none());
}

/// A paste never makes a cue its own track matte, nor two cues each
/// other's: the target keeps the mask picture it had.
#[test]
fn a_paste_makes_no_track_matte_cycle() {
    let (mut show, ids) = show_with(&[CueType::Image, CueType::Video, CueType::Image]);
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    // A takes B; pasting "takes A" onto B would make them each other's.
    show.cue_mut(a)
        .unwrap()
        .kind
        .media_mut()
        .unwrap()
        .mask
        .picture = Some(MaskPicture::cue(b));
    let mut from = show.cue(c).unwrap().clone();
    from.kind.media_mut().unwrap().mask.picture = Some(MaskPicture::cue(a));
    show.paste_properties(&from, &[b, c], &[PropGroup::Effects]);
    assert!(
        media(&show, b).mask.picture.is_none(),
        "B keeps its own (none)"
    );
    assert_eq!(media(&show, c).mask.matte_cue(), Some(a), "C may take A");
    // Pasting "takes C" onto C: never its own matte.
    from.kind.media_mut().unwrap().mask.picture = Some(MaskPicture::cue(c));
    show.paste_properties(&from, &[c], &[PropGroup::Effects]);
    assert_eq!(media(&show, c).mask.matte_cue(), Some(a));
}

/// Nor a ring of three or more: A takes B, B takes C, and pasting "takes A"
/// onto C is refused; the chooser's walk says the same.
#[test]
fn a_paste_closes_no_ring_of_three_track_mattes() {
    let (mut show, ids) = show_with(&[CueType::Image, CueType::Video, CueType::Image]);
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    show.cue_mut(a)
        .unwrap()
        .kind
        .media_mut()
        .unwrap()
        .mask
        .picture = Some(MaskPicture::cue(b));
    show.cue_mut(b)
        .unwrap()
        .kind
        .media_mut()
        .unwrap()
        .mask
        .picture = Some(MaskPicture::cue(c));
    assert!(show.matte_would_cycle(c, a));
    assert!(
        !show.matte_would_cycle(a, c),
        "A taking C closes nothing new"
    );
    let mut from = show.cue(c).unwrap().clone();
    from.kind.media_mut().unwrap().mask.picture = Some(MaskPicture::cue(a));
    show.paste_properties(&from, &[c], &[PropGroup::Effects]);
    assert!(
        media(&show, c).mask.picture.is_none(),
        "C keeps its own (none)"
    );
}
