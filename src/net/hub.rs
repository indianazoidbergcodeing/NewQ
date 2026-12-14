//! The show network's own thread: it owns this computer's identity, the beacon,
//! the listener and a session per peer, acts on what the peers say and what
//! the page asks, and publishes a `NetView` the UI reads without waiting.
//!
//! A computer that isn't switched on opens no socket at all (D1). Switched on,
//! it listens and announces itself. The primary connects to the others (D4):
//! to every computer of its network it hears, to every computer waiting to be
//! adopted, and to the addresses added by hand, again with a growing pause
//! while one can't be reached. Each side sends a `Hello` at once, then its
//! passcode proof; a computer then takes orders from a primary as
//! `node::judge` says, and says `Welcome`, or refuses with a sentence.
//!
//! For later stages: `Hub::send_to` and `Hub::broadcast` send a message to a
//! peer or to every computer of the network; messages the hub doesn't handle
//! itself come out of `Hub::take_events` as `NetEvent::Message`; a role change
//! of this computer comes out as `NetEvent::RoleChanged` and shows in
//! `NetView::me`.

use super::discover::{self, Beaconer, Heard};
use super::node::{self, Claim, Identity, Key, NodeId, Refusal, Role};
use super::proto::{self, Beacon, FrameError, Hello, Link, MonitorReport, Msg, StatusReport};
use super::session::{ConnId, Session, SessionEvent};
use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A peer not heard from (no beacon and no session) for this long is offline.
pub const OFFLINE_AFTER: Duration = Duration::from_secs(4);
/// A session with nothing from the other side for this long is dead.
pub const SILENT_FOR: Duration = Duration::from_secs(6);
/// A computer of another network, or waiting, not heard for this long is dropped from the list.
pub const FORGET_AFTER: Duration = Duration::from_secs(60);
/// Keep-alives and status reports.
pub const EVERY: Duration = Duration::from_secs(1);
/// The longest pause between tries at reaching a computer.
pub const MAX_BACKOFF: Duration = Duration::from_secs(10);
/// How long "Identify" shows the name.
pub const IDENTIFY_SECONDS: f32 = 8.0;
/// An adoption with no session after this long is said on the computer's row
/// (with why the last try failed), rather than "Adding…" for ever.
pub const ADOPT_PATIENCE: Duration = Duration::from_secs(10);
/// A failed dial to the same computer with the same error is logged at info
/// at most this often (each one at debug).
const DIAL_LOG_EVERY: Duration = Duration::from_secs(30);
/// One id beaconing from two ports, turn about, this many times within
/// `TWIN_WINDOW`, is two NewQs with one identity (a restart moves the port
/// once).
const TWIN_SWITCHES: usize = 3;
pub const TWIN_WINDOW: Duration = Duration::from_secs(10);
/// Connections accepted that haven't said hello yet, at most, in all and from
/// one address (several NewQs on one computer dial from one address, each
/// saying hello at once). One more is closed as it comes, with no threads
/// started for it.
pub const UNNAMED_MAX: usize = 16;
pub const UNNAMED_PER_ADDRESS: usize = 4;
/// A connection that hasn't said hello this long after it opened is closed (a
/// NewQ says it the moment it connects).
pub const HELLO_WITHIN: Duration = Duration::from_secs(3);
/// A primary with a passcode closes a session that says it is of its network
/// and hasn't proved the passcode this long after it opened (a NewQ proves it
/// straight after its hello): it would hold that computer's place.
pub const PROVE_WITHIN: Duration = Duration::from_secs(10);

/// Where the hub keeps its file and which ports it uses.
#[derive(Clone, Debug)]
pub struct HubConfig {
    /// The folder of `node.json`.
    pub dir: PathBuf,
    /// The show network's first port, and how many it has.
    pub port_base: u16,
    pub port_span: u16,
    /// Listen and announce on every adapter. Off (tests), only this computer.
    pub lan: bool,
}

impl HubConfig {
    /// The folder from `NEWQ_NODE_DIR` (else the log folder) and the ports from
    /// `NEWQ_NET_PORT` (else `discover::DEFAULT_PORT`).
    pub fn from_env() -> HubConfig {
        HubConfig {
            dir: node::node_dir(),
            port_base: std::env::var("NEWQ_NET_PORT")
                .ok()
                .and_then(|p| p.trim().parse().ok())
                .unwrap_or(discover::DEFAULT_PORT),
            port_span: discover::PORTS,
            lan: true,
        }
    }
}

/// What the page (or the command line) asks of the show network.
#[derive(Clone, Debug, PartialEq)]
pub enum NetAction {
    /// The switch "This computer is part of a show network".
    SetOn(bool),
    /// "Run the show network from this computer".
    BecomePrimary,
    /// Primary: take a waiting computer into the network.
    Adopt(NodeId),
    /// Primary: send a computer back to waiting.
    Release(NodeId),
    SetRole(NodeId, Role),
    /// Rename a computer (this one or, on the primary, another); empty = its own name.
    Rename(NodeId, String),
    /// Show a computer's name big on it.
    Identify(NodeId),
    AddAddress(String),
    RemoveAddress(String),
    /// Primary: the network's passcode (None: none). Waiting: accept only a
    /// primary that has it.
    SetPasscode(Option<String>),
    /// Primary: start NewQ again on a computer (a role change that needs it).
    Restart(NodeId),
    /// Primary: a computer starts NewQ at login, or not.
    StartAtLogin(NodeId, bool),
    // ---- Take control (stage 5) ----
    /// The backup takes control: it becomes the primary (D7).
    TakeControl,
    /// Primary: forget a computer of the network that is gone for good.
    Forget(NodeId),
}

/// What this computer has that the others are told about (set by the app).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalFacts {
    pub monitors: Vec<MonitorReport>,
    pub audio_devices: Vec<String>,
    /// Its windows are drawn in software (`gpu::drawing_in_software`).
    pub software: Option<crate::adapters::SoftwareDrawing>,
}

/// How this computer is playing with the others, told to the hub by the app
/// (stage 4a) for its status report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SyncFacts {
    pub clock_error_ms: Option<f64>,
    pub clock_locked: bool,
    pub rtt_ms: Option<f64>,
    pub show_version: Option<u64>,
    pub show_hash: Option<u64>,
    pub in_step: bool,
    pub standing: Option<String>,
    pub start_at_login: bool,
    // ---- Automatic takeover (`net::failover`) ----
    /// The show's setting (a follower's: the primary's show's).
    pub takeover: super::failover::Takeover,
    /// A follower holds the show the primary sent.
    pub show_from_primary: bool,
    /// The computers the show gives a display or a sound output to.
    pub named: Vec<NodeId>,
}

/// What the hub tells the app.
#[derive(Clone, Debug, PartialEq)]
pub enum NetEvent {
    /// This computer's role or the primary it follows changed.
    RoleChanged { role: Role, primary: Option<NodeId> },
    /// Show this computer's name big for this long.
    Identify { seconds: f32 },
    /// This computer took control (stage 5): by itself (automatic takeover)
    /// or by the operator's press, from the primary of this name.
    TookControl { from: String, took: proto::Took },
    /// This primary stepped down: `by` took control (`took`: how, when it
    /// said so).
    SteppedDown {
        by: String,
        took: Option<proto::Took>,
    },
    /// A message the hub doesn't handle itself, from a computer of the network.
    #[allow(dead_code)] // what later stages (clock, commands, show sync) receive
    Message { from: NodeId, msg: Msg },
}

/// A computer as the page shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeerView {
    pub id: NodeId,
    pub name: String,
    pub role: Role,
    pub version: String,
    /// It speaks this NewQ's protocol.
    pub compatible: bool,
    /// The network it belongs to, if any.
    pub network: Option<node::NetworkId>,
    /// In this computer's network.
    pub ours: bool,
    /// Switched on and not in any network: can be adopted.
    pub waiting: bool,
    pub online: bool,
    /// A session is up (it can be given orders).
    pub connected: bool,
    pub addr: Option<IpAddr>,
    pub status: Option<StatusReport>,
    /// A sentence for the page: why it can't be reached or refused.
    pub problem: Option<String>,
    /// An adoption asked for and not yet answered.
    pub adopting: bool,
    /// Two NewQs answer with its identity (from two ports): a sentence.
    pub twin: Option<String>,
}

/// An address added by hand, and what became of it.
#[derive(Clone, Debug, PartialEq)]
pub struct ManualView {
    pub text: String,
    pub note: Option<String>,
}

/// The primary this computer follows.
#[derive(Clone, Debug, PartialEq)]
pub struct Following {
    pub id: NodeId,
    pub name: String,
    pub online: bool,
    /// Seconds since it was last heard from, once that is `QUIET_AFTER` or
    /// more (stage 5: the backup's cue to take control).
    pub quiet_secs: Option<u64>,
}

/// The primary is said to have gone quiet after this long without a word.
pub const QUIET_AFTER: Duration = Duration::from_secs(2);
/// How long a NewQ that quits waits for its `Msg::Leaving` to go out.
const LEAVING_WAIT: Duration = Duration::from_millis(500);

/// Everything the UI shows of the show network, published by the hub.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetView {
    pub me: Identity,
    pub name: String,
    /// The port it listens on, while switched on.
    pub port: Option<u16>,
    /// Why it couldn't listen, or another trouble of this computer's.
    pub problem: Option<String>,
    pub peers: Vec<PeerView>,
    pub manual: Vec<ManualView>,
    pub following: Option<Following>,
    /// This computer's own report (its row on the primary's page).
    pub status: StatusReport,
    /// Its name is to be shown big until then.
    pub identify_until: Option<Instant>,
    /// This computer took control (stage 5) from the primary of this name,
    /// and its id when known (a sound output given to it stays with it:
    /// `network::sound_after_takeover`).
    pub took_control_from: Option<String>,
    pub took_control_from_id: Option<NodeId>,
    /// How and when it took control (while it is the primary).
    pub took: Option<proto::Took>,
    /// This computer was the primary and another took control: who, how
    /// (when it said), and when this computer heard of it (ms since 1970).
    /// Kept while it isn't the primary.
    pub stepped_down: Option<SteppedDown>,
    /// A backup: why it doesn't take control by itself while the primary is
    /// quiet (`failover::Verdict::words`).
    pub takeover_held: Option<String>,
    /// The address each computer with a session up is connected on, with the
    /// port it listens on (the Show network page shows it).
    pub reached: Vec<(NodeId, std::net::SocketAddr)>,
    /// This computer's network adapters (`paths`), best first.
    pub adapters: Vec<super::paths::Adapter>,
    /// Another NewQ with this computer's identity is heard: a sentence.
    pub twin: Option<String>,
    /// A follower: where it asks for the shared time.
    pub clock_with: Option<SocketAddr>,
}

impl NetView {
    pub fn is_primary(&self) -> bool {
        self.me.role == Role::Primary && self.me.on
    }

    /// The computers of this network that have reported (for choosing a
    /// display's monitor or an audio output's computer), by name.
    pub fn computers(&self) -> Vec<&PeerView> {
        let mut v: Vec<&PeerView> = self
            .peers
            .iter()
            .filter(|p| p.ours && p.status.is_some())
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    pub fn peer(&self, id: NodeId) -> Option<&PeerView> {
        self.peers.iter().find(|p| p.id == id)
    }

    /// What to call computer `id`: this one, a peer, or its id.
    pub fn name_of(&self, id: NodeId) -> String {
        if id == self.me.id {
            return self.name.clone();
        }
        self.peer(id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("computer {}", id.short()))
    }
}

/// Another computer took control from this one (`NetView::stepped_down`).
#[derive(Clone, Debug, PartialEq)]
pub struct SteppedDown {
    pub by: String,
    pub took: Option<proto::Took>,
    pub heard_ms: i64,
}

/// Now, in milliseconds since 1970 (`proto::Took::at_ms`).
pub fn wall_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

/// Everything that reaches the hub's thread.
pub enum Event {
    Heard(Heard),
    Session(SessionEvent),
    Accepted(TcpStream),
    Dialled(Target, Result<TcpStream, String>),
    Do(NetAction),
    Local(LocalFacts),
    /// This computer's media report (the media manager's; sent with the
    /// next status, not at once: it changes every second while copying).
    Media(Option<Box<crate::net::media::MediaReport>>),
    Send(NodeId, Msg),
    Broadcast(Msg),
    /// A frame's JSON as it is, to every computer (tests: what a later NewQ
    /// would send).
    #[cfg(test)]
    BroadcastJson(Vec<u8>),
    /// To the computers of this network (or one), ahead of other frames when
    /// `urgent` (stage 4a).
    Tell {
        to: Option<NodeId>,
        msg: Msg,
        urgent: bool,
    },
    Sync(SyncFacts),
    /// This NewQ is quitting: say `Msg::Leaving` to every computer, then
    /// answer (the app waits a moment for it).
    Leave(Sender<()>),
    Quit,
}

/// What a connection was made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Peer(NodeId),
    Manual(SocketAddr),
}

/// The handle the app holds: start, ask, read.
pub struct Hub {
    tx: Sender<Event>,
    /// A follower's shared clock (stage 4a): kept by the clock thread the hub
    /// starts while this computer follows a primary.
    clock: super::time::ClockHandle,
    primary_clock: super::time::PrimaryClock,
    view: Arc<Mutex<Arc<NetView>>>,
    events: Receiver<NetEvent>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Hub {
    /// Read this computer's identity and start the hub's thread. Nothing is
    /// opened on the network unless the identity is switched on. `wake` is
    /// called when the view changes or there are events (to rouse the UI).
    pub fn start(cfg: HubConfig, wake: impl Fn() + Send + Sync + 'static) -> Hub {
        let me = node::load(&cfg.dir);
        let (tx, rx) = crossbeam_channel::unbounded();
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
        let mut state = State::new(cfg, me, tx.clone(), ev_tx);
        state.wake = Arc::new(wake);
        let clock = state.clock.clone();
        let primary_clock = state.primary_clock.clone();
        state.recall_known(Instant::now());
        let view = Arc::new(Mutex::new(Arc::new(state.view())));
        let published = view.clone();
        let thread = std::thread::Builder::new()
            .name("net-hub".into())
            .spawn(move || {
                let _said = crate::crash::OnPanic(|| {
                    log::error!("show network: its thread stopped after a fault");
                });
                state.run(rx, &published);
            })
            .ok();
        Hub {
            tx,
            clock,
            primary_clock,
            view,
            events: ev_rx,
            thread,
        }
    }

    /// What the hub last published (never waits on the network).
    pub fn view(&self) -> Arc<NetView> {
        self.view.lock().clone()
    }

    pub fn ask(&self, a: NetAction) {
        let _ = self.tx.send(Event::Do(a));
    }

    pub fn set_local(&self, facts: LocalFacts) {
        let _ = self.tx.send(Event::Local(facts));
    }

    /// This computer's media report, sent with its status (`net::media`).
    pub fn set_media(&self, report: Option<crate::net::media::MediaReport>) {
        let _ = self.tx.send(Event::Media(report.map(Box::new)));
    }

    /// Send `msg` to computer `to` if a session with it is up (else dropped).
    #[allow(dead_code)] // for later stages
    pub fn send_to(&self, to: NodeId, msg: Msg) {
        let _ = self.tx.send(Event::Send(to, msg));
    }

    /// Send `msg` to every computer of the network with a session up.
    #[allow(dead_code)] // for later stages
    pub fn broadcast(&self, msg: Msg) {
        let _ = self.tx.send(Event::Broadcast(msg));
    }

    /// Send this JSON as a frame to every computer, as a later NewQ might.
    #[cfg(test)]
    pub fn broadcast_json(&self, json: &str) {
        let _ = self.tx.send(Event::BroadcastJson(json.as_bytes().to_vec()));
    }

    // ---- Playing together (stage 4a) ----

    /// Send `msg` to computer `to` of this network, or (None) to all of them,
    /// ahead of other frames when `urgent`. Dropped where no session is up.
    pub fn tell(&self, to: Option<NodeId>, msg: Msg, urgent: bool) {
        let _ = self.tx.send(Event::Tell { to, msg, urgent });
    }

    /// How this computer plays with the others, for its report.
    pub fn set_sync(&self, facts: SyncFacts) {
        let _ = self.tx.send(Event::Sync(facts));
    }

    /// A follower's shared clock.
    pub fn clock(&self) -> super::time::ClockHandle {
        self.clock.clone()
    }

    /// The shared time when this computer is the primary: its own clock, or
    /// the one it carried on when it took control (stage 5).
    pub fn primary_now(&self) -> f64 {
        self.primary_clock.now()
    }

    /// This NewQ is quitting on purpose: the other computers are told
    /// (`Msg::Leaving`), so a backup doesn't take control by itself for the
    /// silence. Waits at most about a second. (Dropping the hub says
    /// nothing: to the others that is a computer that stopped.)
    pub fn leave(&self) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        if self.tx.send(Event::Leave(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_millis(1200));
        }
    }

    /// What happened since the last call.
    pub fn take_events(&self) -> Vec<NetEvent> {
        self.events.try_iter().collect()
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = self.tx.send(Event::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A computer the hub knows of.
struct Peer {
    id: NodeId,
    name: String,
    role: Role,
    version: String,
    proto: u32,
    network: Option<node::NetworkId>,
    term: u64,
    on: bool,
    tcp_port: u16,
    addr: Option<IpAddr>,
    heard: Option<Instant>,
    /// The session that is up with it.
    conn: Option<ConnId>,
    status: Option<StatusReport>,
    problem: Option<String>,
    next_dial: Instant,
    backoff: Duration,
    dialling: bool,
    /// Primary: orders waiting for the session (an adoption).
    pending: Vec<Msg>,
    /// Remembered in `node.json` (stage 5): dialled at its last address even
    /// when its beacon isn't heard.
    known: bool,
    /// Every address its beacon came from lately (a computer with a VPN or
    /// Wi-Fi as well is heard on each): `addr` is the best (`paths::best`).
    heard_from: Vec<(IpAddr, Instant)>,
    /// Said once in the log: its session goes a worse way than `addr`.
    said_worse: bool,
    /// Its operating system, from its beacon (may be empty).
    system: String,
    /// The ports its beacons said lately, in the order they came.
    beacon_ports: VecDeque<(u16, Instant)>,
    /// Said in the log: two NewQs answer with its id (the two ports).
    twin_said: Option<(u16, u16)>,
    /// When the page asked to adopt it (cleared by its welcome).
    adopt_asked: Option<Instant>,
    /// Why the last dial failed, and what was last logged of it.
    dial_error: Option<String>,
    dial_logged: Option<(String, Instant)>,
    /// `problem` is this hub's "can't reach" sentence.
    reach_problem: bool,
    /// What its last beacon said of its primary (`Beacon::primary_ms`).
    primary_ms: Option<u64>,
}

impl Peer {
    fn new(id: NodeId) -> Peer {
        Peer {
            id,
            name: format!("computer {}", id.short()),
            role: Role::Alone,
            version: String::new(),
            proto: proto::PROTOCOL,
            network: None,
            term: 0,
            on: false,
            tcp_port: 0,
            addr: None,
            heard: None,
            conn: None,
            status: None,
            problem: None,
            next_dial: Instant::now(),
            backoff: Duration::from_millis(500),
            dialling: false,
            pending: Vec::new(),
            known: false,
            heard_from: Vec::new(),
            said_worse: false,
            system: String::new(),
            beacon_ports: VecDeque::new(),
            twin_said: None,
            adopt_asked: None,
            dial_error: None,
            dial_logged: None,
            reach_problem: false,
            primary_ms: None,
        }
    }

    fn heard_lately(&self, now: Instant) -> bool {
        self.heard
            .is_some_and(|t| now.saturating_duration_since(t) < OFFLINE_AFTER)
    }

    fn failed(&mut self, now: Instant) {
        self.dialling = false;
        self.next_dial = now + self.backoff;
        self.backoff = (self.backoff * 2).min(MAX_BACKOFF);
    }
}

struct Conn {
    session: Session,
    target: Option<Target>,
    peer: Option<NodeId>,
    hello: Option<Hello>,
    /// What our proof request was made over.
    nonce: u64,
    /// Their proof checked against our key: None when we have no key; unset
    /// until it arrives.
    proof: Option<Option<bool>>,
    /// They take orders from us (or will be adopted by us): they said
    /// `Welcome`, counted only while this computer is a primary.
    welcomed: bool,
    /// A primary's trust in a computer it runs (`heeded`): welcomed, and with a
    /// passcode, proved it, or given the key by this primary over this session.
    trusted: bool,
    /// Our own passcode proof waits for theirs (see `hello`).
    proof_withheld: bool,
    /// We take orders from them (`node::judge` said so, the passcode proved
    /// when this computer holds one).
    obeying: bool,
    closing: bool,
    /// When the connection was made (a hello is due within `HELLO_WITHIN`).
    opened: Instant,
    last_rx: Instant,
    last_ping: Instant,
    ping: u64,
    last_status: Option<Instant>,
}

/// The sockets that exist only while switched on.
struct Net {
    /// Kept for as long as it is to announce (it stops when dropped).
    _beacon: Beaconer,
    beacon_content: Arc<Mutex<Beacon>>,
    stop_listening: Arc<AtomicBool>,
    port: u16,
}

impl Drop for Net {
    fn drop(&mut self) {
        self.stop_listening.store(true, Ordering::Relaxed);
    }
}

struct Manual {
    text: String,
    addr: Option<SocketAddr>,
    note: Option<String>,
    /// A connection is being tried or is up.
    busy: bool,
    next: Instant,
    backoff: Duration,
}

struct State {
    cfg: HubConfig,
    me: Identity,
    local: LocalFacts,
    tx: Sender<Event>,
    out: Sender<NetEvent>,
    net: Option<Net>,
    problem: Option<String>,
    next_try_listen: Instant,
    peers: HashMap<NodeId, Peer>,
    conns: HashMap<ConnId, Conn>,
    next_conn: ConnId,
    manual: Vec<Manual>,
    manual_addrs: Arc<Mutex<Vec<SocketAddr>>>,
    identify_until: Option<Instant>,
    disk_free: Option<u64>,
    disk_looked: Option<Instant>,
    /// This computer's adapters (`paths`), looked at with the disk.
    adapters: Vec<super::paths::Adapter>,
    /// The kind of adapter this computer's session to its primary goes over.
    own_path: Option<super::paths::AdapterKind>,
    /// The media manager's report, sent in the status.
    media: Option<Box<crate::net::media::MediaReport>>,
    quit: bool,
    wake: Arc<dyn Fn() + Send + Sync>,
    // ---- Playing together (stage 4a) ----
    clock: super::time::ClockHandle,
    keeper: Option<(NodeId, super::time::Keeper)>,
    sync: SyncFacts,
    // ---- Take control (stage 5) ----
    primary_clock: super::time::PrimaryClock,
    started: Instant,
    /// The network the follower's clock was kept in.
    clock_network: Option<node::NetworkId>,
    /// The primary this computer took control from (its id, when known, and
    /// its name).
    took_from: Option<String>,
    took_from_id: Option<NodeId>,
    /// How this computer reached the computer it last reported to (its own
    /// row says so too, and the network test's report).
    link: Link,
    /// Another NewQ beaconing with this computer's id: where, when last
    /// heard, and how many of its beacons came.
    twin_self: Option<(SocketAddr, Instant, u32)>,
    // ---- Automatic takeover (`net::failover`) ----
    /// The primary this computer follows, and when it was last heard; set
    /// once a session with it has been obeyed in this run.
    primary_last: Option<(NodeId, Instant)>,
    /// That primary said it was leaving, at this time.
    primary_left: Option<(NodeId, Instant)>,
    /// The rule's last verdict (said in the log when it changes).
    verdict: Option<super::failover::Verdict>,
    /// What would hold a takeover back however the primary went
    /// (`failover::would_hold`), for the banner while it is heard.
    standing: Option<super::failover::Verdict>,
    /// When the hub's last pass ended (`failover::STALL_GAP`), and the
    /// primary's last word as it stood then.
    last_pass: Option<Instant>,
    pass_heard: Option<Instant>,
    /// This backup's own stalls, taken off the primary's silence, and
    /// whether this pass follows one.
    stalls: super::failover::Stalls,
    just_stalled: bool,
    /// Since when nothing but its turn holds a takeover back (`Facts::clear_for`).
    clear_since: Option<Instant>,
    /// How and when this computer took control.
    took: Option<proto::Took>,
    stepped_down: Option<SteppedDown>,
}

impl State {
    fn new(cfg: HubConfig, me: Identity, tx: Sender<Event>, out: Sender<NetEvent>) -> State {
        State {
            cfg,
            me,
            local: LocalFacts::default(),
            tx,
            out,
            net: None,
            problem: None,
            next_try_listen: Instant::now(),
            peers: HashMap::new(),
            conns: HashMap::new(),
            next_conn: 1,
            manual: Vec::new(),
            manual_addrs: Arc::new(Mutex::new(Vec::new())),
            identify_until: None,
            disk_free: None,
            disk_looked: None,
            adapters: Vec::new(),
            own_path: None,
            media: None,
            quit: false,
            wake: Arc::new(|| {}),
            clock: Default::default(),
            keeper: None,
            sync: SyncFacts::default(),
            primary_clock: Default::default(),
            started: Instant::now(),
            clock_network: None,
            took_from: None,
            took_from_id: None,
            link: Link::Unknown,
            twin_self: None,
            primary_last: None,
            primary_left: None,
            verdict: None,
            standing: None,
            last_pass: None,
            pass_heard: None,
            stalls: Default::default(),
            just_stalled: false,
            clear_since: None,
            took: None,
            stepped_down: None,
        }
    }

    fn run(&mut self, rx: Receiver<Event>, view: &Mutex<Arc<NetView>>) {
        let mut last_tick: Option<Instant> = None;
        while !self.quit {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(ev) => self.handle(ev),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }
            // Whatever else is waiting, before the view is published.
            for ev in rx.try_iter().take(256) {
                self.handle(ev);
                if self.quit {
                    break;
                }
            }
            if last_tick.is_none_or(|t| t.elapsed() >= Duration::from_millis(100)) {
                last_tick = Some(Instant::now());
                self.tick(Instant::now());
            }
            // Published (and the UI roused) only when something changed.
            let now = self.view();
            if now != **view.lock() {
                *view.lock() = Arc::new(now);
                (self.wake)();
            }
        }
        self.close_everything();
    }

    fn name(&self) -> String {
        self.me.display_name()
    }

    /// Keep the identity, on disk and for the beacon; tell the app when the
    /// role or the primary changed.
    fn set_me(&mut self, next: Identity) {
        if next == self.me {
            return;
        }
        let told = (self.me.role, self.me.primary) != (next.role, next.primary);
        if let Err(e) = node::save(&self.cfg.dir, &next) {
            log::warn!("show network: could not keep this computer's role: {e}");
        }
        // Only the computers it remembers changed: nothing to say.
        let only_known = node::Identity {
            known: self.me.known.clone(),
            ..next.clone()
        } == self.me;
        log::log!(
            if only_known {
                log::Level::Debug
            } else {
                log::Level::Info
            },
            "show network: this computer is {} ({}{})",
            next.role.described(),
            if next.on { "on" } else { "off" },
            next.primary_name
                .as_ref()
                .filter(|_| next.adopted())
                .map(|p| format!(", follows {p}"))
                .unwrap_or_default()
        );
        self.me = next;
        if told {
            let _ = self.out.send(NetEvent::RoleChanged {
                role: self.me.role,
                primary: self.me.primary.filter(|_| self.me.adopted()),
            });
        }
        self.refresh_beacon();
    }

    fn beacon(&self) -> Beacon {
        Beacon {
            proto: proto::PROTOCOL,
            version: proto::VERSION.into(),
            id: self.me.id,
            name: self.name(),
            role: self.me.role,
            network: self.me.network,
            tcp_port: self.net.as_ref().map_or(0, |n| n.port),
            show_version: self.sync.show_version,
            term: self.me.term,
            on: self.me.on,
            system: std::env::consts::OS.into(),
            primary_ms: self.primary_ms(Instant::now()),
        }
    }

    /// A follower: how long ago it last heard its primary (since it started,
    /// when it hasn't), for its beacon.
    fn primary_ms(&self, now: Instant) -> Option<u64> {
        if !self.me.adopted() || self.me.role == Role::Primary {
            return None;
        }
        let id = self.me.primary?;
        let last = self
            .primary_last
            .filter(|(p, _)| *p == id)
            .map_or(self.started, |(_, t)| t);
        Some(now.saturating_duration_since(last).as_millis() as u64)
    }

    fn refresh_beacon(&self) {
        if let Some(n) = &self.net {
            *n.beacon_content.lock() = self.beacon();
        }
    }

    fn handle(&mut self, ev: Event) {
        let now = Instant::now();
        match ev {
            Event::Quit => self.quit = true,
            Event::Heard(h) => self.heard(h, now),
            Event::Accepted(stream) => {
                if self.net.is_none() {
                    return;
                }
                let Ok(from) = stream.peer_addr() else {
                    return;
                };
                let unnamed = self
                    .conns
                    .values()
                    .filter(|c| c.target.is_none() && c.hello.is_none() && !c.closing)
                    .map(|c| c.session.peer.ip());
                if admits(unnamed, from.ip()) {
                    self.add_conn(stream, None, now);
                } else {
                    log::debug!(
                        "show network: a connection from {from} closed: too many that haven't \
                         said who they are"
                    );
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            }
            Event::Dialled(target, result) => self.dialled(target, result, now),
            Event::Session(SessionEvent::Hello(c, h)) => self.hello(c, h, now),
            Event::Session(SessionEvent::Msg(c, m)) => self.message(c, m, now),
            Event::Session(SessionEvent::Closed(c, why)) => self.closed(c, why, now),
            Event::Do(a) => self.act(a, now),
            Event::Local(f) => {
                if f != self.local {
                    self.local = f;
                    // Reported at once.
                    for c in self.conns.values_mut() {
                        c.last_status = None;
                    }
                }
            }
            Event::Media(m) => self.media = m,
            Event::Send(to, msg) => {
                // Only over a session this computer heeds: never to one that
                // only says it is that computer.
                let role = self.me.role;
                if let Some(c) = self
                    .peers
                    .get(&to)
                    .and_then(|p| p.conn)
                    .filter(|c| self.conns.get(c).is_some_and(|c| heeded(c, role)))
                {
                    self.send(c, &msg);
                }
            }
            Event::Tell { to, msg, urgent } => self.tell(to, &msg, urgent),
            Event::Sync(f) => self.sync = f,
            Event::Leave(done) => {
                self.say_leaving();
                let _ = done.send(());
            }
            #[cfg(test)]
            Event::BroadcastJson(body) => {
                let mut frame = (body.len() as u32).to_be_bytes().to_vec();
                frame.extend_from_slice(&body);
                self.broadcast_frame(Arc::new(frame));
            }
            Event::Broadcast(msg) => self.broadcast_frame(Arc::new(proto::encode(&msg))),
        }
    }

    /// One frame to every session this computer heeds (`heeded`).
    fn broadcast_frame(&mut self, frame: Arc<Vec<u8>>) {
        let role = self.me.role;
        let to: Vec<ConnId> = self
            .conns
            .iter()
            .filter(|(_, c)| heeded(c, role))
            .map(|(id, _)| *id)
            .collect();
        for c in to {
            if let Some(conn) = self.conns.get(&c)
                && !conn.session.send_bytes(frame.clone())
            {
                self.drop_slow(c);
            }
        }
    }

    // ---- the network, opened and closed with the switch ----

    fn open(&mut self, now: Instant) {
        if self.net.is_some() || now < self.next_try_listen {
            return;
        }
        let ip = if self.cfg.lan {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        };
        let mut bound = None;
        for p in discover::ports(self.cfg.port_base, self.cfg.port_span) {
            let Ok(udp) = UdpSocket::bind(SocketAddr::new(ip, p)) else {
                continue;
            };
            let Ok(tcp) = TcpListener::bind(SocketAddr::new(ip, p)) else {
                continue;
            };
            bound = Some((udp, tcp, p));
            break;
        }
        let Some((udp, tcp, port)) = bound else {
            self.problem = Some(format!(
                "No port free between {} and {}: is another program using them?",
                self.cfg.port_base,
                self.cfg.port_base.saturating_add(self.cfg.port_span - 1)
            ));
            self.next_try_listen = now + Duration::from_secs(5);
            return;
        };
        let content = Arc::new(Mutex::new(Beacon::default()));
        let beacon = match Beaconer::start(
            udp,
            self.cfg.port_base,
            self.cfg.port_span,
            self.cfg.lan,
            content.clone(),
            self.manual_addrs.clone(),
            self.tx.clone(),
            self.primary_clock.clone(),
        ) {
            Ok(b) => b,
            Err(e) => {
                self.problem = Some(format!("Couldn't announce this computer: {e}"));
                self.next_try_listen = now + Duration::from_secs(5);
                return;
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        if let Err(e) = listen(tcp, stop.clone(), self.tx.clone()) {
            self.problem = Some(format!("Couldn't listen for the other computers: {e}"));
            self.next_try_listen = now + Duration::from_secs(5);
            return;
        }
        log::info!("show network: listening on port {port}");
        self.problem = None;
        self.net = Some(Net {
            _beacon: beacon,
            beacon_content: content,
            stop_listening: stop,
            port,
        });
        self.refresh_beacon();
    }

    fn close_everything(&mut self) {
        if self.net.take().is_some() {
            log::info!("show network: stopped");
        }
        for (_, c) in self.conns.drain() {
            c.session.close();
        }
        for p in self.peers.values_mut() {
            p.conn = None;
            p.dialling = false;
        }
        self.peers
            .retain(|_, p| p.network.is_some() && p.network == self.me.network);
        for m in &mut self.manual {
            m.busy = false;
        }
    }

    // ---- what is heard and said ----

    /// Whether a beacon from `ip` can be this computer's own come back: from
    /// one of its addresses (looked at again before saying no: an address
    /// may have just changed).
    fn sent_from_here(&mut self, ip: IpAddr) -> bool {
        if from_here(ip, &self.adapters) {
            return true;
        }
        self.adapters = super::paths::own_adapters();
        from_here(ip, &self.adapters)
    }

    fn heard(&mut self, h: Heard, now: Instant) {
        let b = h.beacon;
        let Some(own_port) = self.net.as_ref().map(|n| n.port) else {
            return;
        };
        if b.id == self.me.id {
            // Its own beacon comes back; one with this id from another port
            // is a second NewQ with this computer's identity, and so is one
            // from an address that isn't this computer's (its `node.json`
            // copied to another computer: same id, same port).
            let elsewhere = b.tcp_port == own_port && !self.sent_from_here(h.from.ip());
            if b.tcp_port != 0 && (b.tcp_port != own_port || elsewhere) {
                let at = SocketAddr::new(h.from.ip(), b.tcp_port);
                let count = match self.twin_self {
                    // By port alone: on a LAN its beacons come from each of
                    // its addresses in turn.
                    Some((was, _, n)) if was.port() == at.port() => n.saturating_add(1),
                    _ => 1,
                };
                if count == TWIN_SWITCHES as u32 {
                    if elsewhere {
                        log::warn!(
                            "show network: another computer ({at}) has this computer's identity: its node.json was copied from here (remove it there, and NewQ makes a new one)"
                        );
                    } else {
                        log::warn!(
                            "show network: another NewQ with this computer's identity is running (it listens at {at}; this one on port {own_port})"
                        );
                    }
                }
                self.twin_self = Some((at, now, count));
            }
            return;
        }
        // The port the session with it says it listens on: a beacon from
        // another port is another NewQ with its id, and moves nothing.
        let pinned = self.pinned_port(b.id);
        let p = self.peers.entry(b.id).or_insert_with(|| Peer::new(b.id));
        p.beacon_ports.push_back((b.tcp_port, now));
        while p.beacon_ports.len() > 64
            || p.beacon_ports
                .front()
                .is_some_and(|(_, t)| now.saturating_duration_since(*t) > TWIN_WINDOW)
        {
            p.beacon_ports.pop_front();
        }
        let twin = twin_ports(&p.beacon_ports, now);
        if let Some((a, c)) = twin
            && p.twin_said != twin
        {
            log::warn!(
                "show network: two NewQs answer as {} at {}, from ports {a} and {c}: one is left over on that computer{}",
                p.name,
                h.from.ip(),
                match pinned {
                    Some(port) => format!("; this computer keeps to the one on port {port}"),
                    None => String::new(),
                }
            );
            p.twin_said = twin;
        }
        if pinned.is_some_and(|port| port != b.tcp_port) {
            return;
        }
        p.system = b.system;
        // Heard again after a silence (a computer started again): dialled at
        // once rather than after the pause its silence grew (stage 5).
        if !p.heard_lately(now) && p.conn.is_none() && !p.dialling {
            p.next_dial = now;
            p.backoff = Duration::from_millis(500);
        }
        p.name = b.name;
        p.role = b.role;
        p.version = b.version;
        p.proto = b.proto;
        p.network = b.network;
        p.term = b.term;
        p.on = b.on;
        p.tcp_port = b.tcp_port;
        // Every address it is heard from lately; the best one is used (a
        // LAN before its VPN: `paths`).
        let ip = h.from.ip();
        p.heard_from
            .retain(|(a, t)| *a != ip && now.saturating_duration_since(*t) < OFFLINE_AFTER);
        p.heard_from.push((ip, now));
        let mut candidates: Vec<IpAddr> = p.addr.into_iter().collect();
        candidates.extend(p.heard_from.iter().map(|(a, _)| *a));
        // (The address in use first: an equal one doesn't replace it.)
        let fresh: Vec<IpAddr> = candidates
            .iter()
            .copied()
            .filter(|a| p.heard_from.iter().any(|(h, _)| h == a))
            .collect();
        let best = super::paths::best(&fresh, &self.adapters).unwrap_or(ip);
        if p.addr != Some(best) {
            if p.addr.is_some() {
                log::info!(
                    "show network: {} is reached at {best} (heard at {})",
                    p.name,
                    fresh
                        .iter()
                        .map(IpAddr::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            p.addr = Some(best);
        }
        p.heard = Some(now);
        p.primary_ms = b.primary_ms;
        if b.proto != proto::PROTOCOL {
            p.problem = Some(proto::mismatch_sentence(
                &p.name,
                &p.version,
                proto::VERSION,
            ));
        } else if p
            .problem
            .as_deref()
            .is_some_and(|s| s.ends_with("update one of them."))
        {
            p.problem = None;
        }
    }

    fn add_conn(&mut self, stream: TcpStream, target: Option<Target>, now: Instant) {
        let id = self.next_conn;
        self.next_conn += 1;
        let session = match Session::start(id, stream, self.tx.clone()) {
            Ok(s) => s,
            Err(e) => {
                log::debug!("show network: a connection failed to start: {e}");
                return;
            }
        };
        let nonce = node::random_u64();
        let conn = Conn {
            session,
            target,
            peer: match target {
                Some(Target::Peer(p)) => Some(p),
                _ => None,
            },
            hello: None,
            nonce,
            proof: None,
            welcomed: false,
            trusted: false,
            proof_withheld: false,
            obeying: false,
            closing: false,
            opened: now,
            last_rx: now,
            last_ping: now,
            ping: 0,
            last_status: None,
        };
        let hello = Msg::Hello(Hello {
            proto: proto::PROTOCOL,
            version: proto::VERSION.into(),
            id: self.me.id,
            name: self.name(),
            role: self.me.role,
            network: self.me.network,
            term: self.me.term,
            nonce,
            tcp_port: self.net.as_ref().map_or(0, |n| n.port),
            took: self.took.filter(|_| self.me.role == Role::Primary),
        });
        conn.session.send(&hello);
        self.conns.insert(id, conn);
    }

    fn dialled(&mut self, target: Target, result: Result<TcpStream, String>, now: Instant) {
        match result {
            Ok(stream) if self.net.is_some() => self.add_conn(stream, Some(target), now),
            Ok(_) => {}
            Err(e) => match target {
                Target::Peer(id) => {
                    if let Some(p) = self.peers.get_mut(&id) {
                        p.failed(now);
                        // Each failure at debug; at info the first, a new
                        // error, and the same one again every 30 s.
                        let say = p.dial_logged.as_ref().is_none_or(|(was, t)| {
                            *was != e || now.saturating_duration_since(*t) >= DIAL_LOG_EVERY
                        });
                        if say {
                            log::info!("show network: {} can't be reached: {e}", p.name);
                            p.dial_logged = Some((e.clone(), now));
                        } else {
                            log::debug!("show network: {} can't be reached: {e}", p.name);
                        }
                        p.dial_error = Some(e);
                    }
                }
                Target::Manual(a) => {
                    if let Some(m) = self.manual.iter_mut().find(|m| m.addr == Some(a)) {
                        m.busy = false;
                        m.note = Some(format!("Nothing answers at {}.", m.text));
                        m.next = now + m.backoff;
                        m.backoff = (m.backoff * 2).min(MAX_BACKOFF);
                    }
                }
            },
        }
    }

    fn send(&mut self, c: ConnId, msg: &Msg) {
        if let Some(conn) = self.conns.get(&c)
            && !conn.session.send(msg)
        {
            self.drop_slow(c);
        }
    }

    /// A peer too far behind (its queue full) or gone: its session ends.
    fn drop_slow(&mut self, c: ConnId) {
        if let Some(conn) = self.conns.get_mut(&c)
            && !conn.closing
        {
            conn.closing = true;
            conn.session.close();
        }
    }

    fn refuse(&mut self, c: ConnId, why: Refusal) {
        let text = why.sentence(&self.name());
        self.send(c, &Msg::Refused { why, text });
        if let Some(conn) = self.conns.get_mut(&c) {
            conn.closing = true;
            conn.session.close_after_queue();
        }
    }

    fn hello(&mut self, c: ConnId, h: Hello, now: Instant) {
        let Some(conn) = self.conns.get_mut(&c) else {
            return;
        };
        conn.last_rx = now;
        if h.id == self.me.id {
            // An address added by hand that is this computer.
            if let Some(Target::Manual(a)) = conn.target
                && let Some(m) = self.manual.iter_mut().find(|m| m.addr == Some(a))
            {
                m.note = Some("That is this computer.".into());
            }
            conn.closing = true;
            conn.session.close();
            return;
        }
        // One session per computer: a second one (found twice, or a second
        // NewQ with its identity) is let go while the first is heeded. One
        // that isn't yet (or never will be: a program that only says it is
        // that computer) doesn't keep the real one out: both stay until one
        // is heeded, which closes the other (`hold_only`).
        let role = self.me.role;
        if let Some(p) = self.peers.get(&h.id)
            && let Some(other) = p.conn
            && other != c
            && self.conns.get(&other).is_some_and(|o| heeded(o, role))
        {
            if let Some(conn) = self.conns.get_mut(&c) {
                conn.closing = true;
                conn.session.close();
            }
            return;
        }
        let Some(conn) = self.conns.get_mut(&c) else {
            return;
        };
        conn.peer = Some(h.id);
        let manual = match conn.target {
            Some(Target::Manual(a)) => Some(a),
            _ => None,
        };
        let ip = conn.session.peer.ip();
        let their_port = conn.session.peer.port();
        let mac = self.me.passcode.map(|k| k.proof(h.nonce, self.me.id));
        let p = self.peers.entry(h.id).or_insert_with(|| Peer::new(h.id));
        p.name = h.name.clone();
        p.role = h.role;
        p.version = h.version.clone();
        p.proto = h.proto;
        p.network = h.network;
        p.term = h.term;
        p.conn = Some(c);
        p.dialling = false;
        // It answered on its port: it is switched on.
        p.on = true;
        if p.addr.is_none() {
            p.addr = Some(ip);
        }
        // Dialled by this computer: the port it answered on is the one it
        // listens on (kept for a restart, stage 5; a beacon may never come).
        if manual.is_some() && p.tcp_port == 0 {
            p.addr = Some(ip);
            p.tcp_port = their_port;
        }
        // The port it says it listens on holds for as long as this session
        // does (a beacon from another port is another NewQ with its id).
        if h.tcp_port != 0 {
            p.tcp_port = h.tcp_port;
        }
        p.dial_error = None;
        p.dial_logged = None;
        if let Some(a) = manual
            && let Some(m) = self.manual.iter_mut().find(|m| m.addr == Some(a))
        {
            m.note = Some(format!("Found {}.", h.name));
        }
        // A computer holding the key that isn't a primary proves it only to
        // a peer that proved it first (a primary always goes first): else
        // anyone could have it sign their own nonce under its id, and pass
        // that on to another computer as a primary's proof (a relay).
        let withhold = mac.is_some() && self.me.role != Role::Primary;
        if let Some(conn) = self.conns.get_mut(&c) {
            conn.hello = Some(h);
            conn.proof_withheld = withhold;
        }
        if !withhold {
            self.send(c, &Msg::Prove { mac });
        }
    }

    /// The claim a primary's session makes.
    fn claim_of(&self, conn: &Conn) -> Option<Claim> {
        let h = conn.hello.as_ref()?;
        if h.role != Role::Primary {
            return None;
        }
        Some(Claim {
            from: h.id,
            from_name: h.name.clone(),
            network: h.network?,
            term: h.term,
            proof: conn.proof.flatten().map(Some).unwrap_or_else(|| {
                // We have a key and they sent no proof.
                self.me.passcode.map(|_| false)
            }),
        })
    }

    fn proved(&mut self, c: ConnId, mac: Option<String>) {
        let Some(conn) = self.conns.get_mut(&c) else {
            return;
        };
        let Some(h) = &conn.hello else {
            return;
        };
        let checked = self.me.passcode.map(|k| {
            mac.as_deref()
                .is_some_and(|m| k.checks(m, conn.nonce, h.id))
        });
        conn.proof = Some(checked);
        // Its proof checked out: this computer's own, withheld until now,
        // goes (before any `Welcome`, so a primary has it when that comes).
        let ours = (conn.proof_withheld && checked == Some(true))
            .then(|| self.me.passcode.map(|k| k.proof(h.nonce, self.me.id)))
            .flatten();
        let (role, network) = (h.role, h.network);
        if let Some(mac) = ours {
            conn.proof_withheld = false;
            self.send(c, &Msg::Prove { mac: Some(mac) });
        }
        let conn = &self.conns[&c];
        if let Some(claim) = self.claim_of(conn) {
            match node::judge(&self.me, &claim) {
                Ok(()) => {
                    if self.me.network.is_some() {
                        let was_primary = self.me.role == Role::Primary;
                        let next = node::obey(&self.me, &claim);
                        if was_primary {
                            // A newer primary (a backup that took control):
                            // this one steps down to be the backup (stage 5),
                            // and lets go of the computers it ran.
                            let took = conn.hello.as_ref().and_then(|h| h.took);
                            log::warn!(
                                "show network: {} took control{} (turn {}): this computer is \
                                 the backup now",
                                claim.from_name,
                                if took.is_some_and(|t| t.automatic) {
                                    " by itself (automatic takeover)"
                                } else {
                                    ""
                                },
                                claim.term
                            );
                            self.stepped_down = Some(SteppedDown {
                                by: claim.from_name.clone(),
                                took,
                                heard_ms: wall_ms(),
                            });
                            self.took = None;
                            let _ = self.out.send(NetEvent::SteppedDown {
                                by: claim.from_name.clone(),
                                took,
                            });
                            for (id, conn) in self.conns.iter_mut() {
                                if *id != c && !conn.closing {
                                    conn.closing = true;
                                    conn.session.close();
                                }
                            }
                        }
                        self.set_me(next);
                        if let Some(conn) = self.conns.get_mut(&c) {
                            conn.obeying = true;
                            conn.last_status = None;
                        }
                        // A primary that said it was leaving is back once a
                        // new session with it is heeded (judged, the proof
                        // checked): not by a hello alone.
                        if self.primary_left.is_some_and(|(p, _)| p == claim.from) {
                            log::info!("show network: {} is back after leaving", claim.from_name);
                            self.primary_left = None;
                        }
                        self.leave_other_primaries(c);
                        self.hold_only(c);
                    }
                    self.send(c, &Msg::Welcome);
                }
                Err(why) => self.refuse(c, why),
            }
            return;
        }
        self.latch_trust(c);
        // A computer of this network that should know the passcode and doesn't.
        if self.me.role == Role::Primary
            && network.is_some()
            && network == self.me.network
            && role != Role::Primary
            && checked == Some(false)
        {
            self.refuse(c, Refusal::Passcode);
        }
    }

    /// Now that this computer follows the primary on `keep`, the sessions with
    /// any other primary end.
    fn leave_other_primaries(&mut self, keep: ConnId) {
        let others: Vec<ConnId> = self
            .conns
            .iter()
            .filter(|(id, c)| {
                **id != keep
                    && !c.closing
                    && c.hello.as_ref().is_some_and(|h| {
                        h.role == Role::Primary
                            && (h.network != self.me.network || h.term < self.me.term)
                    })
            })
            .map(|(id, _)| *id)
            .collect();
        for c in others {
            let why = match self.conns[&c].hello.as_ref() {
                Some(h) if h.network == self.me.network => Refusal::OldTerm { seen: self.me.term },
                _ => Refusal::OtherNetwork,
            };
            self.refuse(c, why);
        }
        for c in self.conns.values_mut() {
            if c.session.id != keep {
                c.obeying = false;
            }
        }
    }

    /// A primary trusts a computer that welcomed it once it has proved the
    /// passcode (or when the network has none).
    fn latch_trust(&mut self, c: ConnId) {
        let key = self.me.passcode.is_some();
        let primary = self.me.role == Role::Primary;
        let Some(conn) = self.conns.get_mut(&c) else {
            return;
        };
        if primary
            && conn.welcomed
            && !conn.trusted
            && !conn.closing
            && (!key || conn.proof == Some(Some(true)))
        {
            conn.trusted = true;
            self.hold_only(c);
        }
    }

    /// This primary gave its key (or its network) to the computer on session
    /// `c` itself (Add to the show, a new passcode): it is trusted on it.
    fn gave_key(&mut self, c: ConnId) {
        if self.me.role != Role::Primary {
            return;
        }
        if let Some(conn) = self.conns.get_mut(&c)
            && !conn.closing
            && !conn.trusted
        {
            conn.trusted = true;
            self.hold_only(c);
        }
    }

    /// Session `c` is now the one heeded with its computer: it is that
    /// computer's place, and any other session claiming its id ends.
    fn hold_only(&mut self, c: ConnId) {
        let Some(id) = self.conns.get(&c).and_then(|conn| conn.peer) else {
            return;
        };
        if let Some(p) = self.peers.get_mut(&id) {
            p.conn = Some(c);
        }
        for (other, conn) in self.conns.iter_mut() {
            if *other != c && conn.peer == Some(id) && !conn.closing {
                log::info!(
                    "show network: a second connection as {} (from {}) is closed",
                    conn.hello
                        .as_ref()
                        .map_or("a computer", |h| h.name.as_str()),
                    conn.session.peer
                );
                conn.closing = true;
                conn.obeying = false;
                conn.session.close();
            }
        }
    }

    fn message(&mut self, c: ConnId, m: Msg, now: Instant) {
        let Some(conn) = self.conns.get_mut(&c) else {
            return;
        };
        conn.last_rx = now;
        if conn.closing {
            return;
        }
        let obeying = conn.obeying;
        let from = conn.peer;
        let from_primary = conn.hello.as_ref().is_some_and(|h| h.role == Role::Primary);
        match m {
            Msg::Hello(_) | Msg::Unknown => {}
            Msg::Prove { mac } => self.proved(c, mac),
            Msg::Ping { n } => self.send(c, &Msg::Pong { n }),
            Msg::Leaving => {
                if obeying && from.is_some() && from == self.me.primary {
                    log::info!(
                        "show network: the primary says it is leaving (its NewQ quits or it \
                         left the show network)"
                    );
                    self.primary_left = from.map(|id| (id, now));
                }
            }
            Msg::Pong { .. } => {}
            Msg::Welcome => {
                // Said by a computer that takes orders from this one: it means
                // something only to a primary (only a primary is judged and
                // obeyed). Anywhere else it is passed by.
                if self.me.role != Role::Primary {
                    log::debug!(
                        "show network: a welcome to a computer that isn't a primary, passed by"
                    );
                    return;
                }
                conn.welcomed = true;
                let mut keyed = false;
                if let Some(p) = from.and_then(|id| self.peers.get_mut(&id)) {
                    p.backoff = Duration::from_millis(500);
                    p.problem = None;
                    p.reach_problem = false;
                    p.adopt_asked = None;
                    let pending = std::mem::take(&mut p.pending);
                    for msg in pending {
                        keyed |= matches!(msg, Msg::Adopt { .. });
                        self.send(c, &msg);
                    }
                }
                if keyed {
                    self.gave_key(c);
                }
                self.latch_trust(c);
            }
            Msg::Refused { text, .. } => {
                conn.closing = true;
                if let Some(p) = from.and_then(|id| self.peers.get_mut(&id)) {
                    p.problem = Some(text);
                    p.reach_problem = false;
                    p.adopt_asked = None;
                    p.pending.clear();
                    p.next_dial = now + MAX_BACKOFF;
                }
            }
            Msg::Status(s) => {
                // A report counts from a session heeded (a stranger saying it is
                // that computer doesn't write its row).
                if !heeded(conn, self.me.role) {
                    return;
                }
                if let Some(p) = from.and_then(|id| self.peers.get_mut(&id)) {
                    p.name = s.name.clone();
                    p.role = s.role;
                    p.network = s.network;
                    p.term = s.term;
                    p.status = Some(*s);
                }
            }
            Msg::Adopt {
                network,
                term,
                key,
                role,
                primary_name,
            } => {
                if !from_primary {
                    return;
                }
                if obeying && self.me.network == Some(network) {
                    // The passcode changed (or was given again).
                    let mut next = self.me.clone();
                    next.passcode = key;
                    next.primary_name = Some(primary_name);
                    next.term = next.term.max(term);
                    self.set_me(next);
                } else {
                    let Some(mut claim) = self.claim_of(&self.conns[&c]) else {
                        return;
                    };
                    claim.network = network;
                    claim.term = term;
                    claim.from_name = primary_name;
                    match node::adopt(&self.me, &claim, key, role) {
                        Ok(next) => {
                            log::info!("show network: adopted by {}", claim.from_name);
                            self.set_me(next);
                            if let Some(conn) = self.conns.get_mut(&c) {
                                conn.obeying = true;
                            }
                            self.leave_other_primaries(c);
                            self.hold_only(c);
                        }
                        Err(why) => {
                            self.refuse(c, why);
                            return;
                        }
                    }
                }
                self.report(c, now);
            }
            Msg::Release => {
                if obeying {
                    let next = node::release(&self.me);
                    self.set_me(next);
                    if let Some(conn) = self.conns.get_mut(&c) {
                        conn.obeying = false;
                    }
                    self.report(c, now);
                }
            }
            Msg::SetRole { role } => {
                if obeying && let Some(next) = node::set_role(&self.me, role) {
                    self.set_me(next);
                    self.report(c, now);
                }
            }
            Msg::Rename { name } => {
                if obeying {
                    let next = node::rename(&self.me, &name);
                    self.set_me(next);
                    self.report(c, now);
                }
            }
            Msg::Identify { seconds } => {
                if obeying {
                    self.identify(seconds, now);
                }
            }
            #[allow(unreachable_patterns)] // none yet: later stages add them
            other => {
                // A message of a later stage: for the app, from a computer of
                // the network, only over a session this computer heeds. A
                // follower hears its primary alone (the session it obeys); a
                // primary, the computers it trusts. `from` is then the id that
                // session proved (or, with no passcode, said).
                if heeded(conn, self.me.role)
                    && let Some(from) = from
                {
                    let _ = self.out.send(NetEvent::Message { from, msg: other });
                    // Commands are timed: the app is roused at once.
                    (self.wake)();
                }
            }
        }
    }

    fn identify(&mut self, seconds: f32, now: Instant) {
        let seconds = seconds.clamp(1.0, 60.0);
        self.identify_until = Some(now + Duration::from_secs_f32(seconds));
        log::info!("show network: asked to show this computer's name");
        let _ = self.out.send(NetEvent::Identify { seconds });
    }

    fn closed(&mut self, c: ConnId, why: FrameError, now: Instant) {
        let Some(conn) = self.conns.remove(&c) else {
            return;
        };
        let peer = conn.peer;
        if let FrameError::Mismatch { name, version, .. } = &why {
            let text = proto::mismatch_sentence(name, version, proto::VERSION);
            match conn.target {
                Some(Target::Manual(a)) => {
                    if let Some(m) = self.manual.iter_mut().find(|m| m.addr == Some(a)) {
                        m.note = Some(text.clone());
                        // Not tried again until it is added again.
                        m.next = now + Duration::from_secs(3600);
                    }
                }
                _ => {
                    if let Some(p) = peer.and_then(|id| self.peers.get_mut(&id)) {
                        p.problem = Some(text.clone());
                    }
                }
            }
            log::info!("show network: {text}");
        } else if conn.obeying {
            log::info!("show network: the connection to the primary ended ({why})");
        }
        if let Some(Target::Manual(a)) = conn.target
            && let Some(m) = self.manual.iter_mut().find(|m| m.addr == Some(a))
        {
            m.busy = false;
            if !matches!(why, FrameError::Mismatch { .. }) {
                m.next = now + m.backoff;
                m.backoff = (m.backoff * 2).min(MAX_BACKOFF);
            }
        }
        if let Some(id) = peer
            && self.peers.get(&id).is_some_and(|p| p.conn == Some(c))
        {
            // Another session with it still up (two at once, neither heeded
            // yet) takes its place.
            let role = self.me.role;
            let next = self
                .conns
                .iter()
                .filter(|(_, o)| o.peer == Some(id) && !o.closing && o.hello.is_some())
                .max_by_key(|(k, o)| (heeded(o, role), **k))
                .map(|(k, _)| *k);
            if let Some(p) = self.peers.get_mut(&id) {
                p.conn = next;
                if next.is_none() {
                    p.failed(now);
                }
            }
        }
        if let Some(Target::Peer(id)) = conn.target
            && let Some(p) = self.peers.get_mut(&id)
            && p.dialling
        {
            // Connected, but it never said hello.
            p.failed(now);
        }
    }

    // ---- what the page asks ----

    fn act(&mut self, a: NetAction, now: Instant) {
        log::info!("show network: {a:?}");
        match a {
            NetAction::SetOn(true) => {
                let next = node::switch_on(&self.me);
                self.set_me(next);
            }
            NetAction::SetOn(false) => {
                self.say_leaving();
                let next = node::switch_off(&self.me);
                self.set_me(next);
                self.close_everything();
            }
            NetAction::BecomePrimary => {
                if self.me.adopted() {
                    return;
                }
                let next = node::become_primary(&self.me);
                self.set_me(next);
                // Sessions made while waiting were the other way round.
                for c in self.conns.values() {
                    c.session.close();
                }
            }
            NetAction::Adopt(id) => {
                if self.me.role != Role::Primary {
                    return;
                }
                let Some(network) = self.me.network else {
                    return;
                };
                let msg = Msg::Adopt {
                    network,
                    term: self.me.term,
                    key: self.me.passcode,
                    role: Role::Display,
                    primary_name: self.name(),
                };
                let Some(p) = self.peers.get_mut(&id) else {
                    return;
                };
                p.problem = None;
                p.reach_problem = false;
                let up = p
                    .conn
                    .filter(|c| self.conns.get(c).is_some_and(|c| c.welcomed));
                match up {
                    Some(c) => {
                        self.send(c, &msg);
                        self.gave_key(c);
                    }
                    None => {
                        p.adopt_asked = Some(now);
                        p.pending = vec![msg];
                        p.next_dial = now;
                        p.backoff = Duration::from_millis(500);
                    }
                }
            }
            NetAction::Release(id) => self.order(id, Msg::Release),
            NetAction::Restart(id) => self.order(id, Msg::Restart),
            NetAction::StartAtLogin(id, on) => self.order(id, Msg::StartAtLogin { on }),
            NetAction::TakeControl => self.take_control(now, None),
            NetAction::Forget(id) => {
                if self.me.role != Role::Primary {
                    return;
                }
                let up = self
                    .peers
                    .get(&id)
                    .and_then(|p| p.conn)
                    .is_some_and(|c| self.conns.get(&c).is_some_and(|c| !c.closing));
                if up {
                    // Still here: release it rather.
                    return;
                }
                self.peers.remove(&id);
                let next = node::forget(&self.me, id);
                self.set_me(next);
            }
            NetAction::SetRole(id, role) => {
                if Role::GIVEN.contains(&role) {
                    self.order(id, Msg::SetRole { role });
                }
            }
            NetAction::Rename(id, name) => {
                if id == self.me.id {
                    let next = node::rename(&self.me, &name);
                    self.set_me(next);
                } else {
                    self.order(id, Msg::Rename { name });
                }
            }
            NetAction::Identify(id) => {
                if id == self.me.id {
                    self.identify(IDENTIFY_SECONDS, now);
                } else {
                    self.order(
                        id,
                        Msg::Identify {
                            seconds: IDENTIFY_SECONDS,
                        },
                    );
                }
            }
            NetAction::AddAddress(text) => {
                let text = text.trim().to_string();
                if self.manual.iter().any(|m| m.text == text) {
                    return;
                }
                let (addr, note) = match discover::parse_address(&text) {
                    Ok(a) => (Some(a), Some("Looking…".to_string())),
                    Err(e) => (None, Some(e)),
                };
                self.manual.push(Manual {
                    text,
                    addr,
                    note,
                    busy: false,
                    next: now,
                    backoff: Duration::from_millis(500),
                });
                self.sync_manual();
            }
            NetAction::RemoveAddress(text) => {
                self.manual.retain(|m| m.text != text);
                self.sync_manual();
            }
            NetAction::SetPasscode(pass) => {
                let key = pass
                    .as_deref()
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(Key::from_passcode);
                if self.me.adopted() {
                    return;
                }
                let mut next = self.me.clone();
                next.passcode = key;
                self.set_me(next);
                // The computers of the network are given the new key over
                // the sessions they already trust.
                if self.me.role == Role::Primary
                    && let Some(network) = self.me.network
                {
                    let me_role = self.me.role;
                    let ours: Vec<(ConnId, Role)> = self
                        .peers
                        .values()
                        .filter(|p| p.network == Some(network))
                        .filter_map(|p| Some((p.conn?, p.role)))
                        .filter(|(c, _)| self.conns.get(c).is_some_and(|c| heeded(c, me_role)))
                        .collect();
                    for (c, role) in ours {
                        let msg = Msg::Adopt {
                            network,
                            term: self.me.term,
                            key,
                            role,
                            primary_name: self.name(),
                        };
                        self.send(c, &msg);
                        self.gave_key(c);
                    }
                }
            }
        }
    }

    /// An order from the primary to a computer of its network, if a session
    /// with it is up.
    fn order(&mut self, id: NodeId, msg: Msg) {
        if self.me.role != Role::Primary {
            return;
        }
        let up = self
            .peers
            .get(&id)
            .filter(|p| p.network.is_some() && p.network == self.me.network)
            .and_then(|p| p.conn)
            .filter(|c| self.conns.get(c).is_some_and(|c| heeded(c, Role::Primary)));
        if let Some(c) = up {
            self.send(c, &msg);
        }
    }

    fn sync_manual(&mut self) {
        *self.manual_addrs.lock() = self.manual.iter().filter_map(|m| m.addr).collect();
    }

    // ---- every 100 ms ----

    fn tick(&mut self, now: Instant) {
        if self.me.on {
            self.open(now);
        } else if self.net.is_some() {
            self.close_everything();
        }
        if self.identify_until.is_some_and(|t| now >= t) {
            self.identify_until = None;
        }
        self.look_at_disk(now);
        if self.net.is_none() {
            // Off: no stall is counted across it.
            self.last_pass = None;
            return;
        }
        self.say_worse_paths();
        // Keep-alives, and the silent let go.
        let ids: Vec<ConnId> = self.conns.keys().copied().collect();
        for c in ids {
            let Some(conn) = self.conns.get_mut(&c) else {
                continue;
            };
            if conn.closing || conn.session.is_closed() {
                continue;
            }
            if conn.hello.is_none() && now.saturating_duration_since(conn.opened) > HELLO_WITHIN {
                log::debug!(
                    "show network: a connection from {} said nothing in {} s: closed",
                    conn.session.peer,
                    HELLO_WITHIN.as_secs()
                );
                conn.closing = true;
                conn.session.close();
                continue;
            }
            // A primary with a passcode: one that says it is of the network
            // and hasn't proved it holds no computer's place.
            if self.me.role == Role::Primary
                && self.me.passcode.is_some()
                && !conn.trusted
                && !conn.obeying
                && conn
                    .hello
                    .as_ref()
                    .is_some_and(|h| h.network.is_some() && h.network == self.me.network)
                && now.saturating_duration_since(conn.opened) > PROVE_WITHIN
            {
                log::info!(
                    "show network: {} (at {}) says it is of this show network but hasn't \
                     proved the passcode: the connection is closed",
                    conn.hello
                        .as_ref()
                        .map_or("a computer", |h| h.name.as_str()),
                    conn.session.peer
                );
                self.refuse(c, Refusal::Passcode);
                continue;
            }
            if now.saturating_duration_since(conn.last_rx) > SILENT_FOR {
                log::info!(
                    "show network: nothing from {} for {} s: the connection is closed",
                    conn.hello
                        .as_ref()
                        .map_or("a computer", |h| h.name.as_str()),
                    SILENT_FOR.as_secs()
                );
                conn.closing = true;
                conn.session.close();
                continue;
            }
            if conn.hello.is_some() && now.saturating_duration_since(conn.last_ping) >= EVERY {
                conn.last_ping = now;
                conn.ping += 1;
                let n = conn.ping;
                self.send(c, &Msg::Ping { n });
            }
            // A computer that follows this primary reports to it.
            if let Some(conn) = self.conns.get(&c)
                && conn.obeying
                && conn
                    .last_status
                    .is_none_or(|t| now.saturating_duration_since(t) >= EVERY)
            {
                self.report(c, now);
            }
        }
        if self.me.role == Role::Primary {
            self.dial(now);
            self.keep_known();
            self.say_unreached(now);
        }
        if let Some((at, last, n)) = self.twin_self
            && now.saturating_duration_since(last) > TWIN_WINDOW
        {
            if n >= TWIN_SWITCHES as u32 {
                log::info!("show network: the other NewQ with this identity (at {at}) is gone");
            }
            self.twin_self = None;
        }
        self.keep_clock();
        // What this pass read of the primary first: a stall is judged with it.
        self.note_primary(now);
        self.mind_stall(now);
        self.failover(now);
        // Its beacon says afresh when it last heard the primary.
        self.refresh_beacon();
        // A stall is a gap between passes, not this pass's own work (the
        // disk looked at, the sessions gone through).
        if self.last_pass.is_some() {
            self.last_pass = Some(Instant::now());
        }
        // Computers of other networks, or waiting, long gone are forgotten.
        let mine = self.me.network;
        self.peers.retain(|_, p| {
            p.conn.is_some()
                || (p.network.is_some() && p.network == mine)
                || p.heard
                    .is_some_and(|t| now.saturating_duration_since(t) < FORGET_AFTER)
        });
    }

    /// Primary: connect to the computers of its network and those waiting,
    /// and to the addresses added by hand.
    fn dial(&mut self, now: Instant) {
        let mine = self.me.network;
        let mut wanted = Vec::new();
        for p in self.peers.values_mut() {
            let want = p.proto == proto::PROTOCOL
                && p.conn.is_none()
                && !p.dialling
                && now >= p.next_dial
                && (p.heard_lately(now) || p.known)
                && p.tcp_port != 0
                && (p.network == mine || (p.network.is_none() && p.on));
            if let (true, Some(ip)) = (want, p.addr) {
                p.dialling = true;
                // The address in use first, then every other one its beacons
                // came from lately, best first (a VPN or Wi-Fi address may be
                // the one that answers, or the one that doesn't).
                let mut heard: Vec<IpAddr> = p
                    .heard_from
                    .iter()
                    .filter(|(_, t)| now.saturating_duration_since(*t) < OFFLINE_AFTER)
                    .map(|(a, _)| *a)
                    .collect();
                heard = super::paths::by_rank(&heard, &self.adapters);
                heard.retain(|a| *a != ip);
                heard.insert(0, ip);
                let tries = heard
                    .into_iter()
                    .map(|a| {
                        (
                            SocketAddr::new(a, p.tcp_port),
                            Some(super::paths::way_words(a, &self.adapters)),
                        )
                    })
                    .collect();
                wanted.push((Target::Peer(p.id), tries));
            }
        }
        // Addresses added by hand that no session has reached yet.
        let reached: Vec<IpAddr> = self
            .conns
            .values()
            .filter(|c| c.hello.is_some())
            .map(|c| c.session.peer.ip())
            .collect();
        for m in &mut self.manual {
            let Some(a) = m.addr else { continue };
            if m.busy || now < m.next {
                continue;
            }
            let found = reached
                .iter()
                .any(|ip| *ip == a.ip() || (ip.is_loopback() && a.ip().is_loopback()))
                && a.port() == 0;
            if found {
                continue;
            }
            m.busy = true;
            let tries = if a.port() == 0 {
                discover::ports(self.cfg.port_base, self.cfg.port_span)
                    .map(|p| (SocketAddr::new(a.ip(), p), None))
                    .collect()
            } else {
                vec![(a, None)]
            };
            wanted.push((Target::Manual(a), tries));
        }
        for (target, addrs) in wanted {
            let tx = self.tx.clone();
            let me_port = self.net.as_ref().map(|n| n.port);
            let _ = std::thread::Builder::new()
                .name("net-dial".into())
                .spawn(move || {
                    let mut last = String::from("no address");
                    // Each named address tried, with how it failed.
                    let mut tried: Vec<String> = Vec::new();
                    for (a, way) in addrs {
                        // Not this NewQ's own listener.
                        if a.ip().is_loopback() && Some(a.port()) == me_port {
                            continue;
                        }
                        match TcpStream::connect_timeout(&a, Duration::from_secs(3)) {
                            Ok(s) => {
                                let _ = tx.send(Event::Dialled(target, Ok(s)));
                                return;
                            }
                            Err(e) => {
                                last = e.to_string();
                                if let Some(way) = way {
                                    tried.push(format!("{a} ({way}): {e}"));
                                }
                            }
                        }
                    }
                    let why = if tried.is_empty() {
                        last
                    } else {
                        tried.join("; ")
                    };
                    let _ = tx.send(Event::Dialled(target, Err(why)));
                });
        }
    }

    /// Send this computer's report on session `c`.
    fn report(&mut self, c: ConnId, now: Instant) {
        let Some(conn) = self.conns.get_mut(&c) else {
            return;
        };
        conn.last_status = Some(now);
        let local = conn.session.local.map(|a| a.ip());
        let link = local
            .filter(|ip| !ip.is_loopback())
            .and_then(discover::adapter_with)
            .map_or(Link::Unknown, |n| Link::from_adapter_name(&n));
        let path = local
            .and_then(|ip| super::paths::adapter_of(ip, &self.adapters))
            .map(|a| a.kind);
        self.link = link;
        self.own_path = path;
        let s = self.own_status();
        self.send(c, &Msg::Status(Box::new(s)));
    }

    fn own_status(&self) -> StatusReport {
        StatusReport {
            name: self.name(),
            role: self.me.role,
            version: proto::VERSION.into(),
            network: self.me.network,
            primary: self.me.primary,
            term: self.me.term,
            monitors: self.local.monitors.clone(),
            audio_devices: self.local.audio_devices.clone(),
            software_drawing: self.local.software.clone(),
            disk_free: self.disk_free,
            link: self.link,
            path: self.own_path,
            vpn_on: super::paths::vpn_on(&self.adapters),
            clock_error_ms: self.sync.clock_error_ms,
            show_version: self.sync.show_version,
            media_progress: self.media.clone(),
            clock_locked: self.sync.clock_locked,
            rtt_ms: self.sync.rtt_ms,
            show_hash: self.sync.show_hash,
            in_step: self.sync.in_step,
            standing: self.sync.standing.clone(),
            start_at_login: self.sync.start_at_login,
        }
    }

    // ---- Playing together (stage 4a) ----

    /// Send to the computers of this network that have a session up that this
    /// computer heeds (`to`: one of them): a primary's trusted computers, a
    /// follower's primary.
    fn tell(&mut self, to: Option<NodeId>, msg: &Msg, urgent: bool) {
        let mine = self.me.network;
        let role = self.me.role;
        let conns: Vec<ConnId> = self
            .peers
            .values()
            .filter(|p| to.is_none_or(|t| t == p.id))
            .filter(|p| p.network.is_some() && p.network == mine)
            .filter_map(|p| p.conn)
            .filter(|c| self.conns.get(c).is_some_and(|c| heeded(c, role)))
            .collect();
        if conns.is_empty() {
            return;
        }
        let frame = Arc::new(proto::encode(msg));
        for c in conns {
            let ok = self.conns.get(&c).is_some_and(|conn| {
                if urgent {
                    conn.session.send_urgent(frame.clone())
                } else {
                    conn.session.send_bytes(frame.clone())
                }
            });
            if !ok {
                self.drop_slow(c);
            }
        }
    }

    /// The port computer `id`'s session (up, not closing) says it listens on.
    fn pinned_port(&self, id: NodeId) -> Option<u16> {
        let c = self.conns.get(&self.peers.get(&id)?.conn?)?;
        (!c.closing)
            .then_some(())
            .and(c.hello.as_ref())
            .map(|h| h.tcp_port)
            .filter(|p| *p != 0)
    }

    /// Primary: an adoption with no session after `ADOPT_PATIENCE` is said on
    /// the computer's row (it keeps being tried), with the dial's error.
    fn say_unreached(&mut self, now: Instant) {
        for p in self.peers.values_mut() {
            let welcomed = p
                .conn
                .and_then(|c| self.conns.get(&c))
                .is_some_and(|c| c.welcomed && !c.closing);
            let overdue = p
                .adopt_asked
                .is_some_and(|t| now.saturating_duration_since(t) >= ADOPT_PATIENCE);
            if p.pending.is_empty() || welcomed || !overdue {
                continue;
            }
            if p.problem.is_some() && !p.reach_problem {
                // Its own sentence (another version, a refusal) stays.
                continue;
            }
            let at = p
                .addr
                .filter(|_| p.tcp_port != 0)
                .map(|a| SocketAddr::new(a, p.tcp_port));
            let s = unreached_sentence(
                &p.name,
                at,
                p.dial_error.as_deref(),
                p.heard_lately(now),
                &p.system,
            );
            if p.problem.as_deref() != Some(s.as_str()) {
                log::info!("show network: adding {}: {s}", p.name);
                p.problem = Some(s);
                p.reach_problem = true;
            }
        }
    }

    /// A follower keeps a shared clock with its primary over UDP (`time.rs`);
    /// anyone else keeps none. While the session with the primary holds, the
    /// clock is asked at the port its hello said it listens on (a second NewQ
    /// with the primary's identity beacons from another port and is never
    /// asked); with no session, where it was asked before; else (a primary
    /// that says no port, from an older NewQ) where its beacon was heard. A
    /// new primary starts the clock afresh; the same one found at another
    /// address keeps it. Every change of address is logged.
    fn keep_clock(&mut self) {
        let primary = self
            .me
            .primary
            .filter(|_| self.me.adopted() && self.me.role != Role::Primary);
        let session = primary.and_then(|id| {
            let p = self.peers.get(&id)?;
            let c = self.conns.get(&p.conn?)?;
            (!c.closing && c.obeying).then_some((p, c))
        });
        let said = session.and_then(|(p, c)| {
            let port = c.hello.as_ref().map(|h| h.tcp_port).filter(|p| *p != 0)?;
            Some(SocketAddr::new(
                p.addr.unwrap_or_else(|| c.session.peer.ip()),
                port,
            ))
        });
        let beacon = primary.and_then(|id| {
            let p = self.peers.get(&id)?;
            let ip = p.addr?;
            (p.tcp_port != 0).then(|| SocketAddr::new(ip, p.tcp_port))
        });
        let kept = self
            .keeper
            .as_ref()
            .filter(|(was, _)| Some(*was) == primary)
            .and_then(|(_, k)| k.target());
        let target = if session.is_some() {
            said.or(beacon)
        } else {
            kept.or(beacon)
        };
        match (primary, target) {
            (Some(id), Some(to)) => match &self.keeper {
                Some((was, k)) if *was == id => {
                    if let Some(old) = k.target()
                        && old != to
                    {
                        log::info!(
                            "show network: the shared clock is now kept with {to} (was {old}){}",
                            if said == Some(to) {
                                ", the port the primary's session says"
                            } else {
                                ", where its beacon was heard"
                            }
                        );
                        k.aim(to);
                    } else if k.target().is_none() {
                        k.aim(to);
                    }
                }
                _ => {
                    // Another primary of another network starts the clock
                    // afresh; one of the same network (a backup that took
                    // control, carrying the shared clock on) keeps it, so
                    // what plays here doesn't jump (stage 5).
                    if self.keeper.as_ref().is_some_and(|(was, _)| *was != id)
                        && self.clock_network != self.me.network
                    {
                        self.clock.reset();
                    }
                    self.clock_network = self.me.network;
                    match super::time::Keeper::start(self.clock.clone(), to) {
                        Ok(k) => {
                            log::info!("show network: keeping the shared clock with {to}");
                            self.keeper = Some((id, k));
                        }
                        Err(e) => log::warn!("show network: the clock couldn't start: {e}"),
                    }
                }
            },
            // Following, the primary not heard yet: the clock runs on as it was.
            (Some(_), None) => {}
            (None, _) => {
                if self.keeper.take().is_some() {
                    self.clock.reset();
                }
            }
        }
    }

    // ---- Take control (stage 5) ----

    /// The backup takes control (D7): the shared clock it kept as a follower
    /// carries on as the primary's, the term goes up, and every session is
    /// made again the other way round (the primary dials). The computers of
    /// the network obey it as soon as they hear it; the old primary, if it is
    /// there, steps down to be the backup when it does.
    fn take_control(&mut self, now: Instant, automatic: Option<Duration>) {
        let seen = self
            .peers
            .values()
            .filter(|p| p.network.is_some() && p.network == self.me.network)
            .map(|p| p.term)
            .max()
            .unwrap_or(0);
        let Some(next) = node::take_control(&self.me, seen) else {
            log::info!("show network: only the backup can take control");
            return;
        };
        // The time the followers have, carried on (before the keeper stops).
        let carried = self.clock.continued();
        if carried.is_none() {
            log::warn!(
                "show network: taking control without a shared clock: the other computers' \
                 pictures may jump"
            );
        }
        self.primary_clock.carry_on(carried);
        self.took_from_id = self.me.primary.filter(|p| *p != self.me.id);
        self.took_from = Some(
            self.me
                .primary
                .and_then(|p| self.peers.get(&p))
                .map(|p| p.name.clone())
                .or_else(|| self.me.primary_name.clone())
                .unwrap_or_else(|| "the primary".into()),
        );
        log::info!(
            "show network: this computer takes control (turn {}){}{}",
            next.term,
            self.me
                .primary_name
                .as_ref()
                .map(|p| format!(" from {p}"))
                .unwrap_or_default(),
            if automatic.is_some() {
                " by itself (automatic takeover)"
            } else {
                ""
            }
        );
        let took = proto::Took {
            automatic: automatic.is_some(),
            at_ms: wall_ms(),
            quiet_ms: automatic.map_or(0, |q| q.as_millis() as u64),
        };
        self.took = Some(took);
        self.stepped_down = None;
        self.primary_last = None;
        self.primary_left = None;
        let _ = self.out.send(NetEvent::TookControl {
            from: self.took_from.clone().unwrap_or_default(),
            took,
        });
        self.set_me(next);
        for c in self.conns.values_mut() {
            c.closing = true;
            c.obeying = false;
            c.session.close();
        }
        for p in self.peers.values_mut() {
            p.dialling = false;
            p.next_dial = now;
            p.backoff = Duration::from_millis(500);
            p.problem = None;
        }
        self.keep_clock();
    }

    // ---- Automatic takeover (`net::failover`) ----

    /// A follower keeps when it last heard its primary: a message on the
    /// session it obeys, or a beacon, once it has obeyed it in this run (a
    /// session closed after a silence doesn't make it forget).
    fn note_primary(&mut self, now: Instant) {
        let id = self
            .me
            .primary
            .filter(|_| self.me.adopted() && self.me.role != Role::Primary);
        let Some(id) = id else {
            self.primary_last = None;
            self.primary_left = None;
            return;
        };
        let rx = self
            .conns
            .values()
            .filter(|c| c.peer == Some(id) && c.obeying && !c.closing)
            .map(|c| c.last_rx)
            .max();
        let known = self.primary_last.filter(|(p, _)| *p == id).map(|(_, t)| t);
        if rx.is_none() && known.is_none() {
            return;
        }
        let beacon = self.peers.get(&id).and_then(|p| p.heard);
        let last = rx.max(known).max(beacon).unwrap_or(now).min(now);
        self.primary_last = Some((id, last));
        // Another primary followed now. (The one that said it was leaving
        // is back only by a new session: `hello`. Its pings and beacons
        // while its NewQ is still closing don't count.)
        if self.primary_left.is_some_and(|(p, _)| p != id) {
            self.primary_left = None;
        }
    }

    /// A backup that stalled (the hub's passes `failover::STALL_GAP` or more
    /// apart, its own work in a pass not counted): the stall is taken off the
    /// primary's silence, once until the primary is heard again
    /// (`failover::Stalls`). `primary_last`, which its beacon says, is left
    /// as it is.
    fn mind_stall(&mut self, now: Instant) {
        let watching = self.me.on && self.me.adopted() && self.me.role == Role::Backup;
        if !watching {
            self.last_pass = None;
            self.pass_heard = None;
            self.stalls = Default::default();
            self.just_stalled = false;
            return;
        }
        let gap = self
            .last_pass
            .map(|t| now.saturating_duration_since(t))
            .unwrap_or_default();
        let heard = self.primary_last.map(|(_, t)| t);
        let heard_again = heard != self.pass_heard;
        self.pass_heard = heard;
        // Made the pass's end by `tick` (its own work isn't a stall).
        self.last_pass = Some(now);
        let owed = self.stalls.owed();
        self.just_stalled = self.stalls.pass(gap, heard_again);
        if self.stalls.owed() != owed && !self.stalls.owed().is_zero() {
            log::info!(
                "show network: this computer stalled for {:.1} s: that time isn't counted as \
                 the primary's silence",
                gap.as_secs_f64()
            );
        }
    }

    /// A computer's name for the banner (`failover::Verdict::about`).
    fn name_of_peer(&self, id: Option<NodeId>) -> String {
        id.and_then(|id| self.peers.get(&id))
            .map_or_else(|| "another computer".into(), |p| p.name.clone())
    }

    /// What a backup knows for `failover::judge`.
    fn failover_facts(&self, now: Instant) -> super::failover::Facts {
        use super::failover::{Facts, Other, Says};
        let primary = self.me.primary;
        let mine = self.me.network;
        let others: Vec<Other> = self
            .peers
            .values()
            .filter(|p| {
                Some(p.id) != primary
                    && p.id != self.me.id
                    && p.network.is_some()
                    && p.network == mine
                    && matches!(p.role, Role::Display | Role::Backup | Role::Primary)
            })
            .map(|p| Other {
                id: p.id,
                backup: p.role == Role::Backup,
                heard: p.heard.map(|t| now.saturating_duration_since(t)),
                // A primary says nothing of a primary, and that is no older NewQ.
                says: match (p.role, p.primary_ms) {
                    (Role::Primary, _) => Says::Ago(Duration::MAX),
                    (_, Some(ms)) => Says::Ago(Duration::from_millis(ms)),
                    (_, None) => Says::Nothing,
                },
                primary: p.role == Role::Primary,
                term: p.term,
            })
            .collect();
        let known_unheard = self.sync.named.iter().any(|id| {
            Some(*id) != primary
                && *id != self.me.id
                && self.peers.get(id).is_none_or(|p| p.heard.is_none())
        });
        let id = primary.unwrap_or(NodeId(0));
        Facts {
            me: self.me.id,
            term: self.me.term,
            primary_quiet: self
                .primary_last
                .filter(|(p, _)| *p == id)
                .map(|(_, t)| now.saturating_duration_since(t)),
            stalled: self.stalls.owed(),
            just_stalled: self.just_stalled,
            clear_for: self.clear_since.map(|t| now.saturating_duration_since(t)),
            primary_left: self.primary_left.is_some_and(|(p, _)| p == id),
            clock_locked: self.clock.now().is_some_and(|n| n.locked),
            show_from_primary: self.sync.show_from_primary,
            others,
            known_unheard,
        }
    }

    /// A backup with automatic takeover on takes control by itself when the
    /// primary has gone silent and nothing says it is only this computer's
    /// link to it (`failover::judge`).
    fn failover(&mut self, now: Instant) {
        use super::failover::{Verdict, judge};
        if !(self.me.on && self.me.adopted() && self.me.role == Role::Backup) {
            self.verdict = None;
            self.standing = None;
            self.clear_since = None;
            return;
        }
        let facts = self.failover_facts(now);
        let verdict = judge(&self.sync.takeover, &facts);
        // Its turn among backups counts from when nothing else held it.
        if matches!(verdict, Verdict::Behind(_) | Verdict::Take) {
            self.clear_since.get_or_insert(now);
        } else {
            self.clear_since = None;
        }
        self.standing = super::failover::would_hold(&self.sync.takeover, &facts);
        let quiet = facts.primary_quiet.unwrap_or_default();
        // Said in the log when it changes (not each tick of a wait).
        let class = |v: Option<Verdict>| {
            v.map(|v| match v {
                Verdict::Behind(_) => Verdict::Behind(Duration::ZERO),
                v => v,
            })
        };
        if class(Some(verdict)) != class(self.verdict) {
            let who = self.me.primary_name.clone().unwrap_or_default();
            match verdict {
                Verdict::Take | Verdict::Heard | Verdict::Off | Verdict::NeverHeard => {}
                v => log::info!(
                    "show network: automatic takeover: {} ({:.1} s quiet)",
                    v.words(&who, &self.name_of_peer(v.about()))
                        .unwrap_or_else(|| format!("{v:?}")),
                    quiet.as_secs_f64()
                ),
            }
        }
        self.verdict = Some(verdict).filter(|v| *v != Verdict::Take);
        if verdict == Verdict::Take {
            log::warn!(
                "show network: the primary ({}) hasn't been heard for {:.1} s and no computer \
                 heard here hears it: this computer takes control by itself (automatic \
                 takeover)",
                self.me.primary_name.clone().unwrap_or_default(),
                quiet.as_secs_f64()
            );
            self.take_control(now, Some(quiet));
        }
    }

    /// Tell every computer this one has a session with that it is leaving on
    /// purpose (`Msg::Leaving`), and give it a moment to go out.
    fn say_leaving(&mut self) {
        if self.net.is_none() || !self.me.on {
            return;
        }
        let role = self.me.role;
        let mut told = Vec::new();
        for (id, c) in &self.conns {
            if heeded(c, role) && c.session.send(&Msg::Leaving) {
                told.push(*id);
            }
        }
        if told.is_empty() {
            return;
        }
        log::info!(
            "show network: told {} computer{} this one is leaving",
            told.len(),
            if told.len() == 1 { "" } else { "s" }
        );
        let began = Instant::now();
        while began.elapsed() < LEAVING_WAIT
            && told
                .iter()
                .any(|c| self.conns.get(c).is_some_and(|c| c.session.queued()))
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        // A moment for the last frame to leave the socket.
        std::thread::sleep(Duration::from_millis(50));
    }

    /// A primary starting: the computers it remembers, to be dialled at their
    /// last address before their beacons are heard (or where none is).
    fn recall_known(&mut self, now: Instant) {
        if self.me.role != Role::Primary {
            return;
        }
        let network = self.me.network;
        for k in self.me.known.clone() {
            if k.id == self.me.id {
                continue;
            }
            let p = self.peers.entry(k.id).or_insert_with(|| Peer::new(k.id));
            p.known = true;
            p.name = k.name.clone();
            p.role = k.role;
            p.network = network;
            if let Some(a) = k.socket() {
                p.addr = Some(a.ip());
                p.tcp_port = a.port();
            }
            p.next_dial = now;
        }
    }

    /// A primary keeps the computers of its network in `node.json`.
    fn keep_known(&mut self) {
        let mine = self.me.network;
        let now: Vec<node::Known> = self
            .peers
            .values()
            .filter(|p| p.network.is_some() && p.network == mine && p.id != self.me.id)
            .map(|p| node::Known {
                id: p.id,
                name: p.name.clone(),
                role: p.role,
                // The address it was reached at, when this computer dialled
                // it (a beacon can be heard on several adapters in turn).
                addr: p
                    .conn
                    .and_then(|c| self.conns.get(&c))
                    .filter(|c| c.target.is_some() && c.hello.is_some())
                    .map(|c| c.session.peer.ip())
                    .or(p.addr)
                    .map(|a| a.to_string()),
                port: p.tcp_port,
            })
            .collect();
        let next = node::remember(&self.me.known, &now);
        if next != self.me.known {
            for p in self.peers.values_mut() {
                if next.iter().any(|k| k.id == p.id) {
                    p.known = true;
                }
            }
            let mut me = self.me.clone();
            me.known = next;
            self.set_me(me);
        }
    }

    /// How long the primary `id` has been quiet, once it is `QUIET_AFTER`.
    fn quiet_for(&self, id: NodeId, now: Instant) -> Option<u64> {
        let rx = self
            .conns
            .values()
            .filter(|c| c.peer == Some(id) && c.obeying)
            .map(|c| c.last_rx)
            .max();
        let heard = self.peers.get(&id).and_then(|p| p.heard);
        let last = rx.max(heard).unwrap_or(self.started);
        let quiet = now.saturating_duration_since(last);
        (quiet >= QUIET_AFTER).then_some(quiet.as_secs())
    }

    /// A session that goes a worse way (a VPN) than the computer's best address
    /// (its LAN, heard since) is said in the log once. It is not cut: the
    /// next connection (a restart, a drop) takes the better way, and the page
    /// says so meanwhile.
    fn say_worse_paths(&mut self) {
        for p in self.peers.values_mut() {
            let (Some(c), Some(best)) = (p.conn.and_then(|c| self.conns.get(&c)), p.addr) else {
                continue;
            };
            let now_ip = c.session.peer.ip();
            let worse = super::paths::worse(now_ip, best, &self.adapters);
            if worse && !p.said_worse {
                log::warn!(
                    "show network: {} is connected through {now_ip}, though {best} is a better \
                     way (a local network rather than a VPN): it is used from its next connection",
                    p.name
                );
            }
            p.said_worse = worse;
        }
    }

    /// Free space on the log folder's disk, now and then (it can take a moment).
    fn look_at_disk(&mut self, now: Instant) {
        if self
            .disk_looked
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(15))
        {
            return;
        }
        self.disk_looked = Some(now);
        self.disk_free = free_space(&self.cfg.dir);
        self.adapters = super::paths::own_adapters();
    }

    /// A row is connected over a session heeded, or one a computer waiting
    /// to be added welcomed this primary on (it has no network to prove).
    fn shown_connected(&self, p: &Peer, c: &Conn) -> bool {
        heeded(c, self.me.role) || (!c.closing && c.welcomed && p.network.is_none())
    }

    fn view(&self) -> NetView {
        let now = Instant::now();
        let mine = self.me.network;
        let mut peers: Vec<PeerView> = self
            .peers
            .values()
            .map(|p| {
                let conn = p.conn.and_then(|c| self.conns.get(&c));
                let connected = conn.is_some_and(|c| self.shown_connected(p, c));
                PeerView {
                    id: p.id,
                    name: p.name.clone(),
                    role: p.role,
                    version: p.version.clone(),
                    compatible: p.proto == proto::PROTOCOL,
                    network: p.network,
                    ours: p.network.is_some() && p.network == mine,
                    waiting: p.network.is_none() && p.on,
                    online: conn.is_some_and(|c| !c.closing) || p.heard_lately(now),
                    connected,
                    addr: p.addr,
                    status: p.status.clone(),
                    problem: p.problem.clone(),
                    adopting: !p.pending.is_empty(),
                    twin: twin_ports(&p.beacon_ports, now).map(|(a, b)| {
                        let at = p.addr.map_or_else(String::new, |ip| format!(" at {ip}"));
                        format!(
                            "Two copies of NewQ answer as {}{at} (ports {a} and {b}): close the one left over on that computer.{}",
                            p.name,
                            match self.pinned_port(p.id) {
                                Some(port) => format!(" This computer keeps to the one on port {port}."),
                                None => String::new(),
                            }
                        )
                    }),
                }
            })
            .collect();
        peers.sort_by(|a, b| {
            (!a.ours, !a.waiting, a.name.to_lowercase(), a.id).cmp(&(
                !b.ours,
                !b.waiting,
                b.name.to_lowercase(),
                b.id,
            ))
        });
        let following = self
            .me
            .primary
            .filter(|_| self.me.adopted())
            .map(|id| Following {
                id,
                name: self
                    .peers
                    .get(&id)
                    .map(|p| p.name.clone())
                    .or_else(|| self.me.primary_name.clone())
                    .unwrap_or_else(|| "the primary".into()),
                online: self
                    .conns
                    .values()
                    .any(|c| c.obeying && !c.closing && c.peer == Some(id)),
                quiet_secs: self.quiet_for(id, now),
            });
        let quiet = following.as_ref().is_some_and(|f| f.quiet_secs.is_some());
        NetView {
            me: self.me.clone(),
            name: self.name(),
            port: self.net.as_ref().map(|n| n.port),
            problem: self.problem.clone(),
            peers,
            manual: self
                .manual
                .iter()
                .map(|m| ManualView {
                    text: m.text.clone(),
                    note: m.note.clone(),
                })
                .collect(),
            following,
            status: self.own_status(),
            identify_until: self.identify_until,
            took_control_from: self
                .took_from
                .clone()
                .filter(|_| self.me.role == Role::Primary),
            took_control_from_id: self.took_from_id.filter(|_| self.me.role == Role::Primary),
            took: self.took.filter(|_| self.me.role == Role::Primary),
            stepped_down: self
                .stepped_down
                .clone()
                .filter(|_| self.me.role != Role::Primary),
            takeover_held: {
                let name = self
                    .me
                    .primary
                    .and_then(|id| self.peers.get(&id))
                    .map(|p| p.name.clone())
                    .or_else(|| self.me.primary_name.clone())
                    .unwrap_or_else(|| "the primary".into());
                if quiet {
                    self.verdict.and_then(|v| v.words(&name, &self.name_of_peer(v.about())))
                } else {
                    self.standing
                        .and_then(|v| v.standing_words(&name, &self.name_of_peer(v.about())))
                }
            },
            adapters: self.adapters.clone(),
            twin: self
                .twin_self
                .filter(|(_, last, n)| {
                    *n >= TWIN_SWITCHES as u32
                        && now.saturating_duration_since(*last) <= TWIN_WINDOW
                })
                .map(|(at, _, _)| {
                    format!(
                        "Another copy of NewQ with this computer's identity is open (it listens at {at}). Close one of them: the other computers can't tell them apart."
                    )
                }),
            clock_with: self.keeper.as_ref().and_then(|(_, k)| k.target()),
            reached: self
                .peers
                .values()
                .filter_map(|p| {
                    let c = self.conns.get(&p.conn?)?;
                    self.shown_connected(p, c).then(|| {
                        // The session's own address (the one in use), and the
                        // port it listens on, not the far end of a socket it
                        // dialled from.
                        let said = c.hello.as_ref().map_or(0, |h| h.tcp_port);
                        let port = if said != 0 {
                            said
                        } else if c.target.is_some() || p.tcp_port == 0 {
                            c.session.peer.port()
                        } else {
                            p.tcp_port
                        };
                        (p.id, std::net::SocketAddr::new(c.session.peer.ip(), port))
                    })
                })
                .collect(),
        }
    }
}

/// Whether this computer acts on, and sends the show's traffic over, session
/// `c`, being of `role`: a follower the session it obeys (judged, and the
/// passcode proved when it holds one); a primary a session it trusts
/// (`Conn::trusted`). Nothing else: what a peer only says of itself (its id,
/// its role, a `Welcome`) never makes a session heeded.
fn heeded(c: &Conn, role: Role) -> bool {
    !c.closing && (c.obeying || (role == Role::Primary && c.trusted))
}

/// Whether a connection from `ip` is let in, beside the connections accepted
/// that haven't said hello yet (`unnamed`, each one's address): at most
/// `UNNAMED_MAX` in all, `UNNAMED_PER_ADDRESS` from one address.
fn admits(unnamed: impl Iterator<Item = IpAddr>, ip: IpAddr) -> bool {
    let (mut all, mut same) = (0, 0);
    for a in unnamed {
        all += 1;
        if a == ip {
            same += 1;
        }
    }
    all < UNNAMED_MAX && same < UNNAMED_PER_ADDRESS
}

/// Two ports one id's beacons went back and forth between, at least
/// `TWIN_SWITCHES` times, in the last `TWIN_WINDOW` (oldest first): two NewQs
/// with one identity. A NewQ started again moves its port once, which isn't.
/// Whether `ip` is one of this computer's addresses (`adapters`, loopback).
/// (Only IPv4 is beaconed: any other is taken as its own.)
fn from_here(ip: IpAddr, adapters: &[super::paths::Adapter]) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || adapters.iter().any(|a| a.ip == v4),
        IpAddr::V6(_) => true,
    }
}

fn twin_ports(ports: &VecDeque<(u16, Instant)>, now: Instant) -> Option<(u16, u16)> {
    let fresh: Vec<u16> = ports
        .iter()
        .filter(|(_, t)| now.saturating_duration_since(*t) <= TWIN_WINDOW)
        .map(|(p, _)| *p)
        .collect();
    let switches = fresh.windows(2).filter(|w| w[0] != w[1]).count();
    if switches < TWIN_SWITCHES {
        return None;
    }
    let a = *fresh.first()?;
    let b = *fresh.iter().find(|p| **p != a)?;
    Some((a.min(b), a.max(b)))
}

/// What a computer's row says when an adoption has had no session for
/// `ADOPT_PATIENCE`: where it was tried and why it failed (the dial's own
/// words). The firewall is named only as one possibility, and only for a
/// computer that says it runs Windows.
fn unreached_sentence(
    name: &str,
    at: Option<SocketAddr>,
    error: Option<&str>,
    heard: bool,
    system: &str,
) -> String {
    let place = at.map_or_else(String::new, |a| format!(" at {a}"));
    let mut s = match error {
        // The error names each address tried and its way (`dial`).
        Some(e) => format!("Can't reach {name}: tried {e}."),
        None if !heard => format!("{name} isn't heard on the network any more."),
        None => format!("{name}{place} hasn't answered yet."),
    };
    if system == "windows" {
        s.push_str(" One possibility: Windows Firewall on it is blocking NewQ (allow NewQ there; its question may be hidden behind the full-screen card).");
    }
    s
}

/// The listener's thread: accepted connections go to the hub until `stop`.
fn listen(tcp: TcpListener, stop: Arc<AtomicBool>, tx: Sender<Event>) -> std::io::Result<()> {
    tcp.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("net-listen".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match tcp.accept() {
                    Ok((s, _)) => {
                        let _ = s.set_nonblocking(false);
                        if tx.send(Event::Accepted(s)).is_err() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        })?;
    Ok(())
}

/// Bytes free on the disk that holds `dir` (the one whose mount point is the
/// longest that contains it).
fn free_space(dir: &std::path::Path) -> Option<u64> {
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter(|d| dir.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
}

#[cfg(test)]
#[path = "hub_tests.rs"]
mod tests;
