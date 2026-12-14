//! Wipes in the engine (`show::wipes`): the incoming picture at its own
//! level from the start, shown as far as the wipe has gone on the cue's
//! fade curve; what it covers stays fully up under it, its sound fading,
//! and stops when the wipe ends. Text cues need no media; time is the
//! test's (`tick`'s `dt`).

use super::*;
use crate::show::wipes::WipeDirection;
use crate::show::{CueType, Transition, WipeLook, WipeShape};
use std::time::{Duration, Instant};

/// A text cue on `home` (and `also`), coming in by `transition` over
/// `fade_in` on `curve`, held until stopped.
fn text(
    show: &mut Show,
    home: OutputId,
    also: &[OutputId],
    transition: Transition,
    fade_in: f64,
    curve: Curve,
) -> CueId {
    let mut c = show.make_cue(CueType::Text, None, show.cues.len());
    if let CueKind::Text(t) = &mut c.kind {
        t.text = "Hello".into();
        let m = &mut t.media;
        m.output = Some(home);
        m.also_on = also.to_vec();
        m.transition = transition;
        m.fade_in = fade_in;
        m.fade_out = 0.0;
        m.end = None;
        m.curve = curve;
        m.wipe = WipeLook {
            direction: WipeDirection::Close,
            soft: 0.1,
        };
    }
    let id = c.id;
    show.cues.push(c);
    id
}

/// Fire it, and tick without moving time until every picture is drawn.
fn fire(e: &mut Engine, show: &Show, id: CueId) {
    e.fire(show, id);
    let t0 = Instant::now();
    loop {
        e.tick(show, 0.0);
        if e.pending.is_empty() && e.active.iter().all(|a| a.started) {
            return;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "nothing was drawn");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// (cue, opacity, wipe) on the display, bottom to top.
fn on(e: &Engine, out: OutputId) -> Vec<(CueId, f32, Option<WipeAt>)> {
    e.layers(out)
        .iter()
        .map(|l| {
            let a = e.active.iter().find(|a| a.instance == l.instance).unwrap();
            (a.cue_id, l.opacity, l.wipe)
        })
        .collect()
}

fn active(e: &Engine, id: CueId) -> Option<&ActiveCue> {
    e.active.iter().find(|a| a.cue_id == id)
}

/// A wipe over 2 s: the new picture at full level from the start, wiped on
/// as the curve says; the old one at full under it the whole time, its
/// sound fading, and gone on the tick the wipe ends.
#[test]
fn a_wipe_covers_what_was_there_and_that_stops_when_it_ends() {
    for (transition, shape) in [
        (Transition::Wipe, WipeShape::Line),
        (Transition::Iris, WipeShape::Iris),
        (Transition::ClockWipe, WipeShape::Clock),
    ] {
        let mut show = Show::default();
        let d = show.outputs[0].id;
        let a = text(&mut show, d, &[], Transition::Cut, 0.0, Curve::Linear);
        let b = text(&mut show, d, &[], transition, 2.0, Curve::SCurve);
        let mut e = Engine::for_tests();
        fire(&mut e, &show, a);
        fire(&mut e, &show, b);
        let s = on(&e, d);
        assert_eq!(s.len(), 2, "{s:?}");
        assert_eq!(
            (s[0].0, s[0].1, s[0].2),
            (a, 1.0, None),
            "the old one, whole"
        );
        let w = s[1].2.expect("the new one wipes");
        assert_eq!((s[1].0, s[1].1), (b, 1.0), "at its own level");
        assert_eq!((w.shape, w.progress), (shape, 0.0));
        // The look as the cue has it, on the shape's own ways.
        assert_eq!(w.soft, 0.1);
        let way = WipeLook {
            direction: WipeDirection::Close,
            soft: 0.1,
        }
        .direction_for(shape);
        assert_eq!(w.direction, way);
        // A quarter of the way, half way: on the cue's curve.
        for (dt, at) in [(0.5, 0.25), (0.5, 0.5)] {
            e.tick(&show, dt);
            let s = on(&e, d);
            let want = Curve::SCurve.value(0.0, 1.0, at, false);
            let got = s[1].2.expect("still wiping").progress;
            assert!(
                (got - want).abs() < 1e-5,
                "{transition:?} at {at}: {got} {want}"
            );
            assert_eq!(s[0].1, 1.0, "what it covers stays whole");
            let old = active(&e, a).unwrap();
            assert!(old.stopping && old.volume.value < 0.0, "its sound fades");
        }
        e.tick(&show, 0.99);
        assert_eq!(on(&e, d).len(), 2, "still under it just before the end");
        assert!(on(&e, d)[1].2.is_some());
        e.tick(&show, 0.02);
        // Over: the new one plain, the old one gone.
        assert_eq!(on(&e, d), vec![(b, 1.0, None)], "{transition:?}");
        assert!(active(&e, a).is_none());
        assert!(active(&e, b).unwrap().wipe.is_none());
    }
}

/// A wipe of no time is a cut; a paused show holds a wipe where it is.
#[test]
fn a_wipe_of_no_time_cuts_and_a_pause_holds_one() {
    let mut show = Show::default();
    let d = show.outputs[0].id;
    let a = text(&mut show, d, &[], Transition::Cut, 0.0, Curve::Linear);
    let b = text(&mut show, d, &[], Transition::Wipe, 0.0, Curve::Linear);
    let c = text(&mut show, d, &[], Transition::Iris, 1.0, Curve::Linear);
    let mut e = Engine::for_tests();
    fire(&mut e, &show, a);
    fire(&mut e, &show, b);
    assert_eq!(on(&e, d), vec![(b, 1.0, None)]);
    fire(&mut e, &show, c);
    e.tick(&show, 0.25);
    e.set_paused(true);
    e.tick(&show, 5.0);
    let s = on(&e, d);
    assert_eq!(s.len(), 2, "held: {s:?}");
    assert!((s[1].2.unwrap().progress - 0.25).abs() < 1e-6);
    e.set_paused(false);
    e.tick(&show, 0.8);
    assert_eq!(on(&e, d), vec![(c, 1.0, None)]);
}

/// A cue on two displays wiped over on one of them: it stays whole on both
/// while the wipe runs, then goes from that one alone and plays on, whole,
/// on the other.
#[test]
fn a_wipe_on_one_display_leaves_the_others_alone() {
    let mut show = Show::default();
    let d1 = show.outputs[0].id;
    let d2 = show.add_display();
    let a = text(&mut show, d1, &[d2], Transition::Cut, 0.0, Curve::Linear);
    let b = text(&mut show, d1, &[], Transition::Wipe, 1.0, Curve::Linear);
    let mut e = Engine::for_tests();
    fire(&mut e, &show, a);
    fire(&mut e, &show, b);
    e.tick(&show, 0.5);
    let s = on(&e, d1);
    assert_eq!((s[0].0, s[0].1), (a, 1.0), "{s:?}");
    assert!((s[1].2.unwrap().progress - 0.5).abs() < 1e-6);
    assert_eq!(on(&e, d2), vec![(a, 1.0, None)]);
    e.tick(&show, 0.51);
    assert_eq!(on(&e, d1), vec![(b, 1.0, None)]);
    assert_eq!(on(&e, d2), vec![(a, 1.0, None)]);
    assert!(!active(&e, a).unwrap().stopping, "it plays on");
}

/// In a "play in order" group, a next picture that wipes in starts that
/// long before the one ahead ends (as a crossfade does), and wipes over it.
#[test]
fn a_group_starts_its_next_picture_early_to_wipe_over_the_last() {
    let mut show = Show::default();
    let d = show.outputs[0].id;
    let mut g = show.make_cue(CueType::Group, None, show.cues.len());
    if let CueKind::Group(gc) = &mut g.kind {
        gc.mode = GroupMode::Playlist;
    }
    let group = g.id;
    show.cues.push(g);
    let first = text(&mut show, d, &[], Transition::Cut, 0.0, Curve::Linear);
    let next = text(&mut show, d, &[], Transition::Wipe, 0.5, Curve::Linear);
    for (id, end) in [(first, 1.0), (next, 1.0)] {
        let i = show.cue_index(id).unwrap();
        show.cues[i].parent = Some(group);
        show.cues[i].kind.media_mut().unwrap().end = Some(end);
    }
    let mut e = Engine::for_tests();
    fire(&mut e, &show, group);
    // The test's time, a hundredth at a time; each picture is drawn on its
    // thread before it shows, so wait (no time passing) until the next one
    // is drawn whenever it is due.
    let t0 = Instant::now();
    let mut wiped = false;
    while active(&e, first).is_some() {
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "the first never went"
        );
        e.tick(&show, 0.0);
        if e.pending.is_empty() && e.active.iter().all(|a| a.started) {
            e.tick(&show, 0.01);
        } else {
            std::thread::sleep(Duration::from_millis(2));
        }
        let s = on(&e, d);
        if let [(x, ox, None), (y, oy, Some(_))] = s.as_slice() {
            assert_eq!((*x, *y), (first, next));
            assert_eq!((*ox, *oy), (1.0, 1.0), "both whole while it wipes");
            wiped = true;
        }
    }
    assert!(wiped, "the next picture wiped over the first");
    assert!(active(&e, next).is_some());
}
