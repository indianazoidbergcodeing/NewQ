//! Computers playing together, without sockets: a primary and followers, each a
//! whole `Engine` ticking at 60 Hz by its own drifting clock, the followers'
//! shared clocks kept by exchanges over a simulated network (`sim.rs`), and the
//! commands and heartbeats of `play.rs` carried over it. The operator's inputs
//! are made on the primary's engine as the app makes them (`go`, `fire`,
//! `timeline_seek`...), caught by its gate and timed by its `Leader`.

use super::*;
use crate::engine::{ActiveKind, Engine, NetMode, RunState};
use crate::net::clock::{Exchange, SharedClock};
use crate::net::msg::Msg as ClockMsg;
use crate::net::sim::{Network, NodeClock, Queue, Rng};
use crate::net::trial::{TrialShow, trial_show};

const TICK_HZ: f64 = 60.0;
const SAMPLE: f64 = 0.0371;

/// At a tick: its clock, the cue's time, the timeline's (and whether it runs).
type Note = (f64, Option<f64>, Option<(f64, bool)>);

/// What the operator does on the primary.
#[derive(Clone, Copy, Debug)]
enum Act {
    Go,
    Fire,
    RunTimeline,
    Seek(f64),
    Pause,
    StopAll,
    /// Fire the send cue (`World::send_cue`).
    FireSend,
    /// Fire the screen cue (`World::screen`).
    FireScreen,
    /// Pause (or go on with) the whole show.
    Paused(bool),
    /// Audition the trial cue and the send cue on the primary (`World::audition`).
    Audition,
    /// Fire this cue.
    FireCue(CueId),
    /// Set this cue's opacity from outside in Show mode (the cue itself
    /// isn't changed: the playing cue holds it).
    Opacity(CueId, f32),
    /// Set this cue's position across from outside in Show mode.
    SetX(CueId, f32),
    /// Fade this cue out with its own fade-out time.
    FadeOutCue(CueId),
    /// Switch a variant set to a choice by hand (`Engine::choose`).
    Choose(u32, u32),
    /// Move a master (the Overrides panel): its level, and its mute or black.
    Master(crate::masters::Master, Option<f32>, Option<bool>),
}

#[derive(Clone, Copy, Debug)]
enum Ev {
    Tick(usize),
    Ask(usize),
    Act(usize),
    Sample,
    /// A follower starts again from nothing (clock, engine, everything).
    Restart(usize),
    // ---- Take control (stage 5) ----
    /// This backup takes control; the old primary dies with it (`true`) or
    /// stays and steps down when it hears (`false`).
    TakeOver(usize, bool),
    /// The old primary, still there, hears the new one and steps down.
    StepDown(usize),
    /// A computer that died comes back from nothing, as a follower.
    Return(usize),
    // ---- Automatic takeover (`net::failover`) ----
    /// A computer's beacon, once a second.
    Beacon(usize),
    /// A computer says it is leaving (`Msg::Leaving`) and goes.
    Leave(usize),
    /// A computer follows this primary, of this term, from now (its session
    /// with it is made: `Fail::adopt_delay` after its beacon was heard).
    Adopt(usize, usize, u64),
    /// A computer that stalled goes on (`Fail::frozen`).
    Thaw(usize),
}

enum Wire {
    Clock(Vec<u8>),
    Command(Timed),
    Ack(u64, u64),
    State(Box<PlayState>),
    Outside(OutsideBeat),
    Masters(crate::net::play::MastersBeat),
    /// A beacon: its term, whether it runs a show, and (a follower) how long
    /// ago it last heard its primary.
    Beacon {
        term: u64,
        leads: bool,
        primary_ago: Option<f64>,
    },
    Leaving,
}

/// Automatic takeover in the simulated world: the backup judges by
/// `failover::judge` from what it heard on the simulated network (every
/// message, and beacons once a second), on the world's own clock.
#[derive(Default)]
struct Fail {
    /// The show's setting; None: no beacons, nobody judges (the older tests).
    setting: Option<crate::net::failover::Takeover>,
    /// The computers that judge (backups).
    backups: Vec<usize>,
    /// The primary each computer follows (its own idea, not the world's).
    follows: Vec<usize>,
    /// What `from`'s last beacon heard by `to` said: its term and whether it
    /// runs a show.
    beacon_of: Vec<Vec<Option<(u64, bool)>>>,
    /// How long after hearing a newer primary's beacon a computer follows it
    /// (the new primary's session with it being made).
    adopt_delay: f64,
    /// Being made to follow (`Ev::Adopt` on its way).
    adopting: Vec<bool>,
    /// This computer stalls in this span (true time): no ticks, nothing
    /// sent, what comes to it waits until it goes on.
    frozen: Vec<(usize, f64, f64)>,
    /// heard[to][from]: when `to` last heard anything from `from` (true time).
    heard: Vec<Vec<Option<f64>>>,
    /// said[to][from]: what `from`'s last beacon said of its primary (s ago).
    said: Vec<Vec<Option<f64>>>,
    /// Who each computer heard say it was leaving.
    left: Vec<Option<usize>>,
    terms: Vec<u64>,
    /// No message between these two in this span (true time).
    cuts: Vec<(usize, usize, f64, f64)>,
    /// When the first backup took control by itself.
    took_at: Option<f64>,
    /// Every backup that took control by itself.
    took: Vec<usize>,
    /// The computers the show gives a display or sound to
    /// (`Facts::known_unheard`).
    named: Vec<usize>,
    /// Per computer, as the hub keeps them: its last pass (judged tick), the
    /// primary's last word as it stood then, its stalls (`failover::Stalls`)
    /// and since when nothing but its turn held it back.
    last_pass: Vec<Option<f64>>,
    pass_heard: Vec<Option<f64>>,
    stalls: Vec<crate::net::failover::Stalls>,
    just_stalled: Vec<bool>,
    clear_since: Vec<Option<f64>>,
    /// Every verdict the backup came to, in order, without repeats.
    verdicts: Vec<crate::net::failover::Verdict>,
    /// The old primary stepped down at this time.
    stepped_down: Option<f64>,
}

struct Node {
    clock: NodeClock,
    est: Option<SharedClock>,
    /// A backup that took control: the shared clock it carried on.
    cont: Option<crate::net::time::Continued>,
    engine: Engine,
    leader: Option<Leader>,
    follower: Option<Follower>,
    phase: f64,
    k: u64,
    seq: u32,
    asks: Vec<(u32, f64)>,
    last_local: Option<f64>,
    /// At its last tick: its clock, the cue's time and the timeline's.
    note: Option<Note>,
    /// Its frames per second (`TICK_HZ` unless a test sets it).
    hz: f64,
}

impl Node {
    fn new(clock: NodeClock, primary: bool, rng: &mut Rng) -> Node {
        let mut engine = Engine::for_tests();
        // Each computer's own seed, as each NewQ makes one: a follower draws
        // the primary's choices only once it has taken the primary's.
        engine.set_draw_seed(clock.offset.to_bits() ^ u64::from(primary));
        engine.net_set_mode(if primary {
            NetMode::Primary
        } else {
            NetMode::Follower
        });
        Node {
            clock,
            est: (!primary).then(SharedClock::default),
            cont: None,
            engine,
            leader: primary.then(|| Leader::new(7)),
            follower: (!primary).then(Follower::default),
            phase: rng.range(0.0, 1.0 / TICK_HZ),
            k: 0,
            seq: 0,
            asks: Vec::new(),
            last_local: None,
            note: None,
            hz: TICK_HZ,
        }
    }

    /// The shared time it believes at true time `t` (its own for the primary),
    /// once locked.
    fn shared(&self, t: f64) -> Option<f64> {
        let local = self.clock.local(t);
        match &self.est {
            None => Some(self.cont.map_or(local, |c| c.at(local))),
            Some(e) => e.now(local).filter(|n| n.locked).map(|n| n.time),
        }
    }
}

struct World {
    ts: TrialShow,
    nodes: Vec<Node>,
    net: Network,
    rng: Rng,
    q: Queue<Ev>,
    wires: Queue<(usize, usize, Wire)>,
    script: Vec<(f64, Act)>,
    /// Commands to this follower are lost while the true time is in this span.
    lose_commands: Option<(usize, f64, f64)>,
    /// One extra delay (s) on commands to a follower: (who, delay).
    late: Option<(usize, f64)>,
    lead: f64,
    /// The largest frame difference seen (60 fps) after `judge_from`, and
    /// where it was.
    worst: i64,
    worst_at: f64,
    judge_from: f64,
    /// Spans (true time) not judged: a restart's catching up.
    skip: Vec<(f64, f64)>,
    samples: usize,
    straddles: usize,
    // ---- Take control (stage 5) ----
    /// Which node is the primary now, and which are gone.
    primary: usize,
    dead: Vec<bool>,
    /// The send cue of `Act::FireSend`.
    send_cue: Option<CueId>,
    /// The largest difference (seconds) between the computers' times of the
    /// same cue or timeline, where the frames were judged.
    worst_gap: f64,
    // ---- R21: the picture never waits for, or jumps at, the primary ----
    /// Added to the cues' times in the heartbeats a follower hears: a steady
    /// offset, and a random jitter of up to this either way (seconds).
    state_offset: f64,
    state_jitter: f64,
    /// Heartbeats held up by a random extra delay of up to this (s): late,
    /// out of order, in bursts.
    state_delay: f64,
    /// Nothing at all reaches or leaves this follower in this span (true time).
    silence: Option<(usize, f64, f64)>,
    /// When the primary sent each heartbeat (true time).
    beats_sent: Vec<f64>,
    /// Per computer: the cue's time at its last tick (by its own clock), and
    /// the ticks at which it moved by other than the time gone (a jump or a
    /// stall), and how many ticks were looked at.
    last_cue: Vec<Option<(f64, f64)>>,
    jumps: Vec<Vec<f64>>,
    ticks_seen: Vec<u64>,
    /// Per computer: heartbeats the network test couldn't compare there, as
    /// `app/play.rs` judges it (`Follower::has_done`, `Measurer::unmatched`).
    uncompared: Vec<u32>,
    // ---- Screens that move on a cue (mapping plan 4.2) ----
    /// The screen cue of `Act::FireScreen` and its screen.
    screen: Option<(CueId, crate::stage3d::SurfaceId)>,
    /// Per computer, at each tick once its screen has moved: the shared time
    /// it ticked to and the screen's x there.
    screen_log: Vec<Vec<(f64, f32)>>,
    // ---- Audition (`crate::audition`) ----
    /// The primary's audition, beside its engine.
    audition: crate::audition::Audition,
    /// Commands put on the wire to any computer, in all.
    commands: usize,
    fail: Fail,
}

fn frame(t: f64) -> i64 {
    (t * TICK_HZ + 1e-9).floor() as i64
}

impl World {
    fn new(followers: usize, net: Network, seed: u64) -> World {
        let mut rng = Rng::new(seed);
        let clocks = [
            NodeClock {
                offset: 1000.0,
                ppm: 0.0,
            },
            NodeClock {
                offset: 1000.0 - 4.2,
                ppm: 25.0,
            },
            NodeClock {
                offset: 1000.0 + 7.9,
                ppm: -25.0,
            },
            NodeClock {
                offset: 1000.0 - 1.3,
                ppm: 12.0,
            },
        ];
        let nodes: Vec<Node> = (0..=followers)
            .map(|i| Node::new(clocks[i], i == 0, &mut rng))
            .collect();
        let mut q = Queue::default();
        q.push(0.0, Ev::Sample);
        for (i, n) in nodes.iter().enumerate() {
            q.push(n.phase, Ev::Tick(i));
            if i > 0 {
                q.push(rng.range(0.0, 0.05), Ev::Ask(i));
            }
        }
        World {
            ts: trial_show(),
            nodes,
            net,
            rng,
            q,
            wires: Queue::default(),
            script: Vec::new(),
            lose_commands: None,
            late: None,
            lead: 0.05,
            worst: 0,
            worst_at: 0.0,
            judge_from: f64::INFINITY,
            skip: Vec::new(),
            samples: 0,
            straddles: 0,
            primary: 0,
            dead: vec![false; followers + 1],
            send_cue: None,
            worst_gap: 0.0,
            state_offset: 0.0,
            state_jitter: 0.0,
            state_delay: 0.0,
            silence: None,
            beats_sent: Vec::new(),
            last_cue: vec![None; followers + 1],
            jumps: vec![Vec::new(); followers + 1],
            ticks_seen: vec![0; followers + 1],
            uncompared: vec![0; followers + 1],
            screen: None,
            screen_log: vec![Vec::new(); followers + 1],
            audition: Default::default(),
            commands: 0,
            fail: Fail::default(),
        }
    }

    /// Automatic takeover with this setting, judged by computer `backup`:
    /// every computer beacons once a second from now.
    fn automatic(&mut self, now: f64, setting: crate::net::failover::Takeover, backup: usize) {
        self.automatic_with(now, setting, &[backup]);
    }

    /// As `automatic`, with several backups.
    fn automatic_with(
        &mut self,
        now: f64,
        setting: crate::net::failover::Takeover,
        backups: &[usize],
    ) {
        let n = self.nodes.len();
        self.fail = Fail {
            setting: Some(setting),
            backups: backups.to_vec(),
            follows: vec![self.primary; n],
            beacon_of: vec![vec![None; n]; n],
            adopting: vec![false; n],
            heard: vec![vec![None; n]; n],
            said: vec![vec![None; n]; n],
            left: vec![None; n],
            terms: vec![1; n],
            last_pass: vec![None; n],
            pass_heard: vec![None; n],
            stalls: vec![Default::default(); n],
            just_stalled: vec![false; n],
            clear_since: vec![None; n],
            ..Fail::default()
        };
        for i in 0..n {
            let at = now + self.rng.range(0.0, 1.0);
            self.q.push(at, Ev::Beacon(i));
        }
    }

    /// Computer `i` is stalled at true time `now`: until when.
    fn frozen_until(&self, i: usize, now: f64) -> Option<f64> {
        self.fail
            .frozen
            .iter()
            .find(|&&(who, a, b)| who == i && now >= a && now < b)
            .map(|f| f.2)
    }

    fn frozen(&self, i: usize, now: f64) -> bool {
        self.frozen_until(i, now).is_some()
    }

    /// The computers that run a show (have a leader), alive.
    fn leaders(&self) -> Vec<usize> {
        (0..self.nodes.len())
            .filter(|k| !self.dead[*k] && self.nodes[*k].leader.is_some())
            .collect()
    }

    /// The backup's facts for `failover::judge` at true time `now`.
    fn facts(&self, now: f64, i: usize) -> crate::net::failover::Facts {
        use crate::net::failover::{Facts, Other, Says};
        let f = &self.fail;
        let p = f.follows[i];
        let ago =
            |t: Option<f64>| t.map(|t| std::time::Duration::from_secs_f64((now - t).max(0.0)));
        Facts {
            me: id(i),
            term: f.terms[i],
            primary_quiet: ago(f.heard[i][p]),
            stalled: f.stalls[i].owed(),
            just_stalled: f.just_stalled[i],
            clear_for: ago(f.clear_since[i]),
            primary_left: f.left[i] == Some(p),
            clock_locked: self.nodes[i].est.as_ref().is_some_and(|e| e.locked()),
            show_from_primary: true,
            known_unheard: f
                .named
                .iter()
                .any(|&k| k != i && k != p && f.heard[i][k].is_none()),
            others: (0..self.nodes.len())
                .filter(|k| *k != i && *k != p)
                .map(|k| {
                    let (term, leads) = f.beacon_of[i][k].unwrap_or((0, false));
                    Other {
                        id: id(k),
                        backup: f.backups.contains(&k),
                        heard: ago(f.heard[i][k]),
                        says: if leads {
                            Says::Ago(std::time::Duration::MAX)
                        } else {
                            f.said[i][k].map_or(Says::Nothing, |s| {
                                Says::Ago(std::time::Duration::from_secs_f64(s))
                            })
                        },
                        primary: leads,
                        term,
                    }
                })
                .collect(),
        }
    }

    /// The backup judges at each of its ticks, as the hub does each pass.
    fn judge_takeover(&mut self, now: f64, i: usize) {
        use crate::net::failover::{Verdict, judge};
        let Some(setting) = self.fail.setting else {
            return;
        };
        if !self.fail.backups.contains(&i) || self.dead[i] || self.nodes[i].follower.is_none() {
            return;
        }
        // Its own stalls, as the hub's `mind_stall`.
        let p = self.fail.follows[i];
        let gap = self.fail.last_pass[i].map_or(0.0, |t| now - t);
        self.fail.last_pass[i] = Some(now);
        let heard = self.fail.heard[i][p];
        let heard_again = heard != self.fail.pass_heard[i];
        self.fail.pass_heard[i] = heard;
        self.fail.just_stalled[i] = self.fail.stalls[i].pass(
            std::time::Duration::from_secs_f64(gap.max(0.0)),
            heard_again,
        );
        let v = judge(&setting, &self.facts(now, i));
        if matches!(v, Verdict::Behind(_) | Verdict::Take) {
            self.fail.clear_since[i].get_or_insert(now);
        } else {
            self.fail.clear_since[i] = None;
        }
        let class = match v {
            Verdict::Behind(_) => Verdict::Behind(std::time::Duration::ZERO),
            v => v,
        };
        if self.fail.verdicts.last() != Some(&class) {
            self.fail.verdicts.push(class);
        }
        if v == Verdict::Take {
            // As `node::take_control`: a term above any it has seen.
            let seen = self.fail.beacon_of[i]
                .iter()
                .flatten()
                .map(|(t, _)| *t)
                .max()
                .unwrap_or(0);
            let term = self.fail.terms[i].max(seen) + 1;
            self.fail.terms[i] = term;
            self.fail.took_at.get_or_insert(now);
            self.fail.took.push(i);
            self.take_over(now, i, false);
        }
    }

    fn send(&mut self, now: f64, from: usize, to: usize, w: Wire) {
        if self.dead[from] || self.dead[to] {
            return;
        }
        let link = if to == self.primary {
            self.net.up
        } else {
            self.net.down
        };
        if self
            .silence
            .is_some_and(|(who, a, b)| (who == to || who == from) && now >= a && now < b)
        {
            return;
        }
        if self.fail.cuts.iter().any(|&(x, y, a, b)| {
            ((x, y) == (from, to) || (y, x) == (from, to)) && now >= a && now < b
        }) {
            return;
        }
        let Some(mut d) = link.delay(&mut self.rng) else {
            return;
        };
        if matches!(w, Wire::State(_)) && self.state_delay > 0.0 {
            d += self.rng.range(0.0, self.state_delay);
        }
        if let Wire::Command(_) = &w {
            self.commands += 1;
            if self
                .lose_commands
                .is_some_and(|(who, a, b)| who == to && now >= a && now < b)
            {
                return;
            }
            if let Some((who, extra)) = self.late
                && who == to
            {
                d += extra;
                self.late = None;
            }
        }
        self.wires.push(now + d, (from, to, w));
    }

    /// The operator does these at these true times.
    fn acts(&mut self, acts: &[(f64, Act)]) {
        for a in acts {
            self.q.push(a.0, Ev::Act(self.script.len()));
            self.script.push(*a);
        }
    }

    /// Run until true time `end`.
    fn run(&mut self, end: f64) {
        loop {
            let next_q = self.q.peek_time();
            let next_w = self.wires.peek_time();
            let t = match (next_q, next_w) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => break,
            };
            if t > end {
                break;
            }
            if next_w == Some(t) {
                let (now, (from, to, w)) = self.wires.pop().unwrap();
                if let Some(b) = self.frozen_until(to, now) {
                    // Read just after it goes on (its first pass comes before
                    // what waited on its sockets).
                    self.wires.push(b + 0.005, (from, to, w));
                    continue;
                }
                self.deliver(now, from, to, w);
            } else {
                let (now, ev) = self.q.pop().unwrap();
                self.event(now, ev);
            }
        }
    }

    fn deliver(&mut self, now: f64, from: usize, to: usize, w: Wire) {
        if !self.fail.heard.is_empty() && !self.dead[to] {
            self.fail.heard[to][from] = Some(now);
        }
        let show = &self.ts.show;
        match w {
            Wire::Beacon {
                term,
                leads,
                primary_ago,
            } => {
                if self.dead[to] {
                    return;
                }
                self.fail.said[to][from] = primary_ago;
                self.fail.beacon_of[to][from] = Some((term, leads));
                // A computer that runs the show hears one with a higher term
                // that runs it too, or the same term and a higher id: it steps
                // down (`node::judge`'s tie by id).
                let newer =
                    term > self.fail.terms[to] || (term == self.fail.terms[to] && from > to);
                if leads && self.nodes[to].leader.is_some() && newer {
                    self.fail.terms[to] = term;
                    self.fail.follows[to] = from;
                    self.fail.stepped_down = Some(now);
                    self.q.push(now, Ev::StepDown(to));
                } else if leads
                    && self.nodes[to].leader.is_none()
                    && term > self.fail.terms[to]
                    && !self.fail.adopting[to]
                {
                    // A follower follows it once its session is made.
                    self.fail.adopting[to] = true;
                    self.q
                        .push(now + self.fail.adopt_delay, Ev::Adopt(to, from, term));
                }
            }
            Wire::Leaving => {
                if !self.dead[to] {
                    self.fail.left[to] = Some(from);
                }
            }
            Wire::Clock(bytes) => match ClockMsg::decode(&bytes) {
                Ok(ClockMsg::ClockAsk { seq, t1 }) => {
                    // Only the primary answers (an ask that reached a node
                    // that has stepped down meanwhile goes unanswered).
                    if to != self.primary || self.dead[to] {
                        return;
                    }
                    let t2 = self.nodes[to].shared(now).unwrap_or(0.0);
                    let reply = ClockMsg::ClockReply {
                        seq,
                        t1,
                        t2,
                        t3: t2 + 0.000_03,
                    }
                    .encode();
                    self.send(now, to, from, Wire::Clock(reply));
                }
                Ok(ClockMsg::ClockReply { seq, t1, t2, t3 }) => {
                    let n = &mut self.nodes[to];
                    if let Some(i) = n.asks.iter().position(|a| *a == (seq, t1)) {
                        n.asks.remove(i);
                        let t4 = n.clock.local(now);
                        if let Some(e) = n.est.as_mut() {
                            e.update(Exchange { t1, t2, t3, t4 }, t4);
                        }
                    }
                }
                _ => {}
            },
            Wire::Command(t) => {
                // Only the primary it follows is listened to (as the app
                // takes `Play` only from `me.primary`).
                if from != self.primary {
                    return;
                }
                let n = &mut self.nodes[to];
                let Some(f) = n.follower.as_mut() else { return };
                let (epoch, seq) = f.receive(t, &mut n.engine, show);
                self.send(now, to, from, Wire::Ack(epoch, seq));
            }
            Wire::Ack(epoch, seq) => {
                if let Some(l) = self.nodes[to].leader.as_mut() {
                    l.ack(id(from), epoch, seq);
                }
            }
            Wire::Outside(b) => {
                if from != self.primary {
                    return;
                }
                if let Some(f) = self.nodes[to].follower.as_mut() {
                    f.heard_outside(b);
                }
            }
            Wire::Masters(b) => {
                if from != self.primary {
                    return;
                }
                if let Some(f) = self.nodes[to].follower.as_mut() {
                    f.heard_masters(b);
                }
            }
            Wire::State(mut s) => {
                if from != self.primary {
                    return;
                }
                for c in &mut s.cues {
                    let j = if self.state_jitter > 0.0 {
                        self.rng.range(-self.state_jitter, self.state_jitter)
                    } else {
                        0.0
                    };
                    c.anchor += self.state_offset + j;
                }
                if let Some(f) = self.nodes[to].follower.as_mut() {
                    if !f.has_done(&s)
                        && (s.cues.iter().any(|c| !c.stopping)
                            || s.runs.iter().any(|r| r.anchor.is_some()))
                    {
                        self.uncompared[to] += 1;
                    }
                    f.heard(*s);
                }
            }
        }
    }

    fn event(&mut self, now: f64, ev: Ev) {
        match ev {
            Ev::Tick(i) => self.tick(now, i),
            Ev::Ask(i) => {
                if self.dead[i] || self.nodes[i].est.is_none() {
                    // Dead, or the primary now: it asks no more.
                    return;
                }
                let to = self.primary;
                let n = &mut self.nodes[i];
                let locked = n.est.as_ref().is_some_and(|e| e.locked());
                let every = if locked { 0.5 } else { 0.1 };
                n.seq += 1;
                let t1 = n.clock.local(now);
                n.asks.push((n.seq, t1));
                let bytes = ClockMsg::ClockAsk { seq: n.seq, t1 }.encode();
                self.q.push(now + every, Ev::Ask(i));
                self.send(now, i, to, Wire::Clock(bytes));
            }
            Ev::Act(k) => {
                let (_, act) = self.script[k];
                let key = TimelineKey::Group(self.ts.group);
                let send = self.send_cue;
                let screen = self.screen;
                let (e, show) = (&mut self.nodes[self.primary].engine, &self.ts.show);
                match act {
                    Act::Go => e.go(show),
                    Act::Fire => e.fire(show, self.ts.cue),
                    Act::RunTimeline => e.timeline_go_one(show, key),
                    Act::Seek(pos) => e.timeline_seek(show, key, pos, true),
                    Act::Pause => {
                        e.timeline_pause(show, key, PauseFreeze::Everything, &[], false, true)
                    }
                    Act::StopAll => e.stop_all(0.0),
                    Act::FireSend => {
                        if let Some(c) = send {
                            e.fire(show, c)
                        }
                    }
                    Act::FireScreen => {
                        if let Some((c, _)) = screen {
                            e.fire(show, c)
                        }
                    }
                    Act::Paused(p) => e.set_paused(p),
                    Act::Audition => {
                        self.audition.cue(show, e, None, self.ts.cue);
                        if let Some(c) = send {
                            self.audition.cue(show, e, None, c);
                        }
                    }
                    Act::FireCue(c) => e.fire(show, c),
                    Act::Opacity(c, v) => {
                        e.set_from_outside(c, crate::show::ValueTarget::Opacity, v, true);
                    }
                    Act::SetX(c, v) => {
                        e.set_from_outside(c, crate::show::ValueTarget::X, v, true);
                    }
                    Act::FadeOutCue(c) => e.fade_out_cue(show, c),
                    Act::Choose(set, choice) => e.choose(show, set, choice),
                    Act::Master(m, level, off) => {
                        e.set_master(m, level, off);
                    }
                }
            }
            Ev::Restart(i) => {
                let c = self.nodes[i].clock;
                let mut fresh = Node::new(c, false, &mut self.rng);
                fresh.phase = self.nodes[i].phase;
                fresh.k = self.nodes[i].k;
                fresh.hz = self.nodes[i].hz;
                self.nodes[i] = fresh;
            }
            Ev::Sample => {
                self.q.push(now + SAMPLE, Ev::Sample);
                self.sample(now);
            }
            Ev::TakeOver(i, kill) => self.take_over(now, i, kill),
            Ev::Beacon(i) => {
                self.q.push(now + 1.0, Ev::Beacon(i));
                if self.dead[i] || self.frozen(i, now) {
                    return;
                }
                let leads = self.nodes[i].leader.is_some();
                let p = self.fail.follows[i];
                let primary_ago = (!leads).then(|| self.fail.heard[i][p].map_or(now, |t| now - t));
                let term = self.fail.terms[i];
                for to in (0..self.nodes.len()).filter(|k| *k != i) {
                    self.send(
                        now,
                        i,
                        to,
                        Wire::Beacon {
                            term,
                            leads,
                            primary_ago,
                        },
                    );
                }
            }
            Ev::Adopt(j, p, term) => {
                self.fail.adopting[j] = false;
                if self.nodes[j].leader.is_none() && term > self.fail.terms[j] {
                    self.fail.terms[j] = term;
                    self.fail.follows[j] = p;
                }
            }
            Ev::Thaw(i) => {
                // Its ticks go on from now (not every one it missed).
                let n = &mut self.nodes[i];
                let local = n.clock.local(now);
                n.k = ((local - n.clock.local(0.0) - n.phase) * n.hz).max(0.0) as u64;
                self.q.push(now, Ev::Tick(i));
            }
            Ev::Leave(j) => {
                for to in (0..self.nodes.len()).filter(|k| *k != j) {
                    self.send(now, j, to, Wire::Leaving);
                }
                self.dead[j] = true;
            }
            Ev::StepDown(j) => {
                let n = &mut self.nodes[j];
                // What it hadn't done yet it does now, as `app/play.rs` does
                // (the new primary let its copies go).
                if let Some(mut l) = n.leader.take() {
                    l.step(&mut n.engine, &self.ts.show, f64::INFINITY);
                }
                n.est = Some(SharedClock::default());
                n.cont = None;
                n.follower = Some(Follower::default());
                n.engine.net_set_mode(NetMode::Follower);
                self.q.push(now, Ev::Ask(j));
            }
            Ev::Return(j) => {
                let c = self.nodes[j].clock;
                let mut fresh = Node::new(c, false, &mut self.rng);
                fresh.phase = self.nodes[j].phase;
                fresh.k = self.nodes[j].k;
                fresh.hz = self.nodes[j].hz;
                self.nodes[j] = fresh;
                self.dead[j] = false;
                self.q.push(now, Ev::Tick(j));
                self.q.push(now, Ev::Ask(j));
            }
        }
    }

    /// Backup `i` takes control (D7), as `app/play.rs` makes it: its shared
    /// clock carried on as the primary's, a leader with a new epoch, the old
    /// primary's commands still to come let go, the engine as it is.
    fn take_over(&mut self, now: f64, i: usize, kill: bool) {
        let old = self.primary;
        if kill {
            self.dead[old] = true;
        }
        let n = &mut self.nodes[i];
        let local = n.clock.local(now);
        let est = n.est.take().expect("a follower");
        let shared = est.now(local).expect("a clock").time;
        n.cont = Some(crate::net::time::Continued {
            local,
            shared,
            rate: est.rate(),
        });
        let _let_go = n.follower.take().map(|mut f| f.take_queue());
        n.engine.net_set_mode(NetMode::Primary);
        n.leader = Some(Leader::new(100 + i as u64));
        self.primary = i;
        if let Some(f) = self.fail.follows.get_mut(i) {
            *f = i;
        }
    }

    fn tick(&mut self, now: f64, i: usize) {
        if self.dead[i] {
            return;
        }
        if let Some(b) = self.frozen_until(i, now) {
            // Stalled: no more ticks until it goes on (`Ev::Thaw`).
            self.q.push(b, Ev::Thaw(i));
            return;
        }
        self.judge_takeover(now, i);
        let followers: Vec<NodeId> = (0..self.nodes.len())
            .filter(|k| *k != i && !self.dead[*k])
            .map(id)
            .collect();
        let lead = self.lead;
        let show = &self.ts.show;
        let n = &mut self.nodes[i];
        n.k += 1;
        let next = n
            .clock
            .true_at(n.clock.local(0.0) + n.phase + n.k as f64 / n.hz);
        self.q.push(next.max(now), Ev::Tick(i));
        let local = n.clock.local(now);
        let dt = n.last_local.map_or(0.0, |l| local - l);
        n.last_local = Some(local);
        // The masters glide by this computer's own clock, as the app does.
        n.engine.masters_glide(dt);
        let mut outs = Vec::new();
        if let Some(l) = n.leader.as_mut() {
            // Its own clock, or the one it carried on.
            let local = n.cont.map_or(local, |c| c.at(local));
            let cmds = n.engine.net_take();
            outs.extend(l.issue(cmds, local, lead, &followers));
            outs.extend(l.resend(local));
            l.step(&mut n.engine, show, local);
            if let Some(s) = l.beat(&n.engine, 1, local) {
                outs.push(Out::State(Box::new(s)));
            }
            if let Some(b) = l.outside(&n.engine, 1, local) {
                outs.push(Out::Outside(b));
            }
            if let Some(b) = l.masters(&n.engine, local) {
                outs.push(Out::Masters(b));
            }
        } else if let Some(f) = n.follower.as_mut() {
            let shared = n
                .est
                .as_ref()
                .and_then(|e| e.now(local))
                .filter(|s| s.locked || n.engine.net_shared_time().is_some())
                .map(|s| s.time);
            f.step(&mut n.engine, show, shared, dt, Some(1));
            // Its cue moves on by the time gone, every tick (R21).
            let cue = n
                .engine
                .active
                .iter()
                .find(|a| a.cue_id == self.ts.cue)
                .map(|a| a.elapsed);
            if let (Some(c), Some((l, was))) = (cue, self.last_cue[i]) {
                self.ticks_seen[i] += 1;
                if ((c - was) - (local - l)).abs() > 0.5 / TICK_HZ {
                    self.jumps[i].push(now);
                }
            }
            self.last_cue[i] = cue.map(|c| (local, c));
        }
        if let Some((_, sid)) = self.screen
            && let (Some(at), Some(p)) = (n.engine.net_shared_time(), n.engine.screen_at(sid))
        {
            self.screen_log[i].push((at, p.position[0]));
        }
        let src = n.shared(now);
        if let Some(src) = src {
            let cue = n
                .engine
                .active
                .iter()
                .find(|a| a.cue_id == self.ts.cue && matches!(a.kind, ActiveKind::Wait))
                .map(|a| a.elapsed);
            let run = n
                .engine
                .timeline_clock(TimelineKey::Group(self.ts.group))
                .and_then(|(s, p)| match s {
                    RunState::Stopped => None,
                    s => Some((p, s == RunState::Running)),
                });
            n.note = Some((src, cue, run));
        }
        for o in outs {
            match o {
                Out::Command(to, t) => {
                    let tos: Vec<usize> = match to {
                        Some(to) => vec![to.0 as usize],
                        None => (0..self.nodes.len()).filter(|k| *k != i).collect(),
                    };
                    for to in tos {
                        self.send(now, i, to, Wire::Command(t.clone()));
                    }
                }
                Out::State(s) => {
                    self.beats_sent.push(now);
                    for to in (0..self.nodes.len()).filter(|k| *k != i) {
                        self.send(now, i, to, Wire::State(s.clone()));
                    }
                }
                Out::Outside(b) => {
                    for to in (0..self.nodes.len()).filter(|k| *k != i) {
                        self.send(now, i, to, Wire::Outside(b.clone()));
                    }
                }
                Out::Masters(b) => {
                    for to in (0..self.nodes.len()).filter(|k| *k != i) {
                        self.send(now, i, to, Wire::Masters(b.clone()));
                    }
                }
            }
        }
    }

    /// The cue's and the timeline's time on each computer at true time `now`.
    fn times(&self, now: f64) -> Vec<(Option<f64>, Option<f64>)> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(k, _)| !self.dead[*k])
            .map(|(_, n)| {
                let (Some((src, cue, run)), Some(at)) = (n.note, n.shared(now)) else {
                    return (None, None);
                };
                let gone = at - src;
                (
                    cue.map(|c| c + gone),
                    run.map(|(p, running)| if running { p + gone } else { p }),
                )
            })
            .collect()
    }

    fn sample(&mut self, now: f64) {
        if now < self.judge_from || self.skip.iter().any(|(a, b)| now >= *a && now < *b) {
            return;
        }
        let times = self.times(now);
        for pick in [0usize, 1] {
            let v: Vec<Option<f64>> = times
                .iter()
                .map(|t| if pick == 0 { t.0 } else { t.1 })
                .collect();
            // Present on all or none (a start a moment apart is judged by the
            // frames once it is up everywhere).
            if v.iter().all(Option::is_some) {
                let f: Vec<i64> = v.iter().map(|t| frame(t.unwrap_or(0.0))).collect();
                let d = f.iter().max().unwrap_or(&0) - f.iter().min().unwrap_or(&0);
                // Either side of a jump (a seek done at one tick here and the
                // next there): counted apart, as the trial does.
                if d as f64 > 0.5 * TICK_HZ {
                    self.straddles += 1;
                    continue;
                }
                self.samples += 1;
                let secs: Vec<f64> = v.iter().map(|t| t.unwrap_or(0.0)).collect();
                let gap = secs.iter().copied().fold(f64::NEG_INFINITY, f64::max)
                    - secs.iter().copied().fold(f64::INFINITY, f64::min);
                if gap > self.worst_gap {
                    self.worst_gap = gap;
                }
                if d > self.worst {
                    self.worst = d;
                    self.worst_at = now;
                }
            }
        }
    }

    /// Everyone locked by true time `t`?
    fn locked(&self, t: f64) -> bool {
        self.nodes
            .iter()
            .enumerate()
            .all(|(k, n)| self.dead[k] || n.shared(t).is_some())
    }
}

fn id(i: usize) -> NodeId {
    NodeId(i as u64)
}

/// A show in which every follower's cue and timeline match the primary's.
fn all_have(w: &World, now: f64, cue: bool, run: Option<RunState>) -> bool {
    let key = TimelineKey::Group(w.ts.group);
    w.nodes.iter().enumerate().all(|(k, n)| {
        if w.dead[k] {
            return true;
        }
        let has_cue = n.engine.active.iter().any(|a| a.cue_id == w.ts.cue);
        let state = n
            .engine
            .timeline_clock(key)
            .map_or(RunState::Stopped, |(s, _)| s);
        let _ = now;
        has_cue == cue
            && run.is_none_or(|r| std::mem::discriminant(&r) == std::mem::discriminant(&state))
    })
}

/// GO, a timeline run, a seek, a pause and GO again, then Stop All, on two
/// followers over a show LAN: the frames agree to within one throughout.
#[test]
fn three_computers_keep_one_frame_through_go_seek_pause_and_stop_all() {
    let mut w = World::new(2, Network::wired(), 11);
    // Lock first (a few seconds of simulated time).
    w.run(5.0);
    assert!(w.locked(5.0), "the followers didn't lock");
    w.judge_from = 5.0;
    w.acts(&[
        (5.5, Act::Fire),
        (5.5, Act::RunTimeline),
        (20.0, Act::Seek(100.0)),
        (30.0, Act::Pause),
        (35.0, Act::RunTimeline),
        (45.0, Act::StopAll),
    ]);
    // (The script's acts are pushed by `run`; the earlier run had none.)
    w.run(44.0);
    assert!(all_have(&w, 44.0, true, Some(RunState::Running)));
    assert!(w.samples > 1000, "{}", w.samples);
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    // The seek and the pause were by the shared clock: the timeline's clock
    // is past 100 s on all, and stood the same while paused.
    let key = TimelineKey::Group(w.ts.group);
    for n in &w.nodes {
        let (s, pos) = n.engine.timeline_clock(key).unwrap();
        assert_eq!(s, RunState::Running);
        assert!(pos > 105.0 && pos < 120.0, "{pos}");
    }
    w.run(47.0);
    assert!(all_have(&w, 47.0, false, Some(RunState::Stopped)));
    // No follower had anything to correct: the commands did it all.
    for n in &w.nodes[1..] {
        let f = n.follower.as_ref().unwrap();
        assert_eq!(f.corrections, 0, "{:?}", f.corrected);
    }
}

/// GO on the primary's playhead reaches a follower as GO with that playhead,
/// and both move it on alike.
#[test]
fn go_moves_every_playhead_alike() {
    let mut w = World::new(1, Network::wired(), 3);
    w.run(4.0);
    for n in &mut w.nodes {
        n.engine.playhead = Some(w.ts.cue);
    }
    w.acts(&[(4.5, Act::Go)]);
    w.run(6.0);
    let p: Vec<_> = w.nodes.iter().map(|n| n.engine.playhead).collect();
    assert_eq!(p[0], p[1]);
    assert!(all_have(&w, 6.0, true, None));
}

/// A command that arrives after its time starts the cue part way, where it
/// would have been: the follower's cue is a frame or less from the primary's.
#[test]
fn a_late_command_is_placed_where_it_would_have_been() {
    let mut w = World::new(1, Network::wired(), 5);
    w.run(4.0);
    w.judge_from = 4.0;
    w.lead = 0.05;
    // Held up 200 ms: 150 past its time (more, and the heartbeat would have
    // started it first: `a_lost_command_is_recovered_by_the_heartbeat`).
    w.late = Some((1, 0.2));
    w.acts(&[(4.5, Act::Fire)]);
    // Judged once it is up everywhere (the follower has it from 4.95 s).
    w.skip = vec![(4.0, 5.0)];
    w.run(10.0);
    assert!(all_have(&w, 10.0, true, None));
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    let f = w.nodes[1].follower.as_ref().unwrap();
    assert_eq!(f.corrections, 0, "{:?}", f.corrected);
}

/// Commands lost on the way are made good by the heartbeat: the cue and the
/// timeline start on the follower part way, and stay within a frame after.
#[test]
fn a_lost_command_is_recovered_by_the_heartbeat() {
    let mut w = World::new(1, Network::wired(), 9);
    w.run(4.0);
    w.lose_commands = Some((1, 4.0, 20.0));
    w.acts(&[(4.5, Act::Fire), (4.5, Act::RunTimeline)]);
    w.run(8.0);
    assert!(all_have(&w, 8.0, true, Some(RunState::Running)));
    let f = w.nodes[1].follower.as_ref().unwrap();
    assert!(f.corrections >= 2, "{:?}", f.corrected);
    w.judge_from = 8.0;
    w.run(15.0);
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    // And a seek lost too is made good.
    w.acts(&[(15.5, Act::Seek(300.0))]);
    w.skip = vec![(15.5, 18.0)];
    w.run(25.0);
    let key = TimelineKey::Group(w.ts.group);
    let pos = w.nodes[1].engine.timeline_clock(key).unwrap().1;
    assert!(pos > 305.0, "{pos}");
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
}

/// A follower that starts again mid-cue and mid-timeline (a crash, a display
/// computer switched on late) comes up in step from the heartbeat alone.
#[test]
fn a_follower_restarted_mid_show_catches_up() {
    let mut w = World::new(2, Network::wired(), 21);
    w.run(4.0);
    w.acts(&[(4.5, Act::Fire), (4.5, Act::RunTimeline)]);
    w.run(20.0);
    w.q.push(20.0, Ev::Restart(2));
    w.run(21.0);
    assert!(w.nodes[2].engine.active.is_empty());
    // Locked again, then two heartbeats to act.
    w.run(30.0);
    assert!(all_have(&w, 30.0, true, Some(RunState::Running)));
    w.judge_from = 30.0;
    w.run(40.0);
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    let f = w.nodes[2].follower.as_ref().unwrap();
    assert!(f.in_step);
    // Paused on the primary: it pauses with it, at the same place.
    w.acts(&[(40.5, Act::Pause)]);
    w.run(45.0);
    let key = TimelineKey::Group(w.ts.group);
    let pos: Vec<f64> = w
        .nodes
        .iter()
        .map(|n| n.engine.timeline_clock(key).unwrap().1)
        .collect();
    assert!((pos[0] - pos[2]).abs() < 1.0 / 60.0, "{pos:?}");
}

/// On Wi-Fi with its lead, the frames still agree within one.
#[test]
fn on_wifi_with_its_lead_the_frames_agree_within_one() {
    let mut w = World::new(2, Network::wifi(), 33);
    w.lead = lead_for(Some(0.03), true);
    w.run(10.0);
    assert!(w.locked(10.0));
    w.judge_from = 10.0;
    w.acts(&[
        (10.5, Act::Fire),
        (10.5, Act::RunTimeline),
        (30.0, Act::Seek(50.0)),
    ]);
    w.run(60.0);
    assert!(all_have(&w, 60.0, true, Some(RunState::Running)));
    assert!(w.straddles <= 2, "{}", w.straddles);
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
}

#[test]
fn a_show_goes_in_pieces_and_comes_back_whole() {
    let json: String = "é{\"cues\":[]}".repeat(SHOW_PART / 3);
    let parts = show_parts(3, &json);
    assert!(parts.len() > 1);
    let mut a = ShowAssembly::default();
    let mut got = None;
    // Out of order, and an old version's piece in the middle is ignored.
    let mut ps = parts.clone();
    ps.reverse();
    for (k, p) in ps.into_iter().enumerate() {
        if k == 1 {
            let mut old = show_parts(2, "{}")[0].clone();
            old.parts = 9;
            assert!(a.take(old).is_none());
        }
        got = got.or(a.take(p));
    }
    let (v, h, back) = got.expect("whole");
    assert_eq!((v, h), (3, show_hash(&json)));
    assert_eq!(back, json);
}

#[test]
fn the_lead_follows_the_round_trip() {
    assert_eq!(lead_for(None, false), LEAD_MIN);
    assert_eq!(lead_for(Some(0.002), false), LEAD_MIN);
    assert!((lead_for(Some(0.03), false) - 0.13).abs() < 1e-9);
    assert_eq!(lead_for(Some(1.0), false), LEAD_MAX);
    assert_eq!(lead_for(Some(0.002), true), 0.3);
}

#[test]
fn commands_and_heartbeats_go_over_the_session_and_back() {
    use crate::net::proto::{self, Msg};
    let t = Timed {
        epoch: 1,
        seq: 2,
        at: 3.5,
        cmd: Command::TimelinePause {
            key: TimelineKey::List(2),
            freeze: PauseFreeze::Everything,
            clips: vec![CueId(4)],
            live: true,
            waits_for_go: false,
        },
    };
    let s = PlayState {
        seq: 2,
        cues: vec![CueNow {
            cue: CueId(1),
            anchor: 9.0,
            stopping: false,
            sound: None,
            left: Vec::new(),
        }],
        runs: vec![RunNow {
            key: TimelineKey::Group(CueId(5)),
            state: RunWord::Running,
            pos: 1.0,
            anchor: Some(8.0),
        }],
        ..Default::default()
    };
    for m in [
        Msg::Play(Box::new(t)),
        Msg::PlayAck { epoch: 1, seq: 2 },
        Msg::PlayState(Box::new(s)),
        Msg::ShowPart(Box::new(show_parts(1, "{}")[0].clone())),
        Msg::Restart,
        Msg::StartAtLogin { on: true },
    ] {
        let frame = proto::encode(&m);
        assert_eq!(proto::decode(&frame[4..]).unwrap(), m);
    }
}

/// Send cues are the primary's alone (ruling R8): fired on the primary with
/// two followers present, the message goes once.
#[test]
fn a_send_cue_fires_once_with_two_followers() {
    use crate::show::CueType;
    let mut show = Show::default();
    let c = show.make_cue(CueType::Send, None, 0);
    let id = c.id;
    show.cues.push(c);
    let mut p = Engine::for_tests();
    p.net_set_mode(NetMode::Primary);
    let mut f: Vec<(Engine, Follower)> = (0..2)
        .map(|_| {
            let mut e = Engine::for_tests();
            e.net_set_mode(NetMode::Follower);
            (e, Follower::default())
        })
        .collect();
    let mut leader = Leader::new(1);
    p.tick_shared(&show, 10.0);
    for (e, _) in &mut f {
        e.tick_shared(&show, 10.0);
    }
    // The operator fires it; a follower's own input is dropped.
    p.fire(&show, id);
    f[0].0.fire(&show, id);
    assert_eq!(p.net_sent(), 0, "caught, not done yet");
    let outs = leader.issue(p.net_take(), 10.0, 0.05, &[NodeId(1), NodeId(2)]);
    for o in outs {
        if let Out::Command(None, t) = o {
            for (e, fo) in &mut f {
                fo.receive(t.clone(), e, &show);
            }
        }
    }
    leader.step(&mut p, &show, 10.1);
    for (e, fo) in &mut f {
        fo.step(e, &show, Some(10.1), 0.0, Some(1));
    }
    assert_eq!(p.net_sent(), 1);
    for (e, _) in &f {
        assert_eq!(e.net_sent(), 0);
    }
}

// ---- Take control (stage 5) ----

/// A world of three (0 the primary, 1 the backup, 2 a display computer) with
/// a send cue, locked, a cue and a timeline playing from 5.5 s.
fn three_playing(seed: u64) -> World {
    use crate::show::CueType;
    let mut w = World::new(2, Network::wired(), seed);
    let s =
        w.ts.show
            .make_cue(CueType::Send, None, w.ts.show.cues.len());
    w.send_cue = Some(s.id);
    w.ts.show.cues.push(s);
    w.run(5.0);
    assert!(w.locked(5.0), "the followers didn't lock");
    w.judge_from = 5.0;
    w.acts(&[(5.5, Act::Fire), (5.5, Act::RunTimeline)]);
    w
}

fn sent(w: &World) -> usize {
    w.nodes.iter().map(|n| n.engine.net_sent()).sum()
}

/// The backup takes control mid-show while the primary dies: the cue and the
/// timeline play on everywhere without a jump (the display stays within a
/// frame of the new primary), the new primary's seek and send cue work and a
/// send cue fires once; the old primary, back from nothing, follows.
#[test]
fn the_backup_takes_control_mid_show_and_nothing_jumps() {
    let mut w = three_playing(41);
    w.acts(&[(10.0, Act::FireSend)]);
    w.run(20.0);
    assert!(all_have(&w, 20.0, true, Some(RunState::Running)));
    assert_eq!(sent(&w), 1, "the send cue went once, from the primary");
    let before = w.worst;
    // The primary dies and the backup takes control. (In life the press
    // comes some seconds later; the display plays on by its clock meanwhile:
    // `the_display_plays_on_while_nobody_runs_the_show`.)
    w.q.push(20.0, Ev::TakeOver(1, true));
    w.run(40.0);
    assert_eq!(w.primary, 1);
    assert!(all_have(&w, 40.0, true, Some(RunState::Running)));
    eprintln!(
        "take control: worst {} frames apart (before: {before}), largest gap {:.3} ms over {} samples",
        w.worst,
        w.worst_gap * 1000.0,
        w.samples
    );
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    assert!(w.worst_gap < 1.0 / 60.0, "{} s", w.worst_gap);
    // The display had nothing to put right: the clock carried on.
    let f = w.nodes[2].follower.as_ref().unwrap();
    assert_eq!(f.corrections, 0, "{:?}", f.corrected);
    assert!(f.in_step);
    // The new primary runs the show: a seek and a send, done everywhere once.
    w.acts(&[(41.0, Act::Seek(200.0)), (41.0, Act::FireSend)]);
    w.skip = vec![(40.9, 41.5)];
    w.run(50.0);
    assert_eq!(
        sent(&w),
        2,
        "the second send went once, from the new primary"
    );
    let key = TimelineKey::Group(w.ts.group);
    for k in [1, 2] {
        let pos = w.nodes[k].engine.timeline_clock(key).unwrap().1;
        assert!(pos > 205.0 && pos < 215.0, "{k}: {pos}");
    }
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    // The old primary comes back from nothing: it follows the new one and
    // catches up from its heartbeats.
    w.q.push(50.0, Ev::Return(0));
    w.skip.push((50.0, 60.0));
    w.run(70.0);
    assert!(all_have(&w, 70.0, true, Some(RunState::Running)));
    assert!(w.nodes[0].follower.as_ref().unwrap().in_step);
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    // (Its engine is a new one: it counts from 0.)
    assert_eq!(
        w.nodes[0].engine.net_sent(),
        0,
        "nothing sent by the old primary"
    );
    assert_eq!(w.nodes[1].engine.net_sent(), 1);
}

/// Nobody runs the show for a while (the primary died, the backup's operator
/// hasn't pressed yet): the display and the backup play on by their clocks,
/// still within a frame of each other.
#[test]
fn the_display_plays_on_while_nobody_runs_the_show() {
    let mut w = three_playing(45);
    w.run(20.0);
    w.dead[0] = true;
    w.run(30.0);
    assert!(all_have(&w, 30.0, true, Some(RunState::Running)));
    w.q.push(30.0, Ev::TakeOver(1, false));
    w.run(45.0);
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    assert!(w.worst_gap < 1.0 / 60.0, "{} s", w.worst_gap);
}

/// The old primary is still there when the backup takes control: it steps
/// down when it hears the new one. A send cue fired just before fires once:
/// the old primary does what it had still to do as it steps down, the new one
/// lets its copy go.
#[test]
fn an_old_primary_still_there_steps_down_and_a_send_fires_once() {
    let mut w = three_playing(43);
    w.run(10.0);
    w.acts(&[(10.0, Act::FireSend)]);
    // Taken over 10 ms after the press (its time is 50 ms after it), the old
    // primary hearing the new one 20 ms after that.
    w.q.push(10.01, Ev::TakeOver(1, false));
    w.q.push(10.03, Ev::StepDown(0));
    w.run(20.0);
    assert_eq!(sent(&w), 1);
    assert_eq!(w.nodes[0].engine.net_sent(), 1, "the old primary's");
    assert!(all_have(&w, 20.0, true, Some(RunState::Running)));
    w.judge_from = 20.0;
    w.run(30.0);
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    for k in [0, 2] {
        let f = w.nodes[k].follower.as_ref().unwrap();
        assert!(f.in_step, "{k}");
    }
    // Stepped down a while later instead (after the send's time): still once.
    let mut w = three_playing(44);
    w.run(10.0);
    w.acts(&[(10.0, Act::FireSend)]);
    w.q.push(10.01, Ev::TakeOver(1, false));
    w.q.push(10.5, Ev::StepDown(0));
    w.run(20.0);
    assert_eq!(sent(&w), 1);
}

// ---- R21: the network is a reference, never something a picture waits for ----

/// Plays the cue on a primary and one follower from 4.5 s.
fn playing_one(seed: u64, net: Network, set: impl FnOnce(&mut World)) -> World {
    let mut w = World::new(1, net, seed);
    set(&mut w);
    w.run(4.0);
    w.acts(&[(4.5, Act::Fire)]);
    w
}

/// The follower's cue moved on by exactly the time gone at every tick after
/// `from` (no jump, no stall), and was looked at for most of them.
fn smooth(w: &World, from: f64) {
    let jumps: Vec<&f64> = w.jumps[1].iter().filter(|t| **t >= from).collect();
    assert!(jumps.is_empty(), "the picture jumped or stood at {jumps:?}");
    assert!(w.ticks_seen[1] > 600, "{}", w.ticks_seen[1]);
}

/// A primary whose heartbeats say its cues began a little early or late,
/// at random (up to 10 ms either way): nothing is put right, ever.
#[test]
fn heartbeats_that_jitter_never_move_the_picture() {
    let mut w = playing_one(41, Network::wired(), |w| w.state_jitter = 0.010);
    w.run(40.0);
    smooth(&w, 5.5);
    let f = w.nodes[1].follower.as_ref().unwrap();
    assert_eq!(f.corrections, 0, "{:?}", f.corrected);
}

/// A primary that says its cue began a steady 118 ms off (as 0.24.1 did for
/// a sound, by its sound device): put right once at most, never sought, and
/// never again however long it goes on.
#[test]
fn a_steady_difference_is_put_right_once_and_never_again() {
    let mut w = playing_one(43, Network::wired(), |w| w.state_offset = 0.118);
    w.run(30.0);
    let f = w.nodes[1].follower.as_ref().unwrap();
    assert_eq!(f.corrections, 1, "{:?}", f.corrected);
    assert!(f.corrected[0].contains("moved"), "{:?}", f.corrected);
    assert!(f.in_step, "it agrees with what it was told");
    // Told otherwise again (the 118 ms gone): it differs, and says so, but
    // the cue is not moved a second time.
    w.state_offset = 0.0;
    w.run(60.0);
    let f = w.nodes[1].follower.as_ref().unwrap();
    assert_eq!(f.corrections, 1, "{:?}", f.corrected);
    assert!(!f.in_step);
    // One jump of 118 ms (7 frames) when it was put right, and none after.
    assert_eq!(w.jumps[1].len(), 1, "{:?}", w.jumps[1]);
    smooth(&w, w.jumps[1][0] + 0.001);
}

/// A follower that hears nothing from the primary for 5 s (no heartbeat, no
/// clock reply) plays on by its own clock, and is still in step after.
#[test]
fn five_seconds_of_silence_changes_nothing_on_the_screen() {
    let mut w = playing_one(47, Network::wired(), |w| w.silence = Some((1, 15.0, 20.0)));
    w.judge_from = 6.0;
    w.run(40.0);
    smooth(&w, 5.5);
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    let f = w.nodes[1].follower.as_ref().unwrap();
    assert_eq!(f.corrections, 0, "{:?}", f.corrected);
}

/// Heartbeats held up by up to 300 ms, so that they come late, out of order
/// and in bursts: nothing visible changes.
#[test]
fn late_and_bunched_heartbeats_change_nothing_on_the_screen() {
    let mut w = playing_one(53, Network::wired(), |w| w.state_delay = 0.3);
    w.judge_from = 6.0;
    w.run(40.0);
    smooth(&w, 5.5);
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    let f = w.nodes[1].follower.as_ref().unwrap();
    assert_eq!(f.corrections, 0, "{:?}", f.corrected);
}

// ---- Second test, item 8: the follower's clock put back a long way ----

/// What the app does when its shared clock was put back (`SharedNow::jumps`): the
/// engine's shared times move with it (`net_shift_shared`), and a cue and a
/// timeline playing carry on from where they are: no jump, no standing still.
#[test]
fn a_clock_put_back_moves_nothing_that_plays() {
    let ts = trial_show();
    let show = &ts.show;
    let mut e = Engine::for_tests();
    let dt = 0.02;
    let mut at = 5000.0;
    e.tick_shared(show, at);
    e.fire(show, ts.cue);
    e.fire(show, ts.group);
    let read = |e: &Engine| {
        let cue = e
            .active
            .iter()
            .find(|a| a.cue_id == ts.cue)
            .map(|a| a.elapsed)
            .expect("the cue plays");
        let (state, pos) = e
            .timeline_clock(TimelineKey::Group(ts.group))
            .expect("the timeline runs");
        assert_eq!(state, RunState::Running);
        (cue, pos)
    };
    for _ in 0..100 {
        at += dt;
        e.tick_shared(show, at);
    }
    let (mut cue, mut pos) = read(&e);
    assert!(cue > 1.5 && pos > 1.5, "{cue} {pos}");
    // The clock is put back 43 minutes (as the app does, by the step less
    // the tick to come).
    let was = e.net_shared_time().unwrap();
    at -= 2600.0;
    e.net_shift_shared(at + dt - (was + dt));
    for _ in 0..100 {
        at += dt;
        e.tick_shared(show, at);
        let (c, p) = read(&e);
        assert!(((c - cue) - dt).abs() < 1e-6, "the cue moved {}", c - cue);
        assert!(
            ((p - pos) - dt).abs() < 1e-6,
            "the timeline moved {}",
            p - pos
        );
        (cue, pos) = (c, p);
    }
    assert_eq!(e.net_shared_time(), Some(at));
}

/// A follower whose clock was far ahead (it kept it with a stray copy of the
/// primary) and is put back: with the engine's times moved with it, a GO the
/// primary times by its clock starts the cue here at its start, as on the
/// primary, not 43 minutes in.
#[test]
fn a_command_after_the_clock_was_put_back_starts_near_zero() {
    let ts = trial_show();
    let show = &ts.show;
    let mut p = Engine::for_tests();
    p.net_set_mode(NetMode::Primary);
    let mut f = Engine::for_tests();
    f.net_set_mode(NetMode::Follower);
    let mut fo = Follower::default();
    let mut leader = Leader::new(1);
    let dt = 0.02;
    let mut at = 5000.0;
    p.tick_shared(show, at);
    for _ in 0..50 {
        at += dt;
        fo.step(&mut f, show, Some(at + 2600.0), dt, Some(1));
        p.tick_shared(show, at);
    }
    // The clock is put back to the primary's: the app moves the engine's times.
    at += dt;
    let was = f.net_shared_time().unwrap();
    f.net_shift_shared(at - (was + dt));
    fo.step(&mut f, show, Some(at), dt, Some(1));
    p.tick_shared(show, at);
    // GO on the primary.
    p.fire(show, ts.cue);
    for o in leader.issue(p.net_take(), at, 0.05, &[NodeId(1)]) {
        if let Out::Command(None, t) = o {
            fo.receive(t, &mut f, show);
        }
    }
    for _ in 0..25 {
        at += dt;
        leader.step(&mut p, show, at);
        fo.step(&mut f, show, Some(at), dt, Some(1));
    }
    let elapsed = |e: &Engine| {
        e.active
            .iter()
            .find(|a| a.cue_id == ts.cue)
            .map(|a| a.elapsed)
    };
    let (pe, fe) = (elapsed(&p).unwrap(), elapsed(&f).expect("started here"));
    assert!(
        fe < 1.0 && (fe - pe).abs() < 0.05,
        "primary {pe}, here {fe}"
    );
}

// ---- Cues the engine starts by itself start at the same shared time ----

/// A show of cues that start one another: a chain of auto-follows, a "play
/// in order" group and a cue with a pre-wait, every length a frame's odd
/// fraction. The first cue, the group, and the long cue the chain ends on.
/// (A timeline group's clips that keep to its clock are files: that is
/// `a_chain_of_films_and_sounds_starts_each_cue_together_at_any_frame_rate`.)
fn chained_show() -> (Show, CueId, CueId, CueId) {
    use crate::show::{ContinueMode, CueKind, CueType, GroupMode};
    let mut show = Show::default();
    let wait = |show: &mut Show, len: f64, parent: Option<CueId>, pre_wait: f64| {
        let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
        if let CueKind::Wait(w) = &mut c.kind {
            w.duration = len;
        }
        c.parent = parent;
        c.pre_wait = pre_wait;
        if parent.is_none() {
            c.continue_mode = ContinueMode::AutoFollow;
        }
        let id = c.id;
        show.cues.push(c);
        id
    };
    let group = |show: &mut Show, mode: GroupMode| {
        let mut g = show.make_cue(CueType::Group, None, show.cues.len());
        if let CueKind::Group(gc) = &mut g.kind {
            gc.mode = mode;
        }
        g.continue_mode = ContinueMode::AutoFollow;
        let id = g.id;
        show.cues.push(g);
        id
    };
    let first = wait(&mut show, 1.013, None, 0.0);
    for len in [2.371, 0.917, 3.333, 1.709, 2.051, 1.111, 0.777] {
        wait(&mut show, len, None, 0.0);
    }
    let in_order = group(&mut show, GroupMode::Playlist);
    for len in [1.293, 0.871, 1.507, 2.229, 1.013] {
        wait(&mut show, len, Some(in_order), 0.0);
    }
    wait(&mut show, 0.919, None, 0.333);
    for len in [1.237, 0.613] {
        wait(&mut show, len, None, 0.0);
    }
    let last = wait(&mut show, 1000.0, None, 0.0);
    show.cues.last_mut().expect("a cue").continue_mode = ContinueMode::DoNotContinue;
    (show, first, in_order, last)
}

/// The largest difference (seconds) between the primary's anchor of a cue,
/// or of a timeline's clock, and a follower's, of those both play now.
fn anchors_apart(w: &World) -> f64 {
    // (A cue started at this tick is anchored at the next: until then, where
    // its time says it began.)
    let state = |e: &Engine| e.net_state(e.net_shared_time().unwrap_or(0.0));
    let p = state(&w.nodes[w.primary].engine);
    let mut worst: f64 = 0.0;
    for n in w.nodes.iter().skip(1) {
        let f = state(&n.engine);
        for c in &p.cues {
            if let Some(h) = f.cues.iter().find(|h| h.cue == c.cue) {
                worst = worst.max((h.anchor - c.anchor).abs());
            }
        }
        for r in &p.runs {
            if let (Some(a), Some(b)) = (
                r.anchor,
                f.runs
                    .iter()
                    .find(|h| h.key == r.key)
                    .and_then(|h| h.anchor),
            ) {
                worst = worst.max((a - b).abs());
            }
        }
    }
    worst
}

/// Issue 23 of the 0.24.3 test: a primary drawing at 60 Hz and a follower
/// at 165 Hz (and the other way round, and alike). GO starts the first cue
/// at one shared time on both; every cue after it is started by the engine
/// itself, when the one before ends, and each must begin at the same shared
/// time on both (where the one before ended by the shared clock), not at
/// whichever frame each noticed the end in: that put the follower a few ms
/// further ahead at each link until a cue was 27 ms off and "put right".
#[test]
fn cues_that_follow_one_another_start_together_at_any_frame_rate() {
    for (seed, hz_p, hz_f) in [(23, 60.0, 165.0), (24, 120.0, 60.0), (25, 60.0, 60.0)] {
        let (show, first, in_order, last) = chained_show();
        let mut w = World::new(1, Network::wired(), seed);
        w.ts.show = show;
        w.nodes[0].hz = hz_p;
        w.nodes[1].hz = hz_f;
        w.run(4.0);
        assert!(w.locked(4.0), "the follower didn't lock");
        w.nodes[0].engine.playhead = Some(first);
        w.acts(&[(4.5, Act::Go)]);
        let mut worst: f64 = 0.0;
        let mut saw_group = false;
        let mut t = 4.5;
        while t < 45.0 {
            t += 0.05;
            w.run(t);
            worst = worst.max(anchors_apart(&w));
            saw_group |= w.nodes[1]
                .engine
                .active
                .iter()
                .any(|a| a.cue_id == in_order);
        }
        assert!(saw_group, "the group played");
        for n in &w.nodes {
            assert!(
                n.engine.active.iter().any(|a| a.cue_id == last),
                "the chain reached its last cue ({hz_p} and {hz_f} Hz)"
            );
        }
        let f = w.nodes[1].follower.as_ref().expect("a follower");
        assert_eq!(f.corrections, 0, "{hz_p} and {hz_f} Hz: {:?}", f.corrected);
        assert!(
            worst < 0.002,
            "{hz_p} and {hz_f} Hz: {:.1} ms apart",
            worst * 1000.0
        );
    }
}

// ---- Issue 33: trailers in timeline groups, the sound on one computer ----

/// As Test Mode's cue-list part ends its lap: a cue, then a timeline group
/// holding a film whose sound runs 0.4 s past its picture (`longer`), then
/// another holding 0.8 s of `film`, each following the last, then a long
/// wait. The first cue, the two groups, the wait.
fn trailer_show(
    film: &std::path::Path,
    longer: &std::path::Path,
) -> (Show, CueId, [CueId; 2], CueId) {
    use crate::show::{ContinueMode, CueKind, CueType, GroupMode, Transition};
    let mut show = Show::default();
    let wait = |show: &mut Show, len: f64| {
        let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
        if let CueKind::Wait(w) = &mut c.kind {
            w.duration = len;
        }
        c.continue_mode = ContinueMode::AutoFollow;
        let id = c.id;
        show.cues.push(c);
        id
    };
    let first = wait(&mut show, 0.5);
    let mut groups = [CueId(0); 2];
    for (k, (file, end)) in [(longer, None), (film, Some(0.8))].into_iter().enumerate() {
        let mut g = show.make_cue(CueType::Group, None, show.cues.len());
        if let CueKind::Group(gc) = &mut g.kind {
            gc.mode = GroupMode::Timeline;
        }
        g.continue_mode = ContinueMode::AutoFollow;
        groups[k] = g.id;
        show.cues.push(g);
        let mut c = show.make_cue(CueType::Video, Some(file.to_path_buf()), show.cues.len());
        c.parent = Some(groups[k]);
        let m = c.kind.media_mut().expect("a film");
        m.end = end;
        m.transition = Transition::Crossfade;
        m.fade_in = 0.2;
        m.fade_out = 0.2;
        show.cues.push(c);
    }
    let last = wait(&mut show, 1000.0);
    (show, first, groups, last)
}

/// Issue 33 of the 0.24.4 test, through the commands and heartbeats (a Mac
/// primary playing the sound, a Windows display computer with none): GO, and
/// the rest by auto-follow. The first trailer's group ended on the display
/// computer when its picture ran out and on the primary when its card had
/// been sent the last of the sound, so the next group started a few hundred
/// ms apart and was put right at every lap ("timeline run from…", "timeline
/// stopped", "moved -198 ms"). Now each film is over where the shared clock
/// takes it to its length: the groups start together and nothing is put
/// right. (The heartbeats the network test couldn't compare there are
/// counted too, but they didn't come from this: issue 33's stretch of them
/// is not reproduced here.)
#[test]
fn trailers_in_timeline_groups_follow_one_another_together_with_the_sound_on_one_computer() {
    let Some((ff, film)) = crate::media::test_media("testsrc_10s.mp4") else {
        return;
    };
    let Some(longer) = crate::media::film_with_longer_sound(&ff, 0.4) else {
        return;
    };
    let (show, first, groups, last) = trailer_show(&film, &longer);
    let mut w = World::new(1, Network::wired(), 33);
    w.ts.show = show;
    for n in &mut w.nodes {
        n.engine.ff = Some(ff.clone());
    }
    // The primary's sound is played at the clock's pace; the display
    // computer has no sound output.
    w.nodes[0].engine.audio = crate::media::audio::AudioOut::silent();
    w.run(4.0);
    assert!(w.locked(4.0), "the follower didn't lock");
    w.nodes[0].engine.playhead = Some(first);
    w.acts(&[(4.5, Act::Go)]);
    // From here at the pace of the real clock, which the films' decoders and
    // the sound keep.
    let began = std::time::Instant::now();
    let mut t = 4.0;
    let mut worst: f64 = 0.0;
    // (A heartbeat may come before the follower's tick that does the GO:
    // those up to a moment after it aren't counted.)
    let mut after_go = 0;
    while t < 9.0 {
        t += 0.01;
        let ahead = (t - 4.0) - began.elapsed().as_secs_f64();
        if ahead > 0.0 {
            std::thread::sleep(std::time::Duration::from_secs_f64(ahead));
        }
        w.run(t);
        worst = worst.max(anchors_apart(&w));
        if t < 4.8 {
            after_go = w.uncompared[1];
        }
    }
    for (k, n) in w.nodes.iter().enumerate() {
        assert!(
            n.engine.active.iter().any(|a| a.cue_id == last),
            "computer {k}: the chain reached its end; {:?}",
            n.engine.messages
        );
        let runs = n.engine.net_state(0.0).runs;
        for g in groups {
            assert!(
                runs.iter().any(|r| r.key == TimelineKey::Group(g)),
                "computer {k}: both trailers ran"
            );
        }
    }
    let f = w.nodes[1].follower.as_ref().expect("a follower");
    assert_eq!(f.corrections, 0, "{:?}", f.corrected);
    assert_eq!(w.uncompared[1], after_go, "heartbeats not compared");
    assert!(worst < 0.002, "{:.1} ms apart", worst * 1000.0);
}

/// A follower given a show by a newer primary, with a cue of a kind this NewQ
/// doesn't know (R10): it takes the show, with that cue marked, instead of
/// failing at each resend, and the primary's command to fire the cue does
/// nothing here.
#[test]
fn a_follower_takes_a_newer_primarys_show_and_its_unknown_cue_does_nothing() {
    let json = crate::show::compat::tests::newer_show().to_string();
    let mut a = ShowAssembly::default();
    let (_, _, whole) = show_parts(1, &json)
        .into_iter()
        .find_map(|p| a.take(p))
        .expect("whole");
    let (show, unknown) = read_show(&whole).expect("a newer primary's show is taken");
    assert_eq!(unknown, 1);
    let holo = CueId(900);
    assert!(!show.cue(holo).expect("kept").kind.is_known());
    let mut f = Engine::for_tests();
    f.net_set_mode(NetMode::Follower);
    let mut fo = Follower::default();
    f.tick_shared(&show, 10.0);
    let t = Timed {
        epoch: 1,
        seq: 1,
        at: 10.05,
        cmd: Command::Fire { cue: holo },
    };
    fo.receive(t, &mut f, &show);
    for k in 1..20 {
        fo.step(
            &mut f,
            &show,
            Some(10.0 + 0.02 * f64::from(k)),
            0.02,
            Some(1),
        );
    }
    assert!(f.active.iter().all(|a| a.cue_id != holo));
    assert!(
        f.messages
            .iter()
            .any(|(_, m)| m.contains("can't play here")),
        "the command came and was turned away: {:?}",
        f.messages
    );
    assert_eq!(f.net_sent(), 0);
}

// ----- Screens that move on a cue (mapping plan 4.2) -----------------------------

/// How long the screen cue of `with_screen` takes.
const SCREEN_SECS: f64 = 10.0;

impl World {
    /// A screen at home at x 0 and a cue taking it to x 4 over `SCREEN_SECS`
    /// along an S-curve.
    fn with_screen(&mut self) {
        use crate::show::{CueKind, CueType, ScreenTarget};
        let show = &mut self.ts.show;
        let sid = show.add_surface(None);
        let mut c = show.make_cue(CueType::Screen, None, show.cues.len());
        if let CueKind::Screen(s) = &mut c.kind {
            s.screen = Some(sid);
            s.to = ScreenTarget {
                x: Some(4.0),
                ..ScreenTarget::default()
            };
            s.duration = SCREEN_SECS;
        }
        self.screen = Some((c.id, sid));
        show.cues.push(c);
    }

    /// The shared time the screen's move began, as the primary has it.
    fn screen_anchor(&self) -> f64 {
        let n = &self.nodes[self.primary];
        let now = n
            .engine
            .net_shared_time()
            .expect("ticking by the shared clock");
        let s = n.engine.net_state(now);
        s.screens[0].moving[0].anchor
    }

    /// Every computer, at every tick since its screen moved, had it where the
    /// move puts it at that tick's shared time: the same place at the same
    /// shared time on all of them. How many ticks were looked at.
    fn screens_agree(&self, anchor: f64) -> usize {
        let mut n = 0;
        for (k, log) in self.screen_log.iter().enumerate() {
            for (at, x) in log {
                let want = 4.0 * Curve::SCurve.apply((at - anchor) / SCREEN_SECS) as f32;
                assert!(
                    (x - want).abs() < 1e-3,
                    "computer {k} at shared {at:.4}: x {x}, the move has {want}"
                );
                n += 1;
            }
        }
        n
    }

    fn screen_x(&self, k: usize) -> Option<f32> {
        let (_, sid) = self.screen?;
        self.nodes[k].engine.screen_at(sid).map(|p| p.position[0])
    }
}

/// Three computers, a screen cue fired: at every tick of each, the screen is
/// where the move has it at that tick's shared time, and stays there after;
/// nothing was put right (the command did it all).
#[test]
fn three_computers_agree_on_a_moving_screen_at_every_tick() {
    let mut w = World::new(2, Network::wired(), 61);
    w.with_screen();
    w.run(5.0);
    assert!(w.locked(5.0));
    w.acts(&[(5.5, Act::FireScreen)]);
    w.run(8.0);
    let anchor = w.screen_anchor();
    w.run(20.0);
    let n = w.screens_agree(anchor);
    assert!(n > 3 * 60 * 10, "{n} ticks looked at");
    for k in 0..3 {
        assert_eq!(w.screen_x(k), Some(4.0), "computer {k} kept it there");
    }
    for nd in &w.nodes[1..] {
        let f = nd.follower.as_ref().unwrap();
        assert_eq!(f.corrections, 0, "{:?}", f.corrected);
    }
}

/// A command that comes late (150 ms past its time) starts the move where it
/// would have been: from then on the follower agrees at every tick.
#[test]
fn a_late_screen_cue_is_placed_where_it_would_have_been() {
    let mut w = World::new(1, Network::wired(), 63);
    w.with_screen();
    w.run(4.0);
    w.late = Some((1, 0.2));
    w.acts(&[(4.5, Act::FireScreen)]);
    w.run(6.0);
    let anchor = w.screen_anchor();
    w.run(16.0);
    assert!(w.screens_agree(anchor) > 1000);
    let f = w.nodes[1].follower.as_ref().unwrap();
    assert_eq!(f.corrections, 0, "{:?}", f.corrected);
}

/// A computer that starts again mid-move has the screen from the heartbeat
/// (taken at once: nothing was right before), on its way, and agrees at
/// every tick after; a backup that then takes control (the primary dying)
/// has it too and its heartbeats carry it on; and *Stop all* on the new
/// primary leaves the screen going to where it was told.
#[test]
fn a_late_joiner_and_a_backup_taking_control_have_the_screen_where_it_is() {
    let mut w = World::new(2, Network::wired(), 65);
    w.with_screen();
    w.run(5.0);
    w.acts(&[(5.5, Act::FireScreen)]);
    w.run(7.0);
    let anchor = w.screen_anchor();
    w.q.push(7.0, Ev::Restart(2));
    w.run(7.01);
    assert_eq!(w.screen_x(2), None, "from nothing: at home");
    w.screen_log[2].clear();
    // Locked again, and a heartbeat.
    w.run(10.0);
    let f = w.nodes[2].follower.as_ref().unwrap();
    assert!(
        f.corrected
            .iter()
            .any(|c| c.contains("put where the primary has it")),
        "{:?}",
        f.corrected
    );
    let first = w.screen_log[2].first().expect("it has the screen").0;
    assert!(first < anchor + SCREEN_SECS, "mid-move");
    // The primary dies mid-move; the backup takes control.
    w.q.push(11.0, Ev::TakeOver(1, true));
    w.run(13.0);
    assert_eq!(w.primary, 1);
    let carried = w.screen_anchor();
    assert!((carried - anchor).abs() < 1e-6, "the move carried on");
    // Stop all on the new primary: the screen goes on to where it was told.
    w.acts(&[(13.5, Act::StopAll)]);
    w.run(25.0);
    assert!(w.screens_agree(anchor) > 3 * 60 * 10);
    for k in [1, 2] {
        assert_eq!(w.screen_x(k), Some(4.0), "computer {k}");
    }
    let f = w.nodes[2].follower.as_ref().unwrap();
    assert!(f.in_step, "{:?}", f.corrected);
}

/// The screen of `with_screen` everywhere: each computer's x, and the
/// followers' corrections.
fn screen_everywhere(w: &World) -> (Vec<f32>, u64) {
    let xs = (0..w.nodes.len())
        .filter(|k| !w.dead[*k])
        .map(|k| w.screen_x(k).unwrap_or(f32::NAN))
        .collect();
    let fixed = w
        .nodes
        .iter()
        .filter_map(|n| n.follower.as_ref())
        .map(|f| f.corrections)
        .sum();
    (xs, fixed)
}

fn all_at(xs: &[f32], what: &str) -> f32 {
    for x in xs {
        assert!((x - xs[0]).abs() < 1e-3, "{what}: {xs:?}");
    }
    xs[0]
}

/// The show paused mid-move, and a timeline paused with the screen cue as
/// its clip: through seconds of heartbeats every computer holds the screen at
/// the same place, nothing is put right, and it goes on together after.
#[test]
fn a_move_that_stands_stands_alike_everywhere_and_nothing_is_put_right() {
    // The whole show paused.
    let mut w = World::new(2, Network::wired(), 67);
    w.with_screen();
    w.run(5.0);
    w.acts(&[
        (5.5, Act::FireScreen),
        (8.0, Act::Paused(true)),
        (12.0, Act::Paused(false)),
    ]);
    w.run(9.0);
    let held = all_at(&screen_everywhere(&w).0, "paused");
    assert!(held > 0.1 && held < 3.9, "{held}");
    w.run(11.9);
    let (xs, fixed) = screen_everywhere(&w);
    assert_eq!(all_at(&xs, "still paused"), held, "it stood");
    assert_eq!(fixed, 0, "nothing put right while it stood");
    w.run(25.0);
    let (xs, fixed) = screen_everywhere(&w);
    assert_eq!(all_at(&xs, "on and there"), 4.0);
    assert_eq!(fixed, 0);

    // A timeline's pause, the screen cue its clip from 1 s.
    let mut w = World::new(2, Network::wired(), 69);
    w.with_screen();
    let (cue, _) = w.screen.unwrap();
    let c = w.ts.show.cue_mut(cue).unwrap();
    c.parent = Some(w.ts.group);
    c.pre_wait = 1.0;
    w.ts.show.normalize_groups();
    w.run(5.0);
    w.acts(&[
        (5.5, Act::RunTimeline),
        (9.0, Act::Pause),
        (13.0, Act::RunTimeline),
    ]);
    w.run(10.0);
    let held = all_at(&screen_everywhere(&w).0, "at the pause");
    assert!(held > 0.1 && held < 3.9, "{held}");
    w.run(12.9);
    let (xs, fixed) = screen_everywhere(&w);
    assert_eq!(all_at(&xs, "still at the pause"), held, "it waited");
    assert_eq!(fixed, 0, "nothing put right while it waited");
    w.run(30.0);
    let (xs, fixed) = screen_everywhere(&w);
    assert_eq!(all_at(&xs, "on and there"), 4.0);
    assert_eq!(fixed, 0);
}

/// An audition on the primary (the trial cue and a send cue) puts nothing on
/// the wire: no follower plays it or is told of it, the primary's engine and
/// heartbeats know nothing of it, and the send cue sends nowhere (R21: it
/// never changes what the followers follow).
#[test]
fn an_audition_on_the_primary_sends_nothing_to_the_followers() {
    use crate::audition::Audition;
    use crate::media::audio::AudioOut;
    use crate::show::CueType;
    let mut w = World::new(2, Network::wired(), 21);
    let s =
        w.ts.show
            .make_cue(CueType::Send, None, w.ts.show.cues.len());
    w.send_cue = Some(s.id);
    w.ts.show.cues.push(s);
    w.audition = Audition::with_engine(Engine::for_audition(None, AudioOut::disabled()), None);
    w.run(5.0);
    assert!(w.locked(5.0), "the followers didn't lock");
    let before = w.commands;
    w.acts(&[(5.5, Act::Audition)]);
    w.run(9.0);
    assert_eq!(w.commands, before, "an audition went over the network");
    assert!(
        w.audition.rows().iter().any(|r| r.cue == w.ts.cue),
        "it plays in the audition"
    );
    assert!(w.audition.said().any(|s| s.words.starts_with("would send")));
    for (k, n) in w.nodes.iter().enumerate() {
        assert!(!n.engine.is_active(), "computer {k} plays an audition");
        let state = n.engine.net_state(9.0);
        assert!(state.cues.is_empty(), "computer {k}'s state has it");
    }
    assert_eq!(sent(&w), 0, "the send cue auditioned was sent");
    // (The wire works: the show's own fire goes over it, and every computer plays it.)
    w.acts(&[(9.5, Act::Fire)]);
    w.run(11.0);
    assert!(w.commands > before);
    assert!(all_have(&w, 11.0, true, None));
}

// ---- Values set from outside reach the followers ----

impl World {
    /// A text cue (its picture drawn on a thread here as on a computer).
    fn with_text(&mut self) -> CueId {
        let show = &mut self.ts.show;
        let c = crate::remote::fixtures::text(show, 60.0);
        let id = c.id;
        show.cues.push(c);
        id
    }

    fn opacity(&self, k: usize, cue: CueId) -> Option<f32> {
        self.nodes[k]
            .engine
            .active
            .iter()
            .find(|a| a.cue_id == cue && !a.stopping)
            .map(|a| a.opacity.value)
    }
}

/// The primary sets a playing picture's opacity from outside in Show mode:
/// each follower glides there by its own clock (no jump), holds it, and a
/// computer that joins late has it too.
#[test]
fn a_value_from_outside_reaches_the_followers_and_a_late_joiner() {
    let mut w = World::new(2, Network::wired(), 5);
    let text = w.with_text();
    w.run(4.0);
    w.acts(&[(4.5, Act::FireCue(text)), (8.0, Act::Opacity(text, 0.3))]);
    w.run(7.9);
    for k in 0..3 {
        assert_eq!(w.opacity(k, text), Some(1.0), "computer {k} plays it");
    }
    // Every computer's opacity at 1/240 s steps: from 1 to 0.3, never a jump.
    let mut seen: Vec<Vec<f32>> = vec![Vec::new(); 3];
    let mut t = 7.9;
    while t < 9.5 {
        t += 1.0 / 240.0;
        w.run(t);
        for (k, s) in seen.iter_mut().enumerate() {
            s.push(w.opacity(k, text).unwrap());
        }
    }
    for (k, s) in seen.iter().enumerate() {
        let steps: Vec<f32> = s.windows(2).map(|p| (p[1] - p[0]).abs()).collect();
        let most = steps.iter().copied().fold(0.0, f32::max);
        assert!(most < 0.35, "computer {k} jumped by {most}: {s:?}");
        assert!((s[s.len() - 1] - 0.3).abs() < 1e-4, "computer {k}: {s:?}");
    }
    // Held, and nothing was "put right" for it.
    w.run(12.0);
    for k in 1..3 {
        assert_eq!(w.opacity(k, text), Some(0.3));
        assert_eq!(w.nodes[k].follower.as_ref().unwrap().corrections, 0);
    }
    // A computer started again from nothing has it too, once it plays the cue.
    w.q.push(12.0, Ev::Restart(2));
    w.run(30.0);
    assert_eq!(w.opacity(2, text), Some(0.3), "the late joiner");
}

/// A master moved on the primary (the Overrides panel) glides alike on every
/// computer: each by its own clock over `masters::RAMP`, never a jump, a
/// display computer at most a network delay and a tick behind; the show is
/// untouched, nothing is "put right", and a computer that joins late has it.
#[test]
fn a_master_moved_on_the_primary_glides_alike_on_every_computer() {
    use crate::masters::{Master, RAMP};
    let mut w = World::new(2, Network::wired(), 5);
    let shown = serde_json::to_string(&w.ts.show).unwrap();
    let main = w.ts.show.outputs[0].id;
    w.run(4.0);
    w.acts(&[(6.0, Act::Master(Master::Display(main), None, Some(true)))]);
    w.run(5.9);
    // Every computer's level for the display at 1/240 s steps, by true time.
    let level = |w: &World, k: usize| w.nodes[k].engine.display_master(main, main);
    let mut seen: Vec<Vec<(f64, f32)>> = vec![Vec::new(); 3];
    let mut t = 5.9;
    while t < 7.0 {
        t += 1.0 / 240.0;
        w.run(t);
        for (k, s) in seen.iter_mut().enumerate() {
            s.push((t, level(&w, k)));
        }
    }
    let tick = 1.0 / TICK_HZ;
    for (k, s) in seen.iter().enumerate() {
        // From full to black, never a jump: at most a tick's share of the
        // ramp at a time (and a little for the tick's own wobble).
        let most = s.windows(2).map(|p| p[0].1 - p[1].1).fold(0.0f32, f32::max);
        assert!(
            f64::from(most) <= 1.5 * tick / RAMP + 1e-3,
            "computer {k} jumped by {most}"
        );
        assert!(s.iter().all(|p| (0.0..=1.0).contains(&p.1)));
        assert_eq!(s.last().unwrap().1, 0.0, "computer {k} ends black");
        // When it set off and when it got there, by true time.
        let began = s.iter().find(|p| p.1 < 1.0).unwrap().0;
        let ended = s.iter().find(|p| p.1 == 0.0).unwrap().0;
        assert!(
            (ended - began - RAMP).abs() <= 2.0 * tick + 1.0 / 240.0,
            "computer {k} took {} s",
            ended - began
        );
    }
    let starts: Vec<f64> = seen
        .iter()
        .map(|s| s.iter().find(|p| p.1 < 1.0).unwrap().0)
        .collect();
    // The display computers a network delay and a tick or two after the
    // primary, never before it.
    for k in 1..3 {
        let behind = starts[k] - starts[0];
        assert!(
            (-tick..0.05).contains(&behind),
            "computer {k} began {behind} s after the primary"
        );
    }
    w.run(8.0);
    for n in &w.nodes {
        assert!(n.engine.master(Master::Display(main)).off);
        assert_eq!(n.engine.masters_away().len(), 1);
    }
    for n in &w.nodes[1..] {
        assert_eq!(n.follower.as_ref().unwrap().corrections, 0);
    }
    // A display computer can't move a master itself.
    assert!(
        !w.nodes[1]
            .engine
            .set_master(Master::Picture, Some(0.1), None)
    );
    // A computer started again from nothing takes it from the heartbeat.
    w.q.push(8.0, Ev::Restart(2));
    w.run(20.0);
    assert_eq!(level(&w, 2), 0.0, "the late joiner is black too");
    // Brought back on the primary, every computer comes back.
    w.acts(&[(20.5, Act::Master(Master::Display(main), None, Some(false)))]);
    w.run(22.0);
    for k in 0..3 {
        assert_eq!(level(&w, k), 1.0, "computer {k}");
        assert!(w.nodes[k].engine.masters_away().is_empty());
    }
    assert_eq!(serde_json::to_string(&w.ts.show).unwrap(), shown);
}

/// A heartbeat from a NewQ before values from outside (no `outside`) is read
/// as none; one with a value of a kind this NewQ doesn't know keeps the rest.
#[test]
fn a_heartbeat_without_values_from_outside_reads_as_before() {
    let mut e = Engine::for_tests();
    e.net_set_mode(NetMode::Primary);
    let s = e.net_state(1.0);
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("outside"), "not written when there are none");
    let back: PlayState = serde_json::from_str(&json).unwrap();
    assert_eq!(back, s);
    let newer = json.replacen(
        '{',
        r#"{"outside":[{"cue":3,"nth":0,"target":{"Hue":1},"to":0.5},{"cue":3,"nth":0,"target":"Opacity","to":0.5,"keep":true},{"bad":1}],"#,
        1,
    );
    let back: PlayState = serde_json::from_str(&newer).unwrap();
    assert_eq!(
        back.outside.len(),
        2,
        "the one that can't be read is left out"
    );
    assert!(back.outside[1].keep);
    // A follower applies only what it knows, and nothing for a cue it doesn't play.
    let show = Show::default();
    let mut f = Engine::for_tests();
    f.net_set_mode(NetMode::Follower);
    f.outside_follow(&show, &back.outside, 0.0, 0.0);
    assert!(f.active.is_empty());
    // A follower sets nothing from outside itself.
    assert_eq!(
        f.set_from_outside(CueId(3), crate::show::ValueTarget::Opacity, 0.1, true),
        0
    );
}

impl World {
    /// Where computer `k` shows the cue across (its newest instance, fading or not).
    fn x(&self, k: usize, cue: CueId) -> Option<f32> {
        self.nodes[k]
            .engine
            .active
            .iter()
            .rev()
            .find(|a| a.cue_id == cue)
            .and_then(|a| match &a.kind {
                ActiveKind::Image(i) => Some(i.transform.x),
                _ => None,
            })
    }
}

/// A fader swept for two seconds on the primary: the heartbeats keep their
/// pace (the guards against putting a picture right count them), nothing is
/// put right on a follower whose heartbeats wobble a little, and the
/// follower's picture follows the sweep.
#[test]
fn a_faders_sweep_keeps_the_heartbeats_pace_and_the_follower_follows_it() {
    let mut w = World::new(1, Network::wired(), 8);
    w.state_jitter = 0.004;
    let text = w.with_text();
    w.run(4.0);
    w.acts(&[(4.5, Act::FireCue(text))]);
    let sweep: Vec<(f64, Act)> = (0..200)
        .map(|i| {
            let t = 8.0 + f64::from(i) / 100.0;
            (t, Act::Opacity(text, 1.0 - i as f32 / 250.0))
        })
        .collect();
    w.acts(&sweep);
    w.run(7.9);
    let before = w.nodes[1].follower.as_ref().unwrap().corrections;
    let mut t = 7.9;
    let mut apart: f32 = 0.0;
    while t < 10.2 {
        t += 1.0 / 120.0;
        w.run(t);
        if t > 8.3 && t < 10.0 {
            let (p, f) = (w.opacity(0, text).unwrap(), w.opacity(1, text).unwrap());
            apart = apart.max((p - f).abs());
        }
    }
    let beats = w
        .beats_sent
        .iter()
        .filter(|b| **b >= 8.0 && **b < 10.0)
        .count();
    assert!(beats <= 10, "{beats} heartbeats in two seconds");
    assert!(
        apart < 0.1,
        "the follower followed the sweep within {apart}"
    );
    w.run(11.0);
    let last = 1.0 - 199.0 / 250.0;
    assert!((w.opacity(1, text).unwrap() - last).abs() < 1e-4);
    assert_eq!(w.nodes[1].follower.as_ref().unwrap().corrections, before);
}

/// A picture held at a position from outside fades out on the primary: the
/// follower's fades out where it was, never jumping back to the cue's own.
#[test]
fn a_held_position_stays_while_its_cue_fades_out_on_a_follower() {
    let mut w = World::new(1, Network::wired(), 9);
    let text = w.with_text();
    if let Some(m) =
        w.ts.show
            .cues
            .iter_mut()
            .find(|c| c.id == text)
            .and_then(|c| c.kind.media_mut())
    {
        m.fade_out = 1.0;
    }
    w.run(4.0);
    w.acts(&[
        (4.5, Act::FireCue(text)),
        (6.0, Act::SetX(text, 0.3)),
        (8.0, Act::FadeOutCue(text)),
    ]);
    w.run(7.9);
    assert!((w.x(1, text).unwrap() - 0.3).abs() < 1e-4);
    let mut t = 7.9;
    while t < 9.5 {
        t += 1.0 / 240.0;
        w.run(t);
        if let Some(x) = w.x(1, text) {
            assert!((x - 0.3).abs() < 1e-4, "jumped to {x} at {t}");
        }
    }
}

/// A follower with one text playing (`Off` to start it, then following).
fn follower_playing() -> (Show, Engine, Follower, CueId) {
    let mut show = Show::default();
    let c = crate::remote::fixtures::text(&mut show, 60.0);
    let id = c.id;
    show.cues.push(c);
    let mut e = Engine::for_tests();
    e.output_sizes.insert(show.outputs[0].id, (64, 36));
    e.fire(&show, id);
    let t0 = std::time::Instant::now();
    while e.active.iter().any(|a| !a.started) || e.active.is_empty() {
        assert!(t0.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(1));
        e.tick(&show, 0.0);
    }
    e.net_set_mode(NetMode::Follower);
    (show, e, Follower::default(), id)
}

fn told(cue: CueId, to: f32) -> Vec<OutsideNow> {
    vec![OutsideNow {
        cue,
        nth: 0,
        anchor: None,
        target: crate::show::ValueTarget::Opacity,
        to,
        keep: true,
    }]
}

/// A heartbeat and a newer message of values arrive in one step: the newer
/// value is the one taken.
#[test]
fn a_heartbeat_older_than_the_values_taken_never_overrides_them() {
    let (show, mut e, mut f, id) = follower_playing();
    f.heard(PlayState {
        epoch: 1,
        time: 10.0,
        show: 1,
        outside: told(id, 0.2),
        ..Default::default()
    });
    f.heard_outside(OutsideBeat {
        epoch: 1,
        seq: 0,
        time: 10.5,
        show: 1,
        values: told(id, 0.5),
    });
    f.step(&mut e, &show, Some(10.6), 0.0, Some(1));
    for k in 0..10 {
        f.step(
            &mut e,
            &show,
            Some(10.7 + f64::from(k) * 0.02),
            0.02,
            Some(1),
        );
    }
    let v = e.active[0].opacity.value;
    assert!((v - 0.5).abs() < 1e-4, "{v}");
}

/// A show that never has a value set from outside sends no message of them.
#[test]
fn a_primary_that_never_sets_a_value_sends_none() {
    let mut e = Engine::for_tests();
    e.net_set_mode(NetMode::Primary);
    let mut l = Leader::new(3);
    for k in 0..100 {
        e.tick(&Show::default(), 0.1);
        assert!(l.outside(&e, 1, f64::from(k) * 0.1).is_none());
    }
}

/// A primary starts again (a new epoch) with its clock set back: the values
/// it sends are taken, not compared with an earlier run's times.
#[test]
fn values_from_a_primary_started_again_with_its_clock_set_back_are_taken() {
    let (_show, _e, mut f, id) = follower_playing();
    f.heard(PlayState {
        epoch: 1,
        time: 100.0,
        show: 1,
        ..Default::default()
    });
    f.heard_outside(OutsideBeat {
        epoch: 1,
        seq: 5,
        time: 100.0,
        show: 1,
        values: told(id, 0.2),
    });
    // The new run's first word is a heartbeat, then its values.
    f.heard(PlayState {
        epoch: 2,
        time: 5.0,
        show: 1,
        ..Default::default()
    });
    assert!(f.outside.is_none(), "the old run's values are let go");
    f.heard_outside(OutsideBeat {
        epoch: 2,
        seq: 0,
        time: 6.0,
        show: 1,
        values: told(id, 0.7),
    });
    assert_eq!(f.outside.as_ref().map(|b| b.time), Some(6.0));
    // A late one of the old run is dropped.
    f.heard_outside(OutsideBeat {
        epoch: 1,
        seq: 6,
        time: 101.0,
        show: 1,
        values: told(id, 0.1),
    });
    assert_eq!(f.outside.as_ref().map(|b| b.epoch), Some(2));
}

// ---- Groups that pick at random or shuffle (`engine/draws.rs`) ----

impl World {
    /// A group of `n` wait cues of `secs` each, set up by `set`.
    fn with_group(
        &mut self,
        n: usize,
        secs: f64,
        set: impl FnOnce(&mut crate::show::GroupCue),
    ) -> (CueId, Vec<CueId>) {
        use crate::show::{CueKind, CueType, GroupCue};
        let show = &mut self.ts.show;
        let mut g = show.make_cue(CueType::Group, None, show.cues.len());
        if let CueKind::Group(gc) = &mut g.kind {
            let gc: &mut GroupCue = gc;
            set(gc);
        }
        let gid = g.id;
        show.cues.push(g);
        let kids = (0..n)
            .map(|_| {
                let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
                if let CueKind::Wait(w) = &mut c.kind {
                    w.duration = secs;
                }
                c.parent = Some(gid);
                let id = c.id;
                show.cues.push(c);
                id
            })
            .collect();
        (gid, kids)
    }

    /// The children of `kids` playing on computer `k`.
    fn kids_on(&self, k: usize, kids: &[CueId]) -> Vec<CueId> {
        let e = &self.nodes[k].engine;
        kids.iter()
            .copied()
            .filter(|c| e.active.iter().any(|a| a.cue_id == *c && !a.stopping))
            .collect()
    }
}

/// A random group fired again and again picks the same child on every
/// computer, though each made its own seed: the followers draw from the
/// primary's (taken from its heartbeat), and none was ever "put right". A
/// computer that starts again from nothing draws the same from its next pick.
#[test]
fn a_random_group_picks_the_same_child_on_every_computer() {
    use crate::show::GroupMode;
    let mut w = World::new(2, Network::wired(), 21);
    let (g, kids) = w.with_group(5, 1.0, |g| g.mode = GroupMode::Random);
    w.run(4.0);
    let fires: Vec<f64> = (0..10).map(|n| 4.5 + 2.0 * f64::from(n)).collect();
    w.acts(
        &fires
            .iter()
            .map(|t| (*t, Act::FireCue(g)))
            .collect::<Vec<_>>(),
    );
    w.q.push(13.0, Ev::Restart(2));
    let mut picked = Vec::new();
    for (n, t) in fires.iter().enumerate() {
        // Half way through the pick (by then every computer started it).
        w.run(t + 0.5);
        let on: Vec<Vec<CueId>> = (0..3).map(|k| w.kids_on(k, &kids)).collect();
        assert_eq!(
            on[0].len(),
            1,
            "fire {n}: the primary plays one child: {on:?}"
        );
        picked.push(on[0][0]);
        assert_eq!(
            on[1], on[0],
            "fire {n}: the follower plays the primary's pick"
        );
        // The restarted computer, once it has the show's state again.
        if *t > 16.0 {
            assert_eq!(on[2], on[0], "fire {n}: the restarted computer too");
        } else if t + 0.5 < 13.0 {
            assert_eq!(on[2], on[0], "fire {n}: the second follower too");
        }
    }
    let mut kinds = picked.clone();
    kinds.sort();
    kinds.dedup();
    assert!(kinds.len() > 1, "not one child every time: {picked:?}");
    assert_eq!(
        w.nodes[1].follower.as_ref().unwrap().corrections,
        0,
        "nothing was put right: each drew the same itself"
    );
}

/// A shuffled looping playlist goes round in the same order on every computer.
#[test]
fn a_shuffled_loop_plays_the_same_order_on_every_computer() {
    use crate::show::GroupMode;
    let mut w = World::new(2, Network::wired(), 22);
    let (g, kids) = w.with_group(4, 0.7, |g| {
        g.mode = GroupMode::Playlist;
        g.looping = true;
        g.shuffle = true;
    });
    w.run(4.0);
    w.acts(&[(4.5, Act::FireCue(g))]);
    let mut logs: Vec<Vec<CueId>> = vec![Vec::new(); 3];
    let mut t = 4.5;
    while t < 4.5 + 0.7 * 4.0 * 5.0 {
        t += 0.05;
        w.run(t);
        for (k, log) in logs.iter_mut().enumerate() {
            for c in w.kids_on(k, &kids) {
                if log.last() != Some(&c) {
                    log.push(c);
                }
            }
        }
    }
    assert!(logs[0].len() >= 16, "{:?}", logs[0]);
    for k in 1..3 {
        let n = logs[0].len().min(logs[k].len());
        assert!(n + 1 >= logs[0].len(), "computer {k} kept up: {logs:?}");
        assert_eq!(logs[k][..n], logs[0][..n], "computer {k}'s order");
        let f = w.nodes[k].follower.as_ref().unwrap();
        assert_eq!(f.corrections, 0);
        assert!(f.in_step, "computer {k} in step at the end");
    }
}

/// A follower that drew once more than the primary (a fire the primary never
/// made) has the primary's counts again within two seconds, then picks as it
/// does with nothing on screen put right.
#[test]
fn a_follower_ahead_of_the_primarys_draws_comes_back_to_them() {
    use crate::show::GroupMode;
    let mut w = World::new(1, Network::wired(), 23);
    let (g, kids) = w.with_group(5, 1.0, |g| g.mode = GroupMode::Random);
    w.acts(&[(4.5, Act::FireCue(g))]);
    w.run(7.0);
    assert_eq!(w.nodes[1].engine.draws(), w.nodes[0].engine.draws());
    *w.nodes[1].engine.draws_mut().counts.entry(g).or_insert(0) += 1;
    w.run(9.0);
    assert_eq!(
        w.nodes[1].engine.draws(),
        w.nodes[0].engine.draws(),
        "back to the primary's"
    );
    let before = w.nodes[1].follower.as_ref().unwrap().corrections;
    w.acts(&[(9.5, Act::FireCue(g))]);
    w.run(10.0);
    let (p, f) = (w.kids_on(0, &kids), w.kids_on(1, &kids));
    assert_eq!(p.len(), 1);
    assert_eq!(f, p, "the same pick");
    w.run(12.0);
    assert_eq!(w.nodes[1].follower.as_ref().unwrap().corrections, before);
}

// ----- Content variants (`show::variants`) ----------------------------------

/// Three computers with the same show (each still with English in use: the
/// show's copy is never sent here), French chosen on the primary and a text
/// following the set fired a millisecond later: every computer plays French,
/// the switch and the GO done in order at their shared times. Then a cue
/// already playing keeps its choice through a switch back.
#[test]
fn a_go_right_after_a_switch_plays_the_same_choice_on_every_computer() {
    use crate::show::{CueKind, CueType, CueVariants};
    let mut w = World::new(2, Network::wired(), 71);
    let show = &mut w.ts.show;
    let set = show.add_variant_set();
    let [en, fr] = [0, 1].map(|i| show.variants[0].choices[i].id);
    let mut c = show.make_cue(CueType::Text, None, show.cues.len());
    if let CueKind::Text(t) = &mut c.kind {
        t.text = "Welcome".into();
    }
    let mut v = CueVariants::following(set);
    v.words.insert(fr, "Bienvenue".into());
    c.variants = Some(v);
    let text = c.id;
    show.cues.push(c);
    w.run(5.0);
    assert!(w.locked(5.0));
    w.acts(&[(5.5, Act::Choose(set, fr)), (5.501, Act::FireCue(text))]);
    w.run(7.0);
    let choice_on = |w: &World, k: usize| -> Vec<Option<u32>> {
        w.nodes[k]
            .engine
            .active
            .iter()
            .filter(|a| a.cue_id == text)
            .map(|a| a.choice)
            .collect()
    };
    for k in 0..3 {
        assert_eq!(choice_on(&w, k), vec![Some(fr)], "computer {k}");
        assert_eq!(w.nodes[k].engine.choice_in(&w.ts.show, set), Some(fr));
    }
    // Back to English while it plays: it plays on in French everywhere.
    w.acts(&[(7.5, Act::Choose(set, en))]);
    w.run(9.0);
    for k in 0..3 {
        assert_eq!(choice_on(&w, k), vec![Some(fr)], "computer {k} kept it");
        assert_eq!(w.nodes[k].engine.choice_in(&w.ts.show, set), Some(en));
    }
    for nd in &w.nodes[1..] {
        assert_eq!(nd.follower.as_ref().unwrap().corrections, 0);
    }
}

/// Review item 1: a Set variant cue whose pre-wait ends between two
/// heartbeats switches every computer by its own clock; a heartbeat the
/// primary stamped a moment before (still English) that reaches a follower
/// after it switched is older news. The text it continues into (with a short
/// pre-wait of its own) plays French everywhere.
#[test]
fn a_heartbeat_from_just_before_a_set_variant_cue_doesnt_switch_a_follower_back() {
    use crate::show::ContinueMode;
    use crate::show::{ControlAction, ControlCue, CueKind, CueType, CueVariants, VariantPick};
    let mut w = World::new(2, Network::wired(), 73);
    // Heartbeats a while late: the one from just before the switch arrives
    // after it.
    w.state_delay = 0.3;
    let show = &mut w.ts.show;
    let set = show.add_variant_set();
    let fr = show.variants[0].choices[1].id;
    let mut ctl = show.make_cue(CueType::Control, None, show.cues.len());
    ctl.kind = CueKind::Control(ControlCue {
        action: ControlAction::SetVariant,
        variant: Some(VariantPick::new(set, fr)),
        ..Default::default()
    });
    ctl.pre_wait = 0.4;
    ctl.continue_mode = ContinueMode::AutoContinue;
    let ctl_id = ctl.id;
    show.cues.push(ctl);
    let mut c = show.make_cue(CueType::Text, None, show.cues.len());
    if let CueKind::Text(t) = &mut c.kind {
        t.text = "Welcome".into();
    }
    c.pre_wait = 0.15;
    let mut v = CueVariants::following(set);
    v.words.insert(fr, "Bienvenue".into());
    c.variants = Some(v);
    let text = c.id;
    show.cues.push(c);
    for n in &mut w.nodes {
        n.engine.follow_show_choices(&w.ts.show);
    }
    w.run(5.0);
    assert!(w.locked(5.0));
    w.acts(&[(5.5, Act::FireCue(ctl_id))]);
    w.run(8.0);
    for k in 0..3 {
        let e = &w.nodes[k].engine;
        let choices: Vec<Option<u32>> = e
            .active
            .iter()
            .filter(|a| a.cue_id == text)
            .map(|a| a.choice)
            .collect();
        assert_eq!(choices, vec![Some(fr)], "computer {k}");
        assert_eq!(e.choice_in(&w.ts.show, set), Some(fr), "computer {k}");
    }
}

// ---- Automatic takeover (`net::failover`), on the world's own clock ----

fn takeover_on() -> crate::net::failover::Takeover {
    crate::net::failover::Takeover {
        automatic: true,
        ..Default::default()
    }
}

const GRACE: f64 = crate::net::failover::DEFAULT_GRACE_MS as f64 / 1000.0;

/// Three computers playing (0 the primary, 1 the backup, 2 a display) with
/// automatic takeover set as `setting`, judged by the backup.
fn three_automatic(seed: u64, setting: crate::net::failover::Takeover) -> World {
    let mut w = three_playing(seed);
    w.automatic(5.0, setting, 1);
    w.run(20.0);
    assert!(all_have(&w, 20.0, true, Some(RunState::Running)));
    assert_eq!(
        w.fail.took_at, None,
        "nothing taken while the primary plays"
    );
    assert_eq!(
        w.fail.verdicts.last(),
        Some(&crate::net::failover::Verdict::Heard)
    );
    w
}

/// The primary dies mid-show: the backup takes control by itself once it has
/// been silent for longer than the grace time (not before), the cues playing
/// on the display carry on without a jump or a correction, and there is one
/// primary.
#[test]
fn the_backup_takes_control_by_itself_after_the_grace_time_and_nothing_jumps() {
    let mut w = three_automatic(61, takeover_on());
    w.dead[0] = true;
    w.run(40.0);
    let took = w.fail.took_at.expect("the backup took control");
    // The last the backup heard of the primary (a message on its way when it
    // died included).
    let last = w.fail.heard[1][0].unwrap();
    assert!(last <= 20.1, "{last}");
    assert!(
        took - last > GRACE,
        "taken {:.3} s after the last word",
        took - last
    );
    // The display's beacons come once a second: it is known not to hear the
    // primary within a beacon or two of the grace.
    assert!(took < 20.0 + GRACE + 2.5, "taken at {took}");
    assert_eq!(w.primary, 1);
    assert_eq!(w.leaders(), vec![1], "one primary");
    assert!(all_have(&w, 40.0, true, Some(RunState::Running)));
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
    assert!(w.worst_gap < 1.0 / 60.0, "{} s", w.worst_gap);
    // The display played on by its clock and had nothing to put right.
    let f = w.nodes[2].follower.as_ref().unwrap();
    assert_eq!(f.corrections, 0, "{:?}", f.corrected);
    assert!(f.in_step);
    assert!(
        w.jumps[2].is_empty(),
        "the display's cue jumped at {:?}",
        w.jumps[2]
    );
    // The new primary runs the show: a seek is done everywhere.
    w.acts(&[(41.0, Act::Seek(200.0))]);
    w.skip = vec![(40.9, 41.5)];
    w.run(50.0);
    let key = TimelineKey::Group(w.ts.group);
    for k in [1, 2] {
        let pos = w.nodes[k].engine.timeline_clock(key).unwrap().1;
        assert!(pos > 205.0 && pos < 215.0, "{k}: {pos}");
    }
}

/// With the setting off (the default), a dead primary is left to the
/// operator's Take control: the backup and the display play on.
#[test]
fn with_the_setting_off_the_backup_never_takes_control_by_itself() {
    use crate::net::failover::{Takeover, Verdict};
    let mut w = three_playing(62);
    w.automatic(5.0, Takeover::default(), 1);
    w.run(20.0);
    w.dead[0] = true;
    w.run(60.0);
    assert_eq!(w.fail.took_at, None);
    assert_eq!(w.fail.verdicts, vec![Verdict::Off]);
    assert!(w.leaders().is_empty());
    assert!(all_have(&w, 60.0, true, Some(RunState::Running)));
}

/// Only the link between the backup and the primary is cut: the display still
/// hears the primary (and says so in its beacons), so the backup holds back:
/// one primary.
#[test]
fn a_cut_between_backup_and_primary_alone_takes_nothing() {
    use crate::net::failover::Verdict;
    let mut w = three_automatic(63, takeover_on());
    w.fail.cuts.push((0, 1, 20.0, f64::INFINITY));
    w.run(60.0);
    assert_eq!(w.fail.took_at, None, "{:?}", w.fail.verdicts);
    assert!(
        w.fail.verdicts.contains(&Verdict::OthersHear(id(2))),
        "{:?}",
        w.fail.verdicts
    );
    assert_eq!(w.primary, 0);
    assert_eq!(w.leaders(), vec![0]);
    // The primary still runs the display.
    assert!(w.nodes[2].follower.as_ref().unwrap().in_step);
}

/// The backup loses the whole network (its own cable): it hears nobody, so it
/// doesn't take control.
#[test]
fn a_backup_that_hears_nobody_takes_nothing() {
    use crate::net::failover::Verdict;
    let mut w = three_automatic(64, takeover_on());
    w.silence = Some((1, 20.0, f64::INFINITY));
    w.run(60.0);
    assert_eq!(w.fail.took_at, None, "{:?}", w.fail.verdicts);
    assert!(
        w.fail.verdicts.contains(&Verdict::Isolated),
        "{:?}",
        w.fail.verdicts
    );
    assert_eq!(w.leaders(), vec![0]);
}

/// The primary says it is leaving (its NewQ quits): no takeover for that.
#[test]
fn a_primary_that_says_it_leaves_is_not_replaced() {
    use crate::net::failover::Verdict;
    let mut w = three_automatic(65, takeover_on());
    w.q.push(20.0, Ev::Leave(0));
    w.run(60.0);
    assert_eq!(w.fail.took_at, None, "{:?}", w.fail.verdicts);
    assert_eq!(w.fail.verdicts.last(), Some(&Verdict::Left));
    assert!(all_have(&w, 60.0, true, Some(RunState::Running)));
}

/// The primary is cut off from everyone for a while: the backup takes control
/// by itself; when the old primary is heard again it hears the higher term and
/// steps down to be the backup. One primary, and control never goes back by
/// itself.
#[test]
fn the_old_primary_returns_as_the_backup_and_control_stays() {
    let mut w = three_automatic(66, takeover_on());
    w.silence = Some((0, 20.0, 30.0));
    w.run(29.0);
    let took = w.fail.took_at.expect("taken while the primary was cut off");
    assert!(took > 20.0 + GRACE - 0.3 && took < 30.0, "{took}");
    // Two run a show for a moment, unheard by each other.
    assert_eq!(w.primary, 1);
    w.run(60.0);
    let down = w.fail.stepped_down.expect("the old primary stepped down");
    assert!((30.0..33.0).contains(&down), "{down}");
    assert_eq!(w.leaders(), vec![1], "one primary");
    assert!(w.nodes[0].follower.is_some(), "the old primary follows");
    assert_eq!(
        (w.fail.terms[0], w.fail.terms[1]),
        (2, 2),
        "the new term, obeyed"
    );
    assert_eq!(w.primary, 1, "no hand-back");
    assert!(all_have(&w, 60.0, true, Some(RunState::Running)));
    assert!(w.nodes[2].follower.as_ref().unwrap().in_step);
    // Nothing jumped or was put right, on the display or on the old primary
    // now following.
    for k in [0, 2] {
        let f = w.nodes[k].follower.as_ref().unwrap();
        assert_eq!(f.corrections, 0, "{k}: {:?}", f.corrected);
        assert!(w.jumps[k].is_empty(), "{k} jumped at {:?}", w.jumps[k]);
    }
}

/// The link between backup and primary is cut, and then the display's
/// beacons to the backup are lost for a while: the display's last word was
/// "I hear the primary", which an old word doesn't turn into "I don't". No
/// takeover, one primary.
#[test]
fn a_cut_link_and_lost_display_beacons_take_nothing() {
    let mut w = three_automatic(67, takeover_on());
    w.fail.cuts.push((0, 1, 20.0, f64::INFINITY));
    w.fail.cuts.push((2, 1, 21.0, 26.0));
    w.run(40.0);
    assert_eq!(w.fail.took_at, None, "{:?}", w.fail.verdicts);
    assert_eq!(w.primary, 0);
    assert_eq!(w.leaders(), vec![0]);
}

/// Two backups (1 and 2) and a display (3); the primary dies. Backup 1 (first
/// by id) takes control; backup 2 hears its beacon (a primary of a newer
/// term) before its session with it is made, and holds back rather than take
/// control too. One primary.
#[test]
fn a_second_backup_that_hears_the_new_primary_holds_back() {
    use crate::net::failover::Verdict;
    use crate::show::CueType;
    let mut w = World::new(3, Network::wired(), 68);
    let s =
        w.ts.show
            .make_cue(CueType::Send, None, w.ts.show.cues.len());
    w.send_cue = Some(s.id);
    w.ts.show.cues.push(s);
    w.run(5.0);
    assert!(w.locked(5.0), "the followers didn't lock");
    w.judge_from = 5.0;
    w.acts(&[(5.5, Act::Fire), (5.5, Act::RunTimeline)]);
    w.automatic_with(5.0, takeover_on(), &[1, 2]);
    // The new primary's session reaches each computer 4 s after its beacon:
    // past the second backup's turn (`STAGGER`).
    w.fail.adopt_delay = 4.0;
    w.run(20.0);
    w.dead[0] = true;
    w.run(45.0);
    assert_eq!(w.fail.took, vec![1], "{:?}", w.fail.verdicts);
    assert!(
        w.fail.verdicts.contains(&Verdict::NewerPrimary(id(1))),
        "{:?}",
        w.fail.verdicts
    );
    assert_eq!(w.leaders(), vec![1], "one primary");
    assert_eq!(w.fail.follows[2], 1, "the second backup follows the first");
    assert!(all_have(&w, 45.0, true, Some(RunState::Running)));
}

/// The primary stalls for 4 s (a freeze) at a grace of 3 s: the backup takes
/// control; when the old primary goes on it reads the newer term and steps
/// down. One primary at the end, and nothing jumps on the display.
#[test]
fn a_primary_that_stalls_past_the_grace_comes_back_as_the_backup() {
    let mut w = three_automatic(69, takeover_on());
    w.fail.frozen = vec![(0, 20.0, 24.0)];
    w.run(45.0);
    let took = w.fail.took_at.expect("taken during the stall");
    assert!(took > 20.0 + GRACE - 0.3 && took < 24.0, "{took}");
    assert!(w.fail.stepped_down.is_some_and(|t| t >= 24.0));
    assert_eq!(w.leaders(), vec![1], "one primary");
    assert!(all_have(&w, 45.0, true, Some(RunState::Running)));
    let f = w.nodes[2].follower.as_ref().unwrap();
    assert_eq!(f.corrections, 0, "{:?}", f.corrected);
    assert!(
        w.jumps[2].is_empty(),
        "the display jumped at {:?}",
        w.jumps[2]
    );
    assert!(w.worst <= 1, "{} frames apart at {}", w.worst, w.worst_at);
}

/// Four computers playing: 0 the primary, 1 and 2 backups (or a backup and a
/// computer that only plays sound), 3 a display; automatic takeover judged by
/// `backups`.
fn four_automatic(seed: u64, backups: &[usize]) -> World {
    use crate::show::CueType;
    let mut w = World::new(3, Network::wired(), seed);
    let s =
        w.ts.show
            .make_cue(CueType::Send, None, w.ts.show.cues.len());
    w.send_cue = Some(s.id);
    w.ts.show.cues.push(s);
    w.run(5.0);
    assert!(w.locked(5.0), "the followers didn't lock");
    w.judge_from = 5.0;
    w.acts(&[(5.5, Act::Fire), (5.5, Act::RunTimeline)]);
    w.automatic_with(5.0, takeover_on(), backups);
    w
}

/// The backup and a second computer (another backup, or one playing sound)
/// are cut off together from the primary and the display. The backup still
/// hears the second computer, which doesn't hear the primary either; but the
/// display, heard before and gone quiet with it, last said it heard the
/// primary: the backup holds (the safe side; the operator can still press
/// Take control).
#[test]
fn a_backup_cut_off_with_another_computer_holds_back() {
    use crate::net::failover::Verdict;
    let mut w = four_automatic(70, &[1]);
    w.run(20.0);
    for (a, b) in [(0, 1), (0, 2), (3, 1), (3, 2)] {
        w.fail.cuts.push((a, b, 20.0, f64::INFINITY));
    }
    w.run(45.0);
    assert_eq!(w.fail.took_at, None, "{:?}", w.fail.verdicts);
    assert!(
        w.fail.verdicts.contains(&Verdict::LostHearer(id(3))),
        "{:?}",
        w.fail.verdicts
    );
    assert_eq!(w.leaders(), vec![0]);
}

/// A backup that froze for 5 s (a stall) while the primary lives, with no
/// other computer to ask (primary and backup alone): when it goes on, its
/// first pass comes before it has read what the primary sent meanwhile. The
/// stall isn't counted as the primary's silence, and no pass right after a
/// stall takes control, so it doesn't.
#[test]
fn a_frozen_backup_does_not_take_control_on_thawing_while_the_primary_lives() {
    let mut w = playing_one(71, Network::wired(), |_| {});
    w.automatic(5.0, takeover_on(), 1);
    w.run(20.0);
    w.fail.frozen = vec![(1, 20.0, 25.0)];
    w.run(40.0);
    assert_eq!(w.fail.took_at, None, "{:?}", w.fail.verdicts);
    assert_eq!(w.leaders(), vec![0]);
}

/// The show gives a display to computer 2, which is off for the whole run;
/// primary and backup alone otherwise. The backup can't tell its own cable
/// from the primary's death, but it expects to hear computer 2: it holds.
#[test]
fn a_computer_the_show_names_and_never_heard_holds_a_takeover_back() {
    use crate::net::failover::Verdict;
    let mut w = World::new(2, Network::wired(), 72);
    w.dead[2] = true;
    w.run(5.0);
    w.acts(&[(5.5, Act::Fire)]);
    w.automatic(5.0, takeover_on(), 1);
    w.fail.named = vec![2];
    w.run(20.0);
    w.dead[0] = true;
    w.run(40.0);
    assert_eq!(w.fail.took_at, None, "{:?}", w.fail.verdicts);
    assert!(
        w.fail.verdicts.contains(&Verdict::Isolated),
        "{:?}",
        w.fail.verdicts
    );
    // Without the name, losing the primary is enough (two computers).
    let mut w = World::new(2, Network::wired(), 72);
    w.dead[2] = true;
    w.run(5.0);
    w.acts(&[(5.5, Act::Fire)]);
    w.automatic(5.0, takeover_on(), 1);
    w.run(20.0);
    w.dead[0] = true;
    w.run(40.0);
    assert!(w.fail.took_at.is_some(), "{:?}", w.fail.verdicts);
}

/// Two backups; the display's beacons to the first are lost for a few
/// seconds as the primary dies, so the first comes clear later than the
/// second. The second's turn counts from when it came clear, not from the
/// primary's silence: the first still takes control, and only it.
#[test]
fn the_first_backup_takes_control_though_its_display_beacons_were_lost() {
    let mut w = four_automatic(73, &[1, 2]);
    w.run(19.5);
    w.fail.cuts.push((3, 1, 19.5, 25.3));
    w.run(20.0);
    w.dead[0] = true;
    w.run(45.0);
    assert_eq!(w.fail.took, vec![1], "{:?}", w.fail.verdicts);
    assert_eq!(w.leaders(), vec![1], "one primary");
    assert!(all_have(&w, 45.0, true, Some(RunState::Running)));
}

/// A short stall (1.2 s), one pass, then a long one (10 s) before what the
/// primary sent after the first is read, the primary alive throughout: the
/// pass after the long stall doesn't take control (it follows a stall), and
/// the next has heard the primary.
#[test]
fn a_short_stall_then_a_long_one_takes_nothing_while_the_primary_lives() {
    let mut w = playing_one(74, Network::wired(), |_| {});
    w.automatic(5.0, takeover_on(), 1);
    w.run(20.0);
    w.fail.frozen = vec![(1, 20.0, 21.2), (1, 21.201, 31.2)];
    w.run(45.0);
    assert_eq!(w.fail.took_at, None, "{:?}", w.fail.verdicts);
    assert_eq!(w.leaders(), vec![0]);
}

/// A partition (as `a_backup_cut_off_with_another_computer_holds_back`), then
/// the backup stalls for 4 s: the display that went quiet with the primary
/// still holds it, judged against the silence as it was, not with the stall
/// taken off.
#[test]
fn a_backup_cut_off_and_then_stalled_still_holds_back() {
    let mut w = four_automatic(75, &[1]);
    w.run(20.0);
    for (a, b) in [(0, 1), (0, 2), (3, 1), (3, 2)] {
        w.fail.cuts.push((a, b, 20.0, f64::INFINITY));
    }
    w.fail.frozen = vec![(1, 24.0, 28.0)];
    w.run(50.0);
    assert_eq!(w.fail.took_at, None, "{:?}", w.fail.verdicts);
    assert_eq!(w.leaders(), vec![0]);
}

#[test]
fn a_followers_played_marks_go_with_another_show_and_stay_through_edits() {
    // The primary names its show; an older one names none (0, unwritten).
    let mut p = show_parts(1, "{}")[0].clone();
    let old = serde_json::to_string(&p).unwrap();
    assert!(!old.contains("\"show\""), "{old}");
    p.show = show_identity(4);
    let back: ShowPart = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
    assert_eq!(back.show, p.show);
    let older: ShowPart = serde_json::from_str(&old).unwrap();
    assert_eq!(older.show, 0);
    // The same show through its edits (one epoch), another for another.
    assert_eq!(show_identity(4), show_identity(4));
    assert_ne!(show_identity(4), show_identity(5));
    assert_ne!(show_identity(0), 0);
    let mut followed = None;
    assert!(
        !another_show(&mut followed, show_identity(4)),
        "the first taken"
    );
    assert!(
        !another_show(&mut followed, show_identity(4)),
        "an edit of it"
    );
    assert!(
        !another_show(&mut followed, 0),
        "an older primary's: nothing known"
    );
    assert!(
        another_show(&mut followed, show_identity(5)),
        "another show"
    );
    assert!(!another_show(&mut followed, show_identity(5)));
}

// ---- A wipe on every computer ----

impl World {
    /// Computer `k`'s wipe on `cue` now (its progress), if one is under way.
    fn wipe(&self, k: usize, cue: CueId) -> Option<f32> {
        self.nodes[k]
            .engine
            .active
            .iter()
            .find(|a| a.cue_id == cue)
            .and_then(|a| a.wipe.as_ref())
            .map(|w| w.progress.value)
    }

    fn plays(&self, k: usize, cue: CueId) -> bool {
        self.nodes[k].engine.active.iter().any(|a| a.cue_id == cue)
    }
}

/// A picture wiping in over another, fired on the primary: every display
/// computer draws the wipe from its own start of the cue, as it steps a
/// crossfade's level (the command's way and its own drawing of the picture
/// later than the primary: one 60 fps frame on the wired sim, measured, not
/// held to), never jumping; what it covers stays up under it there until
/// its own wipe ends, then goes; nothing is put right (R21).
#[test]
fn a_wipe_is_drawn_alike_on_every_computer_and_what_it_covers_goes_at_its_end() {
    let mut w = World::new(2, Network::wired(), 12);
    let under = w.with_text();
    let over = w.with_text();
    {
        let c = w.ts.show.cues.last_mut().unwrap();
        let m = c.kind.media_mut().unwrap();
        m.transition = crate::show::Transition::Iris;
        m.fade_in = 2.0;
        m.curve = crate::show::Curve::Linear;
    }
    w.run(4.0);
    w.acts(&[(4.5, Act::FireCue(under)), (6.0, Act::FireCue(over))]);
    w.run(5.9);
    let before: Vec<u64> = (1..3)
        .map(|k| w.nodes[k].follower.as_ref().unwrap().corrections)
        .collect();
    let mut seen: Vec<Vec<f32>> = vec![Vec::new(); 3];
    let mut t = 5.9;
    // At the pace of the real clock (each computer draws the text on a
    // thread of its own, as it would, before it shows and wipes), until
    // every computer has the new picture plain and the old one gone.
    let began = std::time::Instant::now();
    let done = |w: &World| {
        (0..3).all(|k| w.plays(k, over) && w.wipe(k, over).is_none() && !w.plays(k, under))
    };
    while !done(&w) {
        assert!(
            began.elapsed() < std::time::Duration::from_secs(20),
            "the wipes never ended: {:?}",
            (0..3).map(|k| w.wipe(k, over)).collect::<Vec<_>>()
        );
        t += 1.0 / 240.0;
        let ahead = (t - 5.9) - began.elapsed().as_secs_f64();
        if ahead > 0.0 {
            std::thread::sleep(std::time::Duration::from_secs_f64(ahead));
        }
        w.run(t);
        for (k, s) in seen.iter_mut().enumerate() {
            if let Some(v) = w.wipe(k, over) {
                s.push(v);
                assert!(w.plays(k, under), "computer {k} uncovered it early at {v}");
            }
        }
    }
    for (k, s) in seen.iter().enumerate() {
        assert!(
            s.iter().any(|v| *v > 0.2) && s.iter().any(|v| *v > 0.8),
            "computer {k} drew the wipe: {s:?}"
        );
        // A 1/240 s step of a 2 s wipe is 0.002; a 60 fps tick's 0.008.
        let most = s.windows(2).map(|p| p[1] - p[0]).fold(0.0, f32::max);
        let back = s.windows(2).any(|p| p[1] < p[0]);
        assert!(!back && most < 0.03, "computer {k}'s wipe jumped: {most}");
    }
    for k in 1..3 {
        assert_eq!(
            w.nodes[k].follower.as_ref().unwrap().corrections,
            before[k - 1],
            "computer {k}: nothing put right"
        );
    }
}
