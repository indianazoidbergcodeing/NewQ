//! The Overrides panel in the whole window at 1280×760, in both interfaces,
//! driven with the mouse and the keyboard: opened by Ctrl+Shift+O, a fader
//! dragged, Black and Mute, put back by a double-click and by ↺, the status
//! bar's warning, Show mode, a follower; the show never changes.

use super::super::audio_buses::{control, control_full, forget_controls};
use super::control as name_of;
use crate::dock::Pane;
use crate::engine::Engine;
use crate::masters::Master;
use crate::show::Show;
use crate::ui::{UiState, draw};
use egui::{Event, Key, PointerButton, Pos2, RawInput, Rect, vec2};

const SIZE: egui::Vec2 = vec2(1280.0, 760.0);

struct Win {
    ctx: egui::Context,
    e: Engine,
    t: f64,
}

impl Win {
    fn new() -> Win {
        Win {
            ctx: egui::Context::default(),
            e: Engine::for_tests(),
            t: 1.0,
        }
    }

    fn frame(&mut self, show: &mut Show, st: &mut UiState, events: Vec<Event>) {
        self.t += 1.0 / 60.0;
        forget_controls(&self.ctx);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
            time: Some(self.t),
            events,
            ..Default::default()
        };
        let e = &mut self.e;
        let mut out = self.ctx.run_ui(input, |ui| draw(ui, show, e, st));
        out.textures_delta.clear();
        // The engine's masters glide on, as the app ticks it between frames.
        self.e.masters_glide(1.0 / 60.0);
        self.e.tick(show, 1.0 / 60.0);
    }

    fn settle(&mut self, show: &mut Show, st: &mut UiState) {
        for _ in 0..3 {
            self.frame(show, st, vec![]);
        }
    }

    fn rect(&self, name: &str) -> Rect {
        let window = Rect::from_min_size(Pos2::ZERO, SIZE);
        control(&self.ctx, name)
            .filter(|r| window.contains_rect(*r) && r.is_positive())
            .unwrap_or_else(|| {
                panic!(
                    "{name} isn't in sight (drawn at {:?})",
                    control_full(&self.ctx, name)
                )
            })
    }

    fn button(p: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    fn press(&mut self, show: &mut Show, st: &mut UiState, name: &str) {
        let p = self.rect(name).center();
        self.frame(show, st, vec![Event::PointerMoved(p)]);
        self.frame(show, st, vec![Self::button(p, true)]);
        self.frame(show, st, vec![Self::button(p, false)]);
        self.settle(show, st);
    }

    fn double_click(&mut self, show: &mut Show, st: &mut UiState, name: &str) {
        // (Well after any click before, which would make this a third.)
        self.t += 1.0;
        let p = self.rect(name).center();
        self.frame(show, st, vec![Event::PointerMoved(p)]);
        for _ in 0..2 {
            self.frame(show, st, vec![Self::button(p, true)]);
            self.frame(show, st, vec![Self::button(p, false)]);
        }
        self.settle(show, st);
    }

    /// Drag control `name` from its middle by `dx` points.
    fn drag(&mut self, show: &mut Show, st: &mut UiState, name: &str, dx: f32) {
        let from = self.rect(name).center();
        self.frame(show, st, vec![Event::PointerMoved(from)]);
        self.frame(show, st, vec![Self::button(from, true)]);
        for i in 1..=8 {
            let p = from + vec2(dx * i as f32 / 8.0, 0.0);
            self.frame(show, st, vec![Event::PointerMoved(p)]);
        }
        self.frame(show, st, vec![Self::button(from + vec2(dx, 0.0), false)]);
        self.settle(show, st);
    }

    fn key(&mut self, show: &mut Show, st: &mut UiState, key: Key, modifiers: egui::Modifiers) {
        let k = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(show, st, vec![Event::ModifiersChanged(modifiers), k(true)]);
        self.frame(
            show,
            st,
            vec![k(false), Event::ModifiersChanged(Default::default())],
        );
        self.settle(show, st);
    }

    /// The status bar's chips drawn, by their words.
    fn chips(&self) -> Vec<String> {
        self.ctx
            .data(|d| d.get_temp::<Vec<(String, Rect)>>(egui::Id::new("status_chips")))
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, r)| r.is_positive())
            .map(|(s, _)| s)
            .collect()
    }
}

fn a_show() -> Show {
    let mut show = Show::default();
    show.audio_outputs.clear();
    show.add_audio_output();
    show
}

fn opened(modern: bool, show: &mut Show) -> (Win, UiState) {
    let mut st = UiState::default();
    st.prefs.new_layout = modern;
    let mut w = Win::new();
    w.settle(show, &mut st);
    assert!(!st.layout.is_open(Pane::Overrides));
    w.key(show, &mut st, Key::O, ctrl_shift());
    assert!(st.layout.is_open(Pane::Overrides), "Ctrl+Shift+O opens it");
    if modern {
        assert_eq!(st.modern_view, crate::ui::modern::View::Operator);
    }
    w.settle(show, &mut st);
    (w, st)
}

fn ctrl_shift() -> egui::Modifiers {
    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT
}

#[test]
fn the_masters_are_moved_by_mouse_in_both_interfaces_and_the_show_is_untouched() {
    for modern in [false, true] {
        let mut show = a_show();
        let main = show.outputs[0].id;
        let out = show.audio_outputs[0].id;
        let (mut w, mut st) = opened(modern, &mut show);
        let before = serde_json::to_string(&show).unwrap();
        let could_undo = st.history.can_undo();
        assert!(!w.chips().iter().any(|c| c.starts_with("Overrides")));

        // Black on the display: the warning comes, the display glides down.
        w.press(&mut show, &mut st, &name_of(Master::Display(main), "Black"));
        assert!(w.e.master(Master::Display(main)).off, "modern {modern}");
        for _ in 0..20 {
            w.frame(&mut show, &mut st, vec![]);
        }
        assert_eq!(w.e.display_master(main, main), 0.0);
        let chips = w.chips();
        assert!(
            chips
                .iter()
                .any(|c| c.starts_with("Overrides:") && c.contains("black")),
            "modern {modern}: {chips:?}"
        );
        // ↺ puts it back.
        w.press(&mut show, &mut st, &name_of(Master::Display(main), "reset"));
        assert!(!w.e.master(Master::Display(main)).off);

        // The sound master dragged down: below 0 dB.
        w.drag(&mut show, &mut st, &name_of(Master::Sound, "fader"), -120.0);
        let level = w.e.master(Master::Sound).level;
        assert!(level < -5.0, "modern {modern}: {level}");
        assert!(w.chips().iter().any(|c| c.starts_with("Overrides: Sound")));
        // A double-click puts it back.
        w.double_click(&mut show, &mut st, &name_of(Master::Sound, "fader"));
        assert_eq!(w.e.master(Master::Sound), Master::Sound.normal());

        // Mute on the audio output, in Show mode too.
        st.show_mode = true;
        w.settle(&mut show, &mut st);
        w.press(&mut show, &mut st, &name_of(Master::Output(out), "Mute"));
        assert!(w.e.master(Master::Output(out)).off, "modern {modern}");
        w.press(&mut show, &mut st, &name_of(Master::Output(out), "Mute"));
        assert!(!w.e.master(Master::Output(out)).off);
        st.show_mode = false;
        for _ in 0..20 {
            w.frame(&mut show, &mut st, vec![]);
        }
        assert!(w.e.masters_away().is_empty());
        assert!(!w.chips().iter().any(|c| c.starts_with("Overrides")));

        // Nothing of it was a show edit: the show is as it was, no undo step.
        assert_eq!(serde_json::to_string(&show).unwrap(), before);
        assert_eq!(st.history.can_undo(), could_undo, "modern {modern}");
        assert!(!st.history.can_undo(), "no step to undo");

        // Ctrl+Shift+O again puts it away (and Ctrl+O never opened a file).
        w.key(&mut show, &mut st, Key::O, ctrl_shift());
        assert!(!st.layout.is_open(Pane::Overrides));
        assert!(st.question.is_none(), "modern {modern}");
    }
}

/// A computer following a primary (a backup's window) opens the Overrides by
/// its key and sees the primary's masters, greyed: a click moves nothing.
#[test]
fn on_a_follower_the_faders_are_the_primarys_and_greyed() {
    use crate::net::node::{NetworkId, NodeId, Role};
    let mut show = a_show();
    let main = show.outputs[0].id;
    let mut st = UiState::default();
    let mut v = (*st.net).clone();
    v.me.on = true;
    v.me.network = Some(NetworkId(7));
    v.me.role = Role::Backup;
    v.me.primary = Some(NodeId(0x200));
    st.net = std::sync::Arc::new(v);
    assert!(super::super::network::locked(&st));
    let mut w = Win::new();
    w.e.net_set_mode(crate::engine::NetMode::Follower);
    w.e.masters_follow(&[crate::masters::MasterNow {
        master: Master::Picture,
        fader: crate::masters::Fader {
            level: 0.5,
            off: false,
        },
    }]);
    w.settle(&mut show, &mut st);
    w.key(&mut show, &mut st, Key::O, ctrl_shift());
    assert!(
        st.layout.is_open(Pane::Overrides),
        "it opens on a follower too"
    );
    w.press(&mut show, &mut st, &name_of(Master::Display(main), "Black"));
    w.press(&mut show, &mut st, &name_of(Master::Picture, "reset"));
    assert!(!w.e.master(Master::Display(main)).off);
    assert_eq!(w.e.master(Master::Picture).level, 0.5);
    // The warning is there on the follower too.
    assert!(
        w.chips()
            .iter()
            .any(|c| c.starts_with("Overrides: Picture"))
    );
}

/// The warning is always drawn, however many other messages are up and
/// however narrow the window: it is never folded into the count.
#[test]
fn the_warning_is_drawn_whatever_else_is_in_the_status_bar() {
    let show = a_show();
    let mut e = Engine::for_tests();
    e.ff = None;
    for i in 0..4 {
        e.messages.push_back((
            std::time::Instant::now(),
            format!("Cue {i}: something long went wrong with the device and its file"),
        ));
    }
    e.set_master(Master::Sound, Some(-12.0), None);
    let st = UiState {
        on_battery: true,
        ..UiState::default()
    };
    let (news, _) = crate::ui::status_chips(&show, &e, &st);
    let chip = news
        .iter()
        .find(|c| c.short.starts_with("Overrides:"))
        .expect("the warning");
    assert!(chip.keep && chip.note == Some("overrides_warning"));
    assert_eq!(chip.short, "Overrides: Sound -12.0 dB");
    let ctx = egui::Context::default();
    for width in [1280.0, 700.0, 420.0] {
        for _ in 0..2 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 30.0))),
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| crate::ui::status_bar(ui, &show, &e, &st));
            o.textures_delta.clear();
        }
        let drawn = ctx
            .data(|d| d.get_temp::<Vec<(String, Rect)>>(egui::Id::new("status_chips")))
            .unwrap_or_default();
        assert!(
            drawn
                .iter()
                .any(|(s, r)| s.starts_with("Overrides:") && r.is_positive()),
            "{width}: {drawn:?}"
        );
    }
    // At normal, no warning.
    e.reset_master(Master::Sound);
    let (news, _) = crate::ui::status_chips(&show, &e, &st);
    assert!(!news.iter().any(|c| c.short.starts_with("Overrides")));
}

/// `/newq/master/…` from the bytes a sender writes to the engine, by place
/// and by name; a bad one says why.
#[test]
fn osc_moves_each_master_by_place_or_name() {
    use crate::remote::{Command, MasterDo, MasterRef, OscValue, osc_command};
    let mut show = a_show();
    let second = show.add_audio_output();
    show.audio_outputs[1].name = "Front fills".into();
    let main = show.outputs[0].id;
    let n = |v: f64| Some(OscValue::Number(v));
    let cases = [
        (
            "/newq/master/sound",
            n(-6.0),
            MasterRef::Sound,
            MasterDo::Level(-6.0),
        ),
        (
            "/newq/master/picture",
            n(0.5),
            MasterRef::Picture,
            MasterDo::Level(0.5),
        ),
        (
            "/newq/master/output/2",
            n(-3.0),
            MasterRef::Output("2".into()),
            MasterDo::Level(-3.0),
        ),
        (
            "/newq/master/display/1/black",
            n(1.0),
            MasterRef::Display("1".into()),
            MasterDo::Off(Some(true)),
        ),
        (
            "/NewQ/Master/Output/Front_fills/mute",
            None,
            MasterRef::Output("Front_fills".into()),
            MasterDo::Off(None),
        ),
        (
            "/newq/master/sound/reset",
            None,
            MasterRef::Sound,
            MasterDo::Reset,
        ),
    ];
    for (address, arg, which, does) in cases {
        let got = osc_command(address, arg.as_ref());
        assert_eq!(
            got,
            Some(Command::Master {
                which: which.clone(),
                does: does.clone()
            }),
            "{address}"
        );
        // Through QLab's front door too (`qlab::ask` hands it on).
        let args: Vec<OscValue> = arg.into_iter().collect();
        assert!(
            matches!(
                crate::qlab::ask(address, &args),
                Some(crate::qlab::Ask::Do(Command::Master { .. }))
            ),
            "{address}"
        );
    }
    for bad in [
        "/newq/master",
        "/newq/master/sound/black",
        "/newq/master/picture/mute",
        "/newq/master/display",
        "/newq/master/lights",
    ] {
        assert_eq!(
            osc_command(bad, Some(&OscValue::Number(1.0))),
            None,
            "{bad}"
        );
    }
    // A level needs its number.
    assert_eq!(osc_command("/newq/master/sound", None), None);

    let mut e = Engine::for_tests();
    let mut st = UiState::default();
    let run =
        |show: &mut Show, e: &mut Engine, st: &mut UiState, a: &str, arg: Option<OscValue>| {
            let cmd = osc_command(a, arg.as_ref()).unwrap();
            crate::ui::run_remote(cmd, show, e, st);
        };
    let before = serde_json::to_string(&show).unwrap();
    run(
        &mut show,
        &mut e,
        &mut st,
        "/newq/master/output/Front_fills/mute",
        None,
    );
    assert!(e.master(Master::Output(second)).off);
    run(
        &mut show,
        &mut e,
        &mut st,
        "/newq/master/output/front fills/mute",
        None,
    );
    assert!(!e.master(Master::Output(second)).off, "turned over");
    run(
        &mut show,
        &mut e,
        &mut st,
        "/newq/master/display/1/black",
        n(1.0),
    );
    assert!(e.master(Master::Display(main)).off);
    run(&mut show, &mut e, &mut st, "/newq/master/sound", n(-99.0));
    assert_eq!(e.master(Master::Sound).level, crate::masters::LEAST_DB);
    run(&mut show, &mut e, &mut st, "/newq/master/display/7", n(0.5));
    assert!(
        e.messages
            .iter()
            .any(|(_, m)| m.contains("there is no display")),
        "{:?}",
        e.messages
    );
    assert_eq!(serde_json::to_string(&show).unwrap(), before);
}

/// After review: a place comes before a name, a huge level is the fader's
/// end (not dropped), nothing moves while Test Mode runs (OSC or MIDI), a
/// sound master at silence warns as a mute does, and a name keeps the spaces
/// at its ends.
#[test]
fn remote_masters_take_a_place_first_a_huge_level_and_wait_for_test_mode() {
    use crate::masters::{LEAST_DB, MOST_DB};
    use crate::remote::{MasterRef, OscValue, osc_command};
    let mut show = a_show();
    let second = show.add_display();
    show.outputs[0].name = "2".into();
    let mut e = Engine::for_tests();
    let mut st = UiState::default();
    let mut run = |show: &mut Show, e: &mut Engine, st: &mut UiState, a: &str, v: f64| {
        let cmd = osc_command(a, Some(&OscValue::Number(v))).unwrap();
        crate::ui::run_remote(cmd, show, e, st);
    };
    run(
        &mut show,
        &mut e,
        &mut st,
        "/newq/master/display/2/black",
        1.0,
    );
    assert!(
        e.master(Master::Display(second)).off,
        "the second in the list"
    );
    run(&mut show, &mut e, &mut st, "/newq/master/sound", 1e40);
    assert_eq!(e.master(Master::Sound).level, MOST_DB);
    run(&mut show, &mut e, &mut st, "/newq/master/sound", -1e40);
    assert_eq!(e.master(Master::Sound).level, LEAST_DB);
    let (news, _) = crate::ui::status_chips(&show, &e, &st);
    let chip = news
        .iter()
        .find(|c| c.short.starts_with("Overrides"))
        .unwrap();
    assert_eq!(
        chip.level,
        super::super::theme::Level::Error,
        "silence warns as a mute"
    );
    // Test Mode: neither OSC nor a MIDI fader moves a master.
    st.test_locked = true;
    run(&mut show, &mut e, &mut st, "/newq/master/picture", 0.2);
    assert_eq!(e.master(Master::Picture), Master::Picture.normal());
    assert!(e.messages.iter().any(|(_, m)| m.contains("Test Mode")));
    let mut f = crate::show::MidiFader::new(crate::show::ValueTarget::Opacity);
    f.master = "picture".into();
    show.remote.midi_faders = vec![f];
    let said = crate::outside::midi_cc_with(
        &mut show,
        &mut e,
        (0, 0, 10),
        false,
        !st.test_locked,
        &mut crate::outside::Said::default(),
    );
    assert!(said.is_empty());
    assert_eq!(e.master(Master::Picture), Master::Picture.normal());
    // A name with spaces at its ends is kept, and found as written.
    assert_eq!(
        MasterRef::parse("display/ Main "),
        Some(MasterRef::Display(" Main ".into()))
    );
    show.outputs[1].name = " Main ".into();
    assert_eq!(
        crate::masters::find(&show, &MasterRef::Display(" Main ".into())),
        Ok(Master::Display(second))
    );
}
