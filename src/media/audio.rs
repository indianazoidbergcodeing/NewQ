//! Audio output: one cpal stream per audio device in use, each mixing
//! "voices" fed by ffmpeg subprocesses that decode to interleaved stereo f32
//! at that device's sample rate. A voice's stereo pair is routed to any
//! channels of its device.

use super::ffmpeg::Ffmpeg;
use super::playback::{Children, PassFeed, Playback};
use super::slices::CourseFeed;
use crate::fx::{AudioChain, FxShared};
#[cfg(test)]
use crate::show::AudioOutputConfig;
use crate::show::{AudioOutputId, BusId, Effect, EffectKind, Show};
use crate::speed::{SpeedPlan, Stretcher};
use anyhow::{Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use crossbeam_channel::{Sender, unbounded};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

#[cfg(test)]
mod bus_tests;
mod dsp;
mod mixer;
pub mod pan;
#[cfg(test)]
mod room_tests;
#[cfg(test)]
mod slices_tests;
use mixer::{Dest, Garbage, Mixer, Strip, StripKey};
pub use mixer::{FOLD_WIDTH, Fold, StripShared};

/// Seconds of decoded audio buffered ahead of playback.
const BUFFER_SECONDS: usize = 2;

/// Frames of a voice's queue: `BUFFER_SECONDS` of a file of up to eight
/// channels; a wider one holds as much sound in all as eight channels do
/// (16 channels a second, 64 a quarter of one), but never under half a
/// second, so a 64-channel file at 192 kHz doesn't take a hundred megabytes
/// a cue.
fn queue_frames(rate: u32, channels: usize) -> usize {
    let rate = rate as usize;
    let full = rate * BUFFER_SECONDS;
    if channels <= 8 {
        full
    } else {
        (full * 8 / channels).max(rate / 2)
    }
}

/// How many crosspoints of a voice's matrix can be faded while it plays
/// (a fade cue that names one past these says so: `Engine`'s fade cue).
pub const MAX_FADEABLE: usize = 256;

/// Per-crosspoint numbers shared between the engine and the mixer (an `f32`'s bits each).
struct Crosspoints([AtomicU32; MAX_FADEABLE]);

impl Default for Crosspoints {
    fn default() -> Crosspoints {
        Crosspoints(std::array::from_fn(|_| AtomicU32::new(0)))
    }
}

/// The most device channels a voice placed in the room is panned over.
pub const PAN_CHANNELS: usize = 64;

/// Gains a placed voice is heading for, by device channel (an `f32`'s bits each).
struct Pans([AtomicU32; PAN_CHANNELS]);

impl Default for Pans {
    fn default() -> Pans {
        Pans(std::array::from_fn(|_| AtomicU32::new(0)))
    }
}

/// How long a placed voice's gains take to glide to new ones (seconds),
/// whatever the card's buffer: a jump never clicks, even at 64 frames.
pub const PAN_GLIDE: f32 = 0.015;

/// A placed voice's gains as the audio thread has them: they go, sample by
/// sample, from where they were to the targets the engine set
/// (`Voice::set_pan`) over `PAN_GLIDE`, across as many buffers as that takes.
#[derive(Clone, Copy)]
struct PanNow {
    /// It has been panned (a first buffer takes the targets as they are).
    live: bool,
    now: [f32; PAN_CHANNELS],
    /// Where it is going, how far each sample goes, and how many samples of
    /// the glide are left.
    target: [f32; PAN_CHANNELS],
    step: [f32; PAN_CHANNELS],
    left: u32,
}

impl Default for PanNow {
    fn default() -> PanNow {
        PanNow {
            live: false,
            now: [0.0; PAN_CHANNELS],
            target: [0.0; PAN_CHANNELS],
            step: [0.0; PAN_CHANNELS],
            left: 0,
        }
    }
}

/// The equal-power sum of a frame's `n` channels to one (`sum / √n`).
fn to_one(frame: &[f32]) -> f32 {
    match frame.len() {
        0 => 0.0,
        1 => frame[0],
        n => frame.iter().sum::<f32>() / (n as f32).sqrt(),
    }
}

/// The last voice's serial (`Voice::id`).
static VOICE_SERIAL: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct VoiceShared {
    /// Which voice it is (`Voice::id`), given at the first ask: never 0 then,
    /// and never another's, even one at the same address later.
    serial: AtomicU64,
    /// Placed in the room (`show::room`): the voice is summed to one channel
    /// and panned over the device's channels by `pan_target`, in place of
    /// its route or matrix. Set last (Release) after the targets.
    pan_on: AtomicBool,
    pan_target: Pans,
    /// Odd while `set_pan` writes the targets: the mixer keeps the gains it
    /// had rather than take half an old set and half a new one.
    pan_seq: AtomicU32,
    /// The engine has placed it (`set_pan(Some)`) at least once. A voice
    /// panned from the start (a placed bus's) is not mixed, and none of its
    /// sound is taken, until then: its first buffer is where it is, its
    /// attack never lost to a buffer mixed at gain 0.
    placed_once: AtomicBool,
    /// The bus it was made for, plus one (0: none). (`Voice::bus`)
    bus: AtomicU64,
    /// Where each crosspoint's gain is heading, how fast it goes there (gain
    /// a second; infinity is at once) and where it is now.
    xp_target: Crosspoints,
    xp_rate: Crosspoints,
    xp_now: Crosspoints,
    /// The crosspoints stay where they are for now (a timeline's fade waiting
    /// while its clock stands), going on to their targets when it is cleared.
    xp_hold: AtomicBool,
    gain_bits: AtomicU32,
    paused: AtomicBool,
    stopped: AtomicBool,
    eof: AtomicBool,
    drained: AtomicBool,
    /// Frames sent to the device, the silent lead included.
    played_frames: AtomicU64,
    /// Silent frames still to send before the sound starts (see `set_lead`).
    lead_left: AtomicU64,
    /// How many frames the lead was in all.
    lead_total: AtomicU64,
    /// Frames to pass over, unheard, to catch up with a shared clock
    /// (`Voice::keep_to`): what is left of the lead first, then the sound.
    skip_left: AtomicU64,
    received_frames: AtomicU64,
    /// Once a released loop has gone on to its last pass: the frames queued
    /// before it, plus one (0 = it hasn't).
    tail_from: AtomicU64,
    /// A live source's voice (`spawn_live_voice`): what waits in it when it is
    /// paused is let go (`flush`), not played late when it goes on.
    live: AtomicBool,
    /// Let go of everything queued, at the next buffer.
    flush: AtomicBool,
    /// It has mixed a buffer of its sound: the first starts at the gain the
    /// engine set by then (not the one it was made with, ahead of GO: a
    /// master muted between the two must not be heard for a buffer).
    sounded: AtomicBool,
    /// For the tests: `Voice::gain_at_start`, once recorded.
    #[cfg(test)]
    gain_at_start: AtomicU32,
    #[cfg(test)]
    gain_recorded: AtomicBool,
}

struct MixVoice {
    shared: Arc<VoiceShared>,
    consumer: rtrb::Consumer<f32>,
    gain: f32,
    /// The device channel the left channel plays on; the right is next.
    first_channel: usize,
    /// Sound effects, and the numbers the engine sets for them.
    fx: Option<(AudioChain, Arc<FxShared>)>,
    /// How many channels a queued frame has (2 unless a matrix wants more).
    src: usize,
    /// Crosspoints (source channel, device channel, gain now). Empty = the
    /// stereo pair goes to `first_channel` and the next. The gains move
    /// towards the voice's `xp_target`s as buffers are mixed.
    matrix: Vec<(usize, usize, f32)>,
    /// The device's sample rate, for how far a gain moves in a buffer.
    sr: f32,
    /// A voice whose sound is made as it plays (LTC): it fills its own queue,
    /// on the audio thread, with as much as each buffer takes (no allocation:
    /// the queue is made beforehand).
    maker: Option<(Box<dyn Generate>, rtrb::Producer<f32>)>,
    /// The bus or audio output it is mixed into (`mixer::Dest`).
    to: Dest,
    /// Its gains while it is placed in the room.
    pan: PanNow,
}

/// Makes a voice's sound sample by sample, on the audio thread: it must not
/// allocate, lock or wait.
pub trait Generate: Send {
    /// The next sample (one channel).
    fn next_sample(&mut self) -> f32;
}

impl Generate for crate::ltc::Encoder {
    fn next_sample(&mut self) -> f32 {
        crate::ltc::Encoder::next_sample(self)
    }
}

/// How many frames a made voice's queue holds at least: more than any buffer
/// a device asks for. It is a second of the device's sound if that is more
/// (a buffer longer than the queue would be left part silent; a second is
/// far more than any device's), and it holds no more than one buffer at a
/// time, so its size adds no delay.
const GENERATED_QUEUE: usize = 16_384;

/// How far a sound may fall behind a shared clock before it catches up by
/// passing over the difference (`Voice::keep_to`): more than a device's buffer
/// (a device fills its buffer ahead, so a sound on time never reads as behind)
/// and a late callback or two, less than anyone would hear as an echo between
/// two rooms. What a device itself adds after that (its own latency) is fixed
/// for the device and is not counted: the sound is heard that much later on
/// it, steadily.
pub const SOUND_SLACK: f64 = 0.04;

/// The most channels of a file a matrix can use.
pub const MAX_SOURCE_CHANNELS: usize = 64;

/// A cue's routing as a grid: each crosspoint feeds a source channel of the
/// file into a device channel at a gain.
#[derive(Clone, Debug, Default)]
pub struct Matrix {
    pub points: Vec<(usize, usize, f32)>,
    /// Which crosspoint of the cue each point is, as (file channel, device
    /// channel), so that one can be found to fade it.
    pub keys: Vec<(u8, u16)>,
    /// How many of the file's channels to decode (1 to `MAX_SOURCE_CHANNELS`).
    /// All of them, as FFmpeg's `-ac` would mix them down otherwise.
    pub source_channels: usize,
    /// The file has more channels than that: keep its first ones.
    pub crop: bool,
}

/// The most device channels a stream is opened with.
const MAX_CHANNELS: u16 = 64;

/// Whether a device has gone away under a running stream (an unplugged USB
/// interface), shared by the device's stream and its voices. A voice on a
/// lost device is over: its clock has stopped for good, so waiting for it
/// would hang the cue (and everything that follows it).
#[derive(Default)]
pub struct Lost {
    why: Mutex<Option<String>>,
}

impl Lost {
    pub fn set(&self, why: String) {
        self.why.lock().get_or_insert(why);
    }

    pub fn why(&self) -> Option<String> {
        self.why.lock().clone()
    }

    pub fn is_set(&self) -> bool {
        self.why.lock().is_some()
    }
}

/// Whether a stream error means the stream is gone for good. A busy device, a
/// route change or a buffer underrun leaves it running.
pub(super) fn ends_stream(kind: cpal::ErrorKind) -> bool {
    use cpal::ErrorKind::*;
    matches!(
        kind,
        DeviceNotAvailable | StreamInvalidated | HostUnavailable | PermissionDenied | Other
    )
}

/// One open audio device.
struct Device {
    /// Kept alive while the device is in use; dropping it stops the stream.
    _stream: Option<cpal::Stream>,
    /// Voices can be played on it (its stream is running).
    open: bool,
    sample_rate: u32,
    /// The channels voices and buses are routed over: the device's own, or
    /// `mixer::FOLD_WIDTH` on the audition output (folded onto `heard`'s).
    channels: u16,
    /// The channels its stream has.
    heard: u16,
    /// No sound card: `Device::silent`'s thread mixes it.
    silent: bool,
    /// What the device calls itself.
    name: String,
    error: Option<String>,
    voices_tx: Sender<MixVoice>,
    /// Where its buses and processing are sent (`AudioOut::set_mixing`).
    strips_tx: Sender<Vec<Strip>>,
    /// Set if the stream ends under us.
    lost: Arc<Lost>,
    /// How hard the mixing works and how loud each channel is.
    stats: Arc<Stats>,
    /// Where a recording takes a copy of what is played.
    tap: TapSlot,
}

/// What the device's callback reports: the mixing load (the time it takes of
/// the time it has, in thousandths, the worst lately) and each channel's
/// recent peak (an `f32`'s bits), which falls away by itself.
struct Stats {
    load: AtomicU32,
    peaks: [AtomicU32; 64],
    /// The stream errors the device has reported (a buffer underrun: the
    /// sound broke up).
    errors: AtomicU32,
    /// Frames the last buffer held.
    frames: AtomicU32,
    /// The last `RECENT` buffers: how long the mixing took for each, and the
    /// time since the one before it was asked for (microseconds), so that an
    /// underrun can be told as NewQ's mixing being slow or the system calling
    /// late.
    work_us: [AtomicU32; RECENT],
    gap_us: [AtomicU32; RECENT],
    next: AtomicU32,
}

/// How many buffers' timings are kept (about 0.7 s at 512 frames, 48 kHz).
const RECENT: usize = 64;

impl Default for Stats {
    fn default() -> Stats {
        Stats {
            load: AtomicU32::new(0),
            peaks: std::array::from_fn(|_| AtomicU32::new(0)),
            errors: AtomicU32::new(0),
            frames: AtomicU32::new(0),
            work_us: std::array::from_fn(|_| AtomicU32::new(0)),
            gap_us: std::array::from_fn(|_| AtomicU32::new(0)),
            next: AtomicU32::new(0),
        }
    }
}

impl Stats {
    /// One buffer's timings (from the audio callback: atomics only).
    fn note_buffer(
        &self,
        frames: usize,
        work: std::time::Duration,
        gap: Option<std::time::Duration>,
    ) {
        self.frames.store(frames as u32, Ordering::Relaxed);
        let i = self.next.fetch_add(1, Ordering::Relaxed) as usize % RECENT;
        let us = |d: std::time::Duration| d.as_micros().min(u128::from(u32::MAX)) as u32;
        self.work_us[i].store(us(work), Ordering::Relaxed);
        self.gap_us[i].store(gap.map_or(0, us), Ordering::Relaxed);
    }

    /// The worst work and gap of the recent buffers, in ms.
    fn recent_worst(&self) -> (f64, f64) {
        let worst = |a: &[AtomicU32; RECENT]| {
            a.iter()
                .map(|v| v.load(Ordering::Relaxed))
                .max()
                .unwrap_or(0) as f64
                / 1000.0
        };
        (worst(&self.work_us), worst(&self.gap_us))
    }
}

/// Stream errors reported by every device since NewQ started (Test Mode counts
/// them: each is a moment the sound broke up).
static STREAM_ERRORS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// ...of which the system called for sound late while NewQ's mixing was quick.
static STREAM_ERRORS_LATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn stream_errors() -> u64 {
    STREAM_ERRORS.load(Ordering::Relaxed)
}

/// The stream errors that came with the system calling for sound late, not
/// with NewQ's mixing being slow (`cause`).
pub fn stream_errors_late() -> u64 {
    STREAM_ERRORS_LATE.load(Ordering::Relaxed)
}

/// Why the sound broke up, as far as the last buffers' timings tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The system called for sound late (another program, the device's power
    /// saving) while NewQ's mixing was quick.
    SystemLate,
    /// NewQ's mixing took most of a buffer's time.
    MixingSlow,
}

/// The cause of a break-up from the worst `work` (NewQ's mixing of a buffer)
/// and `gap` (between two calls for sound) of the last buffers, against a
/// buffer's `period` (all ms). None when neither stands out.
pub fn cause(work: f64, gap: f64, period: f64) -> Option<Cause> {
    if gap > period * 1.5 && work < period * 0.5 {
        Some(Cause::SystemLate)
    } else if work >= period * 0.8 {
        Some(Cause::MixingSlow)
    } else {
        None
    }
}

/// How many buffers the mixing load is averaged over.
const STEADY_BUFFERS: f32 = 8.0;

/// The mixing load the status bar and Test Mode show: the time NewQ's mixing
/// takes of the time a buffer gives it, averaged over about `STEADY_BUFFERS`
/// buffers, the worst lately (falling slowly). Averaged because the time is
/// the clock's: one call the system held up part way (its thread put aside)
/// reads as a buffer that took longer than it had, though NewQ's mixing was
/// quick (a Mac's "144%" with nothing playing).
#[derive(Default)]
struct LoadMeter {
    steady: f32,
    worst: f32,
}

impl LoadMeter {
    /// One buffer's mixing took `used` of its time (1 = all of it); the load in
    /// thousandths. A buffer counts as all of its time at most, so a call held
    /// up for half a second still adds only one buffer's worth.
    fn note(&mut self, used: f32) -> u32 {
        let used = if used.is_finite() {
            used.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.steady += (used - self.steady) / STEADY_BUFFERS;
        self.worst = self.steady.max(self.worst * 0.99);
        (self.worst * 1000.0) as u32
    }
}

/// What a device's stream error says in the log, with what the mixing was
/// doing just then: `frames` a buffer at `rate`, the worst `work` and `gap`
/// (ms) of the last buffers.
fn error_text(name: &str, e: &str, n: u32, frames: u32, rate: u32, work: f64, gap: f64) -> String {
    let period = f64::from(frames) * 1000.0 / f64::from(rate.max(1));
    let mut t = format!("audio stream error on {name}: {e} ({n} so far");
    if frames > 0 {
        t.push_str(&format!(
            "; {frames} frames a buffer, {period:.1} ms; over the last buffers NewQ's mixing took at most {work:.1} ms of one, and the longest time between two calls for sound was {gap:.1} ms"
        ));
        match cause(work, gap, period) {
            Some(Cause::SystemLate) => {
                t.push_str(": the system called late, NewQ's mixing was not slow")
            }
            Some(Cause::MixingSlow) => t.push_str(": NewQ's mixing was too slow"),
            None => {}
        }
    }
    t.push(')');
    t
}

impl Device {
    /// Open the named device, or the system's default. A device that can't
    /// be opened is kept, with its error, so it can be shown and retried.
    fn open(name: Option<&str>, fold: Option<Fold>) -> Device {
        Device::open_again(name, None, fold)
    }

    /// Open a device that failed before with `earlier`: the same failure again
    /// isn't logged, so a missing device doesn't fill the log every few seconds.
    /// `fold`: the audition output's (`AudioOut::fold`).
    fn open_again(name: Option<&str>, earlier: Option<&str>, fold: Option<Fold>) -> Device {
        let (voices_tx, voices_rx) = unbounded();
        let (strips_tx, strips_rx) = unbounded();
        let lost = Arc::new(Lost::default());
        let stats = Arc::new(Stats::default());
        let tap = TapSlot::default();
        let mixer = Mixer::new(voices_rx, strips_rx, true).folded(fold);
        match open_stream(name, mixer, lost.clone(), stats.clone(), tap.clone()) {
            Ok((stream, sample_rate, channels, device)) => {
                log::info!("audio output opened: {device}, {sample_rate} Hz, {channels} channels");
                Device {
                    _stream: Some(stream),
                    open: true,
                    sample_rate,
                    channels: if fold.is_some() {
                        FOLD_WIDTH as u16
                    } else {
                        channels
                    },
                    heard: channels,
                    silent: false,
                    name: device,
                    error: None,
                    voices_tx,
                    strips_tx,
                    lost,
                    stats,
                    tap,
                }
            }
            Err(e) => {
                if earlier != Some(format!("{e:#}").as_str()) {
                    log::error!("audio output unavailable: {e:#}");
                }
                Device {
                    _stream: None,
                    open: false,
                    sample_rate: 48_000,
                    channels: 2,
                    heard: 2,
                    silent: false,
                    name: name.unwrap_or("default").to_string(),
                    error: Some(format!("{e:#}")),
                    voices_tx,
                    strips_tx,
                    lost,
                    stats,
                    tap,
                }
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: the next silent mixer started on this thread fails to start.
    pub static FAIL_SILENT_MIXER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Device {
    /// No sound card at all (`AudioOut::silent`): its voices are mixed at the
    /// clock's pace by a thread of its own and thrown away. One whose thread
    /// can't start, or dies, is not open and says why; `retry_failed` starts
    /// another such (never a real device in its place).
    fn silent() -> Device {
        let (mut good, mut mixer) = Device::for_test(2);
        good.silent = true;
        let lost = good.lost.clone();
        #[cfg(test)]
        let fail = FAIL_SILENT_MIXER.with(|f| f.replace(false));
        #[cfg(not(test))]
        let fail = false;
        let spawned = if fail {
            Err(std::io::Error::other("told to fail (a test)"))
        } else {
            std::thread::Builder::new()
                .name("silent-mixer".into())
                .spawn(move || {
                    // Its voices are over if it dies: said, not waited for.
                    let _said = crate::crash::OnPanic(move || {
                        lost.set("the silent mixer stopped (a report was saved)".into());
                    });
                    let frames = 480;
                    let mut mix = vec![0.0f32; frames * 2];
                    // Kept to the clock over the long run, however the sleeps fall.
                    let began = std::time::Instant::now();
                    let mut done: u64 = 0;
                    loop {
                        if mixer.unplugged() {
                            return;
                        }
                        let due = (began.elapsed().as_secs_f64() * 48_000.0 / frames as f64) as u64;
                        // (After a long stall, not a burst of catching up.)
                        done = done.max(due.saturating_sub(10));
                        while done < due {
                            mix.fill(0.0);
                            mixer.mix(&mut mix, frames, 2);
                            done += 1;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                })
                .map(|_| ())
        };
        if let Err(e) = spawned {
            log::error!("the silent mixer could not be started: {e}");
            good.open = false;
            good.error = Some(format!("the silent mixer could not be started: {e}"));
        }
        good
    }

    /// A device with no stream behind it, whose voices are mixed by whoever
    /// holds the receiver (a test, or `AudioOut::silent`'s thread).
    fn for_test(channels: u16) -> (Device, Mixer) {
        Device::for_test_folded(channels, None)
    }

    /// `for_test`, its sound folded as the audition output's is.
    fn for_test_folded(channels: u16, fold: Option<Fold>) -> (Device, Mixer) {
        let (voices_tx, voices_rx) = unbounded();
        let (strips_tx, strips_rx) = unbounded();
        let device = Device {
            _stream: None,
            open: true,
            sample_rate: 48_000,
            channels: if fold.is_some() {
                FOLD_WIDTH as u16
            } else {
                channels
            },
            heard: channels,
            silent: false,
            name: "no device (played in silence)".into(),
            error: None,
            voices_tx,
            strips_tx,
            lost: Arc::new(Lost::default()),
            stats: Arc::new(Stats::default()),
            tap: TapSlot::default(),
        };
        (device, Mixer::new(voices_rx, strips_rx, false).folded(fold))
    }
}

/// A test's sound card (`AudioOut::with_manual_device`).
#[cfg(test)]
pub struct ManualMix {
    mixer: Mixer,
    mix: Vec<f32>,
    /// How many channels the card has.
    pub channels: usize,
    /// Frames mixed in all.
    pub frames: u64,
}

#[cfg(test)]
impl ManualMix {
    /// Mix (and throw away) `frames` frames of every voice, as one callback.
    pub fn mix(&mut self, frames: usize) {
        self.mix.clear();
        self.mix.resize(frames * self.channels, 0.0);
        self.mixer.mix(&mut self.mix, frames, self.channels);
        self.frames += frames as u64;
    }

    /// What the last `mix` put out, interleaved over the device's channels.
    pub fn last(&self) -> &[f32] {
        &self.mix
    }

    /// Voices it is mixing (taken from the device at the last `mix`).
    pub fn voices(&self) -> usize {
        self.mixer.voices()
    }

    /// Channel `c` of what the last `mix` put out.
    pub fn channel(&self, c: usize) -> Vec<f32> {
        self.mix
            .iter()
            .skip(c)
            .step_by(self.channels)
            .copied()
            .collect()
    }
}

/// Where a recording takes a copy of the sound a device plays: stereo,
/// from a pair of the device's channels, into a ring that the recording
/// reads. The audio callback only ever `try_lock`s it, so a recording can
/// never hold the sound up.
#[derive(Clone, Default)]
struct TapSlot(Arc<Mutex<Option<TapIn>>>);

struct TapIn {
    producer: rtrb::Producer<f32>,
    /// The first of the two device channels that are copied.
    first: usize,
    /// Which recording's tap this is, so that one ending doesn't take down the
    /// tap of the one that replaced it.
    id: u64,
    /// The device's rate when it was set up; a device that comes back at
    /// another rate can't keep the tap.
    rate: u32,
}

impl TapSlot {
    /// Copy `mix` (interleaved, `channels` wide, played at `master`).
    fn push(&self, mix: &[f32], channels: usize, master: f32) {
        let Some(mut guard) = self.0.try_lock() else {
            return;
        };
        let Some(tap) = guard.as_mut() else { return };
        // A recording that has gone: stop copying, but leave the ring to be
        // freed off this thread (the tap's own drop clears the slot), since
        // freeing memory here can hold the sound up.
        if tap.producer.is_abandoned() {
            return;
        }
        for frame in mix.chunks_exact(channels.max(1)) {
            let l = frame.get(tap.first).copied().unwrap_or(0.0);
            // A one-channel device is heard on both sides.
            let r = frame.get(tap.first + 1).copied().unwrap_or(l) * master;
            let l = l * master;
            // A full ring drops the sound rather than wait: the recording is
            // not keeping up, and the show must not stop for it.
            if tap.producer.slots() < 2 {
                break;
            }
            let _ = tap.producer.push(l.clamp(-1.0, 1.0));
            let _ = tap.producer.push(r.clamp(-1.0, 1.0));
        }
    }
}

/// A copy of what an audio output plays, as interleaved stereo `f32`s. It
/// stops when dropped.
pub struct AudioTap {
    pub consumer: rtrb::Consumer<f32>,
    pub sample_rate: u32,
    slot: TapSlot,
    id: u64,
}

#[cfg(test)]
impl AudioTap {
    /// A tap that is fed by the test: the way in, and the tap.
    pub fn for_test(sample_rate: u32) -> (rtrb::Producer<f32>, AudioTap) {
        let (producer, consumer) = rtrb::RingBuffer::new(sample_rate as usize * 4);
        (
            producer,
            AudioTap {
                consumer,
                sample_rate,
                slot: TapSlot::default(),
                id: 0,
            },
        )
    }
}

impl Drop for AudioTap {
    fn drop(&mut self) {
        // Only its own: a newer recording may have taken the slot over.
        let mut slot = self.slot.0.lock();
        if slot.as_ref().is_some_and(|t| t.id == self.id) {
            *slot = None;
        }
    }
}

/// What a device is doing, for the UI.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceStatus {
    pub name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub error: Option<String>,
    /// How much of its time the mixing takes, in thousandths (the worst
    /// lately). Near 1000 the sound breaks up.
    pub load_permille: u32,
    /// The stream errors it has reported since it was opened (underruns).
    pub stream_errors: u32,
    /// Frames in its last buffer (0 before the first).
    pub buffer_frames: u32,
}

pub struct AudioOut {
    /// Open devices, by the device name a show output asks for (None = the
    /// system default).
    devices: HashMap<Option<String>, Device>,
    /// The device each of the show's audio outputs is on.
    routes: HashMap<AudioOutputId, Option<String>>,
    /// The device for cues that don't choose an output: the first output's.
    default_key: Option<String>,
    /// The show's outputs given only to other computers of a show network:
    /// nothing is opened for them here (and cues for them play nowhere here).
    elsewhere: HashSet<AudioOutputId>,
    /// The first output is one of those.
    default_elsewhere: bool,
    /// The outputs the devices were last opened for (None: given to other computers).
    synced: Option<Vec<(AudioOutputId, Option<Option<String>>)>>,
    /// The show's first audio output (what a cue that doesn't choose plays on).
    first_output: Option<AudioOutputId>,
    /// The buses and processing the devices were last given (`set_mixing`),
    /// and whether they must be given again (a device opened since).
    mixing: Option<MixPlan>,
    mixing_stale: bool,
    /// Each bus's and each processed output's numbers, kept while it is in
    /// the show (a level set before the strip is made is kept).
    bus_shared: HashMap<BusId, Arc<StripShared>>,
    out_shared: HashMap<AudioOutputId, Arc<StripShared>>,
    /// The output each bus plays on (None: the show has none).
    bus_outputs: HashMap<BusId, Option<AudioOutputId>>,
    /// The buses placed in the room (with speakers to pan over).
    placed: HashSet<BusId>,
    /// The audition output's (`crate::audition`): every device it opens has
    /// the show's sound folded onto these channels. None for the house.
    fold: Option<Fold>,
}

/// The buses and speaker processing a show asks the mixer for: only what is
/// there (an output whose processing is all off has nothing here), so a show
/// without them has an empty plan, and the mixer is as it was.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MixPlan {
    pub outputs: Vec<(AudioOutputId, crate::show::Processing)>,
    pub buses: Vec<BusPlan>,
}

#[derive(Clone, Debug)]
pub struct BusPlan {
    pub id: BusId,
    pub width: usize,
    /// None: the show has no audio output (the default device).
    pub output: Option<AudioOutputId>,
    pub matrix: Vec<(usize, usize, f32)>,
    pub processing: crate::show::Processing,
    /// Placed in the room: its voices are panned (`Voice::set_pan`).
    pub placed: bool,
    /// Its level (a gain) and mute as the show has them, for a bus the mixer
    /// is given for the first time (so a muted bus never starts loud). Not
    /// compared: the engine sets them as they move (`AudioOut::set_bus`).
    pub start: (f32, bool),
}

impl PartialEq for BusPlan {
    fn eq(&self, o: &BusPlan) -> bool {
        (self.id, self.width, self.output, self.placed) == (o.id, o.width, o.output, o.placed)
            && self.matrix == o.matrix
            && self.processing == o.processing
    }
}

impl MixPlan {
    pub fn of(show: &Show) -> MixPlan {
        let first = show.audio_outputs.first().map(|o| o.id);
        MixPlan {
            outputs: show
                .audio_outputs
                .iter()
                .filter(|o| o.processing.is_active())
                .map(|o| (o.id, o.processing.clone()))
                .collect(),
            buses: show
                .audio_buses
                .iter()
                .map(|b| {
                    // Placed in the room: one channel a speaker's device
                    // channel, each on its own (the voices are panned into
                    // it). Not where they are: a speaker dragged changes
                    // the voices' gains, never the strips.
                    let room = show.room_of(b.id).is_some();
                    let (width, matrix) = match show.room_of(b.id) {
                        Some((_, speakers)) => {
                            let w = speakers
                                .iter()
                                .map(|s| usize::from(s.channel) + 1)
                                .max()
                                .unwrap_or(1);
                            (w, (0..w).map(|c| (c, c, 1.0)).collect())
                        }
                        None => (b.width(), b.points()),
                    };
                    (b, width, matrix, room)
                })
                .map(|(b, width, matrix, placed)| BusPlan {
                    id: b.id,
                    width,
                    placed,
                    output: b
                        .output
                        .filter(|o| show.audio_outputs.iter().any(|x| x.id == *o))
                        .or(first),
                    matrix,
                    processing: b.processing.clone(),
                    start: (crate::show::db_to_gain(b.level_db), b.mute),
                })
                .collect(),
        }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.outputs.is_empty() && self.buses.is_empty()
    }
}

impl AudioOut {
    /// No device is open until `sync` says which are wanted.
    pub fn new() -> AudioOut {
        AudioOut {
            devices: HashMap::new(),
            routes: HashMap::new(),
            default_key: None,
            elsewhere: HashSet::new(),
            default_elsewhere: false,
            synced: None,
            first_output: None,
            mixing: None,
            mixing_stale: false,
            bus_shared: HashMap::new(),
            out_shared: HashMap::new(),
            bus_outputs: HashMap::new(),
            placed: HashSet::new(),
            fold: None,
        }
    }

    /// The audition output's: nothing is open until `sync_placed`, and every
    /// device it opens then has all the show's sound, whatever channel it is
    /// routed to, folded onto `fold`'s channels (`mixer::Fold`).
    pub fn folded(fold: Fold) -> AudioOut {
        AudioOut {
            fold: Some(fold),
            ..AudioOut::new()
        }
    }

    /// `with_manual_device_of`, folded as the audition output's is: the
    /// voices are routed `FOLD_WIDTH` wide and heard on `fold`'s channels of
    /// a card of `channels`, which stands for the device named `device`.
    #[cfg(test)]
    pub fn with_manual_folded(
        channels: u16,
        fold: Fold,
        device: Option<String>,
    ) -> (AudioOut, ManualMix) {
        let (good, mixer) = Device::for_test_folded(channels, Some(fold));
        let mut out = AudioOut::folded(fold);
        out.devices.insert(device, good);
        (
            out,
            ManualMix {
                mixer,
                mix: Vec::new(),
                channels: usize::from(channels),
                frames: 0,
            },
        )
    }

    /// An output with no device: voices can't be created (used by tests).
    #[cfg(test)]
    pub fn disabled() -> AudioOut {
        AudioOut::new()
    }

    /// A default device that works, and the handle that says it was lost, for tests.
    #[cfg(test)]
    pub fn with_working_device() -> (AudioOut, Arc<Lost>) {
        let (good, _) = Device::for_test(2);
        let lost = good.lost.clone();
        let mut out = AudioOut::new();
        out.devices.insert(None, good);
        (out, lost)
    }

    /// A default device whose voices are mixed only when the test says
    /// (`ManualMix::mix`), as a sound card's callback would: a test can start
    /// it late, or let it miss buffers.
    #[cfg(test)]
    pub fn with_manual_device() -> (AudioOut, ManualMix) {
        AudioOut::with_manual_device_of(2)
    }

    /// `with_manual_device`, with `channels` channels.
    #[cfg(test)]
    pub fn with_manual_device_of(channels: u16) -> (AudioOut, ManualMix) {
        let (good, mixer) = Device::for_test(channels);
        let mut out = AudioOut::new();
        out.devices.insert(None, good);
        (
            out,
            ManualMix {
                mixer,
                mix: Vec::new(),
                channels: usize::from(channels),
                frames: 0,
            },
        )
    }

    /// A default device whose voices are mixed (and dropped) in real time by a
    /// thread of its own, which ends with the device, for tests.
    #[cfg(test)]
    pub fn with_playing_device() -> AudioOut {
        AudioOut::silent()
    }

    /// A default "device" that is no sound card at all: its voices are decoded,
    /// put through their effects and mixed at the pace of the clock by a
    /// thread of its own, and the mix is thrown away. For the self-test on a
    /// computer with no sound device (a build server), where sound cues could
    /// otherwise not be tried at all. The thread ends with the `AudioOut`.
    pub fn silent() -> AudioOut {
        let mut out = AudioOut::new();
        out.devices.insert(None, Device::silent());
        out
    }

    /// A default device that works, and `broken` routed to one that failed to
    /// open (an unplugged interface), for tests.
    #[cfg(test)]
    pub fn with_broken_output(broken: AudioOutputId) -> AudioOut {
        let (good, _) = Device::for_test(2);
        let (mut bad, _) = Device::for_test(2);
        bad.open = false;
        bad.error = Some("the interface was unplugged".into());
        let mut out = AudioOut::new();
        out.devices.insert(None, good);
        out.devices.insert(Some("usb".into()), bad);
        out.routes.insert(broken, Some("usb".into()));
        out
    }

    /// Open the devices the show's audio outputs use (the system default if
    /// it has none), and close those no longer used. Cheap when nothing changed.
    #[cfg(test)]
    pub fn sync(&mut self, outputs: &[AudioOutputConfig]) {
        let placed: Vec<_> = outputs
            .iter()
            .map(|o| (o.id, Some(o.device.clone())))
            .collect();
        self.sync_placed(&placed);
    }

    /// `sync`, with each output's device on this computer, or None for one
    /// given only to other computers of a show network (none of it is opened).
    pub fn sync_placed(&mut self, outputs: &[(AudioOutputId, Option<Option<String>>)]) {
        if self.synced.as_deref() == Some(outputs) {
            return;
        }
        let here = || outputs.iter().filter_map(|(id, d)| Some((*id, d.clone()?)));
        self.default_elsewhere = outputs.first().is_some_and(|(_, d)| d.is_none());
        self.default_key = outputs.first().and_then(|(_, d)| d.clone().flatten());
        self.elsewhere = outputs
            .iter()
            .filter(|(_, d)| d.is_none())
            .map(|(id, _)| *id)
            .collect();
        let mut wanted: HashSet<Option<String>> = here().map(|(_, d)| d).collect();
        if !self.default_elsewhere {
            wanted.insert(self.default_key.clone());
        }
        self.devices.retain(|k, _| wanted.contains(k));
        for k in wanted {
            self.devices
                .entry(k.clone())
                .or_insert_with(|| Device::open(k.as_deref(), self.fold));
        }
        self.routes = here().collect();
        self.synced = Some(outputs.to_vec());
        self.first_output = outputs.first().map(|(id, _)| *id);
        // Devices may have been opened or moved: the strips go again.
        self.mixing_stale = true;
    }

    /// Give the devices the buses and speaker processing `plan` asks for (made
    /// here, off the audio thread, and swapped in by each device's callback,
    /// carrying on with the sound in the strips they replace). Cheap when
    /// nothing changed.
    pub fn set_mixing(&mut self, plan: &MixPlan) {
        if !self.mixing_stale && self.mixing.as_ref() == Some(plan) {
            return;
        }
        self.mixing_stale = false;
        self.mixing = Some(plan.clone());
        self.bus_outputs = plan.buses.iter().map(|b| (b.id, b.output)).collect();
        self.placed = plan
            .buses
            .iter()
            .filter(|b| b.placed)
            .map(|b| b.id)
            .collect();
        self.bus_shared
            .retain(|id, _| plan.buses.iter().any(|b| b.id == *id));
        for b in &plan.buses {
            self.bus_shared.entry(b.id).or_insert_with(|| {
                let s = StripShared::default();
                s.set(b.start.0, b.start.1);
                Arc::new(s)
            });
        }
        self.out_shared
            .retain(|id, _| plan.outputs.iter().any(|(o, _)| o == id));
        for (o, _) in &plan.outputs {
            self.out_shared.entry(*o).or_default();
        }
        let key_of =
            |p: &crate::show::Processing| p.duck.and_then(|d| self.bus_shared.get(&d.by).cloned());
        for (key, d) in &self.devices {
            if !d.open {
                continue;
            }
            let here = |o: Option<AudioOutputId>| {
                !self.is_elsewhere(o)
                    && o.and_then(|id| self.routes.get(&id))
                        .unwrap_or(&self.default_key)
                        == key
            };
            let rate = d.sample_rate;
            let outputs: Vec<Strip> = plan
                .outputs
                .iter()
                .filter(|(o, _)| here(Some(*o)))
                .map(|(o, p)| {
                    Strip::new(
                        StripKey::Output(*o),
                        usize::from(d.channels),
                        rate,
                        p,
                        self.out_shared[o].clone(),
                        key_of(p),
                        Vec::new(),
                    )
                })
                .collect();
            let buses: Vec<(Strip, Option<AudioOutputId>)> = plan
                .buses
                .iter()
                .filter(|b| here(b.output))
                .map(|b| {
                    let strip = Strip::new(
                        StripKey::Bus(b.id),
                        b.width,
                        rate,
                        &b.processing,
                        self.bus_shared[&b.id].clone(),
                        key_of(&b.processing),
                        b.matrix.clone(),
                    );
                    (strip, b.output)
                })
                .collect();
            let _ = d.strips_tx.send(mixer::arrange(buses, outputs));
        }
    }

    /// Set a bus's level (a gain) and mute, which the mixer ramps to.
    pub fn set_bus(&self, id: BusId, gain: f32, mute: bool) {
        if let Some(s) = self.bus_shared.get(&id) {
            s.set(gain, mute);
        }
    }

    /// A bus's numbers (its meters, how far it is ducked), while the mixer has it.
    pub fn bus_shared(&self, id: BusId) -> Option<&Arc<StripShared>> {
        self.bus_shared.get(&id)
    }

    /// A processed output's numbers, while the mixer has it.
    pub fn output_shared(&self, id: AudioOutputId) -> Option<&Arc<StripShared>> {
        self.out_shared.get(&id)
    }

    /// The output each bus plays on (None: the show has none).
    pub fn bus_outputs(&self) -> HashMap<BusId, Option<AudioOutputId>> {
        self.bus_outputs.clone()
    }

    /// The show's first audio output (where a cue given none plays).
    pub fn first_output(&self) -> Option<AudioOutputId> {
        self.first_output
    }

    /// The audio output a cue's sound plays on: its bus's, when it sends to
    /// a bus the mixer has, else `output`.
    pub fn sound_output(
        &self,
        output: Option<AudioOutputId>,
        bus: Option<BusId>,
    ) -> Option<AudioOutputId> {
        match bus.and_then(|b| self.bus_outputs.get(&b)) {
            Some(o) => *o,
            None => output,
        }
    }

    /// A new voice's shared numbers: one for a bus placed in the room is
    /// panned from its first buffer, silent until the engine places it (so
    /// it never plays a buffer on its bus's first channel), then gliding to
    /// where it is.
    fn voice_shared(&self, to: &Dest) -> VoiceShared {
        let shared = VoiceShared::default();
        if let Some(b) = to.bus {
            shared.bus.store(b.0.wrapping_add(1), Ordering::Relaxed);
        }
        if to.bus.is_some_and(|b| self.placed.contains(&b)) {
            shared.pan_on.store(true, Ordering::Relaxed);
        }
        shared
    }

    /// Where a voice for `output` (and `bus`) is mixed.
    /// (A bus the mixer doesn't have yet is kept: the voice is mixed into it
    /// from the buffer it is there.)
    fn dest(&self, output: Option<AudioOutputId>, bus: Option<BusId>) -> Dest {
        Dest {
            bus,
            output: self.sound_output(output, bus).or(self.first_output),
            direct: false,
        }
    }

    /// The device `output` (None: the first) plays on here, by the name it is
    /// opened by (None: the system's default), or None when it plays only on
    /// other computers.
    pub fn device_key(&self, output: Option<AudioOutputId>) -> Option<Option<String>> {
        let output = output.or(self.first_output);
        if self.is_elsewhere(output) {
            return None;
        }
        Some(
            output
                .and_then(|id| self.routes.get(&id))
                .unwrap_or(&self.default_key)
                .clone(),
        )
    }

    /// Whether `output` (None = the default) is given only to other computers.
    pub fn is_elsewhere(&self, output: Option<AudioOutputId>) -> bool {
        match output {
            Some(id) if self.elsewhere.contains(&id) => true,
            Some(id) if self.routes.contains_key(&id) => false,
            _ => self.default_elsewhere,
        }
    }

    /// Try again to open devices that failed (a USB interface plugged in
    /// later). `present` is the list of devices that are connected now: a device
    /// that isn't there is left alone, so a machine with no audio output isn't
    /// retried (and logged) every few seconds.
    pub fn retry_failed(&mut self, present: &[String]) {
        for (k, d) in &mut self.devices {
            let could_open = match k {
                Some(name) => present.contains(name),
                None => !present.is_empty(),
            };
            // A silent mixer that failed is started again, whatever is
            // connected: never the system's default in its place.
            if d.silent {
                if d.error.is_some() || d.lost.is_set() {
                    *d = Device::silent();
                    self.mixing_stale = true;
                }
                continue;
            }
            if could_open && (d.error.is_some() || d.lost.is_set()) {
                let recording = d.tap.0.lock().take();
                *d = Device::open_again(k.as_deref(), d.error.as_deref(), self.fold);
                self.mixing_stale = true;
                // A recording that was running keeps its sound, if the device
                // comes back as it was.
                if let Some(t) = recording
                    && d.open
                    && t.rate == d.sample_rate
                {
                    *d.tap.0.lock() = Some(t);
                }
            }
        }
    }

    /// The device a cue's output name resolves to.
    fn device_for(&self, output: Option<AudioOutputId>) -> Option<&Device> {
        if self.is_elsewhere(output) {
            return None;
        }
        let key = output
            .and_then(|id| self.routes.get(&id))
            .unwrap_or(&self.default_key);
        self.devices.get(key)
    }

    /// Whether any device is open to play on.
    pub fn available(&self) -> bool {
        self.devices.values().any(|d| d.open && !d.lost.is_set())
    }

    /// The state of the device behind an audio output (None = the default).
    /// Each channel's recent peak, 0 to 1 and more if it clips, for the
    /// device `output` plays on (empty if it isn't open).
    pub fn meters(&self, output: Option<AudioOutputId>) -> Vec<f32> {
        match self.device_for(output) {
            Some(d) if d.open => d
                .stats
                .peaks
                .iter()
                .take(usize::from(d.heard))
                .map(|p| f32::from_bits(p.load(Ordering::Relaxed)))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Start copying what `output` (None = the default) plays, channels
    /// `first` and the next, for a recording. One recording per device: a
    /// second one takes over.
    pub fn tap(&self, output: Option<AudioOutputId>, first: u16) -> Result<AudioTap, String> {
        let Some(d) = self.device_for(output).filter(|d| d.open) else {
            return Err("that audio output isn't open".into());
        };
        let (producer, consumer) = rtrb::RingBuffer::new(d.sample_rate as usize * 2 * 2);
        static NEXT_TAP: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_TAP.fetch_add(1, Ordering::Relaxed);
        *d.tap.0.lock() = Some(TapIn {
            producer,
            first: usize::from(first).min(usize::from(d.heard.saturating_sub(1))),
            id,
            rate: d.sample_rate,
        });
        Ok(AudioTap {
            consumer,
            sample_rate: d.sample_rate,
            slot: d.tap.clone(),
            id,
        })
    }

    pub fn device_status(&self, output: Option<AudioOutputId>) -> Option<DeviceStatus> {
        self.device_for(output).map(|d| DeviceStatus {
            name: d.name.clone(),
            sample_rate: d.sample_rate,
            channels: d.heard,
            error: d.error.clone().or_else(|| d.lost.why()),
            load_permille: d.stats.load.load(Ordering::Relaxed),
            stream_errors: d.stats.errors.load(Ordering::Relaxed),
            buffer_frames: d.stats.frames.load(Ordering::Relaxed),
        })
    }

    /// One line for the status bar: Ok with what is playing out, or Err with why not.
    pub fn summary(&self) -> Result<String, String> {
        match self.device_for(None) {
            None if self.default_elsewhere => Ok("sound plays on other computers".into()),
            None => Ok("starting audio…".into()),
            Some(d) => match d.error.clone().or_else(|| d.lost.why()) {
                Some(e) => Err(e),
                None => {
                    let more = self.devices.len().saturating_sub(1);
                    let extra = if more > 0 {
                        format!(" (+{more} more)")
                    } else {
                        String::new()
                    };
                    Ok(format!("{} @ {} Hz{extra}", d.name, d.sample_rate))
                }
            },
        }
    }

    /// Start decoding `path`. The voice starts paused; call `set_paused(false)` to play.
    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub fn spawn_voice(
        &self,
        ff: &Ffmpeg,
        path: &Path,
        start: f64,
        playback: Playback,
        gain: f32,
        route: (Option<AudioOutputId>, u16),
        sound: &[EffectKind],
    ) -> Result<Voice> {
        self.spawn_voice_at_rate(ff, path, start, playback, gain, route, sound, 1.0)
    }

    #[cfg(test)]
    /// `spawn_voice`, playing `rate` times as fast with the pitch kept.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_voice_at_rate(
        &self,
        ff: &Ffmpeg,
        path: &Path,
        start: f64,
        playback: Playback,
        gain: f32,
        route: (Option<AudioOutputId>, u16),
        sound: &[EffectKind],
        rate: f64,
    ) -> Result<Voice> {
        self.spawn_voice_routed(
            ff, path, start, playback, gain, route, sound, rate, None, None, None, None,
        )
    }

    /// `spawn_voice_at_rate`, with a crosspoint grid in place of the
    /// stereo-pair route when `matrix` is given.
    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub fn spawn_voice_routed(
        &self,
        ff: &Ffmpeg,
        path: &Path,
        start: f64,
        playback: Playback,
        gain: f32,
        route: (Option<AudioOutputId>, u16),
        sound: &[EffectKind],
        rate: f64,
        matrix: Option<&Matrix>,
        play_on: Option<PlayOn>,
        speed: Option<SpeedPlan>,
        bus: Option<BusId>,
    ) -> Result<Voice> {
        self.spawn_voice_sliced(
            ff, path, start, playback, gain, route, sound, rate, matrix, play_on, speed, bus, None,
        )
    }

    /// `spawn_voice_routed`, played along `sliced`'s course (its slices and
    /// envelope; `start` and `playback` are then not used) when given.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_voice_sliced(
        &self,
        ff: &Ffmpeg,
        path: &Path,
        start: f64,
        playback: Playback,
        gain: f32,
        route: (Option<AudioOutputId>, u16),
        sound: &[EffectKind],
        rate: f64,
        matrix: Option<&Matrix>,
        play_on: Option<PlayOn>,
        speed: Option<SpeedPlan>,
        bus: Option<BusId>,
        sliced: Option<Sliced>,
    ) -> Result<Voice> {
        // (A sliced course plays on past its last slice by its own plan.)
        let play_on = if sliced.as_ref().is_some_and(|s| s.course.is_some()) {
            None
        } else {
            play_on
        };
        // The level envelope on a voice played as before slices (`Playback`):
        // each frame's place in the file is its pass's start and its count.
        // (Not on a loop of a file whose length isn't known: where it goes
        // round in the file isn't known either. The engine says so.)
        let plain_envelope = sliced
            .as_ref()
            .filter(|s| s.course.is_none() && !matches!(playback, Playback::WholeFile))
            .and_then(|s| s.envelope.clone());
        let src = matrix.map_or(2, |m| m.source_channels.clamp(1, MAX_SOURCE_CHANNELS));
        let to = self.dest(route.0, bus);
        let route = (self.sound_output(route.0, to.bus), route.1);
        if self.is_elsewhere(route.0) {
            return Err(anyhow!(
                "its sound output plays on other computers of the show network"
            ));
        }
        let device = self
            .device_for(route.0)
            .ok_or_else(|| anyhow!("no audio output device"))?;
        if !device.open {
            return Err(anyhow!(
                "{}",
                device.error.as_deref().unwrap_or("no audio output device")
            ));
        }
        let matrixed = matrix.is_some_and(|m| m.source_channels > 2 || m.crop);
        let sr = device.sample_rate;
        // Effects work on a stereo pair: they run on one, and not on a wider file.
        let (chain, fx) = build_chain(if src <= 2 { sound } else { &[] }, sr);
        // One decoder: the file from where `input` says, as far as `limit` says.
        let command = Arc::new({
            let (ff, path) = (ff.clone(), path.to_path_buf());
            move |input: Vec<String>, limit: Vec<String>| {
                let mut cmd = ff.command();
                cmd.args(input);
                cmd.arg("-i").arg(&path);
                cmd.args(limit);
                let mut filters = Vec::new();
                if matrixed {
                    // The file's own channels as they are, not mixed to a layout.
                    filters.push(format!(
                        "pan={src}c|{}",
                        (0..src)
                            .map(|c| format!("c{c}=c{c}"))
                            .collect::<Vec<_>>()
                            .join("|")
                    ));
                }
                if (rate - 1.0).abs() > 1e-9 {
                    filters.push(super::playback::atempo_filter(rate));
                }
                if !filters.is_empty() {
                    cmd.args(["-af", &filters.join(",")]);
                }
                cmd.args([
                    "-map",
                    "0:a:0",
                    "-vn",
                    "-sn",
                    "-dn",
                    "-ac",
                    &src.to_string(),
                    "-ar",
                    &sr.to_string(),
                    "-f",
                    "f32le",
                    "pipe:1",
                ]);
                cmd
            }
        });
        let make = {
            let command = command.clone();
            // The first pass of a jump into a loop starts part way in.
            let calls = std::sync::atomic::AtomicUsize::new(0);
            move || {
                let first = calls.fetch_add(1, Ordering::Relaxed) == 0;
                if first {
                    command(
                        playback.first_input_args(start),
                        playback.first_limit_args_at(rate),
                    )
                } else {
                    command(playback.input_args(start), playback.limit_args_at(rate))
                }
            }
        };
        let children = Children::new();
        let error = Arc::new(Mutex::new(None));
        let release = play_on.map(|_| Arc::new(AtomicBool::new(false)));
        // FFmpeg is started by the reader thread, not here: starting a process
        // can take seconds on a busy Mac, and this runs on the main loop.
        let build_feed = {
            let (children, error) = (children.clone(), error.clone());
            let passes = playback.passes();
            let release = release.clone();
            let command = command.clone();
            move || -> Result<PassFeed> {
                let mut feed = PassFeed::start(&children, passes, &error, make)?;
                if let (Some(PlayOn { from, .. }), Some(release)) = (play_on, &release) {
                    // Released, the loop plays on past its out point to the end of the file.
                    feed = feed.with_tail(
                        move || {
                            command(
                                Playback::Once { duration: None }.input_args(from),
                                Vec::new(),
                            )
                        },
                        release.clone(),
                    );
                }
                Ok(feed)
            }
        };
        // Along a course of slices: one decoder from a place in the file on,
        // read through the slices that follow it there.
        let build_course = sliced.and_then(|sl| {
            let course = sl.course?;
            let (children, error) = (children.clone(), error.clone());
            let command = command.clone();
            let per_sec = sr as f64 / rate;
            let envelope = sl.envelope.clone();
            let goes_round = course.plan.slices.iter().any(|s| s.plays != Some(1));
            let make = move || {
                CourseFeed::start(&children, &error, course, sl.from, per_sec, move |from| {
                    command(super::slices::seek_args(from), Vec::new())
                })
            };
            Some((make, envelope, goes_round))
        });
        let error_t = error.clone();
        // A loop that can be released is not read far ahead, so that a release
        // takes effect near the end of the pass that is playing; nor is a
        // course whose slices go round (`slices::DEVAMP_MARGIN`).
        let throttle = play_on.is_some() || build_course.as_ref().is_some_and(|c| c.2);
        // Looping passes are cut or padded to an exact length, so repeats
        // don't drift and stay locked to the video's frame count.
        let samples = |l: f64| (l / rate * sr as f64).round().max(1.0) as u64;
        let per_pass = playback.pass_len().map(samples);
        let first_pass = playback.first_pass_len().map(samples);

        let shared = Arc::new(self.voice_shared(&to));
        shared.gain_bits.store(gain.to_bits(), Ordering::Relaxed);
        shared.paused.store(true, Ordering::Relaxed);
        if let Some(m) = matrix {
            for (i, p) in m.points.iter().take(MAX_FADEABLE).enumerate() {
                shared.xp_target.0[i].store(p.2.to_bits(), Ordering::Relaxed);
                shared.xp_now.0[i].store(p.2.to_bits(), Ordering::Relaxed);
                shared.xp_rate.0[i].store(f32::INFINITY.to_bits(), Ordering::Relaxed);
            }
        }
        let (mut producer, consumer) = rtrb::RingBuffer::new(queue_frames(sr, src) * src);

        let shared2 = shared.clone();
        std::thread::Builder::new()
            .name("audio-reader".into())
            .spawn(move || {
                // A panic in here ends the cue with a reason, rather than
                // leaving it waiting for sound that will never come.
                let (said, over) = (error_t.clone(), shared2.clone());
                let _said = crate::crash::OnPanic(move || {
                    *said.lock() = Some(READER_PANICKED.into());
                    over.eof.store(true, Ordering::Release);
                });
                let mut course = None;
                let mut feed = None;
                let built = match build_course {
                    Some((make, envelope, _)) => make().map(|f| course = Some((f, envelope))),
                    None => build_feed().map(|f| feed = Some(f)),
                };
                if let Err(e) = built {
                    *error_t.lock() = Some(format!("{e:#}"));
                    shared2.eof.store(true, Ordering::Release);
                    return;
                }
                // Queue one frame; false if the voice was stopped meanwhile.
                let mut push = |frame: &[f32]| -> bool {
                    if throttle {
                        let ahead = |s: &VoiceShared| {
                            let played = s.played_frames.load(Ordering::Relaxed);
                            let lead = s.lead_total.load(Ordering::Relaxed);
                            s.received_frames
                                .load(Ordering::Relaxed)
                                .saturating_sub(played.saturating_sub(lead))
                        };
                        while ahead(&shared2) > RELEASE_LOOKAHEAD * sr as u64 / 10 {
                            if shared2.stopped.load(Ordering::Relaxed) {
                                return false;
                            }
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                    for v in frame {
                        let v = *v;
                        while producer.push(v).is_err() {
                            if shared2.stopped.load(Ordering::Relaxed) {
                                return false;
                            }
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                    shared2.received_frames.fetch_add(1, Ordering::Relaxed);
                    true
                };
                // With a keyframed speed what is decoded (loops and all, at its
                // own speed) is stretched along the plan, keeping the pitch.
                let mut stretch = speed.map(|plan| (Stretcher::new(src, sr, plan), Vec::new(), 0));
                let mut bytes = vec![0u8; 16 * 1024];
                let mut carry: Vec<u8> = Vec::with_capacity(4 * src);
                let frame_bytes = 4 * src;
                let silence = [0.0f32; MAX_SOURCE_CHANNELS];
                let mut samples_in = [0.0f32; MAX_SOURCE_CHANNELS];
                let mut first = true;
                if let Some((mut feed, envelope)) = course {
                    if let Err(e) =
                        read_course(&mut feed, envelope.as_ref(), src, &mut |frame: &[f32]| {
                            emit(&mut push, &mut stretch, frame, src)
                        })
                    {
                        *error_t.lock() = Some(e);
                    }
                    if let Some((st, out, _)) = &mut stretch {
                        st.finish();
                        out.clear();
                        st.pull(out);
                        for f in out.chunks_exact(src) {
                            if !push(f) {
                                break;
                            }
                        }
                    }
                    shared2.eof.store(true, Ordering::Release);
                    return;
                }
                let Some(mut feed) = feed else { return };
                'outer: loop {
                    let mut n: u64 = 0; // stereo frames queued this pass
                    // Where in the file this pass begins (for the envelope).
                    let pass_from = if feed.in_tail() {
                        play_on.map_or(start, |p| p.from)
                    } else if first {
                        playback.first_file_from(start)
                    } else {
                        start
                    };
                    // The first pass of a jump into a loop is short.
                    let limit = if feed.in_tail() {
                        None
                    } else if first {
                        first_pass
                    } else {
                        per_pass
                    };
                    first = false;
                    carry.clear();
                    'pass: loop {
                        let read = match feed.stdout().read(&mut bytes) {
                            Ok(0) | Err(_) => break,
                            Ok(read) => read,
                        };
                        carry.extend_from_slice(&bytes[..read]);
                        let whole = carry.len() / frame_bytes * frame_bytes; // whole frames
                        for frame in carry[..whole].chunks_exact(frame_bytes) {
                            if limit.is_some_and(|p| n >= p) {
                                break 'pass;
                            }
                            if limit.is_some_and(|p| n * 2 >= p) {
                                feed.prefetch();
                            }
                            for (k, b) in frame.as_chunks::<4>().0.iter().enumerate() {
                                samples_in[k] = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                            }
                            if let Some(env) = &plain_envelope {
                                let g = env.gain(pass_from + n as f64 * rate / sr as f64);
                                for v in &mut samples_in[..src] {
                                    *v *= g;
                                }
                            }
                            if !emit(&mut push, &mut stretch, &samples_in[..src], src) {
                                break 'outer;
                            }
                            n += 1;
                        }
                        carry.drain(..whole);
                    }
                    let decoded = n;
                    if let Some(p) = limit {
                        while n < p {
                            if !emit(&mut push, &mut stretch, &silence[..src], src) {
                                break 'outer;
                            }
                            n += 1;
                        }
                    }
                    // A pass that decodes nothing is an error, not a reason to retry forever.
                    if decoded == 0 || !feed.advance() {
                        break;
                    }
                    if feed.in_tail() && shared2.tail_from.load(Ordering::Relaxed) == 0 {
                        let at = shared2.received_frames.load(Ordering::Relaxed);
                        shared2.tail_from.store(at + 1, Ordering::Relaxed);
                    }
                }
                if let Some((st, out, _)) = &mut stretch {
                    // The last of it, now that there is no more input.
                    st.finish();
                    out.clear();
                    st.pull(out);
                    for f in out.chunks_exact(src) {
                        if !push(f) {
                            break;
                        }
                    }
                }
                shared2.eof.store(true, Ordering::Release);
            })?;

        let _ = device.voices_tx.send(MixVoice {
            shared: shared.clone(),
            consumer,
            gain,
            first_channel: route.1 as usize,
            fx: chain.zip(fx.clone()),
            src,
            matrix: matrix.map(|m| m.points.clone()).unwrap_or_default(),
            sr: sr as f32,
            maker: None,
            to,
            pan: PanNow::default(),
        });
        Ok(Voice {
            shared,
            children,
            sample_rate: sr,
            error,
            lost: device.lost.clone(),
            _input: None,
            fx,
            release,
            tail_len: play_on.map_or(0.0, |p| p.len),
            matrix_keys: matrix.map(|m| m.keys.clone()).unwrap_or_default(),
        })
    }

    /// Play what an input device hears, from its channel `first_in` (and the
    /// next, or the same again if it has no more), as a voice: Dante Virtual
    /// Soundcard, a mixer's USB interface, a line input. Starts paused.
    pub fn spawn_input_voice(
        &self,
        input: Option<&str>,
        first_in: u16,
        gain: f32,
        route: (Option<AudioOutputId>, u16),
        sound: &[EffectKind],
        bus: Option<BusId>,
    ) -> Result<Voice> {
        let to = self.dest(route.0, bus);
        let route = (self.sound_output(route.0, to.bus), route.1);
        if self.is_elsewhere(route.0) {
            return Err(anyhow!(
                "its sound output plays on other computers of the show network"
            ));
        }
        let device = self
            .device_for(route.0)
            .ok_or_else(|| anyhow!("no audio output device"))?;
        if !device.open {
            return Err(anyhow!(
                "{}",
                device.error.as_deref().unwrap_or("no audio output device")
            ));
        }
        let out_sr = device.sample_rate;
        let (chain, fx) = build_chain(sound, out_sr);
        let source = find_input_device(input)?;
        let supported = pick_input_config(&source)?;
        let format = supported.sample_format();
        let config = supported.config();
        let shared = Arc::new(self.voice_shared(&to));
        shared.gain_bits.store(gain.to_bits(), Ordering::Relaxed);
        shared.paused.store(true, Ordering::Relaxed);
        // A fifth of a second is the most that waits to be played: if the
        // input's clock runs faster than the output's, the extra is dropped
        // rather than becoming ever more delay.
        let (producer, consumer) = rtrb::RingBuffer::new(out_sr as usize * 2 / 5);
        let error = Arc::new(Mutex::new(None));
        let feed = InputFeed {
            convert: InputConverter::new(first_in as usize, config.sample_rate, out_sr),
            channels: config.channels as usize,
            producer,
            shared: shared.clone(),
        };
        let stream = match format {
            cpal::SampleFormat::F32 => build_input::<f32>(&source, config, feed, &error)?,
            cpal::SampleFormat::I16 => build_input::<i16>(&source, config, feed, &error)?,
            cpal::SampleFormat::U16 => build_input::<u16>(&source, config, feed, &error)?,
            cpal::SampleFormat::I32 => build_input::<i32>(&source, config, feed, &error)?,
            other => return Err(anyhow!("unsupported sample format {other:?}")),
        };
        stream.play()?;
        let _ = device.voices_tx.send(MixVoice {
            shared: shared.clone(),
            consumer,
            gain,
            first_channel: route.1 as usize,
            fx: chain.zip(fx.clone()),
            src: 2,
            matrix: Vec::new(),
            sr: out_sr as f32,
            maker: None,
            to,
            pan: PanNow::default(),
        });
        Ok(Voice {
            shared,
            children: Children::new(),
            sample_rate: out_sr,
            error,
            lost: device.lost.clone(),
            _input: Some(stream),
            fx,
            release: None,
            tail_len: 0.0,
            matrix_keys: Vec::new(),
        })
    }
}

impl AudioOut {
    /// A voice whose sound `generator` makes as it plays, one channel of it on
    /// channel `route.1` of `route.0`'s device alone, at `gain`: LTC from a
    /// timecode cue. Starts paused; paused, nothing is made, so it carries on
    /// from where it was.
    pub fn spawn_generated_voice(
        &self,
        generator: Box<dyn Generate>,
        gain: f32,
        route: (Option<AudioOutputId>, u16),
    ) -> Result<Voice> {
        // LTC reaches the wire as it was made: no bus, no processing.
        let to = Dest {
            direct: true,
            ..Dest::default()
        };
        self.spawn_made(generator, gain, route, to)
    }

    /// A made voice (as `spawn_generated_voice`) sent to `bus`, or to its
    /// output's processing: a test's tone through the mixer.
    #[cfg(test)]
    pub fn spawn_made_voice(
        &self,
        generator: Box<dyn Generate>,
        gain: f32,
        route: (Option<AudioOutputId>, u16),
        bus: Option<BusId>,
    ) -> Result<Voice> {
        let to = self.dest(route.0, bus);
        let route = (self.sound_output(route.0, to.bus), route.1);
        self.spawn_made(generator, gain, route, to)
    }

    fn spawn_made(
        &self,
        generator: Box<dyn Generate>,
        gain: f32,
        route: (Option<AudioOutputId>, u16),
        to: Dest,
    ) -> Result<Voice> {
        if self.is_elsewhere(route.0) {
            return Err(anyhow!(
                "its sound output plays on other computers of the show network"
            ));
        }
        let device = self
            .device_for(route.0)
            .ok_or_else(|| anyhow!("no audio output device"))?;
        if !device.open {
            return Err(anyhow!(
                "{}",
                device.error.as_deref().unwrap_or("no audio output device")
            ));
        }
        if to.bus.is_none() && route.1 >= device.channels {
            return Err(anyhow!(
                "{} has {} channels; channel {} was chosen",
                device.name,
                device.channels,
                route.1 + 1
            ));
        }
        let shared = Arc::new(self.voice_shared(&to));
        shared.gain_bits.store(gain.to_bits(), Ordering::Relaxed);
        shared.paused.store(true, Ordering::Relaxed);
        // One crosspoint: its one channel to the device channel, at unity.
        shared.xp_target.0[0].store(1.0f32.to_bits(), Ordering::Relaxed);
        shared.xp_now.0[0].store(1.0f32.to_bits(), Ordering::Relaxed);
        shared.xp_rate.0[0].store(f32::INFINITY.to_bits(), Ordering::Relaxed);
        let (producer, consumer) =
            rtrb::RingBuffer::new(GENERATED_QUEUE.max(device.sample_rate as usize));
        let _ = device.voices_tx.send(MixVoice {
            shared: shared.clone(),
            consumer,
            gain,
            first_channel: usize::from(route.1),
            fx: None,
            src: 1,
            matrix: vec![(0, usize::from(route.1), 1.0)],
            sr: device.sample_rate as f32,
            maker: Some((generator, producer)),
            to,
            pan: PanNow::default(),
        });
        Ok(Voice {
            shared,
            children: Children::new(),
            sample_rate: device.sample_rate,
            error: Arc::new(Mutex::new(None)),
            lost: device.lost.clone(),
            _input: None,
            fx: None,
            release: None,
            tail_len: 0.0,
            matrix_keys: vec![(0, route.1)],
        })
    }

    /// The sample rate of the device `output` plays on (None: the default).
    pub fn sample_rate(&self, output: Option<AudioOutputId>) -> Option<u32> {
        self.device_for(output)
            .filter(|d| d.open)
            .map(|d| d.sample_rate)
    }
}

/// A live source's sound waits to be played at most this long (seconds):
/// past it, what comes in is dropped (`LiveIn`) until the wait is down to
/// `LIVE_LOW`. A source whose clock runs faster than the sound card's so
/// keeps its place against its picture instead of falling ever further
/// behind; one that runs slower leaves gaps of silence.
pub const LIVE_HIGH: f64 = 0.12;
/// Where dropping stops (seconds waiting).
pub const LIVE_LOW: f64 = 0.04;

/// The marks (frames waiting) a live source's sound is kept between, at
/// `rate`, for a sound card that asks for `buffer` frames at a time (0: not
/// known yet): `LIVE_HIGH` and `LIVE_LOW`, but the low mark at least two of
/// the card's buffers and the high at least two more, so a card with large
/// buffers is never starved by the dropping.
pub fn live_marks(rate: u32, buffer: u32) -> (usize, usize) {
    let per_sec = f64::from(rate);
    let buffer = buffer as usize;
    let low = ((LIVE_LOW * per_sec) as usize).max(2 * buffer);
    let high = ((LIVE_HIGH * per_sec) as usize).max(low + 2 * buffer);
    (high, low)
}

/// The feeding end of a live source's voice (`AudioOut::spawn_live_voice`):
/// stereo frames at the sound card's rate, queued to be played. Nothing it
/// does blocks: a frame that would make the wait longer than `LIVE_HIGH` is
/// dropped (and so on down to `LIVE_LOW`), and while the voice is paused (a
/// camera opened ahead of GO, a paused show) everything is dropped, so GO
/// plays what comes in from then on, not what came in before.
pub struct LiveIn {
    producer: rtrb::Producer<f32>,
    shared: Arc<VoiceShared>,
    capacity: usize,
    high: usize,
    low: usize,
    dropping: bool,
    dropped: Arc<AtomicU64>,
}

impl LiveIn {
    /// Queue one stereo frame (or drop it, as above).
    pub fn push(&mut self, l: f32, r: f32) {
        if self.shared.paused.load(Ordering::Relaxed) || self.shared.stopped.load(Ordering::Relaxed)
        {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let waiting = (self.capacity - self.producer.slots()) / 2;
        if self.dropping && waiting <= self.low {
            self.dropping = false;
        }
        if !self.dropping && waiting >= self.high {
            self.dropping = true;
        }
        if self.dropping || self.producer.slots() < 2 {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let _ = self.producer.push(l);
        let _ = self.producer.push(r);
        self.shared.received_frames.fetch_add(1, Ordering::Relaxed);
    }
    #[cfg(test)]
    /// Frames waiting to be played.
    pub fn waiting(&self) -> usize {
        (self.capacity - self.producer.slots()) / 2
    }
    #[cfg(test)]
    /// Frames dropped so far (paused, or the wait too long).
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
    /// The voice is gone: nothing more will be played.
    pub fn is_stopped(&self) -> bool {
        self.shared.stopped.load(Ordering::Relaxed)
    }
    /// Nothing more will come (the source closed): the voice ends once what
    /// is queued has been played.
    pub fn end(&self) {
        self.shared.eof.store(true, Ordering::Release);
    }
}

impl AudioOut {
    /// A voice for a live source's sound (a camera's or an NDI source's),
    /// fed by whoever holds the `LiveIn` (`media::live_sound`): stereo at the
    /// rate the result gives (the output's), routed to `route` or through
    /// `matrix` (two source channels), with the cue's sound effects. Starts
    /// paused.
    pub fn spawn_live_voice(
        &self,
        gain: f32,
        route: (Option<AudioOutputId>, u16),
        sound: &[EffectKind],
        matrix: Option<&Matrix>,
        bus: Option<BusId>,
    ) -> Result<(Voice, LiveIn, u32)> {
        let to = self.dest(route.0, bus);
        let route = (self.sound_output(route.0, to.bus), route.1);
        if self.is_elsewhere(route.0) {
            return Err(anyhow!(
                "its sound output plays on other computers of the show network"
            ));
        }
        let device = self
            .device_for(route.0)
            .ok_or_else(|| anyhow!("no audio output device"))?;
        if !device.open {
            return Err(anyhow!(
                "{}",
                device.error.as_deref().unwrap_or("no audio output device")
            ));
        }
        let sr = device.sample_rate;
        let (chain, fx) = build_chain(sound, sr);
        let shared = Arc::new(self.voice_shared(&to));
        shared.gain_bits.store(gain.to_bits(), Ordering::Relaxed);
        shared.paused.store(true, Ordering::Relaxed);
        let points: Vec<(usize, usize, f32)> = matrix
            .map(|m| {
                m.points
                    .iter()
                    .filter(|p| p.0 < 2)
                    .copied()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let keys: Vec<(u8, u16)> = matrix
            .map(|m| {
                m.keys
                    .iter()
                    .zip(&m.points)
                    .filter(|(_, p)| p.0 < 2)
                    .map(|(k, _)| *k)
                    .collect()
            })
            .unwrap_or_default();
        for (i, p) in points.iter().take(MAX_FADEABLE).enumerate() {
            shared.xp_target.0[i].store(p.2.to_bits(), Ordering::Relaxed);
            shared.xp_now.0[i].store(p.2.to_bits(), Ordering::Relaxed);
            shared.xp_rate.0[i].store(f32::INFINITY.to_bits(), Ordering::Relaxed);
        }
        shared.live.store(true, Ordering::Relaxed);
        let (high, low) = live_marks(sr, device.stats.frames.load(Ordering::Relaxed));
        // Room for a little over the most that is let wait.
        let capacity = 2 * (high + sr as usize / 50);
        let (producer, consumer) = rtrb::RingBuffer::new(capacity);
        let _ = device.voices_tx.send(MixVoice {
            shared: shared.clone(),
            consumer,
            gain,
            first_channel: route.1 as usize,
            fx: chain.zip(fx.clone()),
            src: 2,
            matrix: points,
            sr: sr as f32,
            maker: None,
            to,
            pan: PanNow::default(),
        });
        let live = LiveIn {
            producer,
            shared: shared.clone(),
            capacity,
            high,
            low,
            dropping: false,
            dropped: Arc::new(AtomicU64::new(0)),
        };
        let voice = Voice {
            shared,
            children: Children::new(),
            sample_rate: sr,
            error: Arc::new(Mutex::new(None)),
            lost: device.lost.clone(),
            _input: None,
            fx,
            release: None,
            tail_len: 0.0,
            matrix_keys: keys,
        };
        Ok((voice, live, sr))
    }
}

impl Voice {
    /// Feed `live` from an input device of this computer (`input` by name;
    /// None is the system's default), its channel `first_in` and the next,
    /// resampled to the voice's rate: a camera whose sound comes in on a
    /// sound card of its own (a USB capture device's, a webcam's microphone).
    /// The input closes with the voice.
    pub fn take_input(&mut self, input: Option<&str>, first_in: u16, live: LiveIn) -> Result<()> {
        let source = find_input_device(input)?;
        let supported = pick_input_config(&source)?;
        let format = supported.sample_format();
        let config = supported.config();
        let feed = LiveInputFeed {
            convert: InputConverter::new(first_in as usize, config.sample_rate, self.sample_rate),
            channels: config.channels as usize,
            live,
        };
        let stream = match format {
            cpal::SampleFormat::F32 => build_live_input::<f32>(&source, config, feed, &self.error)?,
            cpal::SampleFormat::I16 => build_live_input::<i16>(&source, config, feed, &self.error)?,
            cpal::SampleFormat::U16 => build_live_input::<u16>(&source, config, feed, &self.error)?,
            cpal::SampleFormat::I32 => build_live_input::<i32>(&source, config, feed, &self.error)?,
            other => return Err(anyhow!("unsupported sample format {other:?}")),
        };
        stream.play()?;
        self._input = Some(stream);
        Ok(())
    }
}

/// What a camera's sound input's callback needs.
struct LiveInputFeed {
    convert: InputConverter,
    channels: usize,
    live: LiveIn,
}

fn build_live_input<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut feed: LiveInputFeed,
    error: &Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let error = error.clone();
    let mut frame: Vec<f32> = Vec::with_capacity(feed.channels);
    let stream = device.build_input_stream::<T, _, _>(
        config,
        move |data: &[T], _| {
            let channels = feed.channels.max(1);
            for chunk in data.chunks_exact(channels) {
                frame.clear();
                frame.extend(
                    chunk
                        .iter()
                        .map(|&s| <f32 as FromSample<T>>::from_sample_(s)),
                );
                let live = &mut feed.live;
                feed.convert.feed(&frame, &mut |f| live.push(f[0], f[1]));
            }
        },
        move |e| {
            log::error!("camera sound input error: {e}");
            if ends_stream(e.kind()) {
                // The picture plays on without its sound.
                *error.lock() = Some(format!("Its sound input was lost: {e}"));
            }
        },
        None,
    )?;
    Ok(stream)
}

/// Turns an input device's interleaved frames into stereo at the output's
/// rate: the channel chosen and the next (or the same again, for the last),
/// resampled linearly if the two rates differ.
struct InputConverter {
    first: usize,
    /// Input frames per output frame.
    step: f64,
    prev: [f32; 2],
    /// Input frames seen.
    seen: u64,
    /// Where the next output frame lies, in input frames from the first.
    pos: f64,
}

impl InputConverter {
    fn new(first: usize, in_rate: u32, out_rate: u32) -> InputConverter {
        InputConverter {
            first,
            step: f64::from(in_rate.max(1)) / f64::from(out_rate.max(1)),
            prev: [0.0; 2],
            seen: 0,
            pos: 0.0,
        }
    }

    /// One input frame in; the output frames that now lie before it (none to
    /// a few) to `out`.
    fn feed(&mut self, frame: &[f32], out: &mut impl FnMut([f32; 2])) {
        let l = frame.get(self.first).copied().unwrap_or(0.0);
        let r = frame.get(self.first + 1).copied().unwrap_or(l);
        let cur = [l, r];
        if self.seen == 0 {
            out(cur);
            self.pos = self.step;
        } else {
            let base = (self.seen - 1) as f64;
            while self.pos <= self.seen as f64 {
                let t = (self.pos - base) as f32;
                out([
                    self.prev[0] + (cur[0] - self.prev[0]) * t,
                    self.prev[1] + (cur[1] - self.prev[1]) * t,
                ]);
                self.pos += self.step;
            }
        }
        self.seen += 1;
        self.prev = cur;
    }
}

/// What the input callback needs.
struct InputFeed {
    convert: InputConverter,
    channels: usize,
    producer: rtrb::Producer<f32>,
    shared: Arc<VoiceShared>,
}

fn build_input<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut feed: InputFeed,
    error: &Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let (shared, error) = (feed.shared.clone(), error.clone());
    let mut frame: Vec<f32> = Vec::with_capacity(feed.channels);
    let stream = device.build_input_stream::<T, _, _>(
        config,
        move |data: &[T], _| {
            let channels = feed.channels.max(1);
            for chunk in data.chunks_exact(channels) {
                frame.clear();
                frame.extend(
                    chunk
                        .iter()
                        .map(|&s| <f32 as FromSample<T>>::from_sample_(s)),
                );
                let producer = &mut feed.producer;
                let received = &feed.shared.received_frames;
                feed.convert.feed(&frame, &mut |f| {
                    // Full (the output is slower, or paused): drop it.
                    if producer.slots() >= 2 {
                        let _ = producer.push(f[0]);
                        let _ = producer.push(f[1]);
                        received.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
        },
        move |e| {
            log::error!("audio input error: {e}");
            if ends_stream(e.kind()) {
                *error.lock() = Some(format!("The audio input was lost: {e}"));
                // Nothing more will come: the cue is over.
                shared.eof.store(true, Ordering::Release);
            }
        },
        None,
    )?;
    Ok(stream)
}

/// Handle to a playing voice. Dropping it stops playback and kills ffmpeg.
pub struct Voice {
    shared: Arc<VoiceShared>,
    children: Children,
    sample_rate: u32,
    error: Arc<Mutex<Option<String>>>,
    /// Whether the device it plays on has gone.
    lost: Arc<Lost>,
    /// For live sound: the input stream that feeds it, closed with the voice.
    _input: Option<cpal::Stream>,
    /// The numbers of its sound effects, if it has any.
    fx: Option<Arc<FxShared>>,
    /// For a loop that plays on when released: set to release it.
    release: Option<Arc<AtomicBool>>,
    /// How long the part after the loop lasts, in the cue's time.
    tail_len: f64,
    /// The crosspoints of its matrix, in the order the mixer has them.
    matrix_keys: Vec<(u8, u16)>,
}

/// See `Voice::fade_crosspoint`.
fn fade_crosspoint(
    shared: &VoiceShared,
    keys: &[(u8, u16)],
    key: (u8, u16),
    db: f32,
    over: f64,
) -> bool {
    let Some(i) = keys
        .iter()
        .position(|k| *k == key)
        .filter(|i| *i < MAX_FADEABLE)
    else {
        return false;
    };
    let target = crate::show::db_to_gain(db);
    let now = f32::from_bits(shared.xp_now.0[i].load(Ordering::Relaxed));
    let rate = if over.is_finite() && over > 0.0 {
        (target - now).abs() / over as f32
    } else {
        f32::INFINITY
    };
    shared.xp_rate.0[i].store(rate.to_bits(), Ordering::Relaxed);
    shared.xp_target.0[i].store(target.to_bits(), Ordering::Relaxed);
    true
}

/// What a loop plays on to when it is released: the part of the file from
/// `from` (seconds into the file) to its end, `len` seconds of the cue's time.
#[derive(Clone, Copy, Debug)]
pub struct PlayOn {
    pub from: f64,
    pub len: f64,
}

/// How far ahead, in tenths of a second, a loop that can be released is read.
pub const RELEASE_LOOKAHEAD: u64 = 8;

/// A voice played along a course of slices (`media::slices`) from course
/// time `from` (a seek), and with the cue's level envelope; without a course,
/// played as before slices, with the envelope.
pub struct Sliced {
    pub course: Option<Arc<super::slices::Course>>,
    pub from: f64,
    pub envelope: Option<super::slices::Envelope>,
}

/// The chain for `sound` and the numbers it shares with the engine, or
/// nothing if there are no sound effects.
fn build_chain(sound: &[EffectKind], rate: u32) -> (Option<AudioChain>, Option<Arc<FxShared>>) {
    let chain = AudioChain::new(sound, rate);
    if chain.is_empty() {
        return (None, None);
    }
    let shared = Arc::new(FxShared::new(sound.iter().filter(|k| k.is_sound()).count()));
    (Some(chain), Some(shared))
}

impl Voice {
    /// Set the sound effects to what `effects` say `t` seconds into the cue.
    /// The effects are those the voice was made with (in the same order);
    /// they can be switched on and off and their numbers changed, but not
    /// added to or taken away, while it plays.
    pub fn set_effects(&self, effects: &[Effect], t: f64) {
        let Some(shared) = &self.fx else { return };
        let sound: Vec<&Effect> = effects.iter().filter(|e| e.kind.is_sound()).collect();
        if sound.len() != shared.len() {
            return;
        }
        for (i, e) in sound.iter().enumerate() {
            shared.set(i, e.enabled, e.values(t));
        }
    }

    pub fn set_gain(&self, gain: f32) {
        self.shared
            .gain_bits
            .store(gain.to_bits(), Ordering::Relaxed);
    }
    pub fn set_paused(&self, paused: bool) {
        // A live sound held back would be played late when it goes on.
        if paused && self.shared.live.load(Ordering::Relaxed) {
            self.shared.flush.store(true, Ordering::Relaxed);
        }
        // (For the tests: the gain it had when it was first let go, which a
        // device callback could mix at once.)
        #[cfg(test)]
        if !paused && !self.shared.gain_recorded.swap(true, Ordering::Relaxed) {
            self.shared.gain_at_start.store(
                self.shared.gain_bits.load(Ordering::Relaxed),
                Ordering::Relaxed,
            );
        }
        self.shared.paused.store(paused, Ordering::Relaxed);
    }
    /// The gain it had when it was first let go (`set_paused(false)`), for
    /// the tests; None before.
    #[cfg(test)]
    pub fn gain_at_start(&self) -> Option<f32> {
        self.shared
            .gain_recorded
            .load(Ordering::Relaxed)
            .then(|| f32::from_bits(self.shared.gain_at_start.load(Ordering::Relaxed)))
    }
    /// Hold the sound back by `secs`: the voice plays that much silence first.
    /// Call before the voice is first unpaused.
    /// Let a loop that plays on go on from its out point at the end of the
    /// pass; false if this voice is not one.
    pub fn release(&self) -> bool {
        match &self.release {
            Some(r) => {
                r.store(true, Ordering::Release);
                true
            }
            None => false,
        }
    }
    /// How long what follows the loop lasts, in the cue's time.
    pub fn tail_len(&self) -> f64 {
        self.tail_len
    }
    /// Fade crosspoint (`from`, `to`) of the matrix to `db` over `over` seconds
    /// (at once if not above 0). False if the voice has no such crosspoint, or
    /// more of them than can be faded.
    pub fn fade_crosspoint(&self, from: u8, to: u16, db: f32, over: f64) -> bool {
        fade_crosspoint(&self.shared, &self.matrix_keys, (from, to), db, over)
    }
    /// Place it in the room: its sound, summed to one channel, is panned over
    /// the device channels (or a placed bus's) by `gains` (one a channel,
    /// at most `PAN_CHANNELS`; the rest silent), which the mixer glides to
    /// across its next buffer. None: back to its own route.
    pub fn set_pan(&self, gains: Option<&[f32]>) {
        let Some(gains) = gains else {
            self.shared.pan_on.store(false, Ordering::Release);
            return;
        };
        let sh = &self.shared;
        sh.pan_seq.fetch_add(1, Ordering::AcqRel);
        for (c, slot) in sh.pan_target.0.iter().enumerate() {
            let g = gains
                .get(c)
                .copied()
                .filter(|g| g.is_finite())
                .unwrap_or(0.0);
            slot.store(g.to_bits(), Ordering::Release);
        }
        sh.pan_seq.fetch_add(1, Ordering::AcqRel);
        sh.placed_once.store(true, Ordering::Release);
        sh.pan_on.store(true, Ordering::Release);
    }
    /// Which voice it is: no other voice ever has the same.
    pub fn id(&self) -> u64 {
        let s = self.shared.serial.load(Ordering::Relaxed);
        if s != 0 {
            return s;
        }
        let new = VOICE_SERIAL.fetch_add(1, Ordering::Relaxed) + 1;
        match self
            .shared
            .serial
            .compare_exchange(0, new, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => new,
            Err(was) => was,
        }
    }
    /// The bus it is mixed into, as it was when it was made (a cue's bus
    /// edited later doesn't move it: its strip is where its sound goes).
    pub fn bus(&self) -> Option<BusId> {
        match self.shared.bus.load(Ordering::Relaxed) {
            0 => None,
            b => Some(BusId(b - 1)),
        }
    }
    /// Whether it is placed in the room (`set_pan`).
    pub fn is_panned(&self) -> bool {
        self.shared.pan_on.load(Ordering::Relaxed)
    }
    /// Hold the crosspoint fades under way where they are (`hold`), or let them
    /// go on at the rate they had. One atomic flag the mixer reads.
    pub fn hold_crosspoints(&self, hold: bool) {
        self.shared.xp_hold.store(hold, Ordering::Relaxed);
    }
    /// Whether its crosspoints are held.
    pub fn crosspoints_held(&self) -> bool {
        self.shared.xp_hold.load(Ordering::Relaxed)
    }
    /// Whether it has crosspoints a fade can move.
    pub fn has_crosspoints(&self) -> bool {
        !self.matrix_keys.is_empty()
    }
    /// Where crosspoint `i` (in the matrix's order) is now, as a gain.
    #[cfg(test)]
    pub fn crosspoint_now(&self, i: usize) -> f32 {
        f32::from_bits(self.shared.xp_now.0[i].load(Ordering::Relaxed))
    }

    /// Whether `release` has been called.
    pub fn released(&self) -> bool {
        self.release
            .as_ref()
            .is_some_and(|r| r.load(Ordering::Acquire))
    }
    /// Seconds of the sound at which the released loop goes on past its out
    /// point, once that is settled (the reader's own position, a little ahead
    /// of what is heard).
    pub fn tail_begins(&self) -> Option<f64> {
        match self.shared.tail_from.load(Ordering::Relaxed) {
            0 => None,
            n => Some((n - 1) as f64 / self.sample_rate as f64),
        }
    }
    pub fn set_lead(&self, secs: f64) {
        let frames = (secs.max(0.0) * self.sample_rate as f64).round() as u64;
        self.shared.lead_total.store(frames, Ordering::Relaxed);
        self.shared.lead_left.store(frames, Ordering::Relaxed);
    }
    /// Seconds of the sound itself sent to the device (not the lead). This is
    /// the clock for the cue's own time.
    pub fn clock(&self) -> f64 {
        let played = self.shared.played_frames.load(Ordering::Relaxed);
        let lead = self.shared.lead_total.load(Ordering::Relaxed);
        played.saturating_sub(lead) as f64 / self.sample_rate as f64
    }
    /// Keep the sound to a shared clock: `at` is how far into the voice (its
    /// lead included) the clock says it is. A voice more than `SOUND_SLACK`
    /// behind (its decoder or its device started it late, or the device missed
    /// buffers) passes over the difference, once; ahead, it goes on (a sound is
    /// never held back, and a device fills its buffer a little ahead of what is
    /// heard). Returns how far behind it was when it skipped (seconds).
    pub fn keep_to(&self, at: f64) -> Option<f64> {
        let behind = at - self.reached();
        if behind.is_nan() || behind <= SOUND_SLACK {
            return None;
        }
        let frames = (behind * self.sample_rate as f64).round() as u64;
        self.shared.skip_left.fetch_add(frames, Ordering::Relaxed);
        Some(behind)
    }
    /// Seconds sent to the device, the lead and what it is still to pass over
    /// (`keep_to`) included: where the voice is, or is about to be.
    pub fn reached(&self) -> f64 {
        let played = self.shared.played_frames.load(Ordering::Relaxed);
        let skip = self.shared.skip_left.load(Ordering::Relaxed);
        (played + skip) as f64 / self.sample_rate as f64
    }
    /// Seconds since the voice started, the lead included. A picture that
    /// goes with the sound is paced by this, so it keeps its place however the
    /// two are delayed.
    pub fn clock_with_lead(&self) -> f64 {
        self.shared.played_frames.load(Ordering::Relaxed) as f64 / self.sample_rate as f64
    }
    /// Seconds decoded and not yet played (tests).
    #[cfg(test)]
    pub fn queued_secs(&self) -> f64 {
        let s = &self.shared;
        let played = s.played_frames.load(Ordering::Relaxed);
        let lead = s.lead_total.load(Ordering::Relaxed);
        let ahead = s
            .received_frames
            .load(Ordering::Relaxed)
            .saturating_sub(played.saturating_sub(lead));
        ahead as f64 / f64::from(self.sample_rate.max(1))
    }

    /// Some audio has been decoded and is ready to play.
    pub fn ready(&self) -> bool {
        self.shared.received_frames.load(Ordering::Relaxed) > 0 || self.finished()
    }
    pub fn finished(&self) -> bool {
        self.shared.drained.load(Ordering::Acquire)
            || (self.shared.eof.load(Ordering::Acquire)
                && self.shared.received_frames.load(Ordering::Relaxed) == 0)
            // Its device is gone, so nothing will ever be played: it is over.
            || self.lost.is_set()
    }

    /// Why the device this plays on was lost, if it was.
    pub fn device_lost(&self) -> Option<String> {
        self.lost.why()
    }
    pub fn error(&self) -> Option<String> {
        self.error.lock().clone()
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
        self.children.close();
    }
}

/// Names of the audio output devices that are connected now.
pub fn output_devices() -> Vec<String> {
    let host = cpal::default_host();
    host.output_devices()
        .map(|devices| {
            devices
                .filter_map(|d| d.description().ok().map(|d| d.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// The name of the system's default audio output, as `output_devices` names
/// it (the audition tells it is the same card as a named one by it).
pub fn default_output_name() -> Option<String> {
    cpal::default_host()
        .default_output_device()?
        .description()
        .ok()
        .map(|d| d.to_string())
}

/// Names of the audio input devices that are connected now.
pub fn input_devices() -> Vec<String> {
    let host = cpal::default_host();
    host.input_devices()
        .map(|devices| {
            devices
                .filter_map(|d| d.description().ok().map(|d| d.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// The input device called `name` (the default input for None).
pub(super) fn find_input_device(name: Option<&str>) -> Result<cpal::Device> {
    let host = cpal::default_host();
    match name {
        None => host
            .default_input_device()
            .ok_or_else(|| anyhow!("no audio input device")),
        Some(n) => host
            .input_devices()?
            .find(|d| d.description().is_ok_and(|d| d.to_string() == n))
            .ok_or_else(|| anyhow!("audio input “{n}” is not connected")),
    }
}

/// The input's default configuration, widened to the most channels it offers
/// at the same sample rate (a Dante interface offers up to 64).
pub(super) fn pick_input_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig> {
    let default = device.default_input_config()?;
    let rate = default.sample_rate();
    let widest = device.supported_input_configs().ok().and_then(|configs| {
        configs
            .filter(|c| c.min_sample_rate() <= rate && rate <= c.max_sample_rate())
            .filter(|c| {
                matches!(
                    c.sample_format(),
                    cpal::SampleFormat::F32
                        | cpal::SampleFormat::I16
                        | cpal::SampleFormat::U16
                        | cpal::SampleFormat::I32
                )
            })
            .max_by_key(|c| c.channels())
            .map(|c| c.with_sample_rate(rate))
    });
    Ok(match widest {
        Some(w) if w.channels() > default.channels() => w,
        _ => default,
    })
}

/// Whether an audio device is a Dante one: Audinate's Dante Virtual
/// Soundcard, or an interface with Dante built in, which shows up under the
/// system's audio as an ordinary device with up to 64 channels, named for
/// Dante. (There is no way to talk to a Dante network from a program other
/// than through such a device.)
pub fn is_dante(device: &str) -> bool {
    device.to_ascii_lowercase().contains("dante")
}

/// The device called `name` (the default device for None).
fn find_device(name: Option<&str>) -> Result<cpal::Device> {
    let host = cpal::default_host();
    match name {
        None => host
            .default_output_device()
            .ok_or_else(|| anyhow!("no default audio output device")),
        Some(n) => host
            .output_devices()?
            .find(|d| d.description().is_ok_and(|d| d.to_string() == n))
            .ok_or_else(|| anyhow!("audio device “{n}” is not connected")),
    }
}

/// The device's default configuration, widened to the most channels it offers
/// at the same sample rate, so a cue can be sent to any of them.
fn pick_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig> {
    let default = device.default_output_config()?;
    let rate = default.sample_rate();
    let widest = device
        .supported_output_configs()
        .ok()
        .into_iter()
        .flatten()
        .filter(|c| c.channels() <= MAX_CHANNELS)
        .filter_map(|c| c.try_with_sample_rate(rate))
        .filter(|c| {
            matches!(
                c.sample_format(),
                cpal::SampleFormat::F32
                    | cpal::SampleFormat::I16
                    | cpal::SampleFormat::U16
                    | cpal::SampleFormat::I32
            )
        })
        .max_by_key(|c| c.channels());
    Ok(match widest {
        Some(w) if w.channels() > default.channels() => w,
        _ => default,
    })
}

/// Output silence from every device while set, without stopping the mixing
/// (the decoding, effects and audio clock cost what they would): Test Mode's
/// "run muted".
static MUTED: AtomicBool = AtomicBool::new(false);

pub fn set_muted(muted: bool) {
    MUTED.store(muted, Ordering::Relaxed);
}

pub fn is_muted() -> bool {
    MUTED.load(Ordering::Relaxed)
}

fn open_stream(
    name: Option<&str>,
    mixer: Mixer,
    lost: Arc<Lost>,
    stats: Arc<Stats>,
    tap: TapSlot,
) -> Result<(cpal::Stream, u32, u16, String)> {
    let device = find_device(name)?;
    let mut device_name = device
        .description()
        .map(|d| d.to_string())
        .unwrap_or_else(|_| "audio device".into());
    // NEWQ_MUTE=1 keeps the audio clock running but outputs silence (for testing).
    let master = if std::env::var_os("NEWQ_MUTE").is_some() {
        device_name.push_str(" (muted)");
        0.0
    } else {
        1.0
    };
    let supported = pick_config(&device)?;
    let format = supported.sample_format();
    let config = supported.config();
    let (sr, channels) = (config.sample_rate, config.channels);
    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(
            &device,
            config,
            mixer,
            master,
            lost,
            stats,
            tap,
            device_name.clone(),
        )?,
        cpal::SampleFormat::I16 => build::<i16>(
            &device,
            config,
            mixer,
            master,
            lost,
            stats,
            tap,
            device_name.clone(),
        )?,
        cpal::SampleFormat::U16 => build::<u16>(
            &device,
            config,
            mixer,
            master,
            lost,
            stats,
            tap,
            device_name.clone(),
        )?,
        cpal::SampleFormat::I32 => build::<i32>(
            &device,
            config,
            mixer,
            master,
            lost,
            stats,
            tap,
            device_name.clone(),
        )?,
        other => return Err(anyhow!("unsupported sample format {other:?}")),
    };
    stream.play()?;
    Ok((stream, sr, channels, device_name))
}

/// What a cue is told when its reader thread panicked.
pub const READER_PANICKED: &str = "its reader stopped unexpectedly (a report was saved)";

#[allow(clippy::too_many_arguments)]
fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut mixer: Mixer,
    master: f32,
    lost: Arc<Lost>,
    stats: Arc<Stats>,
    tap: TapSlot,
    name: String,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let rate = config.sample_rate as f32;
    // The load is the worst of the last second or so: it falls slowly.
    let mut load = LoadMeter::default();
    // Room for a big buffer up front, so the callback never has to ask for more.
    // (A finished voice holds a couple of seconds of buffer; freeing that is
    // not something to do on the audio thread, so the mixer's janitor does it.)
    let mut mix: Vec<f32> = Vec::with_capacity(16_384 * channels);
    let told = stats.clone();
    let sample_rate = config.sample_rate;
    let mut last_call: Option<std::time::Instant> = None;
    let stream = device.build_output_stream::<T, _, _>(
        config,
        move |out: &mut [T], _| {
            let began = std::time::Instant::now();
            let gap = last_call.map(|t| began.duration_since(t));
            last_call = Some(began);
            let channels = channels.max(1);
            let frames = out.len() / channels;
            mix.clear();
            mix.resize(frames * channels, 0.0);
            mixer.mix(&mut mix, frames, channels);
            let master = if is_muted() { 0.0 } else { master };
            for (s, m) in out.iter_mut().zip(&mix) {
                // Something that isn't a number (an effect gone wrong) is silence.
                let v = m * master;
                *s = T::from_sample(if v.is_finite() {
                    v.clamp(-1.0, 1.0)
                } else {
                    0.0
                });
            }
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                tap.push(&mix, channels, master);
                let work = began.elapsed();
                stats.note_buffer(frames, work, gap);
                let used = work.as_secs_f32() / (frames as f32 / rate).max(1e-6);
                stats.load.store(load.note(used), Ordering::Relaxed);
                // Peaks fall by half about every 0.3 s.
                let fall = 0.5f32.powf(frames as f32 / rate / 0.3);
                update_peaks(&stats.peaks, &mix, channels, master, fall);
            }));
        },
        move |e| {
            let (work, gap) = told.recent_worst();
            let frames = told.frames.load(Ordering::Relaxed);
            let period = f64::from(frames) * 1000.0 / f64::from(sample_rate.max(1));
            // The late count first: a look between the two then finds a late one
            // waiting for its dropout, never a dropout counted without it.
            if frames > 0 && cause(work, gap, period) == Some(Cause::SystemLate) {
                STREAM_ERRORS_LATE.fetch_add(1, Ordering::Relaxed);
            }
            let n = told.errors.fetch_add(1, Ordering::Relaxed) + 1;
            STREAM_ERRORS.fetch_add(1, Ordering::Relaxed);
            log::error!(
                "{}",
                error_text(&name, &e.to_string(), n, frames, sample_rate, work, gap)
            );
            if ends_stream(e.kind()) {
                lost.set(e.to_string());
            }
        },
        None,
    )?;
    Ok(stream)
}

/// Mix every voice into `mix` with `one` (false = the voice is over), handing
/// the ones that are over to `dead` to be freed off the audio thread.
///
/// A panic must not leave the audio callback: on a Mac it is called from the
/// system's own code, where a panic ends the whole program, and elsewhere it
/// would silence the device for the rest of the show. The voice that panicked
/// is dropped (its sound stops, its cue ends, and the report says why) and
/// the others play on.
fn mix_each<C: mixer::Silence + ?Sized>(
    voices: &mut Vec<MixVoice>,
    mix: &mut C,
    bin: &mut mixer::Bin,
    mut one: impl FnMut(&mut MixVoice, &mut C) -> bool,
) {
    let mut i = 0;
    while i < voices.len() {
        let voice = &mut voices[i];
        let mixed =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| one(voice, &mut *mix)));
        match mixed {
            Ok(true) => i += 1,
            Ok(false) => {
                bin.throw(Garbage::Voice(voices.swap_remove(i)));
            }
            Err(_) => {
                // What it had put in the mix so far may be anything: this
                // buffer is silent rather than a burst of noise.
                mix.silence();
                let gone = voices.swap_remove(i);
                gone.shared.stopped.store(true, Ordering::Relaxed);
                gone.shared.eof.store(true, Ordering::Release);
                bin.throw(Garbage::Voice(gone));
            }
        }
    }
}

/// Raise each channel's stored peak to what `mix` (interleaved, `channels`
/// wide) holds, after the old one has fallen by `fall`.
fn update_peaks(peaks: &[AtomicU32], mix: &[f32], channels: usize, master: f32, fall: f32) {
    for (c, slot) in peaks.iter().enumerate().take(channels) {
        let now = mix
            .iter()
            .skip(c)
            .step_by(channels)
            .fold(0.0f32, |p, m| p.max((m * master).abs()));
        let before = f32::from_bits(slot.load(Ordering::Relaxed));
        slot.store(now.max(before * fall).to_bits(), Ordering::Relaxed);
    }
}

/// Add one stereo frame to a device frame, the left channel on channel
/// `first` and the right on the next. With one channel left to play on, the
/// two are summed to mono; with none, the frame is dropped.
fn route_frame(frame: &mut [f32], first: usize, l: f32, r: f32) {
    match frame.len().saturating_sub(first) {
        0 => {}
        1 => frame[first] += (l + r) * 0.5,
        _ => {
            frame[first] += l;
            frame[first + 1] += r;
        }
    }
}

/// What a reader does with a frame it has decoded: queue it, or with a
/// keyframed speed hand it to the stretcher and queue what that has ready.
/// False if the voice was stopped.
/// Read a sound along its course of slices (`slices::CourseFeed`) into
/// `emit`, each pass cut or padded with silence to its exact count of frames,
/// and each frame put through the envelope at its place in the file. Ends
/// at the end of the course, when `emit` says the voice has gone (Ok), or
/// with what went wrong.
fn read_course(
    feed: &mut CourseFeed,
    envelope: Option<&super::slices::Envelope>,
    src: usize,
    emit: &mut dyn FnMut(&[f32]) -> bool,
) -> Result<(), String> {
    let frame_bytes = 4 * src;
    let mut bytes = vec![0u8; 16 * 1024];
    let mut carry: Vec<u8> = Vec::with_capacity(32 * 1024);
    let mut pos = 0usize;
    let silence = [0.0f32; MAX_SOURCE_CHANNELS];
    let mut frame = [0.0f32; MAX_SOURCE_CHANNELS];
    loop {
        let whole = feed.left_in_pass();
        let mut left = whole;
        let mut decoded = 0u64;
        // The next pass's decoder is asked for once, as the pass crosses half way.
        let mut halfway = whole.is_none();
        while left != Some(0) {
            if carry.len() - pos >= frame_bytes {
                for (k, b) in carry[pos..pos + frame_bytes]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                {
                    frame[k] = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                }
                if let Some(env) = envelope {
                    let g = env.gain(feed.file_now());
                    for v in &mut frame[..src] {
                        *v *= g;
                    }
                }
                if !emit(&frame[..src]) {
                    return Ok(());
                }
                pos += frame_bytes;
                feed.took(true);
                decoded += 1;
                left = left.map(|l| l - 1);
                if !halfway
                    && let (Some(w), Some(l)) = (whole, left)
                    && l * 2 <= w
                {
                    halfway = true;
                    feed.prefetch();
                }
                continue;
            }
            carry.drain(..pos);
            pos = 0;
            let Some(out) = feed.stdout() else {
                // The decoder ended early: silence to the end of the pass
                // (or the tail is over).
                let Some(l) = left else { return Ok(()) };
                for _ in 0..l {
                    if !emit(&silence[..src]) {
                        return Ok(());
                    }
                    feed.took(false);
                }
                break;
            };
            match out.read(&mut bytes) {
                Ok(0) | Err(_) => feed.ran_dry(),
                Ok(n) => carry.extend_from_slice(&bytes[..n]),
            }
        }
        // A pass that decodes nothing is an error, not a reason to go round for ever.
        if decoded == 0 && whole.is_some_and(|w| w > 0) {
            return Err("the sound's slice decoded to nothing".into());
        }
        match feed.next_pass() {
            None => return Ok(()),
            Some(true) => {
                carry.clear();
                pos = 0;
            }
            Some(false) => {}
        }
    }
}

fn emit(
    push: &mut impl FnMut(&[f32]) -> bool,
    stretch: &mut Option<(Stretcher, Vec<f32>, usize)>,
    frame: &[f32],
    src: usize,
) -> bool {
    let Some((st, out, count)) = stretch else {
        return push(frame);
    };
    st.push(frame);
    *count += 1;
    if *count < 1024 {
        return true;
    }
    *count = 0;
    out.clear();
    st.pull(out);
    out.chunks_exact(src).all(push)
}

/// Add a frame to a device frame through crosspoints, at an overall gain.
fn cross(out: &mut [f32], frame: &[f32], matrix: &[(usize, usize, f32)], gain: f32) {
    for &(from, to, g) in matrix {
        if let (Some(s), Some(o)) = (frame.get(from), out.get_mut(to)) {
            *o += s * g * gain;
        }
    }
}

/// `cross`, leaving out silent crosspoints (a wide file's mostly are).
fn cross_sparse(out: &mut [f32], frame: &[f32], matrix: &[(usize, usize, f32)], gain: f32) {
    for &(from, to, g) in matrix {
        if g != 0.0
            && let (Some(s), Some(o)) = (frame.get(from), out.get_mut(to))
        {
            *o += s * g * gain;
        }
    }
}

/// Mix one voice into the interleaved `channels`-wide buffer. Returns false
/// when the voice should be dropped.
fn mix_voice(v: &mut MixVoice, mix: &mut [f32], frames: usize, channels: usize) -> bool {
    let sh = &v.shared;
    if sh.stopped.load(Ordering::Relaxed) {
        return false;
    }
    if sh.paused.load(Ordering::Relaxed) {
        return true;
    }
    // Panned, but not placed yet: it waits (nothing taken, its clock still).
    if sh.pan_on.load(Ordering::Acquire) && !sh.placed_once.load(Ordering::Acquire) {
        return true;
    }
    // A live sound going on after a pause: what waited is let go.
    if sh.flush.swap(false, Ordering::Relaxed) {
        let n = v.consumer.slots();
        if let Ok(chunk) = v.consumer.read_chunk(n) {
            chunk.commit_all();
        }
    }
    let src = v.src.clamp(1, MAX_SOURCE_CHANNELS);
    // A voice that makes its sound: as much as this buffer takes, made now.
    if let Some((g, producer)) = &mut v.maker {
        let have = v.consumer.slots() / src;
        let need = (frames.saturating_sub(have) * src).min(producer.slots());
        for _ in 0..need {
            let _ = producer.push(g.next_sample());
        }
        sh.received_frames
            .fetch_add((need / src) as u64, Ordering::Relaxed);
    }
    // Behind a shared clock: pass over what it is behind by, the lead first,
    // then as much of the sound as has been read (the rest at the next buffers).
    let skip = sh.skip_left.load(Ordering::Relaxed);
    if skip > 0 {
        let from_lead = skip.min(sh.lead_left.load(Ordering::Relaxed));
        sh.lead_left.fetch_sub(from_lead, Ordering::Relaxed);
        let n = (skip - from_lead).min((v.consumer.slots() / src) as u64);
        if n > 0
            && let Ok(chunk) = v.consumer.read_chunk(n as usize * src)
        {
            chunk.commit_all();
        }
        sh.played_frames.fetch_add(from_lead + n, Ordering::Relaxed);
        sh.skip_left.fetch_sub(from_lead + n, Ordering::Relaxed);
    }
    // The lead is silence: spend it before any of the sound is mixed in.
    let lead = sh.lead_left.load(Ordering::Relaxed);
    let (mix, frames) = if lead > 0 {
        let skip = lead.min(frames as u64) as usize;
        sh.lead_left.fetch_sub(skip as u64, Ordering::Relaxed);
        sh.played_frames.fetch_add(skip as u64, Ordering::Relaxed);
        (&mut mix[skip * channels..], frames - skip)
    } else {
        (mix, frames)
    };
    if frames == 0 {
        return true;
    }
    // Crosspoint gains go on towards where they are being faded to, unless
    // held where they are.
    if !v.matrix.is_empty() && !sh.xp_hold.load(Ordering::Relaxed) {
        let dt = frames as f32 / v.sr.max(1.0);
        for (i, c) in v.matrix.iter_mut().enumerate().take(MAX_FADEABLE) {
            let target = f32::from_bits(sh.xp_target.0[i].load(Ordering::Relaxed));
            let step = f32::from_bits(sh.xp_rate.0[i].load(Ordering::Relaxed)) * dt;
            let d = target - c.2;
            c.2 += if step.is_finite() {
                d.clamp(-step, step)
            } else {
                d
            };
            sh.xp_now.0[i].store(c.2.to_bits(), Ordering::Relaxed);
        }
    }
    let available = v.consumer.slots() / src;
    let n = available.min(frames);
    if n == 0 {
        if sh.eof.load(Ordering::Acquire) && v.consumer.is_empty() {
            sh.drained.store(true, Ordering::Release);
            return false;
        }
        return true;
    }
    if let Some((chain, shared)) = &mut v.fx {
        chain.sync(shared);
    }
    // Ramp gain linearly across the buffer to avoid zipper noise; the first
    // buffer of its sound is at the gain set by then.
    let target = f32::from_bits(sh.gain_bits.load(Ordering::Relaxed));
    if !sh.sounded.swap(true, Ordering::Relaxed) {
        v.gain = target;
    }
    let step = (target - v.gain) / n as f32;
    // Placed in the room: each channel's gain goes on from where it was to
    // its target across the buffer (a first buffer starts at the target).
    let panned = sh.pan_on.load(Ordering::Acquire);
    let width = channels.min(PAN_CHANNELS);
    if panned {
        // The targets, unless `set_pan` is writing them now (then the ones
        // it had: never half of each).
        let before = sh.pan_seq.load(Ordering::Acquire);
        let mut to = [0.0f32; PAN_CHANNELS];
        for (c, t) in to.iter_mut().enumerate().take(width) {
            let g = f32::from_bits(sh.pan_target.0[c].load(Ordering::Acquire));
            *t = if g.is_finite() { g } else { 0.0 };
        }
        let whole = before.is_multiple_of(2) && sh.pan_seq.load(Ordering::Acquire) == before;
        if !v.pan.live {
            if whole {
                v.pan.now = to;
                v.pan.target = to;
                v.pan.left = 0;
                v.pan.live = true;
            }
        } else if whole && to[..width] != v.pan.target[..width] {
            let glide = ((PAN_GLIDE * v.sr) as u32).max(1);
            for c in 0..width {
                v.pan.step[c] = (to[c] - v.pan.now[c]) / glide as f32;
            }
            v.pan.target = to;
            v.pan.left = glide;
        }
    } else {
        v.pan.live = false;
    }
    if let Ok(chunk) = v.consumer.read_chunk(n * src) {
        let (a, b) = chunk.as_slices();
        let mut frame = [0.0f32; MAX_SOURCE_CHANNELS];
        let (mut k, mut f) = (0, 0);
        for s in a.iter().chain(b.iter()) {
            frame[k] = *s;
            k += 1;
            if k < src {
                continue;
            }
            k = 0;
            v.gain += step;
            let g = v.gain;
            let out = &mut mix[f * channels..(f + 1) * channels];
            f += 1;
            if panned {
                // One channel (a mono file's pair is its one channel twice),
                // through the effects as a pair, over the speakers.
                let one = if src <= 2 {
                    let l = frame[0] * g;
                    let mut pair = [l, if src == 2 { frame[1] * g } else { l }];
                    if let Some((chain, _)) = &mut v.fx {
                        pair = chain.process(pair);
                    }
                    // (One channel: its pair is it twice, after the effects.)
                    if src == 1 {
                        (pair[0] + pair[1]) * 0.5
                    } else {
                        to_one(&pair)
                    }
                } else {
                    to_one(&frame[..src]) * g
                };
                let p = &mut v.pan;
                if p.left > 0 {
                    p.left -= 1;
                    for c in 0..width {
                        p.now[c] = if p.left == 0 {
                            p.target[c]
                        } else {
                            p.now[c] + p.step[c]
                        };
                    }
                }
                if v.pan.live && one != 0.0 {
                    for c in 0..width {
                        let k = v.pan.now[c];
                        if k != 0.0 {
                            out[c] += one * k;
                        }
                    }
                }
            // A stereo (or mono) frame passes through the sound effects.
            } else if src <= 2 {
                let l = frame[0] * g;
                let mut pair = [l, if src == 2 { frame[1] * g } else { l }];
                if let Some((chain, _)) = &mut v.fx {
                    pair = chain.process(pair);
                }
                if v.matrix.is_empty() {
                    route_frame(out, v.first_channel, pair[0], pair[1]);
                } else {
                    frame[0] = pair[0];
                    frame[1] = pair[1];
                    cross(out, &frame[..src.max(2)], &v.matrix, 1.0);
                }
            } else if src <= 8 {
                cross(out, &frame[..src], &v.matrix, g);
            } else {
                // A wide file's grid is mostly silent crosspoints: passed over.
                cross_sparse(out, &frame[..src], &v.matrix, g);
            }
        }
        chunk.commit_all();
    }
    v.gain = target;
    sh.played_frames.fetch_add(n as u64, Ordering::Relaxed);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_taps_the_device_an_output_plays_on_and_lets_go_when_done() {
        // Nothing open: nothing to record.
        assert!(AudioOut::disabled().tap(None, 0).is_err());
        let (out, _) = AudioOut::with_working_device();
        let tap = out.tap(None, 0).expect("the default device is open");
        assert_eq!(tap.sample_rate, 48_000);
        let device = out.devices.get(&None).unwrap();
        assert!(device.tap.0.lock().is_some());
        drop(tap);
        assert!(device.tap.0.lock().is_none());
    }

    #[test]
    fn a_recording_that_ends_does_not_take_the_tap_of_the_one_that_replaced_it() {
        let (out, _) = AudioOut::with_working_device();
        let old = out.tap(None, 0).unwrap();
        // The restart takes a new tap before the old recording has let go.
        let new = out.tap(None, 0).unwrap();
        drop(old);
        let device = out.devices.get(&None).unwrap();
        assert!(device.tap.0.lock().is_some(), "the new tap was cleared");
        drop(new);
        assert!(device.tap.0.lock().is_none());
    }

    #[test]
    fn a_recordings_copy_of_the_sound_is_a_pair_of_channels_at_the_volume_heard() {
        let slot = TapSlot::default();
        let (producer, mut consumer) = rtrb::RingBuffer::new(64);
        *slot.0.lock() = Some(TapIn {
            producer,
            first: 1,
            id: 1,
            rate: 48_000,
        });
        // Two frames of a four-channel mix, heard at half volume.
        let mix = [0.0, 0.4, -0.6, 0.0, 0.0, 1.0, 1.0, 0.0];
        slot.push(&mix, 4, 0.5);
        let got: Vec<f32> = std::iter::from_fn(|| consumer.pop().ok()).collect();
        assert_eq!(got, vec![0.2, -0.3, 0.5, 0.5]);
        // A one-channel device is heard on both sides.
        let (producer, mut consumer) = rtrb::RingBuffer::new(8);
        *slot.0.lock() = Some(TapIn {
            producer,
            first: 0,
            id: 1,
            rate: 48_000,
        });
        slot.push(&[0.25], 1, 1.0);
        let got: Vec<f32> = std::iter::from_fn(|| consumer.pop().ok()).collect();
        assert_eq!(got, vec![0.25, 0.25]);
        // A full ring drops sound rather than wait, and a recording that has
        // gone is no longer copied to (its ring is freed by its own drop, off
        // the audio thread, not here).
        let (producer, consumer) = rtrb::RingBuffer::new(2);
        *slot.0.lock() = Some(TapIn {
            producer,
            first: 0,
            id: 1,
            rate: 48_000,
        });
        slot.push(&[0.1, 0.1, 0.1, 0.1], 2, 1.0);
        drop(consumer);
        slot.push(&[0.1, 0.1], 2, 1.0);
        assert!(
            slot.0
                .lock()
                .as_ref()
                .is_some_and(|t| t.producer.is_abandoned()),
            "left for the tap's drop to clear"
        );
    }

    #[test]
    fn an_underrun_is_told_with_what_the_mixing_was_doing() {
        let s = Stats::default();
        let ms = std::time::Duration::from_millis;
        for _ in 0..RECENT {
            s.note_buffer(512, ms(0), Some(ms(10)));
        }
        s.note_buffer(512, std::time::Duration::from_micros(300), Some(ms(31)));
        let (work, gap) = s.recent_worst();
        assert!((work - 0.3).abs() < 1e-9 && (gap - 31.0).abs() < 1e-9);
        let t = error_text("Speakers", "A buffer underrun", 2, 512, 48_000, work, gap);
        assert!(
            t.contains("on Speakers: A buffer underrun (2 so far; 512 frames a buffer, 10.7 ms"),
            "{t}"
        );
        assert!(t.contains("the system called late"), "{t}");
        let t = error_text("Speakers", "x", 1, 512, 48_000, 10.0, 11.0);
        assert!(t.contains("NewQ's mixing was too slow"), "{t}");
        // Before any buffer, only the count.
        assert_eq!(
            error_text("S", "x", 1, 0, 48_000, 0.0, 0.0),
            "audio stream error on S: x (1 so far)"
        );
    }

    #[test]
    fn a_break_up_is_put_down_to_the_system_or_to_the_mixing() {
        let period = 512.0 * 1000.0 / 48_000.0;
        // The Mac's: mixing at most 0.0 ms, 32 ms between two calls.
        assert_eq!(cause(0.0, 32.0, period), Some(Cause::SystemLate));
        // Mixing that takes most of the buffer, called on time or not.
        assert_eq!(cause(10.0, 11.0, period), Some(Cause::MixingSlow));
        assert_eq!(cause(9.0, 32.0, period), Some(Cause::MixingSlow));
        // Neither stands out.
        assert_eq!(cause(1.0, 11.0, period), None);
    }

    #[test]
    fn the_mixing_load_is_not_raised_by_one_call_the_system_held_up() {
        // Quick mixing with one call held up for 15 ms of a 10.7 ms buffer:
        // the clock says 140% for that buffer, the load stays low.
        let mut m = LoadMeter::default();
        for _ in 0..100 {
            m.note(0.01);
        }
        let held = m.note(1.4);
        assert!(held < 200, "{held}");
        // Nor by one held up for half a second (47 buffers' time), nor by the
        // Mac's 32 ms.
        for used in [47.0, 3.0] {
            for _ in 0..300 {
                m.note(0.01);
            }
            let held = m.note(used);
            assert!(held < 200, "{used}: {held}");
        }
        // Mixing that really takes 90% of every buffer reads as that.
        let mut m = LoadMeter::default();
        let mut got = 0;
        for _ in 0..100 {
            got = m.note(0.9);
        }
        assert!((880..=900).contains(&got), "{got}");
        // ...and falls slowly once it is over, so a sample a little later sees it.
        for _ in 0..20 {
            got = m.note(0.05);
        }
        assert!(got > 700, "{got}");
        // Nothing that isn't a number gets in.
        assert!(LoadMeter::default().note(f32::NAN) == 0);
    }

    /// A live source's sound waits no longer than `LIVE_HIGH` whatever comes
    /// in, drops back to `LIVE_LOW` once over, takes nothing while paused (a
    /// camera opened ahead of GO), and is heard as it was sent.
    #[test]
    fn a_live_sound_is_kept_to_a_short_wait_and_drops_what_comes_while_paused() {
        let (out, mut mix) = AudioOut::with_manual_device();
        let (voice, mut live, rate) = out
            .spawn_live_voice(1.0, (None, 0), &[], None, None)
            .unwrap();
        assert_eq!(rate, 48_000);
        // Paused (as opened ahead of GO): all dropped, nothing waits.
        for _ in 0..4800 {
            live.push(0.3, -0.3);
        }
        assert_eq!((live.waiting(), live.dropped()), (0, 4800));
        voice.set_paused(false);
        // A second arrives at once (the source's clock ahead, or a burst):
        // no more than the most it may wait is kept.
        for _ in 0..48_000 {
            live.push(0.3, -0.3);
        }
        let high = (LIVE_HIGH * 48_000.0) as usize;
        let low = (LIVE_LOW * 48_000.0) as usize;
        assert!(live.waiting() <= high, "{} waiting", live.waiting());
        assert!(live.waiting() >= high - 1);
        // Played down a little, it takes nothing more until it is under the
        // low mark: a burst is dropped, not let in a frame at a time.
        mix.mix(480);
        live.push(0.3, -0.3);
        assert!(live.waiting() < high, "it drops on while over the low mark");
        mix.mix(high - low);
        live.push(0.3, -0.3);
        assert!(live.waiting() <= low + 1, "it takes in again under it");
        // What is played is what was sent, on its channels.
        mix.mix(4);
        assert_eq!(&mix.last()[..2], &[0.3, -0.3]);
        // Nothing waiting: silence, and it is still there for more.
        mix.mix(high + 480);
        mix.mix(480);
        assert!(mix.last().iter().all(|s| *s == 0.0));
        assert_eq!(mix.voices(), 1);
        drop(voice);
        mix.mix(480);
        assert_eq!(mix.voices(), 0, "gone with its voice");
        assert!(live.is_stopped());
    }

    /// Paused part way (the show paused), a live sound doesn't play what
    /// waited when it goes on: it plays what comes from then.
    #[test]
    fn a_live_sound_lets_go_of_what_waited_when_it_was_paused() {
        let (out, mut mix) = AudioOut::with_manual_device();
        let (voice, mut live, _) = out
            .spawn_live_voice(1.0, (None, 0), &[], None, None)
            .unwrap();
        voice.set_paused(false);
        for _ in 0..1000 {
            live.push(0.3, -0.3);
        }
        voice.set_paused(true);
        mix.mix(480);
        voice.set_paused(false);
        mix.mix(4);
        assert!(
            mix.last().iter().all(|s| *s == 0.0),
            "the old sound is let go"
        );
        live.push(0.7, -0.7);
        mix.mix(1);
        assert_eq!(mix.last(), &[0.7, -0.7]);
    }

    #[test]
    fn the_live_marks_leave_a_large_buffer_room() {
        // Unknown or small buffers: the marks as set.
        assert_eq!(live_marks(48_000, 0), (5760, 1920));
        assert_eq!(live_marks(48_000, 256), (5760, 1920));
        // 2048-frame buffers: low two buffers, high two more.
        assert_eq!(live_marks(48_000, 2048), (8192, 4096));
    }

    #[test]
    fn a_frame_is_routed_to_the_chosen_channels() {
        let mut f = [0.0; 4];
        route_frame(&mut f, 0, 0.5, 0.25);
        assert_eq!(f, [0.5, 0.25, 0.0, 0.0]);
        let mut f = [0.0; 4];
        route_frame(&mut f, 2, 0.5, 0.25);
        assert_eq!(f, [0.0, 0.0, 0.5, 0.25]);
        // Routes add, so voices on the same channels mix.
        route_frame(&mut f, 2, 0.5, 0.25);
        assert_eq!(f, [0.0, 0.0, 1.0, 0.5]);
        // One channel left: the pair is summed to mono.
        let mut f = [0.0; 3];
        route_frame(&mut f, 2, 0.5, 0.25);
        assert_eq!(f, [0.0, 0.0, 0.375]);
        // A one-channel device gets the mono mix, as before.
        let mut f = [0.0; 1];
        route_frame(&mut f, 0, 1.0, 0.0);
        assert_eq!(f, [0.5]);
        // Past the end of the device nothing plays and nothing breaks.
        let mut f = [0.0; 2];
        route_frame(&mut f, 2, 1.0, 1.0);
        route_frame(&mut f, 9, 1.0, 1.0);
        assert_eq!(f, [0.0, 0.0]);
    }

    /// A voice with `samples` queued (interleaved L R), playing at unity gain.
    fn voice(samples: &[f32], first_channel: usize) -> MixVoice {
        let (mut producer, consumer) = rtrb::RingBuffer::new(samples.len().max(2));
        for s in samples {
            producer.push(*s).unwrap();
        }
        let shared = Arc::new(VoiceShared::default());
        shared.gain_bits.store(1.0f32.to_bits(), Ordering::Relaxed);
        MixVoice {
            shared,
            consumer,
            gain: 1.0,
            first_channel,
            fx: None,
            src: 2,
            matrix: Vec::new(),
            sr: 48_000.0,
            maker: None,
            to: Dest::default(),
            pan: PanNow::default(),
        }
    }

    #[test]
    fn a_voice_that_panics_in_the_mixer_is_dropped_and_the_others_play_on() {
        let (bad, good) = (voice(&[1.0, 1.0], 0), voice(&[0.25, 0.25], 0));
        let (bad_shared, good_shared) = (bad.shared.clone(), good.shared.clone());
        let mut voices = vec![bad, good];
        let (mut bin, dead_rx) = mixer::Bin::for_test();
        let mut mix = vec![0.0f32; 2];
        let mix_one = |v: &mut MixVoice, mix: &mut [f32]| {
            if Arc::ptr_eq(&v.shared, &bad_shared) {
                mix[0] = 9.0;
                panic!("an effect fell over");
            }
            mix_voice(v, mix, 1, 2)
        };
        // (Told to the panic hook as expected, so the test leaves no report.)
        crate::crash::catch_expected(|| mix_each(&mut voices, &mut mix[..], &mut bin, mix_one))
            .expect("the panic stays inside");
        assert_eq!(voices.len(), 1, "the one that panicked is gone");
        assert!(Arc::ptr_eq(&voices[0].shared, &good_shared));
        assert_eq!(mix, [0.25, 0.25], "its half-made noise is not played");
        // Its cue is told it is over, and it is freed off the audio thread.
        assert!(bad_shared.stopped.load(Ordering::Relaxed));
        assert!(bad_shared.eof.load(Ordering::Relaxed));
        assert!(dead_rx.try_recv().is_ok());
    }

    #[test]
    fn a_voice_mixes_onto_its_channels_of_a_wide_device() {
        let mut v = voice(&[1.0, -1.0, 0.5, -0.5], 2);
        let mut mix = vec![0.0; 3 * 4];
        assert!(mix_voice(&mut v, &mut mix, 3, 4));
        // Two frames played on channels 3 and 4 (index 2 and 3); the third is silent.
        assert_eq!(
            mix,
            [0.0, 0.0, 1.0, -1.0, 0.0, 0.0, 0.5, -0.5, 0.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(v.shared.played_frames.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_lead_is_silence_before_the_sound_and_the_clock_waits_for_it() {
        let sr = 4;
        let mut v = voice(&[1.0, 1.0, 0.5, 0.5], 0);
        // 1.5 s at 4 frames a second is 6 frames of lead; the buffer is 4 frames.
        let lead = 6u64;
        v.shared.lead_total.store(lead, Ordering::Relaxed);
        v.shared.lead_left.store(lead, Ordering::Relaxed);
        let clock = |v: &MixVoice| {
            let played = v.shared.played_frames.load(Ordering::Relaxed);
            let total = v.shared.lead_total.load(Ordering::Relaxed);
            (
                played as f64 / sr as f64,
                played.saturating_sub(total) as f64 / sr as f64,
            )
        };
        let mut mix = vec![0.0; 4 * 2];
        assert!(mix_voice(&mut v, &mut mix, 4, 2));
        assert_eq!(mix, [0.0; 8], "all lead");
        assert_eq!(clock(&v), (1.0, 0.0));
        // The next buffer starts with two more frames of lead, then the sound.
        let mut mix = vec![0.0; 4 * 2];
        assert!(mix_voice(&mut v, &mut mix, 4, 2));
        assert_eq!(mix, [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.5, 0.5]);
        assert_eq!(clock(&v), (2.0, 0.5));
    }

    #[test]
    fn two_voices_on_different_channels_do_not_mix_together() {
        let mut a = voice(&[1.0, 1.0], 0);
        let mut b = voice(&[0.25, 0.25], 2);
        let mut mix = vec![0.0; 4];
        mix_voice(&mut a, &mut mix, 1, 4);
        mix_voice(&mut b, &mut mix, 1, 4);
        assert_eq!(mix, [1.0, 1.0, 0.25, 0.25]);
    }

    #[test]
    fn gain_applies_and_ramps_across_the_buffer() {
        // Its first buffer is at the gain set by then, whatever it was made
        // with (a master muted after the cue was got ready).
        let mut first = voice(&[1.0, 1.0, 1.0, 1.0], 0);
        first.gain = 0.0;
        let mut mix = vec![0.0; 4];
        mix_voice(&mut first, &mut mix, 2, 2);
        assert_eq!(mix, [1.0, 1.0, 1.0, 1.0]);
        // Sounding, a change ramps.
        let mut v = voice(&[1.0, 1.0, 1.0, 1.0], 0);
        v.shared.sounded.store(true, Ordering::Relaxed);
        v.gain = 0.0;
        let mut mix = vec![0.0; 4];
        mix_voice(&mut v, &mut mix, 2, 2);
        // From silence up to unity across two frames.
        assert!(
            (mix[0] - 0.5).abs() < 1e-6 && (mix[2] - 1.0).abs() < 1e-6,
            "{mix:?}"
        );
        assert_eq!(v.gain, 1.0);
    }

    #[test]
    fn paused_and_stopped_voices() {
        let mut v = voice(&[1.0, 1.0], 0);
        v.shared.paused.store(true, Ordering::Relaxed);
        let mut mix = vec![0.0; 2];
        assert!(mix_voice(&mut v, &mut mix, 1, 2), "a paused voice is kept");
        assert_eq!(mix, [0.0, 0.0]);
        v.shared.stopped.store(true, Ordering::Relaxed);
        assert!(
            !mix_voice(&mut v, &mut mix, 1, 2),
            "a stopped voice is dropped"
        );
    }

    #[test]
    fn a_finished_voice_reports_drained_once_its_audio_is_played() {
        let mut v = voice(&[0.5, 0.5], 0);
        v.shared.eof.store(true, Ordering::Release);
        let mut mix = vec![0.0; 2];
        assert!(mix_voice(&mut v, &mut mix, 1, 2));
        assert!(!v.shared.drained.load(Ordering::Acquire));
        assert!(!mix_voice(&mut v, &mut mix, 1, 2));
        assert!(v.shared.drained.load(Ordering::Acquire));
    }

    fn output(id: u64, device: Option<&str>) -> AudioOutputConfig {
        AudioOutputConfig {
            id: AudioOutputId(id),
            name: format!("Out {id}"),
            device: device.map(String::from),
            delay_ms: 0,
            computers: Vec::new(),
            devices_on: Default::default(),
            processing: Default::default(),
            speakers: Vec::new(),
        }
    }

    #[test]
    fn a_missing_device_is_reported_not_fatal() {
        let mut audio = AudioOut::new();
        assert!(!audio.available());
        audio.sync(&[output(1, Some("No Such Interface"))]);
        let status = audio.device_status(Some(AudioOutputId(1))).unwrap();
        let err = status.error.clone().expect("the device can't be there");
        assert!(err.contains("No Such Interface"), "{err}");
        assert!(!audio.available());
        assert!(audio.summary().is_err());
        // Cues that didn't pick an output use the first one's device, so they fail the same way.
        assert_eq!(audio.device_status(None), Some(status));
        // An output that isn't in the show falls back to the default too.
        assert!(audio.device_status(Some(AudioOutputId(99))).is_some());
        // Retrying doesn't panic or lose the device, and a device that isn't
        // there isn't tried at all.
        audio.retry_failed(&[]);
        audio.retry_failed(&["Another Interface".to_string()]);
        assert!(
            audio
                .device_status(Some(AudioOutputId(1)))
                .unwrap()
                .error
                .is_some()
        );
    }

    #[test]
    fn syncing_opens_one_device_per_name_and_closes_unused_ones() {
        let mut audio = AudioOut::new();
        audio.sync(&[
            output(1, Some("Missing A")),
            output(2, Some("Missing A")),
            output(3, Some("Missing B")),
        ]);
        assert_eq!(audio.devices.len(), 2, "outputs on one device share it");
        assert_eq!(audio.default_key, Some("Missing A".into()));
        audio.sync(&[output(3, Some("Missing B"))]);
        assert_eq!(audio.devices.len(), 1);
        assert_eq!(audio.default_key, Some("Missing B".into()));
        // The same outputs again change nothing (names aren't part of the key).
        let mut renamed = output(3, Some("Missing B"));
        renamed.name = "Renamed".into();
        audio.sync(&[renamed]);
        assert_eq!(audio.devices.len(), 1);
        // No outputs means the system default device, whether or not one exists here.
        audio.sync(&[]);
        assert_eq!(
            audio.devices.keys().cloned().collect::<Vec<_>>(),
            vec![None]
        );
    }

    #[test]
    fn an_output_given_to_other_computers_opens_nothing_here() {
        let mut audio = AudioOut::new();
        let (a, b) = (AudioOutputId(1), AudioOutputId(2));
        audio.sync_placed(&[(a, Some(Some("Missing A".into()))), (b, None)]);
        assert_eq!(
            audio.devices.keys().cloned().collect::<Vec<_>>(),
            vec![Some("Missing A".to_string())]
        );
        assert!(audio.is_elsewhere(Some(b)) && !audio.is_elsewhere(Some(a)));
        assert!(!audio.is_elsewhere(None), "the default is the first output");
        assert!(audio.device_status(Some(b)).is_none());
        // The first given away: cues that don't choose play nowhere here, and
        // no device at all is opened.
        audio.sync_placed(&[(b, None)]);
        assert!(audio.devices.is_empty());
        assert!(audio.is_elsewhere(None));
        assert_eq!(audio.summary(), Ok("sound plays on other computers".into()));
    }

    /// Wait for a voice to have decoded `frames` frames.
    fn wait_for(v: &MixVoice, frames: usize) {
        let t0 = std::time::Instant::now();
        while v.consumer.slots() < frames * v.src {
            assert!(
                t0.elapsed() < Duration::from_secs(10),
                "voice never decoded"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn peak(mix: &[f32], channels: usize, c: usize) -> f32 {
        mix.iter()
            .skip(c)
            .step_by(channels)
            .fold(0.0, |a, b| a.max(b.abs()))
    }

    #[test]
    fn only_errors_that_end_the_stream_count_as_losing_the_device() {
        use cpal::ErrorKind::*;
        for gone in [DeviceNotAvailable, StreamInvalidated, HostUnavailable] {
            assert!(ends_stream(gone), "{gone:?}");
        }
        for fine in [DeviceBusy, DeviceChanged, Xrun, RealtimeDenied] {
            assert!(!ends_stream(fine), "{fine:?}");
        }
    }

    #[test]
    fn a_voice_on_a_lost_device_is_over_and_the_device_says_why() {
        let Some((ff, wav)) = crate::media::test_media("tone_5s.wav") else {
            return;
        };
        let (device, _rx) = Device::for_test(2);
        let lost = device.lost.clone();
        let mut audio = AudioOut::new();
        audio.devices.insert(None, device);
        let voice = audio
            .spawn_voice(
                &ff,
                &wav,
                0.0,
                Playback::Once { duration: None },
                1.0,
                (None, 0),
                &[],
            )
            .unwrap();
        voice.set_paused(false);
        assert!(!voice.finished(), "still playing");
        assert!(audio.available());
        assert_eq!(audio.device_status(None).unwrap().error, None);
        // The interface is unplugged.
        lost.set("The audio device is not available".into());
        assert!(voice.finished(), "nothing will play on it again");
        assert!(voice.device_lost().is_some());
        assert!(!audio.available(), "no device to play on");
        assert!(audio.device_status(None).unwrap().error.is_some());
        assert!(audio.summary().is_err(), "the status bar shows it");
        // Trying again opens the device afresh (here there is none to open).
        audio.retry_failed(&["Some Interface".to_string()]);
        assert!(
            !audio.devices[&None].lost.is_set(),
            "a new device, not the lost one"
        );
    }

    #[test]
    fn a_voice_with_effects_is_changed_by_them_and_they_can_be_set_while_it_plays() {
        use crate::show::Effect;
        let Some((ff, wav)) = crate::media::test_media("tone_5s.wav") else {
            return;
        };
        let play = |effects: &[Effect], t: f64| {
            let (device, rx) = Device::for_test(2);
            let mut audio = AudioOut::new();
            audio.devices.insert(None, device);
            let kinds: Vec<EffectKind> = effects.iter().map(|e| e.kind).collect();
            let voice = audio
                .spawn_voice(
                    &ff,
                    &wav,
                    0.0,
                    Playback::Once {
                        duration: Some(1.0),
                    },
                    1.0,
                    (None, 0),
                    &kinds,
                )
                .unwrap();
            voice.set_effects(effects, t);
            voice.set_paused(false);
            let mut mv = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            wait_for(&mv, 4800);
            let mut mix = vec![0.0; 4800 * 2];
            assert!(mix_voice(&mut mv, &mut mix, 4800, 2));
            // The last half is past anything settling.
            mix[4800..].iter().fold(0.0f32, |p, s| p.max(s.abs()))
        };
        let plain = play(&[], 0.0);
        assert!(plain > 0.05);
        // A low-pass far below the tone's pitch (440 Hz) takes it away...
        let mut cut = Effect::new(EffectKind::Filter);
        cut.p[1].value = 100.0;
        assert!(play(std::slice::from_ref(&cut), 0.0) < plain * 0.2);
        // ...unless the effect is off, or keyframed open by the time asked.
        cut.enabled = false;
        assert!((play(std::slice::from_ref(&cut), 0.0) - plain).abs() < plain * 0.05);
        cut.enabled = true;
        cut.p[1].set_key(0.0, 100.0);
        cut.p[1].set_key(2.0, 20_000.0);
        assert!(play(std::slice::from_ref(&cut), 0.0) < plain * 0.2);
        assert!((play(std::slice::from_ref(&cut), 2.0) - plain).abs() < plain * 0.05);
    }

    #[test]
    fn meters_rise_with_the_sound_and_fall_without_it() {
        let stats = Stats::default();
        // Two channels, three frames: channel 0 peaks at 0.5, channel 1 is silent.
        update_peaks(&stats.peaks, &[0.5, 0.0, -0.25, 0.0, 0.1, 0.0], 2, 1.0, 0.5);
        let peak = |c: usize| f32::from_bits(stats.peaks[c].load(Ordering::Relaxed));
        assert_eq!((peak(0), peak(1), peak(2)), (0.5, 0.0, 0.0));
        // Silence: it falls, by the factor given.
        update_peaks(&stats.peaks, &[0.0; 6], 2, 1.0, 0.5);
        assert_eq!(peak(0), 0.25);
        // A louder moment takes over at once, and the master level counts.
        update_peaks(&stats.peaks, &[0.8, 0.0], 2, 0.5, 0.5);
        assert_eq!(peak(0), 0.4);
    }

    #[test]
    fn crosspoints_send_each_source_channel_where_asked() {
        // Two four-channel frames: channel n carries n + 1 (times a tenth).
        let (mut producer, consumer) = rtrb::RingBuffer::new(8);
        for s in [0.1, 0.2, 0.3, 0.4, 0.1, 0.2, 0.3, 0.4] {
            producer.push(s).unwrap();
        }
        let shared = Arc::new(VoiceShared::default());
        shared.gain_bits.store(1.0f32.to_bits(), Ordering::Relaxed);
        let mut v = MixVoice {
            shared,
            consumer,
            gain: 1.0,
            first_channel: 0,
            fx: None,
            src: 4,
            // 1 -> 3, 4 -> 3 at half (they add), 3 -> 0, and 2 -> a channel the device lacks.
            matrix: vec![(0, 2, 1.0), (3, 2, 0.5), (2, 0, 1.0), (1, 9, 1.0)],
            sr: 48_000.0,
            maker: None,
            to: Dest::default(),
            pan: PanNow::default(),
        };
        let mut mix = vec![0.0; 3 * 3];
        assert!(mix_voice(&mut v, &mut mix, 3, 3));
        for f in 0..2 {
            let out = &mix[f * 3..f * 3 + 3];
            assert!((out[0] - 0.3).abs() < 1e-6);
            assert_eq!(out[1], 0.0);
            assert!((out[2] - 0.3).abs() < 1e-6, "{out:?}"); // 0.1 + 0.4 * 0.5
        }
        assert_eq!(&mix[6..], [0.0; 3], "the third frame had nothing");
    }

    #[test]
    fn a_crosspoint_fades_to_its_target_at_the_rate_given_and_stands_while_held() {
        let mut v = voice(&[1.0; 16], 0);
        v.sr = 4.0;
        v.matrix = vec![(0, 0, 1.0), (1, 1, 1.0)];
        let sh = v.shared.clone();
        for i in 0..2 {
            sh.xp_target.0[i].store(1.0f32.to_bits(), Ordering::Relaxed);
            sh.xp_now.0[i].store(1.0f32.to_bits(), Ordering::Relaxed);
        }
        // The first crosspoint goes down to silence at 2 a second; the other stays.
        sh.xp_target.0[0].store(0.0f32.to_bits(), Ordering::Relaxed);
        sh.xp_rate.0[0].store(2.0f32.to_bits(), Ordering::Relaxed);
        let mut left = Vec::new();
        for _ in 0..3 {
            let mut mix = vec![0.0; 2];
            assert!(mix_voice(&mut v, &mut mix, 1, 2));
            assert_eq!(mix[1], 1.0, "the other crosspoint is untouched");
            left.push(mix[0]);
        }
        assert_eq!(left, [0.5, 0.0, 0.0]);
        assert_eq!(f32::from_bits(sh.xp_now.0[0].load(Ordering::Relaxed)), 0.0);
        // An infinite rate jumps at once.
        sh.xp_target.0[0].store(0.8f32.to_bits(), Ordering::Relaxed);
        sh.xp_rate.0[0].store(f32::INFINITY.to_bits(), Ordering::Relaxed);
        let mut mix = vec![0.0; 2];
        assert!(mix_voice(&mut v, &mut mix, 1, 2));
        assert_eq!(mix[0], 0.8);
        // Held, a fade under way stands; let go, it goes on at its rate.
        sh.xp_target.0[0].store(0.0f32.to_bits(), Ordering::Relaxed);
        sh.xp_rate.0[0].store(1.6f32.to_bits(), Ordering::Relaxed);
        sh.xp_hold.store(true, Ordering::Relaxed);
        for _ in 0..3 {
            let mut mix = vec![0.0; 2];
            assert!(mix_voice(&mut v, &mut mix, 1, 2));
            assert_eq!(mix[0], 0.8, "held");
        }
        sh.xp_hold.store(false, Ordering::Relaxed);
        let mut mix = vec![0.0; 2];
        assert!(mix_voice(&mut v, &mut mix, 1, 2));
        assert!((mix[0] - 0.4).abs() < 1e-6, "{}", mix[0]);
    }

    #[test]
    fn a_voice_finds_its_crosspoints_to_fade_them() {
        let mut v = voice(&[], 0);
        v.matrix = vec![(2, 5, 0.5)];
        let sh = v.shared.clone();
        sh.xp_now.0[0].store(0.5f32.to_bits(), Ordering::Relaxed);
        let keys = [(2, 5)];
        assert!(fade_crosspoint(&sh, &keys, (2, 5), 0.0, 2.0));
        assert!(
            !fade_crosspoint(&sh, &keys, (0, 0), 0.0, 2.0),
            "no such crosspoint"
        );
        assert_eq!(
            f32::from_bits(sh.xp_target.0[0].load(Ordering::Relaxed)),
            1.0
        );
        let rate = f32::from_bits(sh.xp_rate.0[0].load(Ordering::Relaxed));
        assert!((rate - 0.25).abs() < 1e-6, "{rate}");
    }

    #[test]
    fn a_released_loop_plays_on_to_the_end_of_the_file() {
        let Some((ff, wav)) = crate::media::test_media("tone_5s.wav") else {
            return;
        };
        let (device, rx) = Device::for_test(2);
        let mut audio = AudioOut::new();
        audio.devices.insert(None, device);
        // The first second loops; the other four seconds come after it.
        let voice = audio
            .spawn_voice_routed(
                &ff,
                &wav,
                0.0,
                Playback::Slice {
                    len: 1.0,
                    passes: None,
                },
                1.0,
                (None, 0),
                &[],
                1.0,
                None,
                Some(PlayOn {
                    from: 1.0,
                    len: 4.0,
                }),
                None,
                None,
            )
            .unwrap();
        assert!(!voice.released() && voice.tail_begins().is_none());
        voice.set_paused(false);
        let mut mv = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let started = std::time::Instant::now();
        let mut mix = vec![0.0; 480 * 2];
        let mut released = false;
        loop {
            mix.fill(0.0);
            let alive = mix_voice(&mut mv, &mut mix, 480, 2);
            let played = mv.shared.played_frames.load(Ordering::Relaxed);
            // Long after the loop has come round twice, let it go.
            if played >= 110_000 && !released {
                assert!(voice.release());
                released = true;
            }
            if !alive {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "never finished"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(voice.finished());
        let total = mv.shared.played_frames.load(Ordering::Relaxed);
        let at = voice.tail_begins().expect("it went on to the tail");
        // The loop ended on a pass boundary, after the release, and the
        // whole of the rest of the file followed it.
        assert!((at - at.round()).abs() < 1e-6 && at >= 3.0, "{at}");
        assert_eq!(total, ((at + 4.0) * 48_000.0) as u64, "{total} frames");
        // A voice that is not a loop that plays on can't be released.
        let (device, _rx) = Device::for_test(2);
        audio.devices.insert(None, device);
        let plain = audio
            .spawn_voice(
                &ff,
                &wav,
                0.0,
                Playback::Once {
                    duration: Some(1.0),
                },
                1.0,
                (None, 0),
                &[],
            )
            .unwrap();
        assert!(!plain.release() && !plain.released());
    }

    #[test]
    fn a_ramped_speed_plays_a_file_in_the_time_the_plan_says() {
        use crate::show::Animated;
        use crate::speed::SpeedMap;
        let Some((ff, wav)) = crate::media::test_media("tone_5s.wav") else {
            return;
        };
        // Normal speed, then up to double by 2 s: 5 s of file takes less than 5.
        let mut a = Animated::new(1.0);
        a.set_key(0.0, 1.0);
        a.set_key(2.0, 2.0);
        let map = std::sync::Arc::new(SpeedMap::new(&a));
        let expect = map.time_for(5.0);
        let (device, rx) = Device::for_test(2);
        let mut audio = AudioOut::new();
        audio.devices.insert(None, device);
        let voice = audio
            .spawn_voice_routed(
                &ff,
                &wav,
                0.0,
                Playback::Once { duration: None },
                1.0,
                (None, 0),
                &[],
                1.0,
                None,
                None,
                Some(SpeedPlan { map, t0: 0.0 }),
                None,
            )
            .unwrap();
        voice.set_paused(false);
        let mut mv = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let started = std::time::Instant::now();
        let mut mix = vec![0.0; 480 * 2];
        let mut loud = 0.0f32;
        while mix_voice(&mut mv, &mut mix, 480, 2) {
            loud = loud.max(mix.iter().fold(0.0f32, |p, s| p.max(s.abs())));
            mix.fill(0.0);
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "never finished"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let secs = mv.shared.played_frames.load(Ordering::Relaxed) as f64 / 48_000.0;
        assert!((secs - expect).abs() < 0.15, "{secs} s, not {expect}");
        assert!(loud > 0.05, "it was heard");
    }

    #[test]
    fn a_looping_sound_follows_a_keyframed_speed_through_its_passes() {
        use crate::show::Animated;
        use crate::speed::SpeedMap;
        let Some((ff, wav)) = crate::media::test_media("tone_5s.wav") else {
            return;
        };
        // Double speed from the start: three passes of a second take 1.5 s.
        let mut a = Animated::new(2.0);
        a.set_key(0.0, 2.0);
        let (device, rx) = Device::for_test(2);
        let mut audio = AudioOut::new();
        audio.devices.insert(None, device);
        let voice = audio
            .spawn_voice_routed(
                &ff,
                &wav,
                0.0,
                Playback::Slice {
                    len: 1.0,
                    passes: Some(3),
                },
                1.0,
                (None, 0),
                &[],
                1.0,
                None,
                None,
                Some(SpeedPlan {
                    map: std::sync::Arc::new(SpeedMap::new(&a)),
                    t0: 0.0,
                }),
                None,
            )
            .unwrap();
        voice.set_paused(false);
        let mut mv = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let started = std::time::Instant::now();
        let mut mix = vec![0.0; 480 * 2];
        while mix_voice(&mut mv, &mut mix, 480, 2) {
            mix.fill(0.0);
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "never finished"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let secs = mv.shared.played_frames.load(Ordering::Relaxed) as f64 / 48_000.0;
        assert!((secs - 1.5).abs() < 0.15, "{secs} s");
    }

    #[test]
    fn a_four_channel_file_is_decoded_and_matrixed() {
        let Some((ff, _)) = crate::media::test_media("tone_5s.wav") else {
            return;
        };
        let dir = std::env::temp_dir().join("newq_test_quad");
        std::fs::create_dir_all(&dir).unwrap();
        let quad = dir.join("quad.wav");
        // Tone on channels 1 and 3 only.
        let ok = ff
            .command()
            .args(["-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=2"])
            .args(["-af", "pan=4c|c0=c0|c1=0*c0|c2=c0|c3=0*c0"])
            .arg(&quad)
            .status()
            .unwrap()
            .success();
        assert!(ok, "ffmpeg could not make the four-channel file");
        let info = ff.probe(&quad).unwrap();
        assert_eq!(info.audio_channels, 4);
        let (device, rx) = Device::for_test(6);
        let mut audio = AudioOut::new();
        audio.devices.insert(None, device);
        // File channel 3 (index 2) plays on device channel 6 (index 5), at half.
        let matrix = Matrix {
            points: vec![(2, 5, 0.5), (1, 0, 1.0)],
            keys: vec![(2, 5), (1, 0)],
            source_channels: 4,
            crop: false,
        };
        let voice = audio
            .spawn_voice_routed(
                &ff,
                &quad,
                0.0,
                Playback::Once {
                    duration: Some(1.0),
                },
                1.0,
                (None, 0),
                &[],
                1.0,
                Some(&matrix),
                None,
                None,
                None,
            )
            .unwrap();
        voice.set_paused(false);
        let mut mv = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(mv.src, 4);
        wait_for(&mv, 4800);
        let mut mix = vec![0.0; 4800 * 6];
        assert!(mix_voice(&mut mv, &mut mix, 4800, 6));
        let p = peak(&mix, 6, 5);
        // FFmpeg's sine is at an eighth of full scale; half of that plays.
        assert!((p - 0.0625).abs() < 0.01, "{p}");
        for silent in [0, 1, 2, 3, 4] {
            assert_eq!(peak(&mix, 6, silent), 0.0, "channel {}", silent + 1);
        }
    }

    #[test]
    fn a_decoded_file_plays_only_on_its_routed_channels() {
        let Some((ff, wav)) = crate::media::test_media("tone_5s.wav") else {
            return;
        };
        let (device, rx) = Device::for_test(6);
        let mut audio = AudioOut::new();
        audio.devices.insert(None, device);
        let voice = audio
            .spawn_voice(
                &ff,
                &wav,
                0.0,
                Playback::Once {
                    duration: Some(1.0),
                },
                1.0,
                (None, 3),
                &[],
            )
            .unwrap();
        voice.set_paused(false);
        let mut mv = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(mv.first_channel, 3);
        wait_for(&mv, 4800);
        let mut mix = vec![0.0; 4800 * 6];
        assert!(mix_voice(&mut mv, &mut mix, 4800, 6));
        assert!(
            peak(&mix, 6, 3) > 0.05 && peak(&mix, 6, 4) > 0.05,
            "no sound on channels 4 and 5"
        );
        for silent in [0, 1, 2, 5] {
            assert_eq!(
                peak(&mix, 6, silent),
                0.0,
                "sound leaked onto channel {}",
                silent + 1
            );
        }
        // Channel 0 puts it on the first pair, as it always did.
        let (device, rx) = Device::for_test(6);
        audio.devices.insert(None, device);
        let voice = audio
            .spawn_voice(
                &ff,
                &wav,
                0.0,
                Playback::Once {
                    duration: Some(1.0),
                },
                1.0,
                (None, 0),
                &[],
            )
            .unwrap();
        voice.set_paused(false);
        let mut mv = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        wait_for(&mv, 4800);
        let mut mix = vec![0.0; 4800 * 6];
        mix_voice(&mut mv, &mut mix, 4800, 6);
        assert!(peak(&mix, 6, 0) > 0.05 && peak(&mix, 6, 1) > 0.05);
        assert_eq!(peak(&mix, 6, 2), 0.0);
    }

    #[test]
    fn outputs_on_different_devices_play_on_their_own_device() {
        let Some((ff, wav)) = crate::media::test_media("tone_5s.wav") else {
            return;
        };
        let (a, rx_a) = Device::for_test(2);
        let (b, rx_b) = Device::for_test(2);
        let mut audio = AudioOut::new();
        audio.devices.insert(Some("A".into()), a);
        audio.devices.insert(Some("B".into()), b);
        audio.routes.insert(AudioOutputId(1), Some("A".into()));
        audio.routes.insert(AudioOutputId(2), Some("B".into()));
        audio.default_key = Some("A".into());
        let play = |output| {
            audio
                .spawn_voice(
                    &ff,
                    &wav,
                    0.0,
                    Playback::Once {
                        duration: Some(0.5),
                    },
                    1.0,
                    (output, 0),
                    &[],
                )
                .unwrap()
        };
        let _v1 = play(Some(AudioOutputId(2)));
        assert!(rx_b.recv_timeout(Duration::from_secs(2)).is_ok());
        assert!(rx_a.try_recv().is_err(), "output 2 played on device A");
        // Cues that don't choose, and unknown outputs, use the first output's device.
        let _v2 = play(None);
        let _v3 = play(Some(AudioOutputId(77)));
        assert!(rx_a.recv_timeout(Duration::from_secs(2)).is_ok());
        assert!(rx_a.recv_timeout(Duration::from_secs(2)).is_ok());
        assert!(rx_b.try_recv().is_err());
    }

    /// A sound made as it plays, as long as a device's buffer asks for, even
    /// one longer than `GENERATED_QUEUE`: no gap in it.
    #[test]
    fn a_made_voice_fills_a_buffer_longer_than_its_least_queue() {
        struct Level;
        impl Generate for Level {
            fn next_sample(&mut self) -> f32 {
                0.25
            }
        }
        let (audio, mut card) = AudioOut::with_manual_device();
        let v = audio
            .spawn_generated_voice(Box::new(Level), 1.0, (None, 1))
            .unwrap();
        v.set_paused(false);
        for frames in [480, 40_000, 480] {
            card.mix(frames);
            let ch2: Vec<f32> = card.last().iter().skip(1).step_by(2).copied().collect();
            assert_eq!(ch2.len(), frames);
            let gaps = ch2.iter().filter(|s| (**s - 0.25).abs() > 1e-6).count();
            assert_eq!(gaps, 0, "{gaps} of a {frames}-frame buffer not made");
        }
    }

    /// Samples from a fixed sequence (no `sin`: the same bits on every system).
    fn noise(seed: u32, n: usize) -> Vec<f32> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 8) as f32 / (1u32 << 24) as f32 - 0.5
            })
            .collect()
    }

    /// The voices of `golden_mix`: stereo, a wide file through a matrix being
    /// faded, mono with a lead, a pair on the device's last channel, one that
    /// passes over part of itself.
    fn golden_voices() -> Vec<MixVoice> {
        let mut a = voice(&noise(1, 6000), 0);
        a.gain = 0.0;
        a.shared
            .gain_bits
            .store(0.0f32.to_bits(), Ordering::Relaxed);
        let (mut producer, consumer) = rtrb::RingBuffer::new(4 * 3000);
        for s in noise(2, 4 * 3000) {
            producer.push(s).unwrap();
        }
        let shared = Arc::new(VoiceShared::default());
        shared.gain_bits.store(0.7f32.to_bits(), Ordering::Relaxed);
        let matrix: Vec<(usize, usize, f32)> = vec![
            (0, 1, 1.0),
            (1, 2, 0.5),
            (2, 3, 0.25),
            (3, 1, 0.8),
            (0, 0, 0.0),
        ];
        for (i, p) in matrix.iter().enumerate() {
            shared.xp_target.0[i].store(p.2.to_bits(), Ordering::Relaxed);
            shared.xp_now.0[i].store(p.2.to_bits(), Ordering::Relaxed);
            shared.xp_rate.0[i].store(f32::INFINITY.to_bits(), Ordering::Relaxed);
        }
        let b = MixVoice {
            shared,
            consumer,
            gain: 0.7,
            first_channel: 0,
            fx: None,
            src: 4,
            matrix,
            sr: 48_000.0,
            maker: None,
            to: Dest::default(),
            pan: PanNow::default(),
        };
        let (mut producer, consumer) = rtrb::RingBuffer::new(2500);
        for s in noise(3, 2500) {
            producer.push(s).unwrap();
        }
        let shared = Arc::new(VoiceShared::default());
        shared.gain_bits.store(0.9f32.to_bits(), Ordering::Relaxed);
        shared.lead_left.store(700, Ordering::Relaxed);
        shared.lead_total.store(700, Ordering::Relaxed);
        for (i, g) in [1.0f32, 0.5].iter().enumerate() {
            shared.xp_target.0[i].store(g.to_bits(), Ordering::Relaxed);
            shared.xp_now.0[i].store(g.to_bits(), Ordering::Relaxed);
            shared.xp_rate.0[i].store(f32::INFINITY.to_bits(), Ordering::Relaxed);
        }
        let c = MixVoice {
            shared,
            consumer,
            gain: 0.9,
            first_channel: 0,
            fx: None,
            src: 1,
            matrix: vec![(0, 2, 1.0), (0, 3, 0.5)],
            sr: 48_000.0,
            maker: None,
            to: Dest::default(),
            pan: PanNow::default(),
        };
        let d = voice(&noise(4, 5000), 3);
        let e = voice(&noise(5, 7000), 1);
        e.shared.skip_left.store(333, Ordering::Relaxed);
        vec![a, b, c, d, e]
    }

    /// Mixes `golden_voices` on a four-channel device in buffers of 256
    /// frames with `mix` (one device callback), moving levels and crosspoints
    /// between buffers as the engine does, and hashes every sample's bits.
    fn golden_mix(strips: Option<Vec<Strip>>) -> u64 {
        golden_mix_in(strips, 256)
    }

    /// `golden_mix` in buffers of `frames` frames.
    fn golden_mix_in(strips: Option<Vec<Strip>>, frames: usize) -> u64 {
        let voices = golden_voices();
        let shared: Vec<Arc<VoiceShared>> = voices.iter().map(|v| v.shared.clone()).collect();
        let (voices_tx, voices_rx) = unbounded();
        let (strips_tx, strips_rx) = unbounded();
        for v in voices {
            voices_tx.send(v).unwrap();
        }
        if let Some(s) = strips {
            strips_tx.send(s).unwrap();
        }
        // The device's own mixer, as its callback runs it.
        let mut mixer = Mixer::new(voices_rx, strips_rx, false);
        let channels = 4;
        let mut buf = vec![0.0f32; frames * channels];
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for n in 0..14 {
            match n {
                2 => shared[0]
                    .gain_bits
                    .store(0.5f32.to_bits(), Ordering::Relaxed),
                4 => {
                    shared[0]
                        .gain_bits
                        .store(1.0f32.to_bits(), Ordering::Relaxed);
                    // Crosspoint 1 heads for a quarter at 40 a second (no `powf`).
                    shared[1].xp_target.0[1].store(0.25f32.to_bits(), Ordering::Relaxed);
                    shared[1].xp_rate.0[1].store(40.0f32.to_bits(), Ordering::Relaxed);
                }
                6 => shared[3].paused.store(true, Ordering::Relaxed),
                8 => {
                    shared[3].paused.store(false, Ordering::Relaxed);
                    shared[1].xp_hold.store(true, Ordering::Relaxed);
                }
                10 => shared[4].stopped.store(true, Ordering::Relaxed),
                _ => {}
            }
            buf.fill(0.0);
            mixer.mix(&mut buf, frames, channels);
            for s in &buf {
                for b in s.to_bits().to_le_bytes() {
                    hash ^= u64::from(b);
                    hash = hash.wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        hash
    }

    /// A show with no buses and no speaker processing plays exactly the
    /// samples it played before there were any: the hash was taken from the
    /// mixer as it was before buses (0.30.0).
    #[test]
    fn mixing_without_buses_is_the_same_sample_for_sample_as_before() {
        let hash = golden_mix(None);
        assert_eq!(hash, 0x78fe_a7dd_ac98_96fa, "{hash:#x}");
    }

    /// A bus no cue sends to changes nothing in what the other cues play,
    /// bit for bit.
    #[test]
    fn an_unused_bus_changes_no_sample_of_the_other_cues() {
        let bus = || {
            Strip::new(
                StripKey::Bus(BusId(77)),
                2,
                48_000,
                &crate::show::Processing::default(),
                Arc::new(StripShared::default()),
                None,
                vec![(0, 0, 1.0), (1, 1, 1.0)],
            )
        };
        // In buffers shorter and longer than the strips' blocks.
        for frames in [256, 2048, 3000] {
            let with = golden_mix_in(
                Some(mixer::arrange(vec![(bus(), None)], Vec::new())),
                frames,
            );
            assert_eq!(with, golden_mix_in(None, frames), "{frames}: {with:#x}");
        }
    }

    #[test]
    fn spawning_on_a_missing_device_explains_why() {
        let mut audio = AudioOut::new();
        audio.sync(&[output(1, Some("Missing Interface"))]);
        let ff = crate::media::ffmpeg::Ffmpeg {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
        };
        let err = audio
            .spawn_voice(
                &ff,
                std::path::Path::new("x.wav"),
                0.0,
                Playback::Once { duration: None },
                1.0,
                (Some(AudioOutputId(1)), 0),
                &[],
            )
            .err()
            .expect("no device to play on");
        assert!(err.to_string().contains("Missing Interface"), "{err}");
    }
}

#[cfg(test)]
mod dante_tests {
    use super::is_dante;

    #[test]
    fn dante_devices_are_known_by_name() {
        assert!(is_dante("Dante Virtual Soundcard (x64)"));
        assert!(is_dante("Dante Via"));
        assert!(is_dante("Focusrite Dante AVIO"));
        assert!(!is_dante("Speakers (Realtek Audio)"));
    }
}

#[cfg(test)]
mod input_tests {
    use super::InputConverter;

    fn run(c: &mut InputConverter, frames: &[&[f32]]) -> Vec<[f32; 2]> {
        let mut out = Vec::new();
        for f in frames {
            c.feed(f, &mut |o| out.push(o));
        }
        out
    }

    #[test]
    fn the_chosen_channel_and_the_next_are_the_stereo_pair() {
        let mut c = InputConverter::new(2, 48_000, 48_000);
        let out = run(
            &mut c,
            &[&[0.1, 0.2, 0.3, 0.4, 0.5], &[1.0, 2.0, 3.0, 4.0, 5.0]],
        );
        assert_eq!(out, vec![[0.3, 0.4], [3.0, 4.0]]);
        // The last channel is both sides; past the end is silence.
        let mut c = InputConverter::new(4, 48_000, 48_000);
        assert_eq!(run(&mut c, &[&[0.0, 0.0, 0.0, 0.0, 0.7]]), vec![[0.7, 0.7]]);
        let mut c = InputConverter::new(9, 48_000, 48_000);
        assert_eq!(run(&mut c, &[&[1.0, 1.0]]), vec![[0.0, 0.0]]);
    }

    #[test]
    fn a_different_rate_gives_the_right_number_of_frames() {
        // 44.1 kHz in, 48 kHz out: 48 frames for every 44.1 in.
        let ramp: Vec<f32> = (0..44_100).map(|i| i as f32).collect();
        let frames: Vec<[f32; 1]> = ramp.iter().map(|&v| [v]).collect();
        let refs: Vec<&[f32]> = frames.iter().map(|f| f.as_slice()).collect();
        let mut c = InputConverter::new(0, 44_100, 48_000);
        let out = run(&mut c, &refs);
        assert!((out.len() as i64 - 48_000).abs() <= 2, "{}", out.len());
        // A ramp stays a smooth ramp.
        assert!(out.windows(2).all(|w| w[1][0] >= w[0][0]));
        // And the other way, 96 kHz in, 48 kHz out.
        let frames: Vec<[f32; 1]> = (0..9_600).map(|i| [i as f32]).collect();
        let refs: Vec<&[f32]> = frames.iter().map(|f| f.as_slice()).collect();
        let mut c = InputConverter::new(0, 96_000, 48_000);
        let out = run(&mut c, &refs);
        assert!((out.len() as i64 - 4_800).abs() <= 2, "{}", out.len());
    }
}
