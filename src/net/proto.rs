//! What computers of a show network say to each other over TCP, and the beacon
//! they announce themselves with over UDP.
//!
//! A TCP frame is a 4-byte big-endian length and that many bytes of JSON, one
//! `Msg`. A frame over `MAX_FRAME` is refused (the session is closed), as is
//! one that isn't JSON, and a first frame over `HELLO_MAX`; a body is read as
//! its bytes arrive, so a length that lies reserves nothing. `PROTOCOL` changes only when two NewQs could no longer
//! understand each other; a session's first frame is a `Hello`, read leniently
//! so that a NewQ speaking another protocol is told apart and named. Within a
//! protocol, later stages add `Msg` variants (the clock, commands, show sync,
//! media); a NewQ that doesn't know one reads it as `Msg::Unknown` and lets it
//! pass.

use super::node::{Key, NetworkId, NodeId, Refusal, Role};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The protocol this NewQ speaks.
pub const PROTOCOL: u32 = 1;

/// This NewQ's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The largest frame accepted: room for a large show (later stages send it
/// whole), not for a runaway length.
pub const MAX_FRAME: usize = 64 << 20;

/// The largest first frame (the `Hello`) accepted: a real one is a few hundred
/// bytes, a long computer name included. A session that hasn't said who it is
/// can't make this computer reserve more.
pub const HELLO_MAX: usize = 16 * 1024;

/// A frame's body is read in pieces of this size and the buffer grows only as
/// bytes arrive, so a length that lies reserves nothing up front.
const READ_PIECE: usize = 64 * 1024;

/// The first frame each side sends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub proto: u32,
    pub version: String,
    pub id: NodeId,
    pub name: String,
    pub role: Role,
    #[serde(default)]
    pub network: Option<NetworkId>,
    #[serde(default)]
    pub term: u64,
    /// What the other side's passcode proof is made over (see `Key::proof`).
    pub nonce: u64,
    /// The port this NewQ accepts sessions (and clock asks) on: a session's
    /// far end may be a port it dialled from. 0 from an older NewQ.
    /// A follower keeps its clock with this port for as long as the session
    /// holds, whatever beacons say (a second NewQ with the same identity).
    #[serde(default)]
    pub tcp_port: u16,
    /// A primary that took control (stage 5): how and when, for the old
    /// primary to say once it steps down. Unwritten otherwise; an older
    /// NewQ neither sends nor reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took: Option<Took>,
}

/// How a primary came to take control (`Hello::took`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Took {
    /// By itself (`net::failover`), not by the operator's press.
    pub automatic: bool,
    /// When, in milliseconds since 1970 (UTC): each computer says it in its
    /// own time of day.
    pub at_ms: i64,
    /// How long the primary had been silent then (automatic only).
    pub quiet_ms: u64,
}

/// What one computer tells another about itself, every second and on a change
/// (an adopted computer to its primary).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusReport {
    pub name: String,
    pub role: Role,
    pub version: String,
    pub network: Option<NetworkId>,
    pub primary: Option<NodeId>,
    pub term: u64,
    /// Its monitors, in the system's order (the index a display keeps).
    pub monitors: Vec<MonitorReport>,
    /// Its audio output devices, named as its audio settings list them.
    pub audio_devices: Vec<String>,
    /// Its windows are drawn in software: it lost its graphics card (or has
    /// none NewQ can use) and its pictures are very slow. A NewQ before 0.24.4
    /// neither sends nor reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub software_drawing: Option<crate::adapters::SoftwareDrawing>,
    /// Bytes free on the disk its log folder is on.
    pub disk_free: Option<u64>,
    pub link: Link,
    // ---- Which way (`net::paths`) ----
    /// The kind of adapter its connection to the primary goes over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<crate::net::paths::AdapterKind>,
    /// A VPN or tunnel is up on that computer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vpn_on: bool,
    // ----
    /// Filled by later stages: the shared clock's error, the show version it
    /// has.
    pub clock_error_ms: Option<f64>,
    pub show_version: Option<u64>,
    // ---- Playing together (stage 4a, `net::play`) ----
    /// Its shared clock is locked to the primary's.
    pub clock_locked: bool,
    /// The longest recent round trip to the primary (ms), for the lead.
    pub rtt_ms: Option<f64>,
    /// The hash of the show it has (`play::show_hash`).
    pub show_hash: Option<u64>,
    /// What it plays agreed with the primary at its last heartbeat.
    pub in_step: bool,
    /// Where it stands, in a few words ("waiting for the clock").
    pub standing: Option<String>,
    /// NewQ starts when this computer does.
    pub start_at_login: bool,
    /// Its media: progress by bytes, what is missing, its versions setting
    /// (`net::media`). None from the primary itself and from a NewQ alone.
    pub media_progress: Option<Box<crate::net::media::MediaReport>>,
}

/// A monitor as a computer reports it: what a display of the show keeps to
/// find it again (as `show::MonitorKey` has it), and its size.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorReport {
    /// Its make and model, else the name the system gives it.
    pub identity: String,
    /// The name the system gives it.
    pub raw: String,
    pub hardware: Option<String>,
    pub size: (u32, u32),
    pub refresh_hz: Option<f32>,
    /// How fast NewQ's window on it is drawing, in whole frames a second,
    /// while it draws continuously (None: no window there, or nothing moving).
    /// A NewQ before 0.24.2 neither sends nor reads it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drawing_fps: Option<f32>,
    /// Of that window's last frames, how many in a thousand were late (took
    /// clearly longer than a refresh).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late_permille: Option<u32>,
    /// Windows drives it through its basic display driver (no graphics
    /// driver for its card): its pictures are very slow. Left out when not;
    /// a NewQ before 0.24.5 neither sends nor reads it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub basic_driver: bool,
}

impl MonitorReport {
    /// Its window draws at under half the rate its display refreshes at (60
    /// at most is asked): a picture that stutters ("a slide show").
    pub fn drawing_slowly(&self) -> bool {
        self.drawing_fps
            .is_some_and(|f| f < slow_below(self.refresh_hz))
    }
    pub fn key(&self) -> crate::show::MonitorKey {
        crate::show::MonitorKey {
            identity: self.identity.clone(),
            raw: self.raw.clone(),
            hardware: self.hardware.clone(),
        }
    }
}

/// A window drawing at fewer frames a second than this, on a display that
/// refreshes at `refresh_hz`, stutters visibly: half the refresh (at most 60
/// is asked of a window, so 30 at most).
pub fn slow_below(refresh_hz: Option<f32>) -> f32 {
    refresh_hz
        .filter(|r| r.is_finite() && *r >= 20.0)
        .unwrap_or(60.0)
        .min(60.0)
        * 0.5
}

/// How a computer reaches the network, where that can be told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Link {
    Wired,
    WiFi,
    /// (Also a kind of link a later NewQ names that this one doesn't know.)
    #[default]
    #[serde(other)]
    Unknown,
}

impl Link {
    pub fn label(self) -> &'static str {
        match self {
            Link::Wired => "Wired",
            Link::WiFi => "Wi-Fi",
            Link::Unknown => "",
        }
    }

    /// A guess from the adapter's name ("Wi-Fi", "wlan0", "Ethernet",
    /// "enp3s0"); unknown when the name doesn't say (a Mac's "en0").
    pub fn from_adapter_name(name: &str) -> Link {
        let n = name.to_ascii_lowercase();
        if n.contains("wi-fi")
            || n.contains("wifi")
            || n.contains("wlan")
            || n.contains("wireless")
            || n.starts_with("wl")
            || n.contains("802.11")
        {
            Link::WiFi
        } else if n.contains("ethernet")
            || n.starts_with("eth")
            || n.starts_with("enp")
            || n.starts_with("eno")
            || n.starts_with("ens")
            || n.starts_with("enx")
            || n.contains("thunderbolt")
        {
            Link::Wired
        } else {
            Link::Unknown
        }
    }
}

/// An image sequence in a `Msg::MediaOrder`: its frames go where `paths`
/// has its first (`at`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrderedSequence {
    pub at: u32,
    /// The pattern, as the show names it.
    pub file: String,
    pub start: u32,
    pub count: u32,
}

/// Everything sent over a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    Hello(Hello),
    /// The sender's passcode proof over the other's nonce (None: it has no key).
    Prove {
        #[serde(default)]
        mac: Option<String>,
    },
    /// The sender takes orders from the other (a primary) or is open to being
    /// adopted by it.
    Welcome,
    /// The sender won't go on; the session closes.
    Refused {
        why: Refusal,
        text: String,
    },
    /// Primary to a computer: join this network (again, to change the passcode).
    Adopt {
        network: NetworkId,
        term: u64,
        #[serde(default)]
        key: Option<Key>,
        role: Role,
        primary_name: String,
    },
    /// Primary to a computer: leave the network, back to waiting.
    Release,
    SetRole {
        role: Role,
    },
    Rename {
        name: String,
    },
    /// Show the computer's name big on it for a few seconds.
    Identify {
        seconds: f32,
    },
    Status(Box<StatusReport>),
    Ping {
        n: u64,
    },
    Pong {
        n: u64,
    },
    // ---- Playing together (stage 4a, `net::play`) ----
    /// Primary to its computers: do this at a shared time.
    Play(Box<super::play::Timed>),
    /// A computer to its primary: that command arrived.
    PlayAck {
        epoch: u64,
        seq: u64,
    },
    /// Primary to its computers: what it plays (the heartbeat).
    PlayState(Box<super::play::PlayState>),
    /// Primary to its computers: values set from outside (OSC, MIDI faders)
    /// between heartbeats. An older NewQ reads it as `Unknown`.
    PlayOutside(Box<super::play::OutsideBeat>),
    /// Primary to its computers: the override controls' masters, the moment
    /// they change. An older NewQ reads it as `Unknown`.
    PlayMasters(Box<super::play::MastersBeat>),
    /// Primary to its computers: a piece of the show.
    ShowPart(Box<super::play::ShowPart>),
    /// Primary to a computer: start NewQ again (a role change that needs it).
    Restart,
    /// Primary to a computer: start at login, or not.
    StartAtLogin {
        on: bool,
    },
    // ---- end of playing together ----
    // ---- The media manager (`net::media`) ----
    /// Primary to a computer: its media is served on this port (at the
    /// primary's address); `sources` are other computers ("address:port")
    /// that have every used file, to fetch from as well.
    MediaServer {
        port: u16,
        #[serde(default)]
        sources: Vec<String>,
    },
    /// Primary to a computer: the show's files, nearest the playheads first.
    /// An image sequence is its first frame in `paths`, and in `sequences`
    /// its pattern and frames, which the computer puts in its place (an
    /// older NewQ reads `paths` alone and fetches the other frames after the
    /// files named: it still gets them all).
    MediaOrder {
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sequences: Vec<OrderedSequence>,
    },
    /// Primary to a computer: how it keeps versions (kept on that computer).
    MediaPolicy {
        keep: usize,
        #[serde(default)]
        replace_all: bool,
        #[serde(default)]
        replace_over: Option<u64>,
    },
    /// Primary to a computer: check every file of its store again.
    MediaVerify,
    // ---- end of the media manager's ----
    // ---- The network test (stage 6, `net::measure`, `testmode::network`) ----
    /// Primary and computers: the network test's begin and end, and what each
    /// computer measured. An older NewQ reads it as `Unknown`.
    NetTest(Box<super::measure::NetTest>),
    // ---- end of the network test's ----
    /// Line-up across the network (`net::lineup`, mapping plan 4.4): the
    /// primary's crosses for a projector another computer drives, and that
    /// computer's `Seen`. An older NewQ reads it as `Unknown`.
    LineUp(Box<super::lineup::LineUpMsg>),
    /// The sender is leaving on purpose (its NewQ quits, or it is switched
    /// out of the show network): a backup doesn't take control by itself
    /// for this silence (`net::failover`). An older NewQ reads it as
    /// `Unknown`.
    Leaving,
    /// A message a later NewQ of the same protocol sent, unknown here.
    #[serde(other)]
    Unknown,
}

/// Why a frame couldn't be read.
#[derive(Debug, PartialEq)]
pub enum FrameError {
    /// The connection ended or failed.
    Closed(String),
    /// A length over `MAX_FRAME`.
    TooBig(usize),
    /// Not a message.
    Garbage(String),
    /// A first frame from a NewQ of another protocol: its name and version.
    Mismatch {
        name: String,
        version: String,
        proto: u32,
    },
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::Closed(e) => write!(f, "the connection ended ({e})"),
            FrameError::TooBig(n) => write!(f, "a message of {n} bytes, over the limit"),
            FrameError::Garbage(e) => write!(f, "a message that couldn't be read ({e})"),
            FrameError::Mismatch { name, version, .. } => {
                f.write_str(&mismatch_sentence(name, version, VERSION))
            }
        }
    }
}

/// The frame for `msg`.
pub fn encode(msg: &Msg) -> Vec<u8> {
    let body = serde_json::to_vec(msg).unwrap_or_default();
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

#[cfg(test)]
pub fn write_frame(w: &mut impl std::io::Write, msg: &Msg) -> std::io::Result<()> {
    w.write_all(&encode(msg))?;
    w.flush()
}

/// The next frame's bytes (blocking), of any length up to `MAX_FRAME`.
#[cfg(test)]
pub fn read_frame(r: &mut impl Read) -> Result<Vec<u8>, FrameError> {
    read_frame_up_to(r, MAX_FRAME)
}

/// The next frame's bytes (blocking), refused when it says it is longer than
/// `limit`. The body is read as it comes (`read_body`): a length that lies
/// costs only the bytes really sent.
pub fn read_frame_up_to(r: &mut impl Read, limit: usize) -> Result<Vec<u8>, FrameError> {
    let mut head = [0u8; 4];
    r.read_exact(&mut head)
        .map_err(|e| FrameError::Closed(e.to_string()))?;
    let n = u32::from_be_bytes(head) as usize;
    if n > limit.min(MAX_FRAME) {
        return Err(FrameError::TooBig(n));
    }
    let mut body = Vec::new();
    read_body(r, n, &mut body).map_err(|e| FrameError::Closed(e.to_string()))?;
    Ok(body)
}

/// Read exactly `n` bytes onto `body`, a piece at a time: it grows with what
/// arrives, never by `n` before the bytes are there.
fn read_body(r: &mut impl Read, n: usize, body: &mut Vec<u8>) -> std::io::Result<()> {
    let mut piece = vec![0u8; READ_PIECE.min(n)];
    while body.len() < n {
        let want = (n - body.len()).min(piece.len());
        let got = match r.read(&mut piece[..want]) {
            Ok(g) => g,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if got == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        body.extend_from_slice(&piece[..got]);
    }
    Ok(())
}

pub fn decode(body: &[u8]) -> Result<Msg, FrameError> {
    serde_json::from_slice(body).map_err(|e| FrameError::Garbage(e.to_string()))
}

/// A session's first frame: a `Hello` of this protocol, or what a NewQ of
/// another protocol is called and which version it is.
pub fn decode_hello(body: &[u8]) -> Result<Hello, FrameError> {
    let v: serde_json::Value =
        serde_json::from_slice(body).map_err(|e| FrameError::Garbage(e.to_string()))?;
    let field = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let proto = v.get("proto").and_then(|p| p.as_u64()).unwrap_or(0) as u32;
    if field("t") != "hello" {
        return Err(FrameError::Garbage(
            "the first message wasn't a hello".into(),
        ));
    }
    if proto != PROTOCOL {
        return Err(FrameError::Mismatch {
            name: field("name"),
            version: field("version"),
            proto,
        });
    }
    match serde_json::from_value(v) {
        Ok(Msg::Hello(h)) => Ok(h),
        Ok(_) => Err(FrameError::Garbage("not a hello".into())),
        Err(e) => Err(FrameError::Garbage(e.to_string())),
    }
}

/// "Booth-PC runs NewQ 0.24, this is 0.23: update one of them." Versions are
/// shortened to their first two numbers unless that makes them the same.
pub fn mismatch_sentence(their_name: &str, theirs: &str, ours: &str) -> String {
    let short = |v: &str| v.split('.').take(2).collect::<Vec<_>>().join(".");
    let (a, b) = if short(theirs) == short(ours) {
        (theirs.to_string(), ours.to_string())
    } else {
        (short(theirs), short(ours))
    };
    let name = if their_name.trim().is_empty() {
        "The other computer"
    } else {
        their_name
    };
    let theirs = if a.is_empty() {
        "an older NewQ".into()
    } else {
        format!("NewQ {a}")
    };
    format!("{name} runs {theirs}, this is {b}: update one of them.")
}

/// What a computer announces each second (D3).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Beacon {
    pub proto: u32,
    pub version: String,
    pub id: NodeId,
    pub name: String,
    pub role: Role,
    pub network: Option<NetworkId>,
    /// The port its sessions are accepted on.
    pub tcp_port: u16,
    pub show_version: Option<u64>,
    pub term: u64,
    /// Switched on and open to being adopted or run.
    pub on: bool,
    /// Its operating system (`std::env::consts::OS`; empty from an older
    /// NewQ), for what the page says when it can't be reached.
    pub system: String,
    /// A computer that follows a primary: how long ago it last heard it, in
    /// milliseconds (since it started, when it hasn't). A backup reads it
    /// before it takes control by itself (`net::failover`). Unwritten
    /// otherwise; None from an older NewQ.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_ms: Option<u64>,
}

/// What starts every beacon datagram.
const MAGIC: &[u8] = b"NEWQ-NET1";

/// The largest beacon read.
pub const MAX_BEACON: usize = 4096;

pub fn encode_beacon(b: &Beacon) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend(serde_json::to_vec(b).unwrap_or_default());
    out
}

/// A beacon, or None for anything else that arrived on the port. A beacon of
/// another protocol still reads (its name and version are what the page says).
pub fn decode_beacon(data: &[u8]) -> Option<Beacon> {
    let body = data.strip_prefix(MAGIC)?;
    let b: Beacon = serde_json::from_slice(body).ok()?;
    (b.id != NodeId(0)).then_some(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello() -> Hello {
        Hello {
            proto: PROTOCOL,
            version: VERSION.into(),
            id: NodeId(5),
            name: "Booth".into(),
            role: Role::Primary,
            network: Some(NetworkId(9)),
            term: 2,
            nonce: 77,
            tcp_port: 47821,
            took: None,
        }
    }

    #[test]
    fn frames_go_and_come_back() {
        let msgs = vec![
            Msg::Hello(hello()),
            Msg::Prove {
                mac: Some("ab".into()),
            },
            Msg::Prove { mac: None },
            Msg::Welcome,
            Msg::Refused {
                why: Refusal::OldTerm { seen: 3 },
                text: "no".into(),
            },
            Msg::Adopt {
                network: NetworkId(9),
                term: 1,
                key: Some(Key::from_passcode("p")),
                role: Role::Display,
                primary_name: "Booth".into(),
            },
            Msg::Release,
            Msg::SetRole { role: Role::Backup },
            Msg::Rename {
                name: "Left".into(),
            },
            Msg::Identify { seconds: 5.0 },
            Msg::Status(Box::new(StatusReport {
                name: "Left".into(),
                monitors: vec![MonitorReport {
                    identity: "DELL".into(),
                    raw: "DP-1".into(),
                    hardware: Some("DEL:1".into()),
                    size: (1920, 1080),
                    refresh_hz: Some(60.0),
                    ..Default::default()
                }],
                audio_devices: vec!["Speakers".into()],
                disk_free: Some(5),
                link: Link::Wired,
                ..Default::default()
            })),
            Msg::Ping { n: 1 },
            Msg::Pong { n: 1 },
        ];
        let mut wire = Vec::new();
        for m in &msgs {
            write_frame(&mut wire, m).unwrap();
        }
        let mut r = &wire[..];
        assert_eq!(decode_hello(&read_frame(&mut r).unwrap()).unwrap(), hello());
        for m in &msgs[1..] {
            assert_eq!(&decode(&read_frame(&mut r).unwrap()).unwrap(), m);
        }
        assert!(matches!(read_frame(&mut r), Err(FrameError::Closed(_))));
    }

    #[test]
    fn an_oversized_length_or_garbage_is_refused() {
        let mut wire = ((MAX_FRAME + 1) as u32).to_be_bytes().to_vec();
        wire.extend([0u8; 16]);
        assert_eq!(
            read_frame(&mut &wire[..]),
            Err(FrameError::TooBig(MAX_FRAME + 1))
        );
        assert!(matches!(decode(b"\x00\xffzz"), Err(FrameError::Garbage(_))));
        assert!(matches!(decode(b"{\"x\":1}"), Err(FrameError::Garbage(_))));
        assert!(matches!(decode_hello(b"nope"), Err(FrameError::Garbage(_))));
        assert!(matches!(
            decode_hello(&serde_json::to_vec(&Msg::Welcome).unwrap()),
            Err(FrameError::Garbage(_))
        ));
        // A first frame over the hello's limit is refused before its body is read.
        let big = encode(&Msg::Hello(Hello {
            name: "x".repeat(HELLO_MAX),
            ..hello()
        }));
        assert_eq!(
            read_frame_up_to(&mut &big[..], HELLO_MAX),
            Err(FrameError::TooBig(big.len() - 4))
        );
        assert!(read_frame_up_to(&mut &encode(&Msg::Hello(hello()))[..], HELLO_MAX).is_ok());
        // A frame cut short is the connection ending.
        let mut cut = encode(&Msg::Welcome);
        cut.truncate(cut.len() - 2);
        assert!(matches!(
            read_frame(&mut &cut[..]),
            Err(FrameError::Closed(_))
        ));
    }

    /// A length that lies (60 MB said, a few bytes sent) reserves no more than
    /// what came: the buffer grows only as bytes arrive.
    #[test]
    fn a_lying_length_reserves_only_what_arrives() {
        let mut wire = ((60usize << 20) as u32).to_be_bytes().to_vec();
        wire.extend([b'{'; 10]);
        assert!(matches!(
            read_frame(&mut &wire[..]),
            Err(FrameError::Closed(_))
        ));
        let mut body = Vec::new();
        assert!(read_body(&mut &[1u8; 10][..], 60 << 20, &mut body).is_err());
        assert_eq!(body.len(), 10);
        assert!(body.capacity() <= READ_PIECE, "{}", body.capacity());
        // And a real frame larger than a piece comes whole.
        let data = vec![7u8; 3 * READ_PIECE + 5];
        let mut body = Vec::new();
        read_body(&mut &data[..], data.len(), &mut body).unwrap();
        assert_eq!(body, data);
    }

    /// The hello this NewQ sends is far under `HELLO_MAX`, a long name too.
    #[test]
    fn a_real_hello_fits_the_first_frames_limit() {
        let long = encode(&Msg::Hello(Hello {
            name: "A rather long computer name for the booth".repeat(8),
            version: "10.20.30-beta.4".into(),
            network: Some(NetworkId(u64::MAX)),
            term: u64::MAX,
            nonce: u64::MAX,
            ..hello()
        }));
        assert!(long.len() < HELLO_MAX / 8, "{}", long.len());
        // With a takeover's note too.
        let took = encode(&Msg::Hello(Hello {
            took: Some(Took {
                automatic: true,
                at_ms: i64::MAX,
                quiet_ms: u64::MAX,
            }),
            ..hello()
        }));
        assert!(took.len() < HELLO_MAX / 8, "{}", took.len());
    }

    /// What automatic takeover adds (`Msg::Leaving`, `Hello::took`,
    /// `Beacon::primary_ms`) is read leniently both ways and unwritten unset.
    #[test]
    fn what_automatic_takeover_adds_is_lenient_and_unwritten_unset() {
        let json = serde_json::to_string(&Msg::Hello(hello())).unwrap();
        assert!(!json.contains("took"), "{json}");
        // A beacon without it (as an older NewQ's) reads with None.
        let b = encode_beacon(&Beacon {
            id: NodeId(5),
            ..Beacon::default()
        });
        assert!(!String::from_utf8_lossy(&b).contains("primary_ms"));
        assert_eq!(decode_beacon(&b).unwrap().primary_ms, None);
        let b = encode_beacon(&Beacon {
            id: NodeId(5),
            primary_ms: Some(1500),
            ..Beacon::default()
        });
        assert_eq!(decode_beacon(&b).unwrap().primary_ms, Some(1500));
        let leaving = serde_json::to_string(&Msg::Leaving).unwrap();
        assert_eq!(decode(leaving.as_bytes()).unwrap(), Msg::Leaving);
        // A later Took's unknown fields are passed by.
        let t: Took = serde_json::from_str(r#"{"automatic":true,"why":"quorum"}"#).unwrap();
        assert!(t.automatic);
    }

    /// Values a later NewQ may add inside a known message (a kind of network
    /// path, of refusal, of timeline, of pause freeze, a control action) read
    /// as this NewQ's catch-all, never as a frame that can't be read (which
    /// closes the session).
    #[test]
    fn a_later_kind_inside_a_known_message_is_let_pass() {
        use crate::net::paths::AdapterKind;
        use crate::net::play::{Command, Timed};
        use crate::show::{ControlAction, CueId};
        use crate::timeline::{PauseFreeze, TimelineKey};
        let later = |msg: &Msg, from: &str, to: &str| {
            let json = serde_json::to_string(msg).unwrap();
            assert!(json.contains(from), "{json}");
            decode(json.replace(from, to).as_bytes()).expect(to)
        };
        let status = Msg::Status(Box::new(StatusReport {
            path: Some(AdapterKind::Vpn),
            ..StatusReport::default()
        }));
        let Msg::Status(r) = later(&status, r#""path":"Vpn""#, r#""path":"Satellite""#) else {
            panic!("a status");
        };
        assert_eq!(r.path, Some(AdapterKind::Other));
        let refused = Msg::Refused {
            why: Refusal::Passcode,
            text: "No".into(),
        };
        assert_eq!(
            later(&refused, r#""why":"Passcode""#, r#""why":"Busy""#),
            Msg::Refused {
                why: Refusal::Unknown,
                text: "No".into()
            }
        );
        let timed = |cmd| {
            Msg::Play(Box::new(Timed {
                epoch: 1,
                seq: 2,
                at: 3.0,
                cmd,
            }))
        };
        let pause = timed(Command::TimelinePause {
            key: TimelineKey::List(2),
            freeze: PauseFreeze::Clips,
            clips: vec![],
            live: false,
            waits_for_go: false,
        });
        let json = serde_json::to_string(&pause)
            .unwrap()
            .replace(r#"{"List":2}"#, r#"{"Reel":[2,"A"]}"#)
            .replace(r#""Clips""#, r#""Melt""#);
        let Msg::Play(t) = decode(json.as_bytes()).expect(&json) else {
            panic!("a command");
        };
        assert_eq!(
            t.cmd,
            Command::TimelinePause {
                key: TimelineKey::UNKNOWN,
                freeze: PauseFreeze::Nothing,
                clips: vec![],
                live: false,
                waits_for_go: false,
            }
        );
        let control = timed(Command::Control {
            action: ControlAction::Devamp,
            target: CueId(4),
            from: "OSC".into(),
        });
        let Msg::Play(t) = later(&control, r#""Devamp""#, r#""Rewind""#) else {
            panic!("a command");
        };
        assert_eq!(
            t.cmd,
            Command::Control {
                action: ControlAction::Memo,
                target: CueId(4),
                from: "OSC".into(),
            }
        );
        // The known ones are still themselves.
        let Msg::Play(t) = decode(&serde_json::to_vec(&control).unwrap()).unwrap() else {
            panic!("a command");
        };
        assert!(matches!(
            t.cmd,
            Command::Control {
                action: ControlAction::Devamp,
                ..
            }
        ));
    }

    #[test]
    fn a_message_a_later_newq_adds_is_let_pass() {
        assert_eq!(
            decode(br#"{"t":"clock_sync","at":5}"#).unwrap(),
            Msg::Unknown
        );
        // And fields it adds to a known one are ignored.
        assert_eq!(
            decode(br#"{"t":"ping","n":3,"extra":true}"#).unwrap(),
            Msg::Ping { n: 3 }
        );
    }

    #[test]
    fn another_protocol_is_named_with_its_version() {
        let mut v = serde_json::to_value(Msg::Hello(hello())).unwrap();
        v["proto"] = 2.into();
        v["version"] = "0.24.0".into();
        v["name"] = "Booth-PC".into();
        v["nonce"] = "something else entirely".into();
        let e = decode_hello(&serde_json::to_vec(&v).unwrap()).unwrap_err();
        assert_eq!(
            e,
            FrameError::Mismatch {
                name: "Booth-PC".into(),
                version: "0.24.0".into(),
                proto: 2
            }
        );
        assert_eq!(
            mismatch_sentence("Booth-PC", "0.24.0", "0.23.1"),
            "Booth-PC runs NewQ 0.24, this is 0.23: update one of them."
        );
        assert_eq!(
            mismatch_sentence("A", "0.23.2", "0.23.1"),
            "A runs NewQ 0.23.2, this is 0.23.1: update one of them."
        );
    }

    #[test]
    fn an_older_newqs_hello_and_beacon_still_read_with_no_port_or_system() {
        let mut v = serde_json::to_value(Msg::Hello(hello())).unwrap();
        assert!(v.as_object_mut().unwrap().remove("tcp_port").is_some());
        match serde_json::from_value::<Msg>(v).unwrap() {
            Msg::Hello(h) => assert_eq!(h.tcp_port, 0),
            m => panic!("{m:?}"),
        }
        let mut b = serde_json::to_value(Beacon {
            id: NodeId(3),
            system: "macos".into(),
            ..Default::default()
        })
        .unwrap();
        b.as_object_mut().unwrap().remove("system");
        let mut data = MAGIC.to_vec();
        data.extend(serde_json::to_vec(&b).unwrap());
        assert_eq!(decode_beacon(&data).unwrap().system, "");
    }

    /// A screen on Windows' basic display driver is told only when it is, and
    /// a status from a NewQ that doesn't know of it reads.
    #[test]
    fn a_screen_on_the_basic_display_driver_is_in_the_status_only_when_so() {
        let plain = MonitorReport {
            identity: "B173HAN04.9".into(),
            ..Default::default()
        };
        let v = serde_json::to_value(&plain).unwrap();
        assert!(v.get("basic_driver").is_none());
        let back: MonitorReport = serde_json::from_value(v).unwrap();
        assert!(!back.basic_driver);
        let basic = MonitorReport {
            basic_driver: true,
            ..plain
        };
        let v = serde_json::to_value(&basic).unwrap();
        assert_eq!(v["basic_driver"], true);
        assert_eq!(serde_json::from_value::<MonitorReport>(v).unwrap(), basic);
        // The network test's rates the same way.
        let r = crate::net::measure::MonitorRate::default();
        let v = serde_json::to_value(&r).unwrap();
        assert!(v.get("basic_driver").is_none());
        let back: crate::net::measure::MonitorRate = serde_json::from_value(v).unwrap();
        assert!(!back.basic_driver);
    }

    /// Drawing in software is told only when it happens, and a status from a
    /// NewQ that doesn't know of it (or an older one reading a newer) reads.
    #[test]
    fn drawing_in_software_is_in_the_status_only_when_so() {
        let plain = serde_json::to_value(StatusReport::default()).unwrap();
        assert!(plain.get("software_drawing").is_none());
        let back: StatusReport = serde_json::from_value(plain).unwrap();
        assert_eq!(back.software_drawing, None);
        let soft = StatusReport {
            software_drawing: Some(crate::adapters::SoftwareDrawing {
                adapter: "Microsoft Basic Render Driver".into(),
                lost: true,
            }),
            ..Default::default()
        };
        let v = serde_json::to_value(Msg::Status(Box::new(soft.clone()))).unwrap();
        assert_eq!(v["software_drawing"]["lost"], true);
        match serde_json::from_value::<Msg>(v.clone()).unwrap() {
            Msg::Status(s) => assert_eq!(*s, soft),
            m => panic!("{m:?}"),
        }
        // An older NewQ's own struct, without the field, still reads it.
        #[derive(serde::Deserialize)]
        struct Older {
            #[allow(dead_code)]
            name: String,
        }
        let _: Older = serde_json::from_value(v).unwrap();
    }

    #[test]
    fn beacons_go_and_come_back_and_strangers_are_ignored() {
        let b = Beacon {
            proto: PROTOCOL,
            version: VERSION.into(),
            id: NodeId(3),
            name: "Left".into(),
            role: Role::Display,
            network: Some(NetworkId(4)),
            tcp_port: 47820,
            show_version: None,
            term: 1,
            on: true,
            system: "windows".into(),
            // The largest it says (a follower long without its primary).
            primary_ms: Some(u64::MAX),
        };
        let data = encode_beacon(&b);
        assert!(data.len() < MAX_BEACON);
        assert_eq!(decode_beacon(&data), Some(b));
        assert_eq!(decode_beacon(b"hello"), None);
        assert_eq!(decode_beacon(b"NEWQ-NET1{oops"), None);
        assert_eq!(decode_beacon(b"NEWQ-NET1{}"), None, "no id");
    }

    #[test]
    fn the_link_is_guessed_from_the_adapter_name() {
        assert_eq!(Link::from_adapter_name("Wi-Fi"), Link::WiFi);
        assert_eq!(Link::from_adapter_name("wlp2s0"), Link::WiFi);
        assert_eq!(Link::from_adapter_name("Ethernet 2"), Link::Wired);
        assert_eq!(Link::from_adapter_name("enp3s0"), Link::Wired);
        assert_eq!(Link::from_adapter_name("en0"), Link::Unknown);
    }

    #[test]
    fn a_link_a_later_newq_names_reads_as_unknown_and_the_status_still_reads() {
        assert_eq!(
            serde_json::from_str::<Link>(r#""Wired""#).unwrap(),
            Link::Wired
        );
        assert_eq!(
            serde_json::from_str::<Link>(r#""Fibre""#).unwrap(),
            Link::Unknown
        );
        let s = StatusReport {
            name: "Left".into(),
            link: Link::WiFi,
            ..StatusReport::default()
        };
        let json = encode(&Msg::Status(Box::new(s))).split_off(4);
        let later = String::from_utf8(json)
            .unwrap()
            .replace(r#""WiFi""#, r#""Fibre""#);
        assert!(later.contains("Fibre"), "{later}");
        let Ok(Msg::Status(r)) = decode(later.as_bytes()) else {
            panic!("unread: {later}");
        };
        assert_eq!((r.name.as_str(), r.link), ("Left", Link::Unknown));
    }
}
