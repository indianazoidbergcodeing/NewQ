//! Computers playing one show together (`.claude/notes/network-plan.md`).
//! Computers and roles: `node` (identity and the rules), `proto` (frames and
//! messages), `session`, `discover` (the beacon) and `hub` (the thread that
//! runs them). The shared clock (`clock`, `msg`; `sim` and `trial` measure it
//! on a simulated network) and playing together (`play`, `time`) are used by
//! the app (`app/play.rs`). The media store (`store`) is run in the app by the
//! media manager (`media`).

pub mod clock;
pub mod discover;
// Automatic takeover: the show's setting and the backup's rule (R7).
pub mod failover;
pub mod hub;
// Line-up across the network: the primary's crosses on another computer's
// projector, and their lease.
pub mod lineup;
// Test Mode's generated network load (both ways, its own connections).
pub mod load;
// The network test's measurements (stage 6).
pub mod measure;
// A follower's own measurements while the primary runs a test.
pub mod measure_local;
pub mod media;
pub mod msg;
pub mod node;
// Which address reaches a computer best (a LAN before a VPN).
pub mod paths;
// The computers playing together (stage 4a): the shared clock in the app,
// commands, the heartbeat and show sync.
pub mod play;
pub mod proto;
pub mod session;
#[cfg(test)]
mod sim;
pub mod store;
pub mod time;
#[cfg(test)]
mod trial;
