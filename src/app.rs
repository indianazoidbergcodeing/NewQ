//! Window management: the control window (egui) and one window per output.
//!
//! The main thread runs the event loop, the engine and the UI. Each window
//! presents from its own render thread (see `render.rs`), so nothing here ever
//! blocks on vsync or on a window the OS is throttling.

use crate::dock::Pane;
use crate::engine::{Engine, LayerSource};
use crate::gpu::{self, Geometry, Gpu, Homography, LayerTexture};
use crate::media::audio;
use crate::media::video::ImageDepth;
use crate::mesh::Mesh;
use crate::pattern;
use crate::recovery;
use crate::remote::{self, Remote};
use crate::render::{
    CaptureThread, ControlThread, EguiFrame, OutputGroup, OutputLayer, OutputThread,
};
use crate::show::{
    ColorAdjust, Corners, DisplayState, EdgeBlend, Fit, LayerTransform, MonitorKey, OutputConfig,
    OutputId, PartOf, PatternKind, RemoteSettings, Show, StreamOut, display_state,
};
use crate::ui::{self, MonitorInfo, OutputRoute, PreviewOutput, UiState};
use crate::upload;

// The computers playing together (stage 4a): the shared clock, commands, the
// heartbeat and show sync (`app/play.rs`).
// Line-up across the show network (mapping plan 4.4).
mod lineup;
mod play;
// Camera alignment (`align/`): the camera, the patterns on the monitors.
mod align;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{Key, NamedKey};
use winit::monitor::MonitorHandle;
use winit::window::{Fullscreen, Window, WindowId};

/// An enabled output as `update_outputs` draws it.
struct OutputSetup {
    id: OutputId,
    name: String,
    /// Whether it shows the test pattern, and the number it shows.
    test_pattern: bool,
    pattern: PatternKind,
    number: usize,
    corners: Corners,
    mesh: Option<Arc<Mesh>>,
    /// The part of another display's picture it shows instead of its own.
    part: Option<PartOf>,
    /// The size of its picture, when that isn't its monitor's.
    picture: Option<(u32, u32)>,
    /// A mapped projector's display: it shows its mapped picture.
    mapped: bool,
    /// What its MPCDI file's picture is drawn into, once its map is ready:
    /// then it shows that, and its own corner pin, mesh and blend aren't
    /// used (`mpcdi_live.rs`).
    mpcdi: Option<Arc<LayerTexture>>,
}

/// The control UI only needs to animate progress bars while cues run...
const CONTROL_FPS_WHEN_PLAYING: f64 = 20.0;
/// ...but output previews in it must play smoothly.
const CONTROL_FPS_WITH_EMBEDDED: f64 = 60.0;
/// Engine update rate while something is playing. Output threads pick up the
/// latest state at their own refresh rate.
const TICK_WHILE_PLAYING: Duration = Duration::from_millis(4);

struct ControlWindow {
    window: Arc<Window>,
    state: egui_winit::State,
    thread: Option<ControlThread>,
    next_repaint: Option<Instant>,
    last_paint: Instant,
    /// Windows start hidden and appear once a frame is on them.
    shown: bool,
    created: Instant,
}

/// A pane in a window of its own. It has its own egui context (a context
/// draws one window), and its own render thread on the shared graphics device.
struct PopoutWindow {
    pane: Pane,
    window: Arc<Window>,
    ctx: egui::Context,
    state: egui_winit::State,
    thread: Option<ControlThread>,
    next_repaint: Option<Instant>,
    last_paint: Instant,
    shown: bool,
    created: Instant,
}

/// How long a window may stay hidden waiting for its first frame.
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(3);

/// Output windows start hidden and are shown once they have drawn at their
/// display's size (`output_ready_to_show`). On Windows a new window is shown
/// at once, at its first size, before winit makes it full screen, and stays
/// white (its class has no background brush) until the first frame: a white
/// box on part of the display. A Mac's output window is backed with black
/// and placed over its display by `macwin` (which needs it on screen), and
/// X11 takes full screen only from a window that is mapped, so those are
/// shown from the start as before.
const OUTPUTS_START_HIDDEN: bool = cfg!(windows);

/// Whether a hidden output window is to be shown now: it has presented a
/// frame at its display's size, or it has waited `FIRST_FRAME_WAIT` (a
/// surface that won't draw must not leave the display without its window).
/// Pure, for the tests.
fn output_ready_to_show(
    presented: Option<(u32, u32)>,
    display: (u32, u32),
    waited: Duration,
) -> bool {
    presented == Some(display) || waited > FIRST_FRAME_WAIT
}

/// Where an output is drawn: an area of a physical display (the whole of it
/// unless the output is on a sub display).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Target {
    monitor: usize,
    area: Corners,
}

/// A fullscreen window on one physical display. It draws every output routed
/// to that display: one filling it, or several on sub displays.
struct ScreenWindow {
    window: Arc<Window>,
    thread: Option<OutputThread>,
    size: (u32, u32),
    monitor: MonitorHandle,
    /// It covers its display by `macwin` (not by simple fullscreen), so it is
    /// put back when the display is rearranged under it.
    #[cfg(target_os = "macos")]
    pinned: bool,
    /// The screen frame a put-back didn't work for (see `monitor::should_pin`).
    #[cfg(target_os = "macos")]
    pin_failed: Option<crate::monitor::Rect>,
    /// When it was last put back (see `monitor::pin_allowed`).
    #[cfg(target_os = "macos")]
    last_pin: Option<Instant>,
    /// Its place among the window slots (see `gpu::Slot::Window`): its own for
    /// as long as the window lives, whatever number its display is given.
    slot: u8,
    /// Outputs drawn on it, bottom first.
    outputs: Vec<OutputId>,
    needs_redraw: bool,
    /// Outputs and warps last sent to the render thread.
    sent: Vec<SentGeometry>,
    /// The mapped pictures last sent (`MapsSent`).
    maps_sent: MapsSent,
    /// The fade at the edges last sent.
    blend: EdgeBlend,
    /// The precision last sent (`deep.rs`).
    precision: crate::show::Precision,
    /// The HDR last asked for (`deep::Hdr`).
    hdr: crate::deep::Hdr,
    /// Whether its monitor is in HDR, as its system last said, and when
    /// that was read (`OutputThread::monitor_hdr`, every `HDR_READ_EVERY`
    /// while its display asks for HDR).
    monitor_hdr: crate::deep::MonitorHdr,
    hdr_read: Option<Instant>,
    /// The title last given to the window (asking a window for its title is a
    /// round trip to the display server on some systems).
    title: String,
    /// Whether the window has been shown (`OUTPUTS_START_HIDDEN`): only once
    /// it has drawn at its display's size, so nobody sees an empty (white)
    /// window, or one smaller than the display, before the first picture.
    shown: bool,
    created: Instant,
}

impl ScreenWindow {
    fn close(mut self) -> (Arc<Window>, Option<JoinHandle<()>>) {
        let handle = self.thread.take().map(OutputThread::quit);
        (self.window.clone(), handle)
    }
}

impl Drop for ScreenWindow {
    fn drop(&mut self) {
        if let Some(t) = self.thread.take() {
            drop(t.quit());
        }
    }
}

/// Give an output window a surface and a render thread. The error says what
/// to tell the user; "{display}" stands for the monitor's number.
fn start_output_thread(
    gpu: &Gpu,
    window: &Arc<Window>,
    slot: u8,
) -> Result<(OutputThread, (u32, u32)), String> {
    let surface = gpu
        .instance
        .create_surface(window.clone())
        .map_err(|e| format!("Could not create surface: {e}"))?;
    let size = window.inner_size();
    let size = (size.width, size.height);
    let config = gpu.surface_config(&surface, size).ok_or_else(|| {
        "This graphics card can't draw to monitor {display}: nothing is shown on it".to_string()
    })?;
    gpu.configure(&surface, &config);
    let thread = OutputThread::spawn(
        gpu.clone(),
        window.clone(),
        surface,
        config,
        gpu::Slot::Window(slot),
    )
    .map_err(|e| format!("Could not start drawing on monitor {{display}}: {e}"))?;
    Ok((thread, size))
}

/// The graphics device was lost and its windows are being given a new one.
struct GpuRecovery {
    /// The old render threads, which must be gone (and their surfaces with
    /// them) before the windows can have new surfaces.
    stopping: Vec<JoinHandle<()>>,
    since: Instant,
    last_try: Option<Instant>,
    warned: bool,
    /// Moving off a software renderer onto a card that was offered again,
    /// not a loss.
    to_hardware: bool,
}

/// While the windows draw in software (`adapters`): the look for a graphics
/// card, every few seconds on a thread of its own (listing the adapters can
/// take a while, longer during a driver reset), and the rebuilds onto one.
struct SoftwareWatch {
    since: Instant,
    look: Option<(JoinHandle<Vec<String>>, Instant)>,
    looked: Option<Instant>,
    slow_look_said: bool,
    /// Rebuilds onto a card that still ended in software, and the last one.
    failed: u32,
    last_switch: Option<Instant>,
    gave_up_said: bool,
    /// The look has stopped (`adapters::look_every`) and the log said so.
    stopped_said: bool,
}

impl SoftwareWatch {
    fn new() -> SoftwareWatch {
        SoftwareWatch {
            since: Instant::now(),
            look: None,
            looked: None,
            slow_look_said: false,
            failed: 0,
            last_switch: None,
            gave_up_said: false,
            stopped_said: false,
        }
    }
}

/// A test-pattern texture, with the output number and size it shows.
/// A drawn test pattern: its picture, the display number and size it was
/// drawn for, and which pattern it is.
/// A display's test pattern: its picture, number, drawn size, kind and the canvas
/// it was drawn for.
type Pattern = (
    Arc<LayerTexture>,
    usize,
    (u32, u32),
    PatternKind,
    (u32, u32),
);

/// What of an output's placement was last sent to a window: id, warp, mesh and
/// the part of the picture the mesh sees.
type SentGeometry = (OutputId, Homography, Option<Arc<Mesh>>, [f32; 4]);

/// A display's picture being sent out as a stream.
struct RunningStream {
    thread: CaptureThread,
    config: StreamOut,
    size: (u32, u32),
    slot: u8,
    started: Instant,
}

/// A display's stream as asked for: its settings and the picture size.
type StreamWant = (StreamOut, (u32, u32));

/// A server stream that stopped and is to be started again (see
/// `stream::retry_delay`): a streaming server restarts or the network drops
/// during a show, and the stream should come back by itself.
struct StreamRetry {
    config: StreamOut,
    size: (u32, u32),
    /// Stops in a row, without a long run between.
    failures: u32,
    next: Instant,
}

/// What a device scan found; `audio` is None when it didn't look.
struct DeviceList {
    midi_in: Vec<String>,
    midi_out: Vec<String>,
    audio: Option<Vec<String>>,
    audio_in: Option<Vec<String>>,
    /// The system's default audio output's name (with `audio`).
    audio_default: Option<Option<String>>,
}

pub struct App {
    show: Show,
    engine: Engine,
    ui: UiState,
    remote: Remote,
    /// The remote settings last seen, and when they last changed, so a port
    /// being dragged in the UI isn't rebound on every pixel.
    remote_seen: (RemoteSettings, Instant),
    /// LTC read from an audio input (`media::ltc_in`), what it was opened for
    /// (the device and channel), and when it was last tried.
    ltc_in: Option<crate::media::ltc_in::LtcIn>,
    ltc_wanted: Option<(Option<String>, u16)>,
    ltc_tried: Option<Instant>,
    egui_ctx: egui::Context,
    gpu: Option<Gpu>,
    recovery: Option<GpuRecovery>,
    gpu_restarts: u32,
    /// For a new graphics instance at each rebuild (`gpu::instance_for`).
    display_handle: Option<winit::event_loop::OwnedDisplayHandle>,
    /// Drawing in software: looking for a card to go back to.
    software: Option<SoftwareWatch>,
    /// A card was offered again while drawing in software: rebuild onto it.
    to_hardware: bool,
    /// For testing the recovery: when to destroy the graphics device
    /// (`NEWQ_LOSE_GPU_AFTER`, in seconds).
    lose_gpu_at: Option<Instant>,
    /// When a second copy's requests (`node::take_handoffs`) were last looked for.
    handoff_looked: Option<Instant>,
    control: Option<ControlWindow>,
    popouts: Vec<PopoutWindow>,
    /// Pop-out render threads that are shutting down.
    popout_stopping: Vec<JoinHandle<()>>,
    /// The layout as last written, to save it again only when it changes.
    saved_layout: String,
    last_layout_save: Instant,
    /// Fullscreen windows by monitor index.
    screens: HashMap<usize, ScreenWindow>,
    /// Where each output with a screen is drawn.
    targets: HashMap<OutputId, Target>,
    /// What each mapped display's mapped picture is drawn into, for its
    /// window and for its stream (made again only at a new size).
    mapped_targets: HashMap<(OutputId, crate::mapped::MapUse), Arc<LayerTexture>>,
    /// The displays' MPCDI files, read and baked (`mpcdi_live.rs`).
    mpcdi: crate::mpcdi_live::MpcdiLive,
    /// What each display's MPCDI picture is drawn into, by display (made
    /// again only at a new size).
    mpcdi_targets: HashMap<OutputId, Arc<LayerTexture>>,
    /// The pieces of the movable screens the mapped pictures draw live
    /// (`mapped::live::movable_pieces`), made again only with the scene or
    /// a change in which screens are movable.
    movable: MovablePieces,
    /// Line-up's crosses: shown here, and the primary's sender (`app/lineup.rs`).
    line_up: lineup::LineUpState,
    /// Camera alignment's camera, capture and solve (`app/align.rs`).
    align: align::AlignState,
    /// Windows whose render thread is shutting down; kept alive until it exits.
    closing: Vec<(Arc<Window>, JoinHandle<()>)>,
    /// GPU textures for playing layers, with the serial of the uploaded frame.
    textures: HashMap<u64, (Arc<LayerTexture>, u64)>,
    /// The audition's (`crate::audition`), kept apart from the show's: its
    /// instances are another engine's.
    audition_textures: HashMap<u64, (Arc<LayerTexture>, u64)>,
    /// When the audition's picture was last uploaded (paced as a preview's).
    audition_uploaded: Option<Instant>,
    /// The audition's engine had something playing at the last pass (its
    /// first tick after a rest is no time, as the show's engine's is).
    audition_was_active: bool,
    /// When the audition was last ticked.
    audition_last: Option<Instant>,
    /// The thread that draws shader cues' pictures, started when one first
    /// plays (none for a show without them), and again on a new device.
    shaders: Option<crate::shader::ShaderRunner>,
    /// When the shaders' thread was last found stopped (`upload_restart_due`).
    shaders_restarted: Option<Instant>,
    /// The size each output was last shown at, kept while its display is away.
    last_sizes: HashMap<OutputId, (u32, u32)>,
    /// Test-pattern textures per output.
    patterns: HashMap<OutputId, Pattern>,
    /// Black, for the cover a display's master draws over its picture
    /// (`master_cover`): made once, kept with the pictures.
    black: Option<Arc<LayerTexture>>,
    /// The displays whose picture is being sent out.
    streams: HashMap<OutputId, RunningStream>,
    /// The streaming server NewQ itself runs for the streams that ask for it,
    /// on a thread of its own (made when first wanted).
    hosting_runner: Option<crate::mediamtx::Runner>,
    /// What the streams ask of it and since when, so that a change is acted on
    /// once it has stopped changing (typing a port restarts nothing), and what
    /// the runner was last told.
    hosting_seen: (Option<crate::mediamtx::Hosting>, Instant),
    hosting_sent: Option<crate::mediamtx::Hosting>,
    /// The network adapters, and when they were last looked for.
    adapters: (Option<Instant>, Vec<crate::streamlink::Adapter>),
    /// Streams that failed to start or stopped, by display, so they are not
    /// tried again until their settings change.
    stream_failed: HashMap<OutputId, (StreamOut, (u32, u32))>,
    /// What each stream was last asked to be and since when: a change is only
    /// acted on once it has stayed for `stream::SETTLE`, so typing an address
    /// doesn't start a stream at every letter.
    stream_seen: HashMap<OutputId, (StreamWant, Instant)>,
    /// Server streams waiting to be started again after they stopped.
    stream_retry: HashMap<OutputId, StreamRetry>,
    monitors: Vec<MonitorHandle>,
    /// What the system says each of `monitors` is.
    identities: Vec<crate::monitor::Identity>,
    /// The index in `monitors` of the primary display.
    primary: Option<usize>,
    /// Which display the main window was last logged as being on.
    control_logged: Option<Option<usize>>,
    /// When the app started, for how long to wait for the main window's display.
    started: Instant,
    /// The display the main window lives on, remembered while the displays
    /// are steady, so one being plugged in can't take the window away.
    home: HomeTracker<MonitorHandle>,
    /// The main window's own display is disconnected (see `control_for_outputs`).
    control_displaced: bool,
    /// When the set of displays last changed (not counting the first look).
    monitors_changed: Option<Instant>,
    /// When the main window was last put back on its display.
    last_homing: Instant,
    last_monitor_scan: Instant,
    /// A look at the MIDI ports and audio devices, running on a thread (asking
    /// the system for them can stall for a while).
    device_scan: Option<std::sync::mpsc::Receiver<DeviceList>>,
    last_tick: Instant,
    last_gpu_note: Instant,
    /// The splash screen while it is up, and when the main window's set-up is
    /// to begin (a moment after the splash is drawn, so it is on screen first).
    splash: Option<crate::splash::Splash>,
    start_main_window: Option<Instant>,
    /// When the clock triggers were last looked at.
    last_clock_look: Instant,
    /// When the unsaved show was last copied to its recovery file.
    last_autosave: Instant,
    /// When the web remote's page was last given the show's state.
    last_web_state: Instant,
    feedback: crate::feedback::Feedback,
    /// QLab-shaped OSC: its clients, replies and updates (`qlab::run`).
    qlab: crate::qlab::run::Qlab,
    /// The unattended-run log (`NEWQ_STATS`, see stats.rs).
    stats: Option<crate::stats::StatsLog>,
    /// Where the main loop's time went, named when it stalls.
    crumbs: crate::crumbs::Crumbs,
    /// The main thread's processor time when this cycle of the loop began.
    cycle_cpu: Option<Duration>,
    /// Where the show engine's time went, if its last tick was slow.
    engine_note: Option<String>,
    /// The slowest picture made this cycle: (instance, width, height, time,
    /// whether its texture was made then).
    slowest_upload: Option<(u64, u32, u32, Duration, bool)>,
    /// A presenter-style remote's keys (see `clicker`).
    clicker: Arc<crate::clicker::Shared>,
    /// Rouses the event loop (the remote-control threads and the system's
    /// screen-change notification use it).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The system's screen-change notification observer (Mac only).
    #[cfg(target_os = "macos")]
    screen_watch: Option<objc2::rc::Retained<objc2_foundation::NSObject>>,
    /// The modifier keys held, as an output window last heard (for its hotkeys).
    output_mods: winit::keyboard::ModifiersState,
    /// Holding the computer awake while outputs are open.
    show_awake: Option<crate::awake::KeepAwake>,
    awake_refreshed: Instant,
    /// Notices the computer sleeping (and says so in the log).
    sleep_watch: crate::awake::SleepWatch,
    /// The power source last said in the log.
    battery_logged: Option<Option<bool>>,
    /// How fast the main window is drawing.
    preview_meter: crate::fps::FpsMeter,
    /// Main-loop stalls the governor has already been told of.
    stalls_seen: u32,
    /// And each output window's new pictures and seen misses
    /// (`render::shown_totals`).
    shown_seen: [crate::preview_pace::Shown; crate::preview_pace::WINDOWS],
    /// And the engine's cues started and jumps landed (`Engine::jolts`).
    jolts_seen: u64,
    /// A picture layer was put up new since the governor last looked (a cue's
    /// first frame): its misses are the start's, not the previews'.
    layers_made: bool,
    /// When each output only the previews show last had its pictures uploaded.
    preview_uploads: HashMap<OutputId, Instant>,
    /// `NEWQ_PREVIEW_PRESSURE`: late frames to take the outputs as having.
    forced_pressure: Option<u32>,
    /// Measures for the statistics window while it is open, and whether it
    /// is writing a file.
    live_sampler: Option<(crate::stats::StatsLog, bool)>,
    /// The frame-rate label drawn on an output's picture, by output: the words
    /// it says and its texture.
    fps_labels: HashMap<OutputId, (String, Arc<LayerTexture>)>,
    /// Writes the pictures into their textures off the main thread (`upload`).
    uploader: Option<crate::upload::Uploader>,
    /// A layer was left out last pass because its first picture wasn't in
    /// its texture yet: draw again soon.
    uploads_waiting: bool,
    /// The 3D stage: its venue, scene, views and drawing thread (`stage_live`).
    stage: crate::stage_live::StageLive,
    /// The stage's thread is drawing, or its venue loading: come round soon.
    stage_busy: bool,
    /// Upload on the main thread as before (`NEWQ_UPLOADS_ON_MAIN=1`, or the
    /// thread could not be started).
    uploads_on_main: bool,
    /// When the uploads thread was last found stopped (`upload_restart_due`).
    uploads_restarted: Option<Instant>,
    /// `NEWQ_AUTOSTART`: press GO this long after starting, once.
    autostart: Option<Instant>,
    /// A recovery file from a session that didn't end properly, to offer once.
    pending_recovery: Option<PathBuf>,
    /// Whether something was playing at the previous tick.
    was_active: bool,
    /// Keep every output in the main window, opening no output windows (a
    /// way in when the displays are what stops NewQ starting).
    main_window_only: bool,
    /// Why the main window could not be opened, if it couldn't.
    start_failed: Option<String>,
    /// When a render thread that had stopped was last started again.
    render_restart: Option<Instant>,
    /// The show network (see `net`): its thread, and what it was last told
    /// of this computer's monitors and sound devices.
    net: crate::net::hub::Hub,
    net_told: crate::net::hub::LocalFacts,
    /// Playing together with the other computers (`app/play.rs`).
    play: play::Playing,
    /// The media manager (`net::media`) and the report last given the hub.
    media: crate::net::media::Manager,
    media_told: Option<crate::net::media::MediaReport>,
}

impl App {
    /// `wake` is called from remote-control threads to rouse the event loop.
    pub fn new(
        initial_show: Option<PathBuf>,
        main_window_only: bool,
        display: bool,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> App {
        // This computer's fonts are found on a thread now, not at the first
        // text cue that names one (`fonts::system`).
        crate::fonts::warm();
        let mut engine = Engine::new();
        let mut ui = UiState::default();
        let layout_dir = crate::crash::log_dir();
        ui.layout = crate::dock::Layout::load(&layout_dir);
        ui.prefs = crate::prefs::Prefs::load(&layout_dir);
        // 0.24's Multiview button becomes the previews' mode, once per layout
        // (the setting is written on, for 0.24, by `save_layout`).
        if ui.layout.take_old_multiview(ui.prefs.multiview)
            && let Err(e) = ui.layout.save(&layout_dir)
        {
            log::warn!("could not save the window layout: {e}");
        }
        crate::logging::set_level(ui.prefs.log_level);
        crate::media::video::set_hw_decode(ui.prefs.hw_decode);
        crate::output::set_scripts_allowed(ui.prefs.allow_scripts);
        ui.show_mode = ui.prefs.show_mode;
        ui.layout_dir = Some(layout_dir);
        let show = match initial_show {
            Some(path) => match Show::load(&path) {
                Ok(show) => {
                    crate::ui::note_opened(&mut ui, &show, Some(&path), &mut engine);
                    ui.show_path = Some(path);
                    show
                }
                Err(e) => {
                    engine.problem(format!("Could not open {}: {e:#}", path.display()));
                    Show::default()
                }
            },
            None => Show::default(),
        };
        engine.playhead = show.cues.first().map(|c| c.id);
        ui.selected = engine.playhead;
        // A display computer (`--display`) asks nothing, ever: an unsaved copy
        // left by a crash is for the computer that edits the show.
        let pending_recovery = if display {
            None
        } else {
            recovery::pending(ui.show_path.as_deref())
        };
        ui.check_media(&show);
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let remote = Remote::new({
            let wake = wake.clone();
            move || wake()
        });
        // A presenter-style remote's buttons come in as remote commands too.
        let (commands, wake_for_keys) = remote.sender();
        let clicker = crate::clicker::Shared::new(commands, wake_for_keys);
        if crate::clicker::AVAILABLE {
            crate::clicker::start_global(clicker.clone());
        }
        // Opens nothing on the network unless this computer was switched on.
        let net = crate::net::hub::Hub::start(crate::net::hub::HubConfig::from_env(), {
            let wake = wake.clone();
            move || wake()
        });
        ui.net = net.view();
        // Start at login only ever on someone's word: the first start of this
        // NewQ removes an entry an older one left (0.24.0 to 0.24.2 made them
        // by themselves), once, and says so; one ticked since is kept (on a
        // display computer written again with `--display` if it lacks it).
        // An entry that started NewQ plain on a display computer: this start
        // may be that login's, so it is display mode too.
        // The clean-up is done only where its having been done can be kept:
        // with settings that can't be saved, every start would remove again
        // an entry ticked since.
        let can_keep = ui.prefs.start_at_login_cleaned
            || ui.layout_dir.as_ref().is_some_and(|dir| {
                ui.prefs
                    .save(dir)
                    .map_err(|e| {
                        log::warn!(
                            "start at login: the settings of this computer can't be saved ({e}): an older NewQ's entry, if any, is left as it is"
                        )
                    })
                    .is_ok()
            });
        let looked = crate::autostart::look_at_start(
            crate::autostart::skip_clean_up(ui.prefs.start_at_login_cleaned, can_keep),
            ui.net.me.on
                && ui.net.me.adopted()
                && ui.net.me.role == crate::net::node::Role::Display,
        );
        let display = looked.display || display;
        if looked.cleaned && !ui.prefs.start_at_login_cleaned {
            ui.prefs.start_at_login_cleaned = true;
            if let Some(dir) = &ui.layout_dir
                && let Err(e) = ui.prefs.save(dir)
            {
                log::warn!("could not save the settings of this computer: {e}");
            }
        }
        if looked.removed {
            ui.login_note_since = Some(Instant::now());
            engine.log(crate::autostart::SWITCHED_OFF);
        }
        ui.start_at_login = crate::autostart::is_set();
        let follows = ui.net.me.on && ui.net.me.adopted();
        let open_kept = follows && ui.show_path.is_none();
        let mut app = App {
            play: Default::default(),
            net,
            net_told: Default::default(),
            media: crate::net::media::Manager::new(crate::net::media::manager::Config::from_env()),
            media_told: None,
            remote,
            clicker,
            wake,
            #[cfg(target_os = "macos")]
            screen_watch: None,
            output_mods: Default::default(),
            show_awake: None,
            awake_refreshed: Instant::now(),
            sleep_watch: crate::awake::SleepWatch::new(),
            battery_logged: None,
            remote_seen: (RemoteSettings::default(), Instant::now()),
            ltc_in: None,
            ltc_wanted: None,
            ltc_tried: None,
            handoff_looked: None,
            show,
            engine,
            ui,
            egui_ctx: egui::Context::default(),
            gpu: None,
            recovery: None,
            gpu_restarts: 0,
            display_handle: None,
            software: None,
            to_hardware: false,
            lose_gpu_at: std::env::var("NEWQ_LOSE_GPU_AFTER")
                .ok()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s >= 0.0)
                .map(|s| Instant::now() + Duration::from_secs_f64(s)),
            control: None,
            screens: HashMap::new(),
            targets: HashMap::new(),
            mapped_targets: HashMap::new(),
            mpcdi: Default::default(),
            mpcdi_targets: HashMap::new(),
            movable: MovablePieces::default(),
            line_up: Default::default(),
            align: Default::default(),
            closing: Vec::new(),
            popouts: Vec::new(),
            popout_stopping: Vec::new(),
            saved_layout: String::new(),
            last_layout_save: Instant::now(),
            textures: HashMap::new(),
            audition_textures: HashMap::new(),
            audition_uploaded: None,
            audition_was_active: false,
            audition_last: None,
            shaders: None,
            shaders_restarted: None,
            last_sizes: HashMap::new(),
            patterns: HashMap::new(),
            black: None,
            streams: HashMap::new(),
            hosting_runner: None,
            hosting_seen: (None, Instant::now()),
            hosting_sent: None,
            // (Not "a minute ago": taking time from an `Instant` panics when
            // the computer has been up for less, as at a start with the system.)
            adapters: (None, Vec::new()),
            stream_failed: HashMap::new(),
            stream_seen: HashMap::new(),
            stream_retry: HashMap::new(),
            monitors: Vec::new(),
            identities: Vec::new(),
            primary: None,
            control_logged: None,
            started: Instant::now(),
            home: HomeTracker::default(),
            control_displaced: false,
            monitors_changed: None,
            last_homing: Instant::now(),
            last_monitor_scan: Instant::now(),
            device_scan: None,
            last_tick: Instant::now(),
            last_gpu_note: Instant::now(),
            splash: None,
            start_main_window: None,
            last_clock_look: Instant::now(),
            last_autosave: Instant::now(),
            last_web_state: Instant::now(),
            feedback: crate::feedback::Feedback::new(),
            qlab: Default::default(),
            stats: crate::stats::StatsLog::from_env(&crate::crash::log_dir()),
            crumbs: crate::crumbs::Crumbs::new(),
            cycle_cpu: None,
            engine_note: None,
            slowest_upload: None,
            preview_meter: Default::default(),
            shown_seen: crate::render::shown_totals(),
            jolts_seen: 0,
            layers_made: false,
            preview_uploads: HashMap::new(),
            stalls_seen: crate::crumbs::stall_count(),
            forced_pressure: crate::preview_pace::forced_pressure(
                std::env::var("NEWQ_PREVIEW_PRESSURE").ok().as_deref(),
            ),
            live_sampler: None,
            fps_labels: HashMap::new(),
            uploader: None,
            uploads_waiting: false,
            stage: Default::default(),
            stage_busy: false,
            uploads_on_main: std::env::var_os("NEWQ_UPLOADS_ON_MAIN").is_some(),
            uploads_restarted: None,
            autostart: std::env::var("NEWQ_AUTOSTART").ok().and_then(|v| {
                let secs = if v == "1" {
                    5.0
                } else {
                    v.parse::<f64>().ok()?
                };
                Some(Instant::now() + Duration::from_secs_f64(secs.clamp(0.0, 3600.0)))
            }),
            pending_recovery,
            was_active: false,
            main_window_only,
            start_failed: None,
            render_restart: None,
        };
        app.play.display = display;
        if play::paired_display(&app.ui.net.me, display) {
            log::info!(
                "show network: a display computer opened as NewQ: the control window shows \
                 (NewQ Display, or its banner, opens display mode)"
            );
        }
        // A follower starts with the show its primary last gave it.
        if open_kept {
            app.play_load_kept();
        }
        app
    }

    fn scan_monitors(&mut self, event_loop: &ActiveEventLoop) {
        let found: Vec<MonitorHandle> = event_loop.available_monitors().collect();
        let changed = found != self.monitors;
        if changed {
            if !self.monitors.is_empty() {
                self.monitors_changed = Some(Instant::now());
            }
            for (i, m) in found.iter().enumerate() {
                log::info!(
                    "display {i}: {:?} {}x{} at {:?}, scale {}",
                    m.name(),
                    m.size().width,
                    m.size().height,
                    m.position(),
                    m.scale_factor()
                );
            }
        }
        self.monitors = found;
        let primary = event_loop.primary_monitor();
        self.primary = primary
            .as_ref()
            .and_then(|p| self.monitors.iter().position(|m| m == p));
        // Asked of the system when the set of monitors changes, not every look:
        // an answer that came and went would make a display come and go.
        if changed || self.identities.len() != self.monitors.len() {
            self.identities = self.monitors.iter().map(crate::monitor::identify).collect();
            // Said once each time the monitors change, in the status bar too.
            for (i, id) in self.identities.iter().enumerate() {
                if id.basic_driver {
                    let name = id
                        .title
                        .clone()
                        .or_else(|| self.monitors[i].name())
                        .unwrap_or_else(|| format!("Display {}", i + 1));
                    self.engine
                        .problem(crate::adapters::basic_driver_sentence(None, i, &name));
                }
            }
        }
        self.ui.monitors = self
            .monitors
            .iter()
            .enumerate()
            .map(|(i, m)| MonitorInfo {
                name: m.name().unwrap_or_else(|| format!("Display {}", i + 1)),
                model: self.identities[i].title.clone(),
                hardware: self.identities[i].hardware.clone(),
                size: (m.size().width, m.size().height),
                refresh_hz: m.refresh_rate_millihertz().map(|r| r as f32 / 1000.0),
                primary: primary.as_ref() == Some(m),
                basic_driver: self.identities[i].basic_driver,
            })
            .collect();
        self.scan_devices();
        self.last_monitor_scan = Instant::now();
    }

    /// Take what the device scan found, if it has finished.
    fn collect_devices(&mut self) {
        if let Some(rx) = &self.device_scan {
            match rx.try_recv() {
                Ok(found) => {
                    self.device_scan = None;
                    log_device_change("MIDI input", &self.ui.midi_ports, &found.midi_in);
                    log_device_change("MIDI output", &self.ui.midi_out_ports, &found.midi_out);
                    self.ui.midi_ports = found.midi_in;
                    self.ui.midi_out_ports = found.midi_out;
                    if let Some(devices) = found.audio {
                        log_device_change("audio output", &self.ui.audio_devices, &devices);
                        self.engine.audio.retry_failed(&devices);
                        self.ui.audition.retry_failed(&devices);
                        self.ui.audio_devices = devices;
                    }
                    if let Some(name) = found.audio_default {
                        self.ui.default_audio_device = name;
                    }
                    if let Some(devices) = found.audio_in {
                        log_device_change("audio input", &self.ui.audio_input_devices, &devices);
                        self.ui.audio_input_devices = devices;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.device_scan = None,
            }
        }
    }

    /// Start a device scan unless one is still running. Listing and opening
    /// audio devices can take a while; not during a show.
    fn scan_devices(&mut self) {
        self.collect_devices();
        if self.device_scan.is_some() {
            return;
        }
        let with_audio = !self.engine.is_active();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("device-scan".into())
            .spawn(move || {
                let _ = tx.send(DeviceList {
                    midi_in: remote::midi_inputs(),
                    midi_out: crate::output::midi_outputs(),
                    audio: with_audio.then(audio::output_devices),
                    audio_in: with_audio.then(audio::input_devices),
                    audio_default: with_audio.then(audio::default_output_name),
                });
            });
        if spawned.is_ok() {
            self.device_scan = Some(rx);
        }
    }

    /// How fast this computer's output window on monitor `i` draws (frames a
    /// second, while it draws continuously) and its late frames (thousandths).
    pub(super) fn drawing_on(&self, i: usize) -> (Option<f32>, Option<u32>) {
        let Some(s) = self.screens.get(&i) else {
            return (None, None);
        };
        let slot = usize::from(s.slot);
        let fps = crate::render::output_fps(slot);
        (fps, fps.map(|_| crate::render::output_late(slot)))
    }

    /// The show network: tell it this computer's monitors and sound devices
    /// when they change, pass on what the page asked, and take what it says.
    /// Never waits on the network.
    fn pass_net(&mut self) {
        use crate::net::hub::{LocalFacts, NetEvent};
        let facts = LocalFacts {
            monitors: self
                .ui
                .monitors
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let (drawing_fps, late_permille) = self.drawing_on(i);
                    crate::net::proto::MonitorReport {
                        identity: m.title().to_string(),
                        raw: m.name.clone(),
                        hardware: m.hardware.clone(),
                        size: m.size,
                        refresh_hz: m.refresh_hz,
                        // In whole frames, so the report changes only
                        // when the rate does.
                        drawing_fps: drawing_fps.map(f32::round),
                        late_permille,
                        basic_driver: m.basic_driver,
                    }
                })
                .collect(),
            audio_devices: self.ui.audio_devices.clone(),
            software: crate::gpu::drawing_in_software(),
        };
        if facts != self.net_told {
            self.net.set_local(facts.clone());
            self.net_told = facts;
        }
        for a in std::mem::take(&mut self.ui.net_requests) {
            self.net.ask(a);
        }
        for ev in self.net.take_events() {
            match ev {
                NetEvent::RoleChanged { role, .. } => {
                    let v = self.net.view();
                    let follows = v
                        .following
                        .as_ref()
                        .map(|f| format!(", run from {}", f.name))
                        .unwrap_or_default();
                    self.engine.log(format!(
                        "Show network: this computer is {}{follows}",
                        role.described()
                    ));
                }
                NetEvent::TookControl { from, took } => {
                    self.engine.log(if took.automatic {
                        format!(
                            "Show network: {from} wasn't heard for {:.1} s: this computer took \
                             control by itself (automatic takeover) and runs the show now",
                            took.quiet_ms as f64 / 1000.0
                        )
                    } else {
                        format!("Show network: this computer took control from {from}")
                    });
                }
                NetEvent::SteppedDown { by, took } => {
                    self.engine.log(format!(
                        "Show network: {by} took control{}; this computer is the backup now",
                        if took.is_some_and(|t| t.automatic) {
                            " by itself (automatic takeover)"
                        } else {
                            ""
                        }
                    ));
                }
                NetEvent::Identify { .. } => {
                    self.engine
                        .log("Show network: the primary asked this computer to show its name");
                }
                NetEvent::Message { from, msg } => {
                    // The media manager's messages.
                    let v = self.net.view();
                    if self.media.handle(from, &msg, &v) {
                        continue;
                    }
                    // ---- Playing together (stage 4a, `app/play.rs`) ----
                    self.play_message(from, msg);
                }
            }
        }
        self.pass_media();
        // ---- Playing together: the show to the followers ----
        self.play_send_show();
        // ---- Line-up's crosses (`app/lineup.rs`) ----
        self.line_up_pass();
        // ---- Camera alignment (`app/align.rs`) ----
        self.align_pass();
        if let Some(on) = self.ui.start_at_login_request.take() {
            self.set_start_at_login(on);
        }
        if std::mem::take(&mut self.ui.open_as_display_request) {
            self.open_as_display();
        }
        let now = self.net.view();
        if !Arc::ptr_eq(&now, &self.ui.net) {
            self.ui.net = now;
            if let Some(ctl) = &mut self.control {
                ctl.next_repaint = Some(Instant::now());
            }
        }
        // A waiting computer the open show names is added with no click.
        self.add_vouched();
    }

    // ---- The media manager (`net::media`) ----

    /// The media manager's pass: what side this computer is on, the order
    /// and the port to the others, this computer's report to the hub, and
    /// what the pages show. Never waits.
    fn pass_media(&mut self) {
        use crate::net::media::manager::{Frame, Outgoing};
        let net = self.net.view();
        let e = &mut self.engine;
        let at = crate::net::media::Positions {
            active_list: e.active_list,
            playhead: e.playhead,
            others: e.other_playheads(),
            timelines: e
                .timelines()
                .into_iter()
                .filter_map(|k| e.timeline_clock(k).map(|(_, pos)| (k, pos)))
                .collect(),
        };
        let ff = e.ff.clone();
        let show = &self.show;
        let show_dir = self.ui.show_path.as_deref().and_then(|p| p.parent());
        let mut dur = |c: &crate::show::Cue| e.cue_duration(show, c).flatten();
        let out = self.media.update(Frame {
            net: &net,
            show,
            show_dir,
            at,
            dur: &mut dur,
            ff: ff.as_ref(),
        });
        for o in out {
            match o {
                Outgoing::To(id, m) => self.net.send_to(id, m),
            }
        }
        for (id, m) in std::mem::take(&mut self.ui.media_requests) {
            self.net.send_to(id, m);
        }
        let report = self.media.report();
        if report != self.media_told {
            self.net.set_media(report.clone());
            self.media_told = report;
        }
        self.ui.media = self.media.view();
    }

    // ---- end of the media manager's ----

    /// Open the sound devices of the show's audio outputs, leaving out those
    /// given only to other computers of a show network.
    fn sync_audio_outputs(&mut self) {
        let me = self.ui.net.me.id;
        let runs_show = !self.ui.net.me.adopted();
        let placed: Vec<_> = self
            .show
            .audio_outputs
            .iter()
            .map(|o| (o.id, o.device_here(me, runs_show)))
            .collect();
        self.engine.audio.sync_placed(&placed);
    }

    /// Read LTC from the input and channel this computer has chosen while the
    /// show follows LTC, here only (a follower of a show network reads no
    /// timecode: the primary does, R21). One that can't be opened is tried
    /// again every few seconds (an interface plugged in later).
    fn sync_ltc(&mut self, now: Instant) {
        let wanted = (self.sends_here() && self.show.remote.ltc)
            .then(|| (self.ui.prefs.ltc_device.clone(), self.ui.prefs.ltc_channel));
        if wanted != self.ltc_wanted {
            self.ltc_in = None;
            self.ltc_tried = None;
            self.ltc_wanted = wanted.clone();
            self.ui.ltc_status = None;
        }
        let Some((device, channel)) = wanted else {
            return;
        };
        if let Some(l) = &self.ltc_in {
            let Some(e) = l.take_error() else {
                return;
            };
            self.engine.problem(e.clone());
            self.ui.ltc_status = Some(Err(e));
            self.ltc_in = None;
            self.ltc_tried = Some(now);
        }
        if self
            .ltc_tried
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(5))
        {
            return;
        }
        let first = self.ltc_tried.is_none();
        self.ltc_tried = Some(now);
        let (tx, wake) = self.remote.sender();
        match crate::media::ltc_in::LtcIn::start(device.as_deref(), channel, tx, wake) {
            Ok(l) => {
                self.ui.ltc_status = Some(Ok(format!(
                    "Reading channel {} of {}",
                    l.channel + 1,
                    l.device
                )));
                self.ltc_in = Some(l);
            }
            Err(e) => {
                let e = format!("LTC input: {e:#}");
                if first {
                    log::warn!("{e}");
                }
                self.ui.ltc_status = Some(Err(e));
            }
        }
    }

    /// Keep the OSC and MIDI listeners matching the show's settings, and act
    /// on what they have received.
    fn run_remote(&mut self, now: Instant) {
        if self.remote_seen.0 != self.show.remote {
            self.remote_seen = (self.show.remote.clone(), now);
        }
        let settled = now.duration_since(self.remote_seen.1) > Duration::from_millis(400);
        if settled {
            // A follower listens to nothing and sends no feedback: the primary
            // alone does (ruling R8), and what it hears reaches here as commands.
            let off = RemoteSettings::default();
            let remote = if self.sends_here() {
                &self.show.remote
            } else {
                &off
            };
            self.remote.sync(remote);
            self.feedback.set_target(&remote.osc_feedback);
            self.sync_ltc(now);
        }
        self.feedback.update(&self.show, &mut self.engine, now);
        self.ui.feedback_error = self.feedback.error.clone();
        self.ui.remote_status = self.remote.status.clone();
        if self.remote.web_running()
            && now.duration_since(self.last_web_state) >= Duration::from_millis(250)
        {
            self.last_web_state = now;
            self.remote
                .set_web_state(crate::web::snapshot_json(&self.show, &mut self.engine));
        }
        let heard_osc = self.run_osc(now);
        let commands = self.remote.drain();
        if commands.is_empty() {
            if heard_osc && let Some(ctl) = &mut self.control {
                ctl.next_repaint = Some(now);
            }
            return;
        }
        for c in commands {
            // (Running timecode is thirty of these a second, a fader as many.)
            if matches!(
                c,
                crate::remote::Command::Timecode(..)
                    | crate::remote::Command::Ltc(..)
                    | crate::remote::Command::Fader { .. }
            ) {
                log::trace!("remote: {c:?}");
            } else {
                log::info!("remote: {c:?}");
            }
            ui::run_remote(c, &mut self.show, &mut self.engine, &mut self.ui);
        }
        if let Some(ctl) = &mut self.control {
            ctl.next_repaint = Some(now);
        }
    }

    /// Answer and act on what OSC heard (QLab's way, `qlab::run`), and tell
    /// the clients that asked for updates. Whether anything was heard.
    fn run_osc(&mut self, now: Instant) -> bool {
        let port = self.remote.status.osc_port.unwrap_or(0);
        // At most `PER_PASS` a pass; more waiting asks for another pass soon.
        let events = self.remote.drain_osc();
        let heard = !events.is_empty() || self.remote.osc_waiting();
        let remote = &self.remote;
        let mut send = |peer, packet: &[u8]| remote.send_osc(peer, packet);
        self.qlab.run(
            events,
            &mut self.show,
            &mut self.engine,
            &mut self.ui,
            port,
            now,
            &mut send,
        );
        self.qlab
            .tick(&self.show, &mut self.engine, &self.ui, port, now, &mut send);
        for (peer, kept) in self.qlab.take_keeps() {
            self.remote.keep_osc(peer, kept);
        }
        heard
    }

    /// The displays have just changed, and the main window may be moved about
    /// by the system for a moment.
    fn displays_settling(&self) -> bool {
        self.monitors_changed
            .is_some_and(|t| t.elapsed() < HOME_GRACE)
    }

    /// The display the main window is on; while the displays are changing,
    /// the one it lives on, wherever the system has put it for now.
    fn control_monitor(&self) -> Option<usize> {
        // Its own display (home) counts while the displays are changing and
        // until the window has been somewhere else for a while: a lid closing
        // moves the window to the other display a moment before the system
        // says the first has gone.
        let home = self
            .home
            .home
            .clone()
            .filter(|_| self.displays_settling() || !self.home.settled_here(Instant::now()));
        home.or_else(|| {
            self.control
                .as_ref()
                .and_then(|c| c.window.current_monitor())
        })
        .and_then(|m| self.monitors.iter().position(|x| *x == m))
    }

    /// Keep the main window on the display it lives on when displays come
    /// and go. While steady, remember where it is; for a few seconds after a
    /// change, put it back if the system has moved it.
    fn keep_main_window_home(&mut self) {
        // A display computer's hidden window has no home to go back to (and
        // putting it back would bring it to the front).
        if self.is_display_computer() {
            return;
        }
        let Some(ctl) = &self.control else { return };
        let here = ctl.window.current_monitor();
        let home_connected = self
            .home
            .home
            .as_ref()
            .is_some_and(|h| self.monitors.contains(h));
        self.home
            .observe(here.as_ref(), Instant::now(), home_connected);
        if !self.displays_settling() {
            return;
        }
        let Some(home) = self.home.home.clone() else {
            return;
        };
        let at_home = here.as_ref() == Some(&home);
        if should_return_home(true, self.monitors.contains(&home), at_home)
            && self.last_homing.elapsed() > Duration::from_millis(500)
        {
            log::info!(
                "main window was moved off its display ({:?}); putting it back",
                here.as_ref().and_then(|m| m.name())
            );
            self.last_homing = Instant::now();
            ctl.window.set_minimized(false);
            ctl.window.set_outer_position(crate::monitor::window_origin(
                home.position(),
                home.scale_factor(),
            ));
            ctl.window.set_maximized(true);
            ctl.window.focus_window();
        }
    }

    /// Decide where each enabled output is drawn.
    fn route_outputs(&mut self) -> HashMap<OutputId, Option<Target>> {
        if self.main_window_only {
            return self.show.outputs.iter().map(|o| (o.id, None)).collect();
        }
        let keys = self.monitor_keys();
        let found = self.control_monitor();
        if self.control_logged != Some(found) {
            log::info!(
                "main window is on display {}",
                found.map_or("?".to_string(), |m| m.to_string())
            );
            self.control_logged = Some(found);
        }
        let Some(control) = self.control_for_outputs(found) else {
            // Not placed yet: no output windows until it is, so none lands on
            // top of it.
            return self.show.outputs.iter().map(|o| (o.id, None)).collect();
        };
        route_outputs(&self.show.outputs, &keys, control, self.ui.net.me.id)
    }

    /// The display outputs must keep clear of, as `control_for_routing` says
    /// it, except when the main window's own display has been disconnected
    /// (a laptop's lid closed): the system then puts the window on another
    /// display, which may be the one showing the output, and the output has
    /// the right to stay. The window comes home when its display does.
    fn control_for_outputs(&mut self, found: Option<usize>) -> Option<Option<usize>> {
        // A display computer has no control window to keep clear of.
        if self.is_display_computer() {
            return Some(None);
        }
        let displaced = control_displaced(
            self.home.home.is_some(),
            self.home
                .home
                .as_ref()
                .is_some_and(|h| self.monitors.contains(h)),
        );
        if self.control_displaced != displaced {
            self.control_displaced = displaced;
            log::info!(
                "{}",
                if displaced {
                    "the main window's display is gone: outputs stay where they are"
                } else {
                    "the main window's display is back"
                }
            );
        }
        if displaced {
            return Some(None);
        }
        control_for_routing(found, self.primary, self.started.elapsed())
    }

    /// The connected monitors as shows recognise them.
    fn monitor_keys(&self) -> Vec<MonitorKey> {
        ui::monitor_keys(&self.ui.monitors)
    }

    /// Settle the displays of a show that was just opened, once it is known
    /// which monitor the main window is on: give the outputs of an older show
    /// that were "automatic" a monitor, and let displays assigned before
    /// hardware ids were known learn theirs. After that nothing moves an
    /// output to another monitor.
    fn settle_displays(&mut self) {
        if self.main_window_only {
            return;
        }
        let found = self.control_monitor();
        let Some(control) = self.control_for_outputs(found) else {
            return;
        };
        let keys = self.monitor_keys();
        let mut notes = Vec::new();
        if self.show.needs_automatic_assignment() {
            notes.extend(self.show.assign_automatic_displays(&keys, control));
        }
        notes.extend(self.show.learn_hardware_ids(&keys, control));
        for note in notes {
            self.engine.log(format!("Displays: {note}"));
        }
    }

    fn create_screen(&mut self, event_loop: &ActiveEventLoop, monitor: usize) {
        let Some(gpu) = &self.gpu else { return };
        let Some(m) = self.monitors.get(monitor) else {
            return;
        };
        let mut attrs = Window::default_attributes()
            .with_title("NewQ output")
            .with_visible(!OUTPUTS_START_HIDDEN)
            .with_inner_size(LogicalSize::new(960.0, 540.0));
        if cfg!(target_os = "macos") {
            // Native fullscreen gets a Space of its own on that display, which
            // can take the main window out of sight. Cover the display
            // instead (below); the window just has to start on it.
            attrs = attrs
                .with_position(crate::monitor::window_origin(
                    m.position(),
                    m.scale_factor(),
                ))
                .with_decorations(false);
            #[cfg(target_os = "macos")]
            {
                attrs =
                    winit::platform::macos::WindowAttributesExtMacOS::with_has_shadow(attrs, false);
            }
        } else {
            attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(Some(m.clone()))));
        }
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.engine
                    .problem(format!("Could not open an output window: {e}"));
                return;
            }
        };
        #[cfg(target_os = "macos")]
        {
            // The window must be on the display it is to cover before it
            // is made to cover it.
            if window.current_monitor().as_ref() != Some(m) {
                log::warn!(
                    "output window started on {:?}, not {:?}; moving it",
                    window.current_monitor().and_then(|x| x.name()),
                    m.name()
                );
                window.set_outer_position(crate::monitor::window_origin(
                    m.position(),
                    m.scale_factor(),
                ));
            }
        }
        // The window covers its display above the menu bar (see `macwin`), which
        // keeps the menu bar and Dock off this display and no other. Simple
        // fullscreen, which does it for the whole app, is the fallback.
        #[cfg(target_os = "macos")]
        let pinned = crate::macwin::cover_display(&window, m);
        #[cfg(target_os = "macos")]
        if !pinned && !winit::platform::macos::WindowExtMacOS::set_simple_fullscreen(&*window, true)
        {
            log::warn!("simple fullscreen refused on display {monitor}; using native fullscreen");
            window.set_fullscreen(Some(Fullscreen::Borderless(Some(m.clone()))));
        }
        window.set_cursor_visible(false);
        let slot = (0..=u8::MAX)
            .find(|n| self.screens.values().all(|s| s.slot != *n))
            .unwrap_or(0);
        let (thread, size) = match start_output_thread(gpu, &window, slot) {
            Ok(started) => started,
            Err(e) => {
                self.engine
                    .problem(e.replace("{display}", &(monitor + 1).to_string()));
                return;
            }
        };
        log::info!(
            "output window on display {monitor} ({:?}): {}x{}, scale {}",
            m.name(),
            size.0,
            size.1,
            window.scale_factor()
        );
        if !OUTPUTS_START_HIDDEN {
            self.focus_after_output(&window);
        }
        self.screens.insert(
            monitor,
            ScreenWindow {
                window,
                thread: Some(thread),
                size,
                monitor: m.clone(),
                #[cfg(target_os = "macos")]
                pinned,
                #[cfg(target_os = "macos")]
                pin_failed: None,
                #[cfg(target_os = "macos")]
                last_pin: None,
                slot,
                outputs: Vec::new(),
                needs_redraw: true,
                sent: Vec::new(),
                maps_sent: Vec::new(),
                blend: EdgeBlend::default(),
                precision: crate::show::Precision::default(),
                hdr: crate::deep::Hdr::default(),
                monitor_hdr: crate::deep::MonitorHdr::Unknown,
                hdr_read: None,
                title: String::new(),
                shown: !OUTPUTS_START_HIDDEN,
                created: Instant::now(),
            },
        );
    }

    /// A new fullscreen window takes the focus (and on a Mac, its own Space):
    /// bring the controls back in front (not a display computer's hidden
    /// window); a display computer's keys (the quit key) go to its outputs.
    fn focus_after_output(&self, window: &Window) {
        if self.is_display_computer() {
            window.focus_window();
        } else if let Some(ctl) = &self.control {
            ctl.window.focus_window();
        }
    }

    /// Show the output windows that started hidden once each has drawn at
    /// its display's size (`output_ready_to_show`).
    fn show_drawn_outputs(&mut self) {
        let mut shown = Vec::new();
        for (m, s) in &mut self.screens {
            if s.shown {
                continue;
            }
            let presented = s.thread.as_ref().and_then(|t| t.presented_size());
            let display = (s.monitor.size().width, s.monitor.size().height);
            if output_ready_to_show(presented, display, s.created.elapsed()) {
                s.shown = true;
                s.window.set_visible(true);
                log::info!(
                    "output window on display {m} shown ({})",
                    match presented {
                        Some((w, h)) => format!("drew {w}x{h}"),
                        None => "nothing drawn yet".into(),
                    }
                );
                shown.push(s.window.clone());
            }
        }
        for w in shown {
            self.focus_after_output(&w);
        }
    }

    /// Let go of every texture made for the outputs (the layers', the test
    /// patterns, the frame-rate labels and the display computers' cards), so
    /// each is made and written again: the device they were on is gone, or the
    /// uploads thread that was to write them died.
    fn forget_pictures(&mut self) {
        self.textures.clear();
        self.audition_textures.clear();
        // (It drew on the device that went: a new one is started with the next.)
        self.shaders = None;
        self.patterns.clear();
        self.black = None;
        self.fps_labels.clear();
        self.play.cards.clear();
        for screen in self.screens.values_mut() {
            screen.needs_redraw = true;
        }
    }

    /// Notice a lost graphics device and give every window a new one: stop the
    /// render threads, then start a device, surfaces and threads afresh.
    fn watch_gpu(&mut self) {
        if let (Some(at), Some(gpu)) = (self.lose_gpu_at, &self.gpu)
            && Instant::now() >= at
        {
            self.lose_gpu_at = None;
            log::warn!("destroying the graphics device, as asked");
            gpu.device.destroy();
        }
        // The loss is reported when the device is polled: the upload thread
        // does it (a poll waits for the locks the render threads hold), unless
        // it hasn't for a while (stuck in a write to a dying driver).
        if let Some(gpu) = &self.gpu
            && self
                .uploader
                .as_ref()
                .is_none_or(|u| !u.polled_within(UPLOADER_POLL_PATIENCE))
        {
            let _ = gpu.device.poll(wgpu::PollType::Poll);
        }
        if self.recovery.is_none() {
            self.watch_software();
        }
        let lost = self.gpu.as_ref().and_then(|g| g.lost.why());
        if self.recovery.is_none() && self.gpu.is_some() && (lost.is_some() || self.to_hardware) {
            let to_hardware = lost.is_none();
            self.to_hardware = false;
            if let Some(why) = lost {
                crate::gpu::note_device_lost();
                // A loss is a new situation: earlier failed switches (or
                // giving up on a card that couldn't draw) don't count.
                self.software = None;
                self.engine.problem(format!(
                    "The graphics device was lost ({why}): the graphics driver probably restarted or was updated. Restarting the displays"
                ));
            } else {
                self.engine
                    .log("A graphics card is offered again: moving the displays back onto it");
            }
            let mut stopping = Vec::new();
            if let Some(ctl) = &mut self.control {
                stopping.extend(ctl.thread.take().map(ControlThread::quit));
            }
            // Pop-outs are opened again from the layout on the new device.
            for mut p in self.popouts.drain(..) {
                stopping.extend(p.thread.take().map(ControlThread::quit));
            }
            for screen in self.screens.values_mut() {
                stopping.extend(screen.thread.take().map(OutputThread::quit));
                screen.sent.clear();
                screen.needs_redraw = true;
            }
            // The 3D stage's thread, targets and pictures were on it too.
            stopping.extend(self.stage.forget_device(&mut self.ui.stage));
            self.recovery = Some(GpuRecovery {
                stopping,
                since: Instant::now(),
                last_try: None,
                warned: false,
                to_hardware,
            });
            self.gpu = None;
            // Everything on the old device is gone with it, streams included
            // (they start again once there is a new device).
            self.stop_streams();
            self.forget_pictures();
            self.mapped_targets.clear();
            self.mpcdi.forget_gpu();
            self.mpcdi_targets.clear();
            self.uploader = None;
        }
        let Some(rec) = &mut self.recovery else {
            return;
        };
        if rec.stopping.iter().any(|h| !h.is_finished()) {
            if !rec.warned && rec.since.elapsed() > Duration::from_secs(5) {
                rec.warned = true;
                log::warn!("a render thread is slow to stop on the lost device");
            }
            return;
        }
        if rec
            .last_try
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        rec.last_try = Some(Instant::now());
        let Some(ctl) = &mut self.control else {
            return;
        };
        // A new instance each time: an old one's list of adapters is the
        // system's when it was made (Windows), so it never sees the card back.
        // After a loss, a software renderer only once the card has had a
        // moment to return. Moving to a card that was seen: whatever is
        // there now at once (the look can't tell whether the card draws to
        // the window; if it can't, that costs one blink, not seconds dark).
        let allow_software =
            rec.to_hardware || crate::adapters::settles_for_software(rec.since.elapsed());
        let instance = crate::gpu::instance_for(self.display_handle.clone());
        let (gpu, surface) = match Gpu::new(instance, ctl.window.clone(), allow_software) {
            Ok(made) => made,
            Err(e) => {
                // The driver may need a moment; keep trying.
                log::warn!("no graphics device yet: {e:#}");
                return;
            }
        };
        let to_hardware = rec.to_hardware;
        let size = ctl.window.inner_size();
        let Some(config) = gpu.surface_config(&surface, (size.width, size.height)) else {
            log::warn!("the new graphics device can't draw to the main window");
            return;
        };
        gpu.configure(&surface, &config);
        ctl.thread = match ControlThread::spawn(gpu.clone(), ctl.window.clone(), surface, config) {
            Ok(t) => Some(t),
            Err(e) => {
                log::warn!("could not start drawing the main window: {e}");
                return;
            }
        };
        ctl.next_repaint = Some(Instant::now());
        // The new renderer has none of the textures egui sent the old one
        // (its fonts); asking for the fonts again sends the lot.
        // (Setting the very same fonts does nothing, so each restart adds an
        // empty font family of its own to make them different.)
        let mut fonts = ui::fonts();
        self.gpu_restarts += 1;
        fonts.families.insert(
            egui::FontFamily::Name(format!("restart-{}", self.gpu_restarts).into()),
            Vec::new(),
        );
        self.egui_ctx.set_fonts(fonts);
        for (monitor, screen) in &mut self.screens {
            match start_output_thread(&gpu, &screen.window, screen.slot) {
                Ok((thread, size)) => {
                    screen.thread = Some(thread);
                    screen.size = size;
                }
                Err(e) => self
                    .engine
                    .log(e.replace("{display}", &(monitor + 1).to_string())),
            }
        }
        self.recovery = None;
        self.engine.log("The graphics device was restarted");
        self.note_gpu_kind(&gpu, to_hardware);
        self.gpu = Some(gpu);
    }

    /// After a device was made: drawing in software is said loudly and the
    /// look for a card begins (or goes on); back on a card, that is said too.
    fn note_gpu_kind(&mut self, gpu: &Gpu, to_hardware: bool) {
        let name = gpu.adapter.get_info().name;
        if gpu.is_software() {
            let watch = self.software.get_or_insert_with(SoftwareWatch::new);
            if to_hardware {
                watch.failed = crate::adapters::failed_switch(
                    watch.failed,
                    crate::gpu::drawing_in_software().is_some_and(|s| s.lost),
                );
                watch.last_switch = Some(Instant::now());
                match crate::adapters::after_failed_switches(watch.failed) {
                    Some(wait) => log::warn!(
                        "the graphics card offered could not draw the windows ({} tries); trying again in {} s at the soonest",
                        watch.failed,
                        wait.as_secs()
                    ),
                    None => log::warn!(
                        "the graphics card offered could not draw the windows: staying in software (restart NewQ to try again)"
                    ),
                }
            }
            let said = crate::gpu::drawing_in_software()
                .map(|s| s.sentence("This computer"))
                .unwrap_or_else(|| format!("This computer is drawing in software ({name})"));
            self.engine.problem(said);
        } else if self.software.take().is_some() {
            self.engine.log(format!(
                "Back on the graphics card ({name}): pictures are drawn at full speed again"
            ));
        }
    }

    /// While drawing in software, look for a graphics card every few seconds
    /// (on a thread) and, when one is offered, rebuild onto it (`to_hardware`,
    /// the same way as after a loss). Never waits.
    fn watch_software(&mut self) {
        let Some(w) = &mut self.software else {
            return;
        };
        if let Some((look, began)) = &w.look {
            if !look.is_finished() {
                if !w.slow_look_said && began.elapsed() > Duration::from_secs(30) {
                    w.slow_look_said = true;
                    log::warn!("looking for a graphics card has taken over 30 s");
                }
                return;
            }
            let found = w
                .look
                .take()
                .and_then(|(h, _)| h.join().ok())
                .unwrap_or_default();
            w.looked = Some(Instant::now());
            let since = w.last_switch.map(|t| t.elapsed());
            if crate::adapters::switch_back(true, !found.is_empty(), w.failed, since) {
                log::warn!(
                    "a graphics card is offered again ({}); rebuilding the displays onto it",
                    found.join(", ")
                );
                self.to_hardware = true;
            } else if !found.is_empty()
                && crate::adapters::after_failed_switches(w.failed).is_none()
                && !w.gave_up_said
            {
                w.gave_up_said = true;
                log::warn!(
                    "a graphics card is offered ({}) but the displays could not be drawn with it {} times: staying in software; restart NewQ to try again",
                    found.join(", "),
                    w.failed
                );
            } else {
                log::debug!("looked for a graphics card: {found:?}");
            }
            return;
        }
        let Some(every) =
            crate::adapters::look_every(w.since.elapsed(), crate::gpu::lost_this_run())
        else {
            if !w.stopped_said {
                w.stopped_said = true;
                log::info!(
                    "no graphics card has been offered since NewQ started in software: no longer looking (restart NewQ to look again)"
                );
            }
            return;
        };
        let due = w.looked.is_none_or(|t| t.elapsed() >= every);
        if !due || crate::adapters::after_failed_switches(w.failed).is_none() {
            return;
        }
        match std::thread::Builder::new()
            .name("gpu-look".into())
            .spawn(|| {
                crate::crash::catch_expected(crate::gpu::hardware_offered).unwrap_or_default()
            }) {
            Ok(h) => w.look = Some((h, Instant::now())),
            Err(e) => {
                log::warn!("could not start looking for a graphics card: {e}");
                w.looked = Some(Instant::now());
            }
        }
    }

    /// Put each output window back over its display if the system has
    /// moved it. A lid closing and opening rearranges the displays, and an
    /// output window left where it was ends up on the wrong one. Costs two
    /// system calls per window; a window is only touched when it is wrong.
    #[cfg(target_os = "macos")]
    fn pin_outputs(&mut self) {
        for (m, screen) in &mut self.screens {
            Self::pin_screen(*m, screen, "found by the loop");
        }
    }

    /// The same for one window, at the moment the system moved or resized it.
    #[cfg(target_os = "macos")]
    fn pin_output(&mut self, m: usize) {
        if let Some(screen) = self.screens.get_mut(&m) {
            Self::pin_screen(m, screen, "moved by the system");
        }
    }

    #[cfg(target_os = "macos")]
    fn pin_screen(m: usize, screen: &mut ScreenWindow, why: &str) {
        if !screen.pinned || !crate::monitor::pin_allowed(screen.last_pin.map(|t| t.elapsed())) {
            return;
        }
        let Some((window, display)) = crate::macwin::frames(&screen.window, &screen.monitor) else {
            return;
        };
        if !crate::monitor::should_pin(window, display, screen.pin_failed) {
            return;
        }
        let began = Instant::now();
        let done = crate::macwin::cover_display(&screen.window, &screen.monitor);
        let after = crate::macwin::frames(&screen.window, &screen.monitor);
        let covers = after
            .and_then(|(w, d)| {
                d.map(|d| crate::monitor::rect_covers(w, d, crate::monitor::COVER_TOLERANCE))
            })
            .unwrap_or(false);
        log::info!(
            "output window {m} {why}: was {window:?}, put back in {} ms, now {:?} (display {display:?})",
            began.elapsed().as_millis(),
            after.map(|(w, _)| w)
        );
        screen.last_pin = Some(Instant::now());
        // The pointer shows again when the system moves windows about.
        screen.window.set_cursor_visible(false);
        crate::macwin::hide_pointer();
        screen.pin_failed = if done && covers { None } else { display };
        if screen.pin_failed.is_some() {
            log::warn!("output window {m} would not go back over its display; leaving it");
        }
        screen.needs_redraw = true;
    }

    /// Hide the pointer on every output window again, and until the mouse
    /// moves: the system shows it when the displays are rearranged.
    #[cfg(target_os = "macos")]
    fn hide_output_pointers(&mut self) {
        if self.screens.is_empty() {
            return;
        }
        for screen in self.screens.values() {
            screen.window.set_cursor_visible(false);
        }
        crate::macwin::hide_pointer();
    }

    #[cfg(not(target_os = "macos"))]
    fn hide_output_pointers(&mut self) {}

    #[cfg(not(target_os = "macos"))]
    fn pin_outputs(&mut self) {}

    #[cfg(not(target_os = "macos"))]
    fn pin_output(&mut self, _m: usize) {}

    /// Tell the key watcher what the settings say, take what it learned, and
    /// pass the settings page's requests to it.
    fn sync_clicker(&mut self) {
        let p = &self.ui.prefs;
        self.clicker.set(p.clicker_on, p.clicker_go, p.clicker_back);
        if let Some(button) = self.ui.clicker_learn_request.take() {
            self.clicker.learn(button);
        }
        if std::mem::take(&mut self.ui.clicker_cancel_learning) {
            self.clicker.cancel_learning();
        }
        if let Some((button, code)) = self.clicker.take_learned() {
            match button {
                crate::clicker::Button::Go => self.ui.prefs.clicker_go = Some(code),
                crate::clicker::Button::Back => self.ui.prefs.clicker_back = Some(code),
            }
            if let Some(dir) = &self.ui.layout_dir
                && let Err(e) = self.ui.prefs.save(dir)
            {
                log::warn!("could not save the settings of this computer: {e}");
            }
            self.engine.log(format!(
                "Remote button learned for {}: key code {code:#x}",
                match button {
                    crate::clicker::Button::Go => "GO",
                    crate::clicker::Button::Back => "Back",
                }
            ));
            if let Some(ctl) = &mut self.control {
                ctl.next_repaint = Some(Instant::now());
            }
        }
        self.ui.clicker_learning = self.clicker.learning();
        self.ui.clicker_global = self.clicker.global_ok();
        self.ui.clicker_status = self.clicker.status();
    }

    /// The keys of a presenter remote, where nothing can watch them from
    /// outside: only while one of NewQ's windows has the focus.
    fn clicker_in_window(&self, key: &KeyEvent) {
        if self.clicker.global_ok() {
            return;
        }
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        {
            use winit::platform::scancode::PhysicalKeyExtScancode;
            if let Some(code) = key.physical_key.to_scancode() {
                self.clicker.key(code, key.state == ElementState::Pressed);
            }
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        let _ = key;
    }

    /// While a display is showing: hold the computer awake (unless turned off
    /// in the settings), say in the log if it slept anyway, and know whether
    /// it is on battery, which a closed lid can't survive.
    fn keep_awake_for_outputs(&mut self) {
        let open = !self.screens.is_empty();
        #[cfg(target_os = "macos")]
        crate::freeze::watch(open);
        let slept = self
            .sleep_watch
            .check(Instant::now(), std::time::SystemTime::now());
        if let (true, Some(gap)) = (open, slept) {
            let secs = gap.as_secs();
            log::warn!("the computer slept for about {secs} s while outputs were open");
            self.engine.log(format!(
                "The computer slept for about {secs} s while a display was showing"
            ));
        }
        let want = open && !self.ui.prefs.let_computer_sleep;
        match (want, self.show_awake.is_some()) {
            (true, false) => {
                let hold = crate::awake::KeepAwake::new("NewQ is showing on a display");
                log::info!(
                    "holding the computer awake while outputs are open ({})",
                    hold.how()
                );
                self.show_awake = Some(hold);
                self.awake_refreshed = Instant::now();
            }
            (false, true) => {
                self.show_awake = None;
                log::info!("let the computer sleep again");
            }
            (true, true) if self.awake_refreshed.elapsed() > Duration::from_secs(5) => {
                if let Some(hold) = &self.show_awake {
                    hold.refresh();
                }
                self.awake_refreshed = Instant::now();
            }
            _ => {}
        }
        self.ui.keeping_awake = self.show_awake.as_ref().is_some_and(|h| h.held());

        if open {
            crate::power::start_watching();
        }
        let battery = if open {
            crate::power::on_battery()
        } else {
            None
        };
        if open && battery.is_some() && self.battery_logged != Some(battery) {
            log::info!(
                "{}: {}",
                if self.battery_logged.is_none() {
                    "outputs opened"
                } else {
                    "the power source changed"
                },
                match battery {
                    Some(true) => "on battery power",
                    _ => "on mains power",
                }
            );
            self.battery_logged = Some(battery);
        }
        if !open {
            self.battery_logged = None;
        }
        self.ui.on_battery = battery == Some(true);
    }

    fn close_screen(&mut self, monitor: usize) {
        if let Some(screen) = self.screens.remove(&monitor)
            && let (window, Some(handle)) = screen.close()
        {
            log::info!("output window on display {monitor} closed");
            // Give the menu bar and Dock back before the window goes.
            #[cfg(target_os = "macos")]
            winit::platform::macos::WindowExtMacOS::set_simple_fullscreen(&*window, false);
            window.set_visible(false);
            self.closing.push((window, handle));
        }
    }

    /// Open, update or close fullscreen windows to match where outputs should be.
    fn reconcile_outputs(&mut self, event_loop: &ActiveEventLoop) {
        let routes = self.route_outputs();
        // Outputs per display, bottom first: those filling the display, then
        // sub displays in list order.
        let mut per_screen = BTreeMap::<usize, Vec<_>>::new();
        self.targets.clear();
        for (oi, o) in self.show.outputs.iter().enumerate() {
            let Some(Some(t)) = routes.get(&o.id) else {
                continue;
            };
            // Whole displays go underneath, then sub displays in list order.
            let order = usize::from(o.is_sub_display());
            per_screen
                .entry(t.monitor)
                .or_default()
                .push(((order, oi), o.id));
            self.targets.insert(o.id, *t);
        }
        // A display computer: every monitor has a window, whether or not the
        // show gives it a display yet (one with none shows its card).
        for m in play::display_windows(
            self.is_display_computer(),
            self.main_window_only,
            self.monitors.len(),
        ) {
            per_screen.entry(m).or_default();
        }
        // A display whose number changed because another went (a laptop's lid
        // closing) keeps its window: closing it and opening another leaves the
        // desktop showing and flashes.
        let have: Vec<(usize, &MonitorHandle)> =
            self.screens.iter().map(|(m, w)| (*m, &w.monitor)).collect();
        let moves = renumbered(&have, &self.monitors);
        if !moves.is_empty() {
            let mut taken: Vec<(usize, ScreenWindow)> = Vec::new();
            for (from, to) in &moves {
                if let Some(w) = self.screens.remove(from) {
                    taken.push((*to, w));
                }
            }
            for (to, w) in taken {
                self.screens.insert(to, w);
            }
        }
        // Close windows on displays with nothing left to show, or that changed.
        let stale: Vec<usize> = self
            .screens
            .iter()
            .filter(|(m, w)| {
                !per_screen.contains_key(m) || self.monitors.get(**m) != Some(&w.monitor)
            })
            .map(|(m, _)| *m)
            .collect();
        for m in stale {
            self.close_screen(m);
        }
        for (m, mut list) in per_screen {
            list.sort_by_key(|(k, _)| *k);
            let ids: Vec<OutputId> = list.into_iter().map(|(_, id)| id).collect();
            if !self.screens.contains_key(&m) {
                self.create_screen(event_loop, m);
            }
            if let Some(screen) = self.screens.get_mut(&m) {
                let names: Vec<&str> = ids
                    .iter()
                    .filter_map(|id| self.show.output(*id))
                    .map(|o| o.name.as_str())
                    .collect();
                let title = format!("NewQ: {}", names.join(", "));
                if screen.title != title {
                    screen.window.set_title(&title);
                    screen.title = title;
                }
                if screen.outputs != ids {
                    screen.outputs = ids;
                    screen.needs_redraw = true;
                }
            }
        }

        self.ui.routes.clear();
        for cfg in self.show.outputs.iter().filter(|o| o.enabled) {
            let route = match self.targets.get(&cfg.id) {
                None => OutputRoute::MainWindow,
                Some(t) => {
                    let display = self
                        .ui
                        .monitors
                        .get(t.monitor)
                        .map(|x| x.title().to_string())
                        .unwrap_or_default();
                    if cfg.is_sub_display() {
                        OutputRoute::SubDisplay {
                            name: cfg.name.clone(),
                            display,
                        }
                    } else {
                        OutputRoute::Display(display)
                    }
                }
            };
            self.ui.routes.insert(cfg.id, route);
        }
        let keys = self.monitor_keys();
        let control = self.control_monitor();
        self.ui.control_monitor = control;
        self.ui.display_states = self
            .show
            .outputs
            .iter()
            .filter(|o| !o.is_sub_display() && o.is_on(self.ui.net.me.id))
            .map(|d| {
                (
                    d.id,
                    display_state(d.monitor.as_ref(), d.twins, &keys, control),
                )
            })
            .collect();
        self.ui.sub_monitors = self
            .show
            .outputs
            .iter()
            .filter_map(|o| match self.ui.display_states.get(&o.within?)? {
                DisplayState::Connected(m) | DisplayState::OnMainWindowDisplay(m) => {
                    Some((o.id, *m))
                }
                _ => None,
            })
            .collect();
        // Cues sent to a display whose monitor isn't there keep playing, to
        // nothing; the UI says so until it is back.
        self.ui.dark_outputs = self
            .show
            .outputs
            .iter()
            .filter(|o| o.enabled)
            .filter(|o| {
                let display = o.within.unwrap_or(o.id);
                self.ui.display_states.get(&display) == Some(&DisplayState::Missing)
            })
            .map(|o| o.id)
            .collect();

        // Decode at the size each output is shown at. Outputs in the main
        // window decode at the default (1080p) size.
        let mut sizes: HashMap<OutputId, (u32, u32)> = self
            .targets
            .iter()
            .filter_map(|(id, t)| Some((*id, t.area.size_on(self.screens.get(&t.monitor)?.size))))
            .collect();
        // A picture given a size of its own (one that projectors share) is
        // decoded at that size, monitor or not.
        for o in &self.show.outputs {
            if let Some(size) = o.picture {
                sizes.insert(o.id, size);
            }
        }
        // A display whose monitor has gone keeps the size it had, so what
        // plays meanwhile is ready for it when it is back.
        self.last_sizes.extend(sizes.iter().map(|(k, v)| (*k, *v)));
        self.last_sizes
            .retain(|id, _| self.ui.dark_outputs.contains(id) || sizes.contains_key(id));
        for (id, size) in &self.last_sizes {
            sizes.entry(*id).or_insert(*size);
        }
        self.engine.output_sizes = sizes;
        // (None on a card that reads no 16-bit textures: 8 bits, as always.)
        let reads_deep = self.gpu.as_ref().is_some_and(Gpu::reads_deep);
        self.engine.deep_outputs = self
            .show
            .outputs
            .iter()
            .filter(|o| reads_deep && self.show.decodes_deep(o.id))
            .map(|o| o.id)
            .collect();
        // Release windows once their render thread has dropped the surface.
        self.closing.retain(|(_, h)| !h.is_finished());
    }

    /// Ask for the streaming server inside NewQ to run, change or stop, as the
    /// streams that are on want, and report how it is doing to the UI. The
    /// server itself is started and stopped on its own thread. Returns what the
    /// streams that run it must be made to agree on (`mediamtx::align`).
    fn update_hosting(&mut self) -> Option<crate::mediamtx::Plan> {
        use crate::mediamtx::{Runner, Status};
        use crate::show::StreamKind;
        // Ticking "Run the server in NewQ" (or its Allow button) allows it here.
        if self.ui.hosting_allow_request.take() && !self.ui.prefs.allow_hosting {
            self.ui.prefs.allow_hosting = true;
            if let Some(dir) = &self.ui.layout_dir
                && let Err(e) = self.ui.prefs.save(dir)
            {
                log::warn!("could not save the settings of this computer: {e}");
            }
        }
        // The streams that are sent (the same ones `update_streams` starts).
        let kinds: Vec<StreamKind> = self
            .show
            .outputs
            .iter()
            .filter(|o| self.may_stream(o))
            .filter(|_| self.sends_here())
            .filter_map(|o| o.stream.as_ref().filter(|s| s.enabled))
            .map(|s| s.kind.clone())
            .collect();
        let hosts = kinds.iter().any(|k| {
            matches!(
                k,
                StreamKind::Server {
                    host_here: true,
                    ..
                }
            )
        });
        if hosts
            && self
                .adapters
                .0
                .is_none_or(|t| t.elapsed() > Duration::from_secs(5))
        {
            self.adapters = (Some(Instant::now()), crate::streamlink::adapters());
        }
        let plan = hosts
            .then(|| crate::mediamtx::plan(kinds.iter(), &self.adapters.1))
            .flatten();
        // What may run: not with an adapter that isn't there (the server would
        // listen on every adapter instead), and not before this computer has
        // been allowed.
        let missing_adapter = plan
            .as_ref()
            .is_some_and(|p| !p.adapter.is_empty() && p.hosting.listen.is_none());
        let allowed = self.ui.prefs.allow_hosting;
        let desired = plan
            .as_ref()
            .filter(|_| !missing_adapter && allowed)
            .map(|p| p.hosting);
        if self.hosting_seen.0 != desired {
            self.hosting_seen = (desired, Instant::now());
        }
        // A runner whose thread has ended by itself (a panic, which left its
        // report) is replaced, and told again what is wanted.
        if self.hosting_runner.as_ref().is_some_and(|r| !r.is_alive()) {
            log::warn!("the streaming server's thread stopped; starting it again");
            self.hosting_runner = None;
            self.hosting_sent = None;
        }
        let settled = desired.is_none() || self.hosting_seen.1.elapsed() >= Duration::from_secs(1);
        if settled && self.hosting_sent != desired {
            if desired.is_some() || self.hosting_runner.is_some() {
                self.hosting_runner
                    .get_or_insert_with(|| Runner::start(crate::crash::log_dir().join("mediamtx")))
                    .want(desired);
            }
            self.hosting_sent = desired;
        }
        self.ui.hosting = match &plan {
            None => Status::Off,
            Some(p) if missing_adapter => Status::Failed(format!(
                "the network adapter {} isn't connected: choose another, or Automatic",
                p.adapter
            )),
            Some(_) if !allowed => Status::NotAllowed,
            Some(_) => self
                .hosting_runner
                .as_ref()
                .map_or(Status::Off, Runner::status),
        };
        plan
    }

    /// Stop every stream, without waiting for them.
    fn stop_streams(&mut self) {
        // (Not the streaming server NewQ runs: it doesn't use the graphics
        // device, and dropping its runner here would wait on this thread for
        // its worker. `update_hosting` keeps it as the show wants.)
        for (_, running) in self.streams.drain() {
            let _ = std::thread::Builder::new()
                .name("stream-stop".into())
                .spawn(move || running.thread.stop());
        }
    }

    /// Start, restart and stop the streams the show asks for, and give each
    /// the picture it is to send: the display's own picture on its own canvas,
    /// without the shaping a projector needs.
    /// The black the displays' masters cover them with (`master_cover`),
    /// once it is on the graphics card.
    fn black_texture(&mut self, gpu: &Gpu) -> Option<Arc<LayerTexture>> {
        let black = self.black.get_or_insert_with(|| {
            let tex = Arc::new(LayerTexture::new_rgba(gpu, 2, 2));
            upload::first(
                self.uploader.as_ref(),
                gpu,
                &tex,
                upload::Kind::Rgba,
                &[0, 0, 0, 255].repeat(4),
            );
            tex
        });
        black.is_filled().then(|| black.clone())
    }

    fn update_streams(
        &mut self,
        groups: &HashMap<OutputId, OutputGroup>,
        mapped: &HashMap<(OutputId, crate::mapped::MapUse), crate::mapped::MappedFrame>,
        mpcdi_content: &HashMap<OutputId, Vec<OutputLayer>>,
    ) {
        let plan = self.update_hosting();
        let Some(gpu) = self.gpu.clone() else { return };
        let wanted: HashMap<OutputId, (StreamOut, (u32, u32))> = self
            .show
            .outputs
            .iter()
            .filter(|o| self.may_stream(o))
            // Streams and recordings are the primary's (R8).
            .filter(|_| self.sends_here())
            .filter_map(|o| {
                let mut s = o.stream.as_ref().filter(|s| s.enabled)?.clamped();
                if let Some(p) = &plan {
                    crate::mediamtx::align(&mut s.kind, p);
                }
                let size = crate::stream::size_for(self.stream_picture(o.id), s.height);
                Some((o.id, (s, size)))
            })
            .collect();
        // Hold a change back until it has stopped changing.
        let mut wanted = wanted;
        let running: HashMap<OutputId, (StreamOut, (u32, u32))> = self
            .streams
            .iter()
            .map(|(id, r)| (*id, (r.config.clone(), r.size)))
            .collect();
        let now = Instant::now();
        crate::stream::settle(&mut self.stream_seen, &mut wanted, &running, now);
        self.stream_failed
            .retain(|id, failed| wanted.get(id) == Some(&(failed.0.clone(), failed.1)));
        self.stream_retry
            .retain(|id, r| wanted.get(id) == Some(&(r.config.clone(), r.size)));
        // Stop what is no longer wanted, or is wanted differently.
        let stale: Vec<OutputId> = self
            .streams
            .iter()
            .filter(|(id, r)| {
                wanted.get(id) != Some(&(r.config.clone(), r.size)) || !r.thread.is_running()
            })
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            if let Some(r) = self.streams.remove(&id) {
                let name = self.show.output(id).map_or("?", |o| o.name.as_str());
                // A stream that is still wanted as it was and has stopped
                // has failed, whether or not it could say why.
                let stopped =
                    !r.thread.is_running() && wanted.get(&id) == Some(&(r.config.clone(), r.size));
                let why = r
                    .thread
                    .failure()
                    .or_else(|| stopped.then(|| "it stopped".to_string()));
                if let Some(why) = why {
                    if matches!(r.config.kind, crate::show::StreamKind::Server { .. }) {
                        let ran = r.started.elapsed();
                        let failures = match self.stream_retry.get(&id) {
                            Some(prev) if ran < crate::stream::STEADY => prev.failures + 1,
                            _ => 1,
                        };
                        let wait = crate::stream::retry_delay(failures);
                        self.engine.problem(format!(
                            "Stream from {name}: {why}. Trying again in {} s",
                            wait.as_secs()
                        ));
                        self.stream_retry.insert(
                            id,
                            StreamRetry {
                                config: r.config.clone(),
                                size: r.size,
                                failures,
                                next: Instant::now() + wait,
                            },
                        );
                    } else {
                        self.engine.problem(format!("Stream from {name}: {why}"));
                        self.stream_failed.insert(id, (r.config.clone(), r.size));
                    }
                }
                let _ = std::thread::Builder::new()
                    .name("stream-stop".into())
                    .spawn(move || r.thread.stop());
            }
        }
        for (id, (config, size)) in &wanted {
            if self.streams.contains_key(id) || self.stream_failed.contains_key(id) {
                continue;
            }
            if self.stream_retry.get(id).is_some_and(|r| now < r.next) {
                continue;
            }
            let name = self
                .show
                .output(*id)
                .map(|o| o.name.clone())
                .unwrap_or_default();
            let fail = |app: &mut App, why: String| {
                app.engine.problem(format!("Stream from {name}: {why}"));
                app.stream_failed.insert(*id, (config.clone(), *size));
            };
            let Some(slot) = (0..gpu::CAPTURE_SLOTS as u8)
                .find(|n| !self.streams.values().any(|r| r.slot == *n))
            else {
                fail(
                    self,
                    format!("only {} streams at a time", gpu::CAPTURE_SLOTS),
                );
                continue;
            };
            let Some(ff) = self.engine.ff.clone() else {
                fail(self, "FFmpeg was not found".into());
                continue;
            };
            // A recording with sound takes a copy of what its audio output plays.
            let audio = match &config.kind {
                crate::show::StreamKind::Record { audio: Some(a), .. } => {
                    match self.engine.audio.tap(a.output, a.channel) {
                        Ok(tap) => Some(tap),
                        Err(why) => {
                            fail(self, format!("no sound to record: {why}"));
                            continue;
                        }
                    }
                }
                _ => None,
            };
            // FFmpeg is started on the stream's own thread, so neither
            // looking for what it can encode nor starting it holds up the show.
            let thread = match CaptureThread::spawn_with_audio(
                gpu.clone(),
                gpu::Slot::Capture(slot),
                *size,
                config.fps,
                ff,
                config.kind.clone(),
                audio,
            ) {
                Ok(t) => t,
                Err(e) => {
                    fail(self, format!("could not start: {e}"));
                    continue;
                }
            };
            self.engine.log(format!(
                "Sending {name} out: {}×{} at {} fps",
                size.0, size.1, config.fps
            ));
            self.streams.insert(
                *id,
                RunningStream {
                    thread,
                    config: config.clone(),
                    size: *size,
                    slot,
                    started: Instant::now(),
                },
            );
        }
        for (id, running) in &self.streams {
            // A mapped display: its mapped picture, drawn at the stream's
            // size, without the fine-tune or the blend; black until its map
            // is made.
            if self.show.mapped_projector(*id).is_some() {
                let key = (*id, crate::mapped::MapUse::Stream);
                match mapped.get(&key) {
                    Some(frame) => {
                        make_map_slots(crate::mapped::MapOwner::Capture(running.slot), 0, frame);
                        let mut layers = vec![whole_layer(frame.target.clone())];
                        // Its own master, as its window has it (the canvases'
                        // are in their pictures).
                        let level = cover_level(&self.engine, *id, *id, true);
                        if level < 1.0
                            && let Some(black) = self.black.clone().filter(|b| b.is_filled())
                        {
                            layers.push(master_cover(black, level));
                        }
                        running.thread.submit_mapped(
                            vec![OutputGroup {
                                layers,
                                geometry: plain_geometry(running.size),
                            }],
                            vec![frame.clone()],
                        )
                    }
                    None => running.thread.submit_mapped(Vec::new(), Vec::new()),
                }
                continue;
            }
            let Some(g) = groups.get(id) else { continue };
            let mut clean = g.clone();
            // A display showing its MPCDI picture: its picture before it.
            if let Some(content) = mpcdi_content.get(id) {
                clean.layers = content.clone();
            }
            clean.geometry = Geometry {
                canvas: self.picture_size(*id),
                warp: gpu::IDENTITY,
                pin: gpu::IDENTITY,
                mesh: None,
                slice: Geometry::WHOLE,
            };
            running.thread.submit_mapped(vec![clean], Vec::new());
        }
    }

    /// Whether display `o` is one a stream can be sent from: a whole
    /// display, on, not part of another's picture, unless it is mapped (a
    /// blended pair turned mapped keeps its parts in the file, and is
    /// streamed as its own mapped picture).
    fn may_stream(&self, o: &OutputConfig) -> bool {
        may_stream(&self.show, o)
    }

    /// The size of the picture a stream of display `id` is made from: a
    /// mapped projector's own pixels (the primary may not have its
    /// monitor), else the display's picture.
    fn stream_picture(&self, id: OutputId) -> (u32, u32) {
        match self.show.mapped_projector(id) {
            Some(p) => p.pixels(
                self.window_size(id)
                    .or(self.show.output(id).and_then(|o| o.picture)),
            ),
            None => self.picture_size(id),
        }
    }

    /// The size of display `id`'s area of its window on this computer, if
    /// it has one here.
    fn window_size(&self, id: OutputId) -> Option<(u32, u32)> {
        let t = self.targets.get(&id)?;
        Some(t.area.size_on(self.screens.get(&t.monitor)?.size))
    }

    /// The lens maps of the mapped pictures this computer draws, by display
    /// and use, each with the target it is drawn into (the map's size; made
    /// again only when that changes). A map not made yet is left out, and its
    /// display is black. Targets no longer drawn are let go.
    /// With `light` (a 3D view has its light on), also each visible mapped
    /// projector's map at the throw's size (`MapUse::Preview`), for the
    /// mapped picture it throws.
    fn lens_maps(&mut self, gpu: &Gpu, light: bool) -> MappedTargets {
        let me = self.ui.net.me.id;
        let streams: Vec<(OutputId, (u32, u32))> =
            self.streams.iter().map(|(id, r)| (*id, r.size)).collect();
        let mut wanted =
            crate::mapped::wanted(&self.show, me, &streams, &|id| self.window_size(id));
        if light {
            for p in self.show.stage3d.projectors.iter().filter(|p| p.visible) {
                if let Some(display) = p.display.filter(|d| {
                    p.mapped && self.show.mapped_projector(*d).is_some_and(|q| q.id == p.id)
                }) {
                    wanted.push(crate::mapped::MapWanted {
                        projector: p.id,
                        display,
                        size: crate::stage_render::throw_size(1.0),
                        use_: crate::mapped::MapUse::Preview,
                    });
                }
            }
        }
        // A throw is 16:9 whatever the projector's shape: its map is made in
        // the projector's own (`shape_of`, as the throw's lens has it).
        let shapes: HashMap<crate::stage3d::projector::ProjectorId, f32> = self
            .show
            .stage3d
            .projectors
            .iter()
            .map(|p| {
                (
                    p.id,
                    crate::ui::stage_projectors::shape_of(&self.show, &self.ui, p).1,
                )
            })
            .collect();
        let shaped = |w: &crate::mapped::MapWanted| {
            (w.use_ == crate::mapped::MapUse::Preview)
                .then(|| shapes.get(&w.projector).copied())
                .flatten()
        };
        lens_maps(
            gpu,
            &self.show,
            &wanted,
            &shaped,
            &mut self.stage,
            &mut self.mapped_targets,
        )
    }

    /// The size of display `id`'s picture: the one it is given, or its
    /// monitor's, or 1080p while it is only in the main window.
    fn picture_size(&self, id: OutputId) -> (u32, u32) {
        if let Some(size) = self.show.output(id).and_then(|o| o.picture) {
            return size;
        }
        self.targets
            .get(&id)
            .and_then(|t| Some(t.area.size_on(self.screens.get(&t.monitor)?.size)))
            .unwrap_or((1920, 1080))
    }

    /// Upload new frames and hand each output's current layer stack to the
    /// window of the display it is on, and to the UI for the live previews.
    /// The layer that writes `text` in the top left corner of an output of
    /// `canvas` pixels, drawn again only when the words change.
    fn fps_label(
        labels: &mut HashMap<OutputId, (String, Arc<LayerTexture>)>,
        gpu: &Gpu,
        up: Option<&upload::Uploader>,
        id: OutputId,
        text: &str,
        canvas: (u32, u32),
    ) -> OutputLayer {
        let stale = labels.get(&id).is_none_or(|(t, _)| t != text);
        if stale {
            // At the canvas's shape, so the letters are not stretched.
            let w = 1280u32;
            let h = ((w as f32 * canvas.1 as f32 / canvas.0.max(1) as f32) as u32).clamp(2, 4096);
            let mut cue = crate::show::TextCue::new(None);
            cue.text = text.to_string();
            cue.size = 0.06;
            cue.width = 0.5;
            cue.align = crate::show::TextAlign::Left;
            cue.valign = crate::show::TextVAlign::Top;
            cue.bold = true;
            let img = crate::text::render(&cue, (w, h));
            let tex = renew_rgba(gpu, up, labels.get(&id).map(|(_, t)| t), img);
            labels.insert(id, (text.to_string(), tex));
        }
        OutputLayer {
            texture: labels[&id].1.clone(),
            opacity: 1.0,
            fit: Fit::Stretch,
            transform: LayerTransform::default(),
            color: ColorAdjust::default(),
            fx: Default::default(),
            mix: Default::default(),
        }
    }

    /// The statistics window's own measurements: taken only while it is open.
    fn sample_for_window(&mut self, now: Instant) {
        if !self.ui.stats_open {
            self.live_sampler = None;
            self.ui.live_stats.clear();
            return;
        }
        if self
            .live_sampler
            .as_ref()
            .is_none_or(|(_, file)| *file != self.ui.stats_to_file)
        {
            let log_dir = crate::crash::log_dir();
            let every = Duration::from_secs(2);
            let log = if self.ui.stats_to_file {
                crate::stats::StatsLog::create(
                    &log_dir.join("newq-stats.csv"),
                    every,
                    log_dir.join("newq.log"),
                )
                .map_err(|e| log::warn!("stats: can't write the log file: {e}"))
                .ok()
            } else {
                None
            };
            let wrote = log.is_some();
            self.live_sampler = Some((
                log.unwrap_or_else(|| {
                    crate::stats::StatsLog::in_memory(every, log_dir.join("newq.log"))
                }),
                wrote,
            ));
            self.ui.stats_to_file = wrote;
        }
        let engine = &self.engine;
        if let Some((log, _)) = &mut self.live_sampler
            && let Some(sample) = log.frame(now, || crate::stats::Inputs {
                playing: engine.active.len(),
                started_total: engine.started_total(),
                layers: engine.picture_layers(),
                late_permille: crate::render::late_frames_permille(),
                audio_permille: engine
                    .audio
                    .device_status(None)
                    .map_or(0, |d| d.load_permille),
                audio_errors: crate::media::audio::stream_errors(),
                previews: crate::stats::Previews::now(),
            })
        {
            let h = &mut self.ui.live_stats;
            h.push(sample);
            if h.len() > 240 {
                h.remove(0);
            }
        }
    }

    fn update_outputs(&mut self, playing: bool) {
        let Some(gpu) = self.gpu.clone() else { return };
        let gpu = &gpu;
        // A show with a blended or masked cue: its pipelines are made on a
        // thread now, not at its first frame on an output's (`MixKit::warm`).
        // (The cheap look first: the cues are walked only while some
        // format lacks them.)
        if gpu.compositor.mix.needs_warming() && crate::layer_mix::show_mixes(&self.show) {
            let g = gpu.clone();
            let _ = std::thread::Builder::new()
                .name("mix-warm".into())
                .spawn(move || {
                    let _said =
                        crate::crash::OnPanic(|| log::warn!("making the blend pipelines stopped"));
                    g.compositor.mix.warm();
                });
        }
        if self.uploader.as_ref().is_some_and(|u| u.ended()) {
            // What it was given and hadn't written died with it, though it
            // was recorded as sent: everything is made and written again
            // (here, until another thread is started).
            log::warn!("the thread that uploads pictures stopped; starting another");
            self.uploader = None;
            self.forget_pictures();
            self.uploads_restarted = Some(Instant::now());
        }
        if !self.uploads_on_main
            && self.uploader.is_none()
            && upload_restart_due(self.uploads_restarted, Instant::now())
        {
            self.uploader = match crate::upload::Uploader::start(gpu.clone()) {
                Ok(u) => Some(u),
                Err(e) => {
                    log::warn!("pictures are uploaded on the main thread: {e}");
                    self.uploads_on_main = true;
                    None
                }
            };
        }
        let was_waiting = std::mem::take(&mut self.uploads_waiting);
        // The shaders' thread stopped: another is started (as the uploads'
        // is, no more often than `UPLOADS_RESTART_EVERY`).
        if self.shaders.as_ref().is_some_and(|r| r.is_dead()) {
            log::warn!("the thread that draws shader cues stopped; starting another");
            self.shaders = None;
            self.shaders_restarted = Some(Instant::now());
        }
        if self.shaders.is_none()
            && (self.engine.plays_shaders()
                || self.ui.audition.engine().is_some_and(|e| e.plays_shaders()))
            && upload_restart_due(self.shaders_restarted, Instant::now())
        {
            match crate::shader::ShaderRunner::spawn(gpu.clone()) {
                Ok(r) => self.shaders = Some(r),
                Err(e) => log::warn!("shader cues can't be drawn: {e}"),
            }
        }
        // No shader is drawn more often than the fastest monitor shows a frame.
        if let Some(r) = &self.shaders {
            let fastest = self
                .ui
                .monitors
                .iter()
                .filter_map(|m| m.refresh_hz)
                .fold(0.0f32, f32::max);
            r.set_refresh(fastest);
        }
        // The times of outputs that are gone (an output removed, another show).
        let outputs = &self.show.outputs;
        self.preview_uploads
            .retain(|id, _| outputs.iter().any(|o| o.id == *id));
        // The 3D stage: its venue and scene, and whether a picture of it came in.
        let mut said = Vec::new();
        let scene_was = self.ui.stage.scene_key;
        self.stage.begin(&self.show, &mut self.ui.stage, &mut said);
        // A new scene (a venue read again while nothing else happens): the
        // 3D views are to ask for a picture of it.
        if self.ui.stage.scene_key != scene_was {
            if let Some(ctl) = &self.control {
                ctl.window.request_redraw();
            }
            for p in &self.popouts {
                p.window.request_redraw();
            }
        }
        for s in said {
            match s {
                crate::stage_live::Said::Note(m) => self.engine.log(m),
                crate::stage_live::Said::Problem(m) => self.engine.problem(m),
            }
        }
        if self.stage.landed() {
            if self
                .show
                .outputs
                .iter()
                .any(|o| self.show.stage_source(o.id).is_some())
            {
                for s in self.screens.values_mut() {
                    s.needs_redraw = true;
                }
            }
            if let Some(ctl) = &self.control {
                ctl.window.request_redraw();
            }
            for p in &self.popouts {
                p.window.request_redraw();
            }
        }
        // The displays' MPCDI files: read for every display naming one (its
        // row), baked for the windows here; a display shows its own warp
        // until its map is ready.
        let mpcdi_wants = mpcdi_wants(&self.show, self.ui.net.me.id, &|id| self.window_size(id));
        if self.mpcdi.look_after(&self.show, &mpcdi_wants) {
            for s in self.screens.values_mut() {
                s.needs_redraw = true;
            }
        }
        for m in self.mpcdi.said.drain(..) {
            self.engine.problem(m);
        }
        self.ui.mpcdi.status = self.mpcdi.status.clone();
        self.ui.mpcdi.regions = self.mpcdi.regions.clone();
        let show = &self.show;
        let mpcdi_maps =
            mpcdi_targets_at(gpu, self.mpcdi.maps(gpu), &mut self.mpcdi_targets, &|id| {
                show.precision_of(id).is_deep()
            });
        let stage_bounds = self.ui.stage.bounds.map(|b| (b.min, b.max));
        let mut stage_outputs: Vec<crate::stage_live::StageOutput> = Vec::new();
        let mut pictures: HashMap<OutputId, crate::stage_live::PictureLayers> = HashMap::new();
        self.ui.previews.clear();
        let configs: Vec<OutputSetup> = self
            .show
            .outputs
            .iter()
            .enumerate()
            .filter(|(_, o)| o.enabled)
            .map(|(i, o)| {
                // A sub display's area is its keystone.
                let corners = if o.is_sub_display() {
                    Corners::default()
                } else {
                    o.corners
                };
                // A mesh does the work of the four corners on a display.
                let mesh = o
                    .mesh
                    .clone()
                    .filter(|m| !o.is_sub_display() && m.is_valid())
                    .map(Arc::new);
                // A mapped projector's display: the 3D stage decides where
                // its picture goes, so its own keystone, mesh and part are
                // not read (they come back when it is no longer mapped); the
                // projector's fine-tune is its mesh.
                let mapped = self
                    .show
                    .mapped_projector(o.id)
                    .filter(|_| !o.is_sub_display());
                let (corners, mesh, part, picture) = match mapped {
                    Some(p) => (
                        Corners::default(),
                        p.fine.clone().filter(|m| m.is_valid()).map(Arc::new),
                        None,
                        None,
                    ),
                    None => (corners, mesh, self.show.part_of(o.id), o.picture),
                };
                OutputSetup {
                    id: o.id,
                    name: o.name.clone(),
                    test_pattern: o.test_pattern,
                    pattern: o.pattern,
                    // 0 draws no number.
                    number: if o.pattern_number { i + 1 } else { 0 },
                    corners,
                    mesh,
                    part,
                    picture,
                    mapped: mapped.is_some(),
                    mpcdi: mpcdi_maps.get(&o.id).map(|(t, ..)| t.clone()),
                }
            })
            .collect();
        // The mapped pictures this computer draws (`mapped::wanted`): their
        // lens maps (asked for every pass: the ask is what has them made),
        // the targets they are drawn into, and the canvases they show, which
        // are output work here (never at the previews' pace).
        let light_asked = self
            .ui
            .stage
            .requests
            .iter()
            .any(|r| r.options.light != crate::render3d::LightView::Off);
        let maps = self.lens_maps(gpu, light_asked);
        // (A 3D view's light is preview work: its canvases aren't made output
        // work by it.)
        let map_feeds = canvases_of(
            &self.show,
            maps.iter()
                .filter(|(k, _)| k.1 != crate::mapped::MapUse::Preview)
                .map(|(_, (_, m, _))| m.as_ref())
                // (And the pictures the displays' MPCDI maps show.)
                .chain(mpcdi_maps.values().map(|(_, m, _)| m.as_ref())),
        );
        let mut groups: HashMap<OutputId, OutputGroup> = HashMap::new();
        // The pictures of the displays showing their MPCDI picture, as they
        // would be without it (their streams').
        let mut mpcdi_content: HashMap<OutputId, Vec<OutputLayer>> = HashMap::new();
        // The same with the canvas they are on.
        let mut mpcdi_own: HashMap<OutputId, crate::stage_live::PictureLayers> = HashMap::new();
        for setup in configs {
            let OutputSetup {
                id,
                name,
                test_pattern: want_pattern,
                pattern: kind,
                number,
                corners,
                mesh,
                part,
                picture,
                mapped,
                mpcdi,
            } = setup;
            let target = self.targets.get(&id).copied();
            let screen = target.and_then(|t| Some((t, self.screens.get(&t.monitor)?.size)));
            // The output's own canvas: its area of a display, or 1080p in the
            // main window, unless it is given a size of its own.
            let own_canvas = match screen {
                Some((t, size)) => t.area.size_on(size),
                None => (1920, 1080),
            };
            let own_canvas = picture.unwrap_or(own_canvas);
            // A display that shows part of another's picture draws that
            // display's layers, on that picture's canvas, through the part.
            let (source, canvas) = match part {
                Some(p) => (p.display, self.picture_size(p.display)),
                None => (id, own_canvas),
            };
            let engine_layers = self.engine.layers(source);
            // A display that shows the 3D stage (or whose whole picture does)
            // has the stage's picture in place of its cues.
            let stage_source = self.show.stage_source(id).cloned();
            // A mapped display's one layer is its mapped picture, once its map
            // is made (black till then); cues sent to it aren't seen.
            let mapped_layer = maps
                .get(&(id, crate::mapped::MapUse::Window))
                .map(|(target, _, _)| whole_layer(target.clone()));
            let has_picture = if mapped {
                mapped_layer.is_some()
            } else {
                !engine_layers.is_empty() || stage_source.is_some()
            };
            // An output only the previews show here (no window, no stream) is
            // preview work: while the previews give way, its pictures are
            // uploaded no more often than the previews draw, and not at all
            // while they are paused; in between it shows what is uploaded.
            let preview_only = is_preview_work(
                target.is_some(),
                self.streams.contains_key(&id),
                self.stage.feeds_a_display(id)
                    || self.stage.feeds_output(id)
                    || map_feeds.contains(&id),
            );
            let level = if self.ui.prefs.previews_off || self.ui.preview_governor.held() {
                crate::preview_pace::Level::Paused
            } else {
                crate::preview_pace::effective(
                    self.ui.preview_governor.governed(),
                    self.ui.prefs.preview_cap,
                )
            };
            let now = Instant::now();
            let upload = uploads_now(
                preview_only,
                level,
                self.preview_uploads.get(&id).copied(),
                now,
            );
            let mut layers = if mapped {
                mapped_layer.into_iter().collect()
            } else if let Some(src) = &stage_source {
                // Seen if a window or stream shows it (or a projector of its
                // picture); else preview work, drawn at the previews' pace.
                let seen = target.is_some() || self.streams.contains_key(&id);
                match stage_outputs.iter_mut().find(|o| o.id == source) {
                    Some(o) => {
                        o.seen |= seen;
                        o.due |= upload;
                    }
                    None => {
                        let aspect = canvas.0.max(1) as f32 / canvas.1.max(1) as f32;
                        let camera = self.show.stage_camera(src, stage_bounds, aspect);
                        stage_outputs.push(crate::stage_live::StageOutput {
                            id: source,
                            camera,
                            seen,
                            due: upload,
                        });
                    }
                }
                if preview_only && upload {
                    self.preview_uploads.insert(id, now);
                }
                // (Its own window's precision: a display that shows the
                // stage and is also a screen's feed isn't 16-bit for that.)
                let deep = self.show.drawn_deep(source);
                vec![self.stage.output_layer_at(gpu, source, canvas, deep)]
            } else if upload {
                if preview_only {
                    self.preview_uploads.insert(id, now);
                }
                picture_layers(
                    &mut self.textures,
                    gpu,
                    self.uploader.as_ref(),
                    self.shaders.as_ref(),
                    engine_layers,
                    &mut self.uploads_waiting,
                    &mut self.slowest_upload,
                    &mut self.layers_made,
                )
            } else {
                held_layers(&self.textures, engine_layers)
            };

            // The display's master (the Overrides panel): black over its
            // picture at one less its brightness, so every layer under it,
            // blended, masked or not, dims as one. Before the streams, the 3D
            // stage's screens, the mapped projectors and the previews take
            // the picture. A display drawn from other displays' pictures (a
            // mapped projector's, one showing the 3D stage) has their masters
            // in them already: only its own here (`cover_level`). The frame
            // rate and the test patterns go over it (a line-up in a
            // blackout), as do a line-up's crosses, camera alignment and a
            // display computer's card later.
            let level = cover_level(&self.engine, id, source, mapped || stage_source.is_some());
            if level < 1.0 {
                match self.black_texture(gpu) {
                    Some(black) => layers.push(master_cover(black, level)),
                    None => self.uploads_waiting = true,
                }
            }

            // The frame rate, in the corner, if asked for and only over a
            // picture: an idle output stays black.
            if self.ui.prefs.fps_on_output && has_picture {
                let reading = self
                    .ui
                    .output_fps
                    .get(&source)
                    .map(|f| crate::fps::text(*f))
                    .or_else(|| {
                        self.ui
                            .preview_fps
                            .filter(|(_, at)| at.elapsed() < crate::fps::FRESH)
                            .map(|(f, _)| crate::fps::text(f))
                    });
                if let Some(text) = reading {
                    let label = Self::fps_label(
                        &mut self.fps_labels,
                        gpu,
                        self.uploader.as_ref(),
                        source,
                        &text,
                        canvas,
                    );
                    if label.texture.is_filled() {
                        layers.push(label);
                    } else {
                        self.uploads_waiting = true;
                    }
                }
            }
            // The test pattern of the picture it shows part of, so projectors
            // can be lined up across their overlap.
            if source != id
                && let Some((tex, ..)) = self.patterns.get(&source)
                && tex.is_filled()
            {
                layers.push(OutputLayer {
                    texture: tex.clone(),
                    opacity: 1.0,
                    fit: Fit::Stretch,
                    transform: LayerTransform::default(),
                    color: ColorAdjust::default(),
                    fx: Default::default(),
                    mix: Default::default(),
                });
            }
            // The test pattern is drawn at the canvas's shape, so its circles
            // and grid stay true on a sub display of any size.
            let mut pattern_changed = false;
            if want_pattern {
                // The SMPTE bars take their shape from the canvas itself, not from
                // the rounded size they are drawn at below.
                let shape = own_canvas.0.max(1) as f32 / own_canvas.1.max(1) as f32;
                // Drawn small and stretched, except the patterns made of single
                // pixels, which need the display's own size (up to 4K).
                let size = if kind.pixel_exact() {
                    let scale = (3840.0 / own_canvas.0.max(own_canvas.1) as f32).min(1.0);
                    let px = |v: u32| ((v as f32 * scale).round() as u32).max(2);
                    (px(own_canvas.0), px(own_canvas.1))
                } else {
                    let scale = (1280.0 / own_canvas.0.max(own_canvas.1) as f32).min(1.0);
                    // In 32 px steps, so dragging an area doesn't redraw it every frame.
                    let step = |v: u32| ((v as f32 * scale / 32.0).round() as u32).max(1) * 32;
                    (step(own_canvas.0), step(own_canvas.1))
                };
                if self.patterns.get(&id).is_none_or(|(_, n, s, k, c)| {
                    *n != number || *s != size || *k != kind || *c != own_canvas
                }) {
                    let tex = Arc::new(LayerTexture::new_rgba(gpu, size.0, size.1));
                    let px = pattern::render_shaped(kind, size.0, size.1, number, shape);
                    upload::first(self.uploader.as_ref(), gpu, &tex, upload::Kind::Rgba, &px);
                    self.patterns
                        .insert(id, (tex, number, size, kind, own_canvas));
                    pattern_changed = true;
                }
            } else if self.patterns.remove(&id).is_some() {
                pattern_changed = true;
            }
            let pattern = self.patterns.get(&id).filter(|(tex, ..)| {
                let filled = tex.is_filled();
                self.uploads_waiting |= !filled;
                filled
            });
            if let Some((tex, ..)) = pattern {
                // On a display showing part of a picture, the pattern covers
                // that part (the layer is placed on the whole picture).
                let transform = match part {
                    Some(p) => {
                        let [x, y, w, h] = p.area;
                        LayerTransform {
                            x: x + w / 2.0 - 0.5,
                            y: y + h / 2.0 - 0.5,
                            scale_x: w,
                            scale_y: h,
                            ..LayerTransform::default()
                        }
                    }
                    None => LayerTransform::default(),
                };
                layers.push(OutputLayer {
                    texture: tex.clone(),
                    opacity: 1.0,
                    fit: Fit::Stretch,
                    transform,
                    color: ColorAdjust::default(),
                    fx: Default::default(),
                    mix: Default::default(),
                });
            }
            if pattern_changed {
                // (Other displays may show part of this picture.)
                for s in self.screens.values_mut() {
                    s.needs_redraw = true;
                }
                if let Some(ctl) = &self.control {
                    ctl.window.request_redraw();
                }
            }

            // (A mapped display's picture is no screen's feed.)
            if part.is_none() && !mapped {
                pictures.insert(
                    id,
                    crate::stage_live::PictureLayers {
                        layers: layers.clone(),
                        canvas,
                    },
                );
            }
            // What its window draws: its picture through its own warp, or
            // its MPCDI picture once ready (then its own picture is the map's
            // feed, above in `pictures`, and what its stream sends).
            let (group, content) = display_group(
                layers,
                canvas,
                own_canvas,
                &corners,
                mesh,
                part,
                screen.map(|(t, _)| t.area),
                mpcdi.as_ref(),
            );
            if let Some(content) = content {
                // (What it drew unwarped is its map's feed: `mpcdi_frames`.)
                mpcdi_own.insert(
                    id,
                    crate::stage_live::PictureLayers {
                        layers: content.clone(),
                        canvas,
                    },
                );
                mpcdi_content.insert(id, content);
            }
            let Geometry {
                canvas,
                pin,
                mesh,
                slice,
                ..
            } = group.geometry.clone();
            let layers = group.layers.clone();
            groups.insert(id, group);
            // The preview is the shape of what the display shows: the part of
            // the picture, not all of it.
            let preview_canvas = match part {
                Some(p) if mpcdi.is_none() => ui::part_shape(canvas, p.area),
                _ => canvas,
            };
            self.ui.previews.push(PreviewOutput {
                id,
                name,
                layers,
                warp: pin,
                mesh,
                slice,
                canvas: preview_canvas,
                picture: canvas,
            });
        }

        // The mapped pictures, now that every canvas's layers are known,
        // with the movable screens where the engine has them this tick
        // (taken once: every projector, stream and view has the same).
        let places = self.engine.moved_screens();
        if !maps.is_empty() {
            self.movable.refresh(&self.show, &self.ui.stage);
        }
        let mut frames = mapped_frames(&self.show, &maps, &pictures, &self.movable.pieces, &places);
        frames.extend(mpcdi_frames(&self.show, &mpcdi_maps, &mpcdi_own, &pictures));
        self.update_streams(&groups, &frames, &mpcdi_content);
        // The projectors in the 3D stage, for the views with their light on:
        // each one's shape and what its display sends.
        let projectors = if light_asked {
            projector_throws(&self.show, &self.ui, &groups, &frames, &mpcdi_content)
        } else {
            Vec::new()
        };
        self.stage_busy = self.stage.send(
            gpu,
            &self.show,
            &mut self.ui.stage,
            &stage_outputs,
            &pictures,
            &projectors,
            &places,
            playing || was_waiting,
        ) || self.stage.venue_busy();

        // What each display's window is managing, for the Preview pane, and
        // what it shows of the HDR asked for, for the Displays page.
        self.ui.output_fps.clear();
        self.ui.output_hdr.clear();
        for (id, target) in &self.targets {
            let Some(screen) = self.screens.get(&target.monitor) else {
                continue;
            };
            if let Some(f) = crate::render::output_fps(usize::from(screen.slot)) {
                self.ui.output_fps.insert(*id, f);
            }
            // Only for the display the window is asked HDR for (not another
            // display sharing the monitor).
            if screen.thread.is_some() && screen_display(&self.show, &screen.outputs) == Some(*id) {
                let hdr = crate::render::output_hdr(usize::from(screen.slot));
                if hdr != crate::deep::HdrShown::Sdr {
                    self.ui.output_hdr.insert(*id, hdr);
                }
            }
        }
        self.ui.drawing = {
            let mut v: Vec<crate::net::measure::MonitorRate> = self
                .ui
                .monitors
                .iter()
                .enumerate()
                .filter_map(|(i, m)| {
                    let (fps, late) = self.drawing_on(i);
                    Some(crate::net::measure::MonitorRate {
                        index: i,
                        name: m.title().to_string(),
                        refresh_hz: m.refresh_hz,
                        fps: fps?,
                        late_permille: late.unwrap_or(0),
                        basic_driver: m.basic_driver,
                    })
                })
                .collect();
            v.sort_by_key(|r| r.index);
            v
        };
        self.fps_labels.retain(|id, _| groups.contains_key(id));

        self.ui.screens.clear();
        // A display computer's card, and Identify's name, per monitor.
        let mut cards: HashMap<usize, Option<play::Card>> = HashMap::new();
        let monitors: Vec<(usize, bool)> = self
            .screens
            .iter()
            .map(|(m, s)| (*m, !s.outputs.is_empty()))
            .collect();
        self.note_reached();
        for (m, has_display) in monitors {
            cards.insert(m, self.card(m, has_display));
        }
        // A line-up's crosses, drawn last on the projector's monitor.
        let shapes: Vec<(usize, Vec<OutputId>, (u32, u32))> = self
            .screens
            .iter()
            .map(|(m, s)| (*m, s.outputs.clone(), s.size))
            .collect();
        let mut waiting = false;
        let (mut crosses, crosses_changed) = self.line_up_groups(gpu, &shapes, &mut waiting);
        // Camera alignment's patterns, full screen over black (`app/align.rs`).
        let (mut aligning, align_changed) = self.align_lists(gpu, &shapes, &mut waiting);
        self.uploads_waiting |= waiting;
        for (m, screen) in &mut self.screens {
            if crosses_changed.contains(m) || align_changed.contains(m) {
                screen.needs_redraw = true;
            }
            // (A sub display of a display showing its MPCDI picture is in that
            // picture already.)
            let mut list = screen_list(&self.show, &screen.outputs, &groups, &mpcdi_content);
            match cards.remove(m).flatten() {
                Some(card) => {
                    let fresh = self.play.cards.get(m).is_none_or(|(c, _)| *c != card);
                    if fresh {
                        let old = self.play.cards.get(m).map(|(_, t)| t);
                        let tex =
                            card_texture(gpu, self.uploader.as_ref(), old, &card, screen.size);
                        self.play.cards.insert(*m, (card, tex));
                        screen.needs_redraw = true;
                    }
                    if let Some((card, tex)) = self.play.cards.get(m) {
                        if tex.is_filled() {
                            put_card(&mut list, card_group(tex.clone(), screen.size), card.big);
                        } else {
                            self.uploads_waiting = true;
                        }
                    }
                }
                None => {
                    if self.play.cards.remove(m).is_some() {
                        screen.needs_redraw = true;
                    }
                }
            }
            let sent: Vec<SentGeometry> = screen
                .outputs
                .iter()
                .filter_map(|id| {
                    let g = &groups.get(id)?.geometry;
                    Some((*id, g.warp, g.mesh.clone(), g.slice))
                })
                .collect();
            // The mapped pictures of the displays on it (a map made or
            // replaced is a redraw).
            let mut mapped: Vec<crate::mapped::MappedFrame> = screen
                .outputs
                .iter()
                .filter_map(|id| frames.get(&(*id, crate::mapped::MapUse::Window)).cloned())
                .collect();
            // The fade at the edges is the display's own, whatever sub displays
            // share its monitor.
            let mut blend = screen_blend(&self.show, &screen.outputs, &mpcdi_content);
            // And its precision and HDR.
            let precision = screen_precision(&self.show, &screen.outputs);
            let mut hdr = screen_hdr(&self.show, &screen.outputs);
            // Whether its monitor is in HDR, read here (Metal answers only
            // on the main thread) every few seconds while HDR is asked for:
            // a change is sent on, and the window reads its offer again.
            if hdr.range.is_hdr() {
                if screen
                    .hdr_read
                    .is_none_or(|t| t.elapsed() >= HDR_READ_EVERY)
                {
                    if let Some(t) = &screen.thread {
                        screen.monitor_hdr = t.monitor_hdr(gpu);
                    }
                    screen.hdr_read = Some(Instant::now());
                }
                hdr.monitor = screen.monitor_hdr;
            }
            // A line-up's crosses: in raw monitor pixels, last, the edge blend
            // off, over black (nothing mapped is drawn) or the picture dimmed.
            if let Some((group, under)) = crosses.remove(m) {
                list = lineup::with_crosses(list, group, under);
                if under != crate::net::lineup::Under::Dimmed {
                    mapped.clear();
                }
                blend = EdgeBlend::default();
            }
            // Camera alignment: its pattern alone, or black; nothing of the
            // show, no fade.
            if let Some(only) = aligning.remove(m) {
                list = only;
                mapped.clear();
                blend = EdgeBlend::default();
            }
            let maps_sent = maps_sent(&mapped);
            // (A picture that came in since the last pass is drawn too.)
            if playing
                || was_waiting
                || screen.needs_redraw
                || sent != screen.sent
                || blend != screen.blend
                || precision != screen.precision
                || hdr != screen.hdr
                || maps_sent != screen.maps_sent
            {
                screen.needs_redraw = false;
                screen.sent = sent;
                screen.blend = blend.clone();
                screen.precision = precision;
                screen.hdr = hdr;
                screen.maps_sent = maps_sent;
                if let Some(t) = &screen.thread {
                    for (i, f) in mapped.iter().enumerate() {
                        make_map_slots(crate::mapped::MapOwner::Window(screen.slot), i, f);
                    }
                    t.submit_mapped(screen.size, list.clone(), blend, precision, hdr, mapped);
                }
            }
            self.ui.screens.insert(*m, (screen.size, list));
        }
        // The previews in the main window show it as it comes in, too.
        if was_waiting && let Some(ctl) = &self.control {
            ctl.window.request_redraw();
        }
        // A picture written again in place (a card's new words) is drawn once
        // it is in, though nothing plays.
        self.uploads_waiting |= self.uploader.as_ref().is_some_and(|u| u.busy());
    }

    /// Give every popped-out pane in the layout a window, and close the
    /// windows of panes that are not popped out any more.
    fn reconcile_popouts(&mut self, event_loop: &ActiveEventLoop) {
        let Some(gpu) = self.gpu.clone() else { return };
        let wanted: Vec<Pane> = self.ui.layout.popouts.iter().map(|p| p.pane).collect();
        let mut i = 0;
        while i < self.popouts.len() {
            if wanted.contains(&self.popouts[i].pane) {
                i += 1;
            } else {
                let mut gone = self.popouts.remove(i);
                self.popout_stopping
                    .extend(gone.thread.take().map(ControlThread::quit));
            }
        }
        for want in self.ui.layout.popouts.clone() {
            if self.popouts.iter().any(|p| p.pane == want.pane) {
                continue;
            }
            let (w, h) = match want.size {
                Some([w, h]) => (w, h),
                None if matches!(want.pane, Pane::Preview(_)) => (720.0, 440.0),
                None => (480.0, 620.0),
            };
            let mut attrs = Window::default_attributes()
                .with_title(format!("NewQ: {}", want.pane.title()))
                .with_visible(false)
                .with_window_icon(crate::branding::window_icon())
                .with_inner_size(LogicalSize::new(w as f64, h as f64))
                .with_min_inner_size(LogicalSize::new(240.0, 160.0));
            if let Some([x, y]) = want.pos {
                attrs = attrs.with_position(winit::dpi::LogicalPosition::new(x as f64, y as f64));
            }
            let window = match event_loop.create_window(attrs) {
                Ok(w) => Arc::new(w),
                Err(e) => {
                    log::warn!("could not open a window for {}: {e}", want.pane.title());
                    self.ui.layout.dock_back(want.pane);
                    continue;
                }
            };
            let surface = match gpu.instance.create_surface(window.clone()) {
                Ok(s) => s,
                Err(e) => {
                    log::warn!("no surface for {}: {e}", want.pane.title());
                    self.ui.layout.dock_back(want.pane);
                    continue;
                }
            };
            let size = window.inner_size();
            let Some(config) = gpu.surface_config(&surface, (size.width, size.height)) else {
                self.ui.layout.dock_back(want.pane);
                continue;
            };
            if !gpu.configure_checked(&surface, &config) {
                log::warn!("could not configure a window for {}", want.pane.title());
                self.ui.layout.dock_back(want.pane);
                continue;
            }
            let ctx = egui::Context::default();
            ui::setup_style(&ctx);
            let state = egui_winit::State::new(
                ctx.clone(),
                egui::ViewportId::ROOT,
                &window,
                Some(window.scale_factor() as f32),
                window.theme(),
                Some(gpu.device.limits().max_texture_dimension_2d as usize),
            );
            let thread = match ControlThread::spawn(gpu.clone(), window.clone(), surface, config) {
                Ok(t) => t,
                Err(e) => {
                    log::warn!("could not draw a window for {}: {e}", want.pane.title());
                    self.ui.layout.dock_back(want.pane);
                    continue;
                }
            };
            self.popouts.push(PopoutWindow {
                pane: want.pane,
                window,
                ctx,
                state,
                thread: Some(thread),
                next_repaint: Some(Instant::now()),
                last_paint: Instant::now(),
                shown: false,
                created: Instant::now(),
            });
        }
    }

    /// Show the control window and the pop-outs once each has had a frame
    /// drawn on it (or after a few seconds, so a window can't stay hidden).
    /// Until then they are drawn while hidden: some systems don't ask a hidden
    /// window to repaint, so ask for it here.
    fn reveal_windows(&mut self, event_loop: &ActiveEventLoop) {
        // A display computer's control window stays hidden (`app/play.rs`).
        self.keep_control_hidden();
        let hidden = self.is_display_computer();
        if let Some(ctl) = &self.control
            && !hidden
            && !ctl.shown
            && ctl.last_paint.elapsed() > Duration::from_millis(30)
        {
            self.render_control(event_loop);
        }
        if let Some(ctl) = &mut self.control
            && !hidden
            && !ctl.shown
            && (ctl.thread.as_ref().is_some_and(|t| t.has_presented())
                || ctl.created.elapsed() > FIRST_FRAME_WAIT)
        {
            ctl.shown = true;
            ctl.window.set_visible(true);
            ctl.window.focus_window();
            ctl.next_repaint = Some(Instant::now());
        }
        self.show_drawn_outputs();
        let hidden: Vec<WindowId> = self
            .popouts
            .iter()
            .filter(|p| !p.shown && p.last_paint.elapsed() > Duration::from_millis(30))
            .map(|p| p.window.id())
            .collect();
        for id in hidden {
            self.render_popout(id);
        }
        for p in &mut self.popouts {
            if !p.shown
                && (p.thread.as_ref().is_some_and(|t| t.has_presented())
                    || p.created.elapsed() > FIRST_FRAME_WAIT)
            {
                p.shown = true;
                p.window.set_visible(true);
                p.next_repaint = Some(Instant::now());
            }
        }
    }

    fn render_popout(&mut self, id: WindowId) {
        let Some(p) = self.popouts.iter_mut().find(|p| p.window.id() == id) else {
            return;
        };
        p.last_paint = Instant::now();
        let raw = p.state.take_egui_input(&p.window);
        let had_input = !raw.events.is_empty();
        let pane = p.pane;
        let (show, engine, st) = (&mut self.show, &mut self.engine, &mut self.ui);
        let mut full = p
            .ctx
            .run_ui(raw, |ui| ui::draw_popout(ui, pane, show, engine, st));
        p.state
            .handle_platform_output(&p.window, full.platform_output);
        p.next_repaint = full
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| Instant::now() + v.repaint_delay.min(Duration::from_secs(3600)));
        let jobs = p.ctx.tessellate(full.shapes, full.pixels_per_point);
        let size = p.window.inner_size();
        let mut textures = std::mem::take(&mut full.textures_delta);
        match &p.thread {
            Some(t) => t.submit(EguiFrame {
                size: (size.width, size.height),
                pixels_per_point: full.pixels_per_point,
                jobs,
                textures,
            }),
            None => textures.clear(),
        }
        self.note_popout_geometry(id);
        // The main window notices changes to the show; tell it to look.
        if had_input && let Some(ctl) = &mut self.control {
            ctl.next_repaint = Some(Instant::now());
        }
    }

    /// Remember where a popped-out pane's window is.
    fn note_popout_geometry(&mut self, id: WindowId) {
        let Some(p) = self.popouts.iter().find(|p| p.window.id() == id) else {
            return;
        };
        let sf = p.window.scale_factor();
        let size = p.window.inner_size().to_logical::<f32>(sf);
        let pos = p
            .window
            .outer_position()
            .ok()
            .map(|q| q.to_logical::<f32>(sf))
            .map(|q| [q.x, q.y]);
        self.ui
            .layout
            .set_popout_geometry(p.pane, pos, [size.width, size.height]);
    }

    /// Write the layout when it has changed (looked at no more than once a
    /// second: this runs every tick, and serialising the layout each time
    /// would be work on every frame; and again on the way out).
    fn save_layout(&mut self, force: bool) {
        let Some(dir) = self.ui.layout_dir.clone() else {
            return;
        };
        if !force && self.last_layout_save.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_layout_save = Instant::now();
        // 0.24's one Multiview setting, kept as the first Preview pane's mode
        // is, so going back to 0.24 keeps it.
        let multiview = self.ui.layout.old_multiview();
        if self.ui.prefs.multiview != multiview {
            self.ui.prefs.multiview = multiview;
            if let Err(e) = self.ui.prefs.save(&dir) {
                log::warn!("could not save the settings of this computer: {e}");
            }
        }
        let Ok(now) = serde_json::to_string(&self.ui.layout) else {
            return;
        };
        if now != self.saved_layout {
            match self.ui.layout.save(&dir) {
                Ok(()) => self.saved_layout = now,
                Err(e) => log::warn!("could not save the window layout: {e}"),
            }
        }
    }

    /// Tell the previews' governor what the outputs went through since the last
    /// pass (their seen misses, main-loop stalls, cues started) and keep its
    /// level in the UI's state; the level the previews draw at, the computer's
    /// limit included (Paused while its previews are off).
    fn pace_previews(&mut self, now: Instant, playing: bool) -> crate::preview_pace::Level {
        use crate::preview_pace::{Level, Shown};
        // Test Mode's 3D part holds every preview off for its baseline leg:
        // asked each pass, so however the test ends the hold goes with it.
        let held = self.ui.test.holds_previews();
        self.ui.preview_governor.set_held(held);
        let stalls = crate::crumbs::stall_count();
        let shown = crate::render::shown_totals();
        let since: [Shown; crate::preview_pace::WINDOWS] =
            std::array::from_fn(|i| shown[i].since(self.shown_seen[i]));
        let jolts = self.engine.jolts();
        let jolted = jolts != self.jolts_seen || self.layers_made;
        let reading = crate::preview_pace::Reading::of(
            self.forced_pressure,
            playing,
            since,
            stalls.wrapping_sub(self.stalls_seen),
            jolted,
        );
        self.stalls_seen = stalls;
        self.shown_seen = shown;
        // A start seen while nothing counts as playing yet is kept for the
        // first pass that does.
        if playing {
            self.jolts_seen = jolts;
            self.layers_made = false;
        }
        let before = self.ui.preview_governor.governed();
        let level =
            self.ui
                .preview_governor
                .observe(now, reading, self.ui.prefs.preview_strictness);
        if let Some(news) = self.ui.preview_governor.take_news() {
            log::info!("{}", news.words());
        }
        if level != before {
            let total = reading.total();
            // The tally kept the window as it was just before the step (which
            // starts it again).
            let worst = self
                .ui
                .preview_governor
                .last_step()
                .map_or_else(Shown::default, |s| s.worst);
            log::info!(
                "previews: {level:?} ({}{} fps, {}x size; {:?}); the worst output's seen misses over the last {} s: {} of {} new pictures ({:.1}%); since the last look {} of {}, stalls {}",
                if level == Level::Paused {
                    "paused, "
                } else {
                    ""
                },
                level.fps().map_or("full".to_string(), |f| f.to_string()),
                level.scale(),
                self.ui.prefs.preview_strictness,
                crate::preview_pace::Governor::WINDOW.as_secs(),
                worst.late,
                worst.pictures,
                100.0 * f64::from(worst.late) / f64::from(worst.pictures.max(1)),
                total.late,
                total.pictures,
                reading.stalls
            );
            if let Some(ctl) = &self.control {
                ctl.window.request_redraw();
            }
        }
        let drawn = if self.ui.prefs.previews_off || self.ui.preview_governor.held() {
            Level::Paused
        } else {
            crate::preview_pace::effective(level, self.ui.prefs.preview_cap)
        };
        // For the statistics' rows (`stats::Previews::now`).
        crate::stats::set_preview_level(drawn);
        drawn
    }

    fn render_control(&mut self, event_loop: &ActiveEventLoop) {
        // A display computer has no controls: its window stays hidden, undrawn.
        if self.is_display_computer() {
            if let Some(ctl) = &mut self.control {
                ctl.last_paint = Instant::now();
            }
            return;
        }
        let Some(ctl) = &mut self.control else { return };
        ctl.last_paint = Instant::now();
        if let Some(f) = self.preview_meter.tick(ctl.last_paint) {
            self.ui.preview_fps = Some((f, ctl.last_paint));
        }

        // Asked in the window (`ui::leave`): the show may already be playing.
        if self.ui.question.is_none()
            && let Some(rec) = self.pending_recovery.take()
        {
            self.ui.question = Some(ui::Question::Recover(rec));
        }

        let raw = ctl.state.take_egui_input(&ctl.window);
        // A change here shows in the pop-outs too.
        if !raw.events.is_empty() {
            for p in &self.popouts {
                p.window.request_redraw();
            }
        }
        crate::crash::test_panic("ui");
        let (show, engine, ui_state) = (&mut self.show, &mut self.engine, &mut self.ui);
        let mut full = self
            .egui_ctx
            .run_ui(raw, |ui| ui::draw(ui, show, engine, ui_state));
        ctl.state
            .handle_platform_output(&ctl.window, full.platform_output);
        ctl.next_repaint = full
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| Instant::now() + v.repaint_delay.min(Duration::from_secs(3600)));

        // Keep a copy of unsaved changes, so a crash doesn't lose them.
        // (Not while a crashed session's copy is being offered: it is the
        // same file, which a write or a clear would take from the offer.)
        if !self.ui.test_locked
            && self.pending_recovery.is_none()
            && !self.ui.offering_recovery()
            && self.last_autosave.elapsed() >= recovery::INTERVAL
        {
            self.last_autosave = Instant::now();
            let path = self.ui.show_path.as_deref();
            if !self.ui.dirty {
                recovery::clear_in_background(path);
            } else {
                // On a thread of its own: the write and its flush are a dropped
                // frame on every output if they happen here.
                recovery::write_in_background(self.show.clone(), path.map(PathBuf::from));
            }
        }
        if self.ui.dirty {
            let due = self.last_autosave + recovery::INTERVAL;
            ctl.next_repaint = Some(ctl.next_repaint.map_or(due, |t| t.min(due)));
        }

        let jobs = self.egui_ctx.tessellate(full.shapes, full.pixels_per_point);
        let size = ctl.window.inner_size();
        let mut textures = std::mem::take(&mut full.textures_delta);
        match &ctl.thread {
            Some(t) => t.submit(EguiFrame {
                size: (size.width, size.height),
                pixels_per_point: full.pixels_per_point,
                jobs,
                textures,
            }),
            None => textures.clear(),
        }

        // Agreed to in the window, or nothing to ask (`ui::leave`).
        if std::mem::take(&mut self.ui.quit_now) {
            let mut test = std::mem::take(&mut self.ui.test);
            test.shutdown(&mut self.show, &mut self.engine, &mut self.ui);
            self.ui.test = test;
            // The computers told the test is over before anything else.
            self.net_test_flush();
            self.engine.stop_all(0.0);
            event_loop.exit();
        }
    }

    fn handle_output_key(&mut self, event_loop: &ActiveEventLoop, event: &KeyEvent) {
        if event.state != ElementState::Pressed || event.repeat {
            return;
        }
        let Some(key) = egui_key(&event.logical_key) else {
            return;
        };
        let m = self.output_mods;
        let mods = egui::Modifiers {
            alt: m.alt_key(),
            ctrl: m.control_key(),
            shift: m.shift_key(),
            mac_cmd: cfg!(target_os = "macos") && m.super_key(),
            command: if cfg!(target_os = "macos") {
                m.super_key()
            } else {
                m.control_key()
            },
        };
        // A display computer has no other window and no menu to quit from:
        // Ctrl+Q (Command-Q on a Mac), as its card says, with no question.
        if self.is_display_computer() && play::quits(key, mods) {
            self.quit_display_computer(event_loop, "the quit key");
            return;
        }
        // As in the main window (`ui::output_key`): a cue's hotkey, Space, 0,
        // Esc, and in show mode the arrows.
        if !ui::output_key(key, mods, &mut self.show, &mut self.engine, &mut self.ui) {
            return;
        }
        self.ui.selected = self.engine.playhead;
        if let Some(ctl) = &self.control {
            ctl.window.request_redraw();
        }
    }
}

impl App {
    /// A Mac's app menu Quit (Cmd+Q, the Dock's Quit): through at once when
    /// nothing would be asked (or on a display computer, which asks nothing),
    /// else asked in the window as the close button is (`macwin::ask_before_quitting`).
    #[cfg(target_os = "macos")]
    fn mac_quit(&mut self, event_loop: &ActiveEventLoop) {
        let display = self.is_display_computer();
        // (A test, which asks nothing either, is ended in order on the way
        // out: through the window's quit, `render_control`.)
        crate::macwin::set_quit_freely(
            display || (!self.ui.test_locked && !ui::quit_would_ask(&self.engine, &self.ui)),
        );
        if crate::macwin::take_quit_asked() {
            if display {
                self.quit_display_computer(event_loop, "the app menu's Quit");
            } else {
                self.ui.quit_requested = true;
                if let Some(ctl) = &self.control {
                    ctl.window.request_redraw();
                }
            }
        }
    }

    /// A display computer quits at once: it has no show of its own to save
    /// (it plays its primary's) and nobody at it to ask.
    fn quit_display_computer(&mut self, event_loop: &ActiveEventLoop, how: &str) {
        // (What plays is stopped on the way out, in `exiting`.)
        log::info!("a display computer: quitting ({how})");
        event_loop.exit();
    }
}

/// The egui key of a key pressed in an output window, for `ui::output_key`:
/// the keys it can act on (a letter or digit, F1 to F12, Space, Esc, the arrows
/// and Page Up/Down).
fn egui_key(key: &Key) -> Option<egui::Key> {
    match key {
        Key::Character(c) => egui::Key::from_name(&c.to_uppercase()),
        Key::Named(n) => Some(match n {
            NamedKey::Space => egui::Key::Space,
            NamedKey::Escape => egui::Key::Escape,
            NamedKey::ArrowRight => egui::Key::ArrowRight,
            NamedKey::ArrowLeft => egui::Key::ArrowLeft,
            NamedKey::PageDown => egui::Key::PageDown,
            NamedKey::PageUp => egui::Key::PageUp,
            NamedKey::F1 => egui::Key::F1,
            NamedKey::F2 => egui::Key::F2,
            NamedKey::F3 => egui::Key::F3,
            NamedKey::F4 => egui::Key::F4,
            NamedKey::F5 => egui::Key::F5,
            NamedKey::F6 => egui::Key::F6,
            NamedKey::F7 => egui::Key::F7,
            NamedKey::F8 => egui::Key::F8,
            NamedKey::F9 => egui::Key::F9,
            NamedKey::F10 => egui::Key::F10,
            NamedKey::F11 => egui::Key::F11,
            NamedKey::F12 => egui::Key::F12,
            _ => return None,
        }),
        _ => None,
    }
}

impl App {
    /// Open the main window, or say why NewQ can't start and leave: without
    /// it there is nothing to carry on with.
    fn open_main_window(&mut self, event_loop: &ActiveEventLoop) {
        if let Err(why) = self.try_open_main_window(event_loop) {
            log::error!("NewQ could not start: {why}");
            self.start_failed = Some(why.clone());
            self.splash = None;
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("NewQ could not start")
                .set_description(format!(
                    "{why}\n\nThe log is in:\n{}",
                    crate::crash::log_dir().display()
                ))
                .show();
            event_loop.exit();
        }
    }

    /// The main window and the graphics card behind it: the slow part of starting.
    fn try_open_main_window(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        // Be told the moment the displays are rearranged (Mac), and have the
        // program looked at if the main loop ever freezes.
        #[cfg(target_os = "macos")]
        if self.screen_watch.is_none() {
            let wake = self.wake.clone();
            self.screen_watch = Some(crate::macwin::watch_screens(move || wake()));
            crate::freeze::start_watching(crate::crash::log_dir());
            let wake = self.wake.clone();
            if !crate::macwin::ask_before_quitting(move || wake()) {
                log::warn!("the app menu's Quit can't ask first: it quits at once");
            }
        }
        let window = Arc::new(
            event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title("NewQ")
                        .with_visible(false)
                        .with_window_icon(crate::branding::window_icon())
                        .with_inner_size(LogicalSize::new(1280.0, 760.0))
                        .with_min_inner_size(LogicalSize::new(800.0, 500.0))
                        .with_maximized(true),
                )
                .map_err(|e| format!("The main window could not be opened: {e}"))?,
        );
        self.display_handle = Some(event_loop.owned_display_handle());
        let instance = crate::gpu::instance_for(self.display_handle.clone());
        let (gpu, surface) = Gpu::new(instance, window.clone(), true)
            .map_err(|e| format!("The graphics card could not be set up: {e:#}"))?;
        self.note_gpu_kind(&gpu, false);
        let size = window.inner_size();
        let config = gpu
            .surface_config(&surface, (size.width, size.height))
            .ok_or("The graphics card can't draw to the main window")?;
        gpu.configure(&surface, &config);
        ui::setup_style(&self.egui_ctx);
        let state = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(gpu.device.limits().max_texture_dimension_2d as usize),
        );
        let thread = ControlThread::spawn(gpu.clone(), window.clone(), surface, config)
            .map_err(|e| format!("The main window's drawing could not be started: {e}"))?;
        self.gpu = Some(gpu);
        self.control = Some(ControlWindow {
            window,
            state,
            thread: Some(thread),
            next_repaint: Some(Instant::now()),
            last_paint: Instant::now(),
            shown: false,
            created: Instant::now(),
        });
        self.scan_monitors(event_loop);
        self.reconcile_outputs(event_loop);
        Ok(())
    }

    /// Why NewQ could not start, if it couldn't.
    pub fn start_failed(&self) -> Option<&str> {
        self.start_failed.as_deref()
    }

    /// A render thread that ended by itself (a panic in the graphics code, which
    /// has left its report) is started again on its window, so a display does
    /// not stay frozen on its last picture for the rest of the show. At most
    /// one restart every two seconds: a thread that falls over at once each
    /// time must not take the main loop with it.
    fn watch_render_threads(&mut self) {
        if self.recovery.is_some() {
            return;
        }
        let Some(gpu) = self.gpu.clone() else { return };
        if self
            .render_restart
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        let mut said = Vec::new();
        for (monitor, screen) in &mut self.screens {
            if !screen
                .thread
                .as_ref()
                .is_some_and(OutputThread::is_finished)
            {
                continue;
            }
            self.render_restart = Some(Instant::now());
            // The old thread took its surface with it, so the window is free
            // for a new one.
            screen.thread = None;
            match start_output_thread(&gpu, &screen.window, screen.slot) {
                Ok((thread, size)) => {
                    screen.thread = Some(thread);
                    screen.size = size;
                    said.push(format!(
                        "Display {}'s drawing stopped and was started again",
                        monitor + 1
                    ));
                }
                Err(e) => said.push(e.replace("{display}", &(monitor + 1).to_string())),
            }
            screen.sent.clear();
            screen.needs_redraw = true;
        }
        if let Some(ctl) = &mut self.control
            && ctl.thread.as_ref().is_some_and(ControlThread::is_finished)
        {
            self.render_restart = Some(Instant::now());
            ctl.thread = None;
            let size = ctl.window.inner_size();
            let started = gpu
                .instance
                .create_surface(ctl.window.clone())
                .map_err(|e| e.to_string())
                .and_then(|surface| {
                    let config = gpu
                        .surface_config(&surface, (size.width, size.height))
                        .ok_or("the graphics card can't draw to it")?;
                    gpu.configure(&surface, &config);
                    ControlThread::spawn(gpu.clone(), ctl.window.clone(), surface, config)
                        .map_err(|e| e.to_string())
                });
            match started {
                Ok(thread) => {
                    ctl.thread = Some(thread);
                    ctl.next_repaint = Some(Instant::now());
                    // The new renderer has none of the textures egui sent the
                    // old one: have the fonts sent again (see `watch_gpu`).
                    let mut fonts = ui::fonts();
                    self.gpu_restarts += 1;
                    fonts.families.insert(
                        egui::FontFamily::Name(format!("restart-{}", self.gpu_restarts).into()),
                        Vec::new(),
                    );
                    self.egui_ctx.set_fonts(fonts);
                    said.push("The main window's drawing stopped and was started again".into());
                }
                Err(e) => said.push(format!("The main window can't be drawn: {e}")),
            }
        }
        // A pop-out is opened again from the layout (`reconcile_popouts`).
        let before = self.popouts.len();
        self.popouts
            .retain(|p| !p.thread.as_ref().is_some_and(ControlThread::is_finished));
        if self.popouts.len() != before {
            self.render_restart = Some(Instant::now());
            said.push("A window's drawing stopped and was started again".into());
        }
        for line in said {
            self.engine.log(line);
        }
    }

    /// A second copy of NewQ was started (it left a request in the node
    /// folder and closed, `main.rs`): come to the front, and open the show it
    /// was given (asking first about unsaved changes, as File ▸ Open does).
    /// Looked for twice a second.
    fn take_handoffs(&mut self) {
        let now = Instant::now();
        if self
            .handoff_looked
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(500))
        {
            return;
        }
        self.handoff_looked = Some(now);
        for h in crate::net::node::take_handoffs(&crate::net::node::node_dir()) {
            log::info!(
                "NewQ was started again while open: this one comes to the front{}",
                h.show
                    .as_ref()
                    .map(|p| format!(" and opens {}", p.display()))
                    .unwrap_or_default()
            );
            if self.is_display_computer() {
                // Its control window stays hidden: its screens come forward.
                if let Some(w) = self.screens.values().next() {
                    w.window.focus_window();
                }
            } else if let Some(ctl) = &mut self.control {
                ctl.window.set_minimized(false);
                ctl.window.focus_window();
                ctl.next_repaint = Some(now);
            }
            if let Some(p) = h.show {
                if let Some(why) = handed_show_refused(
                    self.engine.is_active(),
                    self.ui.test_locked,
                    self.ui.net.me.on && self.ui.net.me.adopted() && !self.ui.net.is_primary(),
                ) {
                    self.engine.log(format!(
                        "NewQ was opened again with {}: not opened here, {why}",
                        p.display()
                    ));
                } else {
                    self.ui.handed_show = Some(p);
                }
            }
        }
    }

    /// Start NewQ again (asked by the primary): a new copy with the same
    /// arguments, then this one ends as a quit does.
    fn restart_self(&mut self, event_loop: &ActiveEventLoop) {
        let exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(e) => {
                self.engine
                    .problem(format!("NewQ couldn't start again: {e}"));
                return;
            }
        };
        let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        // Opened as a display computer from the control window: back as one.
        if play::restart_adds_display(self.play.display, &args) {
            args.push("--display".into());
        }
        match std::process::Command::new(exe)
            .args(args)
            // It waits for this one to let go of the node folder (main.rs).
            .env(crate::net::node::RESTARTING_ENV, "1")
            .spawn()
        {
            Ok(_) => {
                log::info!("starting NewQ again, as the primary asked");
                event_loop.exit();
            }
            Err(e) => self
                .engine
                .problem(format!("NewQ couldn't start again: {e}")),
        }
    }

    /// After a panic while a window was being drawn or its events handled: what
    /// was open in the controls may be what it fell over, so it is closed, and
    /// the window is drawn again.
    fn after_window_panic(&mut self) {
        self.ui.after_panic();
        if let Some(ctl) = &mut self.control {
            ctl.next_repaint = Some(Instant::now() + Duration::from_millis(100));
        }
    }
}

impl App {
    fn handle_window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        id: WindowId,
        event: WindowEvent,
    ) {
        if self.splash.as_ref().is_some_and(|s| s.id() == id) {
            match event {
                WindowEvent::RedrawRequested => {
                    if let Some(s) = &mut self.splash {
                        s.paint();
                    }
                    // Drawn (twice by now): the slow part of starting can begin.
                    if self.start_main_window.take().is_some() {
                        self.open_main_window(event_loop);
                    }
                }
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                    if let Some(s) = &mut self.splash {
                        s.paint();
                    }
                }
                // A click, a key or the close button sends it away early.
                WindowEvent::CloseRequested
                | WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    ..
                }
                | WindowEvent::KeyboardInput {
                    event:
                        KeyEvent {
                            state: ElementState::Pressed,
                            ..
                        },
                    ..
                } => self.splash = None,
                _ => {}
            }
            return;
        }
        let is_control = self.control.as_ref().is_some_and(|c| c.window.id() == id);
        if is_control {
            let ctl = self.control.as_mut().unwrap();
            let response = ctl.state.on_window_event(&ctl.window, &event);
            // egui-winit asks for a repaint after every RedrawRequested; honouring
            // that would redraw in a tight loop.
            if response.repaint && !matches!(event, WindowEvent::RedrawRequested) {
                ctl.window.request_redraw();
            }
            match event {
                WindowEvent::CloseRequested => {
                    self.ui.quit_requested = true;
                    ctl.window.request_redraw();
                }
                WindowEvent::Resized(_) => ctl.window.request_redraw(),
                WindowEvent::RedrawRequested => self.render_control(event_loop),
                _ => {}
            }
            return;
        }

        if let Some(i) = self.popouts.iter().position(|p| p.window.id() == id) {
            let p = &mut self.popouts[i];
            let response = p.state.on_window_event(&p.window, &event);
            if response.repaint && !matches!(event, WindowEvent::RedrawRequested) {
                p.window.request_redraw();
            }
            match event {
                WindowEvent::CloseRequested => {
                    let pane = p.pane;
                    self.ui.layout.dock_back(pane);
                    if let Some(ctl) = &self.control {
                        ctl.window.request_redraw();
                    }
                }
                WindowEvent::Resized(_) => {
                    p.window.request_redraw();
                    self.note_popout_geometry(id);
                }
                WindowEvent::Moved(_) => self.note_popout_geometry(id),
                WindowEvent::RedrawRequested => self.render_popout(id),
                _ => {}
            }
            return;
        }

        let Some(m) = self
            .screens
            .iter()
            .find(|(_, s)| s.window.id() == id)
            .map(|(m, _)| *m)
        else {
            return;
        };
        match event {
            // On a display computer (every monitor a window, no controls)
            // closing one (Alt+F4) quits, as the quit key does.
            WindowEvent::CloseRequested if self.is_display_computer() => {
                self.quit_display_computer(event_loop, "its window was closed");
            }
            WindowEvent::CloseRequested => {
                let on_it = self.screens[&m].outputs.clone();
                display_window_closed(&mut self.show, &mut self.engine, self.ui.show_mode, &on_it);
            }
            WindowEvent::Resized(size) => {
                if let Some(s) = self.screens.get_mut(&m) {
                    s.size = (size.width.max(1), size.height.max(1));
                    s.needs_redraw = true;
                }
                self.pin_output(m);
            }
            // The system moving an output window (a display rearranged under
            // it) is put right at once, not at the next pass of the loop.
            WindowEvent::Moved(_) => self.pin_output(m),
            WindowEvent::RedrawRequested => {
                if let Some(s) = self.screens.get_mut(&m) {
                    s.needs_redraw = true;
                }
            }
            WindowEvent::ModifiersChanged(mods) => self.output_mods = mods.state(),
            WindowEvent::KeyboardInput { event, .. } => self.handle_output_key(event_loop, &event),
            _ => {}
        }
    }
}

impl App {
    /// A panic in a part of the main loop that the rest can do without is
    /// reported, and the rest of the pass still runs.
    fn part(&mut self, what: &'static str, f: impl FnOnce(&mut App)) {
        let _ = crate::crash::survive(what, || f(self));
    }

    /// One pass of the main loop (see `about_to_wait`).
    fn pass(&mut self, event_loop: &ActiveEventLoop) {
        // Only the splash screen is up so far: the main window's set-up begins
        // once the splash has been drawn, or after a moment whatever happens.
        if self.control.is_none() {
            if self
                .start_main_window
                .is_some_and(|t| t.elapsed() > Duration::from_millis(300))
            {
                self.start_main_window = None;
                self.open_main_window(event_loop);
            }
            if self.control.is_none() {
                event_loop.set_control_flow(ControlFlow::WaitUntil(
                    Instant::now() + Duration::from_millis(50),
                ));
                return;
            }
        }
        // No call of the engine's own is under way between passes.
        self.engine.net_settle();
        self.take_handoffs();
        let now = Instant::now();
        if let Some(s) = &self.splash
            && crate::splash::due(
                s.opened,
                now,
                // (A display computer's control window is never shown.)
                self.control.as_ref().is_some_and(|c| c.shown) || self.is_display_computer(),
            )
        {
            self.splash = None;
        }
        let mut dt = now.duration_since(self.last_tick).as_secs_f64();
        self.last_tick = now;
        // While nothing is playing the loop sleeps for up to 500 ms, so the
        // gap before the first tick of a new cue is idle time, not a stall,
        // and must not count towards the cue's pre-wait or fade.
        if !self.was_active {
            dt = 0.0;
        }
        self.was_active = self.engine.is_active();
        let cpu = crate::crumbs::thread_cpu();
        let late = crate::crumbs::pulse_late();
        if dt > 0.1 && self.was_active {
            let took = Duration::from_secs_f64(dt);
            let part = self.crumbs.worst().unwrap_or("no part of the loop");
            let mut text = self.crumbs.report(took);
            if let (Some(a), Some(b)) = (self.cycle_cpu, cpu) {
                text.push_str(&format!(
                    "; the main thread worked for {} ms of it",
                    b.saturating_sub(a).as_millis()
                ));
            }
            text.push_str(&format!(
                "; a thread that only sleeps was {} ms late meanwhile ({})",
                late.as_millis(),
                if late * 2 > took {
                    "the whole program was held up"
                } else {
                    "the main thread alone was"
                }
            ));
            if part == "the show engine"
                && let Some(n) = &self.engine_note
            {
                text.push_str(&format!("; in the show engine: {n}"));
            }
            if let Some((instance, w, h, d, made)) = self.slowest_upload
                && d >= Duration::from_millis(15)
            {
                let name = self
                    .engine
                    .active
                    .iter()
                    .find(|a| a.instance == instance)
                    .and_then(|a| self.show.cue(a.cue_id))
                    .map_or_else(
                        || "a cue now ended".to_string(),
                        |c| format!("cue {} ({})", c.number, c.name),
                    );
                text.push_str(&format!(
                    "; the slowest picture was {name}'s, {w}x{h}, {} ms{}",
                    d.as_millis(),
                    if made {
                        " (its texture was made then)"
                    } else {
                        " (a frame handed to the upload thread)"
                    }
                ));
            }
            log::warn!("event loop stalled for {:.0} ms: {text}", dt * 1000.0);
            crate::crumbs::note_stall(crate::crumbs::Stall {
                at: now,
                ms: took.as_millis() as u64,
                part,
                past_minute: crate::crumbs::past_minute(took),
                text,
            });
        } else {
            self.crumbs.next_cycle();
        }
        self.cycle_cpu = cpu;
        self.engine_note = None;
        self.slowest_upload = None;

        // What went wrong on any thread since the last pass, for the operator.
        for told in crate::crash::take_notices() {
            self.engine.problem(told);
        }
        self.crumbs.skip();
        self.part("Checking the graphics and devices", |app| {
            app.watch_gpu();
            app.watch_render_threads();
            app.collect_devices();
        });
        self.crumbs.lap("graphics and device checks");
        self.part("Looking after the windows", |app| {
            app.pass_windows(event_loop, now);
        });
        self.part("Remote control", |app| {
            app.save_layout(false);
            app.pass_net();
            app.sync_audio_outputs();
            app.run_remote(now);
            app.sync_clicker();
        });
        self.crumbs.lap("layout, audio outputs and remote control");
        #[cfg(target_os = "macos")]
        self.mac_quit(event_loop);
        // The primary asked NewQ to start again.
        if self.play.restart {
            self.play.restart = false;
            self.restart_self(event_loop);
        }
        self.pass_show(event_loop, now, dt);
    }

    /// Run the audition on beside the show (`crate::audition`), by the time
    /// since the last pass (none after a rest, as the show's engine). Never
    /// while Test Mode holds the show.
    fn tick_audition(&mut self, now: Instant) {
        if self.ui.test_locked && self.ui.audition.is_active() {
            self.ui.audition.stop_all();
        }
        let dt = match self.audition_last {
            Some(t) if self.audition_was_active => now.saturating_duration_since(t).as_secs_f64(),
            _ => 0.0,
        };
        self.audition_last = Some(now);
        // An edit made while the window wasn't drawn reaches a running
        // audition too.
        if self.ui.audition.is_active() {
            self.ui.refresh_json(&self.show);
        }
        let epoch = self.ui.show_epoch();
        let revision = self.ui.show_revision();
        let output = self.ui.prefs.audition_output.clone();
        // Its picture is a preview: none is decoded unless one is to be shown.
        let pictures = ui::audition_pictures_wanted(&self.ui);
        let default = self.ui.default_audio_device.clone();
        self.ui.audition.tend(
            &self.show,
            &self.engine,
            revision,
            output.as_ref(),
            default.as_deref(),
            pictures,
        );
        self.ui
            .audition
            .tick(&self.show, &self.engine, epoch, revision, dt);
        self.audition_was_active = self.ui.audition.is_active();
    }

    /// The audition's picture for the Audition window: the display of the last
    /// visual cue auditioned (else the first with a picture), its layers made
    /// into textures of the audition's own, uploaded at the previews' pace (it
    /// is a preview: it gives way to the displays). None when there is none.
    fn audition_picture(&mut self) {
        let a = &self.ui.audition;
        let wanted = a.is_active() && self.ui.show_audition && !self.ui.prefs.audition_picture_off;
        let (Some(gpu), Some(e), true) = (self.gpu.clone(), a.engine(), wanted) else {
            self.audition_textures.clear();
            self.ui.audition_preview = None;
            return;
        };
        let live: HashSet<u64> = e.active.iter().map(|c| c.instance).collect();
        self.audition_textures
            .retain(|k, _| live.contains(&instance_of(*k)));
        let shown = a.display.filter(|d| !e.layers(*d).is_empty()).or_else(|| {
            self.show
                .outputs
                .iter()
                .map(|o| o.id)
                .find(|d| !e.layers(*d).is_empty())
        });
        let Some(id) = shown else {
            self.ui.audition_preview = None;
            return;
        };
        let level = self.preview_level();
        let now = Instant::now();
        let layers = if uploads_now(true, level, self.audition_uploaded, now) {
            self.audition_uploaded = Some(now);
            let (mut waiting, mut slowest, mut made) = (false, None, false);
            picture_layers(
                &mut self.audition_textures,
                &gpu,
                self.uploader.as_ref(),
                self.shaders.as_ref(),
                e.layers(id),
                &mut waiting,
                &mut slowest,
                &mut made,
            )
        } else {
            held_layers(&self.audition_textures, e.layers(id))
        };
        let canvas = self.picture_size(id);
        let name = self
            .show
            .output(id)
            .map_or_else(|| "a display".to_string(), |o| o.name.clone());
        self.ui.audition_preview = Some(PreviewOutput {
            id,
            name,
            layers,
            warp: crate::gpu::IDENTITY,
            mesh: None,
            slice: crate::gpu::Geometry::WHOLE,
            canvas,
            picture: canvas,
        });
    }

    /// The level the previews are drawn at now (Paused while they are off).
    fn preview_level(&self) -> crate::preview_pace::Level {
        if self.ui.prefs.previews_off || self.ui.preview_governor.held() {
            crate::preview_pace::Level::Paused
        } else {
            crate::preview_pace::effective(
                self.ui.preview_governor.governed(),
                self.ui.prefs.preview_cap,
            )
        }
    }

    /// The displays and the windows on them.
    fn pass_windows(&mut self, event_loop: &ActiveEventLoop, now: Instant) {
        // Output windows go back over their displays first, ahead of the look
        // at the displays, which the system can hold up for a long moment
        // while it rearranges them.
        self.pin_outputs();
        // The system's own word that the displays were rearranged makes the
        // look at them prompt; the poll every 2 s is the safety net.
        #[cfg(target_os = "macos")]
        let poked = crate::macwin::take_screens_changed();
        #[cfg(not(target_os = "macos"))]
        let poked = false;
        if poked || now.duration_since(self.last_monitor_scan) > Duration::from_secs(2) {
            if poked {
                log::info!("the system says the displays were rearranged");
                self.hide_output_pointers();
            }
            self.scan_monitors(event_loop);
        }
        // Once more, now the displays are known afresh.
        self.pin_outputs();
        self.crumbs.lap("looking at the displays");
        self.keep_main_window_home();
        self.settle_displays();
        self.reconcile_outputs(event_loop);
        self.keep_awake_for_outputs();
        self.reconcile_popouts(event_loop);
        self.popout_stopping.retain(|h| !h.is_finished());
        self.crumbs.lap("opening and closing windows");
    }

    /// The show itself: the engine, the pictures for the outputs, and when to
    /// come round again.
    fn pass_show(&mut self, event_loop: &ActiveEventLoop, now: Instant, dt: f64) {
        // However long it has been since the last look, by a steady clock: a
        // dialog or a stall is time that passed, a sleep is not.
        let gap = now.duration_since(self.last_clock_look).as_secs_f64();
        self.last_clock_look = now;
        self.part("The show engine", |app| {
            crate::crash::test_panic("engine");
            // Clock triggers are the primary's (R8); what they fire reaches the
            // others as commands.
            if app.sends_here() {
                app.engine.on_clock(&app.show, crate::clock::now(), gap);
            }
            let began = Instant::now();
            // Alone, `tick` as always; in a show network, by the shared clock.
            app.play_tick(dt);
            if began.elapsed() >= Duration::from_millis(50) {
                app.engine_note = Some(app.engine.tick_breakdown(&app.show));
            }
        });
        self.crumbs.lap("the show engine");
        self.part("Test Mode", |app| {
            let mut test = std::mem::take(&mut app.ui.test);
            // Put back whatever happens, or the test (and the show it is
            // holding for the user) would be lost with the panic.
            let done = crate::crash::survive("Test Mode", || {
                test.update(&mut app.show, &mut app.engine, &mut app.ui);
            });
            if done.is_none() {
                test.shutdown(&mut app.show, &mut app.engine, &mut app.ui);
            }
            app.ui.test = test;
        });
        self.crumbs.lap("test mode");
        self.part("The audition", |app| app.tick_audition(now));
        self.crumbs.lap("the audition");
        if self.autostart.is_some_and(|t| now >= t) {
            self.autostart = None;
            log::info!("autostart: GO");
            self.engine.go(&self.show);
        }
        self.part("The statistics log", |app| {
            if let Some(stats) = &mut app.stats {
                let engine = &app.engine;
                stats.frame(now, || crate::stats::Inputs {
                    playing: engine.active.len(),
                    started_total: engine.started_total(),
                    layers: engine.picture_layers(),
                    late_permille: crate::render::late_frames_permille(),
                    audio_permille: engine
                        .audio
                        .device_status(None)
                        .map_or(0, |d| d.load_permille),
                    audio_errors: crate::media::audio::stream_errors(),
                    previews: crate::stats::Previews::now(),
                });
            }
            app.sample_for_window(now);
        });
        self.crumbs.lap("the statistics log");
        // What control cues asked of the show (arming, disarming).
        // (Arms first, a step to undo; then switches, none: `variants_ui`.)
        let edits = self.engine.take_show_edits();
        if !edits.is_empty() {
            crate::ui::variants_ui::apply_show_edits(&mut self.show, &mut self.ui, edits);
            self.ui.json_stale = true;
        }
        // A variant choice the show has that the engine doesn't (made in the
        // top bar or Settings, an undo, OSC): switched as any switch is, so
        // the display computers switch with it (`engine/variants.rs`).
        self.engine.follow_show_choices(&self.show);

        // Drop GPU textures of cues that are no longer playing.
        let live: HashSet<u64> = self.engine.active.iter().map(|a| a.instance).collect();
        let before = self.textures.len();
        self.textures.retain(|k, _| live.contains(&instance_of(*k)));
        let removed_layer = self.textures.len() != before;
        self.crumbs.lap("dropping textures");

        // A screen still on its way after its cue ended plays on too: the
        // projectors and views follow it, and a display computer's hidden
        // control window won't ask for the frames.
        // (And a master on its way: each display is drawn as it glides.)
        let playing =
            self.engine.is_active() || self.engine.screens_moving() || self.engine.masters_moving();
        // One extra frame after the last layer stops, so outputs go to black.
        self.part("Drawing the outputs", |app| {
            crate::crash::test_panic("outputs");
            app.update_outputs(playing || removed_layer);
        });
        self.audition_picture();
        self.crumbs
            .lap("making the pictures (textures and uploads)");
        if let Some(gpu) = &self.gpu {
            // The upload thread submits what it writes. Without it, the
            // uploads just made are held until something is submitted, and the
            // windows that submit may not be drawing (a Mac stops presenting a
            // window that is in the background): a minute of video is gigabytes.
            if self.uploader.is_none() {
                gpu.flush_uploads();
                self.crumbs.lap("handing the uploads to the graphics card");
            }
            // For the stats log, every few seconds (the report is not free).
            if self.last_gpu_note.elapsed() >= Duration::from_secs(2) {
                self.last_gpu_note = Instant::now();
                gpu.note_allocated();
            }
        }
        self.crumbs.lap("asking the graphics card what it holds");

        self.reveal_windows(event_loop);
        self.crumbs.lap("showing windows");

        // The previews give way while the outputs fall behind; only the main
        // window's drawing reads this, never the outputs'.
        let preview_level = self.pace_previews(now, playing);
        // A paced preview held back its next picture: draw the window for it then.
        // Only that window: a pop-out's preview doesn't redraw the main window.
        for (window, at) in crate::render::take_preview_due() {
            let ours = |w: &Window| window.is_none_or(|id| id == w.id());
            if let Some(ctl) = &mut self.control
                && ours(&ctl.window)
            {
                ctl.next_repaint = Some(ctl.next_repaint.map_or(at, |t| t.min(at)));
            }
            for p in self.popouts.iter_mut().filter(|p| ours(&p.window)) {
                p.next_repaint = Some(p.next_repaint.map_or(at, |t| t.min(at)));
            }
        }
        let with_previews = crate::preview_pace::window_fps(
            preview_level,
            CONTROL_FPS_WITH_EMBEDDED,
            CONTROL_FPS_WHEN_PLAYING,
        );

        let mut next = now + Duration::from_millis(500);
        // An audition keeps the control window drawing and the loop ticking,
        // and nothing else: the house's outputs, the governor's reading, Test
        // Mode and the network read only the show's engine.
        let auditioning = self.ui.audition.is_active();
        if let Some(ctl) = &mut self.control {
            let previews = !self.ui.previews.is_empty();
            let mut due = ctl.next_repaint.is_some_and(|t| t <= now) || (previews && removed_layer);
            if playing || auditioning {
                let fps = if previews {
                    with_previews
                } else {
                    CONTROL_FPS_WHEN_PLAYING
                };
                let frame = Duration::from_secs_f64(1.0 / fps);
                due |= now.duration_since(ctl.last_paint) >= frame;
                next = next.min(ctl.last_paint + frame);
            }
            if due {
                ctl.next_repaint = None;
                ctl.window.request_redraw();
            }
            if let Some(t) = ctl.next_repaint {
                next = next.min(t);
            }
        }
        for p in &mut self.popouts {
            let mut due = p.next_repaint.is_some_and(|t| t <= now);
            if playing {
                let frame = Duration::from_secs_f64(1.0 / with_previews);
                due |= now.duration_since(p.last_paint) >= frame;
                next = next.min(p.last_paint + frame);
            }
            if due {
                p.next_repaint = None;
                p.window.request_redraw();
            }
            if let Some(t) = p.next_repaint {
                next = next.min(t);
            }
        }
        if playing || auditioning || self.uploads_waiting || self.stage_busy {
            next = next.min(now + TICK_WHILE_PLAYING);
        }
        // The 3D stage's drawing thread started again once it may, or let
        // go when idle.
        if let Some(t) = self.stage.wake_at() {
            next = next.min(t.max(now + TICK_WHILE_PLAYING));
        }
        // A display's MPCDI file being read or baked, or looked at for a
        // change.
        if let Some(t) = self.mpcdi.wake_at(now) {
            next = next.min(t.max(now + TICK_WHILE_PLAYING));
        }
        // An output window waiting to be shown is looked at again soon.
        if self.screens.values().any(|s| !s.shown) {
            next = next.min(now + TICK_WHILE_PLAYING);
        }
        if let Some(t) = self.play_wake(now) {
            next = next.min(t);
        }
        if let Some(t) = self.line_up_wake(now) {
            next = next.min(t);
        }
        if let Some(t) = self.align_wake(now) {
            next = next.min(t);
        }
        if let Some(s) = &self.splash {
            // Look again when it is time for the splash to go.
            next = next.min((s.opened + crate::splash::HOLD).max(now + Duration::from_millis(50)));
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(next));
    }
}

impl ApplicationHandler for App {
    /// A remote-control message arrived; `about_to_wait`, which runs next, acts on it.
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: ()) {}

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.control.is_some() || self.start_main_window.is_some() {
            return;
        }
        // The splash goes up first, and the main window's set-up (the graphics
        // card, which is the slow part) waits until it has been drawn.
        // (Not on a display computer started as one: its monitors go straight
        // to their cards.)
        if std::env::var_os("NEWQ_NO_SPLASH").is_none()
            && !self.play.display
            && let Some(splash) = crate::splash::Splash::open(event_loop)
        {
            splash.request_redraw();
            self.splash = Some(splash);
            self.start_main_window = Some(Instant::now());
            return;
        }
        self.open_main_window(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let redraw = matches!(event, WindowEvent::RedrawRequested);
        let name = if self.control.as_ref().is_some_and(|c| c.window.id() == id) {
            if redraw {
                "drawing the control window"
            } else {
                "control window events"
            }
        } else if self.popouts.iter().any(|p| p.window.id() == id) {
            "pop-out window events"
        } else {
            "output window events"
        };
        self.crumbs.skip();
        if let WindowEvent::KeyboardInput { event: key, .. } = &event {
            self.clicker_in_window(key);
        }
        // A panic in the controls (or any window's events) is reported and
        // the show plays on; the window is drawn afresh at the next event.
        let what = if redraw {
            "Drawing a window"
        } else {
            "A window's events"
        };
        if crate::crash::survive(what, || self.handle_window_event(event_loop, id, event)).is_none()
        {
            self.after_window_panic();
        }
        self.crumbs.lap(name);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "macos")]
        crate::freeze::beat();
        // A panic anywhere in the pass is reported and the loop comes round
        // again: the render threads go on showing what they have, the audio
        // goes on playing, and the next pass picks the show up.
        if crate::crash::survive("The main loop", || self.pass(event_loop)).is_none() {
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(20),
            ));
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        // The other computers hear that this one leaves on purpose: a backup
        // doesn't take control by itself for it (`net::failover`).
        self.net.leave();
        // A test ended by the quit told the computers so (`End`): sent before
        // the show network closes, or they would measure on, muted.
        self.net_test_flush();
        // Let every stream finish what it has been given, so a recording's file
        // is closed (a MOV or MP4 cut off before that cannot be played). Each
        // is bounded (`CaptureThread::stop`), and they stop together.
        let stops: Vec<_> = self
            .streams
            .drain()
            .filter_map(|(_, r)| {
                std::thread::Builder::new()
                    .name("stream-stop".into())
                    .spawn(move || r.thread.stop())
                    .ok()
            })
            .collect();
        for s in stops {
            let _ = s.join();
        }
        // The streaming server NewQ runs goes with it.
        self.hosting_runner = None;
        // Stopped here, not caught as an input for the show network.
        self.engine.net_set_mode(crate::engine::NetMode::Off);
        self.engine.stop_all(0.0);
        self.save_layout(true);
        if let Some(t) = self.control.as_mut().and_then(|c| c.thread.take()) {
            drop(t.quit());
        }
        for p in &mut self.popouts {
            if let Some(t) = p.thread.take() {
                drop(t.quit());
            }
        }
        self.screens.clear();
    }
}

/// Say in the log which devices of a kind have come and gone since the last
/// look (what was plugged in or pulled out during a show).
fn log_device_change(kind: &str, before: &[String], now: &[String]) {
    for (verb, names) in device_changes(before, now) {
        log::info!("{kind} {verb}: {}", names.join(", "));
    }
}

/// What is in `now` and not in `before` ("connected") and the other way
/// round ("disconnected"), leaving out whichever is empty.
fn device_changes(before: &[String], now: &[String]) -> Vec<(&'static str, Vec<String>)> {
    let only = |a: &[String], b: &[String]| -> Vec<String> {
        a.iter().filter(|n| !b.contains(n)).cloned().collect()
    };
    [
        ("connected", only(now, before)),
        ("disconnected", only(before, now)),
    ]
    .into_iter()
    .filter(|(_, names)| !names.is_empty())
    .collect()
}

/// Resolve a saved display to a monitor index: by name first, then by position
/// (so a show moved to a venue with differently named projectors still works),
/// but never by position onto the main window's own display.
/// After the displays change, how long the main window is held on its own
/// display while the system settles.
const HOME_GRACE: Duration = Duration::from_secs(5);

/// Whether the main window should be put back on its display: only just
/// after the displays changed, only if that display is still there, and only
/// if it isn't on it.
/// Windows that stand on a display that is still connected but has another
/// number now: (old number, new number), from the number each window is kept
/// under and the displays as listed now.
fn renumbered<H: PartialEq>(have: &[(usize, &H)], now: &[H]) -> Vec<(usize, usize)> {
    have.iter()
        .filter_map(|(m, h)| {
            let new = now.iter().position(|x| x == *h)?;
            (new != *m).then_some((*m, new))
        })
        .collect()
}

/// Whether the main window's remembered display has been disconnected.
fn control_displaced(home_known: bool, home_connected: bool) -> bool {
    home_known && !home_connected
}

/// How long the main window has to stay on a display before that is its home.
const HOME_DWELL: Duration = Duration::from_secs(10);

/// Where the main window lives. The display it is on becomes its home only
/// after it has stayed there for `HOME_DWELL`, and never while its home is
/// disconnected: closing a laptop's lid moves the window to the other display
/// before the system says the first is gone, and that move is not a choice.
struct HomeTracker<H> {
    home: Option<H>,
    /// The display it is on now and since when.
    here: Option<(H, Instant)>,
}

impl<H> Default for HomeTracker<H> {
    fn default() -> Self {
        HomeTracker {
            home: None,
            here: None,
        }
    }
}

impl<H: PartialEq + Clone> HomeTracker<H> {
    fn observe(&mut self, here: Option<&H>, now: Instant, home_connected: bool) {
        let Some(h) = here else { return };
        if self.here.as_ref().is_none_or(|(c, _)| c != h) {
            self.here = Some((h.clone(), now));
        }
        let since = self.here.as_ref().map_or(now, |(_, t)| *t);
        let settled = now.duration_since(since) >= HOME_DWELL;
        if self.home.is_none() || (home_connected && settled) {
            self.home = Some(h.clone());
        }
    }

    /// The window has been on the display it is on for long enough.
    fn settled_here(&self, now: Instant) -> bool {
        self.here
            .as_ref()
            .is_some_and(|(_, t)| now.duration_since(*t) >= HOME_DWELL)
    }
}

fn should_return_home(settling: bool, home_connected: bool, at_home: bool) -> bool {
    settling && home_connected && !at_home
}

/// How long to wait for the main window to be placed on a display before
/// assuming it is on the primary one.
const CONTROL_WAIT: Duration = Duration::from_secs(2);

/// Which display routing should treat the main window as being on. The
/// window's own answer when it has one; while it has none, `None` (hold off
/// opening outputs, which could land on top of it); after `CONTROL_WAIT`,
/// the primary display.
fn control_for_routing(
    found: Option<usize>,
    primary: Option<usize>,
    waited: Duration,
) -> Option<Option<usize>> {
    match found {
        Some(m) => Some(Some(m)),
        None if waited < CONTROL_WAIT => None,
        None => Some(primary),
    }
}

/// Decide where each enabled output is drawn (`None` = only in the main
/// window). An output is on the monitor its display was assigned to, and
/// nowhere else: with that monitor gone it isn't shown on another, and
/// nothing is picked automatically.
fn route_outputs(
    outputs: &[OutputConfig],
    monitors: &[MonitorKey],
    control: Option<usize>,
    me: crate::show::NodeId,
) -> HashMap<OutputId, Option<Target>> {
    outputs
        .iter()
        .filter(|o| o.enabled)
        .map(|o| {
            let display = match o.within {
                None => Some(o),
                Some(d) => outputs.iter().find(|x| x.id == d && x.within.is_none()),
            }
            // A display of another computer of a show network: no window here
            // (its picture is still previewed in the main window).
            .filter(|d| d.is_on(me));
            let target = display.and_then(|d| {
                match display_state(d.monitor.as_ref(), d.twins, monitors, control) {
                    DisplayState::Connected(monitor) => Some(Target {
                        monitor,
                        area: if o.is_sub_display() {
                            o.area
                        } else {
                            Corners::default()
                        },
                    }),
                    _ => None,
                }
            });
            (o.id, target)
        })
        .collect()
}

/// The uploads thread polls the device; when it hasn't for this long, the
/// main thread does (a lost device would otherwise go unnoticed).
const UPLOADER_POLL_PATIENCE: Duration = Duration::from_secs(1);

/// A stopped uploads thread is started again at most this often (one that
/// panics at once would otherwise be started every pass); meanwhile pictures
/// are written on the main thread.
const UPLOADS_RESTART_EVERY: Duration = Duration::from_millis(1500);

/// Whether to start the uploads thread, last found stopped at `stopped`.
fn upload_restart_due(stopped: Option<Instant>, now: Instant) -> bool {
    stopped.is_none_or(|t| now.saturating_duration_since(t) >= UPLOADS_RESTART_EVERY)
}

/// The textures of an output's layers, made or brought up to date, as the
/// layers to draw. A texture is made with its first picture in (written here,
/// `upload::first`), so a hard cut has the new picture on the pass the old one
/// went; later pictures go through the uploads thread. A layer whose texture
/// still holds nothing (a frame too short to write) is left out and
/// `waiting` set.
#[allow(clippy::too_many_arguments)]
fn picture_layers(
    textures: &mut HashMap<u64, (Arc<LayerTexture>, u64)>,
    gpu: &Gpu,
    up: Option<&upload::Uploader>,
    shaders: Option<&crate::shader::ShaderRunner>,
    engine_layers: Vec<crate::engine::LayerRef<'_>>,
    waiting: &mut bool,
    slowest: &mut Option<(u64, u32, u32, Duration, bool)>,
    made_any: &mut bool,
) -> Vec<OutputLayer> {
    let mut layers = Vec::new();
    for l in engine_layers {
        // Its mask file's picture, uploaded beside it (`mask_key`).
        if let Some(img) = &l.mix.image.image
            && l.mix.mask.file().is_some()
        {
            let key = mask_key(l.instance);
            let next = next_mask_key(l.instance);
            let version = l.mix.image.version;
            let size = (img.width, img.height);
            let fits = |t: &LayerTexture| (t.width, t.height) == size;
            match textures.get_mut(&key) {
                Some(entry) if fits(&entry.0) => {
                    if entry.1 != version {
                        upload::image(up, gpu, &entry.0, img);
                        entry.1 = version;
                    }
                    textures.remove(&next);
                }
                // A new picture of another size: the old one stays until the
                // new one's texture is filled.
                Some(_) => {
                    if !textures
                        .get(&next)
                        .is_some_and(|(t, v)| fits(t) && *v == version)
                    {
                        let tex = Arc::new(LayerTexture::new_rgba(gpu, size.0, size.1));
                        upload::first(up, gpu, &tex, upload::Kind::Rgba, &img.data);
                        textures.insert(next, (tex, version));
                    }
                    if textures[&next].0.is_filled() {
                        if let Some(n) = textures.remove(&next) {
                            textures.insert(key, n);
                        }
                    } else {
                        *waiting = true;
                    }
                }
                None => {
                    let tex = Arc::new(LayerTexture::new_rgba(gpu, size.0, size.1));
                    upload::first(up, gpu, &tex, upload::Kind::Rgba, &img.data);
                    textures.insert(key, (tex, version));
                }
            }
            if !textures[&key].0.is_filled() {
                *waiting = true;
            }
        } else if l.mix.mask.file().is_none() {
            // No mask file any more: its picture goes.
            textures.remove(&mask_key(l.instance));
            textures.remove(&next_mask_key(l.instance));
        }
        // A card in place of a cue whose mask file isn't here has a texture
        // of its own: never the cue's own picture's (their versions count
        // apart).
        let at = if l.mask_card {
            card_key(l.instance)
        } else {
            textures.remove(&card_key(l.instance));
            l.instance
        };
        let began = Instant::now();
        let before = textures.get(&at).map(|e| Arc::as_ptr(&e.0));
        let entry = match &l.source {
            LayerSource::Video(p) => {
                let Some(frame) = p.current() else { continue };
                // 10-bit frames on a card that reads no 16-bit textures (one
                // rebuilt after a loss): not shown, said once. A cue started
                // from now is decoded at 8 (`Engine::deep_outputs`).
                if p.deep && !gpu.reads_deep() {
                    if !WIDE_REFUSED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        log::warn!(
                            "a film decoded at 10 bits can't be shown: this graphics card reads no 16-bit textures; start its cue again to play it at 8"
                        );
                    }
                    continue;
                }
                let kind = match frame.hap {
                    Some(_) => upload::Kind::Bc,
                    None if p.rgba => upload::Kind::Rgba,
                    None => upload::Kind::Yuv,
                };
                // (10-bit frames, `p.deep`, go to a texture of 16-bit samples.)
                // A seek can bring a player of another size (the output was
                // resized since the cue started), or of another kind of frame:
                // they need a texture of their own, or would not be shown.
                let fits = |t: &LayerTexture| {
                    let right_kind = match frame.hap {
                        Some(f) => t.is_bc(f),
                        None => {
                            !t.is_bc_any()
                                && p.rgba == t.is_rgba()
                                && p.deep == t.is_wide()
                                && p.float == t.is_float()
                        }
                    };
                    (t.width, t.height) == (p.width, p.height) && right_kind
                };
                match textures.get_mut(&l.instance) {
                    Some(entry) if fits(&entry.0) => {
                        if entry.1 != p.serial {
                            upload::copy(up, gpu, &entry.0, kind, &frame.data);
                            entry.1 = p.serial;
                        }
                    }
                    _ => {
                        let tex = Arc::new(match frame.hap {
                            Some(f) => LayerTexture::new_bc(gpu, p.width, p.height, f),
                            None => video_texture(gpu, p),
                        });
                        upload::first(up, gpu, &tex, kind, &frame.data);
                        textures.insert(l.instance, (tex, p.serial));
                    }
                }
                &textures[&l.instance]
            }
            LayerSource::Image(img, version) => {
                let version = *version;
                // A still decoded at 16 bits on a card without 16-bit
                // textures (a device rebuilt on another adapter): as a film's.
                if img.depth != ImageDepth::Eight && !gpu.reads_deep() {
                    if !WIDE_REFUSED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        log::warn!(
                            "a picture decoded at 16 bits can't be shown: this graphics card reads no 16-bit textures; start its cue again to show it at 8"
                        );
                    }
                    continue;
                }
                let fits = |t: &LayerTexture| {
                    (t.width, t.height) == (img.width, img.height) && image_fits(t, img.depth)
                };
                match textures.get_mut(&at) {
                    // A clock or timer is drawn again as the time changes.
                    Some(entry) if fits(&entry.0) => {
                        if entry.1 != version {
                            upload::image(up, gpu, &entry.0, img);
                            entry.1 = version;
                        }
                    }
                    _ => {
                        let tex = Arc::new(image_texture(gpu, img));
                        upload::first(up, gpu, &tex, upload::Kind::Rgba, &img.data);
                        textures.insert(at, (tex, version));
                    }
                }
                &textures[&at]
            }
            // Drawn by its shader on the shaders' thread, into a texture of
            // its own at its display's size, again when its uniforms move.
            LayerSource::Shader(s) => {
                let (Some(runner), Some(src)) = (shaders, &s.source) else {
                    continue;
                };
                // One that doesn't compile draws nothing and is never shown:
                // nothing to wait for.
                if matches!(crate::shader::status(src.id), Some(Err(_))) {
                    continue;
                }
                let fits = |t: &LayerTexture| (t.width, t.height) == s.size && t.is_target();
                match textures.get_mut(&l.instance) {
                    Some(entry) if fits(&entry.0) => {
                        // (At most once a refresh: a frame not drawn now is
                        // asked for again at the next pass.)
                        if entry.1 != s.frame
                            && runner.draw(src.clone(), entry.0.clone(), s.uniforms)
                        {
                            entry.1 = s.frame;
                        }
                    }
                    _ => {
                        let tex = Arc::new(LayerTexture::new_target(gpu, s.size.0, s.size.1));
                        runner.draw(src.clone(), tex.clone(), s.uniforms);
                        textures.insert(l.instance, (tex, s.frame));
                    }
                }
                &textures[&l.instance]
            }
            LayerSource::Solid(color) => textures.entry(l.instance).or_insert_with(|| {
                let tex = Arc::new(LayerTexture::new_rgba(gpu, 2, 2));
                upload::first(up, gpu, &tex, upload::Kind::Rgba, &color.repeat(4));
                (tex, 1)
            }),
        };
        let took = began.elapsed();
        let made = before != Some(Arc::as_ptr(&entry.0));
        *made_any |= made;
        if slowest.is_none_or(|(.., d, _)| took > d) {
            *slowest = Some((l.instance, entry.0.width, entry.0.height, took, made));
        }
        // A texture that holds nothing yet is not worth showing (a YUV one of
        // zeros is green).
        if !entry.0.is_filled() {
            *waiting = true;
            continue;
        }
        let texture = entry.0.clone();
        layers.push(Mixed::of(&l, texture, textures));
    }
    Mixed::resolve(layers)
}

/// How bright display `id` is drawn (its master cover's level): the picture
/// master's, its own and (a sub display) that of the display it is part of
/// (`source`); or, for one drawn from other displays' pictures (`composed`:
/// a mapped projector's, one showing the 3D stage), its own alone, theirs
/// being in those pictures already.
fn cover_level(engine: &Engine, id: OutputId, source: OutputId, composed: bool) -> f32 {
    if composed {
        engine.display_master_own(id)
    } else {
        engine.display_master(id, source)
    }
}

/// The cover a display's master draws over its whole picture: `black` at
/// one less `level` (the display's brightness, 0 to 1), so the picture under
/// it shows at `level` of itself, whatever is blended or masked there.
fn master_cover(black: Arc<LayerTexture>, level: f32) -> OutputLayer {
    OutputLayer {
        texture: black,
        opacity: (1.0 - level).clamp(0.0, 1.0),
        fit: Fit::Stretch,
        transform: LayerTransform::default(),
        color: ColorAdjust::default(),
        fx: Default::default(),
        mix: Default::default(),
    }
}

/// Where a layer's mask file's picture is kept among the layers' textures:
/// beside its instance's, by the top bit (instances never reach it).
const MASK_BIT: u64 = 1 << 63;
/// And the card shown in its place while its mask file isn't here.
const CARD_BIT: u64 = 1 << 62;
/// And a mask file's new picture of another size, until it is filled.
const NEXT_MASK_BIT: u64 = 1 << 61;

fn card_key(instance: u64) -> u64 {
    instance | CARD_BIT
}

fn next_mask_key(instance: u64) -> u64 {
    instance | NEXT_MASK_BIT
}

fn mask_key(instance: u64) -> u64 {
    instance | MASK_BIT
}

/// The instance a key of the layers' textures belongs to (its own picture's
/// or its mask file's), for letting go of those of cues gone.
fn instance_of(key: u64) -> u64 {
    key & !(MASK_BIT | CARD_BIT | NEXT_MASK_BIT)
}

/// A layer made for drawing, with what finding its track matte needs.
struct Mixed {
    layer: OutputLayer,
    instance: u64,
    /// The layer it takes as its track matte (`LayerRef::matte`), if it
    /// has one.
    matte: Option<Option<u64>>,
    is_matte: bool,
}

impl Mixed {
    /// `l` with `texture`, its blend mode and masks (its mask file's
    /// picture from `textures`, as uploaded; a track matte found later).
    fn of(
        l: &crate::engine::LayerRef<'_>,
        texture: Arc<LayerTexture>,
        textures: &HashMap<u64, (Arc<LayerTexture>, u64)>,
    ) -> Mixed {
        use crate::layer_mix::{LayerMix, MaskSource, MaskTexture};
        use crate::show::MaskFrom;
        let mask = &l.mix.mask;
        // A card for a file not here yet is shown whole; a cue in a ring of
        // track mattes, plain (`find_mattes`).
        let picture = mask
            .picture
            .as_ref()
            .filter(|p| p.draws() && !l.carded && !l.matte_cycle);
        let source = |from| MaskSource {
            from,
            alpha: picture.is_some_and(|p| p.channel == crate::show::MaskChannel::Alpha),
            invert: picture.is_some_and(|p| p.invert),
        };
        let mix = LayerMix {
            blend: if l.carded {
                crate::show::BlendMode::Normal
            } else {
                l.mix.blend.here()
            },
            shape: mask
                .shape
                .as_ref()
                .filter(|s| s.draws() && !l.carded)
                .cloned(),
            // A card for a file not here yet is shown whole, never wiped.
            wipe: l.wipe.filter(|_| !l.carded),
            picture: picture.map(|p| match p.from {
                // A file's picture once read and uploaded; nothing of the
                // cue shows till then, inverted or not.
                MaskFrom::File(_) => source(
                    textures
                        .get(&mask_key(l.instance))
                        .filter(|(t, _)| t.is_filled() && l.mix.image.is_ready())
                        .map_or(MaskTexture::NotReady, |(t, _)| MaskTexture::Own(t.clone())),
                ),
                // Found with the other layers (`resolve`).
                _ => source(MaskTexture::Missing),
            }),
        };
        let wants_matte = picture.is_some_and(|p| matches!(p.from, MaskFrom::Cue(_)));
        Mixed {
            layer: OutputLayer {
                texture,
                opacity: l.opacity,
                fit: l.fit,
                transform: l.transform,
                color: l.color,
                fx: l.fx,
                mix,
            },
            instance: l.instance,
            matte: wants_matte.then_some(l.matte),
            is_matte: l.is_matte,
        }
    }

    /// The layers to draw: each track matte's picture given to the layers
    /// that take it (where it is drawn, at its opacity), and not drawn
    /// itself.
    fn resolve(layers: Vec<Mixed>) -> Vec<OutputLayer> {
        use crate::layer_mix::MaskTexture;
        let mattes: Vec<(u64, MaskTexture)> = layers
            .iter()
            .filter(|m| m.is_matte)
            .map(|m| {
                let l = &m.layer;
                (
                    m.instance,
                    MaskTexture::Layer {
                        texture: l.texture.clone(),
                        fit: l.fit,
                        transform: l.transform,
                        opacity: l.opacity,
                    },
                )
            })
            .collect();
        layers
            .into_iter()
            .filter(|m| !m.is_matte)
            .map(|mut m| {
                if let (Some(want), Some(p)) = (m.matte, m.layer.mix.picture.as_mut()) {
                    p.from = want
                        .and_then(|i| mattes.iter().find(|(at, _)| *at == i))
                        .map_or(MaskTexture::Missing, |(_, t)| t.clone());
                }
                m.layer
            })
            .collect()
    }
}

/// The layers as they are on the graphics card now, nothing uploaded or made:
/// a preview-only output's while the previews give way (`update_outputs`).
/// The mapped pictures' lens maps and targets, by display and use.
/// With each, the shape (width per height) its map was made at, which
/// the moving screens are drawn through (`lensmap::lens_matrix`).
type MappedTargets = HashMap<
    (OutputId, crate::mapped::MapUse),
    (Arc<LayerTexture>, Arc<crate::mapped::LensMap>, f32),
>;

/// The movable screens' pieces (`mapped::live::movable_pieces`), kept with
/// what they were made from: the scene's key and which screens are movable
/// (the scene's key doesn't hash the cues that make a screen movable).
#[derive(Default)]
struct MovablePieces {
    made_from: Option<(u64, Vec<crate::stage3d::SurfaceId>)>,
    pieces: Vec<crate::mapped::live::MovablePiece>,
}

impl MovablePieces {
    /// Made again if the scene or the movable screens changed.
    fn refresh(&mut self, show: &Show, stage: &crate::ui::stage_view::StageShared) {
        let movable = show.movable_screens();
        let from = (stage.scene_key, movable.iter().copied().collect::<Vec<_>>());
        if self.made_from.as_ref() != Some(&from) {
            self.pieces = crate::mapped::live::movable_pieces(show, &stage.scene, &movable);
            self.made_from = Some(from);
        }
    }
}

/// What of the mapped pictures was last sent to a window: each frame's map
/// (`LensMap::stamp`) and its canvases' layers' places. A change is a redraw
/// though nothing plays (a map made, a sub display on a canvas dragged).
/// And where its moving screens were (a *Put at* while nothing plays).
type MapsSent = Vec<(
    u64,
    Vec<(OutputId, (u32, u32), Vec<Geometry>)>,
    Vec<crate::mapped::MovingShot>,
)>;

fn maps_sent(frames: &[crate::mapped::MappedFrame]) -> MapsSent {
    frames
        .iter()
        .map(|f| {
            let feeds = f
                .feeds
                .iter()
                .map(|c| {
                    let places = c.groups.iter().map(|g| g.geometry.clone()).collect();
                    (c.output, c.canvas, places)
                })
                .collect();
            (f.map.stamp(), feeds, crate::mapped::moving_shots(&f.moving))
        })
        .collect()
}

/// Make the slots `owner` will draw `frame`'s canvases' layers through
/// (as its `i`th frame), here on the main thread, so the output thread makes none.
fn make_map_slots(owner: crate::mapped::MapOwner, i: usize, frame: &crate::mapped::MappedFrame) {
    for (j, feed) in frame
        .feeds
        .iter()
        .take(crate::mapped::MAX_FEEDS)
        .enumerate()
    {
        for l in feed.groups.iter().flat_map(|g| &g.layers) {
            l.texture.ensure_slot(owner.slot(i, j));
        }
    }
}

/// Whether display `o` is one a stream can be sent from: a whole display,
/// on, not part of another's picture, unless it is mapped (a blended pair
/// turned mapped keeps its parts in the file, and is streamed as its own
/// mapped picture).
fn may_stream(show: &Show, o: &OutputConfig) -> bool {
    o.enabled
        && !o.is_sub_display()
        && (show.part_of(o.id).is_none() || show.mapped_projector(o.id).is_some())
}

/// The lens maps of the mapped pictures `wanted` here, by display and use,
/// each with the target it is drawn into (the map's size; made again only
/// when that changes). A map not made yet is left out, and its display is
/// black. Targets no longer drawn are let go. `shaped` gives the picture's
/// shape for a map drawn into a picture of another (a 3D view's light:
/// `StageLive::lens_map_shaped`), None for the projector's own at that size.
fn lens_maps(
    gpu: &Gpu,
    show: &Show,
    wanted: &[crate::mapped::MapWanted],
    shaped: &dyn Fn(&crate::mapped::MapWanted) -> Option<f32>,
    stage: &mut crate::stage_live::StageLive,
    targets: &mut HashMap<(OutputId, crate::mapped::MapUse), Arc<LayerTexture>>,
) -> MappedTargets {
    let mut out = HashMap::new();
    for w in wanted {
        let shape = shaped(w);
        let map = match shape {
            Some(aspect) => stage.lens_map_shaped(w.projector, w.size, aspect, w.use_),
            None => stage.lens_map(w.projector, w.size, w.use_),
        };
        let Some(map) = map else {
            continue;
        };
        // The shape `lens_map` makes it at: the projector's at its size.
        let aspect = shape.unwrap_or_else(|| {
            show.stage3d
                .projector(w.projector)
                .map_or(16.0 / 9.0, |p| p.aspect(w.size))
        });
        let key = (w.display, w.use_);
        // A 16-bit display's window draws its mapped picture at 16 bits
        // (`deep.rs`); a stream and a 3D view's light at 8.
        let deep =
            w.use_ == crate::mapped::MapUse::Window && show.precision_of(w.display).is_deep();
        let target = match targets.get(&key) {
            Some(t) if (t.width, t.height) == map.size && t.is_deep_target() == deep => t.clone(),
            _ => {
                let t = Arc::new(target_at(gpu, map.size, deep));
                targets.insert(key, t.clone());
                t
            }
        };
        out.insert(key, (target, map, aspect));
    }
    targets.retain(|k, _| out.contains_key(k));
    out
}

/// The displays whose pictures `maps` show: their canvases, the whole
/// pictures those are, and the sub displays within them (as
/// `stage_live::feeds_wanted` has them for a display showing the stage).
fn canvases_of<'a>(
    show: &Show,
    maps: impl Iterator<Item = &'a crate::mapped::LensMap>,
) -> HashSet<OutputId> {
    let mut out = HashSet::new();
    for map in maps {
        for o in &map.feeds {
            let whole = show.whole_picture(*o);
            out.insert(*o);
            out.insert(whole);
            for s in show.outputs.iter().filter(|s| s.within == Some(whole)) {
                out.insert(s.id);
            }
        }
    }
    out
}

/// The mapped frames for `maps`: each map's canvases, in its order, from
/// `pictures` (a canvas with nothing to show keeps its place, black), and
/// the movable screens' `pieces` where `places` (the engine's, this tick)
/// has them, seen through the projector's lens at its map's shape.
fn mapped_frames(
    show: &Show,
    maps: &MappedTargets,
    pictures: &HashMap<OutputId, crate::stage_live::PictureLayers>,
    pieces: &[crate::mapped::live::MovablePiece],
    places: &[(crate::stage3d::SurfaceId, crate::stage3d::Placement)],
) -> HashMap<(OutputId, crate::mapped::MapUse), crate::mapped::MappedFrame> {
    maps.iter()
        .filter_map(|(key, (target, map, aspect))| {
            let p = show.mapped_projector(key.0)?;
            let feeds = map
                .feeds
                .iter()
                .map(
                    |o| match crate::stage_live::feed_groups(show, *o, pictures) {
                        Some((groups, canvas)) => crate::mapped::FeedFrame {
                            output: *o,
                            groups,
                            canvas,
                        },
                        None => crate::mapped::FeedFrame {
                            output: *o,
                            groups: Vec::new(),
                            canvas: (16, 16),
                        },
                    },
                )
                .collect();
            let frame = crate::mapped::MappedFrame {
                target: target.clone(),
                map: map.clone(),
                feeds,
                moving: crate::mapped::live::moving_for(
                    show,
                    pieces,
                    places,
                    &map.feeds,
                    p.position(),
                ),
                lens: crate::stage3d::lensmap::lens_matrix(p, *aspect),
                // A stream is what the projector is asked to show, before any
                // blending (mapping plan 4.5).
                shares: key.1 != crate::mapped::MapUse::Stream,
                gamma: p.lens.gamma(),
                beta: false,
            };
            Some((*key, frame))
        })
        .collect()
}

/// A display's group as its window draws it (pure): its `layers` (its own
/// picture, on `canvas`) through its corner pin, `mesh` and `part` of a
/// picture, placed in `area` of its monitor (a sub display's); or, with its
/// MPCDI picture ready (`mpcdi`, the target it is drawn into), that target
/// on its own canvas with none of its own warp, and its own layers handed
/// back (its map's feed, its stream's picture). With `mpcdi` None this is
/// what 0.29 drew.
#[allow(clippy::too_many_arguments)]
fn display_group(
    layers: Vec<OutputLayer>,
    canvas: (u32, u32),
    own_canvas: (u32, u32),
    corners: &Corners,
    mesh: Option<Arc<Mesh>>,
    part: Option<PartOf>,
    area: Option<Corners>,
    mpcdi: Option<&Arc<LayerTexture>>,
) -> (OutputGroup, Option<Vec<OutputLayer>>) {
    let placed = |pin: gpu::Homography| match &area {
        Some(a) => gpu::compose(&gpu::corner_pin(&a.0), &pin),
        None => pin,
    };
    if let Some(target) = mpcdi {
        // Its MPCDI picture is already warped, at its window's size.
        let group = OutputGroup {
            layers: vec![whole_layer(target.clone())],
            geometry: Geometry {
                canvas: own_canvas,
                warp: placed(gpu::IDENTITY),
                pin: gpu::IDENTITY,
                mesh: None,
                slice: Geometry::WHOLE,
            },
        };
        return (group, Some(layers));
    }
    let (part_hom, slice) = match part {
        Some(p) => {
            let [x, y, w, h] = p.area;
            let (w, h) = (w.max(0.01), h.max(0.01));
            (
                [
                    [1.0 / w, 0.0, -x / w, 0.0],
                    [0.0, 1.0 / h, -y / h, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                ],
                [x, y, 1.0 / w, 1.0 / h],
            )
        }
        None => (gpu::IDENTITY, Geometry::WHOLE),
    };
    let (pin, slice) = if mesh.is_some() {
        (gpu::IDENTITY, slice)
    } else {
        (
            gpu::compose(&gpu::corner_pin(&corners.0), &part_hom),
            Geometry::WHOLE,
        )
    };
    let group = OutputGroup {
        layers,
        geometry: Geometry {
            canvas,
            warp: placed(pin),
            pin,
            mesh,
            slice,
        },
    };
    (group, None)
}

/// The edge blend a monitor's window draws: its display's own (whatever
/// sub displays share the monitor), none while that display shows its MPCDI
/// picture (whose blend is in it).
fn screen_blend(
    show: &Show,
    outputs: &[OutputId],
    mpcdi_content: &HashMap<OutputId, Vec<OutputLayer>>,
) -> EdgeBlend {
    outputs
        .iter()
        .filter_map(|id| show.output(*id))
        .find(|o| !o.is_sub_display())
        .filter(|o| !mpcdi_content.contains_key(&o.id))
        .map(|o| o.blend.clamped())
        .unwrap_or_default()
}

/// A 10-bit film met a card that can't take it (`picture_layers`), said once.
static WIDE_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A texture for a player's frames: RGBA or YUV, of 8 or 16-bit samples.
fn video_texture(gpu: &Gpu, p: &crate::media::video::VideoPlayer) -> LayerTexture {
    if p.float {
        return LayerTexture::new_rgba_float(gpu, p.width, p.height);
    }
    match (p.rgba, p.deep) {
        (true, false) => LayerTexture::new_rgba(gpu, p.width, p.height),
        (true, true) => LayerTexture::new_rgba_deep(gpu, p.width, p.height),
        (false, false) => LayerTexture::new_yuv(gpu, p.width, p.height, p.matrix),
        (false, true) => LayerTexture::new_yuv_deep(gpu, p.width, p.height, p.matrix),
    }
}

/// A texture for a still's picture, of its depth.
fn image_texture(gpu: &Gpu, img: &crate::media::video::RgbaImage) -> LayerTexture {
    match img.depth {
        ImageDepth::Eight => LayerTexture::new_rgba(gpu, img.width, img.height),
        ImageDepth::Sixteen => LayerTexture::new_rgba_deep(gpu, img.width, img.height),
        ImageDepth::Float => LayerTexture::new_rgba_float(gpu, img.width, img.height),
    }
}

/// Whether a texture takes a still of `depth` (its size aside).
fn image_fits(t: &LayerTexture, depth: ImageDepth) -> bool {
    !t.is_bc_any()
        && t.is_rgba()
        && !t.is_target()
        && match depth {
            ImageDepth::Eight => !t.is_wide(),
            ImageDepth::Sixteen => t.is_wide() && !t.is_float(),
            ImageDepth::Float => t.is_float(),
        }
}

/// The precision a monitor's window draws at (`deep.rs`): its display's own,
/// whatever sub displays share the monitor.
fn screen_precision(show: &Show, outputs: &[OutputId]) -> crate::show::Precision {
    outputs
        .iter()
        .filter_map(|id| show.output(*id))
        .find(|o| !o.is_sub_display())
        .map(|o| show.precision_of(o.id))
        .unwrap_or_default()
}

/// How often a window's monitor is asked whether it is in HDR, while its
/// display asks for HDR.
const HDR_READ_EVERY: Duration = Duration::from_secs(2);

/// The display a monitor's window draws for (its precision and HDR): the
/// first that isn't a sub display.
fn screen_display(show: &Show, outputs: &[OutputId]) -> Option<OutputId> {
    outputs
        .iter()
        .filter_map(|id| show.output(*id))
        .find(|o| !o.is_sub_display())
        .map(|o| o.id)
}

/// The HDR a monitor's window is asked for (`deep.rs`): its display's own
/// (SDR unless at 16 bits), whatever sub displays share the monitor; the
/// monitor's state is added by the caller.
fn screen_hdr(show: &Show, outputs: &[OutputId]) -> crate::deep::Hdr {
    screen_display(show, outputs)
        .map(|id| crate::deep::Hdr {
            range: show.range_of(id),
            white: show.sdr_white_of(id),
            monitor: crate::deep::MonitorHdr::Unknown,
        })
        .unwrap_or_default()
}

/// The groups a monitor's window draws, in its outputs' order; a sub
/// display of a display showing its MPCDI picture is in that picture
/// already, so isn't drawn again.
fn screen_list(
    show: &Show,
    outputs: &[OutputId],
    groups: &HashMap<OutputId, OutputGroup>,
    mpcdi_content: &HashMap<OutputId, Vec<OutputLayer>>,
) -> Vec<OutputGroup> {
    outputs
        .iter()
        .filter(|id| {
            show.output(**id)
                .and_then(|o| o.within)
                .is_none_or(|w| !mpcdi_content.contains_key(&w))
        })
        .filter_map(|id| groups.get(id).cloned())
        .collect()
}

/// The windows here that would show their display's MPCDI picture
/// (`Show::mpcdi_of`): a display on this computer with a monitor and a
/// window, at the window's size, with its edge blend's gamma (the
/// projector's) and the picture it shows through the warp: its own, or the
/// whole picture it shows part of (then the file's places are in that).
fn mpcdi_wants(
    show: &Show,
    me: crate::show::NodeId,
    window: &dyn Fn(OutputId) -> Option<(u32, u32)>,
) -> Vec<crate::mpcdi_live::Want> {
    show.outputs
        .iter()
        .filter(|o| o.enabled && o.is_on(me) && o.monitor.is_some())
        .filter(|o| show.mpcdi_of(o.id).is_some())
        .filter_map(|o| {
            let size = window(o.id)?;
            let part = show.part_of(o.id);
            Some(crate::mpcdi_live::Want {
                display: o.id,
                size,
                gamma: o.blend.clamped().gamma,
                content: if part.is_some() {
                    crate::mpcdi::Content::Buffer
                } else {
                    crate::mpcdi::Content::Region
                },
                feed: part.map_or(o.id, |p| p.display),
            })
        })
        .collect()
}

/// The displays' MPCDI maps that are ready, each with the target it is
/// drawn into (the map's size; made again only when that changes) and
/// whether it has a black level. Targets no longer drawn are let go.
type MpcdiMaps = HashMap<OutputId, (Arc<LayerTexture>, Arc<crate::mapped::LensMap>, bool)>;

#[cfg(test)]
fn mpcdi_targets(
    gpu: &Gpu,
    maps: HashMap<OutputId, (Arc<crate::mapped::LensMap>, bool)>,
    targets: &mut HashMap<OutputId, Arc<LayerTexture>>,
) -> MpcdiMaps {
    mpcdi_targets_at(gpu, maps, targets, &|_| false)
}

/// A target for a mapped or MPCDI picture: 16-bit for a 16-bit display.
fn target_at(gpu: &Gpu, size: (u32, u32), deep: bool) -> LayerTexture {
    if deep {
        LayerTexture::new_target_deep(gpu, size.0, size.1)
    } else {
        LayerTexture::new_target(gpu, size.0, size.1)
    }
}

/// `mpcdi_targets`, a display's at 16 bits where `deep` says (`deep.rs`).
fn mpcdi_targets_at(
    gpu: &Gpu,
    maps: HashMap<OutputId, (Arc<crate::mapped::LensMap>, bool)>,
    targets: &mut HashMap<OutputId, Arc<LayerTexture>>,
    deep: &dyn Fn(OutputId) -> bool,
) -> MpcdiMaps {
    let mut out = HashMap::new();
    for (id, (map, black)) in maps {
        let deep = deep(id);
        let target = match targets.get(&id) {
            Some(t) if (t.width, t.height) == map.size && t.is_deep_target() == deep => t.clone(),
            _ => {
                let t = Arc::new(target_at(gpu, map.size, deep));
                targets.insert(id, t.clone());
                t
            }
        };
        out.insert(id, (target, map, black));
    }
    targets.retain(|k, _| out.contains_key(k));
    out
}

/// What display `id` draws unwarped, as the feed of its MPCDI map (pure):
/// `own`, its layers as `display_group` handed them back (its picture, or
/// the source's layers through its part with its own test pattern and
/// frame rate), on their canvas, and its own sub displays from `pictures`
/// in their areas of it (with a part, that part of the whole picture). The
/// same picture, up to the warp, as it draws while its map isn't ready.
fn mpcdi_feed(
    show: &Show,
    id: OutputId,
    own: &crate::stage_live::PictureLayers,
    pictures: &HashMap<OutputId, crate::stage_live::PictureLayers>,
) -> Vec<OutputGroup> {
    let plain = |canvas: (u32, u32), pin: gpu::Homography| Geometry {
        canvas,
        warp: pin,
        pin,
        mesh: None,
        slice: Geometry::WHOLE,
    };
    // Its own window's square, in the canvas its layers are on.
    let window = match show.part_of(id) {
        Some(p) => {
            let [x, y, w, h] = p.area;
            [[w, 0.0, x, 0.0], [0.0, h, y, 0.0], [0.0, 0.0, 1.0, 0.0]]
        }
        None => gpu::IDENTITY,
    };
    let mut groups = vec![OutputGroup {
        layers: own.layers.clone(),
        geometry: plain(own.canvas, gpu::IDENTITY),
    }];
    for s in show.outputs.iter().filter(|s| s.within == Some(id)) {
        if let Some(p) = pictures.get(&s.id) {
            let pin = gpu::compose(&window, &gpu::corner_pin(&s.area.0));
            groups.push(OutputGroup {
                layers: p.layers.clone(),
                geometry: plain(p.canvas, pin),
            });
        }
    }
    groups
}

/// The MPCDI frames for `maps`: each display's feed, what it draws
/// unwarped (`mpcdi_feed`, from `own`, its layers handed back by
/// `display_group`, and its sub displays' `pictures`), through its map,
/// with its blend (already in the projector's signal) and black level; no
/// lens, no moving screens.
fn mpcdi_frames(
    show: &Show,
    maps: &MpcdiMaps,
    own: &HashMap<OutputId, crate::stage_live::PictureLayers>,
    pictures: &HashMap<OutputId, crate::stage_live::PictureLayers>,
) -> HashMap<(OutputId, crate::mapped::MapUse), crate::mapped::MappedFrame> {
    maps.iter()
        .map(|(id, (target, map, black))| {
            let feeds = map
                .feeds
                .iter()
                .map(|o| match own.get(id) {
                    Some(p) => crate::mapped::FeedFrame {
                        output: *o,
                        groups: mpcdi_feed(show, *id, p, pictures),
                        canvas: p.canvas,
                    },
                    None => crate::mapped::FeedFrame {
                        output: *o,
                        groups: Vec::new(),
                        canvas: (16, 16),
                    },
                })
                .collect();
            let frame = crate::mapped::MappedFrame {
                target: target.clone(),
                map: map.clone(),
                feeds,
                moving: Vec::new(),
                lens: crate::render3d::maths::IDENTITY,
                // The blend is in `how.b` already, as the projector's signal.
                shares: false,
                gamma: 2.2,
                beta: *black,
            };
            ((*id, crate::mapped::MapUse::Window), frame)
        })
        .collect()
}

/// Whether a display's pictures are preview work: shown only by the
/// previews here (no window, no stream) and wanted by nothing that is
/// output work (a display that shows the stage, a mapped projector drawn
/// here that shows it as a canvas). Preview work is uploaded at the
/// previews' pace.
fn is_preview_work(has_window: bool, streamed: bool, feeds_output: bool) -> bool {
    !has_window && !streamed && !feeds_output
}

/// Whether a display's pictures are uploaded this pass: always for output
/// work; for preview work only when the previews' pace says (never while
/// they are paused, but the first).
fn uploads_now(
    preview_only: bool,
    level: crate::preview_pace::Level,
    last: Option<Instant>,
    now: Instant,
) -> bool {
    !preview_only || crate::preview_pace::uploads_due(level, last, now)
}

/// A layer of all of `texture`, stretched over its group's canvas.
fn whole_layer(texture: Arc<LayerTexture>) -> OutputLayer {
    OutputLayer {
        texture,
        opacity: 1.0,
        fit: Fit::Stretch,
        transform: LayerTransform::default(),
        color: ColorAdjust::default(),
        fx: Default::default(),
        mix: Default::default(),
    }
}

/// A canvas of `size` with nothing between it and the picture.
fn plain_geometry(size: (u32, u32)) -> Geometry {
    Geometry {
        canvas: size,
        warp: gpu::IDENTITY,
        pin: gpu::IDENTITY,
        mesh: None,
        slice: Geometry::WHOLE,
    }
}

fn held_layers(
    textures: &HashMap<u64, (Arc<LayerTexture>, u64)>,
    engine_layers: Vec<crate::engine::LayerRef<'_>>,
) -> Vec<OutputLayer> {
    let layers = engine_layers
        .into_iter()
        .filter_map(|l| {
            let (t, _) = textures.get(&if l.mask_card {
                card_key(l.instance)
            } else {
                l.instance
            })?;
            t.is_filled().then(|| Mixed::of(&l, t.clone(), textures))
        })
        .collect();
    Mixed::resolve(layers)
}

/// A display computer's card (or Identify's name) as a picture the shape of
/// its monitor: grey words in the middle of black.
fn card_texture(
    gpu: &Gpu,
    up: Option<&upload::Uploader>,
    old: Option<&Arc<LayerTexture>>,
    card: &play::Card,
    size: (u32, u32),
) -> Arc<LayerTexture> {
    let w = 1280u32;
    let h = ((w as f32 * size.1 as f32 / size.0.max(1) as f32) as u32).clamp(2, 4096);
    let mut cue = crate::show::TextCue::new(None);
    cue.text = card.text.clone();
    cue.size = if card.big { 0.12 } else { 0.035 };
    cue.width = 0.9;
    cue.align = crate::show::TextAlign::Center;
    cue.valign = crate::show::TextVAlign::Middle;
    cue.bold = card.big;
    cue.color = if card.big {
        // The flash: bright, and a little dimmer on the other half second.
        if card.text.ends_with(' ') {
            [170, 170, 170, 255]
        } else {
            [255, 255, 255, 255]
        }
    } else {
        [120, 120, 120, 255]
    };
    let mut img = crate::text::render(&cue, (w, h));
    // The hint: small and dim at the foot, over the same transparent ground.
    if let Some(hint) = &card.hint {
        cue.text = hint.clone();
        cue.size = 0.022;
        cue.bold = false;
        cue.valign = crate::show::TextVAlign::Bottom;
        cue.color = [80, 80, 80, 255];
        let foot = crate::text::render(&cue, (w, h));
        if foot.data.len() == img.data.len() {
            for (a, b) in img.data.iter_mut().zip(&foot.data) {
                *a = (*a).max(*b);
            }
        }
    }
    renew_rgba(gpu, up, old, img)
}

/// A texture showing `img` in place of `old`: `old` itself when it is the
/// same size, written again through the uploads thread (it shows the earlier
/// picture until then, never nothing), else a new one with the picture
/// written here and now (`upload::first`).
fn renew_rgba(
    gpu: &Gpu,
    up: Option<&upload::Uploader>,
    old: Option<&Arc<LayerTexture>>,
    img: crate::media::video::RgbaImage,
) -> Arc<LayerTexture> {
    match old {
        Some(t) if (t.width, t.height) == (img.width, img.height) && t.is_filled() => {
            upload::rgba(up, gpu, t, img.data);
            t.clone()
        }
        _ => {
            let tex = Arc::new(LayerTexture::new_rgba(gpu, img.width, img.height));
            upload::first(up, gpu, &tex, upload::Kind::Rgba, &img.data);
            tex
        }
    }
}

/// A monitor's card over what its displays show (`list`, a display showing
/// the 3D stage as any other: its group holds the stage's picture), drawn
/// last so it is on top. Identify (`big`) is on black: what plays is hidden
/// for its few seconds, then comes back.
fn put_card(list: &mut Vec<OutputGroup>, card: OutputGroup, big: bool) {
    if big {
        list.clear();
    }
    list.push(card);
}

/// The card over the whole of a monitor.
fn card_group(texture: Arc<LayerTexture>, size: (u32, u32)) -> OutputGroup {
    OutputGroup {
        layers: vec![OutputLayer {
            texture,
            opacity: 1.0,
            fit: Fit::Stretch,
            transform: LayerTransform::default(),
            color: ColorAdjust::default(),
            fx: Default::default(),
            mix: Default::default(),
        }],
        geometry: Geometry {
            canvas: size,
            warp: gpu::IDENTITY,
            pin: gpu::IDENTITY,
            mesh: None,
            slice: Geometry::WHOLE,
        },
    }
}

/// A display's window was closed (Alt+F4 with it in front, or the system
/// closing it). That switches off the displays on it, in the show itself, so
/// in Show mode or while anything plays it is refused and the status bar says
/// why: a slip would take the picture off for the rest of the performance,
/// and the next save would keep it off. Returns whether they were switched off.
fn display_window_closed(
    show: &mut Show,
    engine: &mut Engine,
    show_mode: bool,
    on_it: &[OutputId],
) -> bool {
    if show_mode || engine.is_active() {
        engine.log(format!(
            "A display's window can't be closed {}: switch the display off on {} instead",
            if show_mode {
                "in Show mode"
            } else {
                "while cues are playing"
            },
            ui::settings_path(ui::SettingsPage::Displays, None)
        ));
        return false;
    }
    for cfg in &mut show.outputs {
        if on_it.contains(&cfg.id) {
            cfg.enabled = false;
        }
    }
    true
}

/// Why a show handed over by a second copy of NewQ is not opened, if it isn't:
/// never in the middle of a show (something plays), a test, or on a computer
/// following a primary (its show comes from there). The window still comes
/// forward and the status bar says so.
fn handed_show_refused(playing: bool, testing: bool, following: bool) -> Option<&'static str> {
    if following {
        Some("this computer plays the primary's show")
    } else if testing {
        Some("a test is running: open it from the File menu afterwards")
    } else if playing {
        Some("something is playing: open it from the File menu when you are ready")
    } else {
        None
    }
}

/// Each visible projector of the 3D stage, as the views with their light on
/// throw it: its shape (as the views' lines have it) and what its display's
/// window sends (`throw_picture`). A mapped projector throws its mapped
/// picture: `frames`' `MapUse::Preview` frame for its display (`mapped_throw`),
/// none (black) until its map is made.
fn projector_throws(
    show: &Show,
    ui: &UiState,
    groups: &HashMap<OutputId, OutputGroup>,
    frames: &HashMap<(OutputId, crate::mapped::MapUse), crate::mapped::MappedFrame>,
    mpcdi_content: &HashMap<OutputId, Vec<OutputLayer>>,
) -> Vec<crate::stage_live::ProjectorThrow> {
    show.stage3d
        .projectors
        .iter()
        .filter(|p| p.visible)
        .enumerate()
        .map(|(i, p)| {
            let (pixels, aspect) = crate::ui::stage_projectors::shape_of(show, ui, p);
            let picture = p.display.and_then(|d| {
                let mut pic = throw_picture(show, d, groups)?;
                if mpcdi_content.contains_key(&d) {
                    // What its window sends: its MPCDI picture, whose blend
                    // and sub displays are in it.
                    pic.blend = EdgeBlend::default();
                    pic.groups.truncate(1);
                }
                if show.mapped_projector(d).is_none() {
                    return Some(pic);
                }
                Some(match frames.get(&(d, crate::mapped::MapUse::Preview)) {
                    Some(frame) => mapped_throw(pic, frame, i),
                    // Black until its map is made, never its flat picture
                    // (and never the white of no picture).
                    None => {
                        let mut pic = pic;
                        if let Some(own) = pic.groups.first_mut() {
                            own.layers.clear();
                        }
                        pic
                    }
                })
            });
            crate::stage_live::ProjectorThrow {
                id: p.id,
                pixels,
                aspect,
                picture,
            }
        })
        .collect()
}

/// A mapped projector's throw (`throw_picture`'s `pic` of its display): its
/// own group shows `frame`'s target (drawn at the throw's size by the stage
/// thread, `ThrowPicture::mapped`) in place of the window's, with the
/// fine-tune as before. Its canvases' slots are made here for owner
/// `MapOwner::Throw(n)`, `n` its place among the throws.
fn mapped_throw(
    mut pic: crate::stage_live::ThrowPicture,
    frame: &crate::mapped::MappedFrame,
    n: usize,
) -> crate::stage_live::ThrowPicture {
    if let Some(own) = pic.groups.first_mut() {
        own.layers = vec![whole_layer(frame.target.clone())];
    }
    make_map_slots(crate::mapped::MapOwner::Throw(n as u8), 0, frame);
    pic.mapped = Some(frame.clone());
    pic
}

/// What display `id`'s window sends: its layers through its own keystone,
/// mesh and part of a picture (not where the window sits on its monitor),
/// with its sub displays in their areas, and its edge blend. None for a
/// display that isn't on here, or one that shows the stage (the stage is
/// never drawn from itself).
pub(crate) fn throw_picture(
    show: &Show,
    id: OutputId,
    groups: &HashMap<OutputId, OutputGroup>,
) -> Option<crate::stage_live::ThrowPicture> {
    let o = show.output(id)?;
    if show.shows_stage(id) || o.is_sub_display() {
        return None;
    }
    let own = groups.get(&id)?;
    let pin = own.geometry.pin;
    let mut list = vec![OutputGroup {
        layers: own.layers.clone(),
        geometry: Geometry {
            warp: pin,
            ..own.geometry.clone()
        },
    }];
    for s in show.outputs.iter().filter(|s| s.within == Some(id)) {
        if let Some(g) = groups.get(&s.id) {
            let warp = gpu::compose(&pin, &gpu::corner_pin(&s.area.0));
            list.push(OutputGroup {
                layers: g.layers.clone(),
                geometry: Geometry {
                    canvas: g.geometry.canvas,
                    warp,
                    pin: warp,
                    mesh: None,
                    slice: Geometry::WHOLE,
                },
            });
        }
    }
    Some(crate::stage_live::ThrowPicture {
        groups: list,
        blend: o.blend.clamped(),
        mapped: None,
    })
}

#[cfg(test)]
#[path = "mpcdi_app_tests.rs"]
mod mpcdi_app_tests;

#[cfg(test)]
mod audition_picture_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::show::{DisplayRef, NodeId};

    #[test]
    fn closing_a_displays_window_in_show_mode_or_while_playing_keeps_the_display_on() {
        let mut show = Show::default();
        let id = show.outputs[0].id;
        let mut c = show.make_cue(crate::show::CueType::Wait, None, 0);
        if let crate::show::CueKind::Wait(w) = &mut c.kind {
            w.duration = 5.0;
        }
        let wait = c.id;
        show.cues.push(c);
        let mut e = Engine::for_tests();
        // Show mode, nothing playing: refused, and the status bar says why.
        assert!(!display_window_closed(&mut show, &mut e, true, &[id]));
        assert!(show.outputs[0].enabled);
        assert!(
            e.messages.iter().any(|(_, m)| m.contains("in Show mode")),
            "{:?}",
            e.messages
        );
        // Edit mode while a cue plays: refused too.
        e.fire(&show, wait);
        e.tick(&show, 0.1);
        assert!(!display_window_closed(&mut show, &mut e, false, &[id]));
        assert!(show.outputs[0].enabled);
        // Edit mode, nothing playing: as before, the display is switched off.
        e.stop_all(0.0);
        e.tick(&show, 0.1);
        assert!(!e.is_active());
        assert!(display_window_closed(&mut show, &mut e, false, &[id]));
        assert!(!show.outputs[0].enabled);
    }

    #[test]
    fn an_output_window_is_shown_once_it_has_drawn_at_its_displays_size() {
        let full = (1920, 1080);
        let soon = Duration::from_millis(40);
        // Nothing drawn yet, or drawn at its first size before it went full
        // screen: still hidden (that is the white box on Windows).
        assert!(!output_ready_to_show(None, full, soon));
        assert!(!output_ready_to_show(Some((1440, 810)), full, soon));
        // Drawn at the display's size: shown.
        assert!(output_ready_to_show(Some(full), full, soon));
        // A window that can't draw is shown all the same after a while.
        let late = FIRST_FRAME_WAIT + Duration::from_millis(1);
        assert!(output_ready_to_show(None, full, late));
        assert!(output_ready_to_show(Some((1440, 810)), full, late));
        // Only Windows starts them hidden (a Mac's are backed black and must
        // be on screen to cover their display; X11 makes a window full
        // screen only once it is mapped).
        assert_eq!(OUTPUTS_START_HIDDEN, cfg!(windows));
    }

    /// On a display that shows the 3D stage (its only layer the stage's
    /// picture), a display computer's card and Identify still win: the card
    /// is drawn over the stage, Identify in place of it; as on any display.
    #[test]
    fn cards_and_identify_win_over_a_display_showing_the_stage() {
        let Some(gpu) = crate::gpu::Gpu::headless() else {
            assert!(std::env::var_os("NEWQ_REQUIRE_GPU").is_none(), "no GPU");
            return;
        };
        let mut show = Show::default();
        let a = show.outputs[0].id;
        show.add_surface(None);
        show.outputs[0].source = Some(crate::stage3d::StageSource::default());
        assert!(show.stage_source(a).is_some());
        let mut stage = crate::stage_live::StageLive::default();
        let stage_layer = stage.output_layer(&gpu, a, (320, 180));
        let stage_tex = stage_layer.texture.clone();
        let size = (320, 180);
        let shown = || {
            vec![OutputGroup {
                layers: vec![stage_layer.clone()],
                geometry: Geometry {
                    canvas: size,
                    warp: gpu::IDENTITY,
                    pin: gpu::IDENTITY,
                    mesh: None,
                    slice: Geometry::WHOLE,
                },
            }]
        };
        let card_tex = Arc::new(LayerTexture::new_rgba(&gpu, 64, 36));
        let is = |g: &OutputGroup, t: &Arc<LayerTexture>| Arc::ptr_eq(&g.layers[0].texture, t);
        // The wait card: over the stage.
        let mut list = shown();
        put_card(&mut list, card_group(card_tex.clone(), size), false);
        assert_eq!(list.len(), 2);
        assert!(is(&list[0], &stage_tex), "the stage underneath");
        assert!(is(&list[1], &card_tex), "the card on top");
        // Identify: on black, the stage hidden.
        let mut list = shown();
        put_card(&mut list, card_group(card_tex.clone(), size), true);
        assert_eq!(list.len(), 1);
        assert!(is(&list[0], &card_tex));
        // And a display computer's card is offered for a monitor with a
        // display, whatever that display shows.
        assert!(play::card_shows(
            crate::show::WaitCards::UntilReady,
            true,
            false,
            true
        ));
        if let Some(h) = stage.forget_device(&mut crate::ui::stage_view::StageShared::default()) {
            h.join().unwrap();
        }
    }

    /// A canvas has no window and no stream, so it was preview work, and its
    /// video went to the previews' pace when they gave way. Shown by a mapped
    /// projector drawn here it is output work: with the previews paused its
    /// pictures are still uploaded at every pass (and `render`'s
    /// `a_mapped_frame_is_a_new_picture_when_its_canvas_or_map_changes` has
    /// the mapped window count each of them as a new picture).
    #[test]
    fn a_canvas_a_mapped_projector_here_shows_is_never_preview_work() {
        use crate::preview_pace::Level;
        let t = Instant::now();
        // Only in the previews, wanted by nothing else: preview work, held
        // while the previews are paused (after its first picture).
        assert!(is_preview_work(false, false, false));
        let canvas_alone = is_preview_work(false, false, false);
        assert!(uploads_now(canvas_alone, Level::Paused, None, t));
        for ms in [16, 33, 50, 1000, 5000] {
            let now = t + Duration::from_millis(ms);
            assert!(!uploads_now(canvas_alone, Level::Paused, Some(t), now));
        }
        // Used by a mapped projector drawn here (`feeds_output`): uploaded at
        // every pass, the previews paused or not.
        let canvas_mapped = is_preview_work(false, false, true);
        assert!(!canvas_mapped);
        let mut last = Some(t);
        for ms in [16, 33, 50, 66] {
            let now = t + Duration::from_millis(ms);
            for level in [Level::Paused, Level::Quarter, Level::Full] {
                assert!(uploads_now(canvas_mapped, level, last, now), "{level:?}");
            }
            last = Some(now);
        }
        // A window or a stream of its own makes it output work as before.
        assert!(!is_preview_work(true, false, false));
        assert!(!is_preview_work(false, true, false));
    }

    /// A blended pair's projector shows part of the wide picture and isn't
    /// streamed (the wide picture is); turned mapped, it keeps its part in the
    /// file and is streamed as its own mapped picture.
    #[test]
    fn a_mapped_display_is_streamed_though_it_keeps_its_part_of_a_picture() {
        let mut show = Show::default();
        let (wide, left, right) = show.add_blended_pair(3840, 1080, 0.1);
        let o = |show: &Show, id| show.output(id).unwrap().clone();
        assert!(may_stream(&show, &o(&show, wide)));
        assert!(!may_stream(&show, &o(&show, left)));
        let p = show.add_projector();
        let pr = show.projector_mut(p).unwrap();
        pr.display = Some(left);
        pr.mapped = true;
        assert!(show.part_of(left).is_some(), "the part is kept");
        assert!(may_stream(&show, &o(&show, left)));
        assert!(!may_stream(&show, &o(&show, right)));
        // Switched off, a sub display or mapped: never.
        let mut off = o(&show, left);
        off.enabled = false;
        assert!(!may_stream(&show, &off));
    }

    /// What the app makes of the maps this computer draws: a target at the
    /// map's size, kept from pass to pass and let go when no longer drawn;
    /// frames whose canvases follow the map's order (one with nothing to
    /// show keeps its place); shares off for a stream; and the canvases (with
    /// their sub displays) output work.
    #[test]
    fn mapped_frames_follow_their_maps() {
        let Some(gpu) = crate::gpu::Gpu::headless() else {
            assert!(std::env::var_os("NEWQ_REQUIRE_GPU").is_none(), "no GPU");
            return;
        };
        use crate::mapped::{CpuMap, LensMap, MapUse, MapWanted};
        let mut show = Show::default();
        let display = show.outputs[0].id;
        let cyc = show.add_display();
        let floor = show.add_display();
        let surtitles = show.add_display();
        show.outputs.last_mut().unwrap().within = Some(cyc);
        let p = show.add_projector();
        let pr = show.projector_mut(p).unwrap();
        pr.display = Some(display);
        pr.mapped = true;
        let mut cpu = CpuMap::black((64, 36));
        cpu.feeds = vec![floor, cyc];
        let map = Arc::new(LensMap::from_cpu(&gpu, &cpu, 7));
        let mut stage = crate::stage_live::StageLive::default();
        let mut targets = HashMap::new();
        let window = MapWanted {
            projector: p,
            display,
            size: (64, 36),
            use_: MapUse::Window,
        };
        let stream = MapWanted {
            size: (32, 18),
            use_: MapUse::Stream,
            ..window
        };
        // No map yet: nothing, and the display stays black.
        assert!(lens_maps(&gpu, &show, &[window], &|_| None, &mut stage, &mut targets).is_empty());
        stage.give_lens_map(p, map.clone());
        let maps = lens_maps(
            &gpu,
            &show,
            &[window, stream],
            &|_| None,
            &mut stage,
            &mut targets,
        );
        assert_eq!(maps.len(), 1, "only the map of the size asked for");
        let (target, got, aspect) = &maps[&(display, MapUse::Window)];
        let pr = show.stage3d.projector(p).unwrap();
        assert_eq!(
            *aspect,
            pr.aspect((64, 36)),
            "the shape the map was made at"
        );
        assert!(Arc::ptr_eq(got, &map));
        assert_eq!((target.width, target.height), (64, 36));
        let again = lens_maps(&gpu, &show, &[window], &|_| None, &mut stage, &mut targets);
        assert!(Arc::ptr_eq(&again[&(display, MapUse::Window)].0, target));
        // The canvases: both, the cyc's sub display too, not the projector.
        let canvases = canvases_of(&show, maps.values().map(|(_, m, _)| m.as_ref()));
        assert_eq!(canvases, HashSet::from([floor, cyc, surtitles]));
        // Frames: the floor has nothing to show and keeps its place.
        let tex = Arc::new(LayerTexture::new_rgba(&gpu, 2, 2));
        let pictures = HashMap::from([(
            cyc,
            crate::stage_live::PictureLayers {
                layers: vec![whole_layer(tex)],
                canvas: (1920, 1080),
            },
        )]);
        let frames = mapped_frames(&show, &maps, &pictures, &[], &[]);
        let f = &frames[&(display, MapUse::Window)];
        assert_eq!(
            f.feeds.iter().map(|c| c.output).collect::<Vec<_>>(),
            [floor, cyc]
        );
        assert!(f.feeds[0].groups.is_empty());
        assert_eq!(f.feeds[1].canvas, (1920, 1080));
        assert!(f.shares && f.moving.is_empty());
        // As a stream's: shares off.
        let mut as_stream = maps.clone();
        let w = as_stream.remove(&(display, MapUse::Window)).unwrap();
        as_stream.insert((display, MapUse::Stream), w);
        assert!(
            !mapped_frames(&show, &as_stream, &pictures, &[], &[])[&(display, MapUse::Stream)]
                .shares
        );
        // A sub display dragged on a canvas, nothing playing: a redraw.
        let before = maps_sent(std::slice::from_ref(f));
        show.outputs.last_mut().unwrap().area.0[0] = [0.2, 0.2];
        let sub = crate::stage_live::PictureLayers {
            layers: Vec::new(),
            canvas: (640, 360),
        };
        let mut moved = pictures.clone();
        moved.insert(surtitles, sub);
        let frames = mapped_frames(&show, &maps, &moved, &[], &[]);
        assert_ne!(
            maps_sent(&[frames[&(display, MapUse::Window)].clone()]),
            before
        );
        // Not mapped any more: the target is let go.
        assert!(lens_maps(&gpu, &show, &[], &|_| None, &mut stage, &mut targets).is_empty());
        assert!(targets.is_empty());
    }

    /// The moving screens a mapped frame draws: every movable screen,
    /// moved or at home, where one snapshot of the engine's places has it;
    /// seen through the projector's real lens at the map's shape; the same
    /// places for every frame of one pass; and a *Put at* while nothing
    /// plays is a redraw.
    #[test]
    fn mapped_frames_draw_the_movable_screens_where_the_engine_has_them() {
        let Some(gpu) = crate::gpu::Gpu::headless() else {
            assert!(std::env::var_os("NEWQ_REQUIRE_GPU").is_none(), "no GPU");
            return;
        };
        use crate::mapped::{CpuMap, LensMap, MapUse};
        let (mut show, a, s, p) = crate::stage3d::lensmap::tests::flat_show();
        let display = show.add_display();
        show.projector_mut(p).unwrap().display = Some(display);
        show.projector_mut(p).unwrap().mapped = true;
        let mut c = show.make_cue(crate::show::CueType::Screen, None, 0);
        if let crate::show::CueKind::Screen(sc) = &mut c.kind {
            sc.screen = Some(s);
        }
        show.cues.push(c);
        let mut shared = crate::ui::stage_view::StageShared::default();
        shared.scene = Arc::new(show.stage3d.scene(
            &show,
            None,
            crate::stage3d::LoadedModels::none(),
        ));
        shared.scene_key = 1;
        let mut movable = MovablePieces::default();
        movable.refresh(&show, &shared);
        assert_eq!(movable.pieces.len(), 1);
        let mut cpu = CpuMap::black((64, 36));
        cpu.feeds = vec![a];
        let map = Arc::new(LensMap::from_cpu(&gpu, &cpu, 7));
        let target = Arc::new(LayerTexture::new_target(&gpu, 64, 36));
        let aspect = 16.0 / 10.0;
        let maps: MappedTargets = HashMap::from([
            (
                (display, MapUse::Window),
                (target.clone(), map.clone(), aspect),
            ),
            ((display, MapUse::Stream), (target, map, aspect)),
        ]);
        let pictures = HashMap::new();
        // Never moved: at home, still drawn.
        let frames = mapped_frames(&show, &maps, &pictures, &movable.pieces, &[]);
        let f = &frames[&(display, MapUse::Window)];
        let home = show.stage3d.surface(s).unwrap().placement.matrix();
        assert_eq!(f.moving.len(), 1);
        assert_eq!(f.moving[0].matrix, home);
        assert_eq!(f.moving[0].feed, Some(0));
        let pr = show.stage3d.projector(p).unwrap();
        assert_eq!(f.lens, crate::stage3d::lensmap::lens_matrix(pr, aspect));
        let before = maps_sent(std::slice::from_ref(f));
        // Moved (a *Put at*): the same place in the window's and the
        // stream's frames, and a redraw though nothing plays.
        let at = crate::stage3d::Placement {
            position: [1.0, 0.5, 0.2],
            yaw: 30.0,
            ..Default::default()
        };
        let frames = mapped_frames(&show, &maps, &pictures, &movable.pieces, &[(s, at)]);
        let (w, st) = (
            &frames[&(display, MapUse::Window)],
            &frames[&(display, MapUse::Stream)],
        );
        assert_eq!(w.moving[0].matrix, at.matrix());
        assert_eq!(
            crate::mapped::moving_shots(&w.moving),
            crate::mapped::moving_shots(&st.moving)
        );
        assert_ne!(maps_sent(std::slice::from_ref(w)), before);
        // Made again only when the scene or the movable screens change.
        let kept = Arc::as_ptr(&movable.pieces[0].mesh);
        movable.refresh(&show, &shared);
        assert_eq!(Arc::as_ptr(&movable.pieces[0].mesh), kept);
        show.cues.clear();
        movable.refresh(&show, &shared);
        assert!(
            movable.pieces.is_empty(),
            "nothing movable: nothing drawn live"
        );
    }

    fn keys(names: &[&str]) -> Vec<MonitorKey> {
        names
            .iter()
            .map(|n| MonitorKey {
                identity: n.to_string(),
                raw: n.to_string(),
                hardware: None,
            })
            .collect()
    }

    /// A display assigned to monitor `name` (at `index`), or to none.
    fn display(id: u64, monitor: Option<(&str, usize)>) -> OutputConfig {
        let mut o = OutputConfig::new(OutputId(id), format!("Display {id}"));
        o.monitor = monitor.map(|(name, index)| DisplayRef {
            name: name.into(),
            index,
            hardware: None,
        });
        o
    }

    /// A sub display: the area `area` of display `of`.
    fn sub(id: u64, of: u64, area: Corners) -> OutputConfig {
        let mut o = OutputConfig::new(OutputId(id), format!("Sub {id}"));
        o.within = Some(OutputId(of));
        o.area = area;
        o
    }

    /// A monitor's window is asked for its display's HDR (not a sub
    /// display's sharing the monitor, whatever order they come in), SDR at
    /// 8 bits, with its white level kept in range.
    #[test]
    fn a_monitors_window_is_asked_for_its_displays_hdr() {
        use crate::show::{DynamicRange, Precision, SDR_WHITE, SDR_WHITE_RANGE};
        let mut wide = display(1, Some(("Left", 0)));
        wide.range = DynamicRange::HdrHlg;
        wide.sdr_white = 5000.0;
        let mut inset = sub(2, 1, Corners::default());
        inset.range = DynamicRange::HdrPq;
        inset.precision = Precision::Sixteen;
        let mut show = Show {
            outputs: vec![wide, inset],
            ..Default::default()
        };
        let on = [OutputId(2), OutputId(1)];
        // 8 bits: SDR, though HLG is chosen (and the sub display's PQ).
        assert_eq!(screen_hdr(&show, &on).range, DynamicRange::Sdr);
        show.outputs[0].precision = Precision::SixteenTo10;
        let hdr = screen_hdr(&show, &on);
        assert_eq!(hdr.range, DynamicRange::HdrHlg);
        assert_eq!(hdr.white, SDR_WHITE_RANGE.1);
        assert_eq!(screen_hdr(&show, &[]), crate::deep::Hdr::default());
        assert_eq!(crate::deep::Hdr::default().white, SDR_WHITE);
    }

    /// Routes as monitor indices.
    fn route(
        outputs: &[OutputConfig],
        monitors: &[&str],
        control: Option<usize>,
    ) -> HashMap<OutputId, Option<usize>> {
        route_outputs(outputs, &keys(monitors), control, NodeId(1))
            .into_iter()
            .map(|(id, t)| (id, t.map(|t| t.monitor)))
            .collect()
    }

    #[test]
    fn a_handed_show_never_replaces_one_that_plays_or_is_tested_or_followed() {
        assert_eq!(handed_show_refused(false, false, false), None);
        assert!(handed_show_refused(true, false, false).is_some_and(|w| w.contains("playing")));
        assert!(handed_show_refused(false, true, false).is_some_and(|w| w.contains("test")));
        assert!(handed_show_refused(true, true, true).is_some_and(|w| w.contains("primary")));
    }

    #[test]
    fn devices_that_come_and_go_are_named_for_the_log() {
        let s = |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
        assert!(device_changes(&s(&["A", "B"]), &s(&["B", "A"])).is_empty());
        assert_eq!(
            device_changes(&s(&["A", "B"]), &s(&["B", "C", "D"])),
            vec![("connected", s(&["C", "D"])), ("disconnected", s(&["A"]))]
        );
        assert_eq!(
            device_changes(&[], &s(&["USB Interface"])),
            vec![("connected", s(&["USB Interface"]))]
        );
    }

    #[test]
    fn the_main_window_goes_home_only_after_a_change_and_only_if_home_is_there() {
        assert!(should_return_home(true, true, false));
        assert!(!should_return_home(false, true, false), "steady: leave it");
        assert!(
            !should_return_home(true, false, false),
            "home was unplugged"
        );
        assert!(!should_return_home(true, true, true), "already there");
    }

    #[test]
    fn closing_the_lid_does_not_take_the_output_off_the_display_the_window_is_moved_to() {
        // Laptop and a projector: the output is assigned to the projector.
        let outs = [display(1, Some(("Projector", 1)))];
        let both = ["Laptop", "Projector"];
        assert_eq!(route(&outs, &both, Some(0))[&OutputId(1)], Some(1));
        // Lid closed: only the projector is left, and the system has put the
        // main window on it. Treated as the main window's display, the output
        // would be dropped...
        assert_eq!(route(&outs, &["Projector"], Some(0))[&OutputId(1)], None);
        // ...but with its own display gone the window is nowhere an output
        // needs to avoid, and the output stays.
        assert!(control_displaced(true, false));
        assert_eq!(route(&outs, &["Projector"], None)[&OutputId(1)], Some(0));
        // The display coming back ends it, and the window's new place is not
        // remembered as home while it is gone.
        assert!(!control_displaced(true, true));
        assert!(!control_displaced(false, false), "nothing remembered yet");
    }

    #[test]
    fn the_lid_moving_the_window_first_does_not_change_its_home() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut h: HomeTracker<&str> = HomeTracker::default();
        // It starts on the laptop's own display, which becomes home at once.
        h.observe(Some(&"laptop"), at(0), false);
        assert_eq!(h.home, Some("laptop"));
        h.observe(Some(&"laptop"), at(60), true);
        // The lid closes: the window is moved to the monitor before the system
        // says the laptop's display is gone.
        h.observe(Some(&"monitor"), at(100), true);
        assert_eq!(h.home, Some("laptop"));
        assert!(
            !h.settled_here(at(101)),
            "still counted as on its own display"
        );
        // The display goes; however long the window is on the monitor it is
        // not its home while the laptop's display is gone.
        h.observe(Some(&"monitor"), at(103), false);
        h.observe(Some(&"monitor"), at(200), false);
        assert_eq!(h.home, Some("laptop"));
        // The lid opens: the window goes back, and nothing changed.
        h.observe(Some(&"laptop"), at(210), true);
        assert_eq!(h.home, Some("laptop"));
        // A window dragged to another display stays there long enough: home.
        h.observe(Some(&"monitor"), at(300), true);
        assert_eq!(h.home, Some("laptop"), "not yet");
        h.observe(Some(&"monitor"), at(311), true);
        assert_eq!(h.home, Some("monitor"));
    }

    #[test]
    fn a_window_follows_its_display_when_the_displays_are_renumbered() {
        // The lid closes: the laptop's display leaves the list and the monitor's number falls.
        assert_eq!(renumbered(&[(1, &"monitor")], &["monitor"]), vec![(1, 0)]);
        // The lid opens: it rises again.
        assert_eq!(
            renumbered(&[(0, &"monitor")], &["laptop", "monitor"]),
            vec![(0, 1)]
        );
        // Nothing changed, or its display is gone: nothing to move.
        assert!(renumbered(&[(1, &"monitor")], &["laptop", "monitor"]).is_empty());
        assert!(renumbered(&[(1, &"monitor")], &["laptop"]).is_empty());
        // Two swap places.
        assert_eq!(
            renumbered(&[(0, &"a"), (1, &"b")], &["b", "a"]),
            vec![(0, 1), (1, 0)]
        );
    }

    #[test]
    fn outputs_wait_for_the_main_windows_display() {
        let s = Duration::from_secs;
        // Known: use it, whenever.
        assert_eq!(control_for_routing(Some(1), Some(0), s(0)), Some(Some(1)));
        // Unknown at first: hold off.
        assert_eq!(control_for_routing(None, Some(0), s(1)), None);
        // Still unknown after the wait: the primary display, if there is one.
        assert_eq!(control_for_routing(None, Some(0), s(3)), Some(Some(0)));
        assert_eq!(control_for_routing(None, None, s(3)), Some(None));
    }

    #[test]
    fn a_display_is_on_the_monitor_it_was_assigned_to() {
        let outs = [
            display(1, Some(("Samsung", 2))),
            display(2, Some(("Projector", 1))),
        ];
        let r = route(&outs, &["Laptop", "Projector", "Samsung"], Some(0));
        assert_eq!((r[&OutputId(1)], r[&OutputId(2)]), (Some(2), Some(1)));
        // Plugged in in another order: still the same monitors, found by name.
        let r = route(&outs, &["Laptop", "Samsung", "Projector"], Some(0));
        assert_eq!((r[&OutputId(1)], r[&OutputId(2)]), (Some(1), Some(2)));
    }

    #[test]
    fn a_display_that_goes_away_is_not_replaced_by_another_monitor() {
        let outs = [display(1, Some(("Samsung", 1)))];
        // The Samsung is gone and a different monitor is in its place: nothing shows on it.
        let r = route(&outs, &["Laptop", "Dell"], Some(0));
        assert_eq!(r[&OutputId(1)], None);
        let r = route(&outs, &["Laptop"], Some(0));
        assert_eq!(r[&OutputId(1)], None);
        // And it is back where it was when the Samsung returns.
        let r = route(&outs, &["Laptop", "Samsung"], Some(0));
        assert_eq!(r[&OutputId(1)], Some(1));
    }

    #[test]
    fn a_display_with_no_monitor_or_on_the_main_windows_monitor_shows_nothing() {
        let outs = [display(1, None), display(2, Some(("Laptop", 0)))];
        let r = route(&outs, &["Laptop", "TV"], Some(0));
        assert_eq!((r[&OutputId(1)], r[&OutputId(2)]), (None, None));
        let monitors = keys(&["Laptop", "TV"]);
        let state = |o: &OutputConfig, control| {
            display_state(o.monitor.as_ref(), o.twins, &monitors, control)
        };
        assert_eq!(state(&outs[0], Some(0)), DisplayState::Unassigned);
        assert_eq!(
            state(&outs[1], Some(0)),
            DisplayState::OnMainWindowDisplay(0)
        );
        // Not covered by a sub display either, and free when the main window is elsewhere.
        assert_eq!(state(&outs[1], Some(1)), DisplayState::Connected(0));
    }

    #[test]
    fn identical_monitors_are_only_used_when_they_can_be_told_apart() {
        let state = |monitor: (&str, usize), twins: u32, connected: &[&str], control| {
            let r = DisplayRef {
                name: monitor.0.into(),
                index: monitor.1,
                hardware: None,
            };
            display_state(Some(&r), twins, &keys(connected), control)
        };
        // Two of the same TV when the display was assigned, the second one chosen.
        let both = ["Laptop", "Samsung", "Samsung"];
        assert_eq!(
            state(("Samsung", 2), 2, &both, Some(0)),
            DisplayState::Connected(2)
        );
        // One unplugged: the one left might be either, so neither is used.
        assert_eq!(
            state(("Samsung", 2), 2, &["Laptop", "Samsung"], Some(0)),
            DisplayState::Missing
        );
        // A look-alike added later to a display assigned when there was one:
        // it keeps the position it had, and isn't guessed otherwise.
        assert_eq!(
            state(("Samsung", 1), 1, &both, Some(0)),
            DisplayState::Connected(1)
        );
        assert_eq!(
            state(("Samsung", 0), 1, &both, Some(0)),
            DisplayState::Missing
        );
    }

    #[test]
    fn older_shows_recorded_the_systems_name_and_new_ones_the_model() {
        let monitors = vec![
            MonitorKey {
                identity: "Built-in Retina Display".into(),
                raw: "Monitor #1".into(),
                hardware: None,
            },
            MonitorKey {
                identity: "SAMSUNG".into(),
                raw: "Monitor #2".into(),
                hardware: None,
            },
        ];
        let find = |name: &str| {
            let r = DisplayRef {
                name: name.into(),
                index: 1,
                hardware: None,
            };
            display_state(Some(&r), 1, &monitors, Some(0))
        };
        assert_eq!(find("SAMSUNG"), DisplayState::Connected(1));
        assert_eq!(find("Monitor #2"), DisplayState::Connected(1));
    }

    fn hw(identity: &str, raw: &str, hardware: Option<&str>) -> MonitorKey {
        MonitorKey {
            identity: identity.into(),
            raw: raw.into(),
            hardware: hardware.map(str::to_string),
        }
    }

    fn assigned(name: &str, index: usize, hardware: Option<&str>) -> DisplayRef {
        DisplayRef {
            name: name.into(),
            index,
            hardware: hardware.map(str::to_string),
        }
    }

    #[test]
    fn the_same_monitor_is_found_by_its_hardware_whichever_port_or_name_it_has() {
        let r = assigned("SAMSUNG", 1, Some("SAM0F6B:00012345"));
        // It moved to another port: the system's name and position changed.
        let moved = [
            hw("Dell", r"\\.\DISPLAY1", Some("DEL0001:AAA")),
            hw("SAMSUNG", r"\\.\DISPLAY3", Some("SAM0F6B:00012345")),
        ];
        assert_eq!(
            display_state(Some(&r), 1, &moved, Some(0)),
            DisplayState::Connected(1)
        );
        // Another monitor with the same name but not the same hardware isn't it.
        let other = [
            hw("Dell", "A", Some("DEL0001:AAA")),
            hw("SAMSUNG", "B", Some("SAM0F6B:99999999")),
        ];
        assert_eq!(
            display_state(Some(&r), 1, &other, Some(0)),
            DisplayState::Missing
        );
        // The same make and model with another serial number is another monitor too.
        // When the system tells nothing at all, the name has to do.
        let silent = [hw("Dell", "A", None), hw("SAMSUNG", "B", None)];
        assert_eq!(
            display_state(Some(&r), 1, &silent, Some(0)),
            DisplayState::Connected(1)
        );
    }

    #[test]
    fn identical_monitors_share_a_hardware_model_and_are_told_apart_by_order() {
        let tv = |serial: &str| hw("SAMSUNG", "x", Some(&format!("SAM0F6B{serial}")));
        // No serial numbers: the same id twice.
        let monitors = [hw("Laptop", "L", Some("APP0001")), tv(""), tv("")];
        assert_eq!(crate::show::twins_of(&monitors, 1), 2);
        assert_eq!(crate::show::twins_of(&monitors, 0), 1);
        let r = monitors[2].reference(2);
        assert_eq!(
            display_state(Some(&r), 2, &monitors, Some(0)),
            DisplayState::Connected(2)
        );
        // With serial numbers they are different monitors, found whatever the order.
        let pair = [tv(":A1"), tv(":B2"), hw("Laptop", "L", Some("APP0001"))];
        let b = pair[1].reference(1);
        assert_eq!(crate::show::twins_of(&pair, 1), 2, "still look alike");
        let swapped = [pair[1].clone(), pair[0].clone(), pair[2].clone()];
        // (`twins` as the UI records it: two of that model, so 2.)
        let twins = crate::show::twins_of(&pair, 1);
        assert_eq!(
            display_state(Some(&b), twins, &swapped, Some(2)),
            DisplayState::Connected(0)
        );
        // With the other one unplugged it is still found, and a serial that
        // isn't there is still missing.
        let alone = [pair[1].clone(), pair[2].clone()];
        assert_eq!(
            display_state(Some(&b), twins, &alone, Some(1)),
            DisplayState::Connected(0)
        );
        let gone = [pair[0].clone(), pair[2].clone()];
        assert_eq!(
            display_state(Some(&b), twins, &gone, Some(1)),
            DisplayState::Missing
        );
        // Without serials a lone look-alike could be either, so it is not used.
        let plain = [tv(""), tv(""), hw("Laptop", "L", Some("APP0001"))];
        let r = plain[1].reference(1);
        let one = [plain[0].clone(), plain[2].clone()];
        assert_eq!(
            display_state(Some(&r), 2, &one, Some(1)),
            DisplayState::Missing
        );
    }

    #[test]
    fn disabled_displays_are_not_routed() {
        let mut o = display(1, Some(("TV", 1)));
        o.enabled = false;
        let r = route(&[o], &["Laptop", "TV"], Some(0));
        assert!(!r.contains_key(&OutputId(1)));
    }

    #[test]
    fn sub_displays_are_areas_of_their_displays_monitor() {
        let left = Corners::rect(0.0, 0.0, 0.5, 1.0);
        let right = Corners::rect(0.5, 0.0, 0.5, 1.0);
        let outs = [
            display(1, Some(("Projector", 1))),
            sub(10, 1, left),
            sub(11, 1, right),
            sub(12, 99, left),
        ];
        let monitors = keys(&["Laptop", "Projector"]);
        let r = route_outputs(&outs, &monitors, Some(0), NodeId(1));
        assert_eq!(
            r[&OutputId(10)],
            Some(Target {
                monitor: 1,
                area: left
            })
        );
        assert_eq!(
            r[&OutputId(11)],
            Some(Target {
                monitor: 1,
                area: right
            })
        );
        // The whole display is still the whole of it.
        assert_eq!(r[&OutputId(1)].map(|t| t.area), Some(Corners::default()));
        // A sub display of a display that isn't there shows nowhere.
        assert_eq!(r[&OutputId(12)], None);
        // Projector unplugged: everything on it shows nowhere else.
        let r = route_outputs(&outs, &keys(&["Laptop", "TV"]), Some(0), NodeId(1));
        assert!(r.values().all(|t| t.is_none()));
    }

    #[test]
    fn a_display_of_another_computer_opens_no_window_here() {
        let mut d = display(1, Some(("Projector", 1)));
        let left = Corners::rect(0.0, 0.0, 0.5, 1.0);
        let monitors = keys(&["Laptop", "Projector"]);
        let me = NodeId(1);
        // Its monitor's name is one of this computer's, but it is another's.
        d.computer = Some(NodeId(2));
        let outs = [d.clone(), sub(10, 1, left)];
        let r = route_outputs(&outs, &monitors, Some(0), me);
        assert_eq!(r[&OutputId(1)], None, "previewed in the main window only");
        assert_eq!(r[&OutputId(10)], None, "and so are its sub displays");
        // Given to this computer, it is shown here.
        d.computer = Some(me);
        let r = route_outputs(&[d], &monitors, Some(0), me);
        assert_eq!(r[&OutputId(1)].map(|t| t.monitor), Some(1));
    }

    mod pictures {
        use super::*;
        use crate::engine::LayerRef;
        use crate::media::video::{RgbaImage, VideoPlayer};

        fn gpu() -> Option<Gpu> {
            let gpu = Gpu::headless();
            assert!(
                gpu.is_some() || std::env::var_os("NEWQ_REQUIRE_GPU").is_none(),
                "no GPU"
            );
            gpu
        }

        fn layer(instance: u64, source: LayerSource<'_>) -> LayerRef<'_> {
            LayerRef {
                instance,
                opacity: 1.0,
                fit: Fit::Stretch,
                transform: LayerTransform::default(),
                color: ColorAdjust::default(),
                fx: Default::default(),
                source,
                cue: crate::show::CueId(instance),
                mix: crate::engine::masks::no_mix(),
                matte: None,
                is_matte: false,
                carded: false,
                mask_card: false,
                matte_cycle: false,
                wipe: None,
            }
        }

        fn raw(w: u32, h: u32, v: u8) -> RgbaImage {
            RgbaImage {
                width: w,
                height: h,
                data: vec![v; (w * h * 4) as usize],
                depth: Default::default(),
            }
        }

        fn image(w: u32, h: u32, v: u8) -> Arc<RgbaImage> {
            Arc::new(raw(w, h, v))
        }

        type Textures = HashMap<u64, (Arc<LayerTexture>, u64)>;

        fn pass(
            textures: &mut Textures,
            gpu: &Gpu,
            up: &upload::Uploader,
            layers: Vec<LayerRef<'_>>,
        ) -> (Vec<OutputLayer>, bool) {
            // As the main loop does: the textures of cues gone are let go.
            let live: HashSet<u64> = layers.iter().map(|l| l.instance).collect();
            textures.retain(|k, _| live.contains(&instance_of(*k)));
            let mut waiting = false;
            let mut slowest = None;
            let out = picture_layers(
                textures,
                gpu,
                Some(up),
                None,
                layers,
                &mut waiting,
                &mut slowest,
                &mut false,
            );
            (out, waiting)
        }

        fn shows(out: &[OutputLayer], textures: &Textures, instance: u64) -> bool {
            out.len() == 1 && Arc::ptr_eq(&out[0].texture, &textures[&instance].0)
        }

        /// A shader cue's layer: drawn by the shaders' thread into a texture
        /// of its own, shown once drawn; drawn again only when its frame
        /// moves; and while previews give way (`held_layers`) the last
        /// picture is shown and nothing is drawn.
        #[test]
        fn a_shader_layer_is_drawn_on_its_thread_and_only_when_it_moves() {
            use crate::engine::shader::ShaderPlay;
            use crate::shader::{ShaderRunner, ShaderSource};
            let Some(gpu) = gpu() else { return };
            let runner = ShaderRunner::spawn(gpu.clone()).unwrap();
            let src = Arc::new(ShaderSource::from_text(
                "fn shade(uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }\n",
            ));
            let u = [0u8; crate::show::shader::UNIFORM_BYTES];
            let mut textures = Textures::new();
            let run = |textures: &mut Textures, play: &ShaderPlay| {
                let mut waiting = false;
                let out = picture_layers(
                    textures,
                    &gpu,
                    None,
                    Some(&runner),
                    vec![layer(7, LayerSource::Shader(play))],
                    &mut waiting,
                    &mut None,
                    &mut false,
                );
                (out, waiting)
            };
            let first = ShaderPlay::for_test(src.clone(), (32, 18), u, 1);
            let (out, waiting) = run(&mut textures, &first);
            assert!(
                out.is_empty() && waiting,
                "nothing to show until it is drawn"
            );
            let t0 = Instant::now();
            while runner.drawn() < 1 {
                assert!(t0.elapsed() < Duration::from_secs(20), "never drawn");
                std::thread::sleep(Duration::from_millis(2));
            }
            let (out, waiting) = run(&mut textures, &first);
            assert!(shows(&out, &textures, 7) && !waiting);
            assert!(
                textures[&7].0.is_target()
                    && (textures[&7].0.width, textures[&7].0.height) == (32, 18)
            );
            // Held (previews giving way): the same texture, nothing drawn.
            let held = held_layers(&textures, vec![layer(7, LayerSource::Shader(&first))]);
            assert!(shows(&held, &textures, 7));
            // A new frame: drawn again, into the same texture.
            let second = ShaderPlay::for_test(src.clone(), (32, 18), u, 2);
            let made = Arc::as_ptr(&textures[&7].0);
            // (Asked again each pass until a refresh has gone by: `due`.)
            while runner.drawn() < 2 {
                assert!(t0.elapsed() < Duration::from_secs(20), "never drawn again");
                let _ = run(&mut textures, &second);
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(Arc::as_ptr(&textures[&7].0), made);
            assert_eq!(runner.drawn(), 2, "the same frame twice was drawn once");
            // Another size (its display resized): a texture of that size.
            let bigger = ShaderPlay::for_test(src, (64, 36), u, 3);
            let _ = run(&mut textures, &bigger);
            assert_eq!((textures[&7].0.width, textures[&7].0.height), (64, 36));
        }

        /// A film decoded at 10 bits meeting a card that reads no 16-bit
        /// textures (a device rebuilt on another adapter) is left out of
        /// the picture, not made a texture the card refuses; an 8-bit film
        /// beside it is shown.
        #[test]
        fn a_10_bit_film_on_a_card_without_16_bit_textures_is_left_out() {
            let Some(gpu) = Gpu::headless_without_deep() else {
                assert!(std::env::var_os("NEWQ_REQUIRE_GPU").is_none(), "no GPU");
                return;
            };
            assert!(!gpu.reads_deep());
            let up = upload::Uploader::start(gpu.clone()).expect("thread");
            let mut textures = Textures::new();
            let (w, h) = (8u32, 8u32);
            let yuv = (w * h + 2 * (w / 2) * (h / 2)) as usize;
            let mut wide = crate::media::video::VideoPlayer::showing(w, h, vec![0; yuv * 2]);
            wide.deep = true;
            let plain = crate::media::video::VideoPlayer::showing(w, h, vec![16; yuv]);
            let (out, _) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![
                    layer(1, LayerSource::Video(&wide)),
                    layer(2, LayerSource::Video(&plain)),
                ],
            );
            assert!(!textures.contains_key(&1), "no texture for the 10-bit film");
            assert!(shows(&out, &textures, 2), "the 8-bit film is shown");
        }

        /// A still decoded at 16 bits gets a 16-bit texture, an 8-bit one an
        /// 8-bit texture as always; the same instance changing depth gets a
        /// texture of the new kind. On a card without 16-bit textures the
        /// 16-bit still is left out (said once), the 8-bit one shown.
        #[test]
        fn a_16_bit_still_gets_a_16_bit_texture_and_none_on_a_card_without() {
            let deep_still = |v: u16| {
                Arc::new(RgbaImage {
                    width: 8,
                    height: 8,
                    data: v.to_le_bytes().repeat(8 * 8 * 4),
                    depth: ImageDepth::Sixteen,
                })
            };
            if let Some(gpu) = gpu()
                && gpu.reads_deep()
            {
                let up = upload::Uploader::start(gpu.clone()).expect("thread");
                let mut textures = Textures::new();
                let (wide, plain) = (deep_still(0x8123), image(8, 8, 10));
                let (out, _) = pass(
                    &mut textures,
                    &gpu,
                    &up,
                    vec![
                        layer(1, LayerSource::Image(&wide, 1)),
                        layer(2, LayerSource::Image(&plain, 1)),
                    ],
                );
                assert!(
                    out.len() == 2
                        && Arc::ptr_eq(&out[0].texture, &textures[&1].0)
                        && Arc::ptr_eq(&out[1].texture, &textures[&2].0),
                    "both stills are shown"
                );
                assert!(textures[&1].0.is_wide() && textures[&1].0.is_rgba());
                assert!(!textures[&2].0.is_wide());
                // Instance 2 now 16-bit at the same size: a new texture.
                let (out, _) = pass(
                    &mut textures,
                    &gpu,
                    &up,
                    vec![layer(2, LayerSource::Image(&wide, 2))],
                );
                assert!(shows(&out, &textures, 2) && textures[&2].0.is_wide());
            }
            let Some(gpu) = Gpu::headless_without_deep() else {
                assert!(std::env::var_os("NEWQ_REQUIRE_GPU").is_none(), "no GPU");
                return;
            };
            let up = upload::Uploader::start(gpu.clone()).expect("thread");
            let mut textures = Textures::new();
            let (wide, plain) = (deep_still(0x8123), image(8, 8, 10));
            let (out, _) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![
                    layer(1, LayerSource::Image(&wide, 1)),
                    layer(2, LayerSource::Image(&plain, 1)),
                ],
            );
            assert!(
                !textures.contains_key(&1),
                "no texture for the 16-bit still"
            );
            assert!(shows(&out, &textures, 2), "the 8-bit still is shown");
        }

        /// The card shown while a cue's mask file isn't here and the cue's
        /// own picture have textures apart: same size, same version, either
        /// coming first, each shows its own picture.
        #[test]
        fn a_mask_card_and_the_cues_own_picture_never_share_a_texture() {
            let Some(gpu) = gpu() else { return };
            let up = upload::Uploader::start(gpu.clone()).expect("thread");
            let (card, own) = (image(8, 8, 10), image(8, 8, 200));
            let card_layer = || {
                let mut l = layer(1, LayerSource::Image(&card, 1));
                l.carded = true;
                l.mask_card = true;
                l
            };
            let own_layer = || layer(1, LayerSource::Image(&own, 1));
            for card_first in [true, false] {
                let mut textures = Textures::new();
                let (a, b) = if card_first {
                    (card_layer(), own_layer())
                } else {
                    (own_layer(), card_layer())
                };
                let (first, _) = pass(&mut textures, &gpu, &up, vec![a]);
                let (then, _) = pass(&mut textures, &gpu, &up, vec![b]);
                assert!(
                    !Arc::ptr_eq(&first[0].texture, &then[0].texture),
                    "card first {card_first}: a texture of its own"
                );
                let own_key = 1;
                let shown = if card_first { own_key } else { card_key(1) };
                assert!(Arc::ptr_eq(&then[0].texture, &textures[&shown].0));
                if card_first {
                    assert!(!textures.contains_key(&card_key(1)), "the card let go");
                }
            }
        }

        /// Blend modes and masks reach the compositor's layers: a mask file's
        /// picture uploaded beside its layer (and let go with it), a track
        /// matte's picture given to the layer that takes it and not drawn
        /// itself, nothing showing through a matte or mask not there.
        #[test]
        fn a_layers_mask_picture_and_track_matte_reach_the_compositor() {
            use crate::engine::masks::CueMix;
            use crate::layer_mix::MaskTexture;
            use crate::show::{BlendMode, MaskPicture, MaskShape};
            let Some(gpu) = gpu() else { return };
            let up = upload::Uploader::start(gpu.clone()).expect("thread");
            let mut textures = Textures::new();
            let (a, b) = (image(8, 8, 10), image(16, 8, 20));
            // A layer with a mask file read here, a shape and a blend mode.
            let mut with_file = CueMix {
                blend: BlendMode::Screen,
                ..Default::default()
            };
            with_file.mask.shape = Some(MaskShape::default());
            with_file.mask.picture = Some(MaskPicture::file("/m/oval.png".into()));
            with_file.image.image = Some(image(4, 4, 200));
            with_file.image.version = 1;
            let mut l = layer(1, LayerSource::Image(&a, 1));
            l.mix = &with_file;
            let (out, _) = pass(&mut textures, &gpu, &up, vec![l]);
            assert_eq!(out.len(), 1);
            let mix = &out[0].mix;
            assert_eq!(mix.blend, BlendMode::Screen);
            assert!(mix.shape.is_some());
            let Some(MaskTexture::Own(t)) = mix.picture.as_ref().map(|p| &p.from) else {
                panic!("the mask file's picture");
            };
            assert!(Arc::ptr_eq(t, &textures[&mask_key(1)].0));
            assert_eq!((t.width, t.height), (4, 4));
            // Not read yet: nothing of it shows, inverted or not.
            let mut unread = CueMix::default();
            unread.mask.picture = Some(MaskPicture {
                invert: true,
                ..MaskPicture::file("/m/oval.png".into())
            });
            let mut l = layer(1, LayerSource::Image(&a, 1));
            l.mix = &unread;
            let (out, _) = pass(&mut textures, &gpu, &up, vec![l]);
            assert!(matches!(
                out[0].mix.picture.as_ref().map(|p| &p.from),
                Some(MaskTexture::NotReady)
            ));
            // A card in its place is shown whole: no blend, no mask.
            let mut l = layer(1, LayerSource::Image(&a, 1));
            l.mix = &with_file;
            l.carded = true;
            let (out, _) = pass(&mut textures, &gpu, &up, vec![l]);
            assert!(out[0].mix.is_plain(), "a card is shown whole");
            // A track matte: layer 2 masks layer 1, and isn't drawn.
            let mut takes = CueMix::default();
            takes.mask.picture = Some(MaskPicture::cue(crate::show::CueId(2)));
            let mut l1 = layer(1, LayerSource::Image(&a, 1));
            l1.mix = &takes;
            l1.matte = Some(2);
            let mut l2 = layer(2, LayerSource::Image(&b, 1));
            l2.is_matte = true;
            l2.opacity = 0.5;
            let (out, _) = pass(&mut textures, &gpu, &up, vec![l1, l2]);
            assert_eq!(out.len(), 1, "the matte isn't drawn");
            assert!(Arc::ptr_eq(&out[0].texture, &textures[&1].0));
            let Some(MaskTexture::Layer {
                texture, opacity, ..
            }) = out[0].mix.picture.as_ref().map(|p| &p.from)
            else {
                panic!("the matte's picture");
            };
            assert!(Arc::ptr_eq(texture, &textures[&2].0));
            assert_eq!(*opacity, 0.5);
            assert!(!textures.contains_key(&mask_key(1)), "let go with its file");
            // Its matte not up: nothing shows through it.
            let mut l1 = layer(1, LayerSource::Image(&a, 1));
            l1.mix = &takes;
            let (out, _) = pass(&mut textures, &gpu, &up, vec![l1]);
            assert!(matches!(
                out[0].mix.picture.as_ref().map(|p| &p.from),
                Some(MaskTexture::Missing)
            ));
        }

        /// B1: with the uploads thread held up (as a Mac's driver held it 100
        /// to 180 ms), the pass of a hard cut has the new picture, never
        /// neither: a still, a film, a film seeked to another size, a colour.
        #[test]
        fn a_hard_cut_has_the_new_picture_on_the_pass_the_old_one_goes() {
            let Some(gpu) = gpu() else { return };
            let up = upload::Uploader::start(gpu.clone()).expect("thread");
            up.hold(true);
            let mut textures = Textures::new();
            let (a, b) = (image(8, 8, 10), image(16, 8, 20));
            let (out, _) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![layer(1, LayerSource::Image(&a, 1))],
            );
            assert!(shows(&out, &textures, 1), "the first still");
            // The cut: the still goes, another comes in its place.
            let (out, waiting) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![layer(2, LayerSource::Image(&b, 1))],
            );
            assert!(shows(&out, &textures, 2), "the still cut to");
            assert!(!waiting);
            // To a film.
            let film = VideoPlayer::showing(64, 32, vec![128; 64 * 32 * 3 / 2]);
            let (out, _) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![layer(3, LayerSource::Video(&film))],
            );
            assert!(shows(&out, &textures, 3), "the film cut to");
            let first = textures[&3].0.clone();
            // The film seeked with the display resized: a texture of the new size.
            let resized = VideoPlayer::showing(32, 16, vec![128; 32 * 16 * 3 / 2]);
            let (out, _) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![layer(3, LayerSource::Video(&resized))],
            );
            assert!(shows(&out, &textures, 3), "the film at its new size");
            assert!(
                !Arc::ptr_eq(&first, &textures[&3].0),
                "a texture of its own"
            );
            // A colour.
            let (out, _) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![layer(4, LayerSource::Solid([1, 2, 3, 255]))],
            );
            assert!(shows(&out, &textures, 4), "the colour cut to");
            // A new picture in a texture there already waits for the thread,
            // and the one before is shown meanwhile.
            let c = image(8, 8, 30);
            let (out, _) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![layer(2, LayerSource::Image(&a, 2))],
            );
            let kept = out[0].texture.clone();
            let (out, _) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![layer(2, LayerSource::Image(&c, 3))],
            );
            assert!(
                Arc::ptr_eq(&out[0].texture, &kept),
                "written in place, later"
            );
            assert!(up.busy(), "and the windows are to draw again once it is in");
            // The same cue's still at another size (a clock's words got longer):
            // a texture of its own, shown at once.
            let (out, _) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![layer(2, LayerSource::Image(&b, 4))],
            );
            assert!(shows(&out, &textures, 2));
            assert!(!Arc::ptr_eq(&out[0].texture, &kept));
            up.hold(false);
            let began = Instant::now();
            while up.busy() {
                assert!(began.elapsed() < Duration::from_secs(20), "written");
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        /// B1 for the frame-rate label and a display computer's card: the one
        /// shown is never one with nothing in it yet.
        #[test]
        fn a_card_or_label_whose_words_change_never_blinks() {
            let Some(gpu) = gpu() else { return };
            let up = upload::Uploader::start(gpu.clone()).expect("thread");
            up.hold(true);
            let first = renew_rgba(&gpu, Some(&up), None, raw(8, 8, 1));
            assert!(first.is_filled(), "a new one is made with its picture in");
            // Other words at the same size: the same texture, written again.
            let same = renew_rgba(&gpu, Some(&up), Some(&first), raw(8, 8, 2));
            assert!(Arc::ptr_eq(&same, &first) && same.is_filled());
            assert!(up.busy(), "drawn again once the new words are in");
            // Another size (the monitor changed): a new one, filled.
            let other = renew_rgba(&gpu, Some(&up), Some(&first), raw(16, 8, 3));
            assert!(!Arc::ptr_eq(&other, &first) && other.is_filled());
            up.hold(false);
        }

        /// B2: a stopped uploads thread is started again, but not at once
        /// after the last stop.
        #[test]
        fn a_stopped_uploads_thread_is_started_again_at_most_every_second_and_a_half() {
            let now = Instant::now();
            assert!(upload_restart_due(None, now), "the first start");
            assert!(!upload_restart_due(Some(now), now));
            assert!(!upload_restart_due(
                Some(now),
                now + UPLOADS_RESTART_EVERY / 2
            ));
            assert!(upload_restart_due(Some(now), now + UPLOADS_RESTART_EVERY));
            // A stop noted "later" than now (clocks are what they are) waits.
            assert!(!upload_restart_due(Some(now + Duration::from_secs(1)), now));
        }

        /// B2: what a thread that died was given is written again: once the
        /// textures are forgotten (`App::forget_pictures`), the next pass
        /// makes them anew, with their pictures in, though no thread runs.
        #[test]
        fn after_the_uploads_thread_dies_the_pictures_are_made_again_and_shown() {
            let Some(gpu) = gpu() else { return };
            let up = upload::Uploader::start(gpu.clone()).expect("thread");
            let mut textures = Textures::new();
            let a = image(8, 8, 10);
            let (out, _) = pass(
                &mut textures,
                &gpu,
                &up,
                vec![layer(1, LayerSource::Image(&a, 1))],
            );
            assert_eq!(out.len(), 1);
            up.fail();
            // (It panics at its next batch.)
            up.image(&textures[&1].0, &a);
            let began = Instant::now();
            while !up.ended() {
                assert!(
                    began.elapsed() < Duration::from_secs(20),
                    "the thread ended"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
            textures.clear();
            let mut waiting = false;
            let out = picture_layers(
                &mut textures,
                &gpu,
                None,
                None,
                vec![layer(1, LayerSource::Image(&a, 1))],
                &mut waiting,
                &mut None,
                &mut false,
            );
            assert_eq!(out.len(), 1);
            assert!(!waiting);
        }
    }

    /// A display's master covers its whole picture with black at one less
    /// its brightness: two opaque pictures stacked show the top one at half
    /// its light at 0.5 (the one under it never shows through, as it would
    /// if each layer's opacity were halved), and nothing at all at black.
    #[test]
    fn a_displays_master_dims_its_whole_picture_as_one() {
        use crate::mapped::gpu_tests::{H, W, gpu, layer, pixel, plain, stretched, window};
        let Some(gpu) = gpu() else { return };
        let red: Vec<u8> = [255u8, 0, 0, 255].repeat((W * H) as usize);
        let white = vec![255u8; (W * H * 4) as usize];
        let black = layer(&gpu, &[0u8, 0, 0, 255].repeat((W * H) as usize));
        let group = |level: Option<f32>| {
            let mut layers = vec![stretched(layer(&gpu, &red)), stretched(layer(&gpu, &white))];
            if let Some(l) = level {
                layers.push(master_cover(black.clone(), l));
            }
            OutputGroup {
                layers,
                geometry: plain((W, H)),
            }
        };
        let at = |level| {
            pixel(
                &window(&gpu, &mut None, 0, &[group(level)], &[]),
                W / 2,
                H / 2,
            )
        };
        let full = at(None);
        assert!(full[..3].iter().all(|c| *c >= 250), "{full:?}");
        let half = at(Some(0.5));
        for c in &half[..3] {
            assert!((*c as i32 - 128).abs() <= 8, "half: {half:?}");
        }
        assert!(
            (half[0] as i32 - half[1] as i32).abs() <= 2,
            "the red under it doesn't show through: {half:?}"
        );
        let dark = at(Some(0.0));
        assert!(dark[..3].iter().all(|c| *c <= 2), "black: {dark:?}");
        // Out of range from a hand-made level: never more than covered.
        assert_eq!(master_cover(black.clone(), -3.0).opacity, 1.0);
        assert_eq!(master_cover(black, 4.0).opacity, 0.0);
    }

    /// A mapped projector's picture is made of its canvases' pictures, which
    /// have the picture master's cover in them already: at 50 % its display
    /// shows the canvas at 50 %, not 25 % (the map stood in for by drawing
    /// the canvas's picture into a texture the display then shows whole).
    /// Its own master still dims it.
    #[test]
    fn a_mapped_display_takes_the_picture_master_once() {
        use crate::mapped::gpu_tests::{H, W, gpu, layer, pixel, plain, stretched, window};
        use crate::masters::{Master, RAMP};
        let Some(gpu) = gpu() else { return };
        let mut show = Show::default();
        let projector = show.outputs[0].id;
        let canvas = show.add_display();
        let mut e = Engine::for_tests();
        e.set_master(Master::Picture, Some(0.5), None);
        e.masters_glide(RAMP);
        let black = layer(&gpu, &[0u8, 0, 0, 255].repeat((W * H) as usize));
        let white = vec![255u8; (W * H * 4) as usize];
        let covered = |base: OutputLayer, level: f32| {
            let mut layers = vec![base];
            if level < 1.0 {
                layers.push(master_cover(black.clone(), level));
            }
            OutputGroup {
                layers,
                geometry: plain((W, H)),
            }
        };
        let middle = |px: &[u8]| pixel(px, W / 2, H / 2)[0] as i32;
        let shown = |e: &Engine| {
            // The canvas, as `update_outputs` covers it (its picture, the
            // mapped frame's feed).
            let feed = covered(
                stretched(layer(&gpu, &white)),
                cover_level(e, canvas, canvas, false),
            );
            let feed = window(&gpu, &mut None, 0, &[feed], &[]);
            // The projector's display: that picture, and its own cover.
            let out = covered(
                stretched(layer(&gpu, &feed)),
                cover_level(e, projector, projector, true),
            );
            middle(&window(&gpu, &mut None, 1, &[out], &[]))
        };
        let v = shown(&e);
        assert!((v - 128).abs() <= 8, "once, not twice: {v}");
        e.set_master(Master::Display(projector), Some(0.5), None);
        e.masters_glide(RAMP);
        let v = shown(&e);
        assert!((v - 64).abs() <= 8, "and its own on top: {v}");
    }
}
