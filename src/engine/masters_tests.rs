//! The override masters in the engine: a real tone on the test's sound card
//! (`ManualMix`) pulled down, muted and brought back over `masters::RAMP`
//! on the test's clock; a cue started under a muted master silent from its
//! first buffer; the masters gliding while the show is paused; the show
//! itself never changed.

use super::*;
use crate::masters::{Master, RAMP};
use crate::media::audio::{AudioOut, ManualMix};

/// What the app does each pass: the masters glide by this computer's own
/// time, then the engine ticks.
fn glide_tick(e: &mut Engine, show: &Show, dt: f64) {
    e.masters_glide(dt);
    e.tick(show, dt);
}

/// A looping tone on the show's one audio output, playing on the card.
fn tone() -> Option<(Show, Engine, ManualMix, CueId)> {
    let (ff, file) = crate::media::test_media("tone_5s.wav")?;
    let mut show = Show::default();
    show.audio_outputs.clear();
    show.add_audio_output();
    let mut c = show.make_cue(CueType::Audio, Some(file), 0);
    let id = c.id;
    if let Some(m) = c.kind.media_mut() {
        m.loop_media = true;
        m.fade_in = 0.0;
    }
    show.cues.push(c);
    let (mut audio, card) = AudioOut::with_manual_device();
    audio.sync(&show.audio_outputs);
    let mut e = Engine::for_tests();
    e.ff = Some(ff);
    e.audio = audio;
    glide_tick(&mut e, &show, 0.0);
    Some((show, e, card, id))
}

/// Get `id` ready (decoded well ahead, so the card never waits), then fire it.
fn start(show: &Show, e: &mut Engine, id: CueId) {
    e.load_ahead(show, id);
    let began = std::time::Instant::now();
    while e.prepared.is_empty() {
        assert!(began.elapsed().as_secs() < 30, "never got ready");
        std::thread::sleep(std::time::Duration::from_millis(10));
        glide_tick(e, show, 0.0);
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    e.fire(show, id);
    glide_tick(e, show, 0.0);
}

/// The loudest sample of the next `n` 10 ms buffers, the engine ticked 10 ms
/// before each.
fn peaks(show: &Show, e: &mut Engine, card: &mut ManualMix, n: usize) -> Vec<f32> {
    (0..n)
        .map(|_| {
            glide_tick(e, show, 0.01);
            card.mix(480);
            card.channel(0).iter().fold(0.0f32, |m, s| m.max(s.abs()))
        })
        .collect()
}

#[test]
fn a_sound_master_pulls_a_playing_cue_down_and_mute_glides_to_silence() {
    let Some((show, mut e, mut card, id)) = tone() else {
        return;
    };
    let shown = serde_json::to_string(&show).unwrap();
    start(&show, &mut e, id);
    let full = peaks(&show, &mut e, &mut card, 20);
    let full = full[10..].iter().copied().fold(0.0f32, f32::max);
    assert!(full > 0.02, "the tone plays: {full}");
    // -20 dB on the sound master: a tenth, after the ramp, gliding there.
    assert!(e.set_master(Master::Sound, Some(-20.0), None));
    let down = peaks(&show, &mut e, &mut card, 40);
    let ramp = (RAMP / 0.01).round() as usize;
    for w in down[..ramp + 2].windows(2) {
        assert!(w[1] <= w[0] + full * 0.05, "it glides down: {down:?}");
    }
    let tenth = down[ramp + 5..].iter().copied().fold(0.0f32, f32::max);
    assert!(
        (tenth / full - 0.1).abs() < 0.02,
        "{tenth} is a tenth of {full}"
    );
    assert!(down[1] > tenth * 2.0, "not at once: {down:?}");
    // The audio output's mute on top: silence, after its glide.
    let out = show.audio_outputs[0].id;
    e.set_master(Master::Output(out), None, Some(true));
    let muted = peaks(&show, &mut e, &mut card, 40);
    assert!(muted[ramp + 5..].iter().all(|p| *p < 1e-4), "{muted:?}");
    // Both put back: full again.
    e.reset_master(Master::Output(out));
    e.reset_master(Master::Sound);
    let back = peaks(&show, &mut e, &mut card, 40);
    let back = back[ramp + 5..].iter().copied().fold(0.0f32, f32::max);
    assert!((back / full - 1.0).abs() < 0.02, "{back} vs {full}");
    // The cue's own level and the show are as they were.
    assert_eq!(serde_json::to_string(&show).unwrap(), shown);
}

#[test]
fn a_cue_started_under_a_muted_master_is_silent_from_its_first_buffer() {
    let Some((show, mut e, mut card, id)) = tone() else {
        return;
    };
    e.set_master(Master::Sound, None, Some(true));
    glide_tick(&mut e, &show, 1.0);
    start(&show, &mut e, id);
    let p = peaks(&show, &mut e, &mut card, 20);
    assert!(p.iter().all(|p| *p < 1e-4), "{p:?}");
}

#[test]
fn masters_glide_while_the_show_is_paused_and_a_follower_takes_them_only_from_its_primary() {
    let show = Show::default();
    let main = show.outputs[0].id;
    let mut e = Engine::for_tests();
    e.set_paused(true);
    e.set_master(Master::Display(main), None, Some(true));
    assert!(e.masters_moving());
    for _ in 0..30 {
        glide_tick(&mut e, &show, 0.01);
    }
    assert_eq!(e.display_master(main, main), 0.0);
    // Where it ended is drawn (asked once after the glides), then still.
    assert!(e.masters_moving());
    glide_tick(&mut e, &show, 0.01);
    assert!(!e.masters_moving());
    // A follower can't move one itself; it takes the primary's.
    let mut f = Engine::for_tests();
    f.net_set_mode(NetMode::Follower);
    assert!(!f.set_master(Master::Picture, Some(0.2), None));
    assert!(!f.reset_master(Master::Picture));
    f.masters_follow(&e.masters_now());
    assert!(f.master(Master::Display(main)).off);
    // A show opened: every master back to normal at once.
    e.masters_reset();
    assert!(e.masters_away().is_empty());
    assert_eq!(e.display_master(main, main), 1.0);
}

/// The heartbeat carries the masters only while one is away from normal; an
/// older NewQ's heartbeat (none) puts them all back on a follower.
#[test]
fn the_heartbeat_carries_the_masters_and_is_as_before_without_them() {
    let show = Show::default();
    let mut e = Engine::for_tests();
    e.net_set_mode(NetMode::Primary);
    let json = serde_json::to_string(&e.net_state(1.0)).unwrap();
    assert!(!json.contains("masters"), "{json}");
    e.set_master(Master::Sound, Some(-6.0), None);
    glide_tick(&mut e, &show, 1.0);
    let s = e.net_state(2.0);
    assert_eq!(s.masters.len(), 1);
    let back: crate::net::play::PlayState =
        serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
}

/// The usual order in a show: the next cue is got ready at normal, the
/// operator mutes, then GO. Its first buffers are silent all the same.
#[test]
fn a_cue_got_ready_before_the_mute_is_silent_from_its_first_buffer() {
    let Some((show, mut e, mut card, id)) = tone() else {
        return;
    };
    e.load_ahead(&show, id);
    let began = std::time::Instant::now();
    while e.prepared.is_empty() {
        assert!(began.elapsed().as_secs() < 30, "never got ready");
        std::thread::sleep(std::time::Duration::from_millis(10));
        glide_tick(&mut e, &show, 0.0);
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    e.set_master(Master::Sound, None, Some(true));
    for _ in 0..40 {
        glide_tick(&mut e, &show, 0.01);
    }
    e.fire(&show, id);
    glide_tick(&mut e, &show, 0.0);
    let p = peaks(&show, &mut e, &mut card, 20);
    assert!(p.iter().all(|p| *p < 1e-4), "{p:?}");
}

/// A voice is given its gain (the masters' with it) before it is let go:
/// a device callback in between would otherwise play a buffer at the gain
/// it was made with (fired at normal, muted while its sound got ready).
#[test]
fn a_voice_is_let_go_at_its_gain_with_the_masters() {
    let Some((show, mut e, _card, id)) = tone() else {
        return;
    };
    e.fire(&show, id);
    // Its sound made (at full) at the first tick, then decoded, not yet let
    // go (a tick lets a sound go once it is ready).
    let began = std::time::Instant::now();
    while !e
        .active
        .iter()
        .any(|a| a.cue_id == id && a.voice().is_some())
    {
        assert!(began.elapsed().as_secs() < 30, "never made");
        glide_tick(&mut e, &show, 0.0);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let made = e.active.iter().find(|a| a.cue_id == id).unwrap();
    assert!(!made.started, "made, not let go yet");
    std::thread::sleep(std::time::Duration::from_millis(800));
    e.set_master(Master::Sound, None, Some(true));
    let began = std::time::Instant::now();
    let at = loop {
        // (The first tick takes the mute's whole glide.)
        glide_tick(&mut e, &show, 1.0);
        let a = e.active.iter().find(|a| a.cue_id == id).expect("playing");
        if let Some(g) = a.voice().and_then(|v| v.gain_at_start()) {
            break g;
        }
        assert!(began.elapsed().as_secs() < 30, "never let go");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert_eq!(at, 0.0);
}

/// A follower's shared time put right (forwards or back) never moves a
/// master: it glides by this computer's own time alone (R21), so a blackout
/// neither jumps nor stands still.
#[test]
fn a_masters_glide_keeps_to_this_computers_own_time_not_the_shared_clock() {
    let show = Show::default();
    let main = show.outputs[0].id;
    let mut e = Engine::for_tests();
    e.net_set_mode(NetMode::Follower);
    e.tick_shared(&show, 100.0);
    e.masters_follow(&[crate::masters::MasterNow {
        master: Master::Display(main),
        fader: crate::masters::Fader {
            level: 1.0,
            off: true,
        },
    }]);
    // The shared clock jumps 5 s on: no jump to black.
    e.tick_shared(&show, 105.0);
    assert_eq!(e.display_master(main, main), 1.0);
    // Put back by a second, ticked on by its own time: it glides all the same.
    let mut last = 1.0;
    for k in 0..30 {
        e.masters_glide(0.01);
        e.tick_shared(&show, 104.0 + f64::from(k) * 0.001);
        let now = e.display_master(main, main);
        assert!(
            now <= last && last - now <= 0.01 / RAMP as f32 + 1e-4,
            "{last} -> {now}"
        );
        last = now;
    }
    assert_eq!(last, 0.0);
}
