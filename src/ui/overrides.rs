//! The Overrides panel (`dock::Pane::Overrides`, Window ▸ Overrides,
//! Ctrl+Shift+O): a fader for each master (`crate::masters`), the sound's
//! with a mute, the picture's with a black, each put back by a double-click
//! on it or its ↺. A docked pane (or a window of its own) in the classic
//! interface, a panel down the right of the Operator view in the new one.
//!
//! Moving one is never a show edit: no undo step, the show isn't marked
//! unsaved, and it works in Show mode. On a show network's follower the
//! faders show the primary's masters and are greyed. The status bar warns
//! while any is away from normal (`chip`).

use super::*;
use crate::masters::{LEAST_DB, Master};
use crate::remote::{MasterDo, MasterRef};

/// Every master the show has, in the panel's order: the sound's and each
/// audio output's, then the picture's and each display's.
pub(super) fn masters_of(show: &Show) -> (Vec<Master>, Vec<Master>) {
    let mut sound = vec![Master::Sound];
    sound.extend(show.audio_outputs.iter().map(|o| Master::Output(o.id)));
    let mut picture = vec![Master::Picture];
    picture.extend(show.outputs.iter().map(|o| Master::Display(o.id)));
    (sound, picture)
}

/// A master moved by a remote (OSC; `ui::run_remote`). An error says why
/// nothing moved.
pub(super) fn remote(
    show: &Show,
    engine: &mut Engine,
    st: &UiState,
    which: &MasterRef,
    does: &MasterDo,
) -> Result<(), String> {
    let m = crate::masters::find(show, which)?;
    if st.test_locked {
        return Err("Test Mode is running: the masters wait until it ends".into());
    }
    if engine.net_follows() {
        return Err("a display computer's masters are the primary's".into());
    }
    match does {
        MasterDo::Level(v) => {
            engine.set_master(m, Some(*v), None);
        }
        MasterDo::Off(on) => {
            let on = on.unwrap_or(!engine.master(m).off);
            engine.set_master(m, None, Some(on));
        }
        MasterDo::Reset => {
            engine.reset_master(m);
        }
    }
    Ok(())
}

/// The status bar's warning while any master is away from normal: first,
/// always drawn (kept), so the operator never forgets the sound is pulled
/// down. By the settings, not where they glide.
pub(super) fn chip(show: &Show, engine: &Engine) -> Option<StatusChip> {
    let away = engine.masters_away();
    let (short, full) = crate::masters::warning(show, &away, &settings::OVERRIDES_ITEM.path())?;
    let black = away.iter().filter(|n| n.master.in_show(show)).any(|n| {
        // Muted, black, or a level at nothing: as serious as a mute.
        n.fader.off
            || if n.master.is_sound() {
                n.fader.level <= LEAST_DB
            } else {
                n.fader.level <= 0.0
            }
    });
    let level = if black {
        theme::Level::Error
    } else {
        theme::Level::Warning
    };
    Some(
        StatusChip::new(level, "⚠", short, full)
            .kept()
            .noted("overrides_warning"),
    )
}

/// Why the faders are greyed here, if they are.
fn greyed(st: &UiState) -> Option<&'static str> {
    if network::locked(st) {
        Some("The primary's masters: they are moved on the computer that runs the show")
    } else if st.test_locked {
        Some("Test Mode is running")
    } else {
        None
    }
}

/// The panel, wherever it is drawn.
pub(super) fn panel(
    ui: &mut Ui,
    show: &Show,
    engine: &Engine,
    st: &UiState,
    actions: &mut Vec<Action>,
) {
    let why = greyed(st);
    let (sound, picture) = masters_of(show);
    ui.add_space(theme::space::S);
    if let Some(why) = why {
        ui.label(theme::caption(why));
    }
    ui.add_enabled_ui(why.is_none(), |ui| {
        section(ui, "SOUND", &sound, show, engine, actions);
        ui.add_space(theme::space::L);
        section(ui, "PICTURE", &picture, show, engine, actions);
    });
    ui.add_space(theme::space::M);
    ui.label(theme::caption(
        "On top of every cue, never saved in the show: a show opened starts with each at normal. \
         Double-click a fader or press ↺ to put it back.",
    ));
}

/// The width of the names' column.
const NAME_W: f32 = 110.0;
/// And of the value's.
const VALUE_W: f32 = 64.0;
/// And of the mute or black button.
const OFF_W: f32 = 52.0;
/// The longest a fader is drawn.
const FADER_MOST: f32 = 260.0;

fn section(
    ui: &mut Ui,
    title: &str,
    masters: &[Master],
    show: &Show,
    engine: &Engine,
    actions: &mut Vec<Action>,
) {
    ui.label(theme::caption(title));
    ui.add_space(theme::space::XS);
    for (i, m) in masters.iter().enumerate() {
        strip(ui, *m, show, engine, actions);
        // The masters of all, then a line, then each output's or display's.
        if i == 0 && masters.len() > 1 {
            ui.add_space(theme::space::XS);
            ui.separator();
        }
    }
}

/// One master's row: its name, its fader, what it is at, mute or black, ↺.
fn strip(ui: &mut Ui, m: Master, show: &Show, engine: &Engine, actions: &mut Vec<Action>) {
    let sound = m.is_sound();
    let fader = engine.master(m);
    let normal = fader == m.normal();
    let name = m.name(show);
    let whole = matches!(m, Master::Sound | Master::Picture);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::space::M;
        // The name, cut short to its column.
        let (rect, r) = ui.allocate_exact_size(egui::vec2(NAME_W, theme::BUTTON_H), Sense::hover());
        let text = if whole {
            format!("All {}", name.to_lowercase())
        } else {
            name.clone()
        };
        let font = egui::FontId::proportional(theme::size::BODY);
        let color = if whole {
            theme::TEXT_STRONG
        } else {
            theme::TEXT
        };
        let galley = theme::one_line(ui, text.clone(), font, color, NAME_W);
        let elided = galley.elided;
        ui.painter().galley(
            egui::pos2(rect.min.x, rect.center().y - galley.size().y / 2.0),
            galley,
            color,
        );
        if elided {
            r.on_hover_text(text);
        }
        // The fader, filling what the others leave.
        // (At most `FADER_MOST`: a panel that sizes itself to its contents,
        // as the Operator view's does, would otherwise grow without end.)
        let room = (ui.available_width() - VALUE_W - OFF_W - 28.0 - 6.0 * theme::space::M)
            .clamp(60.0, FADER_MOST);
        let (lo, hi) = m.limits();
        let mut v = if sound {
            fader.level
        } else {
            fader.level * 100.0
        };
        let range = if sound { lo..=hi } else { 0.0..=100.0 };
        let r = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = room;
                ui.add(egui::Slider::new(&mut v, range).show_value(false))
            })
            .inner;
        let r = r.on_hover_text(if sound {
            "The level on top of every cue's (dB). Double-click: back to 0 dB."
        } else {
            "The brightness on top of every cue's. Double-click: back to full."
        });
        let r = noted(ui, &control(m, "fader"), r);
        // (A slider takes the press as a drag: the double-click is read from
        // the pointer too.)
        let twice = r.double_clicked()
            || (r.hovered()
                && ui.input(|i| {
                    i.pointer
                        .button_double_clicked(egui::PointerButton::Primary)
                }));
        if twice {
            actions.push(Action::ResetMaster(m));
        } else if r.changed() {
            let level = if sound { v } else { v / 100.0 };
            actions.push(Action::SetMaster(m, Some(level), None));
        }
        // What it is at, in the warning's colour while away from normal.
        let words = if sound {
            if fader.level <= LEAST_DB {
                "-∞ dB".to_string()
            } else {
                format!("{:+.1} dB", fader.level)
            }
        } else {
            format!("{:.0} %", fader.level * 100.0)
        };
        let away = fader.level != m.normal().level;
        ui.add_sized(
            [VALUE_W, theme::BUTTON_H],
            egui::Label::new(RichText::new(words).monospace().color(if away {
                theme::WARNING
            } else {
                theme::TEXT_WEAK
            })),
        );
        // Mute or black: red while on.
        let (word, tip) = if sound {
            (
                "Mute",
                "Mute this sound (it glides down, and back up when let go)",
            )
        } else {
            (
                "Black",
                "Take this picture to black (it glides down, and back up when let go)",
            )
        };
        let mut b = egui::Button::new(RichText::new(word).color(if fader.off {
            Color32::WHITE
        } else {
            theme::TEXT
        }))
        .min_size(egui::vec2(OFF_W, theme::BUTTON_H));
        if fader.off {
            b = b.fill(theme::STOP);
        }
        let r = ui.add(b).on_hover_text(tip);
        let r = noted(ui, &control(m, word), r);
        if r.clicked() {
            actions.push(Action::SetMaster(m, None, Some(!fader.off)));
        }
        let r = ui
            .add_enabled(!normal, egui::Button::new("↺").small())
            .on_hover_text(if sound {
                "Back to normal: 0 dB, not muted"
            } else {
                "Back to normal: full brightness, not black"
            });
        if noted(ui, &control(m, "reset"), r).clicked() {
            actions.push(Action::ResetMaster(m));
        }
    });
}

/// What the tests name a control by: "Overrides ▸ Sound ▸ fader", "Overrides
/// ▸ display 3 ▸ Black".
pub(super) fn control(m: Master, what: &str) -> String {
    let who = match m {
        Master::Sound => "Sound".to_string(),
        Master::Picture => "Picture".to_string(),
        Master::Output(id) => format!("output {}", id.0),
        Master::Display(id) => format!("display {}", id.0),
    };
    format!("Overrides ▸ {who} ▸ {what}")
}

/// Noted for the tests by name (`audio_buses::note_control`).
fn noted(ui: &Ui, name: &str, r: egui::Response) -> egui::Response {
    audio_buses::note_control(ui, name, &r);
    r
}

#[cfg(test)]
#[path = "overrides_tests.rs"]
mod tests;
