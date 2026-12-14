//! Played marks (`Engine::has_played`): set as a cue starts, however it is
//! started; cleared by `clear_played` (the primary's on a show network) and by
//! another show; put aside while a test show runs. Wait cues on ticks the
//! test owns.

use super::*;
use crate::net::play::Command;

fn wait_cue(show: &mut Show, secs: f64) -> CueId {
    let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
    if let CueKind::Wait(w) = &mut c.kind {
        w.duration = secs;
    }
    let id = c.id;
    show.cues.push(c);
    id
}

#[test]
fn a_cue_is_marked_played_when_it_starts_and_the_marks_clear() {
    let mut show = Show::default();
    let a = wait_cue(&mut show, 1.0);
    let b = wait_cue(&mut show, 1.0);
    let c = wait_cue(&mut show, 1.0);
    show.cues[1].pre_wait = 0.5;
    show.cues[2].armed = false;
    let mut e = Engine::for_tests();
    assert!(!e.has_played(a) && e.played_count() == 0);
    e.fire(&show, a);
    assert!(e.has_played(a), "started: played");
    // In its pre-wait it hasn't played yet; once it starts it has.
    e.fire(&show, b);
    e.tick(&show, 0.1);
    assert!(!e.has_played(b), "still waiting");
    e.tick(&show, 0.5);
    assert!(e.has_played(b), "its pre-wait over");
    // A disarmed cue is not played.
    e.fire(&show, c);
    assert!(!e.has_played(c));
    // Still marked once it has ended.
    for _ in 0..30 {
        e.tick(&show, 0.1);
    }
    assert!(!matches!(e.status(a), CueStatus::Playing { .. }));
    assert!(e.has_played(a) && e.has_played(b));
    e.clear_played();
    assert!(!e.has_played(a) && !e.has_played(b) && e.played_count() == 0);
    // GO marks the cue it starts too.
    e.playhead = Some(a);
    e.go(&show);
    assert!(e.has_played(a));
    // Another show opened: nothing of it has played.
    e.stop_all(0.0);
    e.show_opened();
    assert_eq!(e.played_count(), 0);
}

#[test]
fn a_groups_children_are_marked_and_a_cue_gone_from_the_show_is_forgotten() {
    let mut show = Show::default();
    let mut g = show.make_cue(CueType::Group, None, 0);
    if let CueKind::Group(gc) = &mut g.kind {
        gc.mode = GroupMode::Timeline;
    }
    let gid = g.id;
    show.cues.push(g);
    let kid = wait_cue(&mut show, 1.0);
    show.cues[1].parent = Some(gid);
    let mut e = Engine::for_tests();
    e.fire(&show, gid);
    e.tick(&show, 0.05);
    assert!(e.has_played(gid) && e.has_played(kid));
    e.stop_all(0.0);
    show.cues.remove(1);
    e.sync_lists(&show);
    assert!(e.has_played(gid) && !e.has_played(kid));
}

#[test]
fn a_test_shows_cues_leave_no_marks_on_the_show() {
    let mut show = Show::default();
    let a = wait_cue(&mut show, 1.0);
    let mut e = Engine::for_tests();
    e.fire(&show, a);
    // Test Mode puts the lists aside, plays its own show, then puts them back
    // after `show_opened` (as `UiState::end_test` does).
    let kept = e.take_list_state();
    assert_eq!(e.played_count(), 0, "the test starts with none");
    let mut test = Show::default();
    let t = wait_cue(&mut test, 1.0);
    e.fire(&test, t);
    assert!(e.has_played(t));
    e.stop_all(0.0);
    e.show_opened();
    e.restore_list_state(kept);
    assert!(e.has_played(a));
    assert_eq!(e.played_count(), 1, "the test's cue left nothing");
}

#[test]
fn on_a_show_network_clearing_the_marks_is_the_primarys_and_reaches_every_computer() {
    let mut show = Show::default();
    let a = wait_cue(&mut show, 1.0);
    // The primary: the clear is caught as a command, done when it comes back.
    let mut primary = Engine::for_tests();
    primary.fire(&show, a);
    primary.net_set_mode(NetMode::Primary);
    primary.clear_played();
    assert!(primary.has_played(a), "not yet: sent first");
    let sent = primary.net_take();
    assert_eq!(sent, vec![Command::ClearPlayed]);
    primary.net_apply(&show, &sent[0], 0.0);
    assert!(!primary.has_played(a));
    // A follower: its own clear is left to the primary; the primary's is done.
    let mut follower = Engine::for_tests();
    follower.fire(&show, a);
    follower.net_set_mode(NetMode::Follower);
    follower.clear_played();
    assert!(
        follower.has_played(a),
        "an input on a follower is the primary's"
    );
    follower.net_apply(&show, &Command::ClearPlayed, 0.0);
    assert!(!follower.has_played(a));
    // Sent as its name; an older NewQ reads it as a command it doesn't know.
    let json = serde_json::to_string(&Command::ClearPlayed).unwrap();
    assert_eq!(json, r#"{"do":"clear_played"}"#);
    let back: Command = serde_json::from_str(r#"{"do":"clear_played_later"}"#).unwrap();
    assert_eq!(back, Command::Unknown);
}

#[test]
fn a_parked_timelines_clips_are_not_played_and_a_running_ones_are() {
    let (show, list, _) = crate::remote::fixtures::show();
    let key = crate::timeline::TimelineKey::List(list);
    let first = show.cues.iter().find(|c| c.list == list).unwrap().id;
    let mut e = Engine::for_tests();
    // Scrubbed while stopped, its picture up: shown, held, not played.
    e.timeline_seek(&show, key, 1.0, true);
    for _ in 0..3 {
        e.tick(&show, 0.05);
    }
    assert!(
        e.active.iter().any(|a| a.cue_id == first),
        "the clip is up, held"
    );
    assert!(!e.has_played(first), "parked: not played");
    // Run from the top (on another engine: a parked clip is let go only
    // once its picture is ready, which a text isn't here): played.
    let mut e = Engine::for_tests();
    e.timeline_run(&show, key);
    for _ in 0..3 {
        e.tick(&show, 0.05);
    }
    assert!(e.has_played(first));
}

#[test]
fn a_cue_that_cannot_start_is_not_marked() {
    let mut show = Show::default();
    let c = show.make_cue(
        CueType::Video,
        Some(std::path::PathBuf::from("/no/such/folder/missing.mp4")),
        0,
    );
    let id = c.id;
    show.cues.push(c);
    let mut e = Engine::for_tests();
    e.playhead = Some(id);
    e.go(&show);
    for _ in 0..5 {
        e.tick(&show, 0.05);
    }
    assert!(
        !e.active.iter().any(|a| a.cue_id == id && !a.stopping),
        "it didn't play"
    );
    assert!(!e.has_played(id), "a missing file: no played mark");
}

#[test]
fn a_scrubbed_group_timeline_is_not_marked_until_it_runs() {
    let (show, _, group) = crate::remote::fixtures::show();
    let key = crate::timeline::TimelineKey::Group(group);
    let clip = show
        .cues
        .iter()
        .find(|c| c.parent == Some(group))
        .unwrap()
        .id;
    let mut e = Engine::for_tests();
    e.timeline_seek(&show, key, 0.5, true);
    for _ in 0..3 {
        e.tick(&show, 0.05);
    }
    assert!(
        e.active.iter().any(|a| a.cue_id == group),
        "the group is open for the seek"
    );
    assert!(!e.has_played(group), "scrubbed: the group isn't played");
    assert!(!e.has_played(clip), "nor its clip");
    // Fired, it runs: played.
    let mut e = Engine::for_tests();
    e.fire(&show, group);
    for _ in 0..3 {
        e.tick(&show, 0.05);
    }
    assert!(e.has_played(group) && e.has_played(clip));
}

#[test]
fn clearing_the_marks_clears_a_cue_still_playing_until_it_starts_again() {
    let mut show = Show::default();
    let a = wait_cue(&mut show, 600.0);
    let mut e = Engine::for_tests();
    e.fire(&show, a);
    e.tick(&show, 0.1);
    assert!(e.has_played(a));
    e.clear_played();
    for _ in 0..5 {
        e.tick(&show, 0.1);
    }
    assert!(
        matches!(e.status(a), CueStatus::Playing { .. }),
        "still playing"
    );
    assert!(
        !e.has_played(a),
        "cleared, and not marked again while it plays on"
    );
    e.stop_all(0.0);
    e.fire(&show, a);
    assert!(e.has_played(a), "started again: marked");
}
