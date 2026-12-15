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
            ..Default::default()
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

/// Its sound's gain now (its level, and the wipes' share).
fn sound(a: &ActiveCue) -> f32 {
    db_to_gain(a.volume.value) * a.wipe_gain
}

/// Its content ended while a wipe was taking it off.
fn ended_under_wipe(a: &ActiveCue) -> bool {
    a.wipe_ended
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
        assert_eq!((s[0].0, s[0].1), (a, 1.0), "the old one, whole");
        let off = s[0].2.expect("the old one is wiped off");
        assert!(off.inverse && off.progress == 0.0 && off.shape == shape);
        let w = s[1].2.expect("the new one wipes");
        assert_eq!((s[1].0, s[1].1), (b, 1.0), "at its own level");
        assert_eq!((w.shape, w.progress), (shape, 0.0));
        // The look as the cue has it, on the shape's own ways.
        assert_eq!(w.soft, 0.1);
        let way = WipeLook {
            direction: WipeDirection::Close,
            soft: 0.1,
            ..Default::default()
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
            assert_eq!(s[0].1, 1.0, "what it covers keeps its level");
            let off = s[0].2.expect("wiped off by the same wipe");
            assert!(off.inverse && (off.progress - want).abs() < 1e-5);
            let old = active(&e, a).unwrap();
            assert!(old.stopping && sound(old) < 1.0, "its sound fades");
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
        if let [(x, ox, Some(xw)), (y, oy, Some(yw))] = s.as_slice()
            && xw.inverse
            && !yw.inverse
        {
            assert_eq!((*x, *y), (first, next));
            assert_eq!((*ox, *oy), (1.0, 1.0), "both whole while it wipes");
            wiped = true;
        }
    }
    assert!(wiped, "the next picture wiped over the first");
    assert!(active(&e, next).is_some());
}

/// A show of a picture `a` and a 2 s linear wipe `b` over it, both drawn,
/// `b` a quarter of the way.
fn wiping(transition: Transition) -> (Show, OutputId, CueId, CueId, Engine) {
    let mut show = Show::default();
    let d = show.outputs[0].id;
    let a = text(&mut show, d, &[], Transition::Cut, 0.0, Curve::Linear);
    let b = text(&mut show, d, &[], transition, 2.0, Curve::Linear);
    let mut e = Engine::for_tests();
    fire(&mut e, &show, a);
    fire(&mut e, &show, b);
    e.tick(&show, 0.5);
    (show, d, a, b, e)
}

/// The wiper stopped part way: what it covers goes with it (never back at
/// full and silent until the wipe's old end).
#[test]
fn what_a_wipe_covers_goes_when_the_wipe_is_stopped() {
    let (show, d, a, b, mut e) = wiping(Transition::Wipe);
    e.stop_cue(b, 0.0);
    e.tick(&show, 0.01);
    assert!(active(&e, b).is_none());
    assert!(on(&e, d).is_empty(), "{:?}", on(&e, d));
    assert!(active(&e, a).is_none(), "it went with the wipe");
}

/// The wiper faded out part way: what it covers fades with it, and both
/// are gone together.
#[test]
fn what_a_wipe_covers_fades_out_with_the_wipe() {
    let (show, d, a, b, mut e) = wiping(Transition::Iris);
    e.stop_cue(b, 1.0);
    e.tick(&show, 0.5);
    let s = on(&e, d);
    assert_eq!(s.len(), 2, "{s:?}");
    assert!((s[0].1 - 0.5).abs() < 0.02, "it fades with the wipe: {s:?}");
    assert!((s[1].1 - 0.5).abs() < 0.02, "{s:?}");
    e.tick(&show, 0.51);
    assert!(on(&e, d).is_empty(), "{:?}", on(&e, d));
    assert!(active(&e, a).is_none());
}

/// A wiper held by a control cue: its wipe stands, and what it covers
/// stands with it (its sound too), then goes on and goes at the end.
#[test]
fn what_a_wipe_covers_holds_while_the_wipe_is_held() {
    let (show, d, a, b, mut e) = wiping(Transition::Wipe);
    let level = |e: &Engine| sound(active(e, a).unwrap());
    let before = level(&e);
    e.active
        .iter_mut()
        .find(|x| x.cue_id == b)
        .unwrap()
        .freeze(false, false);
    e.tick(&show, 3.0);
    assert!((on(&e, d)[1].2.unwrap().progress - 0.25).abs() < 1e-6);
    assert_eq!(on(&e, d).len(), 2, "still under it: {:?}", on(&e, d));
    assert!((level(&e) - before).abs() < 1e-3, "its sound held too");
    e.active
        .iter_mut()
        .find(|x| x.cue_id == b)
        .unwrap()
        .unfreeze(false);
    e.tick(&show, 1.0);
    assert_eq!(on(&e, d).len(), 2);
    e.tick(&show, 0.51);
    assert_eq!(on(&e, d), vec![(b, 1.0, None)]);
}

/// A second GO part way through a wipe: what the first wipe covers goes no
/// later than the new transition ends (a wipe's end; a crossfade's, faded
/// over its time), never on the first wipe's old timer.
#[test]
fn a_second_go_mid_wipe_takes_what_the_first_covers_by_its_own_end() {
    for second in [Transition::Wipe, Transition::Crossfade] {
        let (mut show, d, a, _b, mut e) = wiping(Transition::Wipe);
        let c = text(&mut show, d, &[], second, 0.5, Curve::Linear);
        fire(&mut e, &show, c);
        if second == Transition::Crossfade {
            e.tick(&show, 0.25);
            let s = on(&e, d);
            let old = s.iter().find(|x| x.0 == a).expect("still fading");
            assert!(
                (old.1 - 0.5).abs() < 0.02,
                "{second:?}: fades with it: {s:?}"
            );
        } else {
            e.tick(&show, 0.25);
        }
        e.tick(&show, 0.26);
        assert!(active(&e, a).is_none(), "{second:?}: gone by its end");
        assert_eq!(on(&e, d).last().unwrap().0, c);
    }
}

/// A film covered by a wipe that ends before the wipe does holds its last
/// frame until the wipe is over (never black in the part not yet wiped).
#[test]
fn a_covered_film_that_ends_mid_wipe_holds_its_last_frame() {
    let Some((ff, film)) = crate::media::test_media("testsrc_10s.mp4") else {
        return;
    };
    let mut show = Show::default();
    let d = show.outputs[0].id;
    let mut c = show.make_cue(CueType::Video, Some(film), show.cues.len());
    {
        let m = c.kind.media_mut().unwrap();
        m.output = Some(d);
        m.transition = Transition::Cut;
        m.fade_in = 0.0;
        m.fade_out = 0.0;
        m.end = Some(0.6);
        m.hold_last_frame = false;
        m.volume_db = MIN_DB;
    }
    let v = c.id;
    show.cues.push(c);
    let b = text(&mut show, d, &[], Transition::Wipe, 3.0, Curve::Linear);
    let mut e = Engine::for_tests();
    e.ff = Some(ff);
    e.fire(&show, v);
    let t0 = Instant::now();
    while !on(&e, d).iter().any(|x| x.0 == v) {
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "the film never showed"
        );
        e.tick(&show, 0.0);
        std::thread::sleep(Duration::from_millis(5));
    }
    fire(&mut e, &show, b);
    // In real time (the film's decoder runs on its own): past its end and
    // up to the wipe's.
    let mut last = Instant::now();
    let mut held = false;
    loop {
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "the wipe never ended"
        );
        std::thread::sleep(Duration::from_millis(10));
        let dt = last.elapsed().as_secs_f64();
        last = Instant::now();
        e.tick(&show, dt);
        let s = on(&e, d);
        let wiping = s.iter().any(|x| x.0 == b && x.2.is_some());
        if !wiping {
            break;
        }
        assert!(
            s.iter().any(|x| x.0 == v),
            "the film went part way through the wipe: {s:?}"
        );
        let a = active(&e, v).unwrap();
        held |= a.elapsed > 0.8;
    }
    assert!(held, "the film reached its end during the wipe");
    assert!(active(&e, v).is_none(), "and went at its end");
}

/// `a` on two displays, a 1 s wipe `b` on the first and `c` on the
/// second: `c` a quarter of a second later, or on the same tick (a group
/// that starts them together). Each display lets it go when its own wipe
/// ends; it goes when both have.
#[test]
fn two_wipes_on_two_displays_each_take_it_off_their_own() {
    for together in [false, true] {
        let mut show = Show::default();
        let d1 = show.outputs[0].id;
        let d2 = show.add_display();
        let a = text(&mut show, d1, &[d2], Transition::Cut, 0.0, Curve::Linear);
        let group = together.then(|| {
            let mut g = show.make_cue(CueType::Group, None, show.cues.len());
            if let CueKind::Group(gc) = &mut g.kind {
                gc.mode = GroupMode::Timeline;
            }
            let id = g.id;
            show.cues.push(g);
            id
        });
        let b = text(&mut show, d1, &[], Transition::Wipe, 1.0, Curve::Linear);
        let c = text(&mut show, d2, &[], Transition::Iris, 1.0, Curve::Linear);
        if let Some(g) = group {
            for k in [b, c] {
                let i = show.cue_index(k).unwrap();
                show.cues[i].parent = Some(g);
            }
        }
        let mut e = Engine::for_tests();
        fire(&mut e, &show, a);
        if let Some(g) = group {
            fire(&mut e, &show, g);
        } else {
            fire(&mut e, &show, b);
            e.tick(&show, 0.25);
            fire(&mut e, &show, c);
        }
        let lag = if together { 0.0 } else { 0.25 };
        e.tick(&show, 0.5);
        for d in [d1, d2] {
            let s = on(&e, d);
            assert_eq!(s[0].0, a, "{together}: under both: {s:?}");
            assert!(s[0].2.unwrap().inverse, "{together}: wiped off {d:?}");
        }
        assert!(
            sound(active(&e, a).unwrap()) < 1.0,
            "its sound goes with them"
        );
        e.tick(&show, 1.0 - 0.5 - lag + 0.01);
        assert!(
            on(&e, d1).iter().all(|x| x.0 != a),
            "{together}: gone from the first at its wipe's end: {:?}",
            on(&e, d1)
        );
        if !together {
            assert!(
                on(&e, d2).iter().any(|x| x.0 == a),
                "still under the second"
            );
            e.tick(&show, 0.25);
        }
        assert!(
            active(&e, a).is_none(),
            "{together}: gone at the last wipe's end"
        );
    }
}

/// `a` on two displays, leaving one by a crossfade while a wipe takes it
/// off the other (in either order): its sound fades with the crossfade,
/// never cut dead.
#[test]
fn a_cue_wiped_off_one_display_and_crossfaded_off_another_fades_its_sound() {
    for wipe_first in [false, true] {
        let mut show = Show::default();
        let d1 = show.outputs[0].id;
        let d2 = show.add_display();
        let a = text(&mut show, d1, &[d2], Transition::Cut, 0.0, Curve::Linear);
        let b = text(&mut show, d1, &[], Transition::Wipe, 2.0, Curve::Linear);
        let x = text(
            &mut show,
            d2,
            &[],
            Transition::Crossfade,
            1.0,
            Curve::Linear,
        );
        let mut e = Engine::for_tests();
        fire(&mut e, &show, a);
        let order = if wipe_first { [b, x] } else { [x, b] };
        fire(&mut e, &show, order[0]);
        e.tick(&show, 0.1);
        fire(&mut e, &show, order[1]);
        e.tick(&show, 0.2);
        let old = active(&e, a).unwrap();
        let gain = sound(old);
        assert!(
            gain > 0.2 && gain < 1.0,
            "wipe first {wipe_first}: its sound fades, not cut: {gain}"
        );
        assert!(on(&e, d1).iter().any(|y| y.0 == a), "still under the wipe");
    }
}

/// An operator's fade-out of what a held wipe covers still fades it.
#[test]
fn an_operator_can_fade_out_what_a_held_wipe_covers() {
    let (show, d, a, b, mut e) = wiping(Transition::Wipe);
    e.active
        .iter_mut()
        .find(|x| x.cue_id == b)
        .unwrap()
        .freeze(false, false);
    e.stop_cue(a, 1.0);
    e.tick(&show, 0.5);
    let s = on(&e, d);
    let old = s.iter().find(|x| x.0 == a).expect("fading");
    assert!(old.1 < 0.9, "the operator's fade: {s:?}");
    e.tick(&show, 0.6);
    let s = on(&e, d);
    assert!(
        s.iter().find(|x| x.0 == a).is_none_or(|x| x.1 < 0.01),
        "{s:?}"
    );
}

/// A chain of wipes: `a` covered by `b`, `b` by `c`, and `c` faded out:
/// `a` fades with it, never left at full to pop.
#[test]
fn a_fade_out_down_a_chain_of_wipes_fades_what_is_under() {
    let (mut show, d, a, b, mut e) = wiping(Transition::Wipe);
    let c = text(&mut show, d, &[], Transition::Wipe, 4.0, Curve::Linear);
    fire(&mut e, &show, c);
    e.tick(&show, 0.1);
    e.stop_cue(c, 1.0);
    e.tick(&show, 0.5);
    let s = on(&e, d);
    for id in [a, b] {
        let x = s.iter().find(|x| x.0 == id).expect("still under it");
        assert!((x.1 - 0.5).abs() < 0.03, "{id:?} fades with it: {s:?}");
    }
}

/// A wiping cue held at its level (a ramp that doesn't go down: a dip's or
/// a display leaving's) is not fading: what it covers keeps its level.
#[test]
fn a_wipe_held_at_its_level_is_not_a_fade() {
    let mut show = Show::default();
    let d1 = show.outputs[0].id;
    let d2 = show.add_display();
    let a = text(&mut show, d1, &[d2], Transition::Cut, 0.0, Curve::Linear);
    let b = text(&mut show, d1, &[], Transition::Wipe, 2.0, Curve::Linear);
    let mut e = Engine::for_tests();
    fire(&mut e, &show, a);
    fire(&mut e, &show, b);
    e.tick(&show, 0.2);
    {
        let w = e.active.iter_mut().find(|x| x.cue_id == b).unwrap();
        let v = w.opacity.value;
        w.opacity.ramp_to(v, 1.0, Curve::Linear);
        w.stopping = true;
    }
    for _ in 0..3 {
        e.tick(&show, 0.25);
        let s = on(&e, d1);
        let x = s.iter().find(|x| x.0 == a).expect("under the wipe");
        assert_eq!(x.1, 1.0, "{s:?}");
    }
}

/// A film covered by a wipe that is already fading itself out before its
/// end, and ends during the wipe: held, not dropped.
#[test]
fn a_covered_film_fading_out_by_itself_is_held_till_the_wipe_ends() {
    let Some((ff, film)) = crate::media::test_media("testsrc_10s.mp4") else {
        return;
    };
    let mut show = Show::default();
    let d = show.outputs[0].id;
    let mut c = show.make_cue(CueType::Video, Some(film), show.cues.len());
    {
        let m = c.kind.media_mut().unwrap();
        m.output = Some(d);
        m.transition = Transition::Cut;
        m.fade_in = 0.0;
        m.fade_out = 0.6;
        m.end = Some(1.0);
        m.volume_db = MIN_DB;
    }
    let v = c.id;
    show.cues.push(c);
    let b = text(&mut show, d, &[], Transition::Wipe, 3.0, Curve::Linear);
    let mut e = Engine::for_tests();
    e.ff = Some(ff);
    e.fire(&show, v);
    let t0 = Instant::now();
    let mut last = Instant::now();
    let mut step = |e: &mut Engine| {
        std::thread::sleep(Duration::from_millis(10));
        let dt = last.elapsed().as_secs_f64();
        last = Instant::now();
        e.tick(&show, dt);
    };
    // Till it fades itself out.
    while !active(&e, v).is_some_and(|a| a.auto_faded) {
        assert!(t0.elapsed() < Duration::from_secs(20), "it never faded out");
        step(&mut e);
    }
    fire(&mut e, &show, b);
    let mut ended = false;
    while on(&e, d).iter().any(|x| x.0 == b && x.2.is_some()) {
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "the wipe never ended"
        );
        assert!(
            active(&e, v).is_some(),
            "the film was dropped part way through the wipe"
        );
        ended |= active(&e, v).is_some_and(ended_under_wipe);
        step(&mut e);
    }
    assert!(ended, "the film ended during the wipe");
    assert!(active(&e, v).is_none(), "and went at its end");
}

/// A film on two displays, wiped off one of them, that ends part way
/// through the wipe: held till the wipe ends, then gone from the other
/// display too (never left frozen there).
#[test]
fn a_film_on_two_displays_that_ends_under_a_wipe_on_one_goes_at_its_end() {
    let Some((ff, film)) = crate::media::test_media("testsrc_10s.mp4") else {
        return;
    };
    let mut show = Show::default();
    let d1 = show.outputs[0].id;
    let d2 = show.add_display();
    let mut c = show.make_cue(CueType::Video, Some(film), show.cues.len());
    {
        let m = c.kind.media_mut().unwrap();
        m.output = Some(d1);
        m.also_on = vec![d2];
        m.transition = Transition::Cut;
        m.fade_in = 0.0;
        m.fade_out = 0.0;
        m.end = Some(0.6);
        m.volume_db = MIN_DB;
    }
    let v = c.id;
    show.cues.push(c);
    let b = text(&mut show, d1, &[], Transition::Wipe, 2.0, Curve::Linear);
    let mut e = Engine::for_tests();
    e.ff = Some(ff);
    e.fire(&show, v);
    let t0 = Instant::now();
    let mut last = Instant::now();
    let mut step = |e: &mut Engine| {
        std::thread::sleep(Duration::from_millis(10));
        let dt = last.elapsed().as_secs_f64();
        last = Instant::now();
        e.tick(&show, dt);
    };
    while !on(&e, d2).iter().any(|x| x.0 == v) {
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "the film never showed"
        );
        step(&mut e);
    }
    fire(&mut e, &show, b);
    let mut ended = false;
    while on(&e, d1).iter().any(|x| x.0 == b && x.2.is_some()) {
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "the wipe never ended"
        );
        ended |= active(&e, v).is_some_and(ended_under_wipe);
        step(&mut e);
    }
    assert!(ended, "the film ended during the wipe");
    step(&mut e);
    assert!(
        on(&e, d2).iter().all(|x| x.0 != v),
        "gone from the other display too: {:?}",
        on(&e, d2)
    );
    assert!(active(&e, v).is_none());
}

/// `a` covered by `b`, and `b` by a long wipe `c`; `b` faded out to stop:
/// `a` fades with it to nothing and stays there (never back to full when
/// `b`'s fade is over and it waits, at nothing, under `c`).
#[test]
fn what_a_faded_wipe_covers_stays_faded_after_the_fade() {
    let (mut show, d, a, b, mut e) = wiping(Transition::Wipe);
    let c = text(&mut show, d, &[], Transition::Wipe, 4.0, Curve::Linear);
    fire(&mut e, &show, c);
    e.stop_cue(b, 0.5);
    e.tick(&show, 0.25);
    e.tick(&show, 0.35);
    for _ in 0..3 {
        e.tick(&show, 0.1);
        let s = on(&e, d);
        if let Some(x) = s.iter().find(|x| x.0 == a) {
            assert!(x.1 < 0.01, "back up after the fade: {s:?}");
        }
    }
}

/// A second fade-out of a wiping cue part way through its first (Esc
/// again): what it covers keeps to the wiping cue's level, never jumping
/// back up to the share of the second fade's start.
#[test]
fn a_second_fade_out_of_a_wipe_doesnt_brighten_what_it_covers() {
    let (show, d, a, b, mut e) = wiping(Transition::Wipe);
    let fade = |e: &mut Engine| {
        e.active
            .iter_mut()
            .find(|x| x.cue_id == b)
            .unwrap()
            .fade_out_and_stop(1.0, Curve::Linear);
    };
    fade(&mut e);
    e.tick(&show, 0.5);
    fade(&mut e);
    e.tick(&show, 0.1);
    let s = on(&e, d);
    let (x, y) = (
        s.iter().find(|x| x.0 == a).unwrap().1,
        s.iter().find(|x| x.0 == b).unwrap().1,
    );
    assert!((x - y).abs() < 0.01 && x < 0.5, "it follows: {s:?}");
}

/// Stop all with a fade: what a wipe covers fades by its own fade, not by
/// its own times the wiping cue's (never twice as fast).
#[test]
fn stop_all_with_a_fade_fades_what_a_wipe_covers_once() {
    let (show, d, a, b, mut e) = wiping(Transition::Wipe);
    e.stop_all(1.0);
    e.tick(&show, 0.5);
    let s = on(&e, d);
    let want = Curve::SCurve.value(1.0, 0.0, 0.5, false);
    for id in [a, b] {
        let x = s.iter().find(|x| x.0 == id).unwrap();
        assert!((x.1 - want).abs() < 0.02, "{id:?} at {want}: {s:?}");
    }
}

/// A wiping cue on two displays crossfaded off the one it wipes on: what
/// it covers there fades with it, and goes when it has left.
#[test]
fn what_a_wipe_covers_goes_with_the_wiping_cue_off_its_display() {
    let mut show = Show::default();
    let d1 = show.outputs[0].id;
    let d2 = show.add_display();
    let a = text(&mut show, d1, &[], Transition::Cut, 0.0, Curve::Linear);
    let b = text(&mut show, d1, &[d2], Transition::Wipe, 4.0, Curve::Linear);
    let x = text(
        &mut show,
        d1,
        &[],
        Transition::Crossfade,
        1.0,
        Curve::Linear,
    );
    let mut e = Engine::for_tests();
    fire(&mut e, &show, a);
    fire(&mut e, &show, b);
    e.tick(&show, 0.5);
    fire(&mut e, &show, x);
    e.tick(&show, 0.5);
    let s = on(&e, d1);
    let old = s.iter().find(|y| y.0 == a).expect("still there");
    assert!((old.1 - 0.5).abs() < 0.03, "fades with it: {s:?}");
    e.tick(&show, 0.51);
    assert!(active(&e, a).is_none(), "{:?}", on(&e, d1));
    assert!(on(&e, d2).iter().any(|y| y.0 == b), "it plays on the other");
}
