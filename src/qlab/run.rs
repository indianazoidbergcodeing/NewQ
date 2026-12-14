//! Running the QLab-shaped OSC on the main thread: each message is asked
//! (`qlab::ask`), done or answered, and the reply sent back to whoever sent
//! it; the clients that asked for updates are told of changes at most every
//! `UPDATE_EVERY`, and a UDP client quiet for `SILENCE` is forgotten.
//!
//! The work a pass does is bounded: at most `server::PER_PASS` messages
//! (the rest wait for the next pass), and of the values a fader sends in one
//! pass only the last of each cue and value is set (`coalesce`).

use super::server::Event;
use super::{
    Ask, Clients, Incoming, Peer, UPDATE_EVERY, Watch, World, always_answered, answer, ask,
    cues_named, reply, updates, watch, workspace_id,
};
use crate::engine::Engine;
use crate::remote::Command;
use crate::show::{Show, ValueTarget};
use crate::ui::UiState;
use serde_json::json;
use std::collections::HashSet;
use std::time::Instant;

/// Where replies and updates go: `(peer, packet)`, an error when it couldn't.
pub type Sender<'a> = &'a mut dyn FnMut(Peer, &[u8]) -> Result<(), String>;

/// The clients and what they were last told.
#[derive(Default)]
pub struct Qlab {
    pub clients: Clients,
    watch: Option<Watch>,
    last: Option<Instant>,
    /// The workspace the last updates were of: another (a show opened) starts afresh.
    workspace: String,
    /// When the show was last looked at for changes (`UiState::json_at`).
    json_at: f64,
    /// Clients a send failed to, said once each.
    warned: HashSet<Peer>,
    /// TCP clients that asked for updates, or no longer: for the server,
    /// which closes a silent connection unless kept (`take_keeps`).
    keeps: Vec<(Peer, bool)>,
}

/// Whether the stored show may change here: not in Show mode, nor in a test's copy.
pub fn may_edit(st: &UiState) -> bool {
    !st.show_mode && !st.test_locked
}

/// Leave out the absolute sets that a later one in the same run of sets
/// replaces (the same cues, by `resolve`, and values, from the same client
/// that doesn't ask every reply): a fader read 100 times a second while the
/// main thread was busy is one set. Any other message ends a run (a
/// `/select/next` between two `/cue/selected/...` sets keeps both), and a
/// relative one (`/+`) and everything else is kept, in order.
pub fn coalesce(
    events: Vec<Event>,
    clients: &Clients,
    resolve: &dyn Fn(&str) -> Vec<crate::show::CueId>,
) -> Vec<Event> {
    // A cue by its number is its id; `selected`, `playhead` and `active`
    // are the word itself (what they name can change within the pass), never
    // the same as a number.
    type Key = (
        usize,
        Peer,
        Result<Vec<crate::show::CueId>, String>,
        Vec<ValueTarget>,
    );
    let mut run = 0;
    let keys: Vec<Option<Key>> = events
        .iter()
        .map(|e| {
            let Event::Message(m) = e else {
                run += 1;
                return None;
            };
            match ask(&m.address, &m.args) {
                Some(Ask::Set {
                    cue,
                    sets,
                    relative,
                }) => {
                    let always = clients.get(m.peer).is_some_and(|c| c.always_reply);
                    let which = match cue.as_str() {
                        "selected" | "playhead" | "active" => Err(cue.clone()),
                        _ => Ok(resolve(&cue)),
                    };
                    (!relative && !always)
                        .then(|| (run, m.peer, which, sets.iter().map(|s| s.0).collect()))
                }
                _ => {
                    run += 1;
                    None
                }
            }
        })
        .collect();
    events
        .into_iter()
        .enumerate()
        .filter(|(i, _)| match &keys[*i] {
            Some(k) if !k.2.as_ref().is_ok_and(|ids| ids.is_empty()) => {
                !keys[i + 1..].iter().any(|later| later.as_ref() == Some(k))
            }
            _ => true,
        })
        .map(|(_, e)| e)
        .collect()
}

impl Qlab {
    fn send(&mut self, send: Sender, peer: Peer, packet: &[u8]) -> bool {
        match send(peer, packet) {
            Ok(()) => true,
            Err(e) => {
                if self.warned.insert(peer) {
                    log::warn!("OSC: a reply couldn't be sent {e}");
                }
                false
            }
        }
    }

    /// The TCP clients whose updates were asked for or stopped since.
    pub fn take_keeps(&mut self) -> Vec<(Peer, bool)> {
        std::mem::take(&mut self.keeps)
    }

    /// A TCP client went away.
    pub fn closed(&mut self, peer: Peer) {
        self.clients.forget(peer);
        self.warned.remove(&peer);
    }

    /// Act on what the sockets handed over this pass (`coalesce`d).
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &mut self,
        events: Vec<Event>,
        show: &mut Show,
        engine: &mut Engine,
        st: &mut UiState,
        port: u16,
        now: Instant,
        send: Sender,
    ) {
        let events = {
            let w = World {
                show,
                engine,
                selected: st.selected,
                show_mode: st.show_mode,
                workspace: "",
                port,
                reply_port: None,
            };
            coalesce(events, &self.clients, &|cue| cues_named(&w, cue))
        };
        for e in events {
            match e {
                Event::Message(m) => self.handle(m, show, engine, st, port, now, send),
                Event::Closed(peer) => self.closed(peer),
            }
        }
    }

    /// Act on one message and answer it.
    #[allow(clippy::too_many_arguments)]
    pub fn handle(
        &mut self,
        m: Incoming,
        show: &mut Show,
        engine: &mut Engine,
        st: &mut UiState,
        port: u16,
        now: Instant,
        send: Sender,
    ) {
        self.clients.heard(m.peer, now);
        let always = |q: &Qlab| q.clients.get(m.peer).is_some_and(|c| c.always_reply);
        let ws = workspace_id(st.show_epoch);
        let Some(a) = ask(&m.address, &m.args) else {
            if always(self) {
                let r = reply(
                    &ws,
                    &m.address,
                    Err("NewQ doesn't know this address".into()),
                );
                self.send(send, m.peer, &r);
            } else {
                log::debug!("OSC: {} isn't known", m.address);
            }
            return;
        };
        match &a {
            Ask::Set { .. } => log::trace!("OSC: {} {:?}", m.address, m.args),
            Ask::Do(_) | Ask::ListGo(_) | Ask::TogglePause => {
                log::info!("OSC: {} {:?}", m.address, m.args)
            }
            _ => log::debug!("OSC: {} {:?}", m.address, m.args),
        }
        let mut answered = always_answered(&a);
        let result = match &a {
            Ask::Updates(Some(on)) => {
                self.clients.ask_for(m.peer, now, Some(*on), None);
                if matches!(m.peer, Peer::Tcp(_)) {
                    self.keeps.push((m.peer, *on));
                }
                Ok(None)
            }
            Ask::Updates(None) => Ok(Some(json!(
                self.clients.get(m.peer).is_some_and(|c| c.updates)
            ))),
            Ask::AlwaysReply(on) => {
                self.clients.ask_for(m.peer, now, None, Some(*on));
                answered = *on;
                Ok(None)
            }
            Ask::Disconnect => {
                self.clients.forget(m.peer);
                Ok(None)
            }
            Ask::KeepAlive => Ok(None),
            // An edit (arm, flag) says why it wasn't done.
            Ask::Do(cmd @ (Command::Arm(_) | Command::Disarm(_) | Command::Flag(..))) => {
                crate::ui::remote_edit(cmd, show, engine, st).map(|()| None)
            }
            Ask::Do(cmd) => {
                crate::ui::run_remote(cmd.clone(), show, engine, st);
                Ok(None)
            }
            Ask::ListGo(list) => match show.list_ids().iter().position(|l| l == list) {
                Some(i) => {
                    crate::ui::run_remote(Command::GoList(i as u32 + 1), show, engine, st);
                    Ok(None)
                }
                None => Err(format!("there is no cue list L{list}")),
            },
            Ask::TogglePause => {
                let cmd = if engine.paused {
                    Command::Resume
                } else {
                    Command::Pause
                };
                crate::ui::run_remote(cmd, show, engine, st);
                Ok(None)
            }
            Ask::Set {
                cue,
                sets,
                relative,
            } => self.set(show, engine, st, cue, sets, *relative),
            _ => {
                let mut w = World {
                    show,
                    engine,
                    selected: st.selected,
                    show_mode: st.show_mode,
                    workspace: &ws,
                    port,
                    reply_port: match m.peer {
                        Peer::Udp(a) => Some(a.port()),
                        Peer::Tcp(_) => None,
                    },
                };
                match answer(&a, &mut w) {
                    Some(r) => r.map(Some),
                    None => Ok(None),
                }
            }
        };
        if answered || always(self) {
            let packet = reply(&ws, &m.address, result);
            if !self.send(send, m.peer, &packet) && matches!(m.peer, Peer::Udp(_)) {
                // Most likely too big for a datagram (a long `/cueLists`).
                let small = reply(
                    &ws,
                    &m.address,
                    Err("the answer is too big for UDP: connect over TCP".into()),
                );
                let _ = send(m.peer, &small);
            }
        }
    }

    /// Values from outside: on every cue `cue` names.
    fn set(
        &mut self,
        show: &mut Show,
        engine: &mut Engine,
        st: &mut UiState,
        cue: &str,
        sets: &[(ValueTarget, f32)],
        relative: bool,
    ) -> Result<Option<serde_json::Value>, String> {
        let ids = {
            let w = World {
                show,
                engine,
                selected: st.selected,
                show_mode: st.show_mode,
                workspace: "",
                port: 0,
                reply_port: None,
            };
            cues_named(&w, cue)
        };
        st.outside_said.for_show(st.show_epoch);
        let said = &mut st.outside_said;
        if ids.is_empty() {
            let why = format!("there is no cue {cue}");
            if said.first(crate::outside::Said::missing(cue), false) {
                engine.log(format!("OSC: {why}"));
            }
            return Err(why);
        }
        said.first(crate::outside::Said::missing(cue), true);
        let edit = !st.show_mode && !st.test_locked;
        let mut last = Ok(None);
        for id in ids {
            for (target, v) in sets {
                let r = crate::outside::set(show, engine, id, *target, *v, relative, edit);
                let first = st
                    .outside_said
                    .first(crate::outside::Said::key(id, *target), r.is_ok());
                match r {
                    Ok(done) => last = Ok(Some(json!(done.value))),
                    Err(e) => {
                        let number = show.cue(id).map(|c| c.number.clone()).unwrap_or_default();
                        let why = format!("cue {number}: {e}");
                        if first {
                            engine.log(format!("OSC: {why}"));
                        }
                        last = Err(why);
                    }
                }
            }
        }
        st.json_stale = true;
        last
    }

    /// Tell the subscribed clients what changed, and forget the silent ones.
    pub fn tick(
        &mut self,
        show: &Show,
        engine: &mut Engine,
        st: &UiState,
        port: u16,
        now: Instant,
        send: Sender,
    ) {
        for gone in self.clients.drop_silent(now) {
            log::info!("OSC: {gone:?} was silent for a minute and is no longer told of changes");
            self.warned.remove(&gone);
        }
        let to = self.clients.subscribed();
        if to.is_empty() {
            self.watch = None;
            return;
        }
        if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < UPDATE_EVERY)
        {
            return;
        }
        self.last = Some(now);
        let ws = workspace_id(st.show_epoch);
        if ws != self.workspace {
            self.workspace = ws.clone();
            self.watch = None;
        }
        // The cues' settings are looked at again only when the show may have
        // changed: it was serialised since (`json_at`), or is known to have
        // changed and not yet been (`json_stale`).
        let changed = st.json_stale || st.json_at != self.json_at;
        self.json_at = st.json_at;
        let w = World {
            show,
            engine,
            selected: st.selected,
            show_mode: st.show_mode,
            workspace: &ws,
            port,
            reply_port: None,
        };
        let seen = watch(&w, self.watch.as_ref(), changed);
        let out = updates(&ws, self.watch.as_ref(), &seen);
        self.watch = Some(seen);
        for peer in to {
            for packet in &out {
                if !self.send(send, peer, packet) {
                    break;
                }
            }
        }
    }
}
