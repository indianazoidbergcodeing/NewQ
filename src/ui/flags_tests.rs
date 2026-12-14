//! Played marks and flagged cues, through the whole window in both
//! interfaces: the cue list's marks, the right-click menu, the inspector's
//! tick, the keys, the Cue menu, Find's Flagged button, and undo (one step
//! each). The engine is ticked between frames as the app does.

use super::*;
use egui::{Event, PointerButton, RawInput, Rect, vec2};

const SIZE: egui::Vec2 = vec2(1280.0, 760.0);

struct Win {
    ctx: egui::Context,
    t: f64,
    show: Show,
    e: Engine,
    st: UiState,
}

impl Win {
    /// Three wait cues, a, b and c, in the classic or the new interface.
    fn new(modern: bool) -> Win {
        let mut show = Show::default();
        for n in ["a", "b", "c"] {
            let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
            c.name = n.into();
            if let CueKind::Wait(w) = &mut c.kind {
                w.duration = 600.0;
            }
            show.cues.push(c);
        }
        let mut st = UiState::default();
        st.prefs.new_layout = modern;
        let mut w = Win {
            ctx: egui::Context::default(),
            t: 1.0,
            show,
            e: Engine::for_tests(),
            st,
        };
        for _ in 0..3 {
            w.frame(vec![Event::PointerGone]);
        }
        w
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.t += 0.05;
        self.ctx
            .data_mut(|d| d.remove::<Vec<(String, Rect)>>(egui::Id::new("menu_items")));
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
            time: Some(self.t),
            events,
            ..Default::default()
        };
        let (show, e, st) = (&mut self.show, &mut self.e, &mut self.st);
        let mut out = self.ctx.run_ui(input, |ui| draw(ui, show, e, st));
        out.textures_delta.clear();
        self.e.tick(&self.show, 0.1);
    }

    /// A pause long enough for an edit to settle into its own undo step.
    fn settle(&mut self) {
        for _ in 0..16 {
            self.frame(vec![]);
        }
    }

    fn id(&self, name: &str) -> CueId {
        self.show.cues.iter().find(|c| c.name == name).unwrap().id
    }

    fn flagged(&self, name: &str) -> bool {
        self.show.cue(self.id(name)).unwrap().flagged
    }

    fn temp<T: Clone + Default + Send + Sync + 'static>(&mut self, key: &str) -> T {
        self.frame(vec![]);
        self.ctx
            .data(|d| d.get_temp::<T>(egui::Id::new(key)))
            .unwrap_or_default()
    }

    /// A rect noted under `key` last frame.
    fn rect(&mut self, key: &str) -> Rect {
        self.frame(vec![]);
        self.ctx
            .data(|d| d.get_temp::<Rect>(egui::Id::new(key)))
            .unwrap_or_else(|| panic!("{key} not drawn"))
    }

    fn row(&mut self, name: &str) -> Rect {
        let id = self.id(name);
        let rows: Vec<(CueId, Rect)> = self.temp("cue_rows");
        rows.iter()
            .find(|r| r.0 == id)
            .unwrap_or_else(|| panic!("{name} not drawn"))
            .1
    }

    /// The list's marks for `name`: (played, flagged), as drawn.
    fn marks(&mut self, name: &str) -> (bool, bool) {
        let id = self.id(name);
        let m: Vec<(CueId, bool, bool)> = self.temp("cue_marks");
        let r = m.iter().find(|r| r.0 == id).expect("drawn");
        (r.1, r.2)
    }

    fn press(&mut self, p: egui::Pos2, button: PointerButton) {
        let b = |pressed| Event::PointerButton {
            pos: p,
            button,
            pressed,
            modifiers: Default::default(),
        };
        self.frame(vec![Event::PointerMoved(p)]);
        self.frame(vec![b(true)]);
        self.frame(vec![b(false)]);
    }

    fn click_at(&mut self, r: Rect) {
        self.press(r.center(), PointerButton::Primary);
        self.frame(vec![Event::PointerGone]);
    }

    fn select(&mut self, name: &str) {
        let r = self.row(name);
        self.press(r.left_center() + vec2(40.0, 0.0), PointerButton::Primary);
    }

    /// Ctrl-click: add `name` to the selection.
    fn add_to_selection(&mut self, name: &str) {
        let p = self.row(name).left_center() + vec2(40.0, 0.0);
        let m = egui::Modifiers::COMMAND;
        let b = |pressed| Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed,
            modifiers: m,
        };
        self.frame(vec![Event::PointerMoved(p), Event::ModifiersChanged(m)]);
        self.frame(vec![b(true)]);
        self.frame(vec![b(false)]);
        self.frame(vec![Event::ModifiersChanged(Default::default())]);
    }

    /// A menu item by its path ("Cue ▸ Clear all flags"), clicked after its menu.
    fn menu(&mut self, menu: &str, item: &str) {
        for path in [menu.to_string(), format!("{menu} ▸ {item}")] {
            self.frame(vec![]);
            let items: Vec<(String, Rect)> = self.temp("menu_items");
            let r = items
                .iter()
                .find(|(p, _)| *p == path)
                .unwrap_or_else(|| panic!("no {path} among {items:?}"))
                .1;
            self.press(r.center(), PointerButton::Primary);
        }
        self.frame(vec![Event::PointerGone]);
    }

    fn key(&mut self, key: Key, modifiers: egui::Modifiers) {
        let k = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![Event::ModifiersChanged(modifiers), k(true)]);
        self.frame(vec![k(false), Event::ModifiersChanged(Default::default())]);
    }

    fn undo(&mut self) {
        self.settle();
        self.key(Key::Z, egui::Modifiers::COMMAND);
        self.settle();
    }
}

fn ctrl_shift() -> egui::Modifiers {
    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT
}

#[test]
fn a_cue_is_flagged_from_the_menu_the_key_and_the_inspector_one_undo_step_each() {
    for modern in [false, true] {
        let mut w = Win::new(modern);
        w.settle();
        // Right-click ▸ Flag.
        let r = w.row("b");
        w.press(r.left_center() + vec2(40.0, 0.0), PointerButton::Secondary);
        let flag = w.rect("menu_flag");
        w.click_at(flag);
        assert!(w.flagged("b"), "modern {modern}: flagged from its menu");
        assert_eq!(w.marks("b"), (false, true), "and the list draws the flag");
        w.undo();
        assert!(!w.flagged("b"), "modern {modern}: one undo takes it off");
        // Ctrl+Shift+F flags the selected cue, and isn't Find.
        w.select("a");
        w.settle();
        w.key(Key::F, ctrl_shift());
        assert!(w.flagged("a"), "modern {modern}: Ctrl+Shift+F");
        assert!(!w.ctx.memory(|m| m.has_focus(egui::Id::new("cue_find"))));
        w.key(Key::F, ctrl_shift());
        assert!(!w.flagged("a"), "again: off");
        w.undo();
        assert!(w.flagged("a"), "modern {modern}: undo puts the flag back");
        w.undo();
        assert!(!w.flagged("a"));
        // The inspector's Flagged tick.
        w.select("c");
        w.settle();
        let tick = w.rect("inspector_flagged");
        assert!(
            tick.width() > 0.0,
            "modern {modern}: the inspector shows it"
        );
        w.click_at(tick);
        assert!(w.flagged("c"), "modern {modern}: ticked in the inspector");
        w.undo();
        assert!(!w.flagged("c"), "modern {modern}: one undo");
    }
}

#[test]
fn the_next_flagged_cue_is_stepped_to_found_and_every_flag_cleared_as_one_step() {
    for modern in [false, true] {
        let mut w = Win::new(modern);
        for n in ["a", "c"] {
            let i = w.show.cue_index(w.id(n)).unwrap();
            w.show.cues[i].flagged = true;
        }
        w.st.json_stale = true;
        w.settle();
        w.select("a");
        w.settle();
        // Ctrl+G: on to c, round to a.
        w.key(Key::G, egui::Modifiers::COMMAND);
        assert_eq!(w.st.selected, Some(w.id("c")), "modern {modern}");
        w.key(Key::G, egui::Modifiers::COMMAND);
        assert_eq!(w.st.selected, Some(w.id("a")));
        w.menu(settings::CUE_MENU, settings::NEXT_FLAGGED_ITEM.label);
        assert_eq!(w.st.selected, Some(w.id("c")), "and from the Cue menu");
        // Find's Flagged button shows the flagged cues alone, and back.
        let b = w.rect("find_flagged");
        w.click_at(b);
        assert_eq!(w.st.cue_filter, crate::show::FLAGGED_WORD);
        let rows: Vec<(CueId, Rect)> = w.temp("cue_rows");
        let shown: Vec<CueId> = rows.iter().map(|r| r.0).collect();
        assert_eq!(shown, vec![w.id("a"), w.id("c")], "modern {modern}");
        let b = w.rect("find_flagged");
        w.click_at(b);
        assert!(w.st.cue_filter.is_empty());
        // Clear all flags: every one off, and one undo puts them all back.
        w.settle();
        w.menu(settings::CUE_MENU, settings::CLEAR_FLAGS_ITEM.label);
        assert!(w.show.cues.iter().all(|c| !c.flagged), "modern {modern}");
        w.undo();
        assert!(w.flagged("a") && w.flagged("c") && !w.flagged("b"));
    }
}

#[test]
fn a_played_cue_is_marked_in_the_list_until_the_marks_are_cleared_and_never_saved() {
    for modern in [false, true] {
        let mut w = Win::new(modern);
        w.settle();
        let before = serde_json::to_string(&w.show).unwrap();
        assert_eq!(w.marks("b"), (false, false));
        // GO from b.
        w.select("b");
        w.key(Key::Space, Default::default());
        assert!(w.e.has_played(w.id("b")), "modern {modern}: GO played it");
        assert_eq!(w.marks("b"), (true, false), "modern {modern}: marked");
        assert_eq!(w.marks("a"), (false, false));
        // Stopped, it stays marked.
        w.key(Key::Escape, Default::default());
        w.key(Key::Escape, Default::default());
        w.settle();
        assert_eq!(w.marks("b"), (true, false));
        assert_eq!(
            serde_json::to_string(&w.show).unwrap(),
            before,
            "nothing of it is in the show"
        );
        // Cue ▸ Clear played marks, in Show mode too (it edits nothing).
        w.st.show_mode = true;
        w.menu(settings::CUE_MENU, settings::CLEAR_PLAYED_ITEM.label);
        assert_eq!(w.marks("b"), (false, false), "modern {modern}: cleared");
        assert!(!w.st.history.can_undo(), "not a step to undo");
    }
}

#[test]
fn the_inspectors_tick_flags_every_selected_cue_and_takes_every_flag_off() {
    for modern in [false, true] {
        let mut w = Win::new(modern);
        w.settle();
        w.select("a");
        w.add_to_selection("c");
        w.settle();
        assert_eq!(w.st.selection(&w.show).len(), 2, "modern {modern}");
        let tick = w.rect("inspector_flagged");
        w.click_at(tick);
        assert!(
            w.flagged("a") && w.flagged("c") && !w.flagged("b"),
            "modern {modern}: both picked"
        );
        w.settle();
        let tick = w.rect("inspector_flagged");
        w.click_at(tick);
        assert!(
            !w.flagged("a") && !w.flagged("c"),
            "modern {modern}: and both off again"
        );
    }
}

#[test]
fn an_audition_leaves_no_played_mark() {
    for modern in [false, true] {
        let mut w = Win::new(modern);
        w.settle();
        let b = w.id("b");
        apply(Action::AuditionCue(b), &mut w.show, &mut w.e, &mut w.st);
        w.settle();
        assert!(!w.e.has_played(b), "modern {modern}: heard here alone");
        assert_eq!(w.marks("b"), (false, false), "modern {modern}");
        apply(Action::AuditionStopAll, &mut w.show, &mut w.e, &mut w.st);
    }
}

#[test]
fn the_flag_keys_do_nothing_while_typing_in_a_text_box() {
    for modern in [false, true] {
        let mut w = Win::new(modern);
        let i = w.show.cue_index(w.id("c")).unwrap();
        w.show.cues[i].flagged = true;
        w.st.json_stale = true;
        w.settle();
        w.select("a");
        w.settle();
        // Into the Find box.
        w.key(Key::F, egui::Modifiers::COMMAND);
        w.settle();
        assert!(
            w.ctx.memory(|m| m.has_focus(egui::Id::new("cue_find"))),
            "modern {modern}: typing in Find"
        );
        w.key(Key::F, ctrl_shift());
        w.key(Key::G, egui::Modifiers::COMMAND);
        assert!(
            !w.flagged("a"),
            "modern {modern}: Ctrl+Shift+F flagged nothing"
        );
        assert_eq!(
            w.st.selected,
            Some(w.id("a")),
            "modern {modern}: Ctrl+G went nowhere"
        );
    }
}
