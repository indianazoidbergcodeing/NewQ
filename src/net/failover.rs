//! Automatic takeover (R7; the owner's ruling, 2026-12-14: "automatic
//! takeover, optional in settings, off by default").
//!
//! The show's setting (`Takeover`, Settings ▸ Show network ▸ Automatic
//! takeover, saved in the show so every computer agrees) and the rule a backup
//! judges by (`judge`, pure: every time is an age the caller measured, so the
//! hub feeds it from `Instant`s and the simulated network of
//! `net/play_tests.rs` from its own clock).
//!
//! A backup takes control by itself only when all of these hold:
//! - the setting is on;
//! - in this run it has heard (and followed) the primary, its shared clock is
//!   locked (what plays carries on without a jump, R21) and it holds the show
//!   the primary sent (whose setting this is);
//! - the primary didn't say it was leaving (a quit or a switch-off:
//!   `proto::Msg::Leaving`);
//! - the primary has been silent for longer than the grace time;
//! - it still hears some other computer of the network (else its own cable is
//!   out), unless there is none: with only the primary and the backup, a
//!   pulled backup cable looks like a dead primary and the backup takes
//!   control (the owner's ruling: else the feature is no use to a two-computer
//!   rig; when they meet again the backup's control stands, by the term);
//! - every computer it hears said, in its last beacon (`Beacon::primary_ms`),
//!   that it hasn't heard the primary for longer than the grace time. A last
//!   word of "I hear it", however old, holds it back (else only the link
//!   between this backup and the primary is cut, and taking control would
//!   make two primaries); so does an older NewQ, which says nothing;
//! - it hears no other primary of a term at or above its own (another backup
//!   took control first: this one is about to follow it);
//! - with several backups, those with a lower id it hears go first
//!   (`STAGGER` each), so one takes control and the others follow it.
//!
//! `would_hold` is what holds a takeover back whatever happens to the
//! primary, for the backup's banner while the primary is still heard.
//!
//! The takeover is the same as the operator's Take control (`hub::State::
//! take_control`): the term rules, the displays following and the old primary
//! stepping down all hold. There is no hand-back by itself.

use super::node::NodeId;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// The grace time a show has unless it says otherwise: pings and beacons
/// come once a second, so three seconds survive one or two lost.
pub const DEFAULT_GRACE_MS: u32 = 3000;
/// The least and most grace time used, whatever a file says.
pub const MIN_GRACE_MS: u32 = 3000;
pub const MAX_GRACE_MS: u32 = 30_000;
/// A second backup waits this much longer than the first (by id), a third
/// twice as long, so the first has taken control before the next would:
/// counted from when nothing else held it back (`Facts::clear_for`), three
/// beacons' worth, so a beacon or two lost on the way to the first doesn't
/// let the second go before it.
pub const STAGGER: Duration = Duration::from_secs(3);
/// A gap this long between a backup's own passes is it stalling (a freeze):
/// `Stalls`.
pub const STALL_GAP: Duration = Duration::from_secs(1);

/// A backup's own stalls: what the primary sent while it stalled may not have
/// been read yet when it goes on, so the longest stall since the primary was
/// last heard is taken off its silence (one stall's worth, not their sum:
/// stalls that come back again and again can't hold off a real death for
/// ever, and a short stall can't use up the allowance a long one after it
/// needs). What this computer beacons of the primary is never changed by it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stalls {
    owed: Duration,
}

impl Stalls {
    /// A pass `gap` after the last; `heard_again`: the primary was heard
    /// since the last pass (worked out after this pass read what came). True
    /// when this pass follows a stall longer than any before it in this
    /// silence (`Facts::just_stalled`: it takes nothing, as what came during
    /// the stall may not be read yet; a stall no longer than one already
    /// allowed for doesn't hold, so repeated stalls still let a death show).
    pub fn pass(&mut self, gap: Duration, heard_again: bool) -> bool {
        if heard_again {
            *self = Stalls::default();
        }
        if gap >= STALL_GAP && gap > self.owed {
            self.owed = gap;
            return true;
        }
        false
    }

    /// The stall taken off the primary's silence (`Facts::stalled`).
    pub fn owed(&self) -> Duration {
        self.owed
    }
}

/// The show's setting: whether a backup takes control by itself, and after
/// how long a silence. Unwritten at its default (off, `DEFAULT_GRACE_MS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Takeover {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    #[serde(skip_serializing_if = "is_default_grace")]
    pub grace_ms: u32,
}

fn is_default_grace(v: &u32) -> bool {
    *v == DEFAULT_GRACE_MS
}

impl Default for Takeover {
    fn default() -> Takeover {
        Takeover {
            automatic: false,
            grace_ms: DEFAULT_GRACE_MS,
        }
    }
}

impl Takeover {
    pub fn is_default(&self) -> bool {
        *self == Takeover::default()
    }

    /// The grace time, within `MIN_GRACE_MS`..`MAX_GRACE_MS` (the bounds are
    /// constants, so the clamp can't be inverted; the file gives the value).
    pub fn grace(&self) -> Duration {
        Duration::from_millis(self.grace_ms.clamp(MIN_GRACE_MS, MAX_GRACE_MS) as u64)
    }
}

/// What another computer of the network says of the primary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Says {
    /// An older NewQ: it says nothing. It might hear the primary, so it holds
    /// a takeover back (the safe side).
    Nothing,
    /// It last heard the primary this long before its last word (a beacon).
    Ago(Duration),
}

/// Another computer of the network (not the primary, not this one).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Other {
    pub id: NodeId,
    /// A backup too (it may take control as well).
    pub backup: bool,
    /// Since this computer last heard it (None: not in this run).
    pub heard: Option<Duration>,
    pub says: Says,
    /// It says it runs the show (its beacon), with this term.
    pub primary: bool,
    pub term: u64,
}

/// What a backup knows at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub me: NodeId,
    /// The term this computer follows.
    pub term: u64,
    /// Since the primary was last heard (a session's message or a beacon),
    /// as it is (a stall included). None: not heard in this run.
    pub primary_quiet: Option<Duration>,
    /// This backup's own stall, taken off `primary_quiet` for the grace
    /// (`Stalls::owed`); not off the other computers' silences, which are
    /// compared with the silence as it is.
    pub stalled: Duration,
    /// This pass follows a stall: it takes nothing.
    pub just_stalled: bool,
    /// The primary said it was leaving and hasn't been heard since.
    pub primary_left: bool,
    /// This computer's shared clock is locked to the primary's.
    pub clock_locked: bool,
    /// It holds the show the primary sent (the setting is the primary's).
    pub show_from_primary: bool,
    pub others: Vec<Other>,
    /// How long nothing but its turn has held this backup back (`Behind`
    /// counted by the caller from its first `Behind` or `Take`); None: it
    /// has just come clear.
    pub clear_for: Option<Duration>,
    /// Some computer the show gives a display or sound to (other than the
    /// primary and this one) hasn't been heard in this run: where broadcasts
    /// don't reach this backup it would otherwise think it alone with the
    /// primary.
    pub known_unheard: bool,
}

/// Why a backup doesn't take control by itself (yet), or that it does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// The setting is off.
    Off,
    /// The primary hasn't been heard in this run (the first moments after
    /// start-up).
    NeverHeard,
    /// The shared clock isn't locked: taking control would make pictures jump.
    NoClock,
    /// The show the primary sent hasn't arrived.
    NoShow,
    /// The primary said it was leaving (a quit, a switch-off).
    Left,
    /// The primary is heard (within the grace time).
    Heard,
    /// This computer hears none of the others: its own cable is likely out.
    Isolated,
    /// A computer the show gives a display or sound to hasn't been heard in
    /// this run (`would_hold`; `judge` says `Isolated` when it hears nobody).
    NamedUnheard,
    /// This computer, which it hears, last said it hears the primary: only
    /// the link to the primary is cut.
    OthersHear(NodeId),
    /// This computer runs an older NewQ, which can't say whether it hears
    /// the primary.
    Older(NodeId),
    /// This computer, heard before, went quiet with the primary and last
    /// said it heard it: this backup may be cut off together with the
    /// computers it still hears.
    LostHearer(NodeId),
    /// This computer, which it hears, runs the show with a term at or above
    /// this one's: another backup took control.
    NewerPrimary(NodeId),
    /// Another backup goes first: this long more.
    Behind(Duration),
    /// This pass follows this computer's own stall: nothing is taken on it.
    Stalled,
    /// Take control now.
    Take,
}

/// The rule (see the module's words).
pub fn judge(setting: &Takeover, f: &Facts) -> Verdict {
    if !setting.automatic {
        return Verdict::Off;
    }
    let Some(raw) = f.primary_quiet else {
        return Verdict::NeverHeard;
    };
    // The silence with this backup's own stall taken off, for the grace.
    let quiet = raw.saturating_sub(f.stalled);
    if !f.clock_locked {
        return Verdict::NoClock;
    }
    if !f.show_from_primary {
        return Verdict::NoShow;
    }
    if f.primary_left {
        return Verdict::Left;
    }
    let grace = setting.grace();
    let heard: Vec<&Other> = f
        .others
        .iter()
        .filter(|o| o.heard.is_some_and(|h| h <= grace))
        .collect();
    if quiet <= grace {
        return Verdict::Heard;
    }
    if let Some(o) = heard.iter().find(|o| o.primary && o.term >= f.term) {
        return Verdict::NewerPrimary(o.id);
    }
    // Computers it knew of in this run, none heard now: it is cut off.
    if heard.is_empty() && (f.known_unheard || f.others.iter().any(|o| o.heard.is_some())) {
        return Verdict::Isolated;
    }
    for o in &heard {
        match o.says {
            Says::Nothing => return Verdict::Older(o.id),
            // Its last word: an old "I hear it" is never read as "I don't"
            // (its beacons may be what is lost).
            Says::Ago(d) if d <= grace => return Verdict::OthersHear(o.id),
            Says::Ago(_) => {}
        }
    }
    // A computer heard before that went quiet with the primary (not long
    // before it) and last said it heard it: this backup may be cut off
    // together with the computers it still hears. The safe side: held.
    // (Against the silence as it is: their silences are, too. An older NewQ,
    // which says nothing, may have heard it.)
    if let Some(o) = f.others.iter().find(|o| {
        o.heard.is_some_and(|h| h > grace && h <= raw + grace)
            && match o.says {
                Says::Ago(d) => d <= grace,
                Says::Nothing => true,
            }
    }) {
        return Verdict::LostHearer(o.id);
    }
    if f.just_stalled {
        return Verdict::Stalled;
    }
    let ahead = heard.iter().filter(|o| o.backup && o.id < f.me).count() as u32;
    let need = STAGGER * ahead;
    let clear = f.clear_for.unwrap_or_default();
    if clear < need {
        return Verdict::Behind(need - clear);
    }
    Verdict::Take
}

/// What would hold a takeover back however the primary went, while it is
/// still heard: so the backup's banner never promises one that can't happen.
/// None: nothing would (or the setting is off).
pub fn would_hold(setting: &Takeover, f: &Facts) -> Option<Verdict> {
    if !setting.automatic {
        return None;
    }
    if f.primary_quiet.is_none() {
        return Some(Verdict::NeverHeard);
    }
    if !f.clock_locked {
        return Some(Verdict::NoClock);
    }
    if !f.show_from_primary {
        return Some(Verdict::NoShow);
    }
    if f.known_unheard {
        return Some(Verdict::NamedUnheard);
    }
    let grace = setting.grace();
    f.others
        .iter()
        .find(|o| o.says == Says::Nothing && o.heard.is_some_and(|h| h <= grace))
        .map(|o| Verdict::Older(o.id))
}

impl Verdict {
    /// Why, in a few words (`other`: the name of the computer it is about).
    fn reason(&self, primary: &str, other: &str) -> Option<String> {
        Some(match self {
            Verdict::NeverHeard => {
                format!("this computer hasn't heard {primary} since NewQ started here")
            }
            Verdict::NoClock => "this computer's clock isn't in step yet".into(),
            Verdict::NoShow => format!("{primary}'s show hasn't reached this computer yet"),
            Verdict::Isolated => format!(
                "this computer hears none of the others, so its own network connection may be \
                 the trouble, not {primary}"
            ),
            Verdict::NamedUnheard => {
                "a computer the show gives a display or sound to hasn't been heard".into()
            }
            Verdict::OthersHear(_) => format!("{other} still hears {primary}"),
            Verdict::Older(_) => {
                format!("{other} runs an older NewQ, which can't say whether it hears {primary}")
            }
            Verdict::NewerPrimary(_) => format!("{other} has taken control"),
            Verdict::LostHearer(_) => format!(
                "{other} went quiet too and last said it heard {primary}, so this computer may be \
                 the one cut off (press Take control if {primary} has stopped)"
            ),
            _ => return None,
        })
    }

    /// What the backup's banner says while the primary is quiet and this
    /// computer doesn't take control (None: nothing to say).
    pub fn words(&self, primary: &str, other: &str) -> Option<String> {
        if *self == Verdict::Left {
            return Some(format!("{primary} closed NewQ or left the show network."));
        }
        self.reason(primary, other)
            .map(|r| format!("Automatic takeover is held: {r}."))
    }

    /// What the banner says while the primary is heard (`would_hold`).
    pub fn standing_words(&self, primary: &str, other: &str) -> Option<String> {
        self.reason(primary, other)
            .map(|r| format!("Automatic takeover is on, but it would hold back: {r}."))
    }

    /// The computer it is about, if any.
    pub fn about(&self) -> Option<NodeId> {
        match self {
            Verdict::OthersHear(id)
            | Verdict::Older(id)
            | Verdict::NewerPrimary(id)
            | Verdict::LostHearer(id) => Some(*id),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn on() -> Takeover {
        Takeover {
            automatic: true,
            ..Takeover::default()
        }
    }

    fn ready(quiet: f64) -> Facts {
        Facts {
            me: NodeId(5),
            primary_quiet: Some(Duration::from_secs_f64(quiet)),
            clock_locked: true,
            show_from_primary: true,
            ..Facts::default()
        }
    }

    fn display(id: u64, heard: f64, says: f64) -> Other {
        Other {
            id: NodeId(id),
            backup: false,
            heard: Some(Duration::from_secs_f64(heard)),
            says: Says::Ago(Duration::from_secs_f64(says)),
            primary: false,
            term: 1,
        }
    }

    #[test]
    fn the_setting_is_off_unless_turned_on_and_its_grace_is_kept_within_bounds() {
        assert_eq!(judge(&Takeover::default(), &ready(60.0)), Verdict::Off);
        assert_eq!(Takeover::default().grace(), Duration::from_millis(3000));
        let t = |ms| Takeover {
            automatic: true,
            grace_ms: ms,
        };
        assert_eq!(t(0).grace(), Duration::from_millis(MIN_GRACE_MS as u64));
        assert_eq!(t(2000).grace(), 3 * S, "three seconds at least");
        assert_eq!(
            t(u32::MAX).grace(),
            Duration::from_millis(MAX_GRACE_MS as u64)
        );
        assert_eq!(t(5000).grace(), 5 * S);
    }

    #[test]
    fn alone_with_the_primary_a_silence_longer_than_the_grace_is_enough() {
        assert_eq!(judge(&on(), &ready(2.9)), Verdict::Heard);
        assert_eq!(judge(&on(), &ready(3.0)), Verdict::Heard);
        assert_eq!(judge(&on(), &ready(3.1)), Verdict::Take);
    }

    #[test]
    fn nothing_is_taken_before_the_primary_was_heard_or_without_its_clock_and_show() {
        let mut f = ready(60.0);
        f.primary_quiet = None;
        assert_eq!(judge(&on(), &f), Verdict::NeverHeard);
        let mut f = ready(60.0);
        f.clock_locked = false;
        assert_eq!(judge(&on(), &f), Verdict::NoClock);
        let mut f = ready(60.0);
        f.show_from_primary = false;
        assert_eq!(judge(&on(), &f), Verdict::NoShow);
        let mut f = ready(60.0);
        f.primary_left = true;
        assert_eq!(judge(&on(), &f), Verdict::Left);
    }

    #[test]
    fn a_display_that_still_hears_the_primary_holds_it_back() {
        // Its beacon 0.5 s old said it heard the primary 0.2 s before.
        let mut f = ready(10.0);
        f.others = vec![display(7, 0.5, 0.2)];
        assert_eq!(judge(&on(), &f), Verdict::OthersHear(NodeId(7)));
        // Its last word, 2.9 s old, said it heard the primary 0.2 s before:
        // an old "I hear it" is never read as "I don't" (its beacons may be
        // what is lost).
        f.others = vec![display(7, 2.9, 0.2)];
        assert_eq!(judge(&on(), &f), Verdict::OthersHear(NodeId(7)));
        f.others = vec![display(7, 0.5, 2.6)];
        assert_eq!(judge(&on(), &f), Verdict::OthersHear(NodeId(7)));
        // It says itself it hasn't heard it for longer than the grace.
        f.others = vec![display(7, 0.5, 3.1)];
        assert_eq!(judge(&on(), &f), Verdict::Take);
        // An older NewQ says nothing: held, to be safe.
        f.others = vec![Other {
            says: Says::Nothing,
            ..display(7, 0.5, 0.0)
        }];
        assert_eq!(judge(&on(), &f), Verdict::Older(NodeId(7)));
    }

    #[test]
    fn a_backup_that_hears_nobody_holds_back() {
        let mut f = ready(10.0);
        f.others = vec![display(7, 10.0, 0.0), display(8, 9.5, 0.0)];
        assert_eq!(judge(&on(), &f), Verdict::Isolated);
        // A computer never heard in this run says nothing either way.
        f.others = vec![Other {
            heard: None,
            ..display(7, 0.0, 0.0)
        }];
        assert_eq!(judge(&on(), &f), Verdict::Take);
        // But one the show gives a display to is expected: not hearing it is
        // not hearing anyone.
        f.known_unheard = true;
        assert_eq!(judge(&on(), &f), Verdict::Isolated);
    }

    #[test]
    fn a_second_backup_waits_its_turn() {
        let mut f = ready(3.5);
        f.others = vec![Other {
            backup: true,
            ..display(2, 0.3, 3.2)
        }];
        // NodeId(2) is ahead of NodeId(5): its turn is `STAGGER` after
        // nothing else holds it back, however long the primary is quiet.
        assert_eq!(judge(&on(), &f), Verdict::Behind(STAGGER));
        f.primary_quiet = Some(Duration::from_secs(30));
        f.clear_for = Some(Duration::from_secs(1));
        assert_eq!(judge(&on(), &f), Verdict::Behind(2 * S));
        f.clear_for = Some(STAGGER);
        assert_eq!(judge(&on(), &f), Verdict::Take);
        f.clear_for = None;
        // It took control (its beacon says it runs the show, a term up): this
        // one holds, however long the old primary is quiet.
        f.others[0].primary = true;
        f.others[0].term = 2;
        f.term = 1;
        f.primary_quiet = Some(Duration::from_secs(60));
        assert_eq!(judge(&on(), &f), Verdict::NewerPrimary(NodeId(2)));
        // While the primary itself is heard, it is that.
        f.primary_quiet = Some(Duration::from_secs(1));
        assert_eq!(judge(&on(), &f), Verdict::Heard);
        f.others[0].primary = false;
        // The one ahead takes at once.
        f.me = NodeId(1);
        f.primary_quiet = Some(Duration::from_secs_f64(3.5));
        f.others[0].says = Says::Ago(Duration::from_secs_f64(3.2));
        assert_eq!(judge(&on(), &f), Verdict::Take);
    }

    #[test]
    fn a_computer_gone_quiet_with_the_primary_that_heard_it_holds_back() {
        // The second backup is heard and doesn't hear the primary; the
        // display went quiet with the primary, its last word "I hear it".
        let mut f = ready(10.0);
        f.others = vec![display(2, 0.3, 9.0), display(3, 10.2, 0.1)];
        assert_eq!(judge(&on(), &f), Verdict::LostHearer(NodeId(3)));
        // Gone long before the primary went quiet: not part of this.
        f.others[1].heard = Some(Duration::from_secs(600));
        assert_eq!(judge(&on(), &f), Verdict::Take);
        // Its last word said it didn't hear the primary either.
        f.others[1] = display(3, 10.2, 9.0);
        assert_eq!(judge(&on(), &f), Verdict::Take);
        // An older NewQ said nothing: it may have heard it.
        f.others[1] = Other {
            says: Says::Nothing,
            ..display(3, 10.2, 0.0)
        };
        assert_eq!(judge(&on(), &f), Verdict::LostHearer(NodeId(3)));
        // This backup stalled 8 s of those 10: the display, silent as long as
        // the primary, still counts (its silence is compared as it is).
        f.others[1] = display(3, 10.2, 0.1);
        f.stalled = 5 * S;
        assert_eq!(judge(&on(), &f), Verdict::LostHearer(NodeId(3)));
        // A pass right after a stall takes nothing.
        f.others.truncate(1);
        f.stalled = Duration::ZERO;
        f.just_stalled = true;
        assert_eq!(judge(&on(), &f), Verdict::Stalled);
        f.just_stalled = false;
        assert_eq!(judge(&on(), &f), Verdict::Take);
    }

    #[test]
    fn the_longest_stall_is_taken_off_the_silence_until_the_primary_is_heard() {
        let mut st = Stalls::default();
        assert!(!st.pass(Duration::from_millis(100), false));
        assert_eq!(st.owed(), Duration::ZERO);
        // A 5 s freeze: taken off, and the pass follows a stall.
        assert!(st.pass(5 * S, false));
        assert_eq!(st.owed(), 5 * S);
        // Stall after stall (1.5 s each): one is taken off, and only the
        // first pass holds, so a real death is still taken.
        let mut st = Stalls::default();
        let gap = Duration::from_millis(1500);
        assert!(st.pass(gap, false));
        for _ in 0..8 {
            assert!(!st.pass(gap, false));
        }
        assert_eq!(st.owed(), gap);
        // A short stall, then a long one: the long one is allowed for.
        let mut st = Stalls::default();
        assert!(st.pass(Duration::from_millis(1200), false));
        assert!(st.pass(10 * S, false));
        assert_eq!(st.owed(), 10 * S);
        // Heard again: from nothing.
        assert!(!st.pass(Duration::from_millis(100), true));
        assert_eq!(st.owed(), Duration::ZERO);
    }

    #[test]
    fn what_would_hold_a_takeover_back_is_said_while_the_primary_is_heard() {
        let mut f = ready(0.2);
        assert_eq!(would_hold(&Takeover::default(), &f), None);
        assert_eq!(would_hold(&on(), &f), None);
        f.known_unheard = true;
        assert_eq!(would_hold(&on(), &f), Some(Verdict::NamedUnheard));
        f.known_unheard = false;
        f.others = vec![Other {
            says: Says::Nothing,
            ..display(7, 0.5, 0.0)
        }];
        assert_eq!(would_hold(&on(), &f), Some(Verdict::Older(NodeId(7))));
        f.others.clear();
        f.show_from_primary = false;
        assert_eq!(would_hold(&on(), &f), Some(Verdict::NoShow));
        f.clock_locked = false;
        assert_eq!(would_hold(&on(), &f), Some(Verdict::NoClock));
        f.primary_quiet = None;
        assert_eq!(would_hold(&on(), &f), Some(Verdict::NeverHeard));
        for v in [
            Verdict::NeverHeard,
            Verdict::NoClock,
            Verdict::NoShow,
            Verdict::NamedUnheard,
            Verdict::Older(NodeId(7)),
        ] {
            let w = v.standing_words("Booth", "Left").unwrap();
            assert!(
                w.starts_with("Automatic takeover is on, but it would hold back"),
                "{w}"
            );
        }
    }

    #[test]
    fn the_setting_is_read_leniently_and_not_written_at_its_default() {
        assert_eq!(serde_json::to_string(&Takeover::default()).unwrap(), "{}");
        let t: Takeover = serde_json::from_str(r#"{"automatic":true,"later":1}"#).unwrap();
        assert_eq!(
            t,
            Takeover {
                automatic: true,
                grace_ms: DEFAULT_GRACE_MS
            }
        );
    }
}
