//! Values from outside on a cue that plays (a text, drawn on a thread: no
//! media needed), with the engine ticked by a clock the test owns.

use super::*;
use crate::engine::ActiveKind;
use crate::history::{History, SETTLE};
use crate::remote::fixtures;
use crate::show::{CueType, MidiFader};
use std::time::{Duration, Instant};

/// A show with one text cue numbered "1", playing (its picture drawn).
fn playing() -> (Show, Engine, CueId) {
    playing_with(|_| {})
}

/// The same, with the text cue made as `f` says first.
fn playing_with(f: impl FnOnce(&mut crate::show::Cue)) -> (Show, Engine, CueId) {
    let mut show = Show::default();
    let mut c = fixtures::text(&mut show, 60.0);
    c.number = "1".into();
    f(&mut c);
    let id = c.id;
    show.cues.push(c);
    let mut e = fixtures::engine(&show);
    e.fire(&show, id);
    let t0 = Instant::now();
    while !e.active.iter().any(|a| a.cue_id == id && a.started) {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "the text was never drawn"
        );
        std::thread::sleep(Duration::from_millis(1));
        e.tick(&show, 0.0);
    }
    (show, e, id)
}

fn opacity(e: &Engine, id: CueId) -> f32 {
    e.active
        .iter()
        .find(|a| a.cue_id == id)
        .unwrap()
        .opacity
        .value
}

fn x(e: &Engine, id: CueId) -> f32 {
    match &e.active.iter().find(|a| a.cue_id == id).unwrap().kind {
        ActiveKind::Image(i) => i.transform.x,
        _ => panic!("a text plays as a picture"),
    }
}

/// Tick in steps of 10 ms, `n` times, noting `read` after each.
fn ticks(show: &Show, e: &mut Engine, n: usize, read: impl Fn(&Engine) -> f32) -> Vec<f32> {
    (0..n)
        .map(|_| {
            e.tick(show, 0.01);
            read(e)
        })
        .collect()
}

#[test]
fn a_set_changes_the_cue_and_the_playing_cue_glides_there_without_a_jump() {
    let (mut show, mut e, id) = playing();
    assert_eq!(opacity(&e, id), 1.0);
    let done = set(
        &mut show,
        &mut e,
        id,
        ValueTarget::Opacity,
        0.2,
        false,
        true,
    )
    .unwrap();
    assert_eq!(
        done,
        Done {
            value: 0.2,
            live: 1,
            stored: true
        }
    );
    assert_eq!(show.cue(id).unwrap().kind.media().unwrap().opacity, 0.2);
    let seen = ticks(&show, &mut e, 20, |e| opacity(e, id));
    // Four or five ticks of 10 ms in 50 ms: no step more than a third of the way.
    let mut last = 1.0;
    for v in &seen {
        assert!(
            last - v <= 0.8 / 3.0 + 1e-4,
            "jumped from {last} to {v}: {seen:?}"
        );
        assert!(*v <= last + 1e-6, "went back: {seen:?}");
        last = *v;
    }
    assert!(seen[0] > 0.2, "not there at once: {seen:?}");
    assert!((seen[19] - 0.2).abs() < 1e-5, "{seen:?}");
}

#[test]
fn in_show_mode_the_cue_is_left_alone_and_the_playing_cue_holds_the_value() {
    let (mut show, mut e, id) = playing();
    let before = serde_json::to_string(&show).unwrap();
    let done = set(
        &mut show,
        &mut e,
        id,
        ValueTarget::Opacity,
        0.3,
        false,
        false,
    )
    .unwrap();
    assert!(!done.stored && done.live == 1);
    assert_eq!(
        serde_json::to_string(&show).unwrap(),
        before,
        "the stored cue isn't changed in Show mode"
    );
    let seen = ticks(&show, &mut e, 300, |e| opacity(e, id));
    assert!(seen[0] > 0.3);
    assert!(
        seen[10..].iter().all(|v| (v - 0.3).abs() < 1e-5),
        "holds: {seen:?}"
    );
    // A relative change starts from the value held, not the stored one.
    let done = set(
        &mut show,
        &mut e,
        id,
        ValueTarget::Opacity,
        0.1,
        true,
        false,
    )
    .unwrap();
    assert!((done.value - 0.4).abs() < 1e-6);
}

#[test]
fn position_glides_too_and_a_relative_change_adds_to_the_cue() {
    let (mut show, mut e, id) = playing();
    set(&mut show, &mut e, id, ValueTarget::X, 0.25, false, true).unwrap();
    let seen = ticks(&show, &mut e, 10, |e| x(e, id));
    assert!(seen[0] > 0.0 && seen[0] < 0.25, "{seen:?}");
    assert!((seen[9] - 0.25).abs() < 1e-5);
    let done = set(&mut show, &mut e, id, ValueTarget::X, -0.05, true, true).unwrap();
    assert!((done.value - 0.2).abs() < 1e-6);
    // Scale sets both axes.
    set(&mut show, &mut e, id, ValueTarget::Scale, 0.5, false, true).unwrap();
    let m = show.cue(id).unwrap().kind.media().unwrap();
    assert_eq!((m.transform.scale_x, m.transform.scale_y), (0.5, 0.5));
}

#[test]
fn a_level_set_glides_the_playing_level() {
    // The tick treats a level from outside as it does an opacity; a text has
    // a level the engine keeps like any cue's, so it shows the glide.
    let (show, mut e, id) = playing();
    assert_eq!(e.set_from_outside(id, ValueTarget::Level, -30.0, true), 1);
    let level = |e: &Engine| {
        e.active
            .iter()
            .find(|a| a.cue_id == id)
            .unwrap()
            .volume
            .value
    };
    let seen = ticks(&show, &mut e, 50, level);
    assert!(seen[0] < 0.0 && seen[0] > -30.0, "{seen:?}");
    assert!(
        seen.windows(2).all(|w| w[0] - w[1] <= 10.0 + 1e-3),
        "{seen:?}"
    );
    assert!(
        seen[10..].iter().all(|v| (v + 30.0).abs() < 1e-4),
        "{seen:?}"
    );
}

#[test]
fn values_are_kept_in_their_limits_and_a_kind_that_has_none_says_so() {
    let (mut show, mut e, id) = playing();
    let done = set(
        &mut show,
        &mut e,
        id,
        ValueTarget::Opacity,
        7.0,
        false,
        true,
    )
    .unwrap();
    assert_eq!(done.value, 1.0);
    assert!(
        set(
            &mut show,
            &mut e,
            id,
            ValueTarget::Opacity,
            f32::NAN,
            false,
            true
        )
        .is_err()
    );
    let err = set(&mut show, &mut e, id, ValueTarget::Level, -6.0, false, true).unwrap_err();
    assert!(err.contains("picture"), "{err}");
    let sound = show.make_cue(CueType::Audio, None, show.cues.len());
    let sid = sound.id;
    show.cues.push(sound);
    let err = set(
        &mut show,
        &mut e,
        sid,
        ValueTarget::Opacity,
        0.5,
        false,
        true,
    )
    .unwrap_err();
    assert!(err.contains("sound"), "{err}");
    // A sound that isn't playing still has its level changed, for its next GO.
    let done = set(
        &mut show,
        &mut e,
        sid,
        ValueTarget::Level,
        -6.0,
        false,
        true,
    )
    .unwrap();
    assert_eq!(
        done,
        Done {
            value: -6.0,
            live: 0,
            stored: true
        }
    );
}

#[test]
fn a_burst_of_moves_is_one_step_to_undo() {
    let (mut show, mut e, id) = playing();
    let mut h = History::default();
    let json = |s: &Show| serde_json::to_string(s).unwrap();
    h.observe(&json(&show), 0.0);
    // A fader moved for half a second, read 50 times a second.
    for i in 0..25 {
        let v = 1.0 - i as f32 / 25.0;
        set(&mut show, &mut e, id, ValueTarget::Opacity, v, false, true).unwrap();
        h.observe(&json(&show), 1.0 + f64::from(i) * 0.02);
    }
    h.observe(&json(&show), 1.5 + SETTLE + 0.1);
    let first = h.undo().expect("a step to undo");
    let back: Show = serde_json::from_str(&first).unwrap();
    assert_eq!(back.cue(id).unwrap().kind.media().unwrap().opacity, 1.0);
    assert!(h.undo().is_none(), "one step for the whole burst");
}

#[test]
fn a_midi_fader_moves_its_cue_and_learns_its_control() {
    let (mut show, mut e, id) = playing();
    let mut f = MidiFader::new(ValueTarget::Opacity);
    f.cue = "1".into();
    show.remote.midi_faders.push(f);
    assert_eq!(
        learn(&mut show, 0, 2, 7).as_deref(),
        Some("MIDI fader 1 learnt: CC 7 on channel 3")
    );
    // Another controller, or another channel, moves nothing.
    assert!(midi_cc(&mut show, &mut e, 2, 8, 0, true, &mut Said::default()).is_empty());
    assert!(midi_cc(&mut show, &mut e, 1, 7, 0, true, &mut Said::default()).is_empty());
    assert_eq!(show.cue(id).unwrap().kind.media().unwrap().opacity, 1.0);
    assert!(midi_cc(&mut show, &mut e, 2, 7, 0, true, &mut Said::default()).is_empty());
    assert_eq!(show.cue(id).unwrap().kind.media().unwrap().opacity, 0.0);
    show.remote.midi_faders[0].cue = "9".into();
    let said = midi_cc(&mut show, &mut e, 2, 7, 127, true, &mut Said::default());
    assert!(said[0].contains("no cue numbered 9"), "{said:?}");
    assert_eq!(learn(&mut show, 5, 0, 0), None);
}

/// A fade cue on `target`, made as `f` says, fired.
fn fade(show: &mut Show, e: &mut Engine, target: CueId, f: impl FnOnce(&mut crate::show::FadeCue)) {
    let mut c = show.make_cue(CueType::Fade, None, show.cues.len());
    if let CueKind::Fade(fc) = &mut c.kind {
        fc.target = Some(target);
        fc.opacity = None;
        fc.volume_db = None;
        fc.stop_target = false;
        f(fc);
    }
    let id = c.id;
    show.cues.push(c);
    e.fire(show, id);
}

#[test]
fn a_fader_moved_during_a_fade_in_lands_where_the_fader_is_without_a_jump() {
    let (mut show, mut e, id) = playing_with(|c| {
        if let CueKind::Text(t) = &mut c.kind {
            t.media.transition = crate::show::Transition::FadeIn;
            t.media.fade_in = 1.0;
        }
    });
    let early = ticks(&show, &mut e, 30, |e| opacity(e, id));
    assert!(early[29] > 0.1 && early[29] < 0.5, "{early:?}");
    // Show mode: the cue keeps its opacity of 1.
    let done = set(
        &mut show,
        &mut e,
        id,
        ValueTarget::Opacity,
        0.5,
        false,
        false,
    )
    .unwrap();
    assert_eq!(done.live, 1);
    let seen = ticks(&show, &mut e, 200, |e| opacity(e, id));
    let mut last = early[29];
    for v in &seen {
        assert!(
            (v - last).abs() < 0.05,
            "jumped from {last} to {v}: {seen:?}"
        );
        last = *v;
    }
    assert!(
        seen[80..].iter().all(|v| (v - 0.5).abs() < 1e-4),
        "{seen:?}"
    );
}

#[test]
fn a_fade_cue_after_a_value_from_outside_moves_it() {
    let (mut show, mut e, id) = playing();
    set(&mut show, &mut e, id, ValueTarget::X, 0.3, false, false).unwrap();
    ticks(&show, &mut e, 10, |e| x(e, id));
    assert!((x(&e, id) - 0.3).abs() < 1e-5);
    fade(&mut show, &mut e, id, |f| {
        f.geometry.x = Some(-0.2);
        f.duration = 0.1;
    });
    let seen = ticks(&show, &mut e, 30, |e| x(e, id));
    assert!(
        (seen[29] + 0.2).abs() < 1e-4,
        "the fade's move is seen: {seen:?}"
    );
    // A value from outside on what the fade took retargets the fade's own.
    set(&mut show, &mut e, id, ValueTarget::X, 0.0, false, false).unwrap();
    let seen = ticks(&show, &mut e, 30, |e| x(e, id));
    assert!(seen[0] < 0.0 && seen[0] > -0.2, "glides: {seen:?}");
    assert!(seen[29].abs() < 1e-4, "{seen:?}");
}

#[test]
fn a_value_from_outside_after_a_fade_cue_is_shown_and_during_one_it_ends_there() {
    let (mut show, mut e, id) = playing();
    fade(&mut show, &mut e, id, |f| {
        f.opacity = Some(0.2);
        f.duration = 0.1;
    });
    ticks(&show, &mut e, 20, |e| opacity(e, id));
    assert!((opacity(&e, id) - 0.2).abs() < 1e-4);
    set(
        &mut show,
        &mut e,
        id,
        ValueTarget::Opacity,
        0.8,
        false,
        true,
    )
    .unwrap();
    let seen = ticks(&show, &mut e, 30, |e| opacity(e, id));
    assert!(
        (seen[29] - 0.8).abs() < 1e-4,
        "shown, though the cue is faded: {seen:?}"
    );
    // During a fade: the fade ends where the fader is.
    fade(&mut show, &mut e, id, |f| {
        f.opacity = Some(0.0);
        f.duration = 1.0;
    });
    ticks(&show, &mut e, 50, |e| opacity(e, id));
    set(
        &mut show,
        &mut e,
        id,
        ValueTarget::Opacity,
        0.6,
        false,
        true,
    )
    .unwrap();
    let seen = ticks(&show, &mut e, 100, |e| opacity(e, id));
    assert!((seen[99] - 0.6).abs() < 1e-4, "{seen:?}");
}

#[test]
fn a_cue_fading_out_or_not_playing_takes_no_value_in_show_mode_and_says_so() {
    let (mut show, mut e, id) = playing();
    e.fade_out_cue(&show, id);
    let err = set(
        &mut show,
        &mut e,
        id,
        ValueTarget::Opacity,
        0.5,
        false,
        false,
    )
    .unwrap_err();
    assert!(err.contains("isn't playing"), "{err}");
    let other = fixtures::text(&mut show, 5.0);
    let oid = other.id;
    show.cues.push(other);
    assert!(
        set(
            &mut show,
            &mut e,
            oid,
            ValueTarget::Opacity,
            0.5,
            false,
            false
        )
        .is_err()
    );
    // Not in Show mode the cue itself changes, for its next GO: ok.
    assert!(
        set(
            &mut show,
            &mut e,
            oid,
            ValueTarget::Opacity,
            0.5,
            false,
            true
        )
        .is_ok()
    );
}

#[test]
fn a_fader_with_no_cue_moves_no_unnumbered_cue() {
    let (mut show, mut e, _) = playing();
    let mut blank = fixtures::text(&mut show, 5.0);
    blank.number = String::new();
    let bid = blank.id;
    show.cues.push(blank);
    show.remote
        .midi_faders
        .push(MidiFader::new(ValueTarget::Opacity));
    assert!(midi_cc(&mut show, &mut e, 0, 0, 0, true, &mut Said::default()).is_empty());
    assert_eq!(show.cue(bid).unwrap().kind.media().unwrap().opacity, 1.0);
}

#[test]
fn a_learn_doesnt_stay_armed() {
    use crate::ui::{SettingsPage, UiState};
    let (mut show, mut e, _) = playing();
    show.remote
        .midi_faders
        .push(MidiFader::new(ValueTarget::Opacity));
    let mut st = UiState::default();
    let arm = |st: &mut UiState| st.fader_learn = Some((0, st.show_epoch));
    // Settings closed: nothing is learnt, and the learn is let go.
    arm(&mut st);
    assert_eq!(learning(&st, 1), None);
    midi_command(&mut show, &mut e, &mut st, 4, 9, 0);
    assert_eq!((show.remote.midi_faders[0].cc, st.fader_learn), (0, None));
    // Open on the MIDI page: learnt.
    st.layout.open(crate::dock::Pane::Settings);
    st.settings_page = SettingsPage::Midi;
    arm(&mut st);
    assert_eq!(learning(&st, 1), Some(0));
    // Another show opened, Show mode, or the fader gone: stale.
    st.show_epoch += 1;
    assert_eq!(learning(&st, 1), None);
    arm(&mut st);
    st.show_mode = true;
    assert_eq!(learning(&st, 1), None);
    midi_command(&mut show, &mut e, &mut st, 4, 9, 0);
    assert_eq!(show.remote.midi_faders[0].cc, 0, "refused in Show mode");
    st.show_mode = false;
    arm(&mut st);
    assert_eq!(learning(&st, 0), None);
    midi_command(&mut show, &mut e, &mut st, 4, 9, 0);
    assert_eq!(
        (
            show.remote.midi_faders[0].cc,
            show.remote.midi_faders[0].channel
        ),
        (9, 4)
    );
}

#[test]
fn a_midi_fader_that_cant_set_says_so_once_until_it_can() {
    let (mut show, mut e, _) = playing();
    let other = fixtures::text(&mut show, 5.0);
    let mut f = MidiFader::new(ValueTarget::Opacity);
    f.cue = other.number.clone();
    show.cues.push(other);
    show.remote.midi_faders.push(f);
    let mut told = Said::default();
    let mut said = 0;
    for v in 0..20 {
        said += midi_cc(&mut show, &mut e, 0, 0, v, false, &mut told).len();
    }
    assert_eq!(said, 1, "Show mode, not playing: said once");
    assert!(midi_cc(&mut show, &mut e, 0, 0, 5, true, &mut told).is_empty());
    assert_eq!(
        midi_cc(&mut show, &mut e, 0, 0, 6, false, &mut told).len(),
        1
    );
}

/// Two engines, as a primary and a follower, each with its own copy of a
/// show of two texts "1" and "2" playing, ticked together by a clock the test
/// owns; the follower takes what the primary tells at each tick.
fn pair() -> (Show, Engine, Show, Engine, CueId, CueId) {
    let (mut show, mut p, a) = playing();
    let mut c = fixtures::text(&mut show, 60.0);
    c.number = "2".into();
    if let Some(m) = c.kind.media_mut() {
        m.layer = 1;
    }
    let b = c.id;
    show.cues.push(c);
    let mut f = fixtures::engine(&show);
    p.fire(&show, b);
    f.fire(&show, a);
    f.fire(&show, b);
    let t0 = Instant::now();
    while [&p, &f]
        .iter()
        .any(|e| e.active.len() < 2 || e.active.iter().any(|x| !x.started))
    {
        assert!(t0.elapsed() < Duration::from_secs(10), "never drawn");
        std::thread::sleep(Duration::from_millis(1));
        p.tick(&show, 0.0);
        f.tick(&show, 0.0);
    }
    // Both started at the same time by the test's clock.
    for e in [&mut p, &mut f] {
        for x in &mut e.active {
            x.elapsed = 0.0;
        }
    }
    f.net_set_mode(crate::engine::NetMode::Follower);
    let follower_show = show.clone();
    (show, p, follower_show, f, a, b)
}

/// A value set once on one cue, then a three-second sweep of another: the
/// follower holds the first value throughout (its show has no edit yet), and
/// lets it go without a jump once its show says it.
#[test]
fn a_value_is_told_until_the_followers_have_the_edit_however_long_another_sweep_runs() {
    let (mut show, mut p, mut fshow, mut f, a, b) = pair();
    p.outside_delivered(false);
    set(&mut show, &mut p, a, ValueTarget::Opacity, 0.4, false, true).unwrap();
    let mut t = 0.0;
    let mut held = Vec::new();
    for i in 0..180 {
        let v = 1.0 - i as f32 / 360.0;
        set(&mut show, &mut p, b, ValueTarget::Opacity, v, false, true).unwrap();
        t += 1.0 / 60.0;
        p.tick(&show, 1.0 / 60.0);
        let told = p.outside_now(t);
        f.outside_follow(&fshow, &told, t, t);
        f.tick(&fshow, 1.0 / 60.0);
        held.push(opacity(&f, a));
    }
    assert!(
        held[10..].iter().all(|v| (v - 0.4).abs() < 1e-4),
        "{held:?}"
    );
    // The edited show reaches the follower; the primary then stops telling.
    fshow = show.clone();
    p.outside_delivered(true);
    for _ in 0..120 {
        t += 1.0 / 60.0;
        p.tick(&show, 1.0 / 60.0);
        let told = p.outside_now(t);
        f.outside_follow(&fshow, &told, t, t);
        f.tick(&fshow, 1.0 / 60.0);
        assert!((opacity(&f, a) - 0.4).abs() < 1e-4);
    }
    assert!(
        p.outside_now(t).iter().all(|o| o.cue != a),
        "no longer told"
    );
}

/// The primary has started the cue again (the first fading out) and set the
/// new one's opacity; a follower that hasn't yet started it again never
/// gives the value to its first instance, and gives it to its new one.
#[test]
fn a_value_goes_to_the_same_instance_while_one_is_fading_out_on_one_side() {
    let (mut show, mut p, a) = playing_with(|c| {
        if let CueKind::Text(t) = &mut c.kind {
            t.media.transition = crate::show::Transition::Crossfade;
            t.media.fade_in = 1.0;
        }
    });
    let mut f = fixtures::engine(&show);
    f.fire(&show, a);
    let wait = |e: &mut Engine, show: &Show| {
        let t0 = Instant::now();
        while e.active.iter().any(|x| !x.started) {
            assert!(t0.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(1));
            e.tick(show, 0.0);
        }
    };
    wait(&mut f, &show);
    for x in p.active.iter_mut().chain(f.active.iter_mut()) {
        x.elapsed = 0.0;
    }
    f.net_set_mode(crate::engine::NetMode::Follower);
    for _ in 0..120 {
        p.tick(&show, 1.0 / 60.0);
        f.tick(&show, 1.0 / 60.0);
    }
    // At 2 s the primary goes again: its first fades out under the second.
    p.fire(&show, a);
    wait(&mut p, &show);
    assert_eq!(p.active.len(), 2);
    p.tick(&show, 0.5);
    assert!(
        p.active[0].stopping && !p.active[1].stopping,
        "the first fades out"
    );
    set(
        &mut show,
        &mut p,
        a,
        ValueTarget::Opacity,
        0.3,
        false,
        false,
    )
    .unwrap();
    let told = p.outside_now(2.5);
    assert_eq!(told.len(), 1);
    f.tick(&show, 0.5);
    let first = f.active[0].instance;
    f.outside_follow(&show, &told, 2.5, 2.5);
    for _ in 0..30 {
        f.tick(&show, 1.0 / 60.0);
    }
    let was = f
        .active
        .iter()
        .find(|x| x.instance == first)
        .unwrap()
        .opacity
        .value;
    assert!(
        (was - 1.0).abs() < 1e-4,
        "the first instance kept its own: {was}"
    );
    // Its own GO arrives (placed at 2 s, as the primary's).
    f.net_set_mode(crate::engine::NetMode::Off);
    f.fire(&show, a);
    f.net_set_mode(crate::engine::NetMode::Follower);
    wait(&mut f, &show);
    for x in f.active.iter_mut().filter(|x| x.instance != first) {
        x.elapsed = 0.5 + 30.0 / 60.0;
    }
    p.tick(&show, 0.5);
    f.outside_follow(&show, &p.outside_now(3.0), 3.0, 3.0);
    for _ in 0..90 {
        f.tick(&show, 1.0 / 60.0);
    }
    let new = f
        .active
        .iter()
        .find(|x| x.instance != first)
        .unwrap()
        .opacity
        .value;
    assert!((new - 0.3).abs() < 1e-4, "the new instance has it: {new}");
}

/// The show paused, a value set on the primary reaches a follower late: it
/// is still taken by the same (paused) instance, whose anchor moved on with
/// the pause; and a held one missing from a message is kept a while.
#[test]
fn a_late_value_in_a_paused_show_is_taken_and_a_held_one_isnt_let_go_at_once() {
    let (mut show, mut p, fshow, mut f, a, _) = pair();
    for _ in 0..60 {
        p.tick(&show, 1.0 / 60.0);
        f.tick(&fshow, 1.0 / 60.0);
    }
    let pause = |e: &mut Engine, on: bool| {
        e.net_set_mode(crate::engine::NetMode::Off);
        e.set_paused(on);
        e.net_set_mode(crate::engine::NetMode::Follower);
    };
    p.set_paused(true);
    pause(&mut f, true);
    for _ in 0..30 {
        p.tick(&show, 1.0 / 60.0);
        f.tick(&fshow, 1.0 / 60.0);
    }
    // At 1.5 s the primary is told; the follower hears it at 2.0 s.
    set(
        &mut show,
        &mut p,
        a,
        ValueTarget::Opacity,
        0.3,
        false,
        false,
    )
    .unwrap();
    let told = p.outside_now(1.5);
    for _ in 0..30 {
        f.tick(&fshow, 1.0 / 60.0);
    }
    f.outside_follow(&fshow, &told, 2.0, 1.5);
    pause(&mut f, false);
    for _ in 0..10 {
        f.tick(&fshow, 1.0 / 60.0);
    }
    assert!((opacity(&f, a) - 0.3).abs() < 1e-4, "{}", opacity(&f, a));
    // A message without it (one that crossed the set) doesn't let it go.
    f.outside_follow(&fshow, &[], 2.2, 2.2);
    for _ in 0..10 {
        f.tick(&fshow, 1.0 / 60.0);
    }
    assert!((opacity(&f, a) - 0.3).abs() < 1e-4, "held");
    // Missing for `MISSED_FOR`: let go.
    // (`MISSED_FOR` is 2 s.)
    f.outside_follow(&fshow, &[], 4.2, 4.2);
    for _ in 0..10 {
        f.tick(&fshow, 1.0 / 60.0);
    }
    assert!((opacity(&f, a) - 1.0).abs() < 1e-4);
}

#[test]
fn what_was_said_is_forgotten_with_the_show_and_kept_to_a_few_hundred() {
    let mut said = Said::default();
    said.for_show(1);
    for i in 0..(MOST_SAID + 50) {
        assert!(said.first(format!("{i}"), false));
    }
    assert!(said.len() <= MOST_SAID);
    assert!(
        !said.first(format!("{}", MOST_SAID + 49), false),
        "the latest are kept"
    );
    said.for_show(2);
    assert_eq!(said.len(), 0, "another show");
    assert!(said.first("0".into(), false));
}

/// A MIDI fader given an override master moves it (never the show: no cue,
/// in Show mode or not); one naming a display the show lacks says so once;
/// an older NewQ's file (no `master`) is read as before and the field is
/// written only when set.
#[test]
fn a_midi_fader_can_move_an_override_master_and_never_the_show() {
    use crate::masters::{LEAST_DB, Master};
    let mut show = Show::default();
    show.audio_outputs.clear();
    show.add_audio_output();
    show.audio_outputs[0].name = "Main PA".into();
    let main = show.outputs[0].id;
    let mut sound = MidiFader::new(crate::show::ValueTarget::Level);
    sound.cc = 7;
    sound.master = "output/Main PA".into();
    let mut picture = MidiFader::new(crate::show::ValueTarget::Opacity);
    picture.cc = 8;
    picture.master = "display/1".into();
    let mut gone = MidiFader::new(crate::show::ValueTarget::Opacity);
    gone.cc = 9;
    gone.master = "display/Cyc".into();
    show.remote.midi_faders = vec![sound, picture, gone];
    let before = serde_json::to_string(&show).unwrap();
    let mut e = Engine::for_tests();
    let mut said = Said::default();
    for may_edit in [true, false] {
        assert!(midi_cc(&mut show, &mut e, 0, 7, 0, may_edit, &mut said).is_empty());
        assert_eq!(
            e.master(Master::Output(show.audio_outputs[0].id)).level,
            LEAST_DB
        );
        assert!(midi_cc(&mut show, &mut e, 0, 8, 64, may_edit, &mut said).is_empty());
        let l = e.master(Master::Display(main)).level;
        assert!((l - 64.0 / 127.0).abs() < 1e-4, "{l}");
        e.masters_reset();
    }
    // Said once, until it can.
    let first = midi_cc(&mut show, &mut e, 0, 9, 10, true, &mut said);
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(first[0].contains("no display"), "{first:?}");
    assert!(midi_cc(&mut show, &mut e, 0, 9, 20, true, &mut said).is_empty());
    assert_eq!(serde_json::to_string(&show).unwrap(), before);
    // The file: written only when set; an older file reads as before.
    let text = serde_json::to_string(&show.remote).unwrap();
    assert!(text.contains(r#""master":"output/Main PA""#), "{text}");
    let plain = serde_json::to_string(&MidiFader::new(crate::show::ValueTarget::Level)).unwrap();
    assert!(!plain.contains("master"), "{plain}");
    let old: MidiFader = serde_json::from_str(
        r#"{"channel":0,"cc":1,"cue":"3","target":"Opacity","low":0.0,"high":1.0}"#,
    )
    .unwrap();
    assert!(old.master.is_empty());
    // A later NewQ's kind of master moves nothing, and says so once.
    show.remote.midi_faders[2].master = "lights/1".into();
    let later = midi_cc(&mut show, &mut e, 0, 9, 10, true, &mut Said::default());
    assert_eq!(later.len(), 1, "{later:?}");
}
