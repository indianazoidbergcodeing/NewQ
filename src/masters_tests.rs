use super::*;

fn show_with(displays: &[u64], outputs: &[u64]) -> Show {
    let mut show = Show::default();
    let first = show
        .outputs
        .first()
        .cloned()
        .expect("a new show has a display");
    show.outputs = displays
        .iter()
        .map(|id| {
            let mut o = first.clone();
            o.id = OutputId(*id);
            o.name = format!("Display {id}");
            o
        })
        .collect();
    show.audio_outputs.clear();
    for id in outputs {
        let new = show.add_audio_output();
        let o = show.audio_outputs.iter_mut().find(|o| o.id == new).unwrap();
        o.id = AudioOutputId(*id);
        o.name = format!("Out {id}");
    }
    show
}

/// Ticks of `dt` until `secs` have passed, the multiplier after each.
fn run(m: &mut Masters, show: &Show, which: Master, secs: f64, dt: f64) -> Vec<f32> {
    let mut v = Vec::new();
    let mut t = 0.0;
    while t < secs - 1e-9 {
        m.tick(show, dt);
        t += dt;
        v.push(m.now(which));
    }
    v
}

#[test]
fn a_change_glides_there_over_the_ramp_and_never_jumps() {
    let show = show_with(&[1], &[1]);
    let mut m = Masters::default();
    assert_eq!(m.now(Master::Picture), 1.0);
    assert!(m.set(Master::Picture, Some(0.0), None));
    // The setting is the new one at once; the picture glides.
    assert_eq!(m.fader(Master::Picture).level, 0.0);
    assert_eq!(m.now(Master::Picture), 1.0);
    let dt = 1.0 / 100.0;
    let steps = run(&mut m, &show, Master::Picture, RAMP + 0.05, dt);
    let mut last = 1.0;
    for v in &steps {
        // A straight glide: each tick at most its share of the way.
        assert!(last - v <= (dt / RAMP) as f32 + 1e-4, "{last} -> {v}");
        assert!(*v <= last);
        last = *v;
    }
    assert_eq!(m.now(Master::Picture), 0.0);
    // Half way through, half way there.
    let mut h = Masters::default();
    h.set(Master::Picture, Some(0.0), None);
    h.tick(&show, RAMP / 2.0);
    assert!((h.now(Master::Picture) - 0.5).abs() < 1e-4);
    assert!(h.moving());
}

#[test]
fn a_change_mid_glide_sets_off_from_where_it_is() {
    let show = show_with(&[1], &[]);
    let mut m = Masters::default();
    m.set(Master::Display(OutputId(1)), Some(0.0), None);
    m.tick(&show, RAMP / 2.0);
    let mid = m.now(Master::Display(OutputId(1)));
    m.set(Master::Display(OutputId(1)), Some(1.0), None);
    assert_eq!(m.now(Master::Display(OutputId(1))), mid);
    m.tick(&show, RAMP / 2.0);
    let v = m.now(Master::Display(OutputId(1)));
    assert!(v > mid && v < 1.0, "{mid} -> {v}");
    m.tick(&show, RAMP);
    assert_eq!(m.now(Master::Display(OutputId(1))), 1.0);
    // At normal and still: let go, and nothing more moves.
    m.tick(&show, 0.01);
    assert!(!m.moving());
    assert!(m.away().is_empty());
}

#[test]
fn sound_masters_multiply_in_gain_and_mute_glides_to_silence() {
    let show = show_with(&[], &[1, 2]);
    let mut m = Masters::default();
    m.set(Master::Sound, Some(-6.0), None);
    m.set(Master::Output(AudioOutputId(2)), None, Some(true));
    m.tick(&show, RAMP);
    let half = db_to_gain(-6.0);
    assert!((m.sound_gain(Some(AudioOutputId(1))) - half).abs() < 1e-5);
    assert!((m.sound_gain(None) - half).abs() < 1e-5);
    assert_eq!(m.sound_gain(Some(AudioOutputId(2))), 0.0);
    // Unmuted, it comes back to where its level is.
    m.set(Master::Output(AudioOutputId(2)), None, Some(false));
    m.tick(&show, RAMP / 2.0);
    let g = m.sound_gain(Some(AudioOutputId(2)));
    assert!(g > 0.0 && g < half, "{g}");
    m.tick(&show, RAMP);
    assert!((m.sound_gain(Some(AudioOutputId(2))) - half).abs() < 1e-5);
}

#[test]
fn a_displays_brightness_takes_the_picture_master_and_its_pictures_own() {
    let show = show_with(&[1, 2], &[]);
    let (main, part) = (OutputId(1), OutputId(2));
    let mut m = Masters::default();
    m.set(Master::Picture, Some(0.5), None);
    m.set(Master::Display(main), Some(0.5), None);
    m.tick(&show, RAMP);
    assert!((m.picture_level(main, main) - 0.25).abs() < 1e-6);
    // A sub display of Main: dimmed with it.
    assert!((m.picture_level(part, main) - 0.25).abs() < 1e-6);
    // Black wins whatever the level.
    m.set(Master::Display(part), None, Some(true));
    m.tick(&show, RAMP);
    assert_eq!(m.picture_level(part, main), 0.0);
    assert!((m.picture_level(main, main) - 0.25).abs() < 1e-6);
}

#[test]
fn levels_are_kept_within_their_limits_and_nan_changes_nothing() {
    let mut m = Masters::default();
    assert!(m.set(Master::Sound, Some(99.0), None));
    assert_eq!(m.fader(Master::Sound).level, MOST_DB);
    assert!(m.set(Master::Sound, Some(-500.0), None));
    assert_eq!(m.fader(Master::Sound).level, LEAST_DB);
    assert!(!m.set(Master::Sound, Some(f32::NAN), None));
    assert!(m.set(Master::Picture, Some(0.5), None));
    assert!(m.set(Master::Picture, Some(7.0), None));
    assert_eq!(m.fader(Master::Picture).level, 1.0);
    // Back where it was: nothing changed, so nothing is sent.
    let mark = m.mark();
    assert!(!m.set(Master::Picture, Some(1.0), Some(false)));
    assert_eq!(m.mark(), mark);
}

#[test]
fn a_display_or_output_gone_from_the_show_lets_its_master_go() {
    let mut m = Masters::default();
    m.set(Master::Display(OutputId(9)), Some(0.2), None);
    m.set(Master::Output(AudioOutputId(9)), None, Some(true));
    let mark = m.mark();
    m.tick(&show_with(&[1], &[1]), 0.01);
    assert!(m.away().is_empty());
    assert!(m.mark() > mark, "the followers are told");
}

#[test]
fn following_a_primary_sets_what_it_lists_and_puts_back_the_rest() {
    let show = show_with(&[1], &[1]);
    let mut m = Masters::default();
    m.set(Master::Picture, Some(0.3), None);
    m.set(Master::Sound, None, Some(true));
    m.follow(&[MasterNow {
        master: Master::Display(OutputId(1)),
        fader: Fader {
            level: 0.0,
            off: true,
        },
    }]);
    assert_eq!(m.fader(Master::Picture), Master::Picture.normal());
    assert_eq!(m.fader(Master::Sound), Master::Sound.normal());
    assert!(m.fader(Master::Display(OutputId(1))).off);
    m.tick(&show, RAMP);
    assert_eq!(m.away().len(), 1);
}

#[test]
fn the_wire_form_is_small_and_a_later_kind_is_left_out() {
    let n = MasterNow {
        master: Master::Output(AudioOutputId(3)),
        fader: Fader {
            level: -12.0,
            off: false,
        },
    };
    let s = serde_json::to_string(&n).unwrap();
    assert_eq!(s, r#"{"master":{"Output":3},"level":-12.0}"#);
    assert_eq!(serde_json::from_str::<MasterNow>(&s).unwrap(), n);
    #[derive(serde::Deserialize)]
    struct List {
        #[serde(deserialize_with = "crate::show::compat::lenient_vec")]
        v: Vec<MasterNow>,
    }
    let l: List = serde_json::from_str(
        r#"{"v":[{"master":"Sound","level":-3},{"master":{"Lights":1},"level":0.5},{"master":"Picture","level":0.5,"off":true,"later":1}]}"#,
    )
    .unwrap();
    assert_eq!(l.v.len(), 2);
    assert!(l.v[1].fader.off);
}

#[test]
fn the_warning_names_what_is_away_and_is_none_at_normal() {
    let show = show_with(&[1], &[1]);
    let mut m = Masters::default();
    assert_eq!(warning(&show, &m.away(), "Window ▸ Overrides"), None);
    m.set(Master::Sound, Some(-12.0), None);
    let (short, full) = warning(&show, &m.away(), "Window ▸ Overrides").unwrap();
    assert_eq!(short, "Overrides: Sound -12.0 dB");
    assert!(full.contains("Window ▸ Overrides"), "{full}");
    m.set(Master::Display(OutputId(1)), None, Some(true));
    let (short, full) = warning(&show, &m.away(), "x").unwrap();
    assert_eq!(short, "Overrides: 2 masters not at normal");
    assert!(full.contains("Display 1 black"), "{full}");
    // The warning follows the setting, not the glide: put back, it goes at
    // once though the sound is still coming up.
    m.reset(Master::Sound);
    m.reset(Master::Display(OutputId(1)));
    assert!(m.moving() || m.away().is_empty());
    assert_eq!(warning(&show, &m.away(), "x"), None);
}
